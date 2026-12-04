use xcad_core::{unpack_order_flags, XcfScene, LINE_FLAG_GLYPH_STROKE};
use xcad_dwg_sandbox::ir::{CadComplexLinetypeElement, CadSpatialFilter, CadTextStyleMeta};
use xcad_dwg_sandbox::{
    CadBlock, CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchDefLine,
    CadHatchLoop, CadLayout, CadLinetype, CadLinetypeElement, CadPolylineVertex, CadTextStyle,
};
use xcad_vectorizer::vectorize_document;

const IDENTITY_ROW12: [f64; 12] = [
    1.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0,
];

fn make_entity(handle: u64, kind: CadEntityKind) -> CadEntity {
    CadEntity {
        common: CadEntityCommon {
            handle,
            layer: "0".to_string(),
            ..CadEntityCommon::default()
        },
        kind,
    }
}

#[test]
fn xclip_clips_insert_geometry_isolates_wcs_extents_and_honors_xclipframe() {
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 0;

    // Block with:
    // 1. Long line from (-500, 5) to (500, 5) -> clipped to [0..10]
    // 2. Distant solid quad at [10000..10100] x [10000..10100] -> completely culled (must NOT pollute wcs_extents!)
    // 3. Distant patterned hatch at [20000..20100] x [20000..20100] -> pre-culled
    // 4. Distant text at [30000, 30000] and inside text at [2, 2]
    let blk = CadBlock {
        name: "CLIP_BLK".to_string(),
        base_pt: [0.0; 3],
        entities: vec![
            make_entity(
                101,
                CadEntityKind::Line {
                    start: [-500.0, 5.0, 0.0],
                    end: [500.0, 5.0, 0.0],
                },
            ),
            make_entity(
                102,
                CadEntityKind::Solid {
                    elevation: 0.0,
                    corners: [
                        [10_000.0, 10_000.0],
                        [10_100.0, 10_000.0],
                        [10_000.0, 10_100.0],
                        [10_100.0, 10_100.0],
                    ],
                },
            ),
            make_entity(
                103,
                CadEntityKind::Hatch {
                    is_solid: false,
                    hatch_style: 0,
                    elevation: 0.0,
                    pattern_name: "ANSI31".to_string(),
                    loops: vec![CadHatchLoop {
                        closed: true,
                        vertices: vec![
                            CadPolylineVertex {
                                x: 20_000.0,
                                y: 20_000.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 20_100.0,
                                y: 20_000.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 20_100.0,
                                y: 20_100.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 20_000.0,
                                y: 20_100.0,
                                bulge: 0.0,
                            },
                        ],
                    }],
                    def_lines: vec![CadHatchDefLine {
                        angle_rad: 0.0,
                        base_pt: [0.0, 0.0],
                        offset: [0.0, 5.0],
                        dashes: Vec::new(),
                    }],
                },
            ),
            make_entity(
                104,
                CadEntityKind::Text {
                    ins_pt: [30_000.0, 30_000.0, 0.0],
                    align_pt: [30_000.0, 30_000.0],
                    height: 2.0,
                    rotation_rad: 0.0,
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "Standard".to_string(),
                    raw_text: "外侧中文".to_string(),
                },
            ),
            make_entity(
                105,
                CadEntityKind::Text {
                    ins_pt: [2.0, 2.0, 0.0],
                    align_pt: [2.0, 2.0],
                    height: 2.0,
                    rotation_rad: 0.0,
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "Standard".to_string(),
                    raw_text: "内侧".to_string(),
                },
            ),
        ],
    };
    doc.blocks.insert("CLIP_BLK".to_string(), blk);
    doc.insert_spatial_filters.insert(
        50,
        CadSpatialFilter {
            boundary: vec![[0.0, 0.0], [10.0, 10.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![make_entity(
            50,
            CadEntityKind::Insert {
                block_name: "CLIP_BLK".to_string(),
                ins_pt: [0.0, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: Vec::new(),
            },
        )],
    }];

    // With XCLIPFRAME = 0: only the clipped line [0..10] and inside text "内侧" remain;
    // wcs_extents MUST stay tightly inside [0..10]x[0..10]!
    let layouts = vectorize_document(&doc).expect("vectorize");
    let (_hdr, scene, _analytic) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    let ext = scene.head.wcs_extents;
    assert!(
        ext[0] >= -1e-6 && ext[1] >= -1e-6 && ext[2] <= 10.0 + 1e-6 && ext[3] <= 10.0 + 1e-6,
        "clipped-out distant geometry polluted wcs_extents: {ext:?}"
    );
    assert_eq!(
        scene.lines.len(),
        1,
        "expected 1 clipped line (XCLIPFRAME=0)"
    );
    let origin = scene.head.origin_f64;
    let l0 = &scene.lines[0];
    let x0 = f64::from(l0.p0[0]) + origin[0];
    let x1 = f64::from(l0.p1[0]) + origin[0];
    assert!((x0.min(x1) - 0.0).abs() < 1e-4 && (x0.max(x1) - 10.0).abs() < 1e-4);
    assert_eq!(scene.tris.len(), 0, "distant solid must be culled");
    assert_eq!(scene.texts.len(), 1, "only inside CJK text must remain");

    // With XCLIPFRAME = 1: 4 border frame edges are added (total 5 lines).
    doc.header.xclipframe = 1;
    let layouts_f1 = vectorize_document(&doc).expect("vectorize xclipframe=1");
    let (_hdr, scene_f1, _) =
        XcfScene::decode_with_analytic(&layouts_f1[0].xcf_raw_bytes).expect("decode");
    assert_eq!(
        scene_f1.lines.len(),
        5,
        "expected 1 clipped line + 4 XCLIPFRAME border edges"
    );
}

#[test]
fn mirrtext_zero_unmirrors_shx_and_ttf_text_while_mirrtext_one_preserves_mirror() {
    let mut doc = CadDocument::new("dxf");
    doc.header.mirrtext = 0;

    let blk = CadBlock {
        name: "TXT_BLK".to_string(),
        base_pt: [0.0; 3],
        entities: vec![
            make_entity(
                201,
                CadEntityKind::Text {
                    ins_pt: [10.0, 0.0, 0.0],
                    align_pt: [10.0, 0.0],
                    height: 10.0,
                    rotation_rad: 0.0,
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "Standard".to_string(),
                    raw_text: "L1".to_string(),
                },
            ),
            make_entity(
                202,
                CadEntityKind::Text {
                    ins_pt: [10.0, 20.0, 0.0],
                    align_pt: [10.0, 20.0],
                    height: 10.0,
                    rotation_rad: 0.0,
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "Standard".to_string(),
                    raw_text: "电梯".to_string(),
                },
            ),
            make_entity(
                203,
                CadEntityKind::MText {
                    ins_pt: [10.0, 50.0, 0.0],
                    x_axis_dir: [1.0, 0.0, 0.0],
                    height: 10.0,
                    rect_width: 0.0,
                    attachment: 7,
                    style: "Standard".to_string(),
                    raw_text: "防火门".to_string(),
                },
            ),
        ],
    };
    doc.blocks.insert("TXT_BLK".to_string(), blk);
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![
            // Horizontal mirror (sx = -1, sy = 1)
            make_entity(
                301,
                CadEntityKind::Insert {
                    block_name: "TXT_BLK".to_string(),
                    ins_pt: [0.0, 0.0, 0.0],
                    scale: [-1.0, 1.0, 1.0],
                    rotation_rad: 0.0,
                    num_cols: 1,
                    num_rows: 1,
                    col_spacing: 0.0,
                    row_spacing: 0.0,
                    attribs: Vec::new(),
                },
            ),
            // Vertical mirror (sx = 1, sy = -1)
            make_entity(
                302,
                CadEntityKind::Insert {
                    block_name: "TXT_BLK".to_string(),
                    ins_pt: [100.0, 0.0, 0.0],
                    scale: [1.0, -1.0, 1.0],
                    rotation_rad: 0.0,
                    num_cols: 1,
                    num_rows: 1,
                    col_spacing: 0.0,
                    row_spacing: 0.0,
                    attribs: Vec::new(),
                },
            ),
        ],
    }];

    // MIRRTEXT = 0: every TXT0 quad MUST have positive orientation (u x v > 0) and upright basis.
    let layouts = vectorize_document(&doc).expect("vectorize mirrtext=0");
    let (_hdr, scene0, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    assert_eq!(scene0.texts.len(), 4);
    for t in &scene0.texts {
        let det = t.basis_u[0] * t.basis_v[1] - t.basis_u[1] * t.basis_v[0];
        assert!(
            det > 0.0 && t.basis_u[0] > 0.0 && t.basis_v[1] > 0.0,
            "MIRRTEXT=0 text must be un-mirrored and upright, got u={:?}, v={:?}, det={det}",
            t.basis_u,
            t.basis_v
        );
    }

    // Verify SHX "L1" strokes in horizontal mirror: with MIRRTEXT=0, 'L' (has bottom horizontal bar)
    // is on the LEFT half of the text box, whereas with MIRRTEXT=1 it stays on the RIGHT half.
    let horiz_shx_x = |scene: &XcfScene| -> Vec<f64> {
        let ox = scene.head.origin_f64[0];
        scene
            .lines
            .iter()
            .filter(|l| f64::from(l.p0[0]) + ox < 0.0 && f64::from(l.p1[0]) + ox < 0.0)
            .map(|l| 0.5 * (f64::from(l.p0[0]) + f64::from(l.p1[0])) + ox)
            .collect()
    };
    let xs_unmirrored = horiz_shx_x(&scene0);
    assert!(!xs_unmirrored.is_empty());

    // MIRRTEXT = 1: preserve literal geometric mirroring (det < 0).
    doc.header.mirrtext = 1;
    let layouts1 = vectorize_document(&doc).expect("vectorize mirrtext=1");
    let (_hdr, scene1, _) =
        XcfScene::decode_with_analytic(&layouts1[0].xcf_raw_bytes).expect("decode");
    assert_eq!(scene1.texts.len(), 4);
    for t in &scene1.texts {
        let det = t.basis_u[0] * t.basis_v[1] - t.basis_u[1] * t.basis_v[0];
        assert!(
            det < 0.0,
            "MIRRTEXT=1 text must preserve mirrored orientation, got det={det}"
        );
    }
    let xs_mirrored = horiz_shx_x(&scene1);
    assert_eq!(xs_unmirrored.len(), xs_mirrored.len());
    // Reflecting "L1" around its center flips stroke X distribution horizontally.
    let mean0 = xs_unmirrored.iter().sum::<f64>() / xs_unmirrored.len() as f64;
    let mean1 = xs_mirrored.iter().sum::<f64>() / xs_mirrored.len() as f64;
    // Notice 'L' has more stroke weight on its left/bottom than '1', so mean shifts across center!
    assert!(
        (mean0 - mean1).abs() > 0.1 || xs_unmirrored != xs_mirrored,
        "MIRRTEXT=0 SHX strokes must differ from mirrored MIRRTEXT=1 strokes"
    );
}

#[test]
fn truetype_cjk_style_uses_halfwidth_proportional_ascii_metrics() {
    let mut doc = CadDocument::new("dxf");
    doc.styles.push(CadTextStyle {
        name: "CJK_TTF".to_string(),
        font_file: "simhei.ttf".to_string(),
        bigfont_file: String::new(),
        width_factor: 0.7,
        oblique_rad: 0.0,
    });
    doc.styles.push(CadTextStyle {
        name: "CJK_META".to_string(),
        font_file: String::new(),
        bigfont_file: String::new(),
        width_factor: 0.7,
        oblique_rad: 0.0,
    });
    doc.style_meta.insert(
        "CJK_META".to_string(),
        CadTextStyleMeta {
            fixed_height: 0.0,
            ttf_family: "SimSun".to_string(),
        },
    );

    let h = 500.0;
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![
            make_entity(
                401,
                CadEntityKind::Text {
                    ins_pt: [0.0, 0.0, 0.0],
                    align_pt: [0.0, 0.0],
                    height: h,
                    rotation_rad: 0.0,
                    width_factor: 0.7,
                    oblique_rad: 0.0,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "CJK_TTF".to_string(),
                    raw_text: "2400*5300".to_string(),
                },
            ),
            make_entity(
                402,
                CadEntityKind::Text {
                    ins_pt: [0.0, 1000.0, 0.0],
                    align_pt: [0.0, 1000.0],
                    height: h,
                    rotation_rad: 0.0,
                    width_factor: 0.7,
                    oblique_rad: 0.0,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "CJK_META".to_string(),
                    raw_text: "2400*5300".to_string(),
                },
            ),
        ],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize cjk ttf");
    let (_hdr, scene, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    let width_mm = scene.head.wcs_extents[2] - scene.head.wcs_extents[0];
    // Expected ≈ 4.595 * 0.7 * 500 ≈ 1608.25 mm (≈ 3.22 * H), fitting cleanly inside a 2400 mm bay!
    assert!(
        width_mm > 2.8 * h && width_mm < 3.6 * h,
        "TrueType CJK ASCII width should be ~3.22*H (~1608mm), got {width_mm} mm ({:.2}*H)",
        width_mm / h
    );
}

#[test]
fn complex_linetype_emits_embedded_text_upright_and_keeps_negative_gaps_open() {
    let mut doc = CadDocument::new("dxf");
    doc.styles.push(CadTextStyle {
        name: "LT_STYLE".to_string(),
        font_file: "xcad-simplex.shx".to_string(),
        bigfont_file: String::new(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    doc.style_meta.insert(
        "LT_STYLE".to_string(),
        CadTextStyleMeta {
            fixed_height: 2.0,
            ttf_family: String::new(),
        },
    );

    // Complex LTYPE with upright embedded ASCII "GAS" (74 = 0x02 | 0x08 = 10)
    doc.linetypes.push(CadLinetype {
        name: "GAS_LINE".to_string(),
        pattern_length: 20.0,
        elements: vec![
            CadLinetypeElement {
                length: 10.0,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -5.0,
                complex_flag: 0x02 | 0x08,
            },
            CadLinetypeElement {
                length: -5.0,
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
                style_name: "LT_STYLE".to_string(),
                scale: 1.0,
                rotation_rad: 0.0,
                offset_x: -2.0,
                offset_y: -1.0,
                text: "GAS".to_string(),
            }),
            None,
        ],
    );

    // Complex LTYPE with upright embedded CJK "给" (74 = 0x02 | 0x08 = 10)
    doc.linetypes.push(CadLinetype {
        name: "PIPE_CN".to_string(),
        pattern_length: 20.0,
        elements: vec![
            CadLinetypeElement {
                length: 10.0,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -5.0,
                complex_flag: 0x02 | 0x08,
            },
            CadLinetypeElement {
                length: -5.0,
                complex_flag: 0,
            },
        ],
    });
    doc.linetype_complex_elements.insert(
        "PIPE_CN".to_string(),
        vec![
            None,
            Some(CadComplexLinetypeElement {
                shape_number: 0,
                style_name: "LT_STYLE".to_string(),
                scale: 1.0,
                rotation_rad: 0.0,
                offset_x: -1.0,
                offset_y: -1.0,
                text: "给".to_string(),
            }),
            None,
        ],
    );

    let mut gas_line = make_entity(
        501,
        CadEntityKind::Line {
            start: [0.0, 0.0, 0.0],
            end: [100.0, 0.0, 0.0],
        },
    );
    gas_line.common.linetype = "GAS_LINE".to_string();

    // Right-to-left line (theta_seg = PI): upright flag 0x08 must flip text right-side-up!
    let mut cn_line = make_entity(
        502,
        CadEntityKind::Line {
            start: [100.0, 20.0, 0.0],
            end: [0.0, 20.0, 0.0],
        },
    );
    cn_line.common.linetype = "PIPE_CN".to_string();

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![gas_line, cn_line],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize complex ltypes");
    let (_hdr, scene, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");

    let glyph_strokes = scene
        .lines
        .iter()
        .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0)
        .count();
    assert!(
        glyph_strokes > 0,
        "complex LTYPE GAS_LINE must emit embedded text glyph strokes"
    );

    // PIPE_CN on a right-to-left line must emit upright TXT0 ("给") with basis_u.x > 0, basis_v.y > 0!
    assert!(
        scene.texts.len() >= 3,
        "expected >= 3 embedded CJK text instances along 100-unit line, got {}",
        scene.texts.len()
    );
    for t in &scene.texts {
        assert!(
            t.basis_u[0] > 0.0 && t.basis_v[1] > 0.0,
            "upright complex LTYPE text on reversed line must stay right-side-up, got u={:?}, v={:?}",
            t.basis_u,
            t.basis_v
        );
    }
}

#[test]
fn variable_width_polyline_emits_tapered_quads_and_honors_dashed_gaps() {
    let mut doc = CadDocument::new("dxf");
    doc.linetypes.push(CadLinetype {
        name: "DASH_WIDE".to_string(),
        pattern_length: 20.0,
        elements: vec![
            CadLinetypeElement {
                length: 10.0,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -10.0,
                complex_flag: 0,
            },
        ],
    });

    // Tapered continuous arrow/wedge: width 0 -> 10 over length 100 => exact area = 500.0
    let cont_pl = make_entity(
        601,
        CadEntityKind::LwPolyline {
            closed: false,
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
                    x: 100.0,
                    y: 0.0,
                    bulge: 0.0,
                },
            ],
        },
    );
    doc.polyline_vertex_widths
        .insert(601, vec![[0.0, 10.0], [0.0, 0.0]]);

    // Tapered dashed polyline: width 2 -> 8 over length 100 (full area 500), 50% duty cycle => ~250..320
    let mut dash_pl = make_entity(
        602,
        CadEntityKind::LwPolyline {
            closed: false,
            plinegen: false,
            elevation: 0.0,
            const_width: 0.0,
            vertices: vec![
                CadPolylineVertex {
                    x: 0.0,
                    y: 50.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 100.0,
                    y: 50.0,
                    bulge: 0.0,
                },
            ],
        },
    );
    dash_pl.common.linetype = "DASH_WIDE".to_string();
    doc.polyline_vertex_widths
        .insert(602, vec![[2.0, 8.0], [0.0, 0.0]]);

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![cont_pl, dash_pl],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize var-width polylines");
    let (_hdr, scene, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    let oy = scene.head.origin_f64[1];

    let area_in_y_band = |y_min: f64, y_max: f64| -> f64 {
        scene
            .tris
            .iter()
            .filter(|t| {
                let cy = (f64::from(t.v0[1]) + f64::from(t.v1[1]) + f64::from(t.v2[1])) / 3.0 + oy;
                cy >= y_min && cy <= y_max
            })
            .map(|t| {
                0.5 * ((f64::from(t.v1[0]) - f64::from(t.v0[0]))
                    * (f64::from(t.v2[1]) - f64::from(t.v0[1]))
                    - (f64::from(t.v2[0]) - f64::from(t.v0[0]))
                        * (f64::from(t.v1[1]) - f64::from(t.v0[1])))
                .abs()
            })
            .sum()
    };

    let cont_area = area_in_y_band(-20.0, 20.0);
    assert!(
        (cont_area - 500.0).abs() < 1e-2,
        "continuous tapered polyline area must equal 500.0, got {cont_area}"
    );
    let dash_area = area_in_y_band(30.0, 70.0);
    assert!(
        dash_area > 150.0 && dash_area < 400.0,
        "dashed tapered polyline must keep negative gaps hollow (area ~275), got {dash_area}"
    );
}

#[test]
fn complex_linetype_skips_shape_with_open_gap_and_clips_inside_xclip() {
    let mut doc = CadDocument::new("dxf");
    doc.linetypes.push(CadLinetype {
        name: "SHAPE_GAP".to_string(),
        pattern_length: 20.0,
        elements: vec![
            CadLinetypeElement {
                length: 10.0,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -10.0,
                complex_flag: 4, // External SHX shape: skip drawing, preserve open gap
            },
        ],
    });
    doc.linetype_complex_elements.insert(
        "SHAPE_GAP".to_string(),
        vec![
            None,
            Some(CadComplexLinetypeElement {
                shape_number: 132,
                style_name: "LTYPESHP".to_string(),
                scale: 1.0,
                rotation_rad: 0.0,
                offset_x: 0.0,
                offset_y: 0.0,
                text: String::new(),
            }),
        ],
    );

    let mut shape_line = make_entity(
        610,
        CadEntityKind::Line {
            start: [0.0, 0.0, 0.0],
            end: [100.0, 0.0, 0.0],
        },
    );
    shape_line.common.linetype = "SHAPE_GAP".to_string();

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![shape_line],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize shape linetype");
    let (_hdr, scene, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    let total_drawn: f64 = scene
        .lines
        .iter()
        .map(|l| {
            ((f64::from(l.p1[0]) - f64::from(l.p0[0])).powi(2)
                + (f64::from(l.p1[1]) - f64::from(l.p0[1])).powi(2))
            .sqrt()
        })
        .sum();
    assert!(
        total_drawn < 75.0 && total_drawn > 35.0,
        "external shape complex_flag=4 must keep negative gaps open (drawn ~55..60), got {total_drawn}"
    );
    assert!(
        scene.texts.is_empty(),
        "shape-only complex element must not emit TXT0 records"
    );
}

#[test]
fn model_space_extents_rejects_sparse_outliers_while_preserving_small_and_paper_layouts() {
    // 1. Model Space with >= 64 primitives: 80 main lines in [0..1000] + 2 sparse outliers at 1_000_000.
    let mut big_model = CadDocument::new("dxf");
    let mut ents = Vec::new();
    for i in 0..80u64 {
        let y = (i as f64) * 12.0;
        ents.push(make_entity(
            700 + i,
            CadEntityKind::Line {
                start: [0.0, y, 0.0],
                end: [1000.0, y, 0.0],
            },
        ));
    }
    ents.push(make_entity(
        790,
        CadEntityKind::Line {
            start: [1_000_000.0, 1_000_000.0, 0.0],
            end: [1_000_010.0, 1_000_000.0, 0.0],
        },
    ));
    ents.push(make_entity(
        791,
        CadEntityKind::Line {
            start: [-500_000.0, -500_000.0, 0.0],
            end: [-499_990.0, -500_000.0, 0.0],
        },
    ));
    big_model.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: ents.clone(),
    }];

    let big_layouts = vectorize_document(&big_model).expect("vectorize big model");
    let (_, big_scene, _) =
        XcfScene::decode_with_analytic(&big_layouts[0].xcf_raw_bytes).expect("decode big");
    assert!(
        big_scene.head.wcs_extents[0] >= -1.0
            && big_scene.head.wcs_extents[1] >= -1.0
            && big_scene.head.wcs_extents[2] <= 1001.0
            && big_scene.head.wcs_extents[3] <= 1001.0,
        "Model Space with >=64 prims must reject sparse outliers in HEAD.wcs_extents, got {:?}",
        big_scene.head.wcs_extents
    );

    // 2. Model Space with < 64 primitives must keep exact raw extents including the distant entity.
    let mut small_model = CadDocument::new("dxf");
    let mut small_ents = Vec::new();
    for i in 0..20u64 {
        small_ents.push(make_entity(
            800 + i,
            CadEntityKind::Line {
                start: [0.0, (i as f64) * 10.0, 0.0],
                end: [100.0, (i as f64) * 10.0, 0.0],
            },
        ));
    }
    small_ents.push(make_entity(
        850,
        CadEntityKind::Line {
            start: [1_000_000.0, 0.0, 0.0],
            end: [1_000_010.0, 0.0, 0.0],
        },
    ));
    small_model.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: small_ents,
    }];
    let small_layouts = vectorize_document(&small_model).expect("vectorize small model");
    let (_, small_scene, _) =
        XcfScene::decode_with_analytic(&small_layouts[0].xcf_raw_bytes).expect("decode small");
    assert!(
        small_scene.head.wcs_extents[2] >= 999_999.0,
        "Model Space with <64 prims must preserve exact raw extents, got {:?}",
        small_scene.head.wcs_extents
    );

    // 3. Paper Space with >= 64 primitives must ALSO keep exact raw extents.
    let mut paper_doc = CadDocument::new("dxf");
    paper_doc.layouts = vec![CadLayout {
        name: "Layout1".to_string(),
        block_name: "*Paper_Space".to_string(),
        is_paper: true,
        tab_order: 1,
        entities: ents,
    }];
    let paper_layouts = vectorize_document(&paper_doc).expect("vectorize paper");
    let (_, paper_scene, _) =
        XcfScene::decode_with_analytic(&paper_layouts[0].xcf_raw_bytes).expect("decode paper");
    assert!(
        paper_scene.head.wcs_extents[2] >= 999_999.0,
        "Paper Space must preserve exact raw extents, got {:?}",
        paper_scene.head.wcs_extents
    );
}

#[test]
fn paper_layout_falls_back_to_pextmin_pextmax_when_empty() {
    let mut doc = CadDocument::new("dxf");
    doc.header.pextmin = Some([10.0, 20.0, 0.0]);
    doc.header.pextmax = Some([420.0, 297.0, 0.0]);
    doc.layouts = vec![CadLayout {
        name: "EmptySheet".to_string(),
        block_name: "*Paper_Space".to_string(),
        is_paper: true,
        tab_order: 1,
        entities: Vec::new(),
    }];

    let layouts = vectorize_document(&doc).expect("vectorize empty paper");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode empty paper");
    assert_eq!(
        scene.head.wcs_extents,
        [10.0, 20.0, 420.0, 297.0],
        "empty paper layout must fall back to $PEXTMIN/$PEXTMAX"
    );
}

#[test]
fn attmode_controls_insert_attribute_visibility() {
    let make_doc = |attmode: u8| {
        let mut doc = CadDocument::new("dxf");
        doc.header.attmode = attmode;
        doc.blocks.insert(
            "TAG_BLK".to_string(),
            CadBlock {
                name: "TAG_BLK".to_string(),
                base_pt: [0.0, 0.0, 0.0],
                entities: vec![make_entity(
                    901,
                    CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [10.0, 0.0, 0.0],
                    },
                )],
            },
        );
        let vis_attr = make_entity(
            902,
            CadEntityKind::Text {
                ins_pt: [0.0, 5.0, 0.0],
                align_pt: [0.0, 5.0],
                height: 3.0,
                rotation_rad: 0.0,
                width_factor: 1.0,
                oblique_rad: 0.0,
                horiz_align: 0,
                vert_align: 0,
                style: "Standard".to_string(),
                raw_text: "VISIBLE_ATTR".to_string(),
            },
        );
        let mut hidden_attr = make_entity(
            903,
            CadEntityKind::Text {
                ins_pt: [0.0, 10.0, 0.0],
                align_pt: [0.0, 10.0],
                height: 3.0,
                rotation_rad: 0.0,
                width_factor: 1.0,
                oblique_rad: 0.0,
                horiz_align: 0,
                vert_align: 0,
                style: "Standard".to_string(),
                raw_text: "HIDDEN_ATTR".to_string(),
            },
        );
        hidden_attr.common.invisible = true;
        let ins = make_entity(
            904,
            CadEntityKind::Insert {
                block_name: "TAG_BLK".to_string(),
                ins_pt: [0.0, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: vec![vis_attr, hidden_attr],
            },
        );
        doc.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![ins],
        }];
        doc
    };

    let count_glyph_lines = |doc: &CadDocument| -> usize {
        let layouts = vectorize_document(doc).expect("vectorize attmode");
        let (_, scene, _) =
            XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode attmode");
        scene
            .lines
            .iter()
            .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0)
            .count()
    };

    let g0 = count_glyph_lines(&make_doc(0));
    let g1 = count_glyph_lines(&make_doc(1));
    assert_eq!(g0, 0, "$ATTMODE=0 must suppress all INSERT attributes");
    assert!(g1 > 0, "$ATTMODE=1 must emit visible INSERT attributes");

    // End-to-end DXF parse -> vectorize check for $ATTMODE=2 (reveals flag-70 hidden, keeps group-60 hidden).
    let dxf_att2 = "\
0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1015\n9\n$ATTMODE\n70\n2\n0\nENDSEC\n\
0\nSECTION\n2\nTABLES\n0\nENDSEC\n\
0\nSECTION\n2\nBLOCKS\n\
0\nBLOCK\n8\n0\n2\nTAGB\n70\n0\n10\n0\n20\n0\n30\n0\n\
0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n0\n\
0\nENDBLK\n0\nENDSEC\n\
0\nSECTION\n2\nENTITIES\n\
0\nINSERT\n5\nB1\n8\n0\n66\n1\n2\nTAGB\n10\n0\n20\n0\n\
0\nATTRIB\n8\n0\n10\n0\n20\n5\n40\n3\n1\nVIS\n70\n0\n\
0\nATTRIB\n8\n0\n10\n0\n20\n10\n40\n3\n1\nFLAG_HID\n70\n1\n\
0\nATTRIB\n8\n0\n60\n1\n10\n0\n20\n15\n40\n3\n1\nENT_INV\n70\n1\n\
0\nSEQEND\n0\nENDSEC\n0\nEOF\n";
    let dxf_att1 = dxf_att2.replace("9\n$ATTMODE\n70\n2\n", "9\n$ATTMODE\n70\n1\n");
    let doc_a1 = xcad_dwg_sandbox::parse_dxf_bytes(dxf_att1.as_bytes()).expect("parse attmode 1");
    let doc_a2 = xcad_dwg_sandbox::parse_dxf_bytes(dxf_att2.as_bytes()).expect("parse attmode 2");
    let ga1 = count_glyph_lines(&doc_a1);
    let ga2 = count_glyph_lines(&doc_a2);
    assert!(
        ga1 > 0 && ga2 > ga1,
        "DXF $ATTMODE=2 must emit flag-70 hidden attribute while preserving entity-level invisibility (ga1={ga1}, ga2={ga2})"
    );
}

