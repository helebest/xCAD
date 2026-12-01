use std::f64::consts::TAU;
use xcad_core::{unpack_order_flags, XcfScene, LINE_FLAG_HATCH_PATTERN, LINE_FLAG_LINETYPE_DASH};
use xcad_dwg_sandbox::{
    CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchLoop, CadLayout,
    CadPolylineVertex,
};
use xcad_vectorizer::{vectorize_document, vectorize_document_bundles, VectorizeOptions};

fn vtx(x: f64, y: f64, bulge: f64) -> CadPolylineVertex {
    CadPolylineVertex { x, y, bulge }
}

#[test]
fn hatch_pattern_strokes_set_hatch_flag_and_dashed_ellipse_emits_seg0_and_shallow_arc_has_tight_tile_bbox(
) {
    let mut doc = CadDocument::new("dxf");
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        is_paper: false,
        block_name: "*Model_Space".to_string(),
        tab_order: 0,
        entities: vec![
            // 1. Patterned ANSI31 Hatch
            CadEntity {
                common: CadEntityCommon {
                    handle: 1,
                    layer: "0".to_string(),
                    hatch_pattern_transform: Some((1.0, 0.0)),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Hatch {
                    is_solid: false,
                    pattern_name: "ANSI31".to_string(),
                    hatch_style: 0,
                    elevation: 0.0,
                    loops: vec![CadHatchLoop {
                        closed: true,
                        vertices: vec![
                            vtx(0.0, 0.0, 0.0),
                            vtx(20.0, 0.0, 0.0),
                            vtx(20.0, 20.0, 0.0),
                            vtx(0.0, 20.0, 0.0),
                        ],
                    }],
                    def_lines: Vec::new(),
                },
            },
            // 2. Patterned DASHED true Ellipse (non-conformal, ratio=0.5) -> must emit SEG0!
            CadEntity {
                common: CadEntityCommon {
                    handle: 2,
                    layer: "0".to_string(),
                    linetype: "DASHED".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Ellipse {
                    center: [60.0, 20.0, 0.0],
                    major_axis: [20.0, 0.0, 0.0],
                    axis_ratio: 0.5,
                    start_param: 0.0,
                    end_param: TAU,
                },
            },
            // 3. Shallow bulge arc (tiny bulge = 0.005 on 100-unit span -> huge radius ~5000, tiny swept height!)
            CadEntity {
                common: CadEntityCommon {
                    handle: 3,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    elevation: 0.0,
                    const_width: 0.0,
                    plinegen: false,
                    vertices: vec![vtx(0.0, 80.0, 0.005), vtx(100.0, 80.0, 0.0)],
                },
            },
        ],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize compact");
    let (_hdr, scene, analytic) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode_with_analytic");

    // 1. All ANSI31 hatch pattern strokes carry LINE_FLAG_HATCH_PATTERN
    let hatch_lines: Vec<_> = scene.lines.iter().filter(|l| l.entity_idx == 0).collect();
    assert!(!hatch_lines.is_empty(), "expected ANSI31 hatch lines");
    assert!(
        hatch_lines
            .iter()
            .all(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_HATCH_PATTERN) != 0),
        "every hatch pattern line must carry LINE_FLAG_HATCH_PATTERN"
    );

    // 2. Dashed true Ellipse emits dashed LIN0 AND logical SEG0 chords so it stays snappable!
    let ellipse_dashed_lin = scene.lines.iter().any(|l| {
        l.entity_idx == 1 && (unpack_order_flags(l.order_and_flags) & LINE_FLAG_LINETYPE_DASH) != 0
    });
    assert!(
        ellipse_dashed_lin,
        "expected dashed LIN0 for DASHED ellipse"
    );
    let ellipse_segs = analytic.segs.iter().filter(|s| s.entity_idx == 1).count();
    assert!(
        ellipse_segs > 0,
        "dashed non-conformal ellipse must emit logical SEG0 chords"
    );

    // 3. Progressive tile bbox for shallow bulge arc MUST be tight (height << 100, NOT ~10000!)
    let bundles = vectorize_document_bundles(
        &doc,
        &VectorizeOptions {
            progressive_threshold_prims: 1,
            ..VectorizeOptions::default()
        },
    )
    .expect("vectorize progressive");
    let (_lod_hdr, lod0) =
        XcfScene::decode(&bundles[0].primary_xcf_raw_bytes).expect("decode lod0");
    assert!(!lod0.tiles.is_empty(), "expected progressive tiles");
    for tile in &lod0.tiles {
        let height = tile.bbox_rte[3] - tile.bbox_rte[1];
        assert!(
            height < 500.0,
            "shallow bulge arc tile bbox must use swept bounds, got height {height}"
        );
    }
}
