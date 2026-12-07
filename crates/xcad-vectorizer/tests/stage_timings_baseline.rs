//! End-to-end 7-stage vectorization latency breakdown, multi-core scaling (`1T` vs `maxT`),
//! and byte-exact `XXH3-64` determinism benchmark for `xcad-vectorizer`.
//!
//! Environment overrides:
//!   - `XCAD_BENCH_CORPUS_DIR`: optional directory recursively scanned for `.dwg`/`.dxf` drawings
//!     (anonymized strictly as `corpus-<sha256_12>`; falls back to synthetic hatch bays when unset).
//!   - `XCAD_BENCH_BAYS`: number of synthetic 10.5m × 10.5m architectural hatch bays (default `16`).
//!   - `XCAD_BENCH_JSON_OUT`: optional file path to write structured JSON telemetry summary.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::f64::consts::FRAC_PI_4;
use std::path::{Path, PathBuf};
use xcad_dwg_sandbox::{
    parse_cad_bytes, CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchDefLine,
    CadHatchLoop, CadLayout, CadPolylineVertex, DwgSandboxConfig,
};
use xcad_vectorizer::{
    vectorize_single_layout_bundle_profiled, vectorize_single_layout_bundle_profiled_with_threads,
    VectorizeOptions, VectorizeStageTimings, VectorizedLayoutBundle,
};
use xxhash_rust::xxh3::xxh3_64;

fn rect_loop(x0: f64, y0: f64, x1: f64, y1: f64) -> CadHatchLoop {
    CadHatchLoop {
        closed: true,
        vertices: vec![
            CadPolylineVertex {
                x: x0,
                y: y0,
                bulge: 0.08,
            },
            CadPolylineVertex {
                x: x1,
                y: y0,
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: x1,
                y: y1,
                bulge: 0.08,
            },
            CadPolylineVertex {
                x: x0,
                y: y1,
                bulge: 0.0,
            },
        ],
    }
}

fn build_synthetic_hatch_doc(num_bays: usize, line_pitch: f64) -> CadDocument {
    let mut doc = CadDocument::new("dxf");
    let mut entities = Vec::with_capacity(num_bays);

    for idx in 0..num_bays {
        let col = (idx % 10) as f64;
        let row = (idx / 10) as f64;
        let ox = 5_000_000.0 + col * 12_000.0;
        let oy = 3_000_000.0 + row * 12_000.0;

        let loops = vec![
            rect_loop(ox, oy, ox + 10_500.0, oy + 10_500.0),
            rect_loop(ox + 1_200.0, oy + 1_200.0, ox + 2_800.0, oy + 2_800.0),
            rect_loop(ox + 7_700.0, oy + 1_200.0, ox + 9_300.0, oy + 2_800.0),
            rect_loop(ox + 1_200.0, oy + 7_700.0, ox + 2_800.0, oy + 9_300.0),
            rect_loop(ox + 7_700.0, oy + 7_700.0, ox + 9_300.0, oy + 9_300.0),
        ];

        let def_lines = vec![
            CadHatchDefLine {
                angle_rad: FRAC_PI_4,
                base_pt: [0.0, 0.0],
                offset: [0.0, line_pitch],
                dashes: Vec::new(),
            },
            CadHatchDefLine {
                angle_rad: -FRAC_PI_4,
                base_pt: [0.0, 0.0],
                offset: [0.0, line_pitch],
                dashes: Vec::new(),
            },
        ];

        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 1000 + idx as u64,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Hatch {
                is_solid: false,
                hatch_style: 0,
                elevation: 0.0,
                pattern_name: "USER".to_string(),
                loops,
                def_lines,
            },
        });
    }

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities,
    }];
    doc
}

fn collect_cad_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).expect("failed reading XCAD_BENCH_CORPUS_DIR");
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            collect_cad_files_recursive(&path, out);
        } else if ft.is_file() {
            let is_cad = path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("dwg") || e.eq_ignore_ascii_case("dxf"));
            if is_cad {
                out.push(path);
            }
        }
    }
}

