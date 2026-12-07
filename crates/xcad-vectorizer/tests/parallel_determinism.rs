//! Four-layer concurrency correctness, golden `XXH3-64` byte-for-byte parity,
//! cross-shard state-coupling replay, `proptest` fuzzing, and 12-thread shared-pool
//! stress test suite for `xcad-vectorizer`.

use proptest::prelude::*;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::f64::consts::FRAC_PI_4;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use xcad_core::{XcfScene, XcfStreamValidator, MAX_DRAW_ORDER};
use xcad_dwg_sandbox::ir::{CadComplexLinetypeElement, CadSpatialFilter};
use xcad_dwg_sandbox::{
    parse_cad_bytes, CadBlock, CadColor, CadCustomEntity, CadDocument, CadEntity, CadEntityCommon,
    CadEntityKind, CadHatchDefLine, CadHatchLoop, CadLayer, CadLayout, CadLinetype,
    CadLinetypeElement, CadPolylineVertex, CadViewport, DwgSandboxConfig,
};
use xcad_vectorizer::{
    compress_draw_orders, vectorize_document_bundles,
    vectorize_document_bundles_with_budgets_and_threads, vectorize_document_bundles_with_threads,
    vectorize_single_layout_bundle, vectorize_single_layout_bundle_profiled_with_threads,
    vectorize_single_layout_bundle_with_batch_size_for_test,
    vectorize_single_layout_bundle_with_threads, VectorizeError, VectorizeOptions,
    VectorizedLayoutBundle, MAX_EXPANDED_BLOCKS, MAX_LAYOUT_PRIMITIVES,
};
use xxhash_rust::xxh3::xxh3_64;

const THREAD_SWEEP: &[usize] = &[1, 2, 3, 4, 7, 8, 16];

fn collect_cad_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).expect("read corpus dir");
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

fn header_xxh3_hex(bytes: &[u8]) -> String {
    let mut b = [0u8; 8];
    b.copy_from_slice(&bytes[16..24]);
    format!("{:016x}", u64::from_le_bytes(b))
}

fn frame_xxh3_hex(bytes: &[u8]) -> String {
    format!("{:016x}", xxh3_64(bytes))
}

fn validate_xcf_frame_roundtrip_and_stream(label: &str, bytes: &[u8]) {
    let (_hdr, _scene, _analytic) = XcfScene::decode_with_analytic(bytes)
        .unwrap_or_else(|e| panic!("{label}: decode failed: {e}"));
    let mut validator = XcfStreamValidator::new();
    for chunk in bytes.chunks(137) {
        validator
            .push(chunk)
            .unwrap_or_else(|e| panic!("{label}: stream push failed: {e}"));
    }
    validator
        .finish()
        .unwrap_or_else(|e| panic!("{label}: stream finish failed: {e}"));
}

fn validate_bundle_frames(label: &str, b: &VectorizedLayoutBundle) {
    validate_xcf_frame_roundtrip_and_stream(&format!("{label}/primary"), &b.primary_xcf_raw_bytes);
    validate_xcf_frame_roundtrip_and_stream(&format!("{label}/search"), &b.search_xcf_raw_bytes);
    for tile in &b.tiles {
        validate_xcf_frame_roundtrip_and_stream(
            &format!("{label}/tile_{}", tile.tile_id),
            &tile.xcf_raw_bytes,
        );
    }
}

fn assert_bundles_byte_equal(label: &str, a: &VectorizedLayoutBundle, b: &VectorizedLayoutBundle) {
    assert_eq!(a.name, b.name, "{label}: layout name mismatch");
    assert_eq!(a.is_paper, b.is_paper, "{label}: is_paper mismatch");
    assert_eq!(
        a.primary_mode, b.primary_mode,
        "{label}: primary_mode mismatch"
    );
    assert_eq!(a.prim_count, b.prim_count, "{label}: prim_count mismatch");
    assert_eq!(
        a.referenced_rasters, b.referenced_rasters,
        "{label}: referenced_rasters mismatch"
    );
    assert_eq!(
        a.primary_xcf_raw_bytes, b.primary_xcf_raw_bytes,
        "{label}: primary_xcf_raw_bytes mismatch"
    );
    assert_eq!(
        a.search_xcf_raw_bytes, b.search_xcf_raw_bytes,
        "{label}: search_xcf_raw_bytes mismatch"
    );
    assert_eq!(a.tiles.len(), b.tiles.len(), "{label}: tile count mismatch");
    for (ti, (ta, tb)) in a.tiles.iter().zip(b.tiles.iter()).enumerate() {
        assert_eq!(
            ta.tile_id, tb.tile_id,
            "{label} tile {ti}: tile_id mismatch"
        );
        assert_eq!(
            ta.hilbert_code, tb.hilbert_code,
            "{label} tile {ti}: hilbert_code mismatch"
        );
        assert_eq!(
            ta.etag_xxh3, tb.etag_xxh3,
            "{label} tile {ti}: etag_xxh3 mismatch"
        );
        assert_eq!(
            ta.xcf_raw_bytes, tb.xcf_raw_bytes,
            "{label} tile {ti}: xcf_raw_bytes mismatch"
        );
    }
}

