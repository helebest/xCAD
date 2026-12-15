//! Black-box external CAD corpus audit CLI.
//!
//! Recursively scans a caller-supplied read-only directory (`--dir <path>` or
//! `XCAD_VERIFY_CORPUS_DIR`) for `.dwg` / `.dxf` drawings and verifies:
//! 1. Zero-panic parsing and vectorization within sandbox budgets;
//! 2. Finite, non-exploded `bbox_wcs` across all non-empty layouts (`span < 1e8`);
//! 3. Per-file parse/vectorize latency, entity counts, and primitive summaries.
//!
//! Usage:
//!   cargo run --release -p xcad-vectorizer --example audit_external_corpus -- --dir <path> [--json-out <file>] [--limit <n>] [--force-parametric]

use serde_json::{json, Value};
use std::env;
use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;
use xcad_dwg_sandbox::{
    parse_cad_bytes_with_options, AecExpandOptions, CadEntityKind, DwgSandboxConfig,
};
use xcad_vectorizer::{vectorize_document_bundles, VectorizeOptions};

const KEYHOLE_SPAN_LIMIT: f64 = 1.0e8;

struct CliArgs {
    dir: PathBuf,
    json_out: Option<PathBuf>,
    limit: Option<usize>,
    force_parametric: bool,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut args = env::args().skip(1);
    let mut dir: Option<PathBuf> = None;
    let mut json_out: Option<PathBuf> = None;
    let mut limit: Option<usize> = None;
    let mut force_parametric = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing value after --dir".to_string())?;
                dir = Some(PathBuf::from(val));
            }
            "--json-out" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing value after --json-out".to_string())?;
                json_out = Some(PathBuf::from(val));
            }
            "--limit" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing value after --limit".to_string())?;
                let parsed = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --limit integer: {val}"))?;
                limit = Some(parsed);
            }
            "--force-parametric" => {
                force_parametric = true;
            }
            "--help" | "-h" => {
                return Err(
                    "Usage: audit_external_corpus --dir <path> [--json-out <file>] [--limit <n>] [--force-parametric]"
                        .to_string(),
                );
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }

    let resolved_dir = dir
        .or_else(|| env::var_os("XCAD_VERIFY_CORPUS_DIR").map(PathBuf::from))
        .ok_or_else(|| {
            "corpus directory required via --dir <path> or XCAD_VERIFY_CORPUS_DIR".to_string()
        })?;

    if !resolved_dir.is_dir() {
        return Err(format!(
            "corpus path is not an existing directory: {}",
            resolved_dir.display()
        ));
    }

    Ok(CliArgs {
        dir: resolved_dir,
        json_out,
        limit,
        force_parametric,
    })
}

fn collect_cad_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut items: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|v| v.path())).collect();
    items.sort();
    for path in items {
        if path.is_dir() {
            collect_cad_files(&path, out);
        } else if path.is_file() {
            let ext_ok = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("dwg") || e.eq_ignore_ascii_case("dxf"));
            if ext_ok {
                out.push(path);
            }
        }
    }
}

