use std::f64::consts::{FRAC_PI_2, PI, TAU};
use xcad_core::{
    unpack_order_flags, XcfMode, XcfScene, ARC_FLAG_FULL_CIRCLE, LINE_FLAG_ARC_TESSELLATION,
    LINE_FLAG_LINETYPE_DASH, RING_FLAG_HAS_HOLES, RING_FLAG_IS_HATCH,
};
use xcad_dwg_sandbox::{
    CadBlock, CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchLoop, CadLayout,
    CadLinetype, CadLinetypeElement, CadPolylineVertex,
};
use xcad_vectorizer::{vectorize_document, vectorize_document_bundles, VectorizeOptions};

#[test]
fn conformal_arcs_emit_arc0_and_handle_mirrored_and_non_uniform_blocks() {
    let mut doc = CadDocument::new("dxf");

    // Block containing a 90-degree arc from 0 to PI/2 centered at (0, 0), radius 10.
    let mut door_block = CadBlock {
        name: "DOOR_ARC".to_string(),
        base_pt: [0.0; 3],
        entities: Vec::new(),
    };
    door_block.entities.push(CadEntity {
        common: CadEntityCommon {
            handle: 100,
            layer: "0".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Arc {
            center: [0.0, 0.0, 0.0],
            radius: 10.0,
            start_angle_rad: 0.0,
            end_angle_rad: FRAC_PI_2,
        },
    });
    doc.blocks.insert("DOOR_ARC".to_string(), door_block);

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        is_paper: false,
        block_name: "*Model_Space".to_string(),
        tab_order: 0,
        entities: vec![
            // 1. Conformal full circle at (50, 20), R = 15.
            CadEntity {
                common: CadEntityCommon {
                    handle: 1,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Circle {
                    center: [50.0, 20.0, 0.0],
                    radius: 15.0,
                },
            },
            // 2. Mirrored INSERT (sx = -1, sy = 1) at (100, 0): arc starts at angle PI and sweeps -PI/2 (to PI/2)!
            CadEntity {
                common: CadEntityCommon {
                    handle: 2,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Insert {
                    block_name: "DOOR_ARC".to_string(),
                    ins_pt: [100.0, 0.0, 0.0],
                    scale: [-1.0, 1.0, 1.0],
                    rotation_rad: 0.0,
                    num_cols: 1,
                    num_rows: 1,
                    col_spacing: 0.0,
                    row_spacing: 0.0,
                    attribs: Vec::new(),
                },
            },
            // 3. Non-uniform INSERT (sx = 2, sy = 1) at (200, 0): NOT conformal -> must NOT emit ARC0!
            CadEntity {
                common: CadEntityCommon {
                    handle: 3,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Insert {
                    block_name: "DOOR_ARC".to_string(),
                    ins_pt: [200.0, 0.0, 0.0],
                    scale: [2.0, 1.0, 1.0],
                    rotation_rad: 0.0,
                    num_cols: 1,
                    num_rows: 1,
                    col_spacing: 0.0,
                    row_spacing: 0.0,
                    attribs: Vec::new(),
                },
            },
        ],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize_document must succeed");
    assert_eq!(layouts.len(), 1);
    let (_hdr, scene, analytic) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes)
        .expect("decode_with_analytic must succeed");

    // Exactly 2 conformal arcs: the circle + the mirrored door arc (non-uniform block excluded).
    assert_eq!(analytic.arcs.len(), 2, "got arcs: {:?}", analytic.arcs);

    let origin = scene.head.origin_f64;
    let circle_arc = analytic
        .arcs
        .iter()
        .find(|a| (a.flags & ARC_FLAG_FULL_CIRCLE) != 0)
        .expect("full circle ARC0 missing");
    assert!((circle_arc.center_rel_f64[0] + origin[0] - 50.0).abs() < 1e-9);
    assert!((circle_arc.center_rel_f64[1] + origin[1] - 20.0).abs() < 1e-9);
    assert!((circle_arc.radius_f64 - 15.0).abs() < 1e-9);
    assert!((circle_arc.sweep_angle_rad.abs() - TAU).abs() < 1e-9);

    let mirror_arc = analytic
        .arcs
        .iter()
        .find(|a| (a.flags & ARC_FLAG_FULL_CIRCLE) == 0)
        .expect("mirrored door ARC0 missing");
    assert!((mirror_arc.center_rel_f64[0] + origin[0] - 100.0).abs() < 1e-9);
    assert!((mirror_arc.center_rel_f64[1] + origin[1] - 0.0).abs() < 1e-9);
    assert!((mirror_arc.radius_f64 - 10.0).abs() < 1e-9);
    assert!(
        (mirror_arc.start_angle_rad - PI).abs() < 1e-9,
        "mirrored start_angle_rad should be PI, got {}",
        mirror_arc.start_angle_rad
    );
    assert!(
        (mirror_arc.sweep_angle_rad + FRAC_PI_2).abs() < 1e-9,
        "mirrored sweep_angle_rad should be -PI/2, got {}",
        mirror_arc.sweep_angle_rad
    );

    // Conformal circle & mirrored arc chords carry LINE_FLAG_ARC_TESSELLATION,
    // while the non-uniform block's chords do NOT carry LINE_FLAG_ARC_TESSELLATION.
    let tagged_count = scene
        .lines
        .iter()
        .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_ARC_TESSELLATION) != 0)
        .count();
    let untagged_count = scene
        .lines
        .iter()
        .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_ARC_TESSELLATION) == 0)
        .count();
    assert!(tagged_count > 0, "conformal arc chords must be tagged");
    assert!(
        untagged_count > 0,
        "non-conformal scaled arc chords must NOT be tagged"
    );
}