fn assert_layout_matches_golden(
    sample_id: &str,
    layout_idx: usize,
    b: &VectorizedLayoutBundle,
    expected: &Value,
) {
    assert_eq!(
        b.primary_mode as u8,
        expected["primary_mode"].as_u64().unwrap() as u8,
        "{sample_id} layout {layout_idx} primary_mode mismatch"
    );
    assert_eq!(
        u64::from(b.prim_count),
        expected["prim_count"].as_u64().unwrap(),
        "{sample_id} layout {layout_idx} prim_count mismatch"
    );
    assert_eq!(
        b.primary_xcf_raw_bytes.len() as u64,
        expected["primary_byte_len"].as_u64().unwrap(),
        "{sample_id} layout {layout_idx} primary_byte_len mismatch"
    );
    assert_eq!(
        header_xxh3_hex(&b.primary_xcf_raw_bytes),
        expected["primary_header_xxh3"].as_str().unwrap(),
        "{sample_id} layout {layout_idx} primary_header_xxh3 mismatch"
    );
    assert_eq!(
        frame_xxh3_hex(&b.primary_xcf_raw_bytes),
        expected["primary_frame_xxh3"].as_str().unwrap(),
        "{sample_id} layout {layout_idx} primary_frame_xxh3 mismatch"
    );
    assert_eq!(
        b.search_xcf_raw_bytes.len() as u64,
        expected["search_byte_len"].as_u64().unwrap(),
        "{sample_id} layout {layout_idx} search_byte_len mismatch"
    );
    assert_eq!(
        header_xxh3_hex(&b.search_xcf_raw_bytes),
        expected["search_header_xxh3"].as_str().unwrap(),
        "{sample_id} layout {layout_idx} search_header_xxh3 mismatch"
    );
    assert_eq!(
        frame_xxh3_hex(&b.search_xcf_raw_bytes),
        expected["search_frame_xxh3"].as_str().unwrap(),
        "{sample_id} layout {layout_idx} search_frame_xxh3 mismatch"
    );
    let exp_tiles = expected["tiles"].as_array().unwrap();
    assert_eq!(
        b.tiles.len(),
        exp_tiles.len(),
        "{sample_id} layout {layout_idx} tile_count mismatch"
    );
    for (ti, (tile, exp_tile)) in b.tiles.iter().zip(exp_tiles.iter()).enumerate() {
        assert_eq!(
            tile.xcf_raw_bytes.len() as u64,
            exp_tile["byte_len"].as_u64().unwrap(),
            "{sample_id} layout {layout_idx} tile {ti} byte_len mismatch"
        );
        assert_eq!(
            format!("{:016x}", tile.etag_xxh3),
            exp_tile["etag_xxh3"].as_str().unwrap(),
            "{sample_id} layout {layout_idx} tile {ti} etag_xxh3 mismatch"
        );
        assert_eq!(
            frame_xxh3_hex(&tile.xcf_raw_bytes),
            exp_tile["frame_xxh3"].as_str().unwrap(),
            "{sample_id} layout {layout_idx} tile {ti} frame_xxh3 mismatch"
        );
    }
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

fn plain_rect_loop(x0: f64, y0: f64, x1: f64, y1: f64) -> CadHatchLoop {
    CadHatchLoop {
        closed: true,
        vertices: vec![
            CadPolylineVertex {
                x: x0,
                y: y0,
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: x1,
                y: y0,
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: x1,
                y: y1,
                bulge: 0.0,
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

fn build_synthetic_multifeature_doc() -> CadDocument {
    let mut doc = CadDocument::new("dxf");
    doc.layers = vec![
        CadLayer::default(),
        CadLayer {
            name: "WALL".to_string(),
            color: CadColor::Aci(1),
            linetype: "DASHED".to_string(),
            ..CadLayer::default()
        },
        CadLayer {
            name: "TEXT_CJK".to_string(),
            color: CadColor::Aci(3),
            ..CadLayer::default()
        },
    ];
    doc.blocks.insert(
        "UNIT_BLK".to_string(),
        CadBlock {
            name: "UNIT_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 500,
                        layer: "WALL".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [80.0, 40.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 501,
                        layer: "TEXT_CJK".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Text {
                        ins_pt: [10.0, 15.0, 0.0],
                        align_pt: [0.0, 0.0],
                        height: 5.0,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        style: "STANDARD".to_string(),
                        raw_text: "轴号A-01 建筑平面".to_string(),
                        horiz_align: 0,
                        vert_align: 0,
                    },
                },
            ],
        },
    );

    let mut model_ents = Vec::new();
    for i in 0..400 {
        let x = (i % 20) as f64 * 120.0;
        let y = (i / 20) as f64 * 120.0;
        model_ents.push(CadEntity {
            common: CadEntityCommon {
                handle: 2000 + i as u64,
                layer: "WALL".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Insert {
                block_name: "UNIT_BLK".to_string(),
                ins_pt: [x, y, 0.0],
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
    let paper_ents = vec![
        CadEntity {
            common: CadEntityCommon {
                handle: 9001,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Viewport(CadViewport {
                id: 2,
                active: true,
                paper_center: [150.0, 100.0],
                paper_size: [200.0, 120.0],
                model_target: [600.0, 600.0, 0.0],
                view_dir: [0.0, 0.0, 1.0],
                view_center_dcs: [0.0, 0.0],
                view_height_dcs: 1200.0,
                view_twist_rad: 0.0,
                status_flags: 0,
                frozen_layers: Vec::new(),
                clip_polygon: vec![[50.0, 40.0], [250.0, 40.0], [230.0, 160.0], [70.0, 160.0]],
            }),
        },
        CadEntity {
            common: CadEntityCommon {
                handle: 9002,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [0.0, 0.0, 0.0],
                end: [300.0, 0.0, 0.0],
            },
        },
    ];
    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: model_ents,
        },
        CadLayout {
            name: "Layout1".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: paper_ents,
        },
    ];
    doc
}

/// Builds a kitchen-sink CAD document exercising EVERY major vectorizer feature simultaneously:
/// - Nested `INSERT` / `MINSERT` + `$XCLIPFRAME == 2` nested `XCLIP`
/// - Complex text linetype (`GAS_LINE`)
/// - Non-solid `HATCH` with arc-bulge outer & inner holes + `WIPEOUT`
/// - Mixed CJK / SHX `TEXT` & `MTEXT` (`CHR0` + `SRH0`)
/// - Thin wide-ribbon `LwPolyline` triggering `wide_centerlines` promotion
/// - Multi-polygon `VPC0` Paper Space viewports with frozen layers
/// - Dense geometry crossing `> 300k` primitives into Hilbert sub-chunked progressive tiles
fn build_all_feature_kitchen_sink_doc(dense_bays: usize) -> CadDocument {
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 2;

    doc.layers = vec![
        CadLayer::default(),
        CadLayer {
            name: "WALL".to_string(),
            color: CadColor::Aci(1),
            linetype: "DASHED".to_string(),
            ..CadLayer::default()
        },
        CadLayer {
            name: "GAS".to_string(),
            color: CadColor::Aci(2),
            linetype: "GAS_LINE".to_string(),
            ..CadLayer::default()
        },
        CadLayer {
            name: "RIBBON".to_string(),
            color: CadColor::Aci(4),
            ..CadLayer::default()
        },
        CadLayer {
            name: "FROZEN_VP2".to_string(),
            color: CadColor::Aci(5),
            ..CadLayer::default()
        },
    ];

    // Complex text linetype (`GAS_LINE`)
    doc.linetypes.push(CadLinetype {
        name: "GAS_LINE".to_string(),
        pattern_length: 25.0,
        elements: vec![
            CadLinetypeElement {
                length: 12.0,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -5.0,
                complex_flag: 0x02,
            },
            CadLinetypeElement {
                length: 8.0,
                complex_flag: 0,
            },
        ],
    });
    doc.linetype_complex_elements.insert(
        "GAS_LINE".to_string(),
        vec![
            None,
            Some(CadComplexLinetypeElement {
                shape_number: 0,
                style_name: "STANDARD".to_string(),
                scale: 2.0,
                rotation_rad: 0.0,
                offset_x: -2.0,
                offset_y: -1.0,
                text: "GAS".to_string(),
            }),
            None,
        ],
    );

    // Inner & outer nested blocks for nested XCLIP + MINSERT
    doc.blocks.insert(
        "INNER_BLK".to_string(),
        CadBlock {
            name: "INNER_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 301,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [200.0, 200.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 302,
                        layer: "WALL".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Circle {
                        center: [100.0, 100.0, 0.0],
                        radius: 40.0,
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 303,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Text {
                        ins_pt: [20.0, 80.0, 0.0],
                        align_pt: [0.0, 0.0],
                        height: 8.0,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        style: "STANDARD".to_string(),
                        raw_text: "嵌套块Nested-ABC-建筑".to_string(),
                        horiz_align: 0,
                        vert_align: 0,
                    },
                },
            ],
        },
    );
    doc.blocks.insert(
        "OUTER_BLK".to_string(),
        CadBlock {
            name: "OUTER_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 401,
                        layer: "WALL".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Insert {
                        block_name: "INNER_BLK".to_string(),
                        ins_pt: [0.0, 0.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        rotation_rad: 0.0,
                        num_rows: 1,
                        num_cols: 1,
                        row_spacing: 0.0,
                        col_spacing: 0.0,
                        attribs: Vec::new(),
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 402,
                        layer: "FROZEN_VP2".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [0.0, 150.0, 0.0],
                        end: [200.0, 150.0, 0.0],
                    },
                },
            ],
        },
    );

    // Nested spatial filters (`$XCLIPFRAME == 2`)
    doc.insert_spatial_filters.insert(
        401,
        CadSpatialFilter {
            boundary: vec![[20.0, 20.0], [180.0, 20.0], [180.0, 180.0], [20.0, 180.0]],
            clip_enabled: true,
            inverted: false,
            ..CadSpatialFilter::default()
        },
    );
    doc.insert_spatial_filters.insert(
        5001,
        CadSpatialFilter {
            boundary: vec![[10.0, 10.0], [190.0, 10.0], [190.0, 190.0], [10.0, 190.0]],
            clip_enabled: true,
            inverted: false,
            ..CadSpatialFilter::default()
        },
    );

    let mut model_ents = Vec::new();
    // 1. Nested XCLIP insert
    model_ents.push(CadEntity {
        common: CadEntityCommon {
            handle: 5001,
            layer: "WALL".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Insert {
            block_name: "OUTER_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_rows: 1,
            num_cols: 1,
            row_spacing: 0.0,
            col_spacing: 0.0,
            attribs: Vec::new(),
        },
    });
    // 2. MINSERT array
    model_ents.push(CadEntity {
        common: CadEntityCommon {
            handle: 5002,
            layer: "WALL".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Insert {
            block_name: "INNER_BLK".to_string(),
            ins_pt: [500.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_rows: 4,
            num_cols: 4,
            row_spacing: 250.0,
            col_spacing: 250.0,
            attribs: Vec::new(),
        },
    });
    // 3. Complex text linetype lines & polylines
    for i in 0..80 {
        let y = 1200.0 + i as f64 * 15.0;
        model_ents.push(CadEntity {
            common: CadEntityCommon {
                handle: 5100 + i as u64,
                layer: "GAS".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [0.0, y, 0.0],
                end: [400.0, y, 0.0],
            },
        });
    }
    // 4. WIPEOUT + MTEXT (CJK + Latin mixed)
    model_ents.push(CadEntity {
        common: CadEntityCommon {
            handle: 5300,
            layer: "0".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Wipeout {
            boundary: vec![[50.0, 50.0], [350.0, 50.0], [350.0, 250.0], [50.0, 250.0]],
            elevation: 0.0,
        },
    });
    for i in 0..40 {
        model_ents.push(CadEntity {
            common: CadEntityCommon {
                handle: 5400 + i as u64,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::MText {
                ins_pt: [
                    600.0 + (i % 8) as f64 * 120.0,
                    1500.0 + (i / 8) as f64 * 50.0,
                    0.0,
                ],
                x_axis_dir: [1.0, 0.0, 0.0],
                height: 12.0,
                rect_width: 100.0,
                attachment: 1,
                style: "STANDARD".to_string(),
                raw_text: format!("结构说明 #{i}\\PBeam C30 ⌀25"),
            },
        });
    }
    // 5. Thin wide-ribbon polylines (width = 2.0 << layout_span / 250.0 -> wide_centerlines promotion!)
    for i in 0..80 {
        let x = 2000.0 + i as f64 * 20.0;
        model_ents.push(CadEntity {
            common: CadEntityCommon {
                handle: 5600 + i as u64,
                layer: "RIBBON".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::LwPolyline {
                closed: false,
                plinegen: true,
                elevation: 0.0,
                const_width: 2.0,
                vertices: vec![
                    CadPolylineVertex {
                        x,
                        y: 0.0,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: x + 15.0,
                        y: 300.0,
                        bulge: 0.2,
                    },
                    CadPolylineVertex {
                        x: x + 30.0,
                        y: 600.0,
                        bulge: 0.0,
                    },
                ],
            },
        });
    }
    // 6. Dense arc-hole patterned hatches driving > 300k primitives into Hilbert sub-chunked tiles
    for idx in 0..dense_bays {
        let col = (idx % 6) as f64;
        let row = (idx / 6) as f64;
        let ox = 4000.0 + col * 12_000.0;
        let oy = 4000.0 + row * 12_000.0;
        let loops = vec![
            rect_loop(ox, oy, ox + 10_500.0, oy + 10_500.0),
            rect_loop(ox + 1_500.0, oy + 1_500.0, ox + 3_500.0, oy + 3_500.0),
            rect_loop(ox + 7_000.0, oy + 7_000.0, ox + 9_000.0, oy + 9_000.0),
        ];
        let def_lines = vec![
            CadHatchDefLine {
                angle_rad: FRAC_PI_4,
                base_pt: [0.0, 0.0],
                offset: [0.0, 3.0],
                dashes: Vec::new(),
            },
            CadHatchDefLine {
                angle_rad: -FRAC_PI_4,
                base_pt: [0.0, 0.0],
                offset: [0.0, 3.0],
                dashes: Vec::new(),
            },
        ];
        model_ents.push(CadEntity {
            common: CadEntityCommon {
                handle: 7000 + idx as u64,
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

    let paper_ents = vec![
        CadEntity {
            common: CadEntityCommon {
                handle: 9501,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Viewport(CadViewport {
                id: 2,
                active: true,
                paper_center: [120.0, 100.0],
                paper_size: [180.0, 120.0],
                model_target: [800.0, 800.0, 0.0],
                view_dir: [0.0, 0.0, 1.0],
                view_center_dcs: [0.0, 0.0],
                view_height_dcs: 2400.0,
                view_twist_rad: 0.0,
                status_flags: 0,
                frozen_layers: Vec::new(),
                clip_polygon: vec![[30.0, 40.0], [210.0, 40.0], [200.0, 160.0], [40.0, 160.0]],
            }),
        },
        CadEntity {
            common: CadEntityCommon {
                handle: 9502,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Viewport(CadViewport {
                id: 3,
                active: true,
                paper_center: [340.0, 100.0],
                paper_size: [180.0, 120.0],
                model_target: [2500.0, 300.0, 0.0],
                view_dir: [0.0, 0.0, 1.0],
                view_center_dcs: [0.0, 0.0],
                view_height_dcs: 2000.0,
                view_twist_rad: 0.15,
                status_flags: 0,
                frozen_layers: vec!["FROZEN_VP2".to_string()],
                clip_polygon: vec![[250.0, 40.0], [430.0, 50.0], [420.0, 160.0], [260.0, 150.0]],
            }),
        },
        CadEntity {
            common: CadEntityCommon {
                handle: 9503,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Text {
                ins_pt: [20.0, 10.0, 0.0],
                align_pt: [0.0, 0.0],
                height: 6.0,
                rotation_rad: 0.0,
                width_factor: 1.0,
                oblique_rad: 0.0,
                style: "STANDARD".to_string(),
                raw_text: "图纸标题 Sheet A1".to_string(),
                horiz_align: 0,
                vert_align: 0,
            },
        },
    ];

    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: model_ents,
        },
        CadLayout {
            name: "SheetA1".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: paper_ents,
        },
    ];
    doc
}

#[test]
fn step2_explicit_thread_apis_byte_identical_across_1_to_16_threads() {
    let hatch_doc = build_synthetic_hatch_doc(16, 12.0);
    let prog_opts = VectorizeOptions {
        progressive_threshold_prims: 50_000,
        ..VectorizeOptions::default()
    };
    let prog_oracle = vectorize_single_layout_bundle_with_threads(&hatch_doc, 0, &prog_opts, 1)
        .expect("1T progressive oracle");
    assert!(
        !prog_oracle.tiles.is_empty(),
        "must produce progressive tiles"
    );
    for &threads in THREAD_SWEEP {
        let got = vectorize_single_layout_bundle_with_threads(&hatch_doc, 0, &prog_opts, threads)
            .expect("progressive with_threads");
        assert_bundles_byte_equal(&format!("progressive_{threads}T"), &prog_oracle, &got);
    }

    let multi_doc = build_synthetic_multifeature_doc();
    let compact_opts = VectorizeOptions::default();
    let doc_oracle = vectorize_document_bundles_with_threads(&multi_doc, &compact_opts, 1)
        .expect("1T doc oracle");
    for &threads in THREAD_SWEEP {
        let got_a = vectorize_document_bundles_with_threads(&multi_doc, &compact_opts, threads)
            .expect("doc with_threads");
        let got_b = vectorize_document_bundles_with_budgets_and_threads(
            &multi_doc,
            &compact_opts,
            MAX_LAYOUT_PRIMITIVES,
            MAX_EXPANDED_BLOCKS,
            threads,
        )
        .expect("doc with_budgets_and_threads");
        assert_eq!(doc_oracle.len(), got_a.len());
        assert_eq!(doc_oracle.len(), got_b.len());
        for (li, oracle_l) in doc_oracle.iter().enumerate() {
            assert_bundles_byte_equal(&format!("doc_L{li}_{threads}T"), oracle_l, &got_a[li]);
            assert_bundles_byte_equal(
                &format!("doc_budget_L{li}_{threads}T"),
                oracle_l,
                &got_b[li],
            );
        }
    }
}

#[test]
fn layer2_all_feature_drawing_byte_identical_across_1_to_16_threads() {
    // 15 bays at pitch 3 over 10.5k x 10.5k produces >300k prims -> ProgressiveLod0 + Hilbert sub-chunking.
    let doc = build_all_feature_kitchen_sink_doc(15);
    let opts = VectorizeOptions::default();
    let oracle = vectorize_document_bundles_with_threads(&doc, &opts, 1).expect("1T oracle");
    assert_eq!(oracle.len(), 2);
    assert!(
        oracle[0].prim_count as usize > 300_000,
        "Model layout must exceed 300k prims to exercise Hilbert sub-chunking, got {}",
        oracle[0].prim_count
    );
    assert!(
        !oracle[0].tiles.is_empty(),
        "Model layout must emit ProgressiveTile frames"
    );
    assert!(
        !oracle[1].primary_scene.viewports.is_empty()
            && !oracle[1].primary_scene.clip_verts.is_empty(),
        "Paper layout must emit multi-polygon VPC0 viewports"
    );
    assert!(
        !oracle[0].search_scene.char_boxes.is_empty(),
        "Model layout must emit CJK/SHX CHR0 boxes"
    );
    validate_bundle_frames("all_feature_model_1T", &oracle[0]);
    validate_bundle_frames("all_feature_paper_1T", &oracle[1]);

    for &threads in THREAD_SWEEP {
        let got = vectorize_document_bundles_with_threads(&doc, &opts, threads)
            .expect("all_feature with_threads");
        for (li, oracle_l) in oracle.iter().enumerate() {
            assert_bundles_byte_equal(&format!("all_feature_L{li}_{threads}T"), oracle_l, &got[li]);
        }
    }
}

#[test]
fn layer2_hatch_guard2_800k_crossing_solid_dashed_and_small_exempt() {
    // Construct a layout whose hatches cross `HATCH_LAYOUT_SEGMENT_LIMIT (800,000)` mid-shard:
    // - 11 solid-line hatches (~75k segments each -> ~825k total; shard #11 crosses 800k and falls back!)
    // - 1 Guard-1 FallbackSolid hatch (must NOT increment `cumulative_hatch_segments`)
    // - 1 dashed hatch whose `work_steps` cross 800k
    // - 2 small exempt hatches (`<= 2 * M_edges = 8` segments each) that MUST STILL emit pattern lines!
    let mut doc = CadDocument::new("dxf");
    let mut entities = Vec::new();
    let mut handle = 1000u64;

    // 11 non-solid continuous hatches: each has `E = 10_000` (`D_eff = 80_000`) and 75,000 rows -> 75,000 segments.
    // 10 * 75,000 = 750,000; 11th pushes to 825,000 > 800,000 -> triggers Guard-2 FallbackSolid!
    for i in 0..11 {
        let ox = i as f64 * 12_000.0;
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Hatch {
                is_solid: false,
                hatch_style: 0,
                elevation: 0.0,
                pattern_name: "USER".to_string(),
                loops: vec![plain_rect_loop(ox, 0.0, ox + 10_000.0, 750.0)],
                def_lines: vec![CadHatchDefLine {
                    angle_rad: 0.0,
                    base_pt: [0.0, 0.005],
                    offset: [0.0, 0.01], // 75_000 scanlines
                    dashes: Vec::new(),
                }],
            },
        });
        handle += 1;
    }

    // Guard-1 FallbackSolid hatch (> 80,000 rows -> immediate FallbackSolid, must NOT add to cum!)
    entities.push(CadEntity {
        common: CadEntityCommon {
            handle,
            layer: "0".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Hatch {
            is_solid: false,
            hatch_style: 0,
            elevation: 0.0,
            pattern_name: "USER".to_string(),
            loops: vec![plain_rect_loop(200_000.0, 0.0, 210_000.0, 1000.0)],
            def_lines: vec![CadHatchDefLine {
                angle_rad: 0.0,
                base_pt: [0.0, 0.0],
                offset: [0.0, 0.005], // 200,000 rows > 80k -> Guard 1 FallbackSolid
                dashes: Vec::new(),
            }],
        },
    });
    handle += 1;

    // Dashed hatch: 600 rows * 100 dashes = 60,000 work_steps -> 750,000 + 60,000 = 810,000 > 800,000 -> Guard-2 FallbackSolid!
    entities.push(CadEntity {
        common: CadEntityCommon {
            handle,
            layer: "0".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Hatch {
            is_solid: false,
            hatch_style: 0,
            elevation: 0.0,
            pattern_name: "USER".to_string(),
            loops: vec![plain_rect_loop(250_000.0, 0.0, 260_000.0, 600.0)],
            def_lines: vec![CadHatchDefLine {
                angle_rad: 0.0,
                base_pt: [0.0, 0.5],
                offset: [0.0, 1.0], // 600 rows * 100 dashes = 60_000 work_steps
                dashes: vec![50.0, -50.0],
            }],
        },
    });
    handle += 1;

    // Subsequent medium hatch (40,000 segments): because prior two fell back without incrementing,
    // 750,000 + 40,000 = 790,000 <= 800,000 -> MUST SUCCEED and emit pattern lines!
    entities.push(CadEntity {
        common: CadEntityCommon {
            handle,
            layer: "0".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Hatch {
            is_solid: false,
            hatch_style: 0,
            elevation: 0.0,
            pattern_name: "USER".to_string(),
            loops: vec![plain_rect_loop(300_000.0, 0.0, 310_000.0, 400.0)],
            def_lines: vec![CadHatchDefLine {
                angle_rad: 0.0,
                base_pt: [0.0, 0.005],
                offset: [0.0, 0.01], // 40_000 scanlines
                dashes: Vec::new(),
            }],
        },
    });
    handle += 1;

    // Subsequent small exempt hatches (4 segments <= 2 * 4 = 8): MUST STILL emit pattern lines!
    for j in 0..2 {
        let ox = 350_000.0 + j as f64 * 100.0;
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: handle + j as u64,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Hatch {
                is_solid: false,
                hatch_style: 0,
                elevation: 0.0,
                pattern_name: "USER".to_string(),
                loops: vec![plain_rect_loop(ox, 0.0, ox + 10.0, 10.0)],
                def_lines: vec![CadHatchDefLine {
                    angle_rad: 0.0,
                    base_pt: [0.0, 1.0],
                    offset: [0.0, 2.5], // 4 scanlines <= 2 * M_edges
                    dashes: Vec::new(),
                }],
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

    let opts = VectorizeOptions {
        progressive_threshold_prims: usize::MAX,
        ..VectorizeOptions::default()
    };
    let (oracle, t1) =
        vectorize_single_layout_bundle_profiled_with_threads(&doc, 0, &opts, 1).expect("1T hatch");
    assert_eq!(t1.hatch_replayed_shards, 0);
    assert!(
        oracle.primary_scene.tris.len() >= 6,
        "fallback solid hatches must emit TRI0 triangles"
    );
    assert!(
        oracle.primary_scene.lines.len() >= 790_008,
        "non-fallback + small exempt hatches must emit >= 790,008 lines, got {}",
        oracle.primary_scene.lines.len()
    );

    for &threads in &[2usize, 3, 4, 7, 8, 16] {
        let (got, timings) =
            vectorize_single_layout_bundle_profiled_with_threads(&doc, 0, &opts, threads)
                .expect("par hatch");
        assert!(
            timings.hatch_replayed_shards > 0,
            "threads={threads} must replay shards crossing 800k Guard-2 boundary"
        );
        assert_bundles_byte_equal(&format!("hatch_800k_{threads}T"), &oracle, &got);
    }
}

#[test]
fn layer2_draw_order_direct_and_rank_compressed_determinism() {
    // 1. Verify `compress_draw_orders` identity <= MAX_DRAW_ORDER and strict rank compression > MAX_DRAW_ORDER.
    let small_orders: Vec<u64> = (1..=500).collect();
    let small_compressed = compress_draw_orders(&small_orders);
    assert_eq!(
        small_compressed,
        small_orders.iter().map(|&v| v as u32).collect::<Vec<_>>()
    );

    let big_base = u64::from(MAX_DRAW_ORDER) + 1000;
    let big_orders = vec![big_base + 50, big_base + 10, big_base + 50, big_base + 999];
    let big_compressed = compress_draw_orders(&big_orders);
    assert_eq!(big_compressed, vec![1, 0, 1, 2]);

    // 2. Verify full pipeline determinism with mixed lines/tris/texts across `threads = 1..=16`.
    let mut doc = CadDocument::new("dxf");
    let mut entities = Vec::new();
    for i in 0..300 {
        let x = i as f64 * 10.0;
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 1 + i as u64 * 3,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [x, 0.0, 0.0],
                end: [x + 5.0, 5.0, 0.0],
            },
        });
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 2 + i as u64 * 3,
                alpha: 128, // translucent TRI0 relies strictly on draw_order sorting!
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Solid {
                elevation: 0.0,
                corners: [[x, 0.0], [x + 4.0, 0.0], [x, 4.0], [x + 4.0, 4.0]],
            },
        });
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 3 + i as u64 * 3,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Text {
                ins_pt: [x, 10.0, 0.0],
                align_pt: [0.0, 0.0],
                height: 2.0,
                rotation_rad: 0.0,
                width_factor: 1.0,
                oblique_rad: 0.0,
                style: "STANDARD".to_string(),
                raw_text: format!("注{i}"),
                horiz_align: 0,
                vert_align: 0,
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
    let opts = VectorizeOptions::default();
    let oracle = vectorize_single_layout_bundle_with_threads(&doc, 0, &opts, 1).unwrap();
    for &threads in THREAD_SWEEP {
        let got = vectorize_single_layout_bundle_with_threads(&doc, 0, &opts, threads).unwrap();
        assert_bundles_byte_equal(&format!("draw_order_{threads}T"), &oracle, &got);
    }
}

#[test]
fn layer2_multifault_budget_exceeded_exact_error_message_across_1_to_16_threads() {
    let mut doc = CadDocument::new("dxf");
    doc.blocks.insert(
        "TINY_BLK".to_string(),
        CadBlock {
            name: "TINY_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon {
                    handle: 10,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [0.0, 0.0, 0.0],
                    end: [1.0, 0.0, 0.0],
                },
            }],
        },
    );

    // Case A: Earlier shards trip `max_blocks = 5`, later fast shards trip `max_primitives = 30`.
    let mut ents_blocks_first = Vec::new();
    for i in 0..10 {
        ents_blocks_first.push(CadEntity {
            common: CadEntityCommon {
                handle: 100 + i as u64,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Insert {
                block_name: "TINY_BLK".to_string(),
                ins_pt: [i as f64 * 10.0, 0.0, 0.0],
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
    for i in 0..200 {
        ents_blocks_first.push(CadEntity {
            common: CadEntityCommon {
                handle: 500 + i as u64,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [i as f64, 0.0, 0.0],
                end: [i as f64 + 1.0, 1.0, 0.0],
            },
        });
    }
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: ents_blocks_first,
    }];

    let opts = VectorizeOptions::default();
    let oracle_err_a = vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 30, 5, 1)
        .expect_err("1T must trip max_blocks");
    assert!(
        matches!(&oracle_err_a, VectorizeError::BudgetExceeded(m) if m.contains("block expansion")),
        "expected block expansion error, got: {oracle_err_a}"
    );
    for &threads in THREAD_SWEEP {
        let got_err =
            vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 30, 5, threads)
                .expect_err("parallel must trip exact same error");
        assert_eq!(
            got_err, oracle_err_a,
            "threads={threads} returned non-deterministic BudgetExceeded error"
        );
    }

    // Case B: Earlier shards trip `max_primitives = 30`, later shards trip `max_blocks = 5`.
    let mut ents_prims_first = Vec::new();
    for i in 0..200 {
        ents_prims_first.push(CadEntity {
            common: CadEntityCommon {
                handle: 1000 + i as u64,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [i as f64, 0.0, 0.0],
                end: [i as f64 + 1.0, 1.0, 0.0],
            },
        });
    }
    for i in 0..10 {
        ents_prims_first.push(CadEntity {
            common: CadEntityCommon {
                handle: 2000 + i as u64,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Insert {
                block_name: "TINY_BLK".to_string(),
                ins_pt: [i as f64 * 10.0, 0.0, 0.0],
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
    doc.layouts[0].entities = ents_prims_first;
    let oracle_err_b = vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 30, 5, 1)
        .expect_err("1T must trip max_primitives");
    assert!(
        matches!(&oracle_err_b, VectorizeError::BudgetExceeded(m) if m.contains("primitive count")),
        "expected primitive count error, got: {oracle_err_b}"
    );
    for &threads in THREAD_SWEEP {
        let got_err =
            vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 30, 5, threads)
                .expect_err("parallel must trip exact same error");
        assert_eq!(
            got_err, oracle_err_b,
            "threads={threads} returned non-deterministic BudgetExceeded error in Case B"
        );
    }
}

#[derive(Clone, Debug)]
enum FuzzEntSpec {
    Line(f64, f64, f64, f64, u8),
    Circle(f64, f64, f64, u8),
    WidePoly(f64, f64, f64),
    Hatch(f64, f64, bool),
    Wipeout(f64, f64),
    Text(f64, f64, bool),
    Insert(f64, f64, u16),
}

fn arb_ent_spec() -> impl Strategy<Value = FuzzEntSpec> {
    prop_oneof![
        (
            -500.0f64..500.0,
            -500.0f64..500.0,
            -500.0f64..500.0,
            -500.0f64..500.0,
            0u8..3
        )
            .prop_map(|(x0, y0, x1, y1, lyr)| FuzzEntSpec::Line(x0, y0, x1, y1, lyr)),
        (-500.0f64..500.0, -500.0f64..500.0, 5.0f64..80.0, 0u8..3)
            .prop_map(|(x, y, r, lyr)| FuzzEntSpec::Circle(x, y, r, lyr)),
        (-500.0f64..500.0, -500.0f64..500.0, 0.5f64..8.0)
            .prop_map(|(x, y, w)| FuzzEntSpec::WidePoly(x, y, w)),
        (-400.0f64..400.0, -400.0f64..400.0, any::<bool>())
            .prop_map(|(x, y, solid)| FuzzEntSpec::Hatch(x, y, solid)),
        (-400.0f64..400.0, -400.0f64..400.0).prop_map(|(x, y)| FuzzEntSpec::Wipeout(x, y)),
        (-400.0f64..400.0, -400.0f64..400.0, any::<bool>())
            .prop_map(|(x, y, cjk)| FuzzEntSpec::Text(x, y, cjk)),
        (-400.0f64..400.0, -400.0f64..400.0, 1u16..=2)
            .prop_map(|(x, y, n)| FuzzEntSpec::Insert(x, y, n)),
    ]
}

fn build_fuzz_doc(specs: &[FuzzEntSpec], include_paper: bool) -> CadDocument {
    let mut doc = CadDocument::new("dxf");
    doc.layers = vec![
        CadLayer::default(),
        CadLayer {
            name: "L1".to_string(),
            color: CadColor::Aci(1),
            linetype: "DASHED".to_string(),
            ..CadLayer::default()
        },
        CadLayer {
            name: "L2".to_string(),
            color: CadColor::Aci(3),
            ..CadLayer::default()
        },
    ];
    doc.blocks.insert(
        "FUZZ_BLK".to_string(),
        CadBlock {
            name: "FUZZ_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 50,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [25.0, 15.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 51,
                        layer: "L2".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Text {
                        ins_pt: [2.0, 2.0, 0.0],
                        align_pt: [0.0, 0.0],
                        height: 3.0,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        style: "STANDARD".to_string(),
                        raw_text: "块B".to_string(),
                        horiz_align: 0,
                        vert_align: 0,
                    },
                },
            ],
        },
    );

    let layer_names = ["0", "L1", "L2"];
    let mut entities = Vec::with_capacity(specs.len());
    for (idx, sp) in specs.iter().enumerate() {
        let handle = 1000 + idx as u64;
        let ent = match *sp {
            FuzzEntSpec::Line(x0, y0, x1, y1, lyr) => CadEntity {
                common: CadEntityCommon {
                    handle,
                    layer: layer_names[(lyr % 3) as usize].to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [x0, y0, 0.0],
                    end: [x1, y1, 0.0],
                },
            },
            FuzzEntSpec::Circle(x, y, r, lyr) => CadEntity {
                common: CadEntityCommon {
                    handle,
                    layer: layer_names[(lyr % 3) as usize].to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Circle {
                    center: [x, y, 0.0],
                    radius: r,
                },
            },
            FuzzEntSpec::WidePoly(x, y, w) => CadEntity {
                common: CadEntityCommon {
                    handle,
                    layer: "L1".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: w,
                    vertices: vec![
                        CadPolylineVertex { x, y, bulge: 0.0 },
                        CadPolylineVertex {
                            x: x + 40.0,
                            y: y + 20.0,
                            bulge: 0.15,
                        },
                        CadPolylineVertex {
                            x: x + 80.0,
                            y: y + 5.0,
                            bulge: 0.0,
                        },
                    ],
                },
            },
            FuzzEntSpec::Hatch(x, y, is_solid) => CadEntity {
                common: CadEntityCommon {
                    handle,
                    layer: "L2".to_string(),
                    alpha: if is_solid { 140 } else { 255 },
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Hatch {
                    is_solid,
                    hatch_style: 0,
                    elevation: 0.0,
                    pattern_name: if is_solid {
                        "SOLID".to_string()
                    } else {
                        "USER".to_string()
                    },
                    loops: vec![plain_rect_loop(x, y, x + 60.0, y + 60.0)],
                    def_lines: if is_solid {
                        Vec::new()
                    } else {
                        vec![CadHatchDefLine {
                            angle_rad: FRAC_PI_4,
                            base_pt: [0.0, 0.0],
                            offset: [0.0, 8.0],
                            dashes: vec![4.0, -2.0],
                        }]
                    },
                },
            },
            FuzzEntSpec::Wipeout(x, y) => CadEntity {
                common: CadEntityCommon {
                    handle,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Wipeout {
                    boundary: vec![[x, y], [x + 30.0, y], [x + 30.0, y + 20.0], [x, y + 20.0]],
                    elevation: 0.0,
                },
            },
            FuzzEntSpec::Text(x, y, cjk) => CadEntity {
                common: CadEntityCommon {
                    handle,
                    layer: "L2".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Text {
                    ins_pt: [x, y, 0.0],
                    align_pt: [0.0, 0.0],
                    height: 6.0,
                    rotation_rad: 0.0,
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                    style: "STANDARD".to_string(),
                    raw_text: if cjk {
                        format!("平面图-{idx}")
                    } else {
                        format!("GRID-{idx}")
                    },
                    horiz_align: 0,
                    vert_align: 0,
                },
            },
            FuzzEntSpec::Insert(x, y, n) => CadEntity {
                common: CadEntityCommon {
                    handle,
                    layer: "L1".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Insert {
                    block_name: "FUZZ_BLK".to_string(),
                    ins_pt: [x, y, 0.0],
                    scale: [1.0, 1.0, 1.0],
                    rotation_rad: 0.0,
                    num_rows: n,
                    num_cols: n,
                    row_spacing: 30.0,
                    col_spacing: 30.0,
                    attribs: Vec::new(),
                },
            },
        };
        entities.push(ent);
    }

    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities,
    });

    if include_paper {
        doc.layouts.push(CadLayout {
            name: "Paper".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 90001,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Viewport(CadViewport {
                        id: 2,
                        active: true,
                        paper_center: [100.0, 100.0],
                        paper_size: [150.0, 100.0],
                        model_target: [0.0, 0.0, 0.0],
                        view_dir: [0.0, 0.0, 1.0],
                        view_center_dcs: [0.0, 0.0],
                        view_height_dcs: 600.0,
                        view_twist_rad: 0.0,
                        status_flags: 0,
                        frozen_layers: vec!["L1".to_string()],
                        clip_polygon: vec![
                            [25.0, 50.0],
                            [175.0, 50.0],
                            [170.0, 150.0],
                            [30.0, 150.0],
                        ],
                    }),
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 90002,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [200.0, 0.0, 0.0],
                    },
                },
            ],
        });
    }
    doc
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 16,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn layer3_proptest_random_micro_batch_and_threads_match_1t_oracle(
        specs in prop::collection::vec(arb_ent_spec(), 8..72),
        micro_batch_size in prop::sample::select(vec![1usize, 2, 5, 16, 32]),
        threads in prop::sample::select(vec![2usize, 3, 5, 8]),
        prog_thresh in prop::sample::select(vec![50usize, 10_000]),
        include_paper in any::<bool>(),
    ) {
        let doc = build_fuzz_doc(&specs, include_paper);
        let opts = VectorizeOptions {
            progressive_threshold_prims: prog_thresh,
            ..VectorizeOptions::default()
        };
        for layout_idx in 0..doc.layouts.len() {
            let (oracle, _) = vectorize_single_layout_bundle_with_batch_size_for_test(
                &doc,
                layout_idx,
                &opts,
                1,
                micro_batch_size,
            ).expect("1T fuzz oracle");
            let (got, _) = vectorize_single_layout_bundle_with_batch_size_for_test(
                &doc,
                layout_idx,
                &opts,
                threads,
                micro_batch_size,
            ).expect("parallel fuzz");
            assert_bundles_byte_equal(
                &format!("fuzz_L{layout_idx}_b{micro_batch_size}_t{threads}"),
                &oracle,
                &got,
            );
            validate_bundle_frames(
                &format!("fuzz_L{layout_idx}_b{micro_batch_size}_t{threads}"),
                &got,
            );
        }
    }
}

#[test]
fn layer4_12_concurrent_callers_shared_pool_zero_contamination() {
    let docs: Vec<Arc<(CadDocument, VectorizeOptions, Vec<VectorizedLayoutBundle>)>> = vec![
        {
            let d = build_synthetic_hatch_doc(8, 25.0);
            let o = VectorizeOptions {
                progressive_threshold_prims: 15_000,
                ..VectorizeOptions::default()
            };
            let g = vectorize_document_bundles_with_threads(&d, &o, 1).unwrap();
            Arc::new((d, o, g))
        },
        {
            let d = build_synthetic_multifeature_doc();
            let o = VectorizeOptions::default();
            let g = vectorize_document_bundles_with_threads(&d, &o, 1).unwrap();
            Arc::new((d, o, g))
        },
        {
            let d = build_all_feature_kitchen_sink_doc(2);
            let o = VectorizeOptions {
                progressive_threshold_prims: 10_000,
                ..VectorizeOptions::default()
            };
            let g = vectorize_document_bundles_with_threads(&d, &o, 1).unwrap();
            Arc::new((d, o, g))
        },
        {
            let d = build_synthetic_hatch_doc(4, 30.0);
            let o = VectorizeOptions::default();
            let g = vectorize_document_bundles_with_threads(&d, &o, 1).unwrap();
            Arc::new((d, o, g))
        },
    ];

    let mut handles = Vec::with_capacity(12);
    for worker_id in 0..12 {
        let docs_clone = docs.clone();
        handles.push(std::thread::spawn(move || {
            for round in 0..3 {
                let idx = (worker_id + round) % docs_clone.len();
                let (ref doc, ref opts, ref expected) = *docs_clone[idx];
                let got = vectorize_document_bundles(doc, opts).expect("shared-pool call");
                assert_eq!(got.len(), expected.len());
                for (li, (g, e)) in got.iter().zip(expected.iter()).enumerate() {
                    assert_bundles_byte_equal(
                        &format!("stress_w{worker_id}_r{round}_d{idx}_L{li}"),
                        e,
                        g,
                    );
                }
            }
        }));
    }
    for h in handles {
        h.join().expect("stress worker thread panicked");
    }
}

#[test]
fn p1_var_width_polyline_culled_chord_budget_parity_across_1_to_16_threads() {
    // Prefix emits 20 lines (so with `max_primitives = 25`, only 5 chords remain).
    // Later shard has an XCLIP-culled variable-width polyline with 12 non-degenerate chords
    // that emits 0 final triangles (completely outside XCLIP) yet MUST trip
    // `variable-width polyline chord count exceeded layout primitive cap (5)` on ALL threads 1..=16!
    let mut doc = CadDocument::new("dxf");
    let mut verts = Vec::new();
    for i in 0..13 {
        verts.push(CadPolylineVertex {
            x: 500.0 + i as f64 * 10.0,
            y: 500.0 + (i % 2) as f64 * 5.0,
            bulge: 0.0,
        });
    }
    doc.polyline_vertex_widths.insert(700, vec![[2.0, 6.0]; 13]);
    doc.blocks.insert(
        "CULLED_RIBBON_BLK".to_string(),
        CadBlock {
            name: "CULLED_RIBBON_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon {
                    handle: 700,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 0.0,
                    vertices: verts,
                },
            }],
        },
    );
    // Inverted XCLIP box [450..650, 450..550] covers the ribbon so 0 triangles survive clipping,
    // yet passes the AABB pre-check and builds all 12 chords against remaining primitive budget!
    doc.insert_spatial_filters.insert(
        900,
        CadSpatialFilter {
            boundary: vec![
                [450.0, 450.0],
                [650.0, 450.0],
                [650.0, 550.0],
                [450.0, 550.0],
            ],
            clip_enabled: true,
            inverted: true,
            ..CadSpatialFilter::default()
        },
    );

    let mut entities = Vec::new();
    // 70 prefix lines (> 2 * DEFAULT_MICRO_BATCH_SIZE) guarantee multi-shard parallel dispatch!
    for i in 0..70 {
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 100 + i as u64,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [i as f64 * 2.0, 0.0, 0.0],
                end: [i as f64 * 2.0 + 1.0, 10.0, 0.0],
            },
        });
    }
    // Insert with XCLIP sits in a later shard after the prefix lines.
    entities.push(CadEntity {
        common: CadEntityCommon {
            handle: 900,
            layer: "0".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Insert {
            block_name: "CULLED_RIBBON_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_rows: 1,
            num_cols: 1,
            row_spacing: 0.0,
            col_spacing: 0.0,
            attribs: Vec::new(),
        },
    });
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities,
    }];

    let opts = VectorizeOptions::default();
    // Prove this fixture genuinely executes multiple parallel shards under default options.
    let (_, probe_timings) =
        vectorize_single_layout_bundle_profiled_with_threads(&doc, 0, &opts, 4)
            .expect("unconstrained 4T probe");
    assert!(
        probe_timings.shard_count >= 3,
        "fixture must dispatch >= 3 parallel shards, got {}",
        probe_timings.shard_count
    );

    let oracle_err = vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 75, 100, 1)
        .expect_err("1T must reject culled var-width polyline exceeding remaining chord budget");
    assert!(
        matches!(&oracle_err, VectorizeError::BudgetExceeded(m) if m.contains("variable-width polyline chord count")),
        "expected chord budget error, got: {oracle_err}"
    );
    for &threads in THREAD_SWEEP {
        let got_err =
            vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 75, 100, threads)
                .expect_err("parallel must reject culled var-width polyline identically to 1T");
        assert_eq!(
            got_err, oracle_err,
            "threads={threads} var-width chord budget error mismatch"
        );
    }
}

#[test]
fn p1_concurrent_transient_var_width_chords_abort_hint_parity() {
    let mut doc = CadDocument::new("dxf");
    let mut verts = Vec::with_capacity(1_601);
    for i in 0..=1_600 {
        verts.push(CadPolylineVertex {
            x: 500.0 + i as f64 * 0.1,
            y: 500.0 + (i % 2) as f64 * 2.0,
            bulge: 0.0,
        });
    }
    doc.polyline_vertex_widths
        .insert(701, vec![[1.5, 4.5]; 1_601]);
    doc.blocks.insert(
        "TRANSIENT_CHORD_BLK".to_string(),
        CadBlock {
            name: "TRANSIENT_CHORD_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon {
                    handle: 701,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 0.0,
                    vertices: verts,
                },
            }],
        },
    );

    let mut entities = Vec::new();
    for i in 0..8usize {
        let h = 950 + i as u64;
        doc.insert_spatial_filters.insert(
            h,
            CadSpatialFilter {
                boundary: vec![
                    [450.0, 450.0],
                    [750.0, 450.0],
                    [750.0, 550.0],
                    [450.0, 550.0],
                ],
                clip_enabled: true,
                inverted: true,
                ..CadSpatialFilter::default()
            },
        );
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: h,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Insert {
                block_name: "TRANSIENT_CHORD_BLK".to_string(),
                ins_pt: [0.0, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_rows: 1,
                num_cols: 2, // MINSERT => heavy singleton shard
                row_spacing: 0.0,
                col_spacing: 0.0,
                attribs: Vec::new(),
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
    let opts = VectorizeOptions::default();

    // Case A: Exceeds per-polyline chord cap -> deterministic BudgetExceeded across 1..=16T.
    let err_1t = vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 1_200, 1_000, 1)
        .expect_err("1T must reject 1600-chord polyline at 1200 budget");
    for &threads in THREAD_SWEEP {
        let err_par =
            vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 1_200, 1_000, threads)
                .expect_err("parallel must reject identically");
        assert_eq!(
            err_par, err_1t,
            "threads={threads} transient chord err mismatch"
        );
    }

    // Case B: Each polyline fits individually (1600 <= 3000) and culls to 0 prims, while 8 workers
    // concurrently exceed 3000 transient chords -> abort hint + replay must still match 1T bit-for-bit!
    let ok_1t = vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 3_000, 1_000, 1)
        .expect("1T must succeed when transient chords drop after each polyline");
    for &threads in THREAD_SWEEP {
        let ok_par =
            vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 3_000, 1_000, threads)
                .expect("parallel must succeed identically after transient abort + replay");
        assert_bundles_byte_equal(
            &format!("transient_chord_ok_{threads}T"),
            &ok_1t[0],
            &ok_par[0],
        );
    }
}

#[test]
fn p2_wide_centerlines_layout_cap_preserved_across_shards() {
    // Construct > 60 dashed centerline candidates across >= 15 heavy MINSERT shards while keeping
    // total `SEG0` analytic records (31) and emitted triangles (0) strictly <= `max_primitives = 40`:
    //   - 1 background line sets `layout_span = 0.001` (`thin_ribbon_thresh = 4e-6`);
    //   - 10 `1x2` MINSERTs of a dashed broad ribbon (`const_width = 1e-5 >= 4e-6`, `dashes = [2e-9, -2e-9]`,
    //     clipped `x ∈ [0..2e-8]` -> 5 dashes/ribbon = 100 unpromoted `wide_centerlines`, 0 tris, 20 `SEG0`);
    //   - 5 `1x2` MINSERTs of a thin ribbon (`const_width = 1e-7 < 4e-6`, `x ∈ [0..1e-5]` -> 10 promoted
    //     `wide_centerlines`, 0 tris, 10 `SEG0`).
    // Removing the reducer's `wide_centerlines` cap would promote all 10 trailing thin ribbons (`11 != 1`)!
    let mut doc = CadDocument::new("dxf");
    doc.linetypes.push(CadLinetype {
        name: "TINY_DASH".to_string(),
        pattern_length: 1.0e-4,
        elements: vec![
            CadLinetypeElement {
                length: 5.0e-5,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -5.0e-5,
                complex_flag: 0,
            },
        ],
    });
    doc.polyline_vertex_widths.insert(2001, vec![[1.0, 1.0]; 2]);
    doc.blocks.insert(
        "BROAD_SUB_EPS_BLK".to_string(),
        CadBlock {
            name: "BROAD_SUB_EPS_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon {
                    handle: 2001,
                    layer: "0".to_string(),
                    linetype: "TINY_DASH".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 0.0,
                    vertices: vec![
                        CadPolylineVertex {
                            x: 1.0,
                            y: 5.0e-9,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 1.0 + 5.0e-4,
                            y: 5.0e-9,
                            bulge: 0.0,
                        },
                    ],
                },
            }],
        },
    );
    doc.blocks.insert(
        "THIN_SUB_EPS_BLK".to_string(),
        CadBlock {
            name: "THIN_SUB_EPS_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![CadEntity {
                common: CadEntityCommon {
                    handle: 2002,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 0.01,
                    vertices: vec![
                        CadPolylineVertex {
                            x: 2.0,
                            y: 5.0e-9,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 2.0 + 5.0e-5,
                            y: 5.0e-9,
                            bulge: 0.0,
                        },
                    ],
                },
            }],
        },
    );

    // Valid thin horizontal XCLIP slit (`area = 100.0 * 1e-8 = 1e-6 >> AREA_EPS`): every ribbon
    // straddles the slit so its clipped quad area (`5e-5 * 1e-8 = 5e-13 < AREA_EPS`) drops to
    // 0 triangles, while its centerline along `y = 5e-9` survives strictly inside the slit!
    let clip_box = vec![[0.0, 0.0], [100.0, 0.0], [100.0, 1.0e-8], [0.0, 1.0e-8]];
    let mut entities = Vec::with_capacity(16);
    entities.push(CadEntity {
        common: CadEntityCommon {
            handle: 2000,
            layer: "0".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Line {
            start: [0.0, 0.0, 0.0],
            end: [100.0, 0.0, 0.0],
        },
    });
    for i in 0..15usize {
        let h = 2100 + i as u64;
        doc.insert_spatial_filters.insert(
            h,
            CadSpatialFilter {
                boundary: clip_box.clone(),
                clip_enabled: true,
                inverted: false,
                ..CadSpatialFilter::default()
            },
        );
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: h,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Insert {
                block_name: if i < 10 {
                    "BROAD_SUB_EPS_BLK".to_string()
                } else {
                    "THIN_SUB_EPS_BLK".to_string()
                },
                ins_pt: [0.0, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_rows: 1,
                num_cols: 2, // MINSERT => heavy singleton shard
                row_spacing: 0.0,
                col_spacing: 0.0,
                attribs: Vec::new(),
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

    let opts = VectorizeOptions::default();
    // Sanity proof: unconstrained, all 10 trailing thin ribbons promote (`11` lines, `0` tris)
    // and multi-shard execution dispatches >= 15 shards.
    let (uncapped, probe_timings) =
        vectorize_single_layout_bundle_profiled_with_threads(&doc, 0, &opts, 4)
            .expect("uncapped probe");
    assert!(
        probe_timings.shard_count >= 15,
        "expected >= 15 shards, got {}",
        probe_timings.shard_count
    );
    assert_eq!(
        uncapped.primary_scene.lines.len(),
        11,
        "uncapped fixture must promote all 10 thin centerlines + 1 base line"
    );
    assert_eq!(uncapped.primary_scene.tris.len(), 0);

    // At `max_primitives = 40`, the first 40 broad dashed centerlines saturate `wide_centerlines`,
    // so the 10 trailing thin centerlines MUST be dropped identically to 1T (leaving only 1 base line!).
    let oracle = vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 40, 1_000, 1)
        .expect("1T capped wide centerlines");
    assert_eq!(
        oracle[0].primary_scene.lines.len(),
        1,
        "1T cap at 40 must drop trailing thin centerlines"
    );
    for &threads in THREAD_SWEEP {
        let got =
            vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 40, 1_000, threads)
                .expect("par capped wide centerlines");
        assert_eq!(
            got[0].primary_scene.lines.len(),
            1,
            "threads={threads} must preserve layout-wide wide_centerlines cap at 40"
        );
        assert_bundles_byte_equal(&format!("wide_cl_{threads}T"), &oracle[0], &got[0]);
    }
}

#[test]
fn p2_signed_negative_zero_extents_match_main_across_1_to_16_threads() {
    // Rust `f64::min` / `f64::max` natively preserves `-0.0 < +0.0` commutatively & associatively.
    // Verify a Paper layout whose viewport clip polygon has a true `-0.0` min_x preserves its
    // exact negative-zero bit pattern across `threads = 1..=16` (matching `main`) even when
    // parallel shards contribute `+0.0` lines.
    let mut doc = CadDocument::new("dxf");
    let mut paper_ents = Vec::with_capacity(81);
    paper_ents.push(CadEntity {
        common: CadEntityCommon {
            handle: 2999,
            layer: "0".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Viewport(CadViewport {
            id: 2,
            active: true,
            paper_center: [5.0, 5.0],
            paper_size: [10.0, 10.0],
            model_target: [0.0, 0.0, 0.0],
            view_dir: [0.0, 0.0, 1.0],
            view_center_dcs: [0.0, 0.0],
            view_height_dcs: 20.0,
            view_twist_rad: 0.0,
            status_flags: 0,
            frozen_layers: Vec::new(),
            clip_polygon: vec![[-0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [-0.0, 10.0]],
        }),
    });
    for i in 0..80usize {
        paper_ents.push(CadEntity {
            common: CadEntityCommon {
                handle: 3000 + i as u64,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [0.0, i as f64 * 0.1, 0.0],
                end: [10.0, i as f64 * 0.1 + 0.05, 0.0],
            },
        });
    }
    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: Vec::new(),
        },
        CadLayout {
            name: "SheetNegZero".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: paper_ents,
        },
    ];
    let opts = VectorizeOptions::default();
    let oracle = vectorize_single_layout_bundle_with_threads(&doc, 1, &opts, 1).unwrap();
    assert!(
        oracle.primary_scene.layouts[0].extents_f64[0].is_sign_negative(),
        "true -0.0 min_x must preserve negative-zero bit pattern matching main (got {:?})",
        oracle.primary_scene.layouts[0].extents_f64
    );
    for &threads in THREAD_SWEEP {
        let got = vectorize_single_layout_bundle_with_threads(&doc, 1, &opts, threads).unwrap();
        assert!(
            got.primary_scene.layouts[0].extents_f64[0].is_sign_negative(),
            "threads={threads} must preserve -0.0 extent sign bit"
        );
        assert_bundles_byte_equal(&format!("neg_zero_{threads}T"), &oracle, &got);
    }
}

#[test]
fn p2_hatch_wave_prefix_seeding_and_progressive_timings() {
    // 1. Verify progressive `sort_encode_us` & `expand_map_us` stage timings on 1T and 4T.
    let synth = build_synthetic_hatch_doc(16, 12.0);
    let prog_opts = VectorizeOptions {
        progressive_threshold_prims: 50_000,
        ..VectorizeOptions::default()
    };
    let (b1, t1) =
        vectorize_single_layout_bundle_profiled_with_threads(&synth, 0, &prog_opts, 1).unwrap();
    let (b4, t4) =
        vectorize_single_layout_bundle_profiled_with_threads(&synth, 0, &prog_opts, 4).unwrap();
    assert_bundles_byte_equal("prog_timings_4T", &b1, &b4);
    assert!(b4.tiles.len() >= 4);
    assert!(t4.expand_map_us > 0);
    assert!(
        t1.sort_encode_us.saturating_add(t1.search_encode_us) <= t1.total_us.saturating_add(500),
        "1T progressive sort_encode_us ({}) + search_encode_us ({}) must not double-count total_us ({})",
        t1.sort_encode_us,
        t1.search_encode_us,
        t1.total_us
    );
    assert!(
        t4.sort_encode_us <= t4.total_us.saturating_add(500),
        "4T progressive sort_encode_us ({}) must be bounded by total_us ({})",
        t4.sort_encode_us,
        t4.total_us
    );

    // 2. Multi-wave hatch crossing: 10 hatches * 75k + 1 hatch * 50k = exact 800,000 segments in
    // Wave 1 (0 Wave-1 replays!), followed by 550 lines + 6 hatches * 50k in Wave 2 (batch_size=1
    // => 567 shards, 2T wave_size=512). Wave 2 starts with `wave_prefix_hatch == 800,000`, so all
    // 6 Wave-2 hatches fall back to solid inside workers with ZERO sequential replays!
    let mut doc = CadDocument::new("dxf");
    let mut entities = Vec::new();
    let mut h = 1u64;
    for i in 0..10usize {
        let ox = i as f64 * 12_000.0;
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: h,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Hatch {
                is_solid: false,
                hatch_style: 0,
                elevation: 0.0,
                pattern_name: "USER".to_string(),
                loops: vec![plain_rect_loop(ox, 0.0, ox + 10_000.0, 750.0)],
                def_lines: vec![CadHatchDefLine {
                    angle_rad: 0.0,
                    base_pt: [0.0, 0.005],
                    offset: [0.0, 0.01], // 75,000 scanlines
                    dashes: Vec::new(),
                }],
            },
        });
        h += 1;
    }
    entities.push(CadEntity {
        common: CadEntityCommon {
            handle: h,
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Hatch {
            is_solid: false,
            hatch_style: 0,
            elevation: 0.0,
            pattern_name: "USER".to_string(),
            loops: vec![plain_rect_loop(150_000.0, 0.0, 160_000.0, 500.0)],
            def_lines: vec![CadHatchDefLine {
                angle_rad: 0.0,
                base_pt: [0.0, 0.005],
                offset: [0.0, 0.01], // 50,000 scanlines -> exact 800,000 total!
                dashes: Vec::new(),
            }],
        },
    });
    h += 1;
    for i in 0..550usize {
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: h,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [i as f64, -50.0, 0.0],
                end: [i as f64 + 1.0, -40.0, 0.0],
            },
        });
        h += 1;
    }
    for i in 0..6usize {
        let ox = (20 + i) as f64 * 12_000.0;
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: h,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Hatch {
                is_solid: false,
                hatch_style: 0,
                elevation: 0.0,
                pattern_name: "USER".to_string(),
                loops: vec![plain_rect_loop(ox, 0.0, ox + 10_000.0, 500.0)],
                def_lines: vec![CadHatchDefLine {
                    angle_rad: 0.0,
                    base_pt: [0.0, 0.005],
                    offset: [0.0, 0.01], // 50,000 scanlines -> must fallback solid in Wave 2 with 0 replays!
                    dashes: Vec::new(),
                }],
            },
        });
        h += 1;
    }
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities,
    }];
    let compact_opts = VectorizeOptions {
        progressive_threshold_prims: usize::MAX,
        ..VectorizeOptions::default()
    };
    let (oracle, _) =
        vectorize_single_layout_bundle_with_batch_size_for_test(&doc, 0, &compact_opts, 1, 1)
            .expect("1T multi-wave hatch");
    assert!(oracle.primary_scene.lines.len() >= 800_000);
    assert!(oracle.primary_scene.tris.len() >= 12);
    let (got_2t, timings_2t) =
        vectorize_single_layout_bundle_with_batch_size_for_test(&doc, 0, &compact_opts, 2, 1)
            .expect("2T multi-wave hatch");
    assert_bundles_byte_equal("hatch_wave_prefix_2T", &oracle, &got_2t);
    assert_eq!(
        timings_2t.hatch_replayed_shards, 0,
        "Wave 2 hatches must skip replay via wave_prefix_hatch seeding; got {} replays",
        timings_2t.hatch_replayed_shards
    );
}

