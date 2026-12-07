//! `dhat` heap allocation count (`total_blocks`), cumulative bytes (`total_bytes`), and
//! peak live heap (`max_bytes`) profiler for `xcad-vectorizer`.
//!
//! Run with:
//!   `cargo bench -p xcad-vectorizer --bench vectorizer_heap_profile`
//! Optionally set `XCAD_BENCH_CORPUS_DIR` to profile anonymized external drawings (`corpus-<sha256_12>`).

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use sha2::{Digest, Sha256};
use std::f64::consts::FRAC_PI_4;
use std::path::{Path, PathBuf};
use xcad_dwg_sandbox::{
    parse_cad_bytes, CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchDefLine,
    CadHatchLoop, CadLayout, CadPolylineVertex, DwgSandboxConfig,
};
use xcad_vectorizer::{
    vectorize_document_bundles_with_threads, vectorize_single_layout_bundle_with_threads,
    VectorizeOptions,
};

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
    if let Ok(entries) = std::fs::read_dir(dir) {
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
                let is_cad = path.extension().and_then(|s| s.to_str()).is_some_and(|e| {
                    e.eq_ignore_ascii_case("dwg") || e.eq_ignore_ascii_case("dxf")
                });
                if is_cad {
                    out.push(path);
                }
            }
        }
    }
}

fn profile_case<F>(label: &str, f: F)
where
    F: FnOnce() -> (u64, usize),
{
    let _profiler = dhat::Profiler::builder().testing().build();
    let (prims, tiles) = f();
    let stats = dhat::HeapStats::get();
    println!(
        "[dhat] {label:<42} prims={prims:<8} tiles={tiles:<3} | total_blocks={:<9} total_bytes={:>8.2} MiB max_bytes={:>7.2} MiB",
        stats.total_blocks,
        stats.total_bytes as f64 / (1024.0 * 1024.0),
        stats.max_bytes as f64 / (1024.0 * 1024.0),
    );
}

fn main() {
    let max_t = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);

    let synth_doc = build_synthetic_hatch_doc(16, 12.0);
    let synth_opts = VectorizeOptions {
        progressive_threshold_prims: 50_000,
        ..VectorizeOptions::default()
    };

    // Warm up OnceLock static assets and thread pools outside dhat measurement windows.
    let _ = vectorize_single_layout_bundle_with_threads(&synth_doc, 0, &synth_opts, 1)
        .expect("warmup 1T");
    let _ = vectorize_single_layout_bundle_with_threads(&synth_doc, 0, &synth_opts, 4.min(max_t))
        .expect("warmup 4T");
    let _ = vectorize_single_layout_bundle_with_threads(&synth_doc, 0, &synth_opts, max_t)
        .expect("warmup maxT");

    profile_case("synthetic_16bays_progressive (1T)", || {
        let b =
            vectorize_single_layout_bundle_with_threads(&synth_doc, 0, &synth_opts, 1).expect("1T");
        (u64::from(b.prim_count), b.tiles.len())
    });

    if max_t >= 4 {
        profile_case("synthetic_16bays_progressive (4T)", || {
            let b = vectorize_single_layout_bundle_with_threads(&synth_doc, 0, &synth_opts, 4)
                .expect("4T");
            (u64::from(b.prim_count), b.tiles.len())
        });
    }

    profile_case(&format!("synthetic_16bays_progressive ({max_t}T)"), || {
        let b = vectorize_single_layout_bundle_with_threads(&synth_doc, 0, &synth_opts, max_t)
            .expect("maxT");
        (u64::from(b.prim_count), b.tiles.len())
    });

    if let Ok(corpus_dir) = std::env::var("XCAD_BENCH_CORPUS_DIR") {
        let trimmed = corpus_dir.trim();
        if !trimmed.is_empty() {
            let full_corpus = std::env::var("XCAD_DHAT_FULL_CORPUS")
                .ok()
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            let mut paths = Vec::new();
            collect_cad_files_recursive(Path::new(trimmed), &mut paths);
            paths.sort();

            let cfg = DwgSandboxConfig::default();
            let opts = VectorizeOptions::default();
            let mut seen_ids = std::collections::HashSet::new();
            for p in paths {
                if !full_corpus {
                    let Ok(meta) = std::fs::metadata(&p) else {
                        continue;
                    };
                    if meta.len() > 3_500_000 {
                        continue;
                    }
                }
                let Ok(raw) = std::fs::read(&p) else {
                    continue;
                };
                let digest = hex::encode(Sha256::digest(&raw));
                let anon_id = format!("corpus-{}", &digest[..12]);
                if !seen_ids.insert(anon_id.clone()) {
                    continue;
                }
                if let Ok(doc) = parse_cad_bytes(&raw, &cfg) {
                    drop(raw);
                    profile_case(&format!("{anon_id} (1T)"), || {
                        let bs = vectorize_document_bundles_with_threads(&doc, &opts, 1)
                            .expect("corpus 1T");
                        let p: u64 = bs.iter().map(|b| u64::from(b.prim_count)).sum();
                        let t: usize = bs.iter().map(|b| b.tiles.len()).sum();
                        (p, t)
                    });
                    profile_case(&format!("{anon_id} ({max_t}T)"), || {
                        let bs = vectorize_document_bundles_with_threads(&doc, &opts, max_t)
                            .expect("corpus maxT");
                        let p: u64 = bs.iter().map(|b| u64::from(b.prim_count)).sum();
                        let t: usize = bs.iter().map(|b| b.tiles.len()).sum();
                        (p, t)
                    });
                }
            }
        }
    }
}