#[test]
fn patterned_linetypes_and_wide_lwpolylines_emit_seg0_and_arc0_without_polluting_lin0() {
    let mut doc = CadDocument::new("dxf");
    doc.linetypes.push(CadLinetype {
        name: "DASHED".to_string(),
        pattern_length: 10.0,
        elements: vec![
            CadLinetypeElement {
                length: 5.0,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -5.0,
                complex_flag: 0,
            },
        ],
    });

    // Case A: patterned Line (0,0) -> (100,0)
    doc.layouts = vec![
        CadLayout {
            name: "Patterned".to_string(),
            is_paper: false,
            block_name: "*Model_Space".to_string(),
            tab_order: 0,
            entities: vec![CadEntity {
                common: CadEntityCommon {
                    handle: 10,
                    layer: "0".to_string(),
                    linetype: "DASHED".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [0.0, 0.0, 0.0],
                    end: [100.0, 0.0, 0.0],
                },
            }],
        },
        // Case B: wide LwPolyline (const_width = 4.0) with 1 straight edge + 1 semicircular bulge
        CadLayout {
            name: "WidePoly".to_string(),
            is_paper: true,
            block_name: "*Paper_Space".to_string(),
            tab_order: 1,
            entities: vec![CadEntity {
                common: CadEntityCommon {
                    handle: 11,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 4.0,
                    vertices: vec![
                        CadPolylineVertex {
                            x: 0.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 40.0,
                            y: 0.0,
                            bulge: 1.0, // semicircle from (40,0) to (40,20), center (40,10), R=10
                        },
                        CadPolylineVertex {
                            x: 40.0,
                            y: 20.0,
                            bulge: 0.0,
                        },
                    ],
                },
            }],
        },
    ];

    let layouts = vectorize_document(&doc).expect("vectorize_document must succeed");
    assert_eq!(layouts.len(), 2);

    // Check Case A: DASHED line
    let (_h0, s0, a0) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    assert!(s0.lines.len() >= 5, "DASHED line should expand into dashes");
    assert!(
        s0.lines
            .iter()
            .all(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_LINETYPE_DASH) != 0),
        "all visual dash segments must carry LINE_FLAG_LINETYPE_DASH"
    );
    assert_eq!(a0.segs.len(), 1, "DASHED line must emit 1 logical SEG0");
    let ox0 = s0.head.origin_f64[0] as f32;
    let oy0 = s0.head.origin_f64[1] as f32;
    assert!((a0.segs[0].p0_rte[0] + ox0 - 0.0).abs() < 1e-3);
    assert!((a0.segs[0].p1_rte[0] + ox0 - 100.0).abs() < 1e-3);
    assert!((a0.segs[0].p0_rte[1] + oy0).abs() < 1e-3);

    // Check Case B: wide LwPolyline keeps LIN0 empty, emits 1 SEG0 + 1 ARC0!
    let (_h1, s1, a1) = XcfScene::decode_with_analytic(&layouts[1].xcf_raw_bytes).unwrap();
    assert!(
        s1.lines.is_empty(),
        "wide LwPolyline MUST keep LIN0 empty (pure visual TRI0)"
    );
    assert!(!s1.tris.is_empty());
    assert_eq!(
        a1.segs.len(),
        1,
        "wide LwPolyline straight edge must emit 1 SEG0"
    );
    assert_eq!(
        a1.arcs.len(),
        1,
        "wide LwPolyline conformal bulge must emit 1 ARC0"
    );
    assert!((a1.arcs[0].radius_f64 - 10.0).abs() < 1e-9);
    assert!((a1.arcs[0].sweep_angle_rad - PI).abs() < 1e-9);
}