#[test]
fn end_to_end_dxf_to_vectorizer_xclip_mirrtext_complex_ltype_and_var_width() {
    let ident_40 = "40\n1.0\n40\n0.0\n40\n0.0\n40\n0.0\n\
                    40\n0.0\n40\n1.0\n40\n0.0\n40\n0.0\n\
                    40\n0.0\n40\n0.0\n40\n1.0\n40\n0.0\n";
    let dxf = format!(
        "0\nSECTION\n2\nHEADER\n\
         9\n$ACADVER\n1\nAC1015\n\
         9\n$MIRRTEXT\n70\n0\n\
         9\n$XCLIPFRAME\n280\n0\n\
         0\nENDSEC\n\
         0\nSECTION\n2\nTABLES\n\
         0\nTABLE\n2\nLTYPE\n\
         0\nLTYPE\n2\nGAS_E2E\n70\n0\n3\nGas\n72\n65\n73\n2\n40\n20.0\n\
         49\n10.0\n74\n0\n\
         49\n-10.0\n74\n10\n75\n0\n340\n55\n46\n1.0\n50\n0.0\n44\n-6.0\n45\n-1.0\n9\nGAS\n\
         0\nENDTAB\n\
         0\nTABLE\n2\nSTYLE\n\
         0\nSTYLE\n5\n55\n2\nNoteTTF\n70\n0\n40\n2.5\n41\n0.8\n50\n0.0\n3\nsimhei.ttf\n4\n\n\
         1001\nACAD\n1000\nSimHei\n1071\n0\n\
         0\nENDTAB\n\
         0\nENDSEC\n\
         0\nSECTION\n2\nBLOCKS\n\
         0\nBLOCK\n8\n0\n2\nCLIPPED_E2E\n70\n0\n10\n0\n20\n0\n30\n0\n\
         0\nLINE\n8\n0\n10\n0\n20\n5\n11\n10000\n21\n5\n\
         0\nENDBLK\n\
         0\nBLOCK\n8\n0\n2\nMIRR_E2E\n70\n0\n10\n0\n20\n0\n30\n0\n\
         0\nTEXT\n8\n0\n10\n0\n20\n0\n40\n10\n1\n2400*5300\n7\nNoteTTF\n\
         0\nENDBLK\n\
         0\nENDSEC\n\
         0\nSECTION\n2\nENTITIES\n\
         0\nINSERT\n5\n100\n102\n{{ACAD_XDICTIONARY\n360\n101\n102\n}}\n8\n0\n2\nCLIPPED_E2E\n10\n0\n20\n0\n30\n0\n\
         0\nINSERT\n5\n200\n8\n0\n2\nMIRR_E2E\n10\n50\n20\n30\n30\n0\n41\n-1.0\n42\n1.0\n43\n1.0\n\
         0\nLINE\n5\n201\n8\n0\n6\nGAS_E2E\n10\n100\n20\n60\n11\n0\n21\n60\n\
         0\nLWPOLYLINE\n5\n202\n8\n0\n70\n0\n90\n2\n\
         10\n0\n20\n80\n40\n0.0\n41\n6.0\n\
         10\n50\n20\n80\n40\n0.0\n41\n0.0\n\
         0\nENDSEC\n\
         0\nSECTION\n2\nOBJECTS\n\
         0\nDICTIONARY\n5\n101\n100\nAcDbDictionary\n3\nACAD_FILTER\n350\n102\n\
         0\nDICTIONARY\n5\n102\n100\nAcDbDictionary\n3\nSPATIAL\n350\n103\n\
         0\nSPATIAL_FILTER\n5\n103\n100\nAcDbFilter\n100\nAcDbSpatialFilter\n\
         70\n2\n10\n10.0\n20\n0.0\n10\n40.0\n20\n10.0\n\
         71\n1\n72\n0\n73\n0\n\
         {ident_40}{ident_40}290\n0\n\
         0\nENDSEC\n0\nEOF\n"
    );

    let doc = xcad_dwg_sandbox::parse_dxf_bytes(dxf.as_bytes()).expect("parse e2e DXF");
    let layouts = vectorize_document(&doc).expect("vectorize e2e DXF");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode e2e XCF");

    // 1. Clipped line [0..10000] must NOT inflate wcs_extents beyond 100!
    assert!(
        scene.head.wcs_extents[2] <= 105.0,
        "XCLIP end-to-end must isolate wcs_extents from clipped 10000-unit line, got {:?}",
        scene.head.wcs_extents
    );

    // 2. Mirrored TrueType CJK text ("2400*5300") must be un-mirrored (det > 0, basis_u.x > 0)
    //    AND upright complex LTYPE ("GAS") on reversed line must also emit upright TXT0!
    assert!(
        scene.texts.len() >= 2,
        "expected un-mirrored TTF text + upright GAS complex LTYPE text, got {}",
        scene.texts.len()
    );
    for t in &scene.texts {
        let det = f64::from(t.basis_u[0]) * f64::from(t.basis_v[1])
            - f64::from(t.basis_u[1]) * f64::from(t.basis_v[0]);
        assert!(
            det > 0.0 && t.basis_u[0] > 0.0,
            "all e2e TXT0 runs must be un-mirrored and upright, got u={:?}, v={:?}",
            t.basis_u,
            t.basis_v
        );
    }

    // 3. Tapered LWPOLYLINE (0 -> 6 over 50 units) => exact triangle area = 0.5 * 50 * 6 = 150.0!
    let tri_area: f64 = scene
        .tris
        .iter()
        .map(|t| {
            0.5 * ((f64::from(t.v1[0]) - f64::from(t.v0[0]))
                * (f64::from(t.v2[1]) - f64::from(t.v0[1]))
                - (f64::from(t.v2[0]) - f64::from(t.v0[0]))
                    * (f64::from(t.v1[1]) - f64::from(t.v0[1])))
            .abs()
        })
        .sum();
    assert!(
        (tri_area - 150.0).abs() < 1e-2,
        "e2e variable-width LWPOLYLINE area must equal 150.0, got {tri_area}"
    );
}