#[test]
fn p1_incremental_budget_abort_caps_concurrent_heavy_minsert_shards() {
    let mut doc = CadDocument::new("dxf");
    doc.blocks.insert(
        "DENSE_UNIT".to_string(),
        CadBlock {
            name: "DENSE_UNIT".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: (0..25)
                .map(|i| CadEntity {
                    common: CadEntityCommon {
                        handle: 10 + i as u64,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [0.0, i as f64, 0.0],
                        end: [10.0, i as f64, 0.0],
                    },
                })
                .collect(),
        },
    );
    let entities: Vec<CadEntity> = (0..16)
        .map(|i| CadEntity {
            common: CadEntityCommon {
                handle: 500 + i as u64,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Insert {
                block_name: "DENSE_UNIT".to_string(),
                ins_pt: [i as f64 * 100.0, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_rows: 4,
                num_cols: 5,
                row_spacing: 20.0,
                col_spacing: 20.0,
                attribs: Vec::new(),
            },
        })
        .collect();
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities,
    }];
    let opts = VectorizeOptions::default();
    let oracle_err =
        vectorize_document_bundles_with_budgets_and_threads(&doc, &opts, 2_500, 10_000, 1)
            .expect_err("1T must trip primitive budget");
    for &threads in THREAD_SWEEP {
        let got = vectorize_document_bundles_with_budgets_and_threads(
            &doc, &opts, 2_500, 10_000, threads,
        )
        .expect_err("parallel must trip exact primitive budget");
        assert_eq!(
            got, oracle_err,
            "threads={threads} incremental abort mismatch"
        );
    }
}