fn audit_single_file(root: &Path, path: &Path, expand_opts: &AecExpandOptions) -> Value {
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");

    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(err) => {
            return json!({
                "file": rel,
                "status": "io_error",
                "error": err.to_string(),
                "panicked": false,
            });
        }
    };
    let file_bytes = bytes.len();

    let t_parse = Instant::now();
    let parse_res = catch_unwind(AssertUnwindSafe(|| {
        parse_cad_bytes_with_options(&bytes, &DwgSandboxConfig::default(), expand_opts)
    }));
    let parse_ms = t_parse.elapsed().as_secs_f64() * 1000.0;

    let (doc, aec_tel) = match parse_res {
        Err(_) => {
            return json!({
                "file": rel,
                "file_bytes": file_bytes,
                "status": "parse_panic",
                "panicked": true,
                "parse_ms": parse_ms,
            });
        }
        Ok(Err(err)) => {
            return json!({
                "file": rel,
                "file_bytes": file_bytes,
                "status": "parse_error",
                "panicked": false,
                "parse_ms": parse_ms,
                "error": err.to_string(),
            });
        }
        Ok(Ok(pair)) => pair,
    };

    let layout_entities: usize = doc.layouts.iter().map(|l| l.entities.len()).sum();
    let block_entities: usize = doc.blocks.values().map(|b| b.entities.len()).sum();
    let spatial_filters = doc.insert_spatial_filters.len();
    let mut ole_frames: usize = 0;
    let mut ole_vector_ok: usize = 0;
    let mut ole_raster_ok: usize = 0;
    let mut ole_empty_or_err: usize = 0;
    let mut count_ole = |ent: &xcad_dwg_sandbox::CadEntity| {
        if let CadEntityKind::Ole2Frame(ole) = &ent.kind {
            ole_frames += 1;
            if ole.has_vector_content {
                ole_vector_ok += 1;
            }
            if !ole.raster_images.is_empty() {
                ole_raster_ok += 1;
            }
            if !ole.decoded_ok {
                ole_empty_or_err += 1;
            }
        }
    };
    for layout in &doc.layouts {
        for ent in &layout.entities {
            count_ole(ent);
        }
    }
    for block in doc.blocks.values() {
        for ent in &block.entities {
            count_ole(ent);
        }
    }

    let t_vec = Instant::now();
    let vec_res = catch_unwind(AssertUnwindSafe(|| {
        vectorize_document_bundles(&doc, &VectorizeOptions::default())
    }));
    let vectorize_ms = t_vec.elapsed().as_secs_f64() * 1000.0;

    let bundles = match vec_res {
        Err(_) => {
            return json!({
                "file": rel,
                "file_bytes": file_bytes,
                "source_format": doc.source_format,
                "status": "vectorize_panic",
                "panicked": true,
                "parse_ms": parse_ms,
                "vectorize_ms": vectorize_ms,
                "layout_entities": layout_entities,
                "block_entities": block_entities,
            });
        }
        Ok(Err(err)) => {
            return json!({
                "file": rel,
                "file_bytes": file_bytes,
                "source_format": doc.source_format,
                "status": "vectorize_error",
                "panicked": false,
                "parse_ms": parse_ms,
                "vectorize_ms": vectorize_ms,
                "layout_entities": layout_entities,
                "block_entities": block_entities,
                "error": err.to_string(),
            });
        }
        Ok(Ok(bundles)) => bundles,
    };

    let mut all_bboxes_finite = true;
    let mut any_bbox_exploded = false;
    let mut total_prims: u64 = 0;
    let mut total_lines: usize = 0;
    let mut total_tris: usize = 0;
    let mut total_texts: usize = 0;
    let mut total_search_runs: usize = 0;
    let mut layout_reports = Vec::with_capacity(bundles.len());

    for b in &bundles {
        let ext = b.primary_scene.head.wcs_extents;
        let finite = ext.iter().all(|v| v.is_finite());
        let span_x = if finite {
            (ext[2] - ext[0]).abs()
        } else {
            f64::INFINITY
        };
        let span_y = if finite {
            (ext[3] - ext[1]).abs()
        } else {
            f64::INFINITY
        };
        let exploded = b.prim_count > 0
            && (!finite || span_x >= KEYHOLE_SPAN_LIMIT || span_y >= KEYHOLE_SPAN_LIMIT);

        if b.prim_count > 0 && !finite {
            all_bboxes_finite = false;
        }
        if exploded {
            any_bbox_exploded = true;
        }

        total_prims = total_prims.saturating_add(u64::from(b.prim_count));
        total_lines += b.primary_scene.lines.len();
        total_tris += b.primary_scene.tris.len();
        total_texts += b.primary_scene.texts.len();
        total_search_runs += b.search_scene.search_runs.len();

        layout_reports.push(json!({
            "name": b.name,
            "is_paper": b.is_paper,
            "prim_count": b.prim_count,
            "lines": b.primary_scene.lines.len(),
            "tris": b.primary_scene.tris.len(),
            "texts": b.primary_scene.texts.len(),
            "entities": b.primary_scene.entities.len(),
            "images": b.primary_scene.images.len(),
            "tiles": b.tiles.len(),
            "search_runs": b.search_scene.search_runs.len(),
            "bbox_wcs": ext,
            "bbox_finite": finite,
            "bbox_exploded": exploded,
            "span_x": if finite { json!(span_x) } else { Value::Null },
            "span_y": if finite { json!(span_y) } else { Value::Null },
        }));
    }

    json!({
        "file": rel,
        "file_bytes": file_bytes,
        "source_format": doc.source_format,
        "dwg_version": doc.header.version,
        "status": "ok",
        "panicked": false,
        "parse_ms": parse_ms,
        "vectorize_ms": vectorize_ms,
        "layout_count": bundles.len(),
        "layout_entities": layout_entities,
        "block_entities": block_entities,
        "spatial_filters": spatial_filters,
        "ole_frames": ole_frames,
        "ole_vector_ok": ole_vector_ok,
        "ole_raster_ok": ole_raster_ok,
        "ole_empty_or_err": ole_empty_or_err,
        "proxy_fastpath": aec_tel.proxy_fastpath,
        "native_parametric": aec_tel.native_parametric,
        "empty_by_spec": aec_tel.empty_by_spec,
        "empty_no_proxy": aec_tel.empty_no_proxy,
        "std_decoded": aec_tel.std_decoded,
        "std_zero_rem": aec_tel.std_zero_rem,
        "embedded_rasters": doc.embedded_rasters.len(),
        "total_prims": total_prims,
        "total_lines": total_lines,
        "total_tris": total_tris,
        "total_texts": total_texts,
        "total_search_runs": total_search_runs,
        "bbox_finite": all_bboxes_finite,
        "bbox_exploded": any_bbox_exploded,
        "layouts": layout_reports,
    })
}

