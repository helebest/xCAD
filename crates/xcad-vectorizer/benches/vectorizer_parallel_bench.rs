//! Criterion multi-core scaling benchmarks (`1 / 2 / 4 / 8 / max` threads) for `xcad-vectorizer`:
//! - `A1_uniform_hatch_progressive`: uniform multi-bay hatch progressive tile streaming
//! - `A2_skewed_minsert_cjk_mixed`: skewed MINSERT + CJK/SHX text work-stealing load
//! - `A3_paper_multiviewport_xclip`: Paper Space multi-viewport baking with nested XCLIP
//! - `A4_compact_280k_sort_encode`: large Compact layout (parallel stable sort + SearchIndex + Raw XCF)
//! - `A5_external_corpus`: optional recursive `XCAD_BENCH_CORPUS_DIR` anonymized as `corpus-<sha256_12>`

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use sha2::{Digest, Sha256};
use std::f64::consts::FRAC_PI_4;
use std::path::{Path, PathBuf};
use xcad_dwg_sandbox::ir::CadSpatialFilter;
use xcad_dwg_sandbox::{
    parse_cad_bytes, CadBlock, CadColor, CadDocument, CadEntity, CadEntityCommon, CadEntityKind,
    CadHatchDefLine, CadHatchLoop, CadLayer, CadLayout, CadPolylineVertex, CadViewport,
    DwgSandboxConfig,
};
use xcad_vectorizer::{
    vectorize_document_bundles_with_threads, vectorize_single_layout_bundle_with_threads,
    VectorizeOptions,
};

fn thread_sweep() -> Vec<usize> {
    let max_t = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let mut ts = vec![1, 2, 4, 8, max_t];
    ts.retain(|&t| t <= max_t);
    ts.sort_unstable();
    ts.dedup();
    ts
}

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