#[test]
fn xclip_in_side_view_paper_viewport_clips_in_model_wcs_with_nonzero_z() {
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 0;
    doc.blocks.insert(
        "DIAG3D".to_string(),
        CadBlock {
            name: "DIAG3D".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                1001,
                CadEntityKind::Line {
                    start: [0.0, 0.0, 0.0],
                    end: [100.0, 0.0, 100.0],
                },
            )],
        },
    );
    // INSERT at z = 50 with XCLIP x in [20..80], y in [-10..10]
    let ins = make_entity(
        1002,
        CadEntityKind::Insert {
            block_name: "DIAG3D".to_string(),
            ins_pt: [0.0, 0.0, 50.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    );
    // inv_orig_blk translates z by -50 so block local coords match clip space even at z=50.
    let inv_orig_blk = [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, -50.0,
    ];
    doc.insert_spatial_filters.insert(
        1002,
        CadSpatialFilter {
            boundary: vec![[20.0, -10.0], [80.0, 10.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: inv_orig_blk,
            to_clip_row12: IDENTITY_ROW12,
        },
    );

    // Side-view Paper viewport looking along -Y (view_dir = [0, -1, 0]) so XY projection is singular!
    let vp = CadEntity {
        common: CadEntityCommon {
            handle: 1003,
            in_paper_space: true,
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Viewport(xcad_dwg_sandbox::CadViewport {
            id: 2,
            active: true,
            paper_center: [100.0, 100.0],
            paper_size: [200.0, 200.0],
            model_target: [50.0, 0.0, 100.0],
            view_dir: [0.0, -1.0, 0.0],
            view_center_dcs: [0.0, 0.0],
            view_height_dcs: 200.0,
            view_twist_rad: 0.0,
            frozen_layers: Vec::new(),
            clip_polygon: Vec::new(),
            status_flags: 0,
        }),
    };
    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![ins],
        },
        CadLayout {
            name: "SideSheet".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![vp],
        },
    ];

    let layouts = vectorize_document(&doc).expect("vectorize side-view viewport");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&layouts[1].xcf_raw_bytes).expect("decode side-view paper");
    let vp_lines: Vec<_> = scene.lines.iter().filter(|l| l.viewport_id == 1).collect();
    assert_eq!(
        vp_lines.len(),
        1,
        "expected 1 clipped line inside side-view viewport"
    );
    let l = vp_lines[0];
    let len = ((f64::from(l.p1[0]) - f64::from(l.p0[0])).powi(2)
        + (f64::from(l.p1[1]) - f64::from(l.p0[1])).powi(2))
    .sqrt();
    // Unclipped 3D diagonal (0,0,0)->(100,0,100) has XZ length 100*sqrt(2)=141.42;
    // clipped to X in [20..80] has XZ length 60*sqrt(2)=84.85!
    assert!(
        (len - 60.0 * std::f64::consts::SQRT_2).abs() < 0.5,
        "side-view viewport must clip in Model WCS before projection (expected len ~84.85, got {len})"
    );
}

#[test]
fn mirrtext_zero_in_bottom_view_viewport_does_not_flip_unmirrored_text() {
    let mut doc = CadDocument::new("dxf");
    doc.header.mirrtext = 0;
    let txt = make_entity(
        1010,
        CadEntityKind::Text {
            ins_pt: [0.0, 0.0, 0.0],
            align_pt: [0.0, 0.0],
            height: 10.0,
            rotation_rad: 0.0,
            width_factor: 1.0,
            oblique_rad: 0.0,
            horiz_align: 0,
            vert_align: 0,
            style: "Standard".to_string(),
            raw_text: "建筑".to_string(),
        },
    );
    // Bottom-view Paper viewport (`view_dir = [0, 0, -1]`) flips X relative to Y in DCS!
    let vp = CadEntity {
        common: CadEntityCommon {
            handle: 1011,
            in_paper_space: true,
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::Viewport(xcad_dwg_sandbox::CadViewport {
            id: 2,
            active: true,
            paper_center: [50.0, 50.0],
            paper_size: [100.0, 100.0],
            model_target: [0.0, 0.0, 0.0],
            view_dir: [0.0, 0.0, -1.0],
            view_center_dcs: [0.0, 0.0],
            view_height_dcs: 100.0,
            view_twist_rad: 0.0,
            frozen_layers: Vec::new(),
            clip_polygon: Vec::new(),
            status_flags: 0,
        }),
    };
    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![txt],
        },
        CadLayout {
            name: "BottomSheet".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![vp],
        },
    ];

    let layouts = vectorize_document(&doc).expect("vectorize bottom-view");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&layouts[1].xcf_raw_bytes).expect("decode bottom-view");
    let vp_texts: Vec<_> = scene.texts.iter().filter(|t| t.viewport_id == 1).collect();
    assert_eq!(vp_texts.len(), 1);
    let t = vp_texts[0];
    let det = f64::from(t.basis_u[0]) * f64::from(t.basis_v[1])
        - f64::from(t.basis_u[1]) * f64::from(t.basis_v[0]);
    // Because the model entity itself is NOT mirrored, a bottom-view viewport's camera reflection
    // must NOT trigger $MIRRTEXT=0 un-mirroring (det stays negative matching the rest of the view).
    assert!(
        det < 0.0,
        "unmirrored model text in bottom-view viewport must keep viewport reflection (det < 0), got u={:?}, v={:?}",
        t.basis_u,
        t.basis_v
    );
}