#[test]
fn p1_bounded_wave_multi_viewport_paper_determinism() {
    let mut doc = CadDocument::new("dxf");
    let model_ents: Vec<CadEntity> = (0..240)
        .map(|i| CadEntity {
            common: CadEntityCommon {
                handle: 100 + i as u64,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [(i % 20) as f64 * 10.0, (i / 20) as f64 * 10.0, 0.0],
                end: [
                    (i % 20) as f64 * 10.0 + 8.0,
                    (i / 20) as f64 * 10.0 + 6.0,
                    0.0,
                ],
            },
        })
        .collect();
    let mut paper_ents = Vec::new();
    for vp_i in 0..6 {
        let cx = 60.0 + (vp_i % 3) as f64 * 120.0;
        let cy = 60.0 + (vp_i / 3) as f64 * 100.0;
        paper_ents.push(CadEntity {
            common: CadEntityCommon {
                handle: 5000 + vp_i as u64,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Viewport(CadViewport {
                id: 2 + vp_i as i16,
                active: true,
                paper_center: [cx, cy],
                paper_size: [100.0, 80.0],
                model_target: [100.0, 60.0, 0.0],
                view_dir: [0.0, 0.0, 1.0],
                view_center_dcs: [0.0, 0.0],
                view_height_dcs: 200.0,
                view_twist_rad: 0.0,
                status_flags: 0,
                frozen_layers: Vec::new(),
                clip_polygon: Vec::new(),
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
            name: "MultiVP".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: paper_ents,
        },
    ];
    let opts = VectorizeOptions::default();
    let (oracle, _) = vectorize_single_layout_bundle_with_batch_size_for_test(&doc, 1, &opts, 1, 1)
        .expect("1T multi-vp");
    for &threads in &[2usize, 3, 4, 8] {
        let (got, timings) =
            vectorize_single_layout_bundle_with_batch_size_for_test(&doc, 1, &opts, threads, 1)
                .expect("par multi-vp");
        assert!(timings.shard_count >= 1440);
        assert_bundles_byte_equal(&format!("wave_multivp_{threads}T"), &oracle, &got);
    }
}

#[test]
fn p2_shared_empty_proxy_stub_cache_and_single_thread_stage_timings() {
    let mut doc = CadDocument::new("dxf");
    doc.blocks.insert(
        "EMPTY_PROXY_BLK".to_string(),
        CadBlock {
            name: "EMPTY_PROXY_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 50,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::CustomProxy(CadCustomEntity {
                        dxf_class_name: "UNKNOWN_TEST_STUB".to_string(),
                        proxy_graphics: vec![0xDE, 0xAD, 0xBE, 0xEF, 0, 0, 0, 0, 1, 2, 3, 4],
                        ..CadCustomEntity::default()
                    }),
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 51,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Text {
                        ins_pt: [0.0, 0.0, 0.0],
                        align_pt: [0.0, 0.0],
                        height: 5.0,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        style: "STANDARD".to_string(),
                        raw_text: "搜索索引基准文本 SearchText-123".to_string(),
                        horiz_align: 0,
                        vert_align: 0,
                    },
                },
            ],
        },
    );
    let entities: Vec<CadEntity> = (0..120)
        .map(|i| CadEntity {
            common: CadEntityCommon {
                handle: 1000 + i as u64,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Insert {
                block_name: "EMPTY_PROXY_BLK".to_string(),
                ins_pt: [(i % 12) as f64 * 50.0, (i / 12) as f64 * 50.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_rows: 1,
                num_cols: 1,
                row_spacing: 0.0,
                col_spacing: 0.0,
                attribs: Vec::new(),
            },
        })
        .collect();
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities,
    }];
    let opts = VectorizeOptions::default();
    let (oracle, t1) =
        vectorize_single_layout_bundle_profiled_with_threads(&doc, 0, &opts, 1).unwrap();
    assert!(
        t1.sort_encode_us.saturating_add(t1.search_encode_us) <= t1.total_us.saturating_add(500),
        "1T sort_encode_us ({}) + search_encode_us ({}) must not exceed total_us ({})",
        t1.sort_encode_us,
        t1.search_encode_us,
        t1.total_us
    );
    for &threads in THREAD_SWEEP {
        let got = vectorize_single_layout_bundle_with_threads(&doc, 0, &opts, threads).unwrap();
        assert_bundles_byte_equal(&format!("empty_proxy_{threads}T"), &oracle, &got);
    }
}