fn assert_xxh3_parity(label: &str, a: &VectorizedLayoutBundle, b: &VectorizedLayoutBundle) {
    assert_eq!(
        xxh3_64(&a.primary_xcf_raw_bytes),
        xxh3_64(&b.primary_xcf_raw_bytes),
        "{label}: primary XXH3-64 mismatch"
    );
    assert_eq!(
        a.primary_xcf_raw_bytes, b.primary_xcf_raw_bytes,
        "{label}: primary bytes mismatch"
    );
    assert_eq!(
        xxh3_64(&a.search_xcf_raw_bytes),
        xxh3_64(&b.search_xcf_raw_bytes),
        "{label}: search XXH3-64 mismatch"
    );
    assert_eq!(
        a.search_xcf_raw_bytes, b.search_xcf_raw_bytes,
        "{label}: search bytes mismatch"
    );
    assert_eq!(a.tiles.len(), b.tiles.len(), "{label}: tile count mismatch");
    for (ti, (ta, tb)) in a.tiles.iter().zip(b.tiles.iter()).enumerate() {
        assert_eq!(
            ta.etag_xxh3, tb.etag_xxh3,
            "{label} tile {ti}: etag mismatch"
        );
        assert_eq!(
            xxh3_64(&ta.xcf_raw_bytes),
            xxh3_64(&tb.xcf_raw_bytes),
            "{label} tile {ti}: tile XXH3-64 mismatch"
        );
        assert_eq!(
            ta.xcf_raw_bytes, tb.xcf_raw_bytes,
            "{label} tile {ti}: tile bytes mismatch"
        );
    }
}

fn timings_to_json(t: &VectorizeStageTimings) -> Value {
    json!({
        "resource_prep_us": t.resource_prep_us,
        "expand_map_us": t.expand_map_us,
        "reduce_extents_us": t.reduce_extents_us,
        "rte_project_us": t.rte_project_us,
        "partition_us": t.partition_us,
        "sort_encode_us": t.sort_encode_us,
        "search_encode_us": t.search_encode_us,
        "total_us": t.total_us,
        "effective_threads": t.effective_threads,
        "shard_count": t.shard_count,
        "hatch_replayed_shards": t.hatch_replayed_shards,
    })
}

fn format_stage_line(prefix: &str, t: &VectorizeStageTimings) -> String {
    format!(
        "{prefix} ({}T, shards={}, hatch_replayed={}): total={:.2}ms [prep={:.2} map={:.2} reduce={:.2} rte={:.2} part={:.2} sort_enc={:.2} search={:.2}]",
        t.effective_threads,
        t.shard_count,
        t.hatch_replayed_shards,
        t.total_us as f64 / 1000.0,
        t.resource_prep_us as f64 / 1000.0,
        t.expand_map_us as f64 / 1000.0,
        t.reduce_extents_us as f64 / 1000.0,
        t.rte_project_us as f64 / 1000.0,
        t.partition_us as f64 / 1000.0,
        t.sort_encode_us as f64 / 1000.0,
        t.search_encode_us as f64 / 1000.0,
    )
}