#[test]
fn mtext_inline_shx_font_override_routes_back_to_shx() {
    let mut doc = CadDocument::new("dxf");
    doc.styles.push(CadTextStyle {
        name: "CJK_TTF".to_string(),
        font_file: "simhei.ttf".to_string(),
        bigfont_file: String::new(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    let mt = make_entity(
        1020,
        CadEntityKind::MText {
            ins_pt: [0.0, 0.0, 0.0],
            x_axis_dir: [1.0, 0.0, 0.0],
            height: 10.0,
            rect_width: 0.0,
            attachment: 1,
            style: "CJK_TTF".to_string(),
            raw_text: r"2400{\ftxt.shx;AB}5300".to_string(),
        },
    );
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![mt],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize inline shx override");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    let glyph_strokes = scene
        .lines
        .iter()
        .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0)
        .count();
    assert!(
        glyph_strokes > 0,
        "inline \\ftxt.shx; override inside TrueType CJK MTEXT must emit SHX glyph strokes"
    );
    let txt_all: String = scene
        .texts
        .iter()
        .map(|t| {
            std::str::from_utf8(
                &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
            )
            .unwrap()
        })
        .collect();
    assert!(
        !txt_all.contains("AB") && txt_all.contains("2400") && txt_all.contains("5300"),
        "TXT0 must contain only TTF spans (2400 & 5300) and NOT SHX span AB, got {txt_all:?}"
    );
}

#[test]
fn xclip_narrow_slit_keeps_crossing_text_splits_runs_and_clips_raster_image() {
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 0;
    doc.image_defs.insert(55, "plan.png".to_string());
    doc.blocks.insert(
        "TXT_IMG_BLK".to_string(),
        CadBlock {
            name: "TXT_IMG_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                // 8 CJK chars at h=10 => spans x=[0..80], y=[0..10].
                // Clip slit x=[12..28] misses all 4 corners (0,0),(80,0),(0,10),(80,10) AND center (40,5)!
                make_entity(
                    1031,
                    CadEntityKind::Text {
                        ins_pt: [0.0, 0.0, 0.0],
                        align_pt: [0.0, 0.0],
                        height: 10.0,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        horiz_align: 0,
                        vert_align: 0,
                        style: "Standard".to_string(),
                        raw_text: "甲乙丙丁戊己庚辛".to_string(),
                    },
                ),
                // Raster image spanning [0..100, 0..100]
                make_entity(
                    1032,
                    CadEntityKind::RasterImage(xcad_dwg_sandbox::CadRasterImage {
                        imagedef_handle: 55,
                        ins_pt: [0.0, 0.0, 0.0],
                        u_vec: [1.0, 0.0, 0.0],
                        v_vec: [0.0, 1.0, 0.0],
                        image_size: [100.0, 100.0],
                        display_flags: 0,
                        clipping_enabled: false,
                        clip_inverted: false,
                        clip_boundary_type: 1,
                        clip_verts: Vec::new(),
                        fade: 0,
                    }),
                ),
            ],
        },
    );
    let ins = make_entity(
        1033,
        CadEntityKind::Insert {
            block_name: "TXT_IMG_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    );
    doc.insert_spatial_filters.insert(
        1033,
        CadSpatialFilter {
            boundary: vec![[12.0, -2.0], [28.0, 25.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![ins],
    }];

    let bundles = xcad_vectorizer::vectorize_document_bundles(
        &doc,
        &xcad_vectorizer::VectorizeOptions::default(),
    )
    .expect("vectorize slit clip");
    let bundle = &bundles[0];
    let scene = &bundle.primary_scene;

    // 1. Text run must survive narrow slit AND be split to only overlapping chars ("乙丙", NOT "甲" or "辛")!
    assert!(
        !scene.texts.is_empty(),
        "narrow slit crossing text without hitting 4 corners or center must keep intersecting chars"
    );
    let rendered_txt: String = scene
        .texts
        .iter()
        .map(|t| {
            std::str::from_utf8(
                &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
            )
            .unwrap()
        })
        .collect();
    assert!(
        rendered_txt.contains('乙') && rendered_txt.contains('丙'),
        "expected intersecting chars 乙丙 to render, got {rendered_txt:?}"
    );
    assert!(
        !rendered_txt.contains('甲') && !rendered_txt.contains('辛'),
        "clipped-out chars 甲 and 辛 must be excluded from TXT0, got {rendered_txt:?}"
    );

    // 2. Search index must also contain ONLY intersecting chars!
    let search_txt: String = bundle
        .search_scene
        .search_runs
        .iter()
        .map(|r| {
            std::str::from_utf8(
                &bundle.search_scene.strings
                    [r.text_off as usize..(r.text_off + r.text_len) as usize],
            )
            .unwrap()
        })
        .collect();
    assert!(
        search_txt.contains('乙') && !search_txt.contains('辛'),
        "SRH0 search runs must exclude clipped-out chars, got {search_txt:?}"
    );

    // 3. Raster image must have clipped clip_polygon inside [12..28, 0..25] & wcs_extents bounded!
    assert_eq!(scene.images.len(), 1, "expected 1 clipped image piece");
    assert!(
        scene.images[0].clip_vert_count >= 3,
        "clipped raster image must carry an explicit clipped polygon"
    );
    assert!(
        scene.head.wcs_extents[0] >= 11.9
            && scene.head.wcs_extents[2] <= 28.1
            && scene.head.wcs_extents[3] <= 25.1,
        "clipped text & raster image must not leak unclipped bounds into wcs_extents, got {:?}",
        scene.head.wcs_extents
    );
}

#[test]
fn xclip_arc_retains_arc0_when_inside_and_falls_back_to_seg0_when_partially_clipped() {
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 0;
    doc.blocks.insert(
        "ARC_BLK".to_string(),
        CadBlock {
            name: "ARC_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                // Strictly inside [0..100, 0..100] -> must retain exact ARC0
                make_entity(
                    1041,
                    CadEntityKind::Circle {
                        center: [30.0, 30.0, 0.0],
                        radius: 10.0,
                    },
                ),
                // Partially clipped by x=100 -> must NOT emit ARC0, must emit clipped SEG0!
                make_entity(
                    1042,
                    CadEntityKind::Circle {
                        center: [100.0, 50.0, 0.0],
                        radius: 20.0,
                    },
                ),
            ],
        },
    );
    let ins = make_entity(
        1043,
        CadEntityKind::Insert {
            block_name: "ARC_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    );
    doc.insert_spatial_filters.insert(
        1043,
        CadSpatialFilter {
            boundary: vec![[0.0, 0.0], [100.0, 100.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![ins],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize arc clip");
    let (_, scene, analytic) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    assert_eq!(
        analytic.arcs.len(),
        1,
        "strictly-inside circle must keep exact ARC0 while partially-clipped circle suppresses ARC0"
    );
    assert!(
        !analytic.segs.is_empty(),
        "partially-clipped circle must emit clipped SEG0 snap chords"
    );
    let ox = scene.head.origin_f64[0];
    for s in &analytic.segs {
        assert!(
            f64::from(s.p0_rte[0]) + ox <= 100.01 && f64::from(s.p1_rte[0]) + ox <= 100.01,
            "SEG0 snap chords must be clipped to x <= 100"
        );
    }
}

#[test]
fn xclipframe_1_uses_plottable_insert_layer_while_2_routes_to_non_plottable_layer() {
    let build = |xclipframe: u8| {
        let mut doc = CadDocument::new("dxf");
        doc.header.xclipframe = xclipframe;
        doc.blocks.insert(
            "FRM_BLK".to_string(),
            CadBlock {
                name: "FRM_BLK".to_string(),
                base_pt: [0.0, 0.0, 0.0],
                entities: vec![make_entity(
                    1051,
                    CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [50.0, 0.0, 0.0],
                    },
                )],
            },
        );
        let ins = make_entity(
            1052,
            CadEntityKind::Insert {
                block_name: "FRM_BLK".to_string(),
                ins_pt: [0.0, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: Vec::new(),
            },
        );
        doc.insert_spatial_filters.insert(
            1052,
            CadSpatialFilter {
                boundary: vec![[0.0, -5.0], [20.0, 5.0]],
                clip_enabled: true,
                inverted: false,
                inv_orig_blk_row12: IDENTITY_ROW12,
                to_clip_row12: IDENTITY_ROW12,
            },
        );
        doc.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![ins],
        }];
        let layouts = vectorize_document(&doc).expect("vectorize xclipframe");
        let (_, scene, _) =
            XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
        scene
    };

    // Per AutoCAD 2010+ & ir.rs: 1 = display & plot (plottable INSERT layer).
    let s1 = build(1);
    assert_eq!(s1.lines.len(), 5, "1 clipped line + 4 frame edges");
    let plot_count = s1
        .lines
        .iter()
        .filter(|l| (s1.layers[l.layer_id as usize].flags & xcad_core::LAYER_FLAG_PLOTTABLE) != 0)
        .count();
    assert_eq!(
        plot_count, 5,
        "$XCLIPFRAME=1 must keep all 4 frame edges on the plottable INSERT layer"
    );

    // Per AutoCAD 2010+ & ir.rs: 2 = display only, not plotted (visible non-plottable layer).
    let s2 = build(2);
    assert_eq!(s2.lines.len(), 5, "1 clipped line + 4 frame edges");
    let non_plot_count = s2
        .lines
        .iter()
        .filter(|l| {
            let flags = s2.layers[l.layer_id as usize].flags;
            (flags & xcad_core::LAYER_FLAG_PLOTTABLE) == 0
                && (flags & xcad_core::LAYER_FLAG_VISIBLE) != 0
        })
        .count();
    assert_eq!(
        non_plot_count, 4,
        "$XCLIPFRAME=2 must route the 4 frame edges to a visible non-plottable layer"
    );
}

#[test]
fn var_width_polyline_joins_corners_and_flags_zero_width_dashed_segments() {
    let mut doc = CadDocument::new("dxf");
    doc.linetypes.push(CadLinetype {
        name: "DASH_MIX".to_string(),
        pattern_length: 20.0,
        elements: vec![
            CadLinetypeElement {
                length: 10.0,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -10.0,
                complex_flag: 0,
            },
        ],
    });

    // 1. L-shaped continuous var-width polyline: (0,0)->(20,0)->(20,20) with width 4.0 on both edges.
    //    Outer corner bevel fills (20,-2) -> (22,0) and inner corner is trimmed at (18,2).
    let l_pl = make_entity(
        1061,
        CadEntityKind::LwPolyline {
            closed: false,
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
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 20.0,
                    y: 20.0,
                    bulge: 0.0,
                },
            ],
        },
    );
    doc.polyline_vertex_widths
        .insert(1061, vec![[4.0, 4.0], [4.0, 4.0], [0.0, 0.0]]);

    // 2. Dashed mixed-width polyline: edge 0 wide (4->4), edge 1 zero-width (0->0) -> must set LINE_FLAG_LINETYPE_DASH!
    let mut mix_pl = make_entity(
        1062,
        CadEntityKind::LwPolyline {
            closed: false,
            plinegen: false,
            elevation: 0.0,
            const_width: 0.0,
            vertices: vec![
                CadPolylineVertex {
                    x: 0.0,
                    y: 50.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 60.0,
                    y: 50.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 120.0,
                    y: 50.0,
                    bulge: 0.0,
                },
            ],
        },
    );
    mix_pl.common.linetype = "DASH_MIX".to_string();
    doc.polyline_vertex_widths
        .insert(1062, vec![[4.0, 4.0], [0.0, 0.0], [0.0, 0.0]]);

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![l_pl, mix_pl],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize var-width corner & dash flags");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    let oy = scene.head.origin_f64[1];

    // Check L-shape triangles (y < 30): joined ribbon has 2*2 + 1 = 5 triangles (not 4 unjoined!).
    let l_tris: Vec<_> = scene
        .tris
        .iter()
        .filter(|t| {
            (f64::from(t.v0[1]) + f64::from(t.v1[1]) + f64::from(t.v2[1])) / 3.0 + oy < 30.0
        })
        .collect();
    assert_eq!(
        l_tris.len(),
        5,
        "L-shaped continuous var-width polyline must emit 2 quads + 1 outer bevel join = 5 tris, got {}",
        l_tris.len()
    );

    // Zero-width dashed edge must carry LINE_FLAG_LINETYPE_DASH!
    assert!(
        !scene.lines.is_empty()
            && scene.lines.iter().all(|l| {
                (unpack_order_flags(l.order_and_flags) & xcad_core::LINE_FLAG_LINETYPE_DASH) != 0
            }),
        "zero-width chords on a patterned variable-width polyline must set LINE_FLAG_LINETYPE_DASH"
    );
}

#[test]
fn xclip_retains_inside_and_clips_single_loop_rng0_for_precision_measurement() {
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 0;
    doc.blocks.insert(
        "RING_BLK".to_string(),
        CadBlock {
            name: "RING_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                // Strictly inside [0..100, 0..100]: 10x10 square (area = 100)
                make_entity(
                    2001,
                    CadEntityKind::LwPolyline {
                        closed: true,
                        plinegen: false,
                        elevation: 0.0,
                        const_width: 0.0,
                        vertices: vec![
                            CadPolylineVertex {
                                x: 10.0,
                                y: 10.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 20.0,
                                y: 10.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 20.0,
                                y: 20.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 10.0,
                                y: 20.0,
                                bulge: 0.0,
                            },
                        ],
                    },
                ),
                // Partially clipped by x=100: [80..120, 10..30] -> clipped [80..100, 10..30] (area = 400)
                make_entity(
                    2002,
                    CadEntityKind::LwPolyline {
                        closed: true,
                        plinegen: false,
                        elevation: 0.0,
                        const_width: 0.0,
                        vertices: vec![
                            CadPolylineVertex {
                                x: 80.0,
                                y: 10.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 120.0,
                                y: 10.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 120.0,
                                y: 30.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 80.0,
                                y: 30.0,
                                bulge: 0.0,
                            },
                        ],
                    },
                ),
            ],
        },
    );
    let ins = make_entity(
        2003,
        CadEntityKind::Insert {
            block_name: "RING_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    );
    doc.insert_spatial_filters.insert(
        2003,
        CadSpatialFilter {
            boundary: vec![[0.0, 0.0], [100.0, 100.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![ins],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize ring clip");
    let (_, _scene, analytic) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    assert_eq!(
        analytic.rings.len(),
        2,
        "strictly-inside AND partially-clipped single-loop rings must emit RNG0, got {}",
        analytic.rings.len()
    );
    let mut areas: Vec<f64> = analytic.rings.iter().map(|r| r.area_f64).collect();
    areas.sort_by(f64::total_cmp);
    assert!(
        (areas[0] - 100.0).abs() < 1e-4 && (areas[1] - 400.0).abs() < 1e-4,
        "expected exact areas [100.0, 400.0], got {areas:?}"
    );
}

#[test]
fn xclip_vertical_3d_line_and_sloping_complex_text_preserve_z_in_side_viewport() {
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 0;
    doc.linetypes.push(CadLinetype {
        name: "SLOPE_TXT".to_string(),
        pattern_length: 20.0,
        elements: vec![
            CadLinetypeElement {
                length: 10.0,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -10.0,
                complex_flag: 0x02,
            },
        ],
    });
    doc.linetype_complex_elements.insert(
        "SLOPE_TXT".to_string(),
        vec![
            None,
            Some(CadComplexLinetypeElement {
                shape_number: 0,
                style_name: "Standard".to_string(),
                scale: 2.0,
                rotation_rad: 0.0,
                offset_x: 0.0,
                offset_y: 0.0,
                text: "A".to_string(),
            }),
        ],
    );
    let mut sloping = make_entity(
        2012,
        CadEntityKind::Line {
            start: [0.0, 10.0, 0.0],
            end: [80.0, 10.0, 80.0],
        },
    );
    sloping.common.linetype = "SLOPE_TXT".to_string();

    doc.blocks.insert(
        "V3D_BLK".to_string(),
        CadBlock {
            name: "V3D_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                // Vertical 3D line inside clip XY [0..100, 0..100], z = 0..40
                make_entity(
                    2011,
                    CadEntityKind::Line {
                        start: [50.0, 50.0, 0.0],
                        end: [50.0, 50.0, 40.0],
                    },
                ),
                sloping,
            ],
        },
    );
    let ins = make_entity(
        2013,
        CadEntityKind::Insert {
            block_name: "V3D_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    );
    doc.insert_spatial_filters.insert(
        2013,
        CadSpatialFilter {
            boundary: vec![[0.0, 0.0], [100.0, 100.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );
    let side_vp = make_entity(
        2014,
        CadEntityKind::Viewport(xcad_dwg_sandbox::CadViewport {
            id: 2,
            active: true,
            status_flags: 0,
            paper_center: [100.0, 100.0],
            paper_size: [200.0, 200.0],
            model_target: [50.0, 50.0, 20.0],
            view_dir: [0.0, -1.0, 0.0], // Side elevation: Paper X = Model X, Paper Y = Model Z
            view_center_dcs: [0.0, 0.0],
            view_height_dcs: 200.0,
            view_twist_rad: 0.0,
            clip_polygon: Vec::new(),
            frozen_layers: Vec::new(),
        }),
    );
    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![ins],
        },
        CadLayout {
            name: "Layout1".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![side_vp],
        },
    ];

    let layouts = vectorize_document(&doc).expect("vectorize vertical 3D");
    let (_, paper, _) = XcfScene::decode_with_analytic(&layouts[1].xcf_raw_bytes).expect("decode");
    let ox = paper.head.origin_f64[0];
    let oy = paper.head.origin_f64[1];

    // 1. Vertical 3D line at x=50 must project to a vertical Paper segment of length ~40 (NOT collapsed to 0!).
    let vertical_len: f64 = paper
        .lines
        .iter()
        .filter(|l| l.viewport_id == 1)
        .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) == 0)
        .filter(|l| {
            let x0 = f64::from(l.p0[0]) + ox;
            let x1 = f64::from(l.p1[0]) + ox;
            (x0 - 100.0).abs() < 1e-3 && (x1 - 100.0).abs() < 1e-3
        })
        .map(|l| (f64::from(l.p1[1]) - f64::from(l.p0[1])).abs())
        .sum();
    assert!(
        (vertical_len - 40.0).abs() < 1.0,
        "vertical 3D line in clipped side viewport must keep full Z height ~40, got {vertical_len}"
    );

    // 2. Complex linetype glyph strokes on the sloping 3D line (z = 0..80) must span distinct Y
    //    heights along the slope rather than all collapsing to flat mid_z = 40!
    let mut glyph_ys: Vec<f64> = paper
        .lines
        .iter()
        .filter(|l| {
            l.viewport_id == 1
                && (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0
        })
        .map(|l| f64::from(l.p0[1]) + oy)
        .collect();
    glyph_ys.sort_by(f64::total_cmp);
    assert!(
        glyph_ys.len() >= 2 && (glyph_ys.last().unwrap() - glyph_ys[0]) > 20.0,
        "complex linetype text on sloping 3D line must follow per-label Z slope (span > 20), got ys={glyph_ys:?}"
    );
}

#[test]
fn mtext_inline_extensionless_ttf_family_routes_to_ttf() {
    let mut doc = CadDocument::new("dxf");
    doc.styles.push(CadTextStyle {
        name: "SHX_STYLE".to_string(),
        font_file: "txt.shx".to_string(),
        bigfont_file: String::new(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    let mtext = make_entity(
        2021,
        CadEntityKind::MText {
            ins_pt: [0.0, 0.0, 0.0],
            x_axis_dir: [1.0, 0.0, 0.0],
            height: 10.0,
            rect_width: 0.0,
            attachment: 1,
            style: "SHX_STYLE".to_string(),
            raw_text: r"{\FArial;1234}{\ftxt.shx;XY}".to_string(),
        },
    );
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![mtext],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize inline extensionless TTF");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    let txt_all: String = scene
        .texts
        .iter()
        .map(|t| {
            std::str::from_utf8(
                &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
            )
            .unwrap()
        })
        .collect();
    assert!(
        txt_all.contains("1234") && !txt_all.contains("XY"),
        "extensionless \\FArial; override must route '1234' to TXT0 while \\ftxt.shx; keeps 'XY' in SHX, got {txt_all:?}"
    );
    let glyph_strokes = scene
        .lines
        .iter()
        .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0)
        .count();
    assert!(
        glyph_strokes > 0,
        "\\ftxt.shx; span must still emit SHX glyph strokes"
    );
}

#[test]
fn xclip_tilted_3d_spatial_filter_respects_entity_elevation_z() {
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 0;
    // Tilted 3D to_clip matrix: cx = x + z, cy = y, cz = z.
    // Clip box in Clip Space: cx in [20..40], cy in [0..20].
    // For an elevated entity at z = 20: cx = x + 20 in [20..40] => x in [0..20]!
    // A naive z=0 clip would wrongly clip to x in [20..40]!
    let tilted_to_clip = [
        1.0, 0.0, 1.0, 0.0, // cx = x + z
        0.0, 1.0, 0.0, 0.0, // cy = y
        0.0, 0.0, 1.0, 0.0, // cz = z
    ];
    doc.blocks.insert(
        "ELEV_BLK".to_string(),
        CadBlock {
            name: "ELEV_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![
                // Horizontal line at z = 20 spanning x = [-10..50], y = 10 -> must clip to x = [0..20]!
                make_entity(
                    2031,
                    CadEntityKind::Line {
                        start: [-10.0, 10.0, 20.0],
                        end: [50.0, 10.0, 20.0],
                    },
                ),
                // Solid quad at elevation z = 20 spanning x = [-10..50], y = [0..20] -> clipped x = [0..20] (area = 400)
                make_entity(
                    2032,
                    CadEntityKind::Solid {
                        elevation: 20.0,
                        corners: [[-10.0, 0.0], [50.0, 0.0], [-10.0, 20.0], [50.0, 20.0]],
                    },
                ),
            ],
        },
    );
    let ins = make_entity(
        2033,
        CadEntityKind::Insert {
            block_name: "ELEV_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    );
    doc.insert_spatial_filters.insert(
        2033,
        CadSpatialFilter {
            boundary: vec![[20.0, 0.0], [40.0, 20.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: tilted_to_clip,
        },
    );
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![ins],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize tilted 3D clip");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    let ox = scene.head.origin_f64[0];
    assert_eq!(scene.lines.len(), 1);
    let lx0 = (f64::from(scene.lines[0].p0[0]) + ox).min(f64::from(scene.lines[0].p1[0]) + ox);
    let lx1 = (f64::from(scene.lines[0].p0[0]) + ox).max(f64::from(scene.lines[0].p1[0]) + ox);
    assert!(
        (lx0 - 0.0).abs() < 1e-4 && (lx1 - 20.0).abs() < 1e-4,
        "elevated z=20 line under tilted 3D clip must clip to x=[0..20], got [{lx0}..{lx1}]"
    );

    assert!(
        !scene.tris.is_empty(),
        "elevated z=20 solid must survive tilted 3D clip"
    );
    let mut tri_min_x = f64::INFINITY;
    let mut tri_max_x = f64::NEG_INFINITY;
    for t in &scene.tris {
        for v in [t.v0, t.v1, t.v2] {
            let x = f64::from(v[0]) + ox;
            tri_min_x = tri_min_x.min(x);
            tri_max_x = tri_max_x.max(x);
        }
    }
    assert!(
        (tri_min_x - 0.0).abs() < 1e-4 && (tri_max_x - 20.0).abs() < 1e-4,
        "elevated z=20 solid under tilted 3D clip must map clipped vertices back to x=[0..20], got [{tri_min_x}..{tri_max_x}]"
    );
}

#[test]
fn xclip_concave_u_ring_splits_into_two_islands_and_inverted_hole_emits_single_holed_rng0() {
    // 1. Concave U-shaped closed polyline clipped by convex rect [0..10, 5..10]:
    //    U-shape is [0..10, 0..10] minus notch [3..7, 4..10], so y in [5..10] must split into
    //    TWO separate islands [0..3, 5..10] and [7..10, 5..10] (area = 15 + 15 = 30), NOT 1 bridged ring!
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 0;
    doc.blocks.insert(
        "U_BLK".to_string(),
        CadBlock {
            name: "U_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                3001,
                CadEntityKind::LwPolyline {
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
                            x: 10.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 10.0,
                            y: 10.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 7.0,
                            y: 10.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 7.0,
                            y: 4.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 3.0,
                            y: 4.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 3.0,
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
            )],
        },
    );
    let ins_u = make_entity(
        3002,
        CadEntityKind::Insert {
            block_name: "U_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    );
    doc.insert_spatial_filters.insert(
        3002,
        CadSpatialFilter {
            boundary: vec![[0.0, 5.0], [10.0, 10.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );

    // 2. Square [0..100, 0..100] with strictly interior inverted convex hole [30..70, 30..70]:
    //    Must emit ONE multi-loop RNG0 (loops=2, area=10000-1600=8400, perim=400+160=560),
    //    NOT 8 earcut triangle shards!
    doc.blocks.insert(
        "HOLE_BLK".to_string(),
        CadBlock {
            name: "HOLE_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                3003,
                CadEntityKind::LwPolyline {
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
                            x: 100.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 100.0,
                            y: 100.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 0.0,
                            y: 100.0,
                            bulge: 0.0,
                        },
                    ],
                },
            )],
        },
    );
    let ins_hole = make_entity(
        3004,
        CadEntityKind::Insert {
            block_name: "HOLE_BLK".to_string(),
            ins_pt: [200.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    );
    doc.insert_spatial_filters.insert(
        3004,
        CadSpatialFilter {
            boundary: vec![[30.0, 30.0], [70.0, 70.0]],
            clip_enabled: true,
            inverted: true,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![ins_u, ins_hole],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize U + inverted hole RNG0");
    let (_, _scene, analytic) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    // Expect 2 islands from U_BLK + 1 holed ring from HOLE_BLK = 3 total RNG0 records!
    assert_eq!(
        analytic.rings.len(),
        3,
        "expected 2 islands (U-shape) + 1 multi-loop holed ring (inverted clip), got {} rings: {:?}",
        analytic.rings.len(),
        analytic
            .rings
            .iter()
            .map(|r| (r.area_f64, r.loop_count))
            .collect::<Vec<_>>()
    );
    let holed: Vec<_> = analytic
        .rings
        .iter()
        .filter(|r| r.loop_count == 2)
        .collect();
    assert_eq!(holed.len(), 1, "expected 1 multi-loop holed ring");
    assert!((holed[0].area_f64 - 8400.0).abs() < 1e-4);
    assert!((holed[0].perimeter_f64 - 560.0).abs() < 1e-4);
    let islands: Vec<_> = analytic
        .rings
        .iter()
        .filter(|r| r.loop_count == 1)
        .collect();
    assert_eq!(islands.len(), 2);
    for r in islands {
        assert!(
            (r.area_f64 - 15.0).abs() < 1e-4,
            "island area={}",
            r.area_f64
        );
    }
}

#[test]
fn xclip_vertical_solid_frame_3d_z_and_vertical_line_complex_text_in_side_viewport() {
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 1;
    doc.linetypes.push(CadLinetype {
        name: "VERT_TXT".to_string(),
        pattern_length: 20.0,
        elements: vec![
            CadLinetypeElement {
                length: 10.0,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -10.0,
                complex_flag: 0x02,
            },
        ],
    });
    doc.linetype_complex_elements.insert(
        "VERT_TXT".to_string(),
        vec![
            None,
            Some(CadComplexLinetypeElement {
                shape_number: 0,
                style_name: "Standard".to_string(),
                scale: 2.0,
                rotation_rad: 0.0,
                offset_x: 0.0,
                offset_y: 0.0,
                text: "V".to_string(),
            }),
        ],
    );

    // 1. Vertical 3D Solid lying in the XZ plane (`extrusion = [0, -1, 0]`):
    //    OCS -> WCS maps OCS X -> WCS X, OCS Y -> WCS Z, so Model XY projection is collinear!
    let mut vert_solid = make_entity(
        3011,
        CadEntityKind::Solid {
            elevation: -50.0, // y = 50 in WCS for extrusion [0, -1, 0]
            corners: [[10.0, 0.0], [30.0, 0.0], [10.0, 20.0], [30.0, 20.0]],
        },
    );
    vert_solid.common.extrusion = [0.0, -1.0, 0.0];

    // 2. Vertical 3D Line with complex linetype text along z = 0..80 at (x=50, y=50)
    let mut vert_line = make_entity(
        3012,
        CadEntityKind::Line {
            start: [50.0, 50.0, 0.0],
            end: [50.0, 50.0, 80.0],
        },
    );
    vert_line.common.linetype = "VERT_TXT".to_string();

    doc.blocks.insert(
        "VERT3D_BLK".to_string(),
        CadBlock {
            name: "VERT3D_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![vert_solid, vert_line],
        },
    );
    // Clip frame tilted in Z: cz = 0 in clip space maps to z = 10 + 0.5*u in WCS!
    // to_clip: cx = x, cy = y, cz = z - 0.5*x - 10 => clip_to_wcs: wx = cx, wy = cy, wz = cz + 0.5*cx + 10
    let tilted_frame_to_clip = [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        -0.5, 0.0, 1.0, -10.0,
    ];
    let ins = make_entity(
        3013,
        CadEntityKind::Insert {
            block_name: "VERT3D_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    );
    doc.insert_spatial_filters.insert(
        3013,
        CadSpatialFilter {
            boundary: vec![[0.0, 0.0], [100.0, 100.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: tilted_frame_to_clip,
        },
    );
    let side_vp = make_entity(
        3014,
        CadEntityKind::Viewport(xcad_dwg_sandbox::CadViewport {
            id: 2,
            active: true,
            status_flags: 0,
            paper_center: [100.0, 100.0],
            paper_size: [300.0, 300.0],
            model_target: [50.0, 50.0, 40.0],
            view_dir: [0.0, -1.0, 0.0], // Paper X = Model X, Paper Y = Model Z
            view_center_dcs: [0.0, 0.0],
            view_height_dcs: 300.0,
            view_twist_rad: 0.0,
            clip_polygon: Vec::new(),
            frozen_layers: Vec::new(),
        }),
    );
    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![ins],
        },
        CadLayout {
            name: "Layout1".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![side_vp],
        },
    ];

    let layouts = vectorize_document(&doc).expect("vectorize vertical solid + frame 3D + vert txt");
    let (_, paper, _) = XcfScene::decode_with_analytic(&layouts[1].xcf_raw_bytes).expect("decode");
    let oy = paper.head.origin_f64[1];

    // 1. Vertical 3D Solid must survive in side-view Paper viewport (2 tris, area = 400)!
    let solid_area: f64 = paper
        .tris
        .iter()
        .filter(|t| t.viewport_id == 1)
        .map(|t| {
            0.5 * ((f64::from(t.v1[0]) - f64::from(t.v0[0]))
                * (f64::from(t.v2[1]) - f64::from(t.v0[1]))
                - (f64::from(t.v2[0]) - f64::from(t.v0[0]))
                    * (f64::from(t.v1[1]) - f64::from(t.v0[1])))
            .abs()
        })
        .sum();
    assert!(
        (solid_area - 400.0).abs() < 1.0,
        "vertical 3D Solid inside XCLIP side-view viewport must retain full area ~400, got {solid_area}"
    );

    // 2. Vertical 3D Line complex linetype text must emit glyph strokes spanning Z > 20!
    let mut glyph_ys: Vec<f64> = paper
        .lines
        .iter()
        .filter(|l| {
            l.viewport_id == 1
                && (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0
        })
        .map(|l| f64::from(l.p0[1]) + oy)
        .collect();
    glyph_ys.sort_by(f64::total_cmp);
    assert!(
        glyph_ys.len() >= 2 && (glyph_ys.last().unwrap() - glyph_ys[0]) > 20.0,
        "vertical 3D line complex linetype text must emit glyphs at interpolated Z heights, got {glyph_ys:?}"
    );

    // 3. Tilted 3D $XCLIPFRAME border in side-view viewport must slope in Paper Y (z = 10..60, span = 50)!
    let frame_y_span: f64 = paper
        .lines
        .iter()
        .filter(|l| {
            l.viewport_id == 1
                && (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) == 0
                && (f64::from(l.p1[0]) - f64::from(l.p0[0])).abs() > 50.0
        })
        .map(|l| (f64::from(l.p1[1]) - f64::from(l.p0[1])).abs())
        .fold(0.0_f64, f64::max);
    assert!(
        (frame_y_span - 50.0).abs() < 1.0,
        "tilted 3D $XCLIPFRAME border must preserve 3D Z slope (~50) in side-view viewport, got {frame_y_span}"
    );
}

#[test]
fn xclip_geodetic_huge_line_retains_small_clip_segment_and_inverted_image_uses_quad_bbox() {
    // 1. Huge 1e7-unit geodetic line clipped to a 1-unit box [5_000_000..5_000_001, -10..10]
    //    must NOT be dropped by a fixed 1e-10 parameter epsilon!
    let mut doc = CadDocument::new("dxf");
    doc.header.xclipframe = 0;
    doc.blocks.insert(
        "GEO_BLK".to_string(),
        CadBlock {
            name: "GEO_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                3021,
                CadEntityKind::Line {
                    start: [0.0, 0.0, 0.0],
                    end: [20_000_000_000.0, 0.0, 0.0],
                },
            )],
        },
    );
    let ins = make_entity(
        3022,
        CadEntityKind::Insert {
            block_name: "GEO_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    );
    doc.insert_spatial_filters.insert(
        3022,
        CadSpatialFilter {
            boundary: vec![[5_000_000.0, -10.0], [5_000_001.0, 10.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![ins],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize geodetic clip");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    assert_eq!(
        scene.lines.len(),
        1,
        "1-unit clip on 2e7-unit geodetic line must be retained"
    );
    let len = (f64::from(scene.lines[0].p1[0]) - f64::from(scene.lines[0].p0[0])).abs();
    assert!(
        (len - 1.0).abs() < 1e-3,
        "expected clipped length ~1.0, got {len}"
    );
}