#[test]
fn golden_baseline_xxh3_parity_check() {
    // 1. Cross-platform (Linux / macOS / Windows) zero-transcendental orthogonal progressive golden:
    // uses `angle_rad = 0.0`, `bulge = 0.0`, and exact dyadic coordinates so `sin_cos(0.0) == (0.0, 1.0)`
    // has zero `libm` vs MSVC `ucrtbase` rounding variance across OSes.
    {
        let mut ortho = CadDocument::new("dxf");
        let mut ortho_ents = Vec::with_capacity(64);
        for bay in 0..16usize {
            let ox = (bay % 4) as f64 * 1024.0;
            let oy = (bay / 4) as f64 * 1024.0;
            ortho_ents.push(CadEntity {
                common: CadEntityCommon {
                    handle: 100 + bay as u64,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Hatch {
                    is_solid: false,
                    hatch_style: 0,
                    elevation: 0.0,
                    pattern_name: "USER".to_string(),
                    loops: vec![plain_rect_loop(ox, oy, ox + 512.0, oy + 512.0)],
                    def_lines: vec![CadHatchDefLine {
                        angle_rad: 0.0,
                        base_pt: [0.0, 0.5],
                        offset: [0.0, 1.0],
                        dashes: Vec::new(),
                    }],
                },
            });
        }
        ortho.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: ortho_ents,
        }];
        let ortho_opts = VectorizeOptions {
            progressive_threshold_prims: 4_096,
            ..VectorizeOptions::default()
        };
        let ortho_1t =
            vectorize_single_layout_bundle_with_threads(&ortho, 0, &ortho_opts, 1).unwrap();
        assert_eq!(ortho_1t.prim_count, 8192);
        assert_eq!(ortho_1t.tiles.len(), 13);
        assert_eq!(ortho_1t.primary_xcf_raw_bytes.len(), 50416);
        assert_eq!(
            header_xxh3_hex(&ortho_1t.primary_xcf_raw_bytes),
            "aa07fa2b10854038"
        );
        assert_eq!(
            frame_xxh3_hex(&ortho_1t.primary_xcf_raw_bytes),
            "cf14437b681fba97"
        );
        assert_eq!(ortho_1t.search_xcf_raw_bytes.len(), 104);
        assert_eq!(
            frame_xxh3_hex(&ortho_1t.search_xcf_raw_bytes),
            "5b01ba98a1ea515e"
        );
        assert_eq!(ortho_1t.tiles[0].xcf_raw_bytes.len(), 16656);
        assert_eq!(
            format!("{:016x}", ortho_1t.tiles[0].etag_xxh3),
            "0635008daee0c5f5"
        );
        assert_eq!(
            frame_xxh3_hex(&ortho_1t.tiles[0].xcf_raw_bytes),
            "6d4b41878dbe99b7"
        );
        for &threads in THREAD_SWEEP {
            let got = vectorize_single_layout_bundle_with_threads(&ortho, 0, &ortho_opts, threads)
                .unwrap();
            assert_bundles_byte_equal(&format!("ortho_golden_{threads}T"), &ortho_1t, &got);
        }
    }

    // 2. Transcendental (`FRAC_PI_4` + bulge arc) synthetic progressive & multifeature fixtures:
    //    - On ALL OSes (Linux, macOS, Windows): assert 100% byte-for-byte parity across
    //      `THREAD_SWEEP` (`1..=16`) + default `maxT` against the platform's `1T` oracle.
    //    - On Unix (`glibc` / Apple `libSystem`): additionally assert exact frozen Step 0 `main`
    //      `XXH3-64` hashes (Windows MSVC `ucrtbase` `sin_cos(FRAC_PI_4)` differs by 1 ULP at
    //      `5_000_000.0`, shifting 3 scanlines on `1T` itself).
    let synth_hatch = build_synthetic_hatch_doc(16, 12.0);
    let synth_opts = VectorizeOptions {
        progressive_threshold_prims: 50_000,
        ..VectorizeOptions::default()
    };
    let hatch_1t =
        vectorize_single_layout_bundle_with_threads(&synth_hatch, 0, &synth_opts, 1).unwrap();
    assert!(hatch_1t.prim_count >= 90_000);
    assert_eq!(hatch_1t.tiles.len(), 6);
    for &threads in THREAD_SWEEP {
        let hb = vectorize_single_layout_bundle_with_threads(&synth_hatch, 0, &synth_opts, threads)
            .unwrap();
        assert_bundles_byte_equal(&format!("synth_hatch_{threads}T"), &hatch_1t, &hb);
    }
    let hatch_default = vectorize_single_layout_bundle(&synth_hatch, 0, &synth_opts).unwrap();
    assert_bundles_byte_equal("synth_hatch_default", &hatch_1t, &hatch_default);

    #[cfg(not(target_os = "windows"))]
    {
        const FROZEN_HATCH_TILES: &[(u64, &str, &str)] = &[
            (181056, "9d01f277a91239c6", "2ec13745ff4661ae"),
            (542880, "46e5008aa7821bb2", "c0471fb462329ee5"),
            (361968, "db6f56fb1818e05b", "9a192e6ee2419911"),
            (181056, "a1309fa2700caeb6", "b0a62d3ff63fc59c"),
            (361968, "4c2d5cef826e74f8", "5090724ea5d1fd66"),
            (542880, "895a6f2337e9fce0", "fa29f5fe7fe23cd2"),
        ];
        assert_eq!(hatch_1t.prim_count, 90112);
        assert_eq!(hatch_1t.primary_xcf_raw_bytes.len(), 724192);
        assert_eq!(
            header_xxh3_hex(&hatch_1t.primary_xcf_raw_bytes),
            "e59cf58468fe54f8"
        );
        assert_eq!(
            frame_xxh3_hex(&hatch_1t.primary_xcf_raw_bytes),
            "d2f4571d9aca97f2"
        );
        assert_eq!(hatch_1t.search_xcf_raw_bytes.len(), 104);
        assert_eq!(
            header_xxh3_hex(&hatch_1t.search_xcf_raw_bytes),
            "4aad8d09045f4971"
        );
        assert_eq!(
            frame_xxh3_hex(&hatch_1t.search_xcf_raw_bytes),
            "02808e9161a7555a"
        );
        for (ti, (tile, &(exp_len, exp_etag, exp_frame))) in hatch_1t
            .tiles
            .iter()
            .zip(FROZEN_HATCH_TILES.iter())
            .enumerate()
        {
            assert_eq!(tile.xcf_raw_bytes.len() as u64, exp_len, "tile {ti} len");
            assert_eq!(
                format!("{:016x}", tile.etag_xxh3),
                exp_etag,
                "tile {ti} etag"
            );
            assert_eq!(
                frame_xxh3_hex(&tile.xcf_raw_bytes),
                exp_frame,
                "tile {ti} frame"
            );
        }
    }

    let multi = build_synthetic_multifeature_doc();
    let default_opts = VectorizeOptions::default();
    let multi_1t = vectorize_document_bundles_with_threads(&multi, &default_opts, 1).unwrap();
    assert_eq!(multi_1t.len(), 2);
    for &threads in THREAD_SWEEP {
        let mb = vectorize_document_bundles_with_threads(&multi, &default_opts, threads).unwrap();
        assert_eq!(mb.len(), 2);
        assert_bundles_byte_equal(&format!("multi_L0_{threads}T"), &multi_1t[0], &mb[0]);
        assert_bundles_byte_equal(&format!("multi_L1_{threads}T"), &multi_1t[1], &mb[1]);
    }
    let multi_default = vectorize_document_bundles(&multi, &default_opts).unwrap();
    assert_bundles_byte_equal("multi_L0_default", &multi_1t[0], &multi_default[0]);
    assert_bundles_byte_equal("multi_L1_default", &multi_1t[1], &multi_default[1]);

    #[cfg(not(target_os = "windows"))]
    {
        assert_eq!(multi_1t[0].prim_count, 9200);
        assert_eq!(multi_1t[0].primary_xcf_raw_bytes.len(), 368304);
        assert_eq!(
            header_xxh3_hex(&multi_1t[0].primary_xcf_raw_bytes),
            "dfcd3d73c36a5361"
        );
        assert_eq!(
            frame_xxh3_hex(&multi_1t[0].primary_xcf_raw_bytes),
            "a16ea5be77c2d44e"
        );
        assert_eq!(multi_1t[0].search_xcf_raw_bytes.len(), 130928);
        assert_eq!(
            header_xxh3_hex(&multi_1t[0].search_xcf_raw_bytes),
            "a7af2a25804f51a4"
        );
        assert_eq!(
            frame_xxh3_hex(&multi_1t[0].search_xcf_raw_bytes),
            "15fca6bf12a35851"
        );
        assert_eq!(multi_1t[1].prim_count, 3063);
        assert_eq!(multi_1t[1].primary_xcf_raw_bytes.len(), 128344);
        assert_eq!(
            header_xxh3_hex(&multi_1t[1].primary_xcf_raw_bytes),
            "8e88bbe44fecda32"
        );
        assert_eq!(
            frame_xxh3_hex(&multi_1t[1].primary_xcf_raw_bytes),
            "4fb190c0c9a269b8"
        );
        assert_eq!(multi_1t[1].search_xcf_raw_bytes.len(), 54088);
        assert_eq!(
            header_xxh3_hex(&multi_1t[1].search_xcf_raw_bytes),
            "e6fbe9f5693da5ae"
        );
        assert_eq!(
            frame_xxh3_hex(&multi_1t[1].search_xcf_raw_bytes),
            "9d029ee7ab4766af"
        );
    }

    let Ok(golden_path) = std::env::var("XCAD_GOLDEN_BASELINE_JSON") else {
        return;
    };
    let golden_str = std::fs::read_to_string(&golden_path).expect("read XCAD_GOLDEN_BASELINE_JSON");
    let golden: Value = serde_json::from_str(&golden_str).expect("parse golden json");

    let synths = golden["synthetics"].as_array().unwrap();
    for &threads in THREAD_SWEEP {
        let hb = vectorize_single_layout_bundle_with_threads(&synth_hatch, 0, &synth_opts, threads)
            .unwrap();
        assert_layout_matches_golden(
            &format!("synthetic_hatch_16bays_progressive_{threads}T"),
            0,
            &hb,
            &synths[0]["layouts"][0],
        );
        let mb = vectorize_document_bundles_with_threads(&multi, &default_opts, threads).unwrap();
        for (i, b) in mb.iter().enumerate() {
            assert_layout_matches_golden(
                &format!("synthetic_multifeature_{threads}T"),
                i,
                b,
                &synths[1]["layouts"][i],
            );
        }
    }

    if let Ok(corpus_dir) = std::env::var("XCAD_BENCH_CORPUS_DIR") {
        let mut paths = Vec::new();
        collect_cad_files_recursive(Path::new(&corpus_dir), &mut paths);
        let mut sample_paths: Vec<(String, PathBuf)> = Vec::new();
        for p in paths {
            let raw = std::fs::read(&p).expect("read corpus file");
            let digest = hex::encode(Sha256::digest(&raw));
            let anon_id = format!("corpus-{}", &digest[..12]);
            drop(raw);
            sample_paths.push((anon_id, p));
        }
        sample_paths.sort_by(|a, b| a.0.cmp(&b.0));
        sample_paths.dedup_by(|a, b| a.0 == b.0);

        let corpus_golden = golden["corpus"].as_array().unwrap();
        assert_eq!(
            sample_paths.len(),
            corpus_golden.len(),
            "corpus file count mismatch"
        );
        let cfg = DwgSandboxConfig::default();
        for ((anon_id, path), exp_entry) in sample_paths.iter().zip(corpus_golden.iter()) {
            assert_eq!(anon_id, exp_entry["id"].as_str().unwrap());
            let raw = std::fs::read(path).expect("read corpus file");
            let doc = parse_cad_bytes(&raw, &cfg).expect("parse corpus");
            drop(raw);
            let exp_layouts = exp_entry["layouts"].as_array().unwrap();

            // Verify 100% golden parity across the full `THREAD_SWEEP` (`1..=16`) + default max threads
            for &threads in THREAD_SWEEP {
                let bs = vectorize_document_bundles_with_threads(&doc, &default_opts, threads)
                    .expect("corpus threads parity");
                assert_eq!(bs.len(), exp_layouts.len());
                for (li, (b, exp_l)) in bs.iter().zip(exp_layouts.iter()).enumerate() {
                    assert_layout_matches_golden(&format!("{anon_id}_{threads}T"), li, b, exp_l);
                }
            }

            let mut runs = Vec::new();
            let mut last = None;
            for _ in 0..3 {
                let t0 = Instant::now();
                let bs = vectorize_document_bundles(&doc, &default_opts).expect("vec");
                runs.push(t0.elapsed().as_micros() as u64);
                last = Some(bs);
            }
            runs.sort_unstable();
            let med_us = runs[1];
            let base_us = exp_entry["median_us"].as_u64().unwrap();
            let speedup = base_us as f64 / med_us.max(1) as f64;
            println!(
                "[golden-parity] {anon_id}: base={:.2}ms now={:.2}ms speedup={speedup:.2}x PASS",
                base_us as f64 / 1000.0,
                med_us as f64 / 1000.0,
            );
            let bs = last.unwrap();
            for (li, (b, exp_l)) in bs.iter().zip(exp_layouts.iter()).enumerate() {
                assert_layout_matches_golden(anon_id, li, b, exp_l);
            }
        }
    }
}