fn build_a1_uniform_hatch_progressive(bays: usize) -> CadDocument {
    let mut doc = CadDocument::new("dxf");
    let mut entities = Vec::with_capacity(bays);
    for idx in 0..bays {
        let col = (idx % 8) as f64;
        let row = (idx / 8) as f64;
        let ox = 5_000_000.0 + col * 12_000.0;
        let oy = 3_000_000.0 + row * 12_000.0;
        let loops = vec![
            rect_loop(ox, oy, ox + 10_500.0, oy + 10_500.0),
            rect_loop(ox + 1_200.0, oy + 1_200.0, ox + 2_800.0, oy + 2_800.0),
            rect_loop(ox + 7_700.0, oy + 7_700.0, ox + 9_300.0, oy + 9_300.0),
        ];
        let def_lines = vec![
            CadHatchDefLine {
                angle_rad: FRAC_PI_4,
                base_pt: [0.0, 0.0],
                offset: [0.0, 12.0],
                dashes: Vec::new(),
            },
            CadHatchDefLine {
                angle_rad: -FRAC_PI_4,
                base_pt: [0.0, 0.0],
                offset: [0.0, 12.0],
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

fn build_a2_skewed_minsert_cjk_mixed() -> CadDocument {
    let mut doc = CadDocument::new("dxf");
    doc.layers = vec![
        CadLayer::default(),
        CadLayer {
            name: "STRUCT".to_string(),
            color: CadColor::Aci(1),
            linetype: "DASHED".to_string(),
            ..CadLayer::default()
        },
        CadLayer {
            name: "ANNOT".to_string(),
            color: CadColor::Aci(3),
            ..CadLayer::default()
        },
    ];
    let mut heavy_ents = Vec::new();
    for i in 0..24 {
        heavy_ents.push(CadEntity {
            common: CadEntityCommon {
                handle: 100 + i as u64,
                layer: "STRUCT".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [0.0, i as f64 * 4.0, 0.0],
                end: [100.0, i as f64 * 4.0 + 10.0, 0.0],
            },
        });
    }
    heavy_ents.push(CadEntity {
        common: CadEntityCommon {
            handle: 200,
            layer: "ANNOT".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Text {
            ins_pt: [5.0, 5.0, 0.0],
            align_pt: [0.0, 0.0],
            height: 4.0,
            rotation_rad: 0.0,
            width_factor: 1.0,
            oblique_rad: 0.0,
            style: "STANDARD".to_string(),
            raw_text: "梁KL-12 300x600 ⌀25".to_string(),
            horiz_align: 0,
            vert_align: 0,
        },
    });
    doc.blocks.insert(
        "HEAVY_GRID".to_string(),
        CadBlock {
            name: "HEAVY_GRID".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: heavy_ents,
        },
    );

    let mut entities = Vec::new();
    // 16 heavy MINSERT arrays interleaved with thousands of light lines
    for i in 0..16 {
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 1000 + i as u64,
                layer: "STRUCT".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Insert {
                block_name: "HEAVY_GRID".to_string(),
                ins_pt: [(i % 4) as f64 * 2500.0, (i / 4) as f64 * 2500.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_rows: 6,
                num_cols: 6,
                row_spacing: 150.0,
                col_spacing: 150.0,
                attribs: Vec::new(),
            },
        });
        for j in 0..250 {
            let x = (i * 250 + j) as f64 * 3.0;
            entities.push(CadEntity {
                common: CadEntityCommon {
                    handle: 5000 + (i * 250 + j) as u64,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [x, 0.0, 0.0],
                    end: [x + 20.0, 20.0, 0.0],
                },
            });
        }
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

fn build_a3_paper_multiviewport_xclip() -> CadDocument {
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 2;
    doc.blocks.insert(
        "PLAN_UNIT".to_string(),
        CadBlock {
            name: "PLAN_UNIT".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: (0..16)
                .map(|i| CadEntity {
                    common: CadEntityCommon {
                        handle: 300 + i as u64,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Circle {
                        center: [i as f64 * 12.0, i as f64 * 8.0, 0.0],
                        radius: 5.0,
                    },
                })
                .collect(),
        },
    );

    let mut model_ents = Vec::new();
    for i in 0..64 {
        let h = 2000 + i as u64;
        doc.insert_spatial_filters.insert(
            h,
            CadSpatialFilter {
                boundary: vec![[0.0, 0.0], [120.0, 0.0], [120.0, 90.0], [0.0, 90.0]],
                clip_enabled: true,
                inverted: false,
                ..CadSpatialFilter::default()
            },
        );
        model_ents.push(CadEntity {
            common: CadEntityCommon {
                handle: h,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Insert {
                block_name: "PLAN_UNIT".to_string(),
                ins_pt: [(i % 8) as f64 * 200.0, (i / 8) as f64 * 200.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_rows: 1,
                num_cols: 1,
                row_spacing: 0.0,
                col_spacing: 0.0,
                attribs: Vec::new(),
            },
        });
    }

    let mut paper_ents = Vec::new();
    for vp_i in 0..4 {
        let cx = 100.0 + (vp_i % 2) as f64 * 220.0;
        let cy = 100.0 + (vp_i / 2) as f64 * 150.0;
        paper_ents.push(CadEntity {
            common: CadEntityCommon {
                handle: 9000 + vp_i as u64,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Viewport(CadViewport {
                id: 2 + vp_i as i16,
                active: true,
                paper_center: [cx, cy],
                paper_size: [180.0, 120.0],
                model_target: [800.0, 800.0, 0.0],
                view_dir: [0.0, 0.0, 1.0],
                view_center_dcs: [0.0, 0.0],
                view_height_dcs: 2000.0,
                view_twist_rad: 0.0,
                status_flags: 0,
                frozen_layers: Vec::new(),
                clip_polygon: vec![
                    [cx - 90.0, cy - 60.0],
                    [cx + 90.0, cy - 60.0],
                    [cx + 80.0, cy + 60.0],
                    [cx - 80.0, cy + 60.0],
                ],
            }),
        });
    }

    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: model_ents,
        },
        CadLayout {
            name: "SheetMultiVP".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: paper_ents,
        },
    ];
    doc
}

fn build_a4_compact_280k_sort_encode() -> CadDocument {
    let mut doc = CadDocument::new("dxf");
    doc.layers = (0..16)
        .map(|i| CadLayer {
            name: format!("LYR_{i:02}"),
            color: CadColor::Aci((i as u8 % 7) + 1),
            ..CadLayer::default()
        })
        .collect();
    let mut entities = Vec::with_capacity(280_000);
    for i in 0..280_000 {
        let x = (i % 700) as f64 * 10.0;
        let y = (i / 700) as f64 * 10.0;
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 1 + i as u64,
                layer: format!("LYR_{:02}", (i * 7) % 16),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [x, y, 0.0],
                end: [x + 8.0, y + 4.0, 0.0],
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

fn bench_vectorizer_parallel(c: &mut Criterion) {
    let sweep = thread_sweep();

    // A1: Uniform hatch progressive
    {
        let doc = build_a1_uniform_hatch_progressive(16);
        let opts = VectorizeOptions {
            progressive_threshold_prims: 50_000,
            ..VectorizeOptions::default()
        };
        let mut group = c.benchmark_group("A1_uniform_hatch_progressive");
        group.sample_size(10);
        for &t in &sweep {
            group.bench_with_input(BenchmarkId::new("threads", t), &t, |b, &threads| {
                b.iter(|| {
                    vectorize_single_layout_bundle_with_threads(&doc, 0, &opts, threads)
                        .expect("A1 bench")
                });
            });
        }
        group.finish();
    }

    // A2: Skewed MINSERT + CJK mixed
    {
        let doc = build_a2_skewed_minsert_cjk_mixed();
        let opts = VectorizeOptions::default();
        let mut group = c.benchmark_group("A2_skewed_minsert_cjk_mixed");
        group.sample_size(10);
        for &t in &sweep {
            group.bench_with_input(BenchmarkId::new("threads", t), &t, |b, &threads| {
                b.iter(|| {
                    vectorize_single_layout_bundle_with_threads(&doc, 0, &opts, threads)
                        .expect("A2 bench")
                });
            });
        }
        group.finish();
    }

    // A3: Paper Space multi-viewport + XCLIP
    {
        let doc = build_a3_paper_multiviewport_xclip();
        let opts = VectorizeOptions::default();
        let mut group = c.benchmark_group("A3_paper_multiviewport_xclip");
        group.sample_size(10);
        for &t in &sweep {
            group.bench_with_input(BenchmarkId::new("threads", t), &t, |b, &threads| {
                b.iter(|| {
                    vectorize_single_layout_bundle_with_threads(&doc, 1, &opts, threads)
                        .expect("A3 bench")
                });
            });
        }
        group.finish();
    }

    // A4: Compact 280k sort + encode
    {
        let doc = build_a4_compact_280k_sort_encode();
        let opts = VectorizeOptions::default();
        let mut group = c.benchmark_group("A4_compact_280k_sort_encode");
        group.sample_size(10);
        for &t in &sweep {
            group.bench_with_input(BenchmarkId::new("threads", t), &t, |b, &threads| {
                b.iter(|| {
                    vectorize_single_layout_bundle_with_threads(&doc, 0, &opts, threads)
                        .expect("A4 bench")
                });
            });
        }
        group.finish();
    }

    // A5: External corpus (recursive, anonymized `corpus-<sha256_12>`)
    if let Ok(corpus_dir) = std::env::var("XCAD_BENCH_CORPUS_DIR") {
        let trimmed = corpus_dir.trim();
        if !trimmed.is_empty() {
            let mut paths = Vec::new();
            collect_cad_files_recursive(Path::new(trimmed), &mut paths);
            let mut sample_paths: Vec<(String, PathBuf)> = Vec::new();
            for p in paths {
                if let Ok(raw) = std::fs::read(&p) {
                    let digest = hex::encode(Sha256::digest(&raw));
                    let anon_id = format!("corpus-{}", &digest[..12]);
                    drop(raw);
                    sample_paths.push((anon_id, p));
                }
            }
            sample_paths.sort_by(|a, b| a.0.cmp(&b.0));
            sample_paths.dedup_by(|a, b| a.0 == b.0);

            let cfg = DwgSandboxConfig::default();
            let opts = VectorizeOptions::default();
            let mut group = c.benchmark_group("A5_external_corpus");
            group.sample_size(10);
            for (anon_id, path) in &sample_paths {
                let Ok(raw) = std::fs::read(path) else {
                    continue;
                };
                let parsed = parse_cad_bytes(&raw, &cfg);
                drop(raw);
                if let Ok(doc) = parsed {
                    for &t in &sweep {
                        group.bench_with_input(BenchmarkId::new(anon_id, t), &t, |b, &threads| {
                            b.iter(|| {
                                vectorize_document_bundles_with_threads(&doc, &opts, threads)
                                    .expect("A5 corpus bench")
                            });
                        });
                    }
                }
            }
            group.finish();
        }
    }
}

criterion_group!(benches, bench_vectorizer_parallel);
criterion_main!(benches);