fn main() -> ExitCode {
    let cli = match parse_args() {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("[audit_external_corpus] {msg}");
            return ExitCode::from(2);
        }
    };

    let t_total = Instant::now();
    let mut files = Vec::new();
    collect_cad_files(&cli.dir, &mut files);
    if let Some(limit) = cli.limit {
        files.truncate(limit);
    }

    let mut reports = Vec::with_capacity(files.len());
    let mut ok_files: usize = 0;
    let mut parse_errors: usize = 0;
    let mut vectorize_errors: usize = 0;
    let mut panics: usize = 0;
    let mut non_finite_bboxes: usize = 0;
    let mut exploded_bboxes: usize = 0;
    let mut total_ole_frames: usize = 0;
    let mut total_ole_vector_ok: usize = 0;
    let mut total_ole_raster_ok: usize = 0;
    let mut total_ole_empty_or_err: usize = 0;
    let mut total_proxy_fastpath: usize = 0;
    let mut total_native_parametric: usize = 0;
    let mut total_empty_by_spec: usize = 0;
    let mut total_empty_no_proxy: usize = 0;
    let mut total_std_decoded: usize = 0;
    let mut total_std_zero_rem: usize = 0;

    let expand_opts = AecExpandOptions {
        force_parametric: cli.force_parametric,
    };

    for path in &files {
        let rep = audit_single_file(&cli.dir, path, &expand_opts);
        let status = rep["status"].as_str().unwrap_or("unknown");
        if rep["panicked"].as_bool().unwrap_or(false) {
            panics += 1;
        }
        match status {
            "ok" => {
                ok_files += 1;
                if !rep["bbox_finite"].as_bool().unwrap_or(true) {
                    non_finite_bboxes += 1;
                }
                if rep["bbox_exploded"].as_bool().unwrap_or(false) {
                    exploded_bboxes += 1;
                }
                total_ole_frames += rep["ole_frames"].as_u64().unwrap_or(0) as usize;
                total_ole_vector_ok += rep["ole_vector_ok"].as_u64().unwrap_or(0) as usize;
                total_ole_raster_ok += rep["ole_raster_ok"].as_u64().unwrap_or(0) as usize;
                total_ole_empty_or_err += rep["ole_empty_or_err"].as_u64().unwrap_or(0) as usize;
                total_proxy_fastpath += rep["proxy_fastpath"].as_u64().unwrap_or(0) as usize;
                total_native_parametric += rep["native_parametric"].as_u64().unwrap_or(0) as usize;
                total_empty_by_spec += rep["empty_by_spec"].as_u64().unwrap_or(0) as usize;
                total_empty_no_proxy += rep["empty_no_proxy"].as_u64().unwrap_or(0) as usize;
                total_std_decoded += rep["std_decoded"].as_u64().unwrap_or(0) as usize;
                total_std_zero_rem += rep["std_zero_rem"].as_u64().unwrap_or(0) as usize;
            }
            "parse_error" => parse_errors += 1,
            "vectorize_error" => vectorize_errors += 1,
            _ => {}
        }
        println!(
            "[audit] {:<14} parse={:>7.1}ms vec={:>7.1}ms prims={:>8} pf={} np={} zrem={}/{} finite={} exploded={} file={}",
            status,
            rep["parse_ms"].as_f64().unwrap_or(0.0),
            rep["vectorize_ms"].as_f64().unwrap_or(0.0),
            rep["total_prims"].as_u64().unwrap_or(0),
            rep["proxy_fastpath"].as_u64().unwrap_or(0),
            rep["native_parametric"].as_u64().unwrap_or(0),
            rep["std_zero_rem"].as_u64().unwrap_or(0),
            rep["std_decoded"].as_u64().unwrap_or(0),
            rep["bbox_finite"].as_bool().unwrap_or(false),
            rep["bbox_exploded"].as_bool().unwrap_or(false),
            rep["file"].as_str().unwrap_or("")
        );
        reports.push(rep);
    }

    let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;
    let summary = json!({
        "force_parametric": cli.force_parametric,
        "total_files": files.len(),
        "ok_files": ok_files,
        "parse_errors": parse_errors,
        "vectorize_errors": vectorize_errors,
        "panics": panics,
        "non_finite_bboxes": non_finite_bboxes,
        "exploded_bboxes": exploded_bboxes,
        "ole_frames": total_ole_frames,
        "ole_vector_ok": total_ole_vector_ok,
        "ole_raster_ok": total_ole_raster_ok,
        "ole_empty_or_err": total_ole_empty_or_err,
        "proxy_fastpath": total_proxy_fastpath,
        "native_parametric": total_native_parametric,
        "empty_by_spec": total_empty_by_spec,
        "empty_no_proxy": total_empty_no_proxy,
        "std_decoded": total_std_decoded,
        "std_zero_rem": total_std_zero_rem,
        "total_ms": total_ms,
        "files": reports,
    });

    if let Some(json_path) = &cli.json_out {
        if let Some(parent) = json_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        match serde_json::to_string_pretty(&summary) {
            Ok(text) => {
                if let Err(err) = fs::write(json_path, text) {
                    eprintln!(
                        "[audit_external_corpus] failed to write {}: {err}",
                        json_path.display()
                    );
                    return ExitCode::from(1);
                }
            }
            Err(err) => {
                eprintln!("[audit_external_corpus] failed to serialize JSON: {err}");
                return ExitCode::from(1);
            }
        }
    }

    println!(
        "[audit_external_corpus] SUMMARY: mode={} total={} ok={} parse_err={} vec_err={} panics={} non_finite={} exploded={} ole_frames={} ole_vec={} ole_ras={} ole_err={} proxy_fastpath={} native_parametric={} empty_by_spec={} empty_no_proxy={} zero_rem={}/{} elapsed={:.1}ms",
        if cli.force_parametric { "force_parametric" } else { "hybrid" },
        files.len(),
        ok_files,
        parse_errors,
        vectorize_errors,
        panics,
        non_finite_bboxes,
        exploded_bboxes,
        total_ole_frames,
        total_ole_vector_ok,
        total_ole_raster_ok,
        total_ole_empty_or_err,
        total_proxy_fastpath,
        total_native_parametric,
        total_empty_by_spec,
        total_empty_no_proxy,
        total_std_zero_rem,
        total_std_decoded,
        total_ms
    );

    if panics > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