fn rect_loop(x0: f64, y0: f64, x1: f64, y1: f64) -> CadHatchLoop {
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

#[test]
fn closed_regions_emit_exact_rng0_for_bulge_circle_ellipse_and_hatch_styles() {
    let mut doc = CadDocument::new("dxf");
    let hatch_loops = vec![
        rect_loop(0.0, 0.0, 100.0, 100.0), // 10000
        rect_loop(20.0, 20.0, 80.0, 80.0), // 3600
        rect_loop(40.0, 40.0, 60.0, 60.0), // 400
    ];

    doc.layouts = vec![CadLayout {
        name: "Regions".to_string(),
        is_paper: false,
        block_name: "*Model_Space".to_string(),
        tab_order: 0,
        entities: vec![
            // 1. Closed LwPolyline: 20x10 rect with outward semicircle bulge on right edge (10 units)
            CadEntity {
                common: CadEntityCommon {
                    handle: 1,
                    layer: "0".into(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::LwPolyline {
                    closed: true,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 0.0,
                    vertices: vec![
                        CadPolylineVertex {
                            x: 0.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 20.0,
                            y: 0.0,
                            bulge: 1.0,
                        },
                        CadPolylineVertex {
                            x: 20.0,
                            y: 10.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 0.0,
                            y: 10.0,
                            bulge: 0.0,
                        },
                    ],
                },
            },
            // 2. Conformal Circle R=10
            CadEntity {
                common: CadEntityCommon {
                    handle: 2,
                    layer: "0".into(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Circle {
                    center: [200.0, 0.0, 0.0],
                    radius: 10.0,
                },
            },
            // 3. Closed Ellipse a=20, b=10
            CadEntity {
                common: CadEntityCommon {
                    handle: 3,
                    layer: "0".into(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Ellipse {
                    center: [300.0, 0.0, 0.0],
                    major_axis: [20.0, 0.0, 0.0],
                    axis_ratio: 0.5,
                    start_param: 0.0,
                    end_param: TAU,
                },
            },
            // 4. Hatch style 0 (Normal / OddEven): 10000 - 3600 + 400 = 6800
            CadEntity {
                common: CadEntityCommon {
                    handle: 4,
                    layer: "0".into(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Hatch {
                    is_solid: true,
                    hatch_style: 0,
                    elevation: 0.0,
                    pattern_name: "SOLID".into(),
                    loops: hatch_loops.clone(),
                    def_lines: Vec::new(),
                },
            },
            // 5. Hatch style 1 (Outer): 10000 - 3600 = 6400
            CadEntity {
                common: CadEntityCommon {
                    handle: 5,
                    layer: "0".into(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Hatch {
                    is_solid: true,
                    hatch_style: 1,
                    elevation: 0.0,
                    pattern_name: "SOLID".into(),
                    loops: hatch_loops.clone(),
                    def_lines: Vec::new(),
                },
            },
            // 6. Hatch style 2 (Ignore): 10000
            CadEntity {
                common: CadEntityCommon {
                    handle: 6,
                    layer: "0".into(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Hatch {
                    is_solid: true,
                    hatch_style: 2,
                    elevation: 0.0,
                    pattern_name: "SOLID".into(),
                    loops: hatch_loops,
                    def_lines: Vec::new(),
                },
            },
        ],
    }];

    let layouts = vectorize_document(&doc).unwrap();
    let (_hdr, scene, analytic) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    assert_eq!(
        analytic.rings.len(),
        6,
        "expected 6 RNG0 rings, got {:?}",
        analytic.rings
    );

    let ring_for_handle = |h: u64| {
        let e_idx = scene.entities.iter().position(|e| e.handle == h).unwrap() as u32;
        analytic
            .rings
            .iter()
            .find(|r| r.entity_idx == e_idx)
            .unwrap()
    };

    // 1. Bulge polyline: area = 200 + 12.5*PI, perim = 50 + 5*PI
    let r_poly = ring_for_handle(1);
    let exp_poly_area = 200.0 + 12.5 * PI;
    let exp_poly_perim = 50.0 + 5.0 * PI;
    assert!((r_poly.area_f64 - exp_poly_area).abs() / exp_poly_area < 1e-6);
    assert!((r_poly.perimeter_f64 - exp_poly_perim).abs() / exp_poly_perim < 1e-6);

    // 2. Circle R=10
    let r_circ = ring_for_handle(2);
    assert!((r_circ.area_f64 - 100.0 * PI).abs() / (100.0 * PI) < 1e-9);
    assert!((r_circ.perimeter_f64 - 20.0 * PI).abs() / (20.0 * PI) < 1e-9);

    // 3. Ellipse a=20, b=10 (exact perimeter = 4 * 20 * E(sqrt(3)/2) = 96.88448220547676)
    let r_ell = ring_for_handle(3);
    let exp_ell_area = 200.0 * PI;
    let exp_ell_perim = 96.884_482_205_476_76;
    assert!((r_ell.area_f64 - exp_ell_area).abs() / exp_ell_area < 1e-9);
    assert!((r_ell.perimeter_f64 - exp_ell_perim).abs() / exp_ell_perim < 1e-6);

    // 4. Hatch style 0 (OddEven)
    let r_h0 = ring_for_handle(4);
    assert!((r_h0.area_f64 - 6800.0).abs() < 1e-3);
    assert_eq!(r_h0.flags, RING_FLAG_IS_HATCH | RING_FLAG_HAS_HOLES);

    // 5. Hatch style 1 (Outer)
    let r_h1 = ring_for_handle(5);
    assert!((r_h1.area_f64 - 6400.0).abs() < 1e-3);
    assert_eq!(r_h1.flags, RING_FLAG_IS_HATCH | RING_FLAG_HAS_HOLES);

    // 6. Hatch style 2 (Ignore)
    let r_h2 = ring_for_handle(6);
    assert!((r_h2.area_f64 - 10000.0).abs() < 1e-3);
    assert_eq!(r_h2.flags, RING_FLAG_IS_HATCH);
}

#[test]
fn progressive_partitioning_routes_analytic_chunks_and_keeps_visual_prim_count() {
    let mut doc = CadDocument::new("dxf");
    let mut ents = Vec::new();
    for i in 0..24 {
        let x = (i % 6) as f64 * 100.0;
        let y = (i / 6) as f64 * 100.0;
        ents.push(CadEntity {
            common: CadEntityCommon {
                handle: (i + 1) as u64,
                layer: "0".into(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Circle {
                center: [x, y, 0.0],
                radius: 5.0,
            },
        });
    }
    doc.layouts = vec![CadLayout {
        name: "Model".into(),
        is_paper: false,
        block_name: "*Model_Space".into(),
        tab_order: 0,
        entities: ents,
    }];

    let opts = VectorizeOptions {
        progressive_threshold_prims: 10,
        ..VectorizeOptions::default()
    };
    let bundles = vectorize_document_bundles(&doc, &opts).unwrap();
    assert_eq!(bundles.len(), 1);
    let b = &bundles[0];
    assert_eq!(b.primary_mode, XcfMode::ProgressiveLod0);
    assert!(!b.tiles.is_empty());

    let (_h, lod0_scene, lod0_analytic) =
        XcfScene::decode_with_analytic(&b.primary_xcf_raw_bytes).unwrap();
    let mut total_arcs = lod0_analytic.arcs.len();
    let mut total_rings = lod0_analytic.rings.len();
    let mut total_visual_prims = lod0_scene.lines.len()
        + lod0_scene.tris.len()
        + lod0_scene.texts.len()
        + lod0_scene.images.len();

    for tile in &b.tiles {
        let (_th, ts, ta) = XcfScene::decode_with_analytic(&tile.xcf_raw_bytes).unwrap();
        let tile_vis = ts.lines.len() + ts.tris.len() + ts.texts.len();
        assert_eq!(
            tile.prim_count as usize, tile_vis,
            "tile prim_count must count only visual primitives"
        );
        total_arcs += ta.arcs.len();
        total_rings += ta.rings.len();
        total_visual_prims += tile_vis;
    }

    assert_eq!(
        total_arcs, 24,
        "all 24 circles must be routed to LOD0 + Tiles ARC0"
    );
    assert_eq!(
        total_rings, 24,
        "all 24 circles must be routed to LOD0 + Tiles RNG0"
    );
    assert_eq!(
        b.prim_count as usize, total_visual_prims,
        "layout prim_count must count only visual primitives"
    );
}