#[test]
fn vectorization_baseline_preserves_byte_exact_determinism_and_reports_latency() {
    let bays = std::env::var("XCAD_BENCH_BAYS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(16);

    let mut report_entries: Vec<Value> = Vec::new();

    if let Ok(corpus_dir) = std::env::var("XCAD_BENCH_CORPUS_DIR") {
        let trimmed = corpus_dir.trim();
        if !trimmed.is_empty() {
            let mut paths = Vec::new();
            collect_cad_files_recursive(Path::new(trimmed), &mut paths);
            assert!(
                !paths.is_empty(),
                "XCAD_BENCH_CORPUS_DIR contained zero .dwg/.dxf drawings"
            );
            let mut sample_paths: Vec<(String, PathBuf)> = Vec::with_capacity(paths.len());
            for p in paths {
                let raw = std::fs::read(&p).expect("read corpus drawing");
                let digest = hex::encode(Sha256::digest(&raw));
                let anon_id = format!("corpus-{}", &digest[..12]);
                drop(raw);
                sample_paths.push((anon_id, p));
            }
            sample_paths.sort_by(|a, b| a.0.cmp(&b.0));
            sample_paths.dedup_by(|a, b| a.0 == b.0);

            let cfg = DwgSandboxConfig::default();
            let opts = VectorizeOptions::default();

            for (anon_id, path) in &sample_paths {
                let raw = std::fs::read(path).expect("read corpus drawing");
                let source_bytes = raw.len();
                let doc = parse_cad_bytes(&raw, &cfg)
                    .unwrap_or_else(|e| panic!("{anon_id} parse failed: {e}"));
                drop(raw);
                let layout_count = doc.layouts.len().max(1);
                let mut sum_1t_us = 0u64;
                let mut sum_par_us = 0u64;
                let mut total_prims = 0u64;
                let mut total_tiles = 0usize;
                let mut layout_reports = Vec::with_capacity(layout_count);

                for li in 0..layout_count {
                    // Warmup static assets & pool
                    let _ = vectorize_single_layout_bundle_profiled(&doc, li, &opts)
                        .unwrap_or_else(|e| panic!("{anon_id} L{li} warmup failed: {e}"));

                    let (b_1t, t_1t) =
                        vectorize_single_layout_bundle_profiled_with_threads(&doc, li, &opts, 1)
                            .unwrap_or_else(|e| panic!("{anon_id} L{li} 1T failed: {e}"));
                    let (b_par, t_par) = vectorize_single_layout_bundle_profiled(&doc, li, &opts)
                        .unwrap_or_else(|e| panic!("{anon_id} L{li} maxT failed: {e}"));

                    assert_xxh3_parity(&format!("{anon_id}_L{li}"), &b_1t, &b_par);
                    sum_1t_us = sum_1t_us.saturating_add(t_1t.total_us);
                    sum_par_us = sum_par_us.saturating_add(t_par.total_us);
                    total_prims = total_prims.saturating_add(u64::from(b_par.prim_count));
                    total_tiles += b_par.tiles.len();

                    println!(
                        "  [stage_timings] {anon_id} L{li} (prims={}, tiles={}):\n    {}\n    {}",
                        b_par.prim_count,
                        b_par.tiles.len(),
                        format_stage_line("1T ", &t_1t),
                        format_stage_line("PAR", &t_par),
                    );

                    layout_reports.push(json!({
                        "layout_idx": li,
                        "prim_count": b_par.prim_count,
                        "tile_count": b_par.tiles.len(),
                        "primary_xxh3": format!("{:016x}", xxh3_64(&b_par.primary_xcf_raw_bytes)),
                        "search_xxh3": format!("{:016x}", xxh3_64(&b_par.search_xcf_raw_bytes)),
                        "timings_1t": timings_to_json(&t_1t),
                        "timings_par": timings_to_json(&t_par),
                    }));
                }

                let s_par = sum_1t_us as f64 / sum_par_us.max(1) as f64;
                println!(
                    "[xcad-vectorizer corpus] {anon_id} layouts={layout_count} prims={total_prims} tiles={total_tiles} | 1T={:.2}ms maxT={:.2}ms S_par={s_par:.2}x",
                    sum_1t_us as f64 / 1000.0,
                    sum_par_us as f64 / 1000.0,
                );
                report_entries.push(json!({
                    "id": anon_id,
                    "source_bytes": source_bytes,
                    "layout_count": layout_count,
                    "total_prims": total_prims,
                    "total_tiles": total_tiles,
                    "total_1t_us": sum_1t_us,
                    "total_par_us": sum_par_us,
                    "s_par": s_par,
                    "layouts": layout_reports,
                }));
            }
        }
    }

    // Always exercise the synthetic progressive hatch baseline (`0 skipped` even without corpus dir).
    let opts = VectorizeOptions {
        progressive_threshold_prims: 50_000,
        ..VectorizeOptions::default()
    };
    let doc = build_synthetic_hatch_doc(bays, 12.0);
    let _ = vectorize_single_layout_bundle_profiled(&doc, 0, &opts).expect("warmup");
    let (bundle_1t, t_1t) =
        vectorize_single_layout_bundle_profiled_with_threads(&doc, 0, &opts, 1).expect("1T synth");
    let (bundle_par, t_par) =
        vectorize_single_layout_bundle_profiled(&doc, 0, &opts).expect("maxT synth");
    assert_xxh3_parity("synthetic_hatch_bays", &bundle_1t, &bundle_par);
    assert!(t_1t.total_us > 0);

    let s_par = t_1t.total_us as f64 / t_par.total_us.max(1) as f64;
    println!(
        "\n[xcad-vectorizer baseline] bays={bays} prims={} tiles={} | 1T={:.2}ms maxT={:.2}ms S_par={s_par:.2}x\n  {}\n  {}",
        bundle_par.prim_count,
        bundle_par.tiles.len(),
        t_1t.total_us as f64 / 1000.0,
        t_par.total_us as f64 / 1000.0,
        format_stage_line("1T ", &t_1t),
        format_stage_line("PAR", &t_par),
    );

    if let Ok(json_path) = std::env::var("XCAD_BENCH_JSON_OUT") {
        let payload = json!({
            "bays": bays,
            "prim_count": bundle_par.prim_count,
            "tiles": bundle_par.tiles.len(),
            "total_us": t_par.total_us,
            "total_1t_us": t_1t.total_us,
            "s_par": s_par,
            "synthetic_1t": timings_to_json(&t_1t),
            "synthetic_par": timings_to_json(&t_par),
            "corpus": report_entries,
        });
        if let Some(parent) = Path::new(&json_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(
            json_path,
            serde_json::to_string_pretty(&payload).expect("serialize json"),
        )
        .expect("write XCAD_BENCH_JSON_OUT");
    }
}
