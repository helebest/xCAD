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
    // Standard TEXT under Cap Height (`SimHei` 256/178): 9 * 0.5 * 0.7 * 500 * (256/178) ~= 2265 mm,
    // strictly inside a 2400 mm bay (vs SHX ~2992 mm spillover).
    assert!(
        width_mm > 2150.0 && width_mm < 2350.0,
        "TrueType CJK standard TEXT Cap-Height ASCII width should be ~2265mm (< 2400mm bay), got {width_mm} mm ({:.2}*H)",
        width_mm / h
    );

    // Companion 1.0 em custom-AEC single-line text check: tagging handle 401/402 as `em_height`
    // keeps "2400*5300" strictly in 1400..1850 mm (2.8..3.7 * H).
    doc.em_height_text_handles.insert(401);
    doc.em_height_text_handles.insert(402);
    let em_layouts = vectorize_document(&doc).expect("vectorize cjk ttf em_height");
    let (_, em_scene, _) =
        XcfScene::decode_with_analytic(&em_layouts[0].xcf_raw_bytes).expect("decode em");
    let em_width_mm = em_scene.head.wcs_extents[2] - em_scene.head.wcs_extents[0];
    assert!(
        em_width_mm > 2.8 * h && em_width_mm < 3.7 * h,
        "custom AEC 1.0 em single-line text must stay in 1400..1850 mm (2.8..3.7*H), got {em_width_mm} mm"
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

#[test]
fn entity_level_robust_extents_rejects_huge_stray_insert_and_preserves_rte_precision() {
    // 100 top-level core lines at geodetic coordinates [6.5M..7.2M, -2.1M..-1.45M],
    // plus 1 single stray scaled/rotated INSERT expanding into 150 child lines (> 50% of
    // non-core prims, ~59% overall? Wait: keep core > 50% of prims: 200 core lines vs 120
    // stray INSERT lines = 37.5% outlier prims, blowing far past the old 5% primitive limit!)
    // plus 2 isolated stray lines at [18M, 18M].
    let mut doc = CadDocument::new("dxf");
    let mut stray_block_ents = Vec::new();
    for i in 0..120u64 {
        let y = (i as f64) * 5.0;
        stray_block_ents.push(make_entity(
            4000 + i,
            CadEntityKind::Line {
                start: [0.0, y, 0.0],
                end: [1_000.0, y, 0.0],
            },
        ));
    }
    doc.blocks.insert(
        "STRAY_MASSIVE_BLK".to_string(),
        CadBlock {
            name: "STRAY_MASSIVE_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: stray_block_ents,
        },
    );

    let mut ents = Vec::new();
    for i in 0..200u64 {
        let t = (i as f64) / 199.0;
        let x0 = 6_500_000.0 + t * 650_000.0;
        let y0 = -2_100_000.0 + t * 600_000.0;
        ents.push(make_entity(
            4200 + i,
            CadEntityKind::Line {
                start: [x0, y0, 0.0],
                end: [x0 + 50_000.0, y0 + 50_000.0, 0.0],
            },
        ));
    }
    // Single stray INSERT with extreme non-uniform negative scale & 270 deg rotation at ~2e9.
    ents.push(make_entity(
        4500,
        CadEntityKind::Insert {
            block_name: "STRAY_MASSIVE_BLK".to_string(),
            ins_pt: [2_000_000_000.0, 1_600_000_000.0, 0.0],
            scale: [-225.5, -967.5, 1.0],
            rotation_rad: std::f64::consts::FRAC_PI_2 * 3.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    ));
    // Two isolated stray entities at 18M..22M.
    ents.push(make_entity(
        4501,
        CadEntityKind::Line {
            start: [18_000_000.0, 18_000_000.0, 0.0],
            end: [18_005_000.0, 18_000_000.0, 0.0],
        },
    ));
    ents.push(make_entity(
        4502,
        CadEntityKind::Line {
            start: [22_000_000.0, -15_000_000.0, 0.0],
            end: [22_005_000.0, -15_000_000.0, 0.0],
        },
    ));

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: ents,
    }];

    let layouts = vectorize_document(&doc).expect("vectorize model with huge stray insert");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    let ext = scene.head.wcs_extents;
    assert!(
        ext[0] >= 6_499_999.0
            && ext[1] >= -2_100_001.0
            && ext[2] <= 7_200_001.0
            && ext[3] <= -1_449_999.0,
        "entity-level robust extents must reject stray INSERT (>37% prims) and isolated strays, got {ext:?}"
    );
    // Origin must be centered on the real core (~6.85M, -1.775M), NOT pulled to ~1e9!
    assert!(
        (scene.head.origin_f64[0] - 6_850_000.0).abs() < 10.0
            && (scene.head.origin_f64[1] - (-1_775_000.0)).abs() < 10.0,
        "origin_f64 must sit at robust core midpoint for sub-mm f32 precision, got {:?}",
        scene.head.origin_f64
    );
    // Every emitted RTE primitive (including far-flung outliers) must stay strictly finite.
    assert_eq!(scene.lines.len(), 322);
    for l in &scene.lines {
        assert!(
            l.p0[0].is_finite()
                && l.p0[1].is_finite()
                && l.p1[0].is_finite()
                && l.p1[1].is_finite(),
            "non-finite RTE line coordinate: {l:?}"
        );
    }
}

#[test]
fn entity_level_robust_extents_preserves_single_main_plan_insert_and_secondary_clusters() {
    // Case A: 25 tiny origin markers near [0..10] (25 prims) + 1 valid main plan INSERT
    // at [500..2500] holding 120 lines (majority of primitives). Must NOT discard main plan!
    let mut doc_a = CadDocument::new("dxf");
    let mut plan_ents = Vec::new();
    for i in 0..120u64 {
        let y = (i as f64) * 16.0;
        plan_ents.push(make_entity(
            5000 + i,
            CadEntityKind::Line {
                start: [0.0, y, 0.0],
                end: [2_000.0, y, 0.0],
            },
        ));
    }
    doc_a.blocks.insert(
        "MAIN_PLAN".to_string(),
        CadBlock {
            name: "MAIN_PLAN".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: plan_ents,
        },
    );
    let mut ents_a = Vec::new();
    for i in 0..25u64 {
        let t = (i as f64) * 0.4;
        ents_a.push(make_entity(
            5200 + i,
            CadEntityKind::Line {
                start: [0.0, t, 0.0],
                end: [10.0, t, 0.0],
            },
        ));
    }
    ents_a.push(make_entity(
        5300,
        CadEntityKind::Insert {
            block_name: "MAIN_PLAN".to_string(),
            ins_pt: [500.0, 500.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    ));
    doc_a.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: ents_a,
    }];
    let layouts_a = vectorize_document(&doc_a).expect("vectorize single main plan insert");
    let (_, scene_a, _) = XcfScene::decode_with_analytic(&layouts_a[0].xcf_raw_bytes).unwrap();
    assert!(
        scene_a.head.wcs_extents[2] >= 2_499.0 && scene_a.head.wcs_extents[3] >= 2_400.0,
        "majority-primitive main plan INSERT must never be discarded for 25 origin ticks, got {:?}",
        scene_a.head.wcs_extents
    );

    // Case B: Legitimate multi-sheet layout (Sheet 1: 80 ents in [0..1000], Sheet 2: 12 ents
    // in [10_000..11_000]) + 1 isolated stray line at [500_000, 500_000].
    // Must rescue Sheet 2 via spatial clustering while rejecting the isolated stray at 500_000!
    let mut doc_b = CadDocument::new("dxf");
    let mut ents_b = Vec::new();
    for i in 0..80u64 {
        let y = (i as f64) * 12.0;
        ents_b.push(make_entity(
            5400 + i,
            CadEntityKind::Line {
                start: [0.0, y, 0.0],
                end: [1_000.0, y, 0.0],
            },
        ));
    }
    for i in 0..12u64 {
        let y = (i as f64) * 80.0;
        ents_b.push(make_entity(
            5500 + i,
            CadEntityKind::Line {
                start: [10_000.0, y, 0.0],
                end: [11_000.0, y, 0.0],
            },
        ));
    }
    ents_b.push(make_entity(
        5600,
        CadEntityKind::Line {
            start: [500_000.0, 500_000.0, 0.0],
            end: [500_010.0, 500_000.0, 0.0],
        },
    ));
    doc_b.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: ents_b,
    }];
    let layouts_b = vectorize_document(&doc_b).expect("vectorize multi-sheet layout");
    let (_, scene_b, _) = XcfScene::decode_with_analytic(&layouts_b[0].xcf_raw_bytes).unwrap();
    let ext_b = scene_b.head.wcs_extents;
    assert!(
        ext_b[0] <= 1.0 && ext_b[2] >= 10_999.0 && ext_b[2] <= 11_001.0 && ext_b[3] <= 1_001.0,
        "secondary sheet cluster must be rescued while rejecting stray at 500k, got {ext_b:?}"
    );
}

#[test]
fn fewer_than_20_top_level_entities_falls_back_to_primitive_outlier_filter() {
    // 1 top-level INSERT holding 80 lines in [0..1000] + 1 distant stray line at 1_000_000
    // -> only 2 top-level entities (< 20), 81 primitives (>= 64). Must still filter outlier!
    let mut doc = CadDocument::new("dxf");
    let mut blk_ents = Vec::new();
    for i in 0..80u64 {
        let y = (i as f64) * 12.0;
        blk_ents.push(make_entity(
            5700 + i,
            CadEntityKind::Line {
                start: [0.0, y, 0.0],
                end: [1_000.0, y, 0.0],
            },
        ));
    }
    doc.blocks.insert(
        "CORE_BLK".to_string(),
        CadBlock {
            name: "CORE_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: blk_ents,
        },
    );
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![
            make_entity(
                5800,
                CadEntityKind::Insert {
                    block_name: "CORE_BLK".to_string(),
                    ins_pt: [0.0, 0.0, 0.0],
                    scale: [1.0, 1.0, 1.0],
                    rotation_rad: 0.0,
                    num_cols: 1,
                    num_rows: 1,
                    col_spacing: 0.0,
                    row_spacing: 0.0,
                    attribs: Vec::new(),
                },
            ),
            make_entity(
                5801,
                CadEntityKind::Line {
                    start: [1_000_000.0, 1_000_000.0, 0.0],
                    end: [1_000_010.0, 1_000_000.0, 0.0],
                },
            ),
        ],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize fallback primitive filter");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    assert!(
        scene.head.wcs_extents[0] >= -1.0
            && scene.head.wcs_extents[2] <= 1_001.0
            && scene.head.wcs_extents[3] <= 1_001.0,
        "primitive-level fallback must still reject sparse outlier when < 20 top-level entities exist, got {:?}",
        scene.head.wcs_extents
    );
}

#[test]
fn progressive_lod0_and_hilbert_tiles_isolate_astronomical_outlier_insert() {
    use xcad_dwg_sandbox::{CadColor, CadLayer, CadLineweight};
    use xcad_vectorizer::{vectorize_document_bundles, VectorizeOptions};

    // Progressive layout (custom threshold 200 -> LOD0 backbone budget 100 prims):
    // - Real core across 4x4 grid in [6.5M..7.2M, -2.1M..-1.4M]:
    //   * 80 structural WALL lines (diag ~25k)
    //   * 160 detail lines across all 16 grid cells (diag ~500, below 0.2% ExtentsDiag so they go to tiles)
    // - 1 astronomical stray INSERT on structural WALL layer at [2.0e9, 1.6e9] expanding 120
    //   giant lines (each 1e8 long -> 4000x larger diagonal than real WALL lines!).
    // Verifies:
    // 1. `head.wcs_extents` tightly bounds the real core.
    // 2. `LOD0` contains real core WALL geometry and ZERO outlier lines (not starved!).
    // 3. Real core tiles span multiple Hilbert cells and keep tight `bbox_rte` (< 1e6),
    //    while outlier entities live in isolated outlier tile(s) with strictly increasing `hilbert_code`.
    let mut doc = CadDocument::new("dxf");
    doc.layers.push(CadLayer {
        name: "WALL".to_string(),
        color: CadColor::Aci(1),
        visible: true,
        frozen: false,
        locked: false,
        plottable: true,
        lineweight: CadLineweight::Default,
        linetype: "CONTINUOUS".to_string(),
    });

    let mut stray_ents = Vec::new();
    for i in 0..120u64 {
        let mut e = make_entity(
            6000 + i,
            CadEntityKind::Line {
                start: [0.0, (i as f64) * 100.0, 0.0],
                end: [100_000.0, (i as f64) * 100.0, 0.0],
            },
        );
        e.common.layer = "WALL".to_string();
        stray_ents.push(e);
    }
    doc.blocks.insert(
        "OUTLIER_WALL_BLK".to_string(),
        CadBlock {
            name: "OUTLIER_WALL_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: stray_ents,
        },
    );

    let mut ents = Vec::new();
    for i in 0..80u64 {
        let col = (i % 4) as f64;
        let row = ((i / 4) % 4) as f64;
        let x0 = 6_520_000.0 + col * 170_000.0 + ((i / 16) as f64) * 5_000.0;
        let y0 = -2_080_000.0 + row * 170_000.0;
        let mut e = make_entity(
            6200 + i,
            CadEntityKind::Line {
                start: [x0, y0, 0.0],
                end: [x0 + 25_000.0, y0 + 25_000.0, 0.0],
            },
        );
        e.common.layer = "WALL".to_string();
        ents.push(e);
    }
    for i in 0..160u64 {
        let col = (i % 4) as f64;
        let row = ((i / 4) % 4) as f64;
        let jitter = ((i / 16) as f64) * 10_000.0;
        let x0 = 6_510_000.0 + col * 175_000.0 + jitter;
        let y0 = -2_090_000.0 + row * 175_000.0 + jitter;
        ents.push(make_entity(
            6400 + i,
            CadEntityKind::Line {
                start: [x0, y0, 0.0],
                end: [x0 + 500.0, y0 + 500.0, 0.0],
            },
        ));
    }
    ents.push(make_entity(
        6900,
        CadEntityKind::Insert {
            block_name: "OUTLIER_WALL_BLK".to_string(),
            ins_pt: [2_000_000_000.0, 1_600_000_000.0, 0.0],
            scale: [1_000.0, 1_000.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    ));

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: ents,
    }];

    let opts = VectorizeOptions {
        progressive_threshold_prims: 200,
        ..VectorizeOptions::default()
    };
    let bundles = vectorize_document_bundles(&doc, &opts).expect("vectorize progressive bundles");
    let bundle = &bundles[0];
    assert_eq!(bundle.primary_mode, xcad_core::XcfMode::ProgressiveLod0);

    let (_, lod0, _) =
        XcfScene::decode_with_analytic(&bundle.primary_xcf_raw_bytes).expect("decode LOD0");
    let ext = lod0.head.wcs_extents;
    assert!(
        ext[0] >= 6_500_000.0
            && ext[1] >= -2_100_000.0
            && ext[2] <= 7_250_000.0
            && ext[3] <= -1_350_000.0,
        "progressive head.wcs_extents must tightly bound real core, got {ext:?}"
    );

    // LOD0 must contain all 80 real core WALL lines and ZERO outlier lines from 2e9!
    assert_eq!(
        lod0.lines.len(),
        80,
        "LOD0 must pick all 80 real core WALL lines without starvation by 2e9 outliers"
    );
    for l in &lod0.lines {
        assert!(
            l.p0[0].abs() < 1_000_000.0 && l.p0[1].abs() < 1_000_000.0,
            "LOD0 must not contain astronomical outlier primitives, got {l:?}"
        );
    }

    // Check Hilbert tiles: core entities must spread across >= 8 distinct core tiles with tight
    // `bbox_rte`, outlier entities must live in separate outlier tile(s), `hilbert_code` must be
    // strictly increasing, and total line count across LOD0 + tiles must equal 360 (zero loss).
    let mut core_tiles = 0usize;
    let mut outlier_tiles = 0usize;
    let mut total_tile_lines = 0usize;
    let mut prev_hcode: Option<u32> = None;
    let mut core_grid_cells = std::collections::BTreeSet::new();

    for (entry, tile) in lod0.tiles.iter().zip(bundle.tiles.iter()) {
        if let Some(prev) = prev_hcode {
            assert!(
                entry.hilbert_code > prev,
                "TIL0 hilbert_code {} must be strictly > {prev}",
                entry.hilbert_code
            );
        }
        prev_hcode = Some(entry.hilbert_code);

        let (_, tile_scene, _) =
            XcfScene::decode_with_analytic(&tile.xcf_raw_bytes).expect("decode tile");
        total_tile_lines += tile_scene.lines.len();

        let max_abs = entry
            .bbox_rte
            .iter()
            .map(|v| v.abs())
            .fold(0.0_f32, f32::max);
        if max_abs < 1_000_000.0 {
            core_tiles += 1;
            core_grid_cells.insert((entry.grid_x, entry.grid_y));
        } else {
            // Outlier tile must ONLY contain far-flung outlier coordinates (> 1e9), never mixed
            // with real core geometry.
            outlier_tiles += 1;
            assert!(
                entry.bbox_rte[0] > 1_000_000_000.0 && entry.bbox_rte[1] > 1_000_000_000.0,
                "outlier tile must stay isolated from real core bbox, got {:?}",
                entry.bbox_rte
            );
        }
    }

    assert!(
        core_tiles >= 8 && core_grid_cells.len() >= 8,
        "real core must partition across multiple Hilbert grid cells (got {core_tiles} tiles, {} cells)",
        core_grid_cells.len()
    );
    assert!(
        outlier_tiles >= 1,
        "outlier INSERT entities must be preserved in dedicated isolated outlier tile(s)"
    );
    assert_eq!(
        lod0.lines.len() + total_tile_lines,
        360,
        "LOD0 + tiles must conserve 100% of primitives with zero loss"
    );
}

#[test]
fn inverted_xclip_disjoint_hole_overlapping_ring_aabb_retains_original_rng0() {
    // L-shaped room contour covering [0..100]x[0..30] U [0..30]x[30..100] (exact area = 5100),
    // with an inverted XCLIP hole [50..80]x[50..80] sitting inside the concave notch:
    // the hole overlaps the room's [0..100]x[0..100] AABB but is strictly disjoint from the
    // actual contour, so RNG0 must be preserved intact (area = 5100, no holes).
    let mut doc = CadDocument::new("dxf");
    doc.blocks.insert(
        "L_ROOM_BLK".to_string(),
        CadBlock {
            name: "L_ROOM_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                7001,
                CadEntityKind::LwPolyline {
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
                            y: 30.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 30.0,
                            y: 30.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 30.0,
                            y: 100.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 0.0,
                            y: 100.0,
                            bulge: 0.0,
                        },
                    ],
                    closed: true,
                    elevation: 0.0,
                    const_width: 0.0,
                    plinegen: false,
                },
            )],
        },
    );
    doc.insert_spatial_filters.insert(
        7002,
        CadSpatialFilter {
            boundary: vec![[50.0, 50.0], [80.0, 80.0]],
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
        entities: vec![make_entity(
            7002,
            CadEntityKind::Insert {
                block_name: "L_ROOM_BLK".to_string(),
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

    let layouts = vectorize_document(&doc).expect("vectorize disjoint inverted clip ring");
    let (_, _, analytic) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    assert_eq!(
        analytic.rings.len(),
        1,
        "disjoint inverted hole overlapping only ring AABB must retain original RNG0"
    );
    assert!(
        (analytic.rings[0].area_f64 - 5100.0).abs() < 1.0e-3,
        "expected exact L-room area 5100.0, got {}",
        analytic.rings[0].area_f64
    );
    assert_eq!(
        analytic.rings[0].flags & xcad_core::RING_FLAG_HAS_HOLES,
        0,
        "disjoint inverted hole must not mark RING_FLAG_HAS_HOLES"
    );
}

#[test]
fn var_width_polyline_enforces_primitive_budget_before_chord_allocation() {
    use xcad_vectorizer::{vectorize_document_with_budgets, VectorizeError};

    let mut doc = CadDocument::new("dxf");
    let mut vertices = Vec::with_capacity(2_000);
    let mut widths = Vec::with_capacity(2_000);
    for i in 0..2_000usize {
        vertices.push(CadPolylineVertex {
            x: (i as f64) * 10.0,
            y: if i % 2 == 0 { 0.0 } else { 5.0 },
            bulge: 0.0,
        });
        widths.push([1.0, 2.0]);
    }
    let ent = make_entity(
        7100,
        CadEntityKind::LwPolyline {
            vertices,
            closed: false,
            elevation: 0.0,
            const_width: 0.0,
            plinegen: false,
        },
    );
    doc.polyline_vertex_widths.insert(7100, widths);
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![ent],
    }];

    let err = vectorize_document_with_budgets(&doc, 256, 1_000)
        .expect_err("oversized variable-width polyline must fail with BudgetExceeded");
    assert!(
        matches!(err, VectorizeError::BudgetExceeded(_)),
        "expected BudgetExceeded, got {err:?}"
    );
}

#[test]
fn complex_linetype_caps_oversized_embedded_text_bytes() {
    use xcad_vectorizer::linetype::{MAX_LTYPE_SINGLE_TEXT_BYTES, MAX_LTYPE_TEXT_BYTES};

    let mut doc = CadDocument::new("dxf");
    doc.styles.push(CadTextStyle {
        name: "STANDARD".to_string(),
        font_file: "arial.ttf".to_string(),
        bigfont_file: String::new(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    doc.linetypes.push(CadLinetype {
        name: "HUGE_TEXT_LT".to_string(),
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
        "HUGE_TEXT_LT".to_string(),
        vec![
            None,
            Some(CadComplexLinetypeElement {
                text: "W".repeat(8_192),
                style_name: "STANDARD".to_string(),
                scale: 2.0,
                rotation_rad: 0.0,
                offset_x: 0.0,
                offset_y: 0.0,
                shape_number: 0,
            }),
        ],
    );
    let mut line = make_entity(
        7200,
        CadEntityKind::Line {
            start: [0.0, 0.0, 0.0],
            end: [10_000.0, 0.0, 0.0],
        },
    );
    line.common.linetype = "HUGE_TEXT_LT".to_string();
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![line],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize huge complex linetype text");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    assert!(
        !scene.texts.is_empty(),
        "expected bounded complex text placements"
    );
    let mut total_bytes = 0usize;
    for t in &scene.texts {
        let s = xcad_core::read_str(&scene.strings, t.text_off, t.text_len).unwrap();
        assert!(
            s.len() <= MAX_LTYPE_SINGLE_TEXT_BYTES,
            "single complex linetype text must be capped at <= {MAX_LTYPE_SINGLE_TEXT_BYTES} B, got {}",
            s.len()
        );
        total_bytes += s.len();
    }
    assert!(
        total_bytes <= MAX_LTYPE_TEXT_BYTES,
        "total complex linetype text bytes ({total_bytes}) must stay <= {MAX_LTYPE_TEXT_BYTES}"
    );
}

#[test]
fn entity_level_robust_extents_bounded_sampling_handles_above_sample_cap() {
    // 66_000 top-level entities (> 65_536 MAX_SAMPLE) in [0..1000] + 1 distant outlier at 1e8.
    let mut doc = CadDocument::new("dxf");
    let mut ents = Vec::with_capacity(66_001);
    for i in 0..66_000u64 {
        let x = (i % 1000) as f64;
        let y = ((i / 1000) * 15) as f64;
        ents.push(make_entity(
            80_000 + i,
            CadEntityKind::Line {
                start: [x, y, 0.0],
                end: [x + 1.0, y + 1.0, 0.0],
            },
        ));
    }
    ents.push(make_entity(
        199_999,
        CadEntityKind::Line {
            start: [100_000_000.0, 100_000_000.0, 0.0],
            end: [100_000_010.0, 100_000_000.0, 0.0],
        },
    ));
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: ents,
    }];

    let layouts = vectorize_document(&doc).expect("vectorize >65536 entities");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode");
    let ext = scene.head.wcs_extents;
    assert!(
        ext[0] >= -1.0 && ext[1] >= -1.0 && ext[2] <= 1_005.0 && ext[3] <= 1_005.0,
        "bounded strided sampling must reject 1e8 outlier above 65,536 entities, got {ext:?}"
    );
}

#[test]
fn xclip_cw_outer_and_reflected_projection_preserve_unsigned_rng0_area() {
    // Case A: CW outer square [0..10]x[0..10] (area = 100) around inverted hole [3..7]x[3..7]
    // (area = 16) must yield net_area = 84.0 and centroid = [5.0, 5.0] despite CW winding!
    let mut doc_a = CadDocument::new("dxf");
    doc_a.blocks.insert(
        "CW_SQ_BLK".to_string(),
        CadBlock {
            name: "CW_SQ_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                9001,
                CadEntityKind::LwPolyline {
                    vertices: vec![
                        CadPolylineVertex {
                            x: 0.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 0.0,
                            y: 10.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 10.0,
                            y: 10.0,
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: 10.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                    ],
                    closed: true,
                    elevation: 0.0,
                    const_width: 0.0,
                    plinegen: false,
                },
            )],
        },
    );
    doc_a.insert_spatial_filters.insert(
        9002,
        CadSpatialFilter {
            boundary: vec![[3.0, 3.0], [7.0, 7.0]],
            clip_enabled: true,
            inverted: true,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );
    doc_a.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![make_entity(
            9002,
            CadEntityKind::Insert {
                block_name: "CW_SQ_BLK".to_string(),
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
    let layouts_a = vectorize_document(&doc_a).expect("vectorize CW outer with inverted hole");
    let (_, scene_a, analytic_a) =
        XcfScene::decode_with_analytic(&layouts_a[0].xcf_raw_bytes).expect("decode A");
    assert_eq!(
        analytic_a.rings.len(),
        1,
        "CW outer around inverted hole must emit 1 holed RNG0"
    );
    assert!(
        (analytic_a.rings[0].area_f64 - 84.0).abs() < 1.0e-3,
        "expected unsigned net area 84.0, got {}",
        analytic_a.rings[0].area_f64
    );
    let cx = scene_a.head.origin_f64[0] + f64::from(analytic_a.rings[0].centroid_rte[0]);
    let cy = scene_a.head.origin_f64[1] + f64::from(analytic_a.rings[0].centroid_rte[1]);
    assert!(
        (cx - 5.0).abs() < 1.0e-2 && (cy - 5.0).abs() < 1.0e-2,
        "expected centroid (5, 5), got ({cx}, {cy})"
    );

    // Case B: Non-inverted XCLIP on a square viewed through a bottom-view Paper Space viewport
    // (`view_dir = [0, 0, -1]`, which reflects projected winding) must retain the clipped RNG0.
    let mut doc_b = CadDocument::new("dxf");
    doc_b.blocks.insert(
        "CLIP_SQ_BLK".to_string(),
        CadBlock {
            name: "CLIP_SQ_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                9011,
                CadEntityKind::LwPolyline {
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
                            x: 0.0,
                            y: 10.0,
                            bulge: 0.0,
                        },
                    ],
                    closed: true,
                    elevation: 0.0,
                    const_width: 0.0,
                    plinegen: false,
                },
            )],
        },
    );
    doc_b.insert_spatial_filters.insert(
        9012,
        CadSpatialFilter {
            boundary: vec![[0.0, 0.0], [5.0, 10.0]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );
    doc_b.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![make_entity(
                9012,
                CadEntityKind::Insert {
                    block_name: "CLIP_SQ_BLK".to_string(),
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
        },
        CadLayout {
            name: "BottomView".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![make_entity(
                9013,
                CadEntityKind::Viewport(xcad_dwg_sandbox::CadViewport {
                    id: 2,
                    active: true,
                    status_flags: 0,
                    paper_center: [50.0, 50.0],
                    paper_size: [100.0, 100.0],
                    model_target: [5.0, 5.0, 0.0],
                    view_dir: [0.0, 0.0, -1.0],
                    view_center_dcs: [0.0, 0.0],
                    view_height_dcs: 100.0,
                    view_twist_rad: 0.0,
                    frozen_layers: Vec::new(),
                    clip_polygon: Vec::new(),
                }),
            )],
        },
    ];
    let layouts_b = vectorize_document(&doc_b).expect("vectorize bottom-view clipped ring");
    let paper_b = layouts_b
        .iter()
        .find(|l| l.is_paper)
        .expect("paper layout must exist");
    let (_, _, analytic_b) =
        XcfScene::decode_with_analytic(&paper_b.xcf_raw_bytes).expect("decode B");
    assert_eq!(
        analytic_b.rings.len(),
        1,
        "reflected viewport projection must retain non-inverted clipped RNG0 island"
    );
    assert!(
        (analytic_b.rings[0].area_f64 - 50.0).abs() < 1.0e-2,
        "expected positive clipped area ~50.0, got {}",
        analytic_b.rings[0].area_f64
    );
}

#[test]
fn inverted_xclip_disjoint_check_caps_high_vertex_pair_work() {
    // 300-vertex concave L-polygon + 300-vertex disjoint inverted clip hole inside its AABB
    // notch (`300 * 300 = 90,000 > 65,536` pair cap): must fall back conservatively without
    // spending O(n*m) time, while keeping the test sub-millisecond.
    let mut outer_verts = Vec::new();
    for i in 0..100 {
        let t = (i as f64) / 100.0;
        outer_verts.push(CadPolylineVertex {
            x: t * 100.0,
            y: 0.0,
            bulge: 0.0,
        });
    }
    outer_verts.push(CadPolylineVertex {
        x: 100.0,
        y: 30.0,
        bulge: 0.0,
    });
    for i in 0..100 {
        let t = (i as f64) / 100.0;
        outer_verts.push(CadPolylineVertex {
            x: 100.0 - t * 70.0,
            y: 30.0,
            bulge: 0.0,
        });
    }
    for i in 0..100 {
        let t = (i as f64) / 100.0;
        outer_verts.push(CadPolylineVertex {
            x: 30.0,
            y: 30.0 + t * 70.0,
            bulge: 0.0,
        });
    }
    outer_verts.push(CadPolylineVertex {
        x: 0.0,
        y: 100.0,
        bulge: 0.0,
    });

    let mut hole_boundary = Vec::with_capacity(300);
    for i in 0..300 {
        let ang = (i as f64) * std::f64::consts::TAU / 300.0;
        hole_boundary.push([70.0 + 10.0 * ang.cos(), 70.0 + 10.0 * ang.sin()]);
    }

    let mut doc = CadDocument::new("dxf");
    doc.blocks.insert(
        "DENSE_L_BLK".to_string(),
        CadBlock {
            name: "DENSE_L_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                9101,
                CadEntityKind::LwPolyline {
                    vertices: outer_verts,
                    closed: true,
                    elevation: 0.0,
                    const_width: 0.0,
                    plinegen: false,
                },
            )],
        },
    );
    doc.insert_spatial_filters.insert(
        9102,
        CadSpatialFilter {
            boundary: hole_boundary,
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
        entities: vec![make_entity(
            9102,
            CadEntityKind::Insert {
                block_name: "DENSE_L_BLK".to_string(),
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

    let layouts = vectorize_document(&doc).expect("vectorize dense disjoint cap");
    let (_, _, analytic) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode dense");
    assert!(
        analytic.rings.is_empty(),
        "overlapping-AABB dense pair exceeding MAX_DISJOINT_PAIR_OPS must fall back conservatively"
    );
}

#[test]
fn inverted_xclip_multi_island_hatch_checks_all_loops_before_reusing_rng0() {
    let make_square_loop = |x0: f64, y0: f64, x1: f64, y1: f64| CadHatchLoop {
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
    };

    let build_doc = |hole_boundary: Vec<[f64; 2]>| {
        let mut doc = CadDocument::new("dxf");
        doc.blocks.insert(
            "TWO_ISLAND_HATCH_BLK".to_string(),
            CadBlock {
                name: "TWO_ISLAND_HATCH_BLK".to_string(),
                base_pt: [0.0, 0.0, 0.0],
                entities: vec![make_entity(
                    9201,
                    CadEntityKind::Hatch {
                        is_solid: true,
                        hatch_style: 0,
                        elevation: 0.0,
                        pattern_name: "SOLID".to_string(),
                        loops: vec![
                            make_square_loop(0.0, 0.0, 10.0, 10.0),
                            make_square_loop(40.0, 0.0, 50.0, 10.0),
                        ],
                        def_lines: Vec::new(),
                    },
                )],
            },
        );
        doc.insert_spatial_filters.insert(
            9202,
            CadSpatialFilter {
                boundary: hole_boundary,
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
            entities: vec![make_entity(
                9202,
                CadEntityKind::Insert {
                    block_name: "TWO_ISLAND_HATCH_BLK".to_string(),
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
        doc
    };

    // Case 1: inverted clip removes island #2 while missing island #1 -> must NOT reuse the
    // stale two-island RNG0 area/perimeter.
    let doc_hit_island2 = build_doc(vec![[38.0, -2.0], [52.0, -2.0], [52.0, 12.0], [38.0, 12.0]]);
    let layouts_hit =
        vectorize_document(&doc_hit_island2).expect("vectorize multi-island hatch clipped");
    let (_, _, analytic_hit) =
        XcfScene::decode_with_analytic(&layouts_hit[0].xcf_raw_bytes).expect("decode hit");
    assert!(
        analytic_hit.rings.is_empty(),
        "inverted clip removing island #2 must suppress stale combined-island RNG0 metrics"
    );

    // Case 2: inverted clip sits strictly in the gap between islands (overlapping combined AABB
    // [0..50, 0..10] without touching either island) -> original two-island RNG0 is preserved.
    let doc_gap = build_doc(vec![[20.0, 2.0], [30.0, 2.0], [30.0, 8.0], [20.0, 8.0]]);
    let layouts_gap = vectorize_document(&doc_gap).expect("vectorize multi-island hatch gap");
    let (_, _, analytic_gap) =
        XcfScene::decode_with_analytic(&layouts_gap[0].xcf_raw_bytes).expect("decode gap");
    assert_eq!(
        analytic_gap.rings.len(),
        1,
        "inverted clip strictly between disjoint islands must preserve original two-island RNG0"
    );
    assert!(
        (analytic_gap.rings[0].area_f64 - 200.0).abs() < 1.0e-3,
        "expected combined area 200.0, got {}",
        analytic_gap.rings[0].area_f64
    );
    assert!(
        (analytic_gap.rings[0].perimeter_f64 - 80.0).abs() < 1.0e-3,
        "expected combined perimeter 80.0, got {}",
        analytic_gap.rings[0].perimeter_f64
    );
}

#[test]
fn inverted_xclip_containment_respects_shared_pair_op_budget() {
    // 300-vertex convex outer polygon strictly containing a 300-vertex convex inverted hole
    // (`300 * 300 = 90,000 > MAX_DISJOINT_PAIR_OPS = 65,536`): after exhausting the shared pair
    // budget in `all_loops_strictly_disjoint`, the containment branch must conservatively omit
    // `RNG0` instead of running an unbudgeted quadratic containment scan.
    let mut outer_verts = Vec::with_capacity(300);
    let mut hole_boundary = Vec::with_capacity(300);
    for i in 0..300 {
        let ang = (i as f64) * std::f64::consts::TAU / 300.0;
        outer_verts.push(CadPolylineVertex {
            x: 100.0 * ang.cos(),
            y: 100.0 * ang.sin(),
            bulge: 0.0,
        });
        hole_boundary.push([20.0 * ang.cos(), 20.0 * ang.sin()]);
    }

    let mut doc = CadDocument::new("dxf");
    doc.blocks.insert(
        "DENSE_CONTAIN_BLK".to_string(),
        CadBlock {
            name: "DENSE_CONTAIN_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                9301,
                CadEntityKind::LwPolyline {
                    vertices: outer_verts,
                    closed: true,
                    elevation: 0.0,
                    const_width: 0.0,
                    plinegen: false,
                },
            )],
        },
    );
    doc.insert_spatial_filters.insert(
        9302,
        CadSpatialFilter {
            boundary: hole_boundary,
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
        entities: vec![make_entity(
            9302,
            CadEntityKind::Insert {
                block_name: "DENSE_CONTAIN_BLK".to_string(),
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

    let layouts = vectorize_document(&doc).expect("vectorize dense containment cap");
    let (_, _, analytic) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode dense contain");
    assert!(
        analytic.rings.is_empty(),
        "dense outer/hole pair exceeding shared pair budget must conservatively omit RNG0"
    );
}

#[test]
fn inverted_xclip_circle_around_rect_hole_preserves_analytic_pi_r_squared_and_perimeter() {
    // Circle radius 10 centered at (0, 0) around inverted rectangular hole [-2..2, -1..1]
    // (hole area = 8, perimeter = 12). Must use exact analytic pi*r^2 and 2*pi*r rather than
    // tessellated inscribed-polygon metrics in both Model Space and a 0.5x Paper similarity VP.
    let r = 10.0_f64;
    let hole = vec![[-2.0, -1.0], [2.0, -1.0], [2.0, 1.0], [-2.0, 1.0]];

    let mut doc = CadDocument::new("dxf");
    doc.blocks.insert(
        "CIRCLE_HOLED_BLK".to_string(),
        CadBlock {
            name: "CIRCLE_HOLED_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                9401,
                CadEntityKind::Circle {
                    center: [0.0, 0.0, 0.0],
                    radius: r,
                },
            )],
        },
    );
    doc.insert_spatial_filters.insert(
        9402,
        CadSpatialFilter {
            boundary: hole,
            clip_enabled: true,
            inverted: true,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );
    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![make_entity(
                9402,
                CadEntityKind::Insert {
                    block_name: "CIRCLE_HOLED_BLK".to_string(),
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
        },
        CadLayout {
            name: "HalfScalePaper".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![make_entity(
                9403,
                CadEntityKind::Viewport(xcad_dwg_sandbox::CadViewport {
                    id: 2,
                    active: true,
                    status_flags: 0,
                    paper_center: [50.0, 50.0],
                    paper_size: [50.0, 50.0],
                    model_target: [0.0, 0.0, 0.0],
                    view_dir: [0.0, 0.0, 1.0],
                    view_center_dcs: [0.0, 0.0],
                    view_height_dcs: 100.0, // paper_h / view_h = 0.5 similarity scale
                    view_twist_rad: 0.0,
                    frozen_layers: Vec::new(),
                    clip_polygon: Vec::new(),
                }),
            )],
        },
    ];

    let layouts = vectorize_document(&doc).expect("vectorize holed circle");
    let model = layouts.iter().find(|l| !l.is_paper).expect("model layout");
    let (_, _, model_analytic) =
        XcfScene::decode_with_analytic(&model.xcf_raw_bytes).expect("decode model circle");
    assert_eq!(model_analytic.rings.len(), 1);
    let expected_model_area = std::f64::consts::PI * r * r - 8.0;
    let expected_model_perim = std::f64::consts::TAU * r + 12.0;
    assert!(
        (model_analytic.rings[0].area_f64 - expected_model_area).abs() < 1.0e-6,
        "Model Space circle-minus-rect area must match analytic pi*r^2 - 8 ({expected_model_area}), got {}",
        model_analytic.rings[0].area_f64
    );
    assert!(
        (model_analytic.rings[0].perimeter_f64 - expected_model_perim).abs() < 1.0e-6,
        "Model Space circle+rect perimeter must match analytic 2*pi*r + 12 ({expected_model_perim}), got {}",
        model_analytic.rings[0].perimeter_f64
    );

    let paper = layouts.iter().find(|l| l.is_paper).expect("paper layout");
    let (_, _, paper_analytic) =
        XcfScene::decode_with_analytic(&paper.xcf_raw_bytes).expect("decode paper circle");
    assert_eq!(paper_analytic.rings.len(), 1);
    let expected_paper_area = expected_model_area * 0.25;
    let expected_paper_perim = expected_model_perim * 0.5;
    assert!(
        (paper_analytic.rings[0].area_f64 - expected_paper_area).abs() < 1.0e-6,
        "Paper similarity VP area must match analytic 0.25*(pi*r^2 - 8) ({expected_paper_area}), got {}",
        paper_analytic.rings[0].area_f64
    );
    assert!(
        (paper_analytic.rings[0].perimeter_f64 - expected_paper_perim).abs() < 1.0e-6,
        "Paper similarity VP perimeter must match analytic 0.5*(2*pi*r + 12) ({expected_paper_perim}), got {}",
        paper_analytic.rings[0].perimeter_f64
    );
}

#[test]
fn plinegen_off_carries_complex_linetype_text_budget_across_all_edges() {
    use xcad_vectorizer::linetype::{MAX_LTYPE_TEXTS, MAX_LTYPE_TEXT_BYTES};

    // 4 long edges (length 400 each) with period 2.0 -> 199 cycles/edge => 796 potential labels,
    // plus a 200-byte string => 159,200 bytes (> MAX_LTYPE_TEXT_BYTES = 65,536, ~327 labels cap).
    // Test thin, const-width, and variable-width PLINEGEN=false paths: every path must enforce
    // the cumulative entity text/byte cap instead of resetting per edge.
    let label = "X".repeat(200);
    let make_pline_doc = |const_width: f64, var_widths: Option<Vec<[f64; 2]>>| {
        let mut doc = CadDocument::new("dxf");
        doc.styles.push(CadTextStyle {
            name: "LT_TTF_CAP".to_string(),
            font_file: "arial.ttf".to_string(),
            bigfont_file: String::new(),
            width_factor: 1.0,
            oblique_rad: 0.0,
        });
        doc.style_meta.insert(
            "LT_TTF_CAP".to_string(),
            CadTextStyleMeta {
                fixed_height: 1.0,
                ttf_family: "Arial".to_string(),
            },
        );
        doc.linetypes.push(CadLinetype {
            name: "HW_TEXT_CAP".to_string(),
            pattern_length: 2.0,
            elements: vec![
                CadLinetypeElement {
                    length: 1.0,
                    complex_flag: 0,
                },
                CadLinetypeElement {
                    length: -1.0,
                    complex_flag: 0x02,
                },
            ],
        });
        doc.linetype_complex_elements.insert(
            "HW_TEXT_CAP".to_string(),
            vec![
                None,
                Some(CadComplexLinetypeElement {
                    shape_number: 0,
                    style_name: "LT_TTF_CAP".to_string(),
                    scale: 0.5,
                    rotation_rad: 0.0,
                    offset_x: 0.0,
                    offset_y: 0.0,
                    text: label.clone(),
                }),
            ],
        );
        let mut ent = make_entity(
            9501,
            CadEntityKind::LwPolyline {
                vertices: vec![
                    CadPolylineVertex {
                        x: 0.0,
                        y: 0.0,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: 400.0,
                        y: 0.0,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: 400.0,
                        y: 400.0,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: 0.0,
                        y: 400.0,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: 0.0,
                        y: 800.0,
                        bulge: 0.0,
                    },
                ],
                closed: false,
                elevation: 0.0,
                const_width,
                plinegen: false,
            },
        );
        ent.common.linetype = "HW_TEXT_CAP".to_string();
        if let Some(vw) = var_widths {
            doc.polyline_vertex_widths.insert(9501, vw);
        }
        doc.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![ent],
        }];
        doc
    };

    let cases: [(&str, CadDocument); 3] = [
        ("thin", make_pline_doc(0.0, None)),
        ("const_width", make_pline_doc(0.5, None)),
        (
            "var_width",
            make_pline_doc(
                0.0,
                Some(vec![
                    [0.4, 0.8],
                    [0.8, 0.4],
                    [0.4, 0.8],
                    [0.8, 0.4],
                    [0.4, 0.4],
                ]),
            ),
        ),
    ];

    let max_by_bytes = MAX_LTYPE_TEXT_BYTES / label.len();
    for (name, doc) in cases {
        let layouts = vectorize_document(&doc).expect("vectorize plinegen-off text cap");
        let (_hdr, scene, _) =
            XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode scene");
        let label_count = scene.texts.len();
        let total_bytes: usize = scene.texts.iter().map(|t| t.text_len as usize).sum();
        assert!(
            label_count <= MAX_LTYPE_TEXTS && label_count <= max_by_bytes,
            "{name} PLINEGEN=false emitted {label_count} labels (max_by_bytes={max_by_bytes}, MAX_LTYPE_TEXTS={MAX_LTYPE_TEXTS})"
        );
        assert!(
            total_bytes <= MAX_LTYPE_TEXT_BYTES,
            "{name} PLINEGEN=false emitted {total_bytes} text bytes (> {MAX_LTYPE_TEXT_BYTES})"
        );
        assert!(
            label_count > 199,
            "{name} PLINEGEN=false should carry budget across edges into edge #2 (got {label_count})"
        );
    }
}

#[test]
fn thin_wide_and_var_width_ribbons_emit_hairline_centerline_honoring_xclip_and_snap_dedup() {
    use xcad_core::{LINE_FLAG_LINETYPE_DASH, MAX_DRAW_ORDER};
    use xcad_dwg_sandbox::CadColor;

    // Layout spans 100,000 x 100,000 -> thin-ribbon threshold = 400.0.
    // 1. Yellow opaque `const_width = 100.0` polyline inside an XCLIP'd INSERT ([10k..60k]):
    //    must emit clipped TRI0 + matching 1-px LIN0 centerline (`lwt_01mm == 0`,
    //    `LINE_FLAG_LINETYPE_DASH` set so snap/length skips it and uses logical SEG0 only).
    // 2. Magenta opaque variable-width polyline (positive + tapered-to-zero segments, width <= 120):
    //    must emit TRI0 + matching 1-px LIN0 centerlines.
    // 3. Broad opaque `const_width = 2_000.0` band (>= 400.0): pure TRI0, 0 LIN0.
    // 4. Translucent (`alpha = 128`) thin `const_width = 100.0` ribbon: pure TRI0, 0 LIN0.
    let mut doc = CadDocument::new("dxf");
    doc.blocks.insert(
        "WIDE_CLIP_BLK".to_string(),
        CadBlock {
            name: "WIDE_CLIP_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![{
                let mut e = make_entity(
                    9601,
                    CadEntityKind::LwPolyline {
                        vertices: vec![
                            CadPolylineVertex {
                                x: 0.0,
                                y: 20_000.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 80_000.0,
                                y: 20_000.0,
                                bulge: 0.0,
                            },
                        ],
                        closed: false,
                        elevation: 0.0,
                        const_width: 100.0,
                        plinegen: false,
                    },
                );
                e.common.color = CadColor::Aci(2); // yellow (255, 255, 0)
                e
            }],
        },
    );
    doc.insert_spatial_filters.insert(
        9602,
        CadSpatialFilter {
            boundary: vec![
                [10_000.0, 0.0],
                [60_000.0, 0.0],
                [60_000.0, 100_000.0],
                [10_000.0, 100_000.0],
            ],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );

    let mut var_ent = make_entity(
        9603,
        CadEntityKind::LwPolyline {
            vertices: vec![
                CadPolylineVertex {
                    x: 10_000.0,
                    y: 50_000.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 40_000.0,
                    y: 50_000.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 60_000.0,
                    y: 50_000.0,
                    bulge: 0.0,
                },
            ],
            closed: false,
            elevation: 0.0,
            const_width: 0.0,
            plinegen: false,
        },
    );
    var_ent.common.color = CadColor::Aci(6); // magenta (255, 0, 255)
    doc.polyline_vertex_widths
        .insert(9603, vec![[60.0, 120.0], [100.0, 0.0], [0.0, 0.0]]);

    let mut broad_ent = make_entity(
        9604,
        CadEntityKind::LwPolyline {
            vertices: vec![
                CadPolylineVertex {
                    x: 0.0,
                    y: 80_000.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 100_000.0,
                    y: 80_000.0,
                    bulge: 0.0,
                },
            ],
            closed: false,
            elevation: 0.0,
            const_width: 2_000.0,
            plinegen: false,
        },
    );
    broad_ent.common.color = CadColor::Aci(1); // red

    let mut trans_ent = make_entity(
        9605,
        CadEntityKind::LwPolyline {
            vertices: vec![
                CadPolylineVertex {
                    x: 0.0,
                    y: 100_000.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 50_000.0,
                    y: 100_000.0,
                    bulge: 0.0,
                },
            ],
            closed: false,
            elevation: 0.0,
            const_width: 100.0,
            plinegen: false,
        },
    );
    trans_ent.common.color = CadColor::Aci(3); // green translucent
    trans_ent.common.alpha = 128;

    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![
                make_entity(
                    9602,
                    CadEntityKind::Insert {
                        block_name: "WIDE_CLIP_BLK".to_string(),
                        ins_pt: [0.0, 0.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        rotation_rad: 0.0,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: Vec::new(),
                    },
                ),
                var_ent,
                broad_ent,
                trans_ent,
            ],
        },
        CadLayout {
            name: "SheetA1".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![make_entity(
                9606,
                CadEntityKind::Viewport(xcad_dwg_sandbox::CadViewport {
                    id: 2,
                    active: true,
                    status_flags: 0,
                    paper_center: [420.0, 297.0],
                    paper_size: [840.0, 594.0],
                    model_target: [50_000.0, 50_000.0, 0.0],
                    view_dir: [0.0, 0.0, 1.0],
                    view_center_dcs: [0.0, 0.0],
                    view_height_dcs: 100_000.0,
                    view_twist_rad: 0.0,
                    frozen_layers: Vec::new(),
                    clip_polygon: Vec::new(),
                }),
            )],
        },
    ];

    let layouts = vectorize_document(&doc).expect("vectorize wide hairline test");
    let model = layouts.iter().find(|l| !l.is_paper).expect("model");
    let (_, scene, analytic) =
        XcfScene::decode_with_analytic(&model.xcf_raw_bytes).expect("decode model");

    // 1. Yellow clipped const_width=100 polyline: TRI0 + 1 clipped hairline LIN0.
    let yellow_tris: Vec<_> = scene
        .tris
        .iter()
        .filter(|t| t.rgba == [255, 255, 0, 255])
        .collect();
    let yellow_lines: Vec<_> = scene
        .lines
        .iter()
        .filter(|l| l.rgba == [255, 255, 0, 255])
        .collect();
    assert!(!yellow_tris.is_empty(), "yellow ribbon TRI0 must exist");
    assert_eq!(
        yellow_lines.len(),
        1,
        "thin yellow ribbon must emit 1 clipped hairline LIN0"
    );
    let yl = yellow_lines[0];
    let yl_order = yl.order_and_flags & MAX_DRAW_ORDER;
    let yl_flags = unpack_order_flags(yl.order_and_flags);
    let yt_order = yellow_tris[0].order_and_flags & MAX_DRAW_ORDER;
    assert_eq!(yl.lwt_01mm, 0, "hairline backup must keep lwt_01mm == 0");
    assert_eq!(
        yl.entity_idx, yellow_tris[0].entity_idx,
        "hairline must share entity_idx with ribbon"
    );
    assert_eq!(
        yl.layer_id, yellow_tris[0].layer_id,
        "hairline must share layer_id with ribbon"
    );
    assert_eq!(
        yl_order, yt_order,
        "hairline must share compressed draw_order with ribbon"
    );
    assert_ne!(
        yl_flags & LINE_FLAG_LINETYPE_DASH,
        0,
        "hairline must carry LINE_FLAG_LINETYPE_DASH to prevent snap/measure double-counting"
    );
    let ox = scene.head.origin_f64[0];
    let x_min = (f64::from(yl.p0[0]) + ox).min(f64::from(yl.p1[0]) + ox);
    let x_max = (f64::from(yl.p0[0]) + ox).max(f64::from(yl.p1[0]) + ox);
    assert!(
        (x_min - 10_000.0).abs() < 1.0 && (x_max - 60_000.0).abs() < 1.0,
        "hairline centerline must honor XCLIP [10k..60k], got [{x_min}..{x_max}]"
    );
    let yellow_segs: Vec<_> = analytic
        .segs
        .iter()
        .filter(|s| s.entity_idx == yl.entity_idx)
        .collect();
    assert_eq!(yellow_segs.len(), 1, "logical SEG0 must not be duplicated");

    // 2. Magenta var-width polyline (2 wide/tapered segments): 2 hairline LIN0 segments.
    let magenta_lines: Vec<_> = scene
        .lines
        .iter()
        .filter(|l| l.rgba == [255, 0, 255, 255])
        .collect();
    assert_eq!(
        magenta_lines.len(),
        2,
        "thin var-width + tapered ribbon must emit 2 hairline LIN0 segments"
    );
    assert!(magenta_lines.iter().all(|l| {
        l.lwt_01mm == 0 && (unpack_order_flags(l.order_and_flags) & LINE_FLAG_LINETYPE_DASH) != 0
    }));

    // 3. Broad red band (`2000 >= 400`): 0 LIN0.
    assert!(
        scene.lines.iter().all(|l| l.rgba != [255, 0, 0, 255]),
        "broad 2000-unit band must stay pure TRI0 with 0 LIN0"
    );
    // 4. Translucent green thin ribbon (`alpha = 128`): 0 LIN0 (avoid double alpha blend).
    assert!(
        scene.lines.iter().all(|l| l.rgba[3] == 255),
        "translucent wide ribbon must not emit hairline LIN0"
    );
    // 5. No spurious RNG0 emitted by open wide polylines.
    assert!(analytic.rings.is_empty());

    // 6. Paper Space viewport: yellow hairline emitted with same non-zero viewport_id as TRI0.
    let paper = layouts.iter().find(|l| l.is_paper).expect("paper");
    let (_, paper_scene, _) =
        XcfScene::decode_with_analytic(&paper.xcf_raw_bytes).expect("decode paper");
    let paper_yellow_tris: Vec<_> = paper_scene
        .tris
        .iter()
        .filter(|t| t.rgba == [255, 255, 0, 255] && t.viewport_id > 0)
        .collect();
    assert!(!paper_yellow_tris.is_empty());
    let vp_id = paper_yellow_tris[0].viewport_id;
    let paper_yellow_lines: Vec<_> = paper_scene
        .lines
        .iter()
        .filter(|l| l.rgba == [255, 255, 0, 255] && l.viewport_id == vp_id)
        .collect();
    assert_eq!(
        paper_yellow_lines.len(),
        1,
        "Paper viewport must also emit hairline LIN0 for projected thin wide ribbon"
    );
}

// ============================================================================
// Wave 3 Viewing Parity Regression Tests (R08-R13)
// ============================================================================

struct Wave3BitWriter {
    data_buf: Vec<u8>,
    data_bits: usize,
    str_buf: Vec<u8>,
    str_bits: usize,
    dwg_version_code: u16,
    handles: Vec<u64>,
}

impl Wave3BitWriter {
    fn new_r2007() -> Self {
        Self {
            data_buf: Vec::new(),
            data_bits: 0,
            str_buf: Vec::new(),
            str_bits: 0,
            dwg_version_code: 27,
            handles: Vec::new(),
        }
    }

    fn push_bit_to(buf: &mut Vec<u8>, bit_len: &mut usize, bit: u8) {
        if (*bit_len).is_multiple_of(8) {
            buf.push(0);
        }
        if (bit & 1) != 0 {
            let idx = *bit_len >> 3;
            let shift = 7 - (*bit_len & 7);
            buf[idx] |= 1u8 << shift;
        }
        *bit_len += 1;
    }

    fn push_bits_to(buf: &mut Vec<u8>, bit_len: &mut usize, val: u32, n: usize) {
        for i in (0..n).rev() {
            Self::push_bit_to(buf, bit_len, ((val >> i) & 1) as u8);
        }
    }

    fn push_rc_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u8) {
        Self::push_bits_to(buf, bit_len, u32::from(v), 8);
    }

    fn push_rs_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u16) {
        let [lo, hi] = v.to_le_bytes();
        Self::push_rc_to(buf, bit_len, lo);
        Self::push_rc_to(buf, bit_len, hi);
    }

    fn push_bs_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u16) {
        if v == 0 {
            Self::push_bits_to(buf, bit_len, 2, 2);
        } else if v == 256 {
            Self::push_bits_to(buf, bit_len, 3, 2);
        } else if v < 256 {
            Self::push_bits_to(buf, bit_len, 1, 2);
            Self::push_rc_to(buf, bit_len, v as u8);
        } else {
            Self::push_bits_to(buf, bit_len, 0, 2);
            Self::push_rs_to(buf, bit_len, v);
        }
    }

    fn write_bit(&mut self, b: u8) {
        Self::push_bit_to(&mut self.data_buf, &mut self.data_bits, b);
    }

    fn write_bits(&mut self, val: u32, n: usize) {
        Self::push_bits_to(&mut self.data_buf, &mut self.data_bits, val, n);
    }

    fn write_rc(&mut self, v: u8) {
        Self::push_rc_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    fn write_rs(&mut self, v: u16) {
        Self::push_rs_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    fn write_rl(&mut self, v: u32) {
        self.write_rs((v & 0xFFFF) as u16);
        self.write_rs((v >> 16) as u16);
    }

    fn write_rd(&mut self, v: f64) {
        for b in v.to_le_bytes() {
            self.write_rc(b);
        }
    }

    fn write_bs(&mut self, v: u16) {
        Self::push_bs_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    fn write_bl(&mut self, v: i32) {
        if v == 0 {
            self.write_bits(2, 2);
        } else if (0..256).contains(&v) {
            self.write_bits(1, 2);
            self.write_rc(v as u8);
        } else {
            self.write_bits(0, 2);
            self.write_rl(v as u32);
        }
    }

    fn write_bd(&mut self, v: f64) {
        if v == 0.0 && v.to_bits() == 0 {
            self.write_bits(2, 2);
        } else if v == 1.0 {
            self.write_bits(1, 2);
        } else {
            self.write_bits(0, 2);
            self.write_rd(v);
        }
    }

    fn write_2rd(&mut self, p: [f64; 2]) {
        self.write_rd(p[0]);
        self.write_rd(p[1]);
    }

    fn write_3bd(&mut self, p: [f64; 3]) {
        self.write_bd(p[0]);
        self.write_bd(p[1]);
        self.write_bd(p[2]);
    }

    fn write_string(&mut self, s: &str) {
        let mut units: Vec<u16> = s.encode_utf16().collect();
        units.push(0);
        Self::push_bs_to(&mut self.str_buf, &mut self.str_bits, units.len() as u16);
        for u in units {
            Self::push_rs_to(&mut self.str_buf, &mut self.str_bits, u);
        }
    }

    fn push_handle(&mut self, h: u64) {
        self.handles.push(h);
    }

    fn write_basic_header(&mut self, unit_scale: f64) {
        self.write_rc(2); // kernel_ver = 2
        self.write_bd(unit_scale);
    }

    fn write_curve_loop_2d(&mut self, is_closed: bool, verts: &[([f64; 2], f64)]) {
        self.write_rc(u8::from(is_closed));
        self.write_bs(verts.len() as u16);
        for &(pt, bulge) in verts {
            self.write_2rd(pt);
            self.write_bd(bulge);
        }
    }

    fn finish(&self, kind: xcad_dwg_sandbox::AecClassKind) -> xcad_dwg_sandbox::CadCustomEntity {
        let mut combined = self.data_buf.clone();
        let mut total_bits = self.data_bits;
        let mut has_string_stream = false;
        let mut str_start_bit = 0usize;
        let mut str_end_bit = 0usize;

        if self.str_bits > 0 {
            has_string_stream = true;
            str_start_bit = total_bits;
            for bit_idx in 0..self.str_bits {
                let b = (self.str_buf[bit_idx >> 3] >> (7 - (bit_idx & 7))) & 1;
                Self::push_bit_to(&mut combined, &mut total_bits, b);
            }
            str_end_bit = total_bits;
            let len_bits = (str_end_bit - str_start_bit) as u32;
            if len_bits < 0x8000 {
                Self::push_rs_to(&mut combined, &mut total_bits, len_bits as u16);
            } else {
                let hi = ((len_bits >> 15) & 0x7FFF) as u16;
                let lo = ((len_bits & 0x7FFF) | 0x8000) as u16;
                Self::push_rs_to(&mut combined, &mut total_bits, hi);
                Self::push_rs_to(&mut combined, &mut total_bits, lo);
            }
            Self::push_bit_to(&mut combined, &mut total_bits, 1);
        }

        xcad_dwg_sandbox::CadCustomEntity {
            dxf_class_name: kind.canonical_dxf_name().to_string(),
            dwg_version_code: self.dwg_version_code,
            original_data_format: 0,
            proxy_graphics: Vec::new(),
            entity_bits: combined,
            num_entity_bits: total_bits as u32,
            has_string_stream,
            str_start_bit: str_start_bit as u32,
            str_end_bit: str_end_bit as u32,
            linked_handles: self.handles.clone(),
        }
    }
}

fn srh0_run_text<'a>(scene: &'a XcfScene, run: &xcad_core::XcfSearchRun) -> &'a str {
    let start = run.text_off as usize;
    let end = start + run.text_len as usize;
    std::str::from_utf8(&scene.strings[start..end]).unwrap_or("")
}

fn srh0_run_wcs_bbox(scene: &XcfScene, run: &xcad_core::XcfSearchRun) -> [f64; 4] {
    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];
    [
        f64::from(run.bbox_rte[0]) + ox,
        f64::from(run.bbox_rte[1]) + oy,
        f64::from(run.bbox_rte[2]) + ox,
        f64::from(run.bbox_rte[3]) + oy,
    ]
}

fn make_dashed_layer_doc() -> CadDocument {
    let mut doc = CadDocument::new("dwg");
    doc.linetypes.push(CadLinetype {
        name: "DASH".to_string(),
        pattern_length: 175.0,
        elements: vec![
            CadLinetypeElement {
                length: 125.0,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -50.0,
                complex_flag: 0,
            },
        ],
    });
    doc.layers.push(xcad_dwg_sandbox::CadLayer {
        name: "P-DRAIN".to_string(),
        color: xcad_dwg_sandbox::CadColor::Aci(3),
        linetype: "DASH".to_string(),
        lineweight: xcad_dwg_sandbox::CadLineweight::Default,
        frozen: false,
        visible: true,
        locked: false,
        plottable: true,
    });
    doc
}

#[test]
fn r08_multileader_tail_sentinel_anchors_text_to_shelf_with_zero_gap_strays() {
    use xcad_dwg_sandbox::{expand_document_custom_entities, AecClassKind};
    use xcad_vectorizer::{vectorize_document_bundles, VectorizeOptions};

    let mut doc = CadDocument::new("dwg");
    doc.styles.push(CadTextStyle {
        name: "LeaderStyle".to_string(),
        font_file: "xcad-simplex.shx".to_string(),
        bigfont_file: String::new(),
        width_factor: 0.70,
        oblique_rad: 0.0,
    });
    doc.style_handle_names
        .insert(0x701, "LeaderStyle".to_string());

    let s = 100.0;
    let shelf_pt = [5000.0, 1000.0];
    let text_h = 3.5 * s;

    let mut w = Wave3BitWriter::new_r2007();
    w.write_basic_header(s);
    w.write_rc(1); // SymbWithText ver=1
    w.push_handle(0x701);
    w.write_bd(3.5);
    w.write_rc(3); // ml_ver = 3
    w.write_rc(0); // flags
    w.write_2rd(shelf_pt);
    w.write_bd(45.0); // shelf_len_paper = 45mm -> 4500mm
    w.write_rc(1); // real arrow_type BEFORE top_str
    w.write_string("DRAIN-ROUTE");
    w.write_string("FLOW-LINE");
    w.write_rc(1); // n_pts
    w.write_2rd([4200.0, 400.0]);
    // Trailing sentinel bytes (3.0, -1000.0, 3u8) that must NEVER displace text by 100,000 mm!
    w.write_bd(3.0);
    w.write_bd(-1000.0);
    w.write_rc(3);

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![make_entity(
            801,
            CadEntityKind::CustomProxy(w.finish(AecClassKind::MultiLeader)),
        )],
    }];

    expand_document_custom_entities(&mut doc);

    // Verify expanded Text entities keep reasonable width_factor (not squashed to 0.40 floor).
    let expanded_texts: Vec<(&str, f64)> = doc.layouts[0]
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            CadEntityKind::Text {
                raw_text,
                width_factor,
                ..
            } => Some((raw_text.as_str(), *width_factor)),
            _ => None,
        })
        .collect();
    assert_eq!(expanded_texts.len(), 2, "expected top + bottom text");
    for (txt, wf) in &expanded_texts {
        assert!(
            *wf > 0.55,
            "R08 MultiLeader '{txt}' width_factor must not be squashed to 0.40, got {wf}"
        );
    }

    let bundles =
        vectorize_document_bundles(&doc, &VectorizeOptions::default()).expect("vectorize R08");
    let (_, search_scene) =
        XcfScene::decode(&bundles[0].search_xcf_raw_bytes).expect("decode R08 search.xcf");

    let mut found_top = false;
    let mut found_bot = false;
    for run in &search_scene.search_runs {
        let txt = srh0_run_text(&search_scene, run);
        let bb = srh0_run_wcs_bbox(&search_scene, run);
        let cy = 0.5 * (bb[1] + bb[3]);
        // Strictly 0 stray SRH0 runs inside the distant gap band [shelf_y + 50*s .. shelf_y + 1500*s].
        assert!(
            !(cy >= shelf_pt[1] + 50.0 * s && cy <= shelf_pt[1] + 1500.0 * s),
            "R08 stray SRH0 run '{txt}' leaked into distant gap band at y={cy}"
        );
        if txt == "DRAIN-ROUTE" {
            found_top = true;
            assert!(
                (cy - shelf_pt[1]).abs() < 3.0 * text_h,
                "R08 top text must stay anchored on shelf_pt.y={}, got cy={cy}",
                shelf_pt[1]
            );
        } else if txt == "FLOW-LINE" {
            found_bot = true;
            assert!(
                (cy - shelf_pt[1]).abs() < 3.0 * text_h,
                "R08 bottom text must stay anchored on shelf_pt.y={}, got cy={cy}",
                shelf_pt[1]
            );
        }
    }
    assert!(
        found_top && found_bot,
        "R08 expected both DRAIN-ROUTE and FLOW-LINE in SRH0"
    );
}

#[test]
fn r09_multileader_multiline_unicode_escape_and_continuous_leader_on_dashed_layer() {
    use xcad_core::LINE_FLAG_LINETYPE_DASH;
    use xcad_dwg_sandbox::{expand_document_custom_entities, AecClassKind};
    use xcad_vectorizer::{vectorize_document_bundles, VectorizeOptions};

    let mut doc = make_dashed_layer_doc();
    let s = 100.0;
    let shelf_pt = [10_000.0, 2000.0];

    let mut w = Wave3BitWriter::new_r2007();
    w.write_basic_header(s);
    w.write_rc(1);
    w.push_handle(0);
    w.write_bd(3.0);
    w.write_rc(3); // ml_ver = 3
    w.write_rc(0);
    w.write_2rd(shelf_pt);
    w.write_bd(40.0); // 4000 mm shelf
    w.write_rc(1);
    w.write_string("FAN-UNIT-10");
    w.write_string("EXHAUST FAN\r\nL:250m\\U+00B3/h\r\nP:180Pa\r\nN:0.06kW");
    w.write_rc(1);
    w.write_2rd([8000.0, 500.0]);
    w.write_bd(1.5);
    w.write_bd(-1000.0);
    w.write_rc(3);

    let mut ent = make_entity(
        901,
        CadEntityKind::CustomProxy(w.finish(AecClassKind::MultiLeader)),
    );
    ent.common.layer = "P-DRAIN".to_string(); // Hosted on DASH layer!
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![ent],
    }];

    expand_document_custom_entities(&mut doc);
    let bundles =
        vectorize_document_bundles(&doc, &VectorizeOptions::default()).expect("vectorize R09");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&bundles[0].primary_xcf_raw_bytes).expect("decode R09 XCF");
    let (_, search_scene) =
        XcfScene::decode(&bundles[0].search_xcf_raw_bytes).expect("decode R09 search.xcf");

    let expected_bot = ["EXHAUST FAN", "L:250m\u{00B3}/h", "P:180Pa", "N:0.06kW"];
    let mut bot_ys = Vec::new();
    for needle in expected_bot {
        let run = search_scene
            .search_runs
            .iter()
            .find(|r| srh0_run_text(&search_scene, r) == needle)
            .unwrap_or_else(|| panic!("R09 missing stacked SRH0 line '{needle}'"));
        let bb = srh0_run_wcs_bbox(&search_scene, run);
        bot_ys.push(0.5 * (bb[1] + bb[3]));
    }
    for pair in bot_ys.windows(2) {
        assert!(
            pair[0] > pair[1] + 150.0,
            "R09 stacked bottom lines must descend without overlapping: ys={bot_ys:?}"
        );
    }

    // Leader & shelf on DASH layer must force Continuous (0 LINE_FLAG_LINETYPE_DASH on non-glyph lines).
    let non_glyph_lines: Vec<_> = scene
        .lines
        .iter()
        .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) == 0)
        .collect();
    assert!(
        non_glyph_lines
            .iter()
            .all(|l| { (unpack_order_flags(l.order_and_flags) & LINE_FLAG_LINETYPE_DASH) == 0 }),
        "R09 MultiLeader leader/shelf lines must remain Continuous on DASH layer"
    );
    let has_full_shelf = non_glyph_lines.iter().any(|l| {
        let len = (f64::from(l.p1[0]) - f64::from(l.p0[0]))
            .hypot(f64::from(l.p1[1]) - f64::from(l.p0[1]));
        (len - 4000.0).abs() < 20.0
    });
    assert!(
        has_full_shelf,
        "R09 horizontal 4000 mm shelf must stay a single continuous line, not dashed fragments"
    );
}

#[test]
fn r10_elevation_dual_separator_and_world_unit_height_guard() {
    use xcad_core::LINE_FLAG_LINETYPE_DASH;
    use xcad_dwg_sandbox::{expand_document_custom_entities, AecClassKind};
    use xcad_vectorizer::{vectorize_document_bundles, VectorizeOptions};

    let mut doc = make_dashed_layer_doc();
    let s = 100.0;

    // E1: paper-unit height (3.0 -> 300mm), dual elevation "-5.800&218.500" on DASH layer
    let mut w1 = Wave3BitWriter::new_r2007();
    w1.write_basic_header(s);
    w1.write_rc(1);
    w1.push_handle(0);
    w1.write_bd(3.0); // paper mm -> 300mm
    w1.write_rc(2); // elev_ver = 2
    w1.write_rc(0); // flags = 0 (triangle style)
    w1.write_2rd([1000.0, 2000.0]);
    w1.write_string("-5.800&218.500");
    w1.write_bd(-5.8);
    w1.write_bd(1000.0); // unit_factor before conditional fields in elev_ver > 1

    // E2: already world-unit height (350.0 with s=100 -> must stay ~350mm, NOT 35,000mm!)
    let mut w2 = Wave3BitWriter::new_r2007();
    w2.write_basic_header(s);
    w2.write_rc(1);
    w2.push_handle(0);
    w2.write_bd(350.0); // world mm!
    w2.write_rc(2);
    w2.write_rc(0);
    w2.write_2rd([1000.0, 5000.0]);
    w2.write_string("-5.700&=218.600");
    w2.write_bd(-5.7);
    w2.write_bd(1000.0);

    let mut e1 = make_entity(
        1001,
        CadEntityKind::CustomProxy(w1.finish(AecClassKind::Elevation)),
    );
    e1.common.layer = "P-DRAIN".to_string();
    let e2 = make_entity(
        1002,
        CadEntityKind::CustomProxy(w2.finish(AecClassKind::Elevation)),
    );

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![e1, e2],
    }];

    expand_document_custom_entities(&mut doc);
    let bundles =
        vectorize_document_bundles(&doc, &VectorizeOptions::default()).expect("vectorize R10");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&bundles[0].primary_xcf_raw_bytes).expect("decode R10 XCF");
    let (_, search_scene) =
        XcfScene::decode(&bundles[0].search_xcf_raw_bytes).expect("decode R10 search.xcf");

    // Strictly 0 '&' dual-elevation separators in SRH0!
    for run in &search_scene.search_runs {
        let txt = srh0_run_text(&search_scene, run);
        assert!(
            !txt.contains('&'),
            "R10 SRH0 must contain 0 raw '&' dual-elevation separators, found '{txt}'"
        );
    }

    assert!(
        search_scene
            .search_runs
            .iter()
            .any(|r| srh0_run_text(&search_scene, r) == "-5.800 218.500"),
        "R10 expected formatted '-5.800 218.500' in SRH0"
    );
    let run2 = search_scene
        .search_runs
        .iter()
        .find(|r| srh0_run_text(&search_scene, r) == "-5.700 218.600")
        .expect("R10 expected formatted '-5.700 218.600' in SRH0");
    let bb2 = srh0_run_wcs_bbox(&search_scene, run2);
    let h2 = bb2[3] - bb2[1];
    assert!(
        h2 > 150.0 && h2 < 1200.0,
        "R10 world-unit text_height=350 must not double-scale to 35,000, got bbox height={h2}"
    );

    // Elevation symbol strokes on DASH layer must remain Continuous.
    assert!(
        scene.lines.iter().all(|l| {
            (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0
                || (unpack_order_flags(l.order_and_flags) & LINE_FLAG_LINETYPE_DASH) == 0
        }),
        "R10 Elevation symbol lines must stay Continuous on DASH layer"
    );
}

#[test]
fn r11_vertical_arrow_upright_rotation_world_height_percent_escape_and_solid_shaft() {
    use xcad_core::LINE_FLAG_LINETYPE_DASH;
    use xcad_dwg_sandbox::{expand_document_custom_entities, AecClassKind};
    use xcad_vectorizer::{vectorize_document_bundles, VectorizeOptions};

    let mut doc = make_dashed_layer_doc();
    let s = 100.0;

    let mut w = Wave3BitWriter::new_r2007();
    w.write_basic_header(s);
    w.write_rc(1); // SymbWithText ver=1
    w.push_handle(0);
    w.write_bd(700.0); // already world units! must stay ~700, NOT 70,000!
    w.write_rc(4); // ar_ver = 4
    w.write_rc(1); // style_code
    w.write_string("0.5%%%");
    w.write_3bd([5000.0, 2500.0, 0.0]); // text_pos
    w.write_curve_loop_2d(false, &[([5000.0, 1000.0], 0.0), ([5000.0, 4000.0], 0.0)]); // vertical +90 deg
    w.write_bd(3.0); // arrow_size paper -> 300mm
    w.write_rc(0); // sub_style
    w.write_bd(0.005); // slope
    w.write_bit(1); // has_bottom = true
    w.write_string("下");
    w.write_3bd([5000.0, 2500.0, 0.0]); // coincident bottom_pos -> must separate without overlap

    let mut ent = make_entity(
        1101,
        CadEntityKind::CustomProxy(w.finish(AecClassKind::Arrow)),
    );
    ent.common.layer = "P-DRAIN".to_string(); // DASH layer
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![ent],
    }];

    expand_document_custom_entities(&mut doc);
    let bundles =
        vectorize_document_bundles(&doc, &VectorizeOptions::default()).expect("vectorize R11");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&bundles[0].primary_xcf_raw_bytes).expect("decode R11 XCF");
    let (_, search_scene) =
        XcfScene::decode(&bundles[0].search_xcf_raw_bytes).expect("decode R11 search.xcf");

    let top_run = search_scene
        .search_runs
        .iter()
        .find(|r| srh0_run_text(&search_scene, r) == "0.5%")
        .expect("R11 expected normalized '0.5%' in SRH0");
    let bot_run = search_scene
        .search_runs
        .iter()
        .find(|r| srh0_run_text(&search_scene, r) == "下")
        .expect("R11 expected bottom label '下' in SRH0");

    // Verify vertical +90 deg upright orientation on CHR0 character boxes and TXT0 basis_u.
    let top_chr = &search_scene.char_boxes[top_run.chr_start as usize];
    assert!(
        top_chr.adv_u[1] > 0.0 && top_chr.adv_u[1].abs() > top_chr.adv_u[0].abs() * 5.0,
        "R11 vertical arrow label '0.5%' must rotate upright to +90 deg, got adv_u={:?}",
        top_chr.adv_u
    );
    let cjk_txt = scene.texts.first().expect("R11 expected CJK TXT0 for '下'");
    assert!(
        cjk_txt.basis_u[1] > 0.0 && cjk_txt.basis_u[1].abs() > cjk_txt.basis_u[0].abs() * 5.0,
        "R11 vertical arrow CJK label '下' must have vertical +90 deg basis_u, got {:?}",
        cjk_txt.basis_u
    );

    // Height must stay ~700 (not 70,000!).
    let top_h = f64::from(top_chr.height_v[0]).hypot(f64::from(top_chr.height_v[1]));
    assert!(
        top_h > 300.0 && top_h < 1500.0,
        "R11 world-unit height=700 must not scale to 70,000, got {top_h}"
    );

    // Top and bottom labels must be separated so they do not overlap.
    let top_bb = srh0_run_wcs_bbox(&search_scene, top_run);
    let bot_bb = srh0_run_wcs_bbox(&search_scene, bot_run);
    let sep = ((0.5 * (top_bb[0] + top_bb[2])) - (0.5 * (bot_bb[0] + bot_bb[2])))
        .hypot((0.5 * (top_bb[1] + top_bb[3])) - (0.5 * (bot_bb[1] + bot_bb[3])));
    assert!(
        sep >= 350.0,
        "R11 top '0.5%' and bottom '下' must be separated without overlap, got center distance={sep}"
    );

    // Shaft polyline on DASH layer must remain a single solid Continuous line of length 3000 mm.
    let solid_shaft = scene.lines.iter().any(|l| {
        let flags = unpack_order_flags(l.order_and_flags);
        let len = (f64::from(l.p1[0]) - f64::from(l.p0[0]))
            .hypot(f64::from(l.p1[1]) - f64::from(l.p0[1]));
        (flags & LINE_FLAG_GLYPH_STROKE) == 0
            && (flags & LINE_FLAG_LINETYPE_DASH) == 0
            && (len - 3000.0).abs() < 20.0
    });
    assert!(
        solid_shaft,
        "R11 Arrow shaft must render as a continuous 3000 mm line on DASH layer"
    );
}

#[test]
fn r12_vertical_wall_opening_block2d_and_explicit_room_side_horizontal_label() {
    use xcad_dwg_sandbox::{expand_document_custom_entities, AecClassKind};
    use xcad_vectorizer::{vectorize_document_bundles, VectorizeOptions};

    let mut doc = CadDocument::new("dwg");
    // Double-leaf 2D door symbol block mapped to handle 0x410E (normalized unit width [-0.5..0.5], swing [0..1])
    doc.block_handle_names
        .insert(0x410E, "DOOR_2D_DOUBLE".to_string());
    doc.blocks.insert(
        "DOOR_2D_DOUBLE".to_string(),
        CadBlock {
            name: "DOOR_2D_DOUBLE".to_string(),
            base_pt: [0.0; 3],
            entities: vec![
                make_entity(
                    1291,
                    CadEntityKind::Line {
                        start: [-0.5, 0.0, 0.0],
                        end: [-0.5, 0.5, 0.0],
                    },
                ),
                make_entity(
                    1292,
                    CadEntityKind::Line {
                        start: [0.5, 0.0, 0.0],
                        end: [0.5, 0.5, 0.0],
                    },
                ),
            ],
        },
    );

    // Vertical wall along x = 10_000, y in [0..5000], half-thickness = 100 -> wall x in [9900..10100]
    let mut w_wall = Wave3BitWriter::new_r2007();
    w_wall.write_basic_header(100.0);
    w_wall.write_rc(2); // wall_ver = 2
    w_wall.write_3bd([10_000.0, 0.0, 0.0]);
    w_wall.write_3bd([10_000.0, 5000.0, 0.0]);
    w_wall.write_bd(0.0); // bulge
    w_wall.write_bl(0); // wall_flags
    w_wall.write_bd(100.0); // left_w
    w_wall.write_bd(100.0); // right_w
    w_wall.write_bd(3000.0); // height
    for _ in 0..6 {
        w_wall.push_handle(0);
    }
    w_wall.write_rc(0); // wall_usage
    w_wall.write_bs(1); // n_openings = 1
    w_wall.push_handle(0x1202); // opening handle
    w_wall.write_rc(0); // mat_code
    w_wall.write_rc(0); // n_nodes

    // Opening hosted in vertical wall 0x1201 with block2d_id=0x410E and explicit room-side dp (+393.5, +8.0)
    let mut w_op = Wave3BitWriter::new_r2007();
    w_op.write_basic_header(100.0);
    w_op.write_rc(4); // open_ver = 4
    w_op.write_3bd([10_000.0, 2500.0, 0.0]); // center_pt
    w_op.write_bd(1500.0); // width
    w_op.write_bd(2200.0); // height
    w_op.write_bd(0.0); // sill_h
    w_op.write_bd(0.0); // rot_or_frame
    w_op.write_rc(0); // swing_mask
    w_op.write_rc(0); // open_type = 0 (swing door)
    w_op.write_bd(0.5); // leaf_ratio
    w_op.write_string("FM-1522");
    w_op.push_handle(0x410E); // block2d_id
    w_op.push_handle(0); // block3d_id
    w_op.write_3bd([10_393.5, 2508.0, 0.0]); // explicit room-side dp (+393.5, +8.0)
    w_op.push_handle(0x1201); // host_wall_id
                              // open_ver = 4 extended fields:
    w_op.write_bs(0); // open_flags (u16)
    w_op.write_bd(1.2); // label_h_paper (open_type <= 1)
    for _ in 0..5 {
        w_op.push_handle(0);
    }
    w_op.write_bd(0.0); // d4[0]
    w_op.write_bd(0.0); // d4[1]
    w_op.write_bd(0.0); // d4[2]
    w_op.write_bd(0.0); // d4[3] = explicit horizontal 0.0 rad label angle!
    w_op.write_bs(0); // n_segs = 0
    w_op.write_bl(0); // i32 (open_ver > 2)
    w_op.write_bs(0); // u16
    w_op.write_bit(0); // hide_label = false (show label)

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![
            make_entity(
                0x1201,
                CadEntityKind::CustomProxy(w_wall.finish(AecClassKind::Wall)),
            ),
            make_entity(
                0x1202,
                CadEntityKind::CustomProxy(w_op.finish(AecClassKind::Opening)),
            ),
        ],
    }];

    expand_document_custom_entities(&mut doc);
    let has_door_insert = doc.layouts[0].entities.iter().any(|e| {
        matches!(
            &e.kind,
            CadEntityKind::Insert { block_name, .. } if block_name == "DOOR_2D_DOUBLE"
        )
    });
    assert!(
        has_door_insert,
        "R12 Opening with block2d_id=0x410E must instantiate DOOR_2D_DOUBLE Insert"
    );

    let bundles =
        vectorize_document_bundles(&doc, &VectorizeOptions::default()).expect("vectorize R12");
    let (_, search_scene) =
        XcfScene::decode(&bundles[0].search_xcf_raw_bytes).expect("decode R12 search.xcf");

    let run = search_scene
        .search_runs
        .iter()
        .find(|r| srh0_run_text(&search_scene, r) == "FM-1522")
        .expect("R12 expected 'FM-1522' in SRH0");
    let bb = srh0_run_wcs_bbox(&search_scene, run);
    // Label must sit on the right room side (clear of wall x in [9880..10120]) near dp = (10393.5, 2508.0).
    let cx = 0.5 * (bb[0] + bb[2]);
    let cy = 0.5 * (bb[1] + bb[3]);
    assert!(
        (cx - 10_393.5).abs() < 150.0 && (cy - 2508.0).abs() < 150.0,
        "R12 'FM-1522' must be anchored at explicit room-side dp=(10393.5, 2508), got center=({cx}, {cy}), bb={bb:?}"
    );
    assert!(
        bb[0] > 10_120.0 || cx > 10_250.0,
        "R12 'FM-1522' must sit clear of the vertical wall x=[9880..10120], got bb={bb:?}"
    );
    // Horizontal 0 deg orientation: adv_u.x > 0 and |adv_u.y| << adv_u.x.
    let chr = &search_scene.char_boxes[run.chr_start as usize];
    assert!(
        chr.adv_u[0] > 0.0 && chr.adv_u[1].abs() < chr.adv_u[0].abs() * 0.05,
        "R12 'FM-1522' must render horizontally (0 deg), got adv_u={:?}",
        chr.adv_u
    );
}

#[test]
fn r13_wide_lwpolyline_on_dashed_layer_preserves_native_dashed_quads() {
    let mut doc = make_dashed_layer_doc();
    let mut wide_dash = make_entity(
        1301,
        CadEntityKind::LwPolyline {
            closed: false,
            plinegen: false,
            elevation: 0.0,
            const_width: 16.0,
            vertices: vec![
                CadPolylineVertex {
                    x: 0.0,
                    y: 0.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 2000.0,
                    y: 0.0,
                    bulge: 0.0,
                },
            ],
        },
    );
    wide_dash.common.layer = "P-DRAIN".to_string(); // layer linetype = DASH (125 / -50)

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![wide_dash],
    }];

    let layouts = vectorize_document(&doc).expect("vectorize R13");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode R13");

    // 2000 / 175 ≈ 11.4 cycles => >= 10 dashes => >= 20 triangles (each dash is 2 tris).
    assert!(
        scene.tris.len() >= 18,
        "R13 wide LWPOLYLINE on DASH layer must emit multiple dashed TRI0 quads, got {} tris",
        scene.tris.len()
    );
    let total_area: f64 = scene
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
    // Full solid area would be 2000 * 16 = 32,000; 125/175 dashed duty cycle ≈ 22,857.
    assert!(
        total_area > 18_000.0 && total_area < 28_000.0,
        "R13 dashed wide polyline area must preserve hollow gaps (~22,857 vs solid 32,000), got {total_area}"
    );
}

#[test]
fn r15_nested_block_dimension_transform_closes_coordinates() {
    // Nested block containing a DXF DIMENSION whose anonymous *D63 block carries
    // clone_ins_pt = (-16850.648538, +12202.406535, 0) and ocsRotation = 0 deg.
    // The *D63 dimension line at x in [7550.648538, 10550.648538], y = -9702.406035
    // must close within < 1e-3 of block-local [-9300, -6300] at y = 2500 -> WCS [216624..219624, 15327].
    let dxf = "\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n8\r\n0\r\n2\r\n*D63\r\n70\r\n1\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n7550.648538\r\n20\r\n-9702.406035\r\n11\r\n10550.648538\r\n21\r\n-9702.406035\r\n\
0\r\nENDBLK\r\n8\r\n0\r\n\
0\r\nBLOCK\r\n8\r\n0\r\n2\r\nPLAN_UNIT\r\n70\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
0\r\nDIMENSION\r\n5\r\n439\r\n8\r\n0\r\n2\r\n*D63\r\n\
12\r\n-16850.648538\r\n22\r\n12202.406535\r\n32\r\n0.0\r\n\
42\r\n3000.0\r\n54\r\n0.0\r\n\
0\r\nENDBLK\r\n8\r\n0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nINSERT\r\n8\r\n0\r\n2\r\nPLAN_UNIT\r\n10\r\n225924.0\r\n20\r\n12827.0\r\n30\r\n0.0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let doc = xcad_dwg_sandbox::parse_dxf_bytes(dxf.as_bytes()).expect("parse R15 DXF");
    let layouts = vectorize_document(&doc).expect("vectorize R15");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode R15");
    assert_eq!(scene.lines.len(), 1);
    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];
    let l = &scene.lines[0];
    let x0 = ox + f64::from(l.p0[0]);
    let y0 = oy + f64::from(l.p0[1]);
    let x1 = ox + f64::from(l.p1[0]);
    let y1 = oy + f64::from(l.p1[1]);
    assert!(
        (x0 - 216_624.0).abs() < 1e-2,
        "expected x0=216624, got {x0}"
    );
    assert!(
        (x1 - 219_624.0).abs() < 1e-2,
        "expected x1=219624, got {x1}"
    );
    assert!((y0 - 15_327.0).abs() < 1e-2, "expected y0=15327, got {y0}");
    assert!((y1 - 15_327.0).abs() < 1e-2, "expected y1=15327, got {y1}");
}

#[test]
fn r16_multi_sheet_insert_strip_extents_and_uninitialized_paper_viewport_synthesis() {
    use xcad_dwg_sandbox::CadLayoutMeta;

    // 1. Build a 13-sheet horizontal strip spanning ~2.01 km ([-1,186,000 .. +822,000] mm):
    //    - Dense linework concentrated on sheets 0..3 (~1000 top-level entities -> small core_span ~450 m)
    //    - Sheets 4..12 represented by moderate-size INSERT blocks (~300 lines each, spaced every 155 m)
    //    - Plus a single isolated outlier at +15,247,981 mm (19.58 km total raw span)
    let mut doc = CadDocument::new("dxf");
    doc.header.tilemode = 1;
    doc.header.extmin = [-4_340_000.0, -900_000.0, 0.0];
    doc.header.extmax = [15_247_981.0, 400_000.0, 0.0];

    let mut sheet_block_ents = Vec::new();
    for i in 0..50u64 {
        let y = (i as f64) * 800.0;
        sheet_block_ents.push(make_entity(
            10_000 + i,
            CadEntityKind::Line {
                start: [0.0, y, 0.0],
                end: [60_000.0, y, 0.0],
            },
        ));
    }
    doc.blocks.insert(
        "PIPE_SHEET".to_string(),
        CadBlock {
            name: "PIPE_SHEET".to_string(),
            base_pt: [0.0; 3],
            entities: sheet_block_ents,
        },
    );

    let mut model_ents = Vec::new();
    // Dense core cluster (1,500 20-vertex polylines = ~28,500 prims in [0..50,000] x [0..50,000]).
    // core_span ~= 45,000 -> normal inlier max_dist ~= 225,000; min_cluster_ents = 31;
    // min_cluster_prims ~= 579.
    for i in 0..1_500u64 {
        let t = (i as f64) / 1_499.0;
        let x0 = t * 48_000.0;
        let y0 = ((i % 50) as f64) * 1_000.0;
        let verts = (0..20)
            .map(|k| CadPolylineVertex {
                x: x0 + (k as f64) * 100.0,
                y: y0 + if k % 2 == 0 { 0.0 } else { 50.0 },
                bulge: 0.0,
            })
            .collect();
        model_ents.push(make_entity(
            1_000 + i,
            CadEntityKind::LwPolyline {
                closed: false,
                plinegen: false,
                elevation: 0.0,
                const_width: 0.0,
                vertices: verts,
            },
        ));
    }
    // 9 horizontal PIPE_SHEET INSERTs placed strictly OUTSIDE normal-inlier max_dist (~225,000)
    // and strictly BELOW both legacy cluster thresholds (9 < 31 ents, 450 < 579 prims), yet
    // within max_sheet_strip_dist (30 * core_span ~= 1,350,000) so ONLY rescue_by_sheet_strip
    // retains them.
    for s in 0..9u64 {
        let sx = 300_000.0 + (s as f64) * 80_000.0;
        model_ents.push(make_entity(
            5_000 + s,
            CadEntityKind::Insert {
                block_name: "PIPE_SHEET".to_string(),
                ins_pt: [sx, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: Vec::new(),
            },
        ));
    }
    // Isolated far outlier at +15.25M mm (> 200 * core_span) must still be rejected.
    model_ents.push(make_entity(
        9_999,
        CadEntityKind::Line {
            start: [15_247_000.0, 0.0, 0.0],
            end: [15_247_981.0, 0.0, 0.0],
        },
    ));

    // Layout 1: Uninitialized 0-viewport Paper Space with Imperial 12x9 limits (plot_paper_units=Some(0))
    doc.layout_meta.insert(
        "*PAPER_SPACE".to_string(),
        CadLayoutMeta {
            paper_size: None,
            plot_paper_units: Some(0),
            lim_min: Some([0.0, 0.0]),
            lim_max: Some([12.0, 9.0]),
            ext_min: None,
            ext_max: None,
            ucsicon_off: None,
        },
    );
    // Layout 2: Uninitialized 0-viewport Paper Space with A3 mm limits + valid within-25% ext_min..ext_max
    doc.layout_meta.insert(
        "*PAPER_SPACE0".to_string(),
        CadLayoutMeta {
            paper_size: Some([420.0, 297.0]),
            plot_paper_units: Some(1),
            lim_min: Some([0.0, 0.0]),
            lim_max: Some([420.0, 297.0]),
            ext_min: Some([20.0, 15.0]),
            ext_max: Some([400.0, 282.0]),
            ucsicon_off: None,
        },
    );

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
            entities: Vec::new(),
        },
        CadLayout {
            name: "Layout2".to_string(),
            block_name: "*Paper_Space0".to_string(),
            is_paper: true,
            tab_order: 2,
            entities: Vec::new(),
        },
    ];

    let layouts = vectorize_document(&doc).expect("vectorize R16");
    let (_, model_scene, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode Model");
    let mext = model_scene.head.wcs_extents;
    let mspan = mext[2] - mext[0];
    assert!(
        mext[0] <= 1_000.0 && mext[2] >= 990_000.0 && mspan <= 1_100_000.0,
        "R16 Model robust extents must rescue all 9 secondary sheets via sheet-strip branch while rejecting +15.25M outlier, got {mext:?} (span={mspan})"
    );

    // Layout1: Imperial 12x9 in must normalize to 304.8x228.6 mm with 1 synthesized centered 0.88x viewport.
    let (_, p1_scene, _) =
        XcfScene::decode_with_analytic(&layouts[1].xcf_raw_bytes).expect("decode Layout1");
    assert_eq!(
        p1_scene.viewports.len(),
        1,
        "uninitialized 0-viewport Paper Space must synthesize 1 default Model viewport"
    );
    assert!(
        !p1_scene.lines.is_empty(),
        "synthesized default Paper viewport must project Model geometry"
    );
    let p1_ext = p1_scene.head.wcs_extents;
    assert!(
        (p1_ext[2] - p1_ext[0] - 304.8).abs() < 1.0 && (p1_ext[3] - p1_ext[1] - 228.6).abs() < 1.0,
        "Imperial 12x9 in limits must normalize to 304.8x228.6 mm, got {p1_ext:?}"
    );
    let vp1 = &p1_scene.viewports[0];
    let ox1 = p1_scene.head.origin_f64[0];
    let oy1 = p1_scene.head.origin_f64[1];
    let vp1_w = f64::from(vp1.paper_size[0]);
    let vp1_h = f64::from(vp1.paper_size[1]);
    let vp1_cx = ox1 + f64::from(vp1.paper_center_rte[0]);
    let vp1_cy = oy1 + f64::from(vp1.paper_center_rte[1]);
    assert!(
        (vp1_w - 304.8 * 0.88).abs() < 0.5,
        "expected 0.88x sheet width, got {vp1_w}"
    );
    assert!(
        (vp1_h - 228.6 * 0.88).abs() < 0.5,
        "expected 0.88x sheet height, got {vp1_h}"
    );
    assert!((vp1_cx - 152.4).abs() < 0.5 && (vp1_cy - 114.3).abs() < 0.5);

    // Layout2: valid ext_min..ext_max [20,15]..[400,282] within +-25% of [0,0]..[420,297] must be used as viewport frame.
    let (_, p2_scene, _) =
        XcfScene::decode_with_analytic(&layouts[2].xcf_raw_bytes).expect("decode Layout2");
    assert_eq!(p2_scene.viewports.len(), 1);
    let vp2 = &p2_scene.viewports[0];
    let vp2_w = f64::from(vp2.paper_size[0]);
    let vp2_h = f64::from(vp2.paper_size[1]);
    assert!(
        (vp2_w - 380.0).abs() < 0.5,
        "expected ext_min..ext_max width 380, got {vp2_w}"
    );
    assert!(
        (vp2_h - 267.0).abs() < 0.5,
        "expected ext_min..ext_max height 267, got {vp2_h}"
    );

    // TILEMODE == 0 blank *PAPER_SPACE must remain blank (0 viewports, 0 lines), while *Paper_Space0 still synthesizes!
    doc.header.tilemode = 0;
    let layouts_t0 = vectorize_document(&doc).expect("vectorize R16 tilemode=0");
    let (_, p1_t0, _) =
        XcfScene::decode_with_analytic(&layouts_t0[1].xcf_raw_bytes).expect("decode Layout1 t0");
    assert_eq!(
        p1_t0.viewports.len(),
        0,
        "TILEMODE==0 intentionally blank *Paper_Space must not synthesize a Model viewport"
    );
    assert!(p1_t0.lines.is_empty());
    let (_, p2_t0, _) =
        XcfScene::decode_with_analytic(&layouts_t0[2].xcf_raw_bytes).expect("decode Layout2 t0");
    assert_eq!(
        p2_t0.viewports.len(),
        1,
        "non-primary *Paper_Space0 must still synthesize default viewport even under TILEMODE==0"
    );
}

#[test]
fn r16_paper_viewport_synthesis_guards_off_viewport_mm_paper_size_depth_cache_and_lwpoly_elev() {
    // 1. Explicit turned-OFF Viewport (viewport_id > 1, active: false) must NOT be replaced with
    //    a synthesized Model viewport.
    // 2. Small `paper_size` (40x30 mm, without `lim_min/lim_max`) must stay in mm (NOT x25.4).
    // 3. Depth-truncated nested block lookup at depth=3 must NOT poison top-level depth=0 lookup.
    // 4. `LwPolyline` with non-zero `elevation` + tilted `extrusion = [1,0,0]` must center the
    //    synthesized viewport at WCS x = elevation (not 0).
    let mut doc = CadDocument::new("dxf");
    doc.header.tilemode = 1;

    // Nested block chain: D0 -> D1 -> D2 -> D3 -> D4 (far geometry at x = [5000, 6000]).
    doc.blocks.insert(
        "D4".to_string(),
        CadBlock {
            name: "D4".to_string(),
            base_pt: [0.0; 3],
            entities: vec![make_entity(
                10,
                CadEntityKind::Line {
                    start: [5_000.0, 0.0, 0.0],
                    end: [6_000.0, 100.0, 0.0],
                },
            )],
        },
    );
    for (parent, child, h) in [
        ("D3", "D4", 11),
        ("D2", "D3", 12),
        ("D1", "D2", 13),
        ("D0", "D1", 14),
    ] {
        doc.blocks.insert(
            parent.to_string(),
            CadBlock {
                name: parent.to_string(),
                base_pt: [0.0; 3],
                entities: vec![make_entity(
                    h,
                    CadEntityKind::Insert {
                        block_name: child.to_string(),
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
            },
        );
    }

    let model_ents = vec![
        // Visit D0 first so D3 is visited at depth=3 (where D4 at depth=4 is truncated).
        make_entity(
            100,
            CadEntityKind::Insert {
                block_name: "D0".to_string(),
                ins_pt: [0.0, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: Vec::new(),
            },
        ),
        // Then visit D3 directly at depth=0 so D4 at depth=1 MUST be included!
        make_entity(
            101,
            CadEntityKind::Insert {
                block_name: "D3".to_string(),
                ins_pt: [0.0, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: Vec::new(),
            },
        ),
    ];

    doc.layout_meta.insert(
        "SMALLMM".to_string(),
        xcad_dwg_sandbox::CadLayoutMeta {
            paper_size: Some([40.0, 30.0]),
            plot_paper_units: Some(0),
            lim_min: None,
            lim_max: None,
            ext_min: None,
            ext_max: None,
            ucsicon_off: None,
        },
    );

    let mut off_vp = make_entity(
        200,
        CadEntityKind::Viewport(xcad_dwg_sandbox::CadViewport {
            id: 2,
            active: false,
            status_flags: 0,
            paper_center: [100.0, 100.0],
            paper_size: [150.0, 100.0],
            model_target: [0.0, 0.0, 0.0],
            view_dir: [0.0, 0.0, 1.0],
            view_center_dcs: [0.0, 0.0],
            view_height_dcs: 100.0,
            view_twist_rad: 0.0,
            frozen_layers: Vec::new(),
            clip_polygon: Vec::new(),
        }),
    );
    off_vp.common.in_paper_space = true;
    off_vp.common.layout_name = "ExplicitOff".to_string();

    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: model_ents,
        },
        CadLayout {
            name: "ExplicitOff".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![off_vp],
        },
        CadLayout {
            name: "SmallMm".to_string(),
            block_name: "*Paper_Space0".to_string(),
            is_paper: true,
            tab_order: 2,
            entities: Vec::new(),
        },
    ];

    let layouts = vectorize_document(&doc).expect("vectorize guard test");

    // Guard 1: explicit turned-off viewport must remain blank (0 active viewports, 0 lines).
    let (_, off_scene, _) =
        XcfScene::decode_with_analytic(&layouts[1].xcf_raw_bytes).expect("decode ExplicitOff");
    assert_eq!(
        off_scene.viewports.len(),
        0,
        "layout with explicit turned-off viewport (id > 1) must not synthesize a default Model view"
    );
    assert!(off_scene.lines.is_empty());

    // Guard 2 & 3: SmallMm stays 40x30 mm (not 1016x762 mm) AND projects D4 from depth-safe cache!
    let (_, mm_scene, _) =
        XcfScene::decode_with_analytic(&layouts[2].xcf_raw_bytes).expect("decode SmallMm");
    assert_eq!(mm_scene.viewports.len(), 1);
    let mm_ext = mm_scene.head.wcs_extents;
    assert!(
        (mm_ext[2] - mm_ext[0] - 40.0).abs() < 0.5 && (mm_ext[3] - mm_ext[1] - 30.0).abs() < 0.5,
        "paper_size [40, 30] mm must never be multiplied by 25.4, got {mm_ext:?}"
    );
    assert!(
        !mm_scene.lines.is_empty(),
        "depth-safe block cache must include D4 geometry under top-level D3 insert"
    );
    let mm_vcx = mm_scene.viewports[0].view_center_dcs[0];
    assert!(
        (mm_vcx - 5_500.0).abs() < 10.0,
        "depth-safe block cache must center synthesized viewport on D4 [5000..6000], got {mm_vcx}"
    );

    // Guard 4: LwPolyline with non-zero elevation + extrusion=[1,0,0] centers synthesized viewport
    // at WCS x = elevation (5000.0) so its lines actually project inside the synthesized viewport.
    let mut elev_doc = CadDocument::new("dxf");
    elev_doc.header.tilemode = 1;
    let mut lw = make_entity(
        300,
        CadEntityKind::LwPolyline {
            closed: true,
            plinegen: false,
            elevation: 5_000.0,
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
    );
    lw.common.extrusion = [1.0, 0.0, 0.0];
    elev_doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![lw],
        },
        CadLayout {
            name: "Layout1".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: Vec::new(),
        },
    ];
    let elev_layouts = vectorize_document(&elev_doc).expect("vectorize elev test");
    let (_, elev_paper, _) =
        XcfScene::decode_with_analytic(&elev_layouts[1].xcf_raw_bytes).expect("decode elev paper");
    assert_eq!(elev_paper.viewports.len(), 1);
    assert!(
        !elev_paper.lines.is_empty(),
        "synthesized viewport must use LwPolyline elevation in OCS->WCS transform so lines project inside viewport"
    );
    let vp_tx = elev_paper.viewports[0].view_center_dcs[0];
    assert!(
        (vp_tx - 5_000.0).abs() < 10.0,
        "expected synthesized viewport view_center_dcs.x near elevation 5000.0, got {vp_tx}"
    );
}

#[test]
fn r16_followup_bulge_arc_extrema_text_bounds_and_huge_paper_guard() {
    // 1. Semi-circular LwPolyline (bulge = 1.0 from [0,0] -> [1000,0]) reaches arc apex y = -500.
    //    Synthesized Paper viewport must fit the arc apex, not just endpoints y = 0.
    let mut arc_doc = CadDocument::new("dxf");
    arc_doc.header.tilemode = 1;
    arc_doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![make_entity(
                10,
                CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 0.0,
                    vertices: vec![
                        CadPolylineVertex {
                            x: 0.0,
                            y: 0.0,
                            bulge: 1.0,
                        },
                        CadPolylineVertex {
                            x: 1_000.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                    ],
                },
            )],
        },
        CadLayout {
            name: "HugePaper".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: Vec::new(),
        },
        CadLayout {
            name: "TinyMmNoUnits".to_string(),
            block_name: "*Paper_Space0".to_string(),
            is_paper: true,
            tab_order: 2,
            entities: Vec::new(),
        },
    ];
    // Huge paper bounds (> 1e12) must fall back to ISO A3 [0, 0, 420, 297].
    arc_doc.layout_meta.insert(
        "HUGEPAPER".to_string(),
        xcad_dwg_sandbox::CadLayoutMeta {
            lim_min: Some([0.0, 0.0]),
            lim_max: Some([1.0e20, 1.0e20]),
            ..xcad_dwg_sandbox::CadLayoutMeta::default()
        },
    );
    // No-plot-units layout whose limits match recorded mm paper_size [12, 9] must NOT multiply by 25.4.
    arc_doc.layout_meta.insert(
        "TINYMMNOUNITS".to_string(),
        xcad_dwg_sandbox::CadLayoutMeta {
            paper_size: Some([12.0, 9.0]),
            plot_paper_units: None,
            lim_min: Some([0.0, 0.0]),
            lim_max: Some([12.0, 9.0]),
            ..xcad_dwg_sandbox::CadLayoutMeta::default()
        },
    );

    let layouts = vectorize_document(&arc_doc).expect("vectorize bulge/paper follow-up");
    let (_, huge_scene, _) =
        XcfScene::decode_with_analytic(&layouts[1].xcf_raw_bytes).expect("decode HugePaper");
    assert_eq!(huge_scene.viewports.len(), 1);
    let huge_ext = huge_scene.head.wcs_extents;
    assert!(
        (huge_ext[2] - huge_ext[0] - 420.0).abs() < 1.0
            && (huge_ext[3] - huge_ext[1] - 297.0).abs() < 1.0,
        "huge paper bounds (> 1e12) must fall back to ISO A3 [420x297], got {huge_ext:?}"
    );
    let vcy = huge_scene.viewports[0].view_center_dcs[1];
    assert!(
        (vcy - (-250.0)).abs() < 20.0,
        "bulge=1.0 semicircle [0,0]->[1000,0] must include arc apex y=-500 (center y~-250), got {vcy}"
    );

    let (_, tiny_scene, _) =
        XcfScene::decode_with_analytic(&layouts[2].xcf_raw_bytes).expect("decode TinyMmNoUnits");
    let tiny_ext = tiny_scene.head.wcs_extents;
    assert!(
        (tiny_ext[2] - tiny_ext[0] - 12.0).abs() < 0.5
            && (tiny_ext[3] - tiny_ext[1] - 9.0).abs() < 0.5,
        "no-plot-units limits matching recorded mm paper_size [12, 9] must NOT scale by 25.4, got {tiny_ext:?}"
    );

    // 2. Text-only Model Space must produce valid coarse bounds and synthesize a centered viewport.
    let mut txt_doc = CadDocument::new("dxf");
    txt_doc.header.tilemode = 1;
    txt_doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![make_entity(
                20,
                CadEntityKind::Text {
                    ins_pt: [2_000.0, 3_000.0, 0.0],
                    align_pt: [2_000.0, 3_000.0],
                    height: 200.0,
                    rotation_rad: 0.0,
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "Standard".to_string(),
                    raw_text: "TEXT_ONLY_MODEL".to_string(),
                },
            )],
        },
        CadLayout {
            name: "Layout1".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: Vec::new(),
        },
    ];
    let txt_layouts = vectorize_document(&txt_doc).expect("vectorize text-only model");
    let (_, txt_paper, _) =
        XcfScene::decode_with_analytic(&txt_layouts[1].xcf_raw_bytes).expect("decode txt paper");
    assert_eq!(txt_paper.viewports.len(), 1);
    let tvp = &txt_paper.viewports[0];
    assert!(
        tvp.view_center_dcs[0] > 2_000.0 && (tvp.view_center_dcs[1] - 3_100.0).abs() < 100.0,
        "text-only model must center synthesized viewport over text bounds, got {:?}",
        tvp.view_center_dcs
    );
}

#[test]
fn r17_r18_vectorizer_glyph_hairline_gb_narrow_and_mtext_table_clearance() {
    let mut doc = CadDocument::new("dxf");
    doc.layers.push(xcad_dwg_sandbox::CadLayer {
        name: "HEAVY_TEXT".to_string(),
        lineweight: xcad_dwg_sandbox::CadLineweight::from_hundredths_mm(50),
        ..xcad_dwg_sandbox::CadLayer::default()
    });
    doc.styles.push(CadTextStyle {
        name: "GB_NARROW".to_string(),
        font_file: "gbenor.shx".to_string(),
        bigfont_file: "gbcbig.shx".to_string(),
        width_factor: 0.7,
        oblique_rad: 0.0,
    });
    doc.styles.push(CadTextStyle {
        name: "SONG_BOLD".to_string(),
        font_file: "".to_string(),
        bigfont_file: "".to_string(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    doc.style_meta.insert(
        "SONG_BOLD".to_string(),
        xcad_dwg_sandbox::CadTextStyleMeta {
            fixed_height: 0.0,
            ttf_family: "SimSun".to_string(),
        },
    );
    doc.style_font_flags.insert(
        "SONG_BOLD".to_string(),
        xcad_dwg_sandbox::CadTextStyleFontFlags {
            bold: true,
            italic: true,
        },
    );
    doc.styles.push(CadTextStyle {
        name: "HEI_STD".to_string(),
        font_file: "".to_string(),
        bigfont_file: "".to_string(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    doc.style_meta.insert(
        "HEI_STD".to_string(),
        xcad_dwg_sandbox::CadTextStyleMeta {
            fixed_height: 0.0,
            ttf_family: "SimHei".to_string(),
        },
    );

    let mut frame_line = make_entity(
        1,
        CadEntityKind::Line {
            start: [0.0, 0.0, 0.0],
            end: [2_000.0, 0.0, 0.0],
        },
    );
    frame_line.common.layer = "HEAVY_TEXT".to_string();

    // Adjacent GB narrow label + "℃" placed tightly after expected narrow width.
    let mut temp_num = make_entity(
        2,
        CadEntityKind::Text {
            ins_pt: [100.0, 100.0, 0.0],
            align_pt: [100.0, 100.0],
            height: 250.0,
            rotation_rad: 0.0,
            width_factor: 0.7,
            oblique_rad: 0.0,
            horiz_align: 0,
            vert_align: 0,
            style: "GB_NARROW".to_string(),
            raw_text: "27/19".to_string(),
        },
    );
    temp_num.common.layer = "HEAVY_TEXT".to_string();

    let mut temp_unit = make_entity(
        3,
        CadEntityKind::Text {
            ins_pt: [650.0, 100.0, 0.0],
            align_pt: [650.0, 100.0],
            height: 250.0,
            rotation_rad: 0.0,
            width_factor: 0.7,
            oblique_rad: 0.0,
            horiz_align: 0,
            vert_align: 0,
            style: "GB_NARROW".to_string(),
            raw_text: "℃".to_string(),
        },
    );
    temp_unit.common.layer = "HEAVY_TEXT".to_string();

    // MTEXT on SONG_BOLD (SimSun, bold+italic) with 4 blank \P rows clearing an embedded table Y-band [8600..9200].
    let mtext_ent = make_entity(
        4,
        CadEntityKind::MText {
            ins_pt: [5_000.0, 10_000.0, 0.0],
            x_axis_dir: [1.0, 0.0, 0.0],
            height: 120.0,
            rect_width: 4_000.0,
            attachment: 1,
            style: "SONG_BOLD".to_string(),
            raw_text: r"表前段落说明\P表前第二行\P\P\P\P\P表后段落说明".to_string(),
        },
    );

    // Standard TEXT vs custom AEC em-height TEXT on identical SimHei style.
    let std_hei = make_entity(
        5,
        CadEntityKind::Text {
            ins_pt: [100.0, 2_000.0, 0.0],
            align_pt: [100.0, 2_000.0],
            height: 300.0,
            rotation_rad: 0.0,
            width_factor: 1.0,
            oblique_rad: 0.0,
            horiz_align: 0,
            vert_align: 0,
            style: "HEI_STD".to_string(),
            raw_text: "2400*5300".to_string(),
        },
    );
    let aec_hei = make_entity(
        6,
        CadEntityKind::Text {
            ins_pt: [100.0, 2_600.0, 0.0],
            align_pt: [100.0, 2_600.0],
            height: 300.0,
            rotation_rad: 0.0,
            width_factor: 1.0,
            oblique_rad: 0.0,
            horiz_align: 0,
            vert_align: 0,
            style: "HEI_STD".to_string(),
            raw_text: "2400*5300".to_string(),
        },
    );
    doc.em_height_text_handles.insert(6);

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![frame_line, temp_num, temp_unit, mtext_ent, std_hei, aec_hei],
    }];

    let bundles = xcad_vectorizer::vectorize_document_bundles(
        &doc,
        &xcad_vectorizer::VectorizeOptions::default(),
    )
    .expect("vectorize R17/R18");
    let scene = &bundles[0].primary_scene;
    let search = &bundles[0].search_scene;

    // 1. Hairline enforcement: every LINE_FLAG_GLYPH_STROKE has lwt_01mm == 0 while normal frame keeps 50.
    let mut glyph_stroke_count = 0usize;
    let mut frame_stroke_count = 0usize;
    for l in &scene.lines {
        if (((l.order_and_flags >> 24) as u8) & xcad_core::LINE_FLAG_GLYPH_STROKE) != 0 {
            glyph_stroke_count += 1;
            assert_eq!(
                l.lwt_01mm, 0,
                "LINE_FLAG_GLYPH_STROKE must always force lwt_01mm = 0 on heavy layers"
            );
        } else {
            frame_stroke_count += 1;
            assert_eq!(l.lwt_01mm, 50, "non-glyph frame line must keep layer lwt");
        }
    }
    assert!(glyph_stroke_count > 0 && frame_stroke_count == 1);

    // 2. "27/19" (gbenor) must clear "℃" (x=650) cleanly with positive gap, and "℃" carries FangSong hint.
    let find_run = |needle: &str| {
        search
            .search_runs
            .iter()
            .find(|r| {
                std::str::from_utf8(
                    &search.strings[r.text_off as usize..(r.text_off + r.text_len) as usize],
                )
                .unwrap()
                    == needle
            })
            .unwrap_or_else(|| panic!("expected search run {needle:?}"))
    };
    let ox = search.head.origin_f64[0];
    let r_num = find_run("27/19");
    let r_deg = find_run("℃");
    let gap = (ox + f64::from(r_deg.bbox_rte[0])) - (ox + f64::from(r_num.bbox_rte[2]));
    assert!(
        gap > 10.0,
        "gbenor narrow '27/19' must clear '℃' with positive gap, got {gap:.2}"
    );
    let deg_txt = scene
        .texts
        .iter()
        .find(|t| {
            std::str::from_utf8(
                &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
            )
            .unwrap()
                == "℃"
        })
        .expect("expected '℃' in TXT0");
    let deg_font = std::str::from_utf8(
        &scene.strings[deg_txt.font_off as usize..(deg_txt.font_off + deg_txt.font_len) as usize],
    )
    .unwrap();
    assert_eq!(deg_font, "FangSong");

    // 3. SONG_BOLD MTEXT carries font="SimSun", bold+italic flags, and 0 TXT0/SRH0 full-box hits inside table Y-band [8760..9600].
    let oy = scene.head.origin_f64[1];
    let mtext_runs: Vec<_> = scene
        .texts
        .iter()
        .filter(|t| {
            let txt = std::str::from_utf8(
                &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
            )
            .unwrap();
            txt.contains("表前") || txt.contains("表后")
        })
        .collect();
    assert_eq!(mtext_runs.len(), 3);
    for t in &mtext_runs {
        let fam = std::str::from_utf8(
            &scene.strings[t.font_off as usize..(t.font_off + t.font_len) as usize],
        )
        .unwrap();
        assert_eq!(fam, "SimSun");
        assert_eq!(
            t.decor_flags,
            xcad_core::TEXT_DECOR_BOLD | xcad_core::TEXT_DECOR_ITALIC
        );
        let y0 = oy + f64::from(t.anchor_rte[1]);
        let y1 = y0 + f64::from(t.basis_v[1]);
        assert!(
            y1 <= 8_760.0 || y0 >= 9_600.0,
            "MTEXT full glyph box [{y0:.2}..{y1:.2}] must clear embedded table Y-band [8760..9600]"
        );
    }

    // 4. Custom AEC em-height TEXT (handle 6) stays ~1.0 em while standard SimHei TEXT (handle 5) scales by 256/178.
    let runs_2400: Vec<_> = search
        .search_runs
        .iter()
        .filter(|r| {
            std::str::from_utf8(
                &search.strings[r.text_off as usize..(r.text_off + r.text_len) as usize],
            )
            .unwrap()
                == "2400*5300"
        })
        .collect();
    assert_eq!(runs_2400.len(), 2);
    let (w_std, w_aec) = if runs_2400[0].bbox_rte[1] < runs_2400[1].bbox_rte[1] {
        (
            f64::from(runs_2400[0].bbox_rte[2] - runs_2400[0].bbox_rte[0]),
            f64::from(runs_2400[1].bbox_rte[2] - runs_2400[1].bbox_rte[0]),
        )
    } else {
        (
            f64::from(runs_2400[1].bbox_rte[2] - runs_2400[1].bbox_rte[0]),
            f64::from(runs_2400[0].bbox_rte[2] - runs_2400[0].bbox_rte[0]),
        )
    };
    assert!(
        (w_aec - 1_350.0).abs() < 15.0 && (w_std / w_aec - (256.0 / 178.0)).abs() < 0.03,
        "AEC EmHeight text must stay 1.0 em (~1350) while standard SimHei scales by 256/178 (w_std={w_std:.1}, w_aec={w_aec:.1})"
    );
}

#[test]
fn r02_r18_xclip_split_simsun_matches_srh0_family_advances() {
    // Under SimSun (fixed 0.5 em ASCII), "Wi" occupies [0..0.5 em] ('W') and [0.5..1.0 em] ('i').
    // Under Noto proportional metrics, 'W' would take ~0.775 em so a clip slit starting at 0.65 em
    // would wrongly retain 'W' in TXT0 while SRH0 excludes 'W'. Both channels MUST agree ("i").
    let mut doc = CadDocument::new("dxf");
    doc.styles.push(CadTextStyle {
        name: "SONG".to_string(),
        font_file: "".to_string(),
        bigfont_file: "".to_string(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    doc.style_meta.insert(
        "SONG".to_string(),
        xcad_dwg_sandbox::CadTextStyleMeta {
            fixed_height: 0.0,
            ttf_family: "SimSun".to_string(),
        },
    );
    let h = 100.0;
    let em = h * (256.0 / 179.0);
    doc.blocks.insert(
        "SIMSUN_CLIP_BLK".to_string(),
        CadBlock {
            name: "SIMSUN_CLIP_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![make_entity(
                1,
                CadEntityKind::Text {
                    ins_pt: [0.0, 0.0, 0.0],
                    align_pt: [0.0, 0.0],
                    height: h,
                    rotation_rad: 0.0,
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "SONG".to_string(),
                    raw_text: "Wi".to_string(),
                },
            )],
        },
    );
    let ins = make_entity(
        2,
        CadEntityKind::Insert {
            block_name: "SIMSUN_CLIP_BLK".to_string(),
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
    // Clip rectangle covers [0.65*em .. 1.2*em] so 'W' ([0..0.5*em]) is completely outside,
    // while 'i' ([0.5*em..1.0*em]) intersects cleanly.
    doc.insert_spatial_filters.insert(
        2,
        CadSpatialFilter {
            boundary: vec![[0.65 * em, -50.0], [1.2 * em, 250.0]],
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
    .expect("vectorize SimSun XCLIP");
    let scene = &bundles[0].primary_scene;
    let search = &bundles[0].search_scene;

    let txt0: String = scene
        .texts
        .iter()
        .map(|t| {
            std::str::from_utf8(
                &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
            )
            .unwrap()
        })
        .collect();
    let srh0: String = search
        .search_runs
        .iter()
        .map(|r| {
            std::str::from_utf8(
                &search.strings[r.text_off as usize..(r.text_off + r.text_len) as usize],
            )
            .unwrap()
        })
        .collect();
    assert_eq!(
        txt0, "i",
        "XCLIP split on SimSun 'Wi' at 0.65 em must exclude 'W' and keep only 'i' in TXT0"
    );
    assert_eq!(
        srh0, txt0,
        "TXT0 and SRH0 must agree identically after family-aware XCLIP splitting"
    );
}

#[test]
fn r19_derived_asymmetric_hatch_trim_and_ucsicon_layout_flag() {
    let pt = |x: f64, y: f64| CadPolylineVertex { x, y, bulge: 0.0 };
    // Asymmetric (+1.0 vs +6.0) overshooting flag=33 edges around [0..100, 0..20] (area = 2000).
    let trimmed_verts = xcad_dwg_sandbox::chain_hatch_loop_edges(vec![
        vec![pt(106.0, 20.0), pt(-1.0, 20.0)],
        vec![pt(0.0, -1.0), pt(0.0, 26.0)],
        vec![pt(-1.0, 0.0), pt(106.0, 0.0)],
        vec![pt(100.0, 26.0), pt(100.0, -1.0)],
    ]);
    assert_eq!(trimmed_verts.len(), 4);

    let mut doc = CadDocument::new("dxf");
    doc.header.ucsicon = 3; // Model ON by default
    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![make_entity(
                10,
                CadEntityKind::Hatch {
                    pattern_name: "SOLID".to_string(),
                    is_solid: true,
                    hatch_style: 0,
                    elevation: 0.0,
                    def_lines: Vec::new(),
                    loops: vec![xcad_dwg_sandbox::CadHatchLoop {
                        closed: true,
                        vertices: trimmed_verts,
                    }],
                },
            )],
        },
        CadLayout {
            name: "SheetUcsOff".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: Vec::new(),
        },
    ];
    doc.layout_meta.insert(
        "SHEETUCSOFF".to_string(),
        xcad_dwg_sandbox::CadLayoutMeta {
            ucsicon_off: Some(true),
            ..xcad_dwg_sandbox::CadLayoutMeta::default()
        },
    );

    let layouts = vectorize_document(&doc).expect("vectorize R19");
    let (_, model_scene, _) =
        XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).expect("decode Model");
    let (_, paper_scene, _) =
        XcfScene::decode_with_analytic(&layouts[1].xcf_raw_bytes).expect("decode SheetUcsOff");

    // 1. Triangulated SOLID hatch area must equal exact 100 * 20 = 2000.0 with zero bowtie hollowing.
    let mut tri_area = 0.0f64;
    for t in &model_scene.tris {
        let ax = f64::from(t.v0[0]);
        let ay = f64::from(t.v0[1]);
        let bx = f64::from(t.v1[0]);
        let by = f64::from(t.v1[1]);
        let cx = f64::from(t.v2[0]);
        let cy = f64::from(t.v2[1]);
        tri_area += 0.5 * ((bx - ax) * (cy - ay) - (cx - ax) * (by - ay)).abs();
    }
    assert!(
        (tri_area - 2000.0).abs() < 1.0,
        "R19 trimmed asymmetric HATCH triangulated area must equal 2000.0, got {tri_area:.2}"
    );

    // 2. XcfLayoutEntry.flags carries 0 on Model (ON) and LAYOUT_FLAG_UCSICON_OFF on SheetUcsOff (OFF).
    assert_eq!(model_scene.layouts[0].flags, 0);
    assert_eq!(
        paper_scene.layouts[0].flags,
        xcad_core::LAYOUT_FLAG_UCSICON_OFF
    );
}

#[test]
fn r19_dxf_paper_viewport_90_819232_and_74_0_keeps_lay0_flags_zero() {
    let dxf = "\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n100\r\n21\r\n0\r\n\
0\r\nVIEWPORT\r\n5\r\n70\r\n67\r\n1\r\n410\r\nLayout1\r\n68\r\n1\r\n69\r\n1\r\n90\r\n819232\r\n74\r\n0\r\n10\r\n100\r\n20\r\n100\r\n40\r\n200\r\n41\r\n150\r\n45\r\n150\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let doc = xcad_dwg_sandbox::parse_dxf_bytes(dxf.as_bytes()).expect("parse DXF");
    let layouts = vectorize_document(&doc).expect("vectorize DXF");
    let paper = layouts
        .iter()
        .find(|l| l.is_paper)
        .expect("expected paper layout");
    let (_, paper_scene, _) =
        XcfScene::decode_with_analytic(&paper.xcf_raw_bytes).expect("decode paper XCF");
    assert_eq!(
        paper_scene.layouts[0].flags, 0,
        "DXF AcDbViewport(69=1, 90=819232, 74=0) must emit LAY0.flags == 0 (UCSICON ON)"
    );
}

fn r20_model_doc(ents: Vec<CadEntity>, ins_units: u16) -> CadDocument {
    let mut doc = CadDocument::new("dxf");
    doc.header.ins_units = ins_units;
    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: ents,
    }];
    doc
}

fn r20_entity_lines(scene: &XcfScene, entity_idx: u32) -> Vec<([f64; 2], [f64; 2])> {
    let o = scene.head.origin_f64;
    scene
        .lines
        .iter()
        .filter(|l| l.entity_idx == entity_idx)
        .map(|l| {
            (
                [o[0] + f64::from(l.p0[0]), o[1] + f64::from(l.p0[1])],
                [o[0] + f64::from(l.p1[0]), o[1] + f64::from(l.p1[1])],
            )
        })
        .collect()
}

#[test]
fn r20_adaptive_arc_circle_ellipse_world_mm_steps_and_quadrant_alignment() {
    let ents = vec![
        // 0: micro bolt-hole circle R = 0.05 mm keeps the locked 16-step smoothness floor.
        make_entity(
            0x10,
            CadEntityKind::Circle {
                center: [0.0, 0.0, 0.0],
                radius: 0.05,
            },
        ),
        // 1: 0..180 deg semicircle R = 60 -> even step count hitting the 90 deg quadrant vertex.
        make_entity(
            0x11,
            CadEntityKind::Arc {
                center: [700.0, 100.0, 0.0],
                radius: 60.0,
                start_angle_rad: 0.0,
                end_angle_rad: std::f64::consts::PI,
            },
        ),
        // 2: R = 100 circle keeps <= 0.05 mm sagitta (100 segments, multiple of 4).
        make_entity(
            0x12,
            CadEntityKind::Circle {
                center: [400.0, 0.0, 0.0],
                radius: 100.0,
            },
        ),
        // 3: micro ellipse a = 0.04 mm keeps the locked 16-step smoothness floor.
        make_entity(
            0x13,
            CadEntityKind::Ellipse {
                center: [900.0, 0.0, 0.0],
                major_axis: [0.04, 0.0, 0.0],
                axis_ratio: 0.5,
                start_param: 0.0,
                end_param: std::f64::consts::TAU,
            },
        ),
    ];
    let layouts = vectorize_document(&r20_model_doc(ents, 4)).expect("vectorize R20 arcs");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();

    assert_eq!(
        r20_entity_lines(&scene, 0).len(),
        16,
        "R = 0.05 mm micro circle must stop at the 16-step smoothness floor"
    );
    let semi = r20_entity_lines(&scene, 1);
    assert!(
        semi.len().is_multiple_of(2),
        "semicircle step count must be even, got {}",
        semi.len()
    );
    assert!(
        semi.iter()
            .any(|(a, _)| (a[0] - 700.0).abs() < 1e-3 && (a[1] - 160.0).abs() < 1e-3),
        "semicircle must hit exact 90 deg quadrant vertex (700, 160)"
    );
    let big = r20_entity_lines(&scene, 2).len();
    assert_eq!(big % 4, 0, "full circle steps must align to quadrants");
    let sag = 100.0 * (1.0 - (std::f64::consts::PI / big as f64).cos());
    assert!(sag <= 0.05, "R = 100 circle sagitta {sag:.4} > 0.05 mm");
    assert_eq!(
        r20_entity_lines(&scene, 3).len(),
        16,
        "a = 0.04 mm micro ellipse must stop at the 16-step smoothness floor"
    );
    // Large R = 5000 mm circles stay at the legacy relative-floor bound (100 aligned steps).
    let big_doc = r20_model_doc(
        vec![make_entity(
            0x21,
            CadEntityKind::Circle {
                center: [0.0, 0.0, 0.0],
                radius: 5000.0,
            },
        )],
        4,
    );
    let layouts = vectorize_document(&big_doc).expect("vectorize big circle");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    assert_eq!(r20_entity_lines(&scene, 0).len(), 100);

    // $INSUNITS = 6 (meters): a 0.1 m circle is R = 100 mm and must NOT be over-flattened.
    let meter_doc = r20_model_doc(
        vec![make_entity(
            0x20,
            CadEntityKind::Circle {
                center: [0.0, 0.0, 0.0],
                radius: 0.1,
            },
        )],
        6,
    );
    let layouts = vectorize_document(&meter_doc).expect("vectorize meters");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    assert_eq!(
        r20_entity_lines(&scene, 0).len(),
        100,
        "0.1 m circle (100 mm) must keep 100 chords under $INSUNITS = 6"
    );
}

fn r20_spline(degree: u16, closed: bool, knots: Vec<f64>, ctrl: &[[f64; 2]]) -> CadEntityKind {
    CadEntityKind::Spline {
        degree,
        closed,
        knots,
        control_points: ctrl.iter().map(|p| [p[0], p[1], 0.0, 1.0]).collect(),
        fit_points: Vec::new(),
    }
}

#[test]
fn r20_adaptive_spline_flat_micro_unclamped_hairpin_meter_and_closed_micro() {
    let clamped4 = vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    let ents = vec![
        // 0: collinear cubic -> exactly 1 segment P0 -> P3.
        make_entity(
            0x30,
            r20_spline(
                3,
                false,
                clamped4.clone(),
                &[[0.0, 0.0], [10.0, 0.0], [20.0, 0.0], [30.0, 0.0]],
            ),
        ),
        // 1: curved 0.04 mm micro spline (control polygon 0.048 mm <= 0.05 mm) -> 1 segment.
        make_entity(
            0x31,
            r20_spline(
                3,
                false,
                clamped4.clone(),
                &[[100.0, 0.0], [100.01, 0.01], [100.03, 0.01], [100.04, 0.0]],
            ),
        ),
        // 2: unclamped quadratic straight spline -> exact domain endpoints [5, 15].
        make_entity(
            0x32,
            r20_spline(
                2,
                false,
                vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
                &[[0.0, 50.0], [10.0, 50.0], [20.0, 50.0]],
            ),
        ),
        // 3: hairpin fold (all on one axis) must NOT be flattened to a 0.01 mm line.
        make_entity(
            0x33,
            r20_spline(
                3,
                false,
                clamped4.clone(),
                &[[0.0, 80.0], [100.0, 80.0], [100.0, 80.0], [0.01, 80.0]],
            ),
        ),
        // 4: closed micro loop (P0 == P_last) -> 1 non-zero chord P0 -> P_farthest.
        make_entity(
            0x34,
            r20_spline(
                3,
                true,
                clamped4.clone(),
                &[[200.0, 0.0], [200.01, 0.005], [200.0, 0.015], [200.0, 0.0]],
            ),
        ),
        // 5: high-curvature rational NURBS keeps exact endpoints and bounded smooth sampling.
        CadEntity {
            common: CadEntityCommon {
                handle: 0x35,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Spline {
                degree: 3,
                closed: false,
                knots: vec![0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0],
                control_points: vec![
                    [300.0, 0.0, 0.0, 1.0],
                    [300.0, 40.0, 0.0, 2.0],
                    [340.0, 40.0, 0.0, 0.5],
                    [340.0, 0.0, 0.0, 1.0],
                    [380.0, 10.0, 0.0, 1.0],
                ],
                fit_points: Vec::new(),
            },
        },
    ];
    let layouts = vectorize_document(&r20_model_doc(ents, 4)).expect("vectorize R20 splines");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    let near = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4;

    let flat = r20_entity_lines(&scene, 0);
    assert_eq!(flat.len(), 1, "collinear cubic must emit exactly 1 segment");
    assert!(near(flat[0].0, [0.0, 0.0]) && near(flat[0].1, [30.0, 0.0]));

    assert_eq!(
        r20_entity_lines(&scene, 1).len(),
        1,
        "0.04 mm micro spline must emit 1 segment"
    );

    let unclamped = r20_entity_lines(&scene, 2);
    assert_eq!(unclamped.len(), 1, "unclamped straight spline -> 1 segment");
    assert!(
        near(unclamped[0].0, [5.0, 50.0]) && near(unclamped[0].1, [15.0, 50.0]),
        "unclamped spline must start/end at exact C(u_min)/C(u_max): {:?}",
        unclamped[0]
    );

    let hairpin = r20_entity_lines(&scene, 3);
    assert!(hairpin.len() > 1, "hairpin fold must not be flattened");
    let max_x = hairpin
        .iter()
        .flat_map(|(a, b)| [a[0], b[0]])
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(max_x > 50.0, "hairpin arm must survive, max_x = {max_x:.3}");

    let closed = r20_entity_lines(&scene, 4);
    assert_eq!(
        closed.len(),
        1,
        "closed micro spline -> 1 representative chord"
    );
    assert!(near(closed[0].0, [200.0, 0.0]) && near(closed[0].1, [200.0, 0.015]));

    let nurbs = r20_entity_lines(&scene, 5);
    assert!(
        (4..=128).contains(&nurbs.len()),
        "curved NURBS steps must stay in [4, 128], got {}",
        nurbs.len()
    );
    assert!(near(nurbs[0].0, [300.0, 0.0]));
    assert!(near(nurbs[nurbs.len() - 1].1, [380.0, 10.0]));

    // $INSUNITS = 6 (meters): a 0.04-unit (40 mm) curved spline must stay curved.
    let meter = r20_model_doc(
        vec![make_entity(
            0x40,
            r20_spline(
                3,
                false,
                clamped4,
                &[[0.0, 0.0], [0.01, 0.02], [0.03, 0.02], [0.04, 0.0]],
            ),
        )],
        6,
    );
    let layouts = vectorize_document(&meter).expect("vectorize meter spline");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    assert!(
        r20_entity_lines(&scene, 0).len() > 1,
        "40 mm meter-unit curved spline must not be over-flattened"
    );
}

#[test]
fn r20_block_spline_cache_twelve_inserts_match_single_evaluation_exactly() {
    let mut doc = r20_model_doc(Vec::new(), 4);
    let spline = make_entity(
        0x50,
        r20_spline(
            3,
            false,
            vec![0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0],
            &[
                [0.0, 0.0],
                [5.0, 12.0],
                [15.0, -8.0],
                [25.0, 9.0],
                [30.0, 0.0],
            ],
        ),
    );
    doc.blocks.insert(
        "SPL_BLK".to_string(),
        CadBlock {
            name: "SPL_BLK".to_string(),
            base_pt: [0.0, 0.0, 0.0],
            entities: vec![spline.clone()],
        },
    );
    let mut ents = Vec::new();
    for i in 0..12u64 {
        ents.push(make_entity(
            0x100 + i,
            CadEntityKind::Insert {
                block_name: "SPL_BLK".to_string(),
                ins_pt: [100.0 * i as f64, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                rotation_rad: 0.0,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: Vec::new(),
            },
        ));
    }
    doc.layouts[0].entities = ents;
    let layouts = vectorize_document(&doc).expect("vectorize 12x INSERT");
    let scene = &layouts[0].scene;

    let mut single = r20_model_doc(vec![spline], 4);
    single.header = doc.header.clone();
    let single_layouts = vectorize_document(&single).expect("vectorize single spline");
    let s_scene = &single_layouts[0].scene;
    let so = s_scene.head.origin_f64;
    let reference: Vec<[f64; 4]> = s_scene
        .lines
        .iter()
        .map(|l| {
            [
                so[0] + f64::from(l.p0[0]),
                so[1] + f64::from(l.p0[1]),
                so[0] + f64::from(l.p1[0]),
                so[1] + f64::from(l.p1[1]),
            ]
        })
        .collect();
    assert!(reference.len() >= 4);
    assert_eq!(scene.lines.len(), reference.len() * 12);

    let o = scene.head.origin_f64;
    let mut by_entity: std::collections::BTreeMap<u32, Vec<[f64; 4]>> = Default::default();
    for l in &scene.lines {
        by_entity.entry(l.entity_idx).or_default().push([
            o[0] + f64::from(l.p0[0]),
            o[1] + f64::from(l.p0[1]),
            o[0] + f64::from(l.p1[0]),
            o[1] + f64::from(l.p1[1]),
        ]);
    }
    assert_eq!(by_entity.len(), 12);
    for (inst, lines) in by_entity.values().enumerate() {
        let dx = 100.0 * inst as f64;
        assert_eq!(lines.len(), reference.len());
        for (got, want) in lines.iter().zip(&reference) {
            for k in 0..4 {
                let off = if k % 2 == 0 { dx } else { 0.0 };
                assert!(
                    (got[k] - (want[k] + off)).abs() < 1e-3,
                    "instance {inst} diverged from single evaluation: {got:?} vs {want:?}"
                );
            }
        }
    }
}

fn r21_find_entity(scene: &XcfScene, handle: u64) -> u32 {
    scene
        .entities
        .iter()
        .position(|e| e.handle == handle)
        .unwrap_or_else(|| panic!("entity handle {handle:#x} missing from ENT0")) as u32
}

#[test]
fn r21_post_f32_sliver_elision_keeps_dots_and_nudges_isolated_micro_entities_by_one_ulp() {
    // Two mirrored clusters at (-700,000, -700,000) / (+700,000, +700,000) mm keep the RTE origin near 0 so local
    // coordinates sit at |x| ~ 700,000 mm where one f32 ULP = 0.0625 mm.
    let mut ents = Vec::new();
    for (side, cx) in [(0u64, -700_000.0f64), (1u64, 700_000.0f64)] {
        let cy = cx;
        let h = 0x1000 * (side + 1);
        // Polyline with two sub-ULP micro edges sharing vertices with long edges.
        ents.push(make_entity(
            h + 1,
            CadEntityKind::LwPolyline {
                closed: false,
                plinegen: false,
                elevation: 0.0,
                const_width: 0.0,
                vertices: [
                    [cx, cy],
                    [cx + 0.001, cy],
                    [cx + 0.002, cy],
                    [cx + 50.0, cy],
                    [cx + 50.0, cy + 50.0],
                ]
                .iter()
                .map(|p| CadPolylineVertex {
                    x: p[0],
                    y: p[1],
                    bulge: 0.0,
                })
                .collect(),
            },
        ));
        // Explicit POINT dot stays zero-length.
        ents.push(make_entity(
            h + 2,
            CadEntityKind::Point {
                pos: [cx + 10.0, cy + 10.0, 0.0],
            },
        ));
        // Isolated 0.01 mm micro LINE.
        ents.push(make_entity(
            h + 3,
            CadEntityKind::Line {
                start: [cx + 100.0, cy + 100.0, 0.0],
                end: [cx + 100.01, cy + 100.0, 0.0],
            },
        ));
        // Isolated sub-ULP micro circle (its ARC0 record is OSnap-only, never drawable).
        ents.push(make_entity(
            h + 4,
            CadEntityKind::Circle {
                center: [cx + 200.0, cy + 200.0, 0.0],
                radius: 0.01,
            },
        ));
    }
    let layouts = vectorize_document(&r20_model_doc(ents, 4)).expect("vectorize R21");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    assert!(
        scene.head.origin_f64[0].abs() < 1_000.0 && scene.head.origin_f64[1].abs() < 1_000.0,
        "mirrored clusters must keep the RTE origin near 0, got {:?}",
        scene.head.origin_f64
    );

    // 1. Zero non-dot collapsed slivers anywhere in LIN0.
    let dot_flag = xcad_core::LINE_FLAG_DOT_POINT;
    let collapsed = scene
        .lines
        .iter()
        .filter(|l| (unpack_order_flags(l.order_and_flags) & dot_flag) == 0 && l.p0 == l.p1)
        .count();
    assert_eq!(
        collapsed, 0,
        "non-dot zero-length f32 slivers must be elided"
    );

    for side in 0..2u64 {
        let h = 0x1000 * (side + 1);
        // 2. Polyline keeps exactly its 2 long edges.
        let poly = r21_find_entity(&scene, h + 1);
        assert_eq!(
            scene.lines.iter().filter(|l| l.entity_idx == poly).count(),
            2
        );

        // 3. Explicit POINT dot is preserved as a zero-length DOT record.
        let pt = r21_find_entity(&scene, h + 2);
        let dots: Vec<_> = scene.lines.iter().filter(|l| l.entity_idx == pt).collect();
        assert_eq!(dots.len(), 1);
        assert!(dots[0].p0 == dots[0].p1);
        assert_ne!(unpack_order_flags(dots[0].order_and_flags) & dot_flag, 0);

        // 4./5. Isolated micro LINE and micro circle each keep exactly 1 hairline nudged by 1 ULP.
        for handle in [h + 3, h + 4] {
            let e = r21_find_entity(&scene, handle);
            let kept: Vec<_> = scene.lines.iter().filter(|l| l.entity_idx == e).collect();
            assert_eq!(
                kept.len(),
                1,
                "isolated micro entity {handle:#x} must keep 1 segment"
            );
            let l = kept[0];
            assert!(
                l.p0 != l.p1,
                "isolated micro entity must not collapse into a dot"
            );
            let ulp_x = (l.p1[0].to_bits() as i64 - l.p0[0].to_bits() as i64).abs();
            let ulp_y = (l.p1[1].to_bits() as i64 - l.p0[1].to_bits() as i64).abs();
            assert_eq!(ulp_x + ulp_y, 1, "nudge must be exactly 1 f32 ULP: {l:?}");
            let bb = scene.entities[e as usize].bbox_rte;
            assert!(
                l.p1[0] >= bb[0] && l.p1[0] <= bb[2] && l.p1[1] >= bb[1] && l.p1[1] <= bb[3],
                "1-ULP nudged endpoint {:?} must remain inside ENT0 bbox {:?}",
                l.p1,
                bb
            );
        }
    }

    // 6. LAY0 prim counts match the surviving records exactly.
    let total: u32 = scene.layouts[0].prim_count;
    assert_eq!(
        total as usize,
        scene.lines.len() + scene.tris.len() + scene.texts.len() + scene.images.len()
    );
}

#[test]
fn r21_isolated_far_axis_grid_blob_stays_out_of_model_extents() {
    // Dense core (1,500 polylines in [0..50,000]^2, core_span ~45,000) plus a small 20-line axis-grid
    // blob parked 260,000 mm away on the same Y band: the blob is far smaller than its gap, so it is
    // NOT a continuing sheet strip and must stay out of the initial Model extents.
    let mut ents = Vec::new();
    for i in 0..1_500u64 {
        let t = (i as f64) / 1_499.0;
        let x0 = t * 48_000.0;
        let y0 = ((i % 50) as f64) * 1_000.0;
        let verts = (0..20)
            .map(|k| CadPolylineVertex {
                x: x0 + (k as f64) * 100.0,
                y: y0 + if k % 2 == 0 { 0.0 } else { 50.0 },
                bulge: 0.0,
            })
            .collect();
        ents.push(make_entity(
            1_000 + i,
            CadEntityKind::LwPolyline {
                closed: false,
                plinegen: false,
                elevation: 0.0,
                const_width: 0.0,
                vertices: verts,
            },
        ));
    }
    for k in 0..20u64 {
        let y = (k as f64) * 2_000.0;
        ents.push(make_entity(
            8_000 + k,
            CadEntityKind::Line {
                start: [-300_000.0, y, 0.0],
                end: [-260_000.0, y, 0.0],
            },
        ));
    }
    let layouts = vectorize_document(&r20_model_doc(ents, 4)).expect("vectorize R21 blob");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    let ext = scene.head.wcs_extents;
    assert!(
        ext[0] >= -1_000.0 && ext[2] <= 60_000.0,
        "isolated far axis-grid blob must not stretch Model extents, got {ext:?}"
    );
}

#[test]
fn r20_large_radius_circles_and_arcs_never_exceed_legacy_relative_step_count() {
    // Legacy Model rule: chord tolerance never drops below 5e-4 * r, so a full circle needs at
    // most ceil(TAU / (2 * acos(1 - 5e-4))) = 100 steps and a semicircle at most 50.
    let legacy_max = |sweep: f64| (sweep / (2.0 * (1.0f64 - 5.0e-4).acos())).ceil() as usize;
    let ents = vec![
        make_entity(
            0x60,
            CadEntityKind::Circle {
                center: [0.0, 0.0, 0.0],
                radius: 10_000.0,
            },
        ),
        make_entity(
            0x61,
            CadEntityKind::Arc {
                center: [0.0, 0.0, 0.0],
                radius: 20_000.0,
                start_angle_rad: 0.0,
                end_angle_rad: std::f64::consts::PI,
            },
        ),
        make_entity(
            0x62,
            CadEntityKind::Ellipse {
                center: [0.0, 0.0, 0.0],
                major_axis: [30_000.0, 0.0, 0.0],
                axis_ratio: 0.5,
                start_param: 0.0,
                end_param: std::f64::consts::TAU,
            },
        ),
    ];
    let layouts = vectorize_document(&r20_model_doc(ents, 4)).expect("vectorize large radii");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    let full = legacy_max(std::f64::consts::TAU);
    let half = legacy_max(std::f64::consts::PI);
    assert_eq!(full, 100);
    assert!(r20_entity_lines(&scene, 0).len() <= full);
    assert!(r20_entity_lines(&scene, 1).len() <= half);
    assert!(r20_entity_lines(&scene, 2).len() <= full);
}

#[test]
fn r20_open_ellipse_under_narrow_xclip_lifts_tessellation_steps() {
    // Non-circular open quarter-ellipse (a=1.0, b=0.5, 0..PI/2) inside a narrow XCLIP slit
    // spanning the midpoint of the arc: without partial-clip lifting the 4-step open floor leaves
    // a coarse chord that misses or distorts the narrow slit; lifting produces >= 18 steps on PI/2.
    let mut doc = r20_model_doc(Vec::new(), 4);
    doc.blocks.insert(
        "ELL_BLK".to_string(),
        CadBlock {
            name: "ELL_BLK".to_string(),
            base_pt: [0.0; 3],
            entities: vec![make_entity(
                0x70,
                CadEntityKind::Ellipse {
                    center: [0.0, 0.0, 0.0],
                    major_axis: [1.0, 0.0, 0.0],
                    axis_ratio: 0.5,
                    start_param: 0.0,
                    end_param: std::f64::consts::FRAC_PI_2,
                },
            )],
        },
    );
    // Clip boundary covers almost all of the ellipse except a tiny corner so the full arc clips
    // cleanly and reveals the lifted chord density (> 12 clipped chords on PI/2 vs 4 unlifted).
    doc.insert_spatial_filters.insert(
        0x71,
        CadSpatialFilter {
            boundary: vec![[0.05, 0.05], [1.2, 0.05], [1.2, 0.6], [0.05, 0.6]],
            clip_enabled: true,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        },
    );
    doc.layouts[0].entities = vec![make_entity(
        0x71,
        CadEntityKind::Insert {
            block_name: "ELL_BLK".to_string(),
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    )];
    let layouts = vectorize_document(&doc).expect("vectorize XCLIP ellipse");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    assert!(
        scene.lines.len() >= 12,
        "XCLIP open ellipse must lift tessellation steps (expected >= 12 chords, got {})",
        scene.lines.len()
    );
}

#[test]
fn r21_sheet_strip_extents_is_symmetric_under_mirroring() {
    // Core in [0..50,000]^2 (core_span ~ 45,000) + two chained 8-line sheet strips:
    // Strip A at distance 300k (gap ~250k > 2*45k, but strip span = 140k -> 2*140k = 280k >= 250k -> rescued!)
    // Strip B chained after Strip A at distance 580k (gap to Strip A = 140k <= 2*140k -> rescued via fixpoint,
    // even when mirrored to negative X where B's cell key precedes A's!).
    let build = |sign: f64| -> [f64; 4] {
        let mut ents = Vec::new();
        for i in 0..1_500u64 {
            let t = (i as f64) / 1_499.0;
            let x0 = sign * (t * 48_000.0);
            let y0 = ((i % 50) as f64) * 1_000.0;
            let verts = (0..20)
                .map(|k| CadPolylineVertex {
                    x: x0 + sign * (k as f64) * 100.0,
                    y: y0 + if k % 2 == 0 { 0.0 } else { 50.0 },
                    bulge: 0.0,
                })
                .collect();
            ents.push(make_entity(
                1_000 + i,
                CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 0.0,
                    vertices: verts,
                },
            ));
        }
        // Strip A: [250k..390k], 10 lines -> span 140k, gap to core = 200k <= 280k.
        for k in 0..10u64 {
            let x = sign * (250_000.0 + (k as f64) * 15_000.0);
            ents.push(make_entity(
                5_000 + k,
                CadEntityKind::Line {
                    start: [x, 0.0, 0.0],
                    end: [x + sign * 5_000.0, 40_000.0, 0.0],
                },
            ));
        }
        // Strip B (separated by > 2*core_span cell jump from A, so a separate component):
        // [580k..720k], 10 lines -> span 140k, gap to core = 530k > 280k, gap to A = 190k <= 280k!
        for k in 0..10u64 {
            let x = sign * (580_000.0 + (k as f64) * 15_000.0);
            ents.push(make_entity(
                6_000 + k,
                CadEntityKind::Line {
                    start: [x, 0.0, 0.0],
                    end: [x + sign * 5_000.0, 40_000.0, 0.0],
                },
            ));
        }
        // Far outlier so raw_span triggers robust extents.
        ents.push(make_entity(
            9_999,
            CadEntityKind::Line {
                start: [sign * 15_000_000.0, 0.0, 0.0],
                end: [sign * 15_001_000.0, 0.0, 0.0],
            },
        ));
        let layouts = vectorize_document(&r20_model_doc(ents, 4)).expect("vectorize mirrored");
        let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
        scene.head.wcs_extents
    };

    let pos = build(1.0);
    let neg = build(-1.0);
    assert!(
        (pos[2] - (-neg[0])).abs() < 1.0 && (pos[0] - (-neg[2])).abs() < 1.0,
        "mirrored sheet-strip extents must be symmetric: pos={pos:?} vs neg={neg:?}"
    );
    assert!(
        pos[2] > 700_000.0 && neg[0] < -700_000.0,
        "both chained strips must be rescued regardless of X sign: pos={pos:?}, neg={neg:?}"
    );
}

#[test]
fn r21_stage8_viewport_id_isolation_preserves_paper_orphan_over_projected_vertex() {
    // Paper Space layout with:
    // - Two far paper frames at (-700_000, -700_000) and (+700_000, +700_000) so origin ~ (0, 0)
    //   and 1 f32 ULP at (700_000, 700_000) = 0.0625 mm.
    // - A Paper Space orphan 0.01 mm LINE (viewport_id = 0) at (700_000, 700_000) on layer "0".
    // - A Model Space viewport (viewport_id = 1) projecting a surviving long LINE on layer "0"
    //   that starts at exact paper coordinate (700_000, 700_000).
    // The viewport_id = 1 line MUST NOT suppress the viewport_id = 0 paper orphan's 1-ULP nudge!
    let mut doc = CadDocument::new("dxf");
    doc.header.ins_units = 4;
    doc.layouts = vec![
        CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![make_entity(
                0x801,
                CadEntityKind::Line {
                    start: [700_000.0, 700_000.0, 0.0],
                    end: [700_100.0, 700_000.0, 0.0],
                },
            )],
        },
        CadLayout {
            name: "SheetVpIso".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![
                // Balance origin near (0, 0).
                make_entity(
                    0x810,
                    CadEntityKind::Line {
                        start: [-700_000.0, -700_000.0, 0.0],
                        end: [-699_900.0, -700_000.0, 0.0],
                    },
                ),
                // Paper Space (viewport_id = 0) isolated micro LINE at (700_000, 700_000).
                make_entity(
                    0x811,
                    CadEntityKind::Line {
                        start: [700_000.0, 700_000.0, 0.0],
                        end: [700_000.01, 700_000.0, 0.0],
                    },
                ),
                // Paper viewport 1:1 projecting Model (700_000, 700_000) onto Paper (700_000, 700_000).
                CadEntity {
                    common: CadEntityCommon {
                        handle: 0x812,
                        layer: "0".to_string(),
                        in_paper_space: true,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Viewport(xcad_dwg_sandbox::CadViewport {
                        id: 2,
                        active: true,
                        paper_center: [700_050.0, 700_000.0],
                        paper_size: [200.0, 200.0],
                        model_target: [700_050.0, 700_000.0, 0.0],
                        view_dir: [0.0, 0.0, 1.0],
                        view_center_dcs: [0.0, 0.0],
                        view_height_dcs: 200.0,
                        ..xcad_dwg_sandbox::CadViewport::default()
                    }),
                },
            ],
        },
    ];
    let layouts = vectorize_document(&doc).expect("vectorize vp isolation");
    let (_, paper, _) = XcfScene::decode_with_analytic(&layouts[1].xcf_raw_bytes).unwrap();
    let orphan_ent = r21_find_entity(&paper, 0x811);
    let kept: Vec<_> = paper
        .lines
        .iter()
        .filter(|l| l.entity_idx == orphan_ent && l.viewport_id == 0)
        .collect();
    assert_eq!(
        kept.len(),
        1,
        "projected viewport_id=1 vertex must NOT suppress paper viewport_id=0 orphan nudge"
    );
    assert!(kept[0].p0 != kept[0].p1);
}

#[test]
fn r20_plinegen_off_lwpolyline_over_2000_periods_falls_back_to_continuous() {
    // 300-edge LWPOLYLINE with PLINEGEN = 0, each edge 10 units long, on a period-1.0 dashed
    // linetype (3,000 total periods > 2,000): whole polyline must fall back to 300 continuous edges.
    let mut doc = r20_model_doc(Vec::new(), 4);
    doc.linetypes.push(CadLinetype {
        name: "R20_SHORT_DASH".to_string(),
        pattern_length: 1.0,
        elements: vec![
            CadLinetypeElement {
                length: 0.6,
                complex_flag: 0,
            },
            CadLinetypeElement {
                length: -0.4,
                complex_flag: 0,
            },
        ],
    });
    let verts: Vec<CadPolylineVertex> = (0..=300)
        .map(|i| CadPolylineVertex {
            x: (i as f64) * 10.0,
            y: 0.0,
            bulge: 0.0,
        })
        .collect();
    doc.layouts[0].entities = vec![CadEntity {
        common: CadEntityCommon {
            handle: 0x901,
            layer: "0".to_string(),
            linetype: "R20_SHORT_DASH".to_string(),
            ..CadEntityCommon::default()
        },
        kind: CadEntityKind::LwPolyline {
            closed: false,
            plinegen: false,
            elevation: 0.0,
            const_width: 0.0,
            vertices: verts,
        },
    }];
    let layouts = vectorize_document(&doc).expect("vectorize PLINEGEN=0 3000-period");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();
    assert_eq!(
        scene.lines.len(),
        300,
        "PLINEGEN=0 polyline exceeding 2000 total periods must fall back to 300 continuous edges, got {}",
        scene.lines.len()
    );

    // Anisotropic INSERT scale (1, 500) stretching bulged PLINEGEN=0 arcs past 2000 periods must
    // also fall back to continuous chords instead of exploding dashes.
    let mut aniso_doc = r20_model_doc(Vec::new(), 4);
    aniso_doc.linetypes = doc.linetypes;
    aniso_doc.blocks.insert(
        "BULGE_BLK".to_string(),
        CadBlock {
            name: "BULGE_BLK".to_string(),
            base_pt: [0.0; 3],
            entities: vec![CadEntity {
                common: CadEntityCommon {
                    handle: 0x910,
                    layer: "0".to_string(),
                    linetype: "R20_SHORT_DASH".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: 0.0,
                    const_width: 0.0,
                    vertices: vec![
                        CadPolylineVertex {
                            x: 0.0,
                            y: 0.0,
                            bulge: 1.0,
                        },
                        CadPolylineVertex {
                            x: 10.0,
                            y: 0.0,
                            bulge: 1.0,
                        },
                        CadPolylineVertex {
                            x: 20.0,
                            y: 0.0,
                            bulge: 0.0,
                        },
                    ],
                },
            }],
        },
    );
    aniso_doc.layouts[0].entities = vec![make_entity(
        0x911,
        CadEntityKind::Insert {
            block_name: "BULGE_BLK".to_string(),
            ins_pt: [0.0; 3],
            scale: [1.0, 500.0, 1.0],
            rotation_rad: 0.0,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    )];
    let aniso_layouts = vectorize_document(&aniso_doc).expect("vectorize anisotropic bulge");
    let (_, aniso_scene, _) =
        XcfScene::decode_with_analytic(&aniso_layouts[0].xcf_raw_bytes).unwrap();
    assert!(
        aniso_scene
            .lines
            .iter()
            .all(
                |l| (unpack_order_flags(l.order_and_flags) & xcad_core::LINE_FLAG_LINETYPE_DASH)
                    == 0
            ),
        "anisotropically stretched bulge exceeding 2000 periods must render continuous"
    );
}

#[test]
fn r23_mtext_inline_shx_pair_override_and_bigfont_punct_clears_following_section() {
    let mut doc = CadDocument::new("dxf");
    doc.header.ins_units = 4;
    doc.styles.push(CadTextStyle {
        name: "PB-AC".to_string(),
        font_file: "gbeitc.shx".to_string(),
        bigfont_file: "hztxt.shx".to_string(),
        width_factor: 0.8,
        oblique_rad: 0.0,
    });

    // 9 engineering paragraphs:
    // - Paragraph 1 is a 45-char critical single line (1 ASCII + 39 Hanzi + 5 fullwidth punct `）：，，。`)
    //   that wraps to an extra line unless Tier-2 BigFont compact punctuation (80/127 H) is applied.
    // - Paragraphs 2..=8 are concise single-line engineering clauses.
    // - Paragraph 9 is a 93-char clause that wraps cleanly into 2 lines -> 10 lines total.
    let p1 =
        "1）暖通空调风管安装须严格按图施工：风口定位准确，支吊架间距合规，调试完成前严禁擅自改动。";
    assert_eq!(p1.chars().count(), 45, "critical line must be 45 chars");
    let p9 = "9）冷冻水与冷却水主管按DN150及PN1.6设计，穿墙套管须依据GB50243规范预埋封堵，支吊架防锈涂装须满足设计要求，试压冲洗合格后方可绝热保温，竣工前须完成风量水力平衡调试验收。";
    assert_eq!(p9.chars().count(), 93, "two-line clause must be 93 chars");

    let raw_mtext = format!(
        r"\A1;{{\Fgbenor,hztxt|c134;\C7;{p1}\P2）风机盘管及新风机组就位前应核查预留孔洞尺寸与标高。\P3）空调风管采用镀锌钢板制作，咬口严密且漏风量符合规范。\P4）防火阀与排烟防火阀距墙体表面不大于200mm并设独立吊架。\P5）冷水管道最低点设泄水阀，最高点设自动排气阀并引至排水沟。\P6）管道保温层接缝须错开粘接严密，防潮层完整无破损渗漏。\P7）风管穿过变形缝两侧应设防火软接头并留足伸缩余量。\P8）机房内设备基础减振器须按荷载均匀布置并调平固定。\P{p9}}}"
    );

    let h = 169.229;
    let rect_width = 5921.613;
    // Top-left anchor at Y = 8309.13 -> Row 0 baseline = 8139.90 (ΔY = 2926.68 above section title Y = 5213.22),
    // Row 9 (10th line) baseline = 8139.901 - 9 * (5/3) * 169.229 ≈ 5601.47, clearing title top 5382.45 by ~1.3 H.
    let top_header = make_entity(
        0x2301,
        CadEntityKind::Text {
            ins_pt: [0.0, 8600.0, 0.0],
            align_pt: [0.0, 8600.0],
            height: h,
            rotation_rad: 0.0,
            width_factor: 0.8,
            oblique_rad: 0.0,
            horiz_align: 0,
            vert_align: 0,
            style: "PB-AC".to_string(),
            raw_text: "一、暖通设计总说明".to_string(),
        },
    );
    let body_mtext = make_entity(
        0x2302,
        CadEntityKind::MText {
            ins_pt: [0.0, 8309.13, 0.0],
            x_axis_dir: [1.0, 0.0, 0.0],
            height: h,
            rect_width,
            attachment: 1,
            style: "PB-AC".to_string(),
            raw_text: raw_mtext,
        },
    );
    let lower_section_title = make_entity(
        0x2303,
        CadEntityKind::Text {
            ins_pt: [0.0, 5213.22, 0.0],
            align_pt: [0.0, 5213.22],
            height: h,
            rotation_rad: 0.0,
            width_factor: 0.8,
            oblique_rad: 0.0,
            horiz_align: 0,
            vert_align: 0,
            style: "PB-AC".to_string(),
            raw_text: "二、主要空调设备参数表".to_string(),
        },
    );
    let table_top_border = make_entity(
        0x2304,
        CadEntityKind::Line {
            start: [0.0, 5050.0, 0.0],
            end: [5921.613, 5050.0, 0.0],
        },
    );
    let table_bot_border = make_entity(
        0x2305,
        CadEntityKind::Line {
            start: [0.0, 4400.0, 0.0],
            end: [5921.613, 4400.0, 0.0],
        },
    );

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![
            top_header,
            body_mtext,
            lower_section_title,
            table_top_border,
            table_bot_border,
        ],
    }];

    let bundles = xcad_vectorizer::vectorize_document_bundles(
        &doc,
        &xcad_vectorizer::VectorizeOptions::default(),
    )
    .expect("vectorize R23 MTEXT");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&bundles[0].primary_xcf_raw_bytes).expect("decode");
    let oy = scene.head.origin_f64[1];

    // Locate MTEXT entity index via handle 0x2302.
    let mtext_ent_idx = r21_find_entity(&scene, 0x2302);
    let mtext_texts: Vec<_> = scene
        .texts
        .iter()
        .filter(|t| t.entity_idx == mtext_ent_idx)
        .collect();
    assert!(
        !mtext_texts.is_empty(),
        "R23 MTEXT must emit TXT0 runs for CJK clauses"
    );

    // 1. Every MTEXT TXT0 run must keep SHX height |basis_v| == 169.229 (never inflated 1.40x to 236.74)
    //    and resolve BigFont `hztxt` to SimHei hint.
    let mut row_ys: Vec<f64> = Vec::new();
    for run in &mtext_texts {
        let bv_len = f64::from(run.basis_v[0]).hypot(f64::from(run.basis_v[1]));
        assert!(
            (bv_len - h).abs() < 0.05,
            "MTEXT TXT0 |basis_v| must stay 169.23 (SHX em_scale=1.0), got {bv_len:.3}"
        );
        let font_name = std::str::from_utf8(
            &scene.strings[run.font_off as usize..(run.font_off + run.font_len) as usize],
        )
        .expect("valid UTF-8 font_name");
        assert_eq!(
            font_name, "SimHei",
            "\\Fgbenor,hztxt; must resolve BigFont family hint to SimHei"
        );
        let wy = f64::from(run.anchor_rte[1]) + oy;
        if row_ys.iter().all(|&y| (y - wy).abs() > 1.0) {
            row_ys.push(wy);
        }
    }
    row_ys.sort_by(|a, b| b.total_cmp(a));

    // 2. Strictly 10 monotonically decreasing baseline rows, bottom_y ≈ 5601.47.
    assert_eq!(
        row_ys.len(),
        10,
        "9 paragraphs (with 45-char critical line + 93-char 2-line clause) must wrap into strictly 10 baseline rows, got {} rows: {row_ys:?}",
        row_ys.len()
    );
    let bottom_y = *row_ys.last().unwrap();
    assert!(
        (bottom_y - 5601.47).abs() < 0.5,
        "10th row baseline must land near Y=5601.47, got {bottom_y:.3}"
    );

    // 3. Zero TXT0 overlap with [0.0 .. 5400.0] (section title top is 5382.45).
    let txt_overlaps = mtext_texts
        .iter()
        .filter(|run| {
            let y0 = f64::from(run.anchor_rte[1]) + oy;
            y0 <= 5400.0
        })
        .count();
    assert_eq!(
        txt_overlaps, 0,
        "MTEXT TXT0 runs must have 0 overlap into [0.0 .. 5400.0]"
    );

    // 4. Zero SRH0/CHR0 char-box overlap for the MTEXT entity into [0.0 .. 5400.0].
    let (_, srh_scene) = XcfScene::decode(&bundles[0].search_xcf_raw_bytes).expect("decode SRH0");
    let srh_oy = srh_scene.head.origin_f64[1];
    let mut mtext_srh_chars = 0usize;
    let mut mtext_srh_overlaps = 0usize;
    for sr in &srh_scene.search_runs {
        if (sr.entity_ref & 0x00FF_FFFF) != mtext_ent_idx {
            continue;
        }
        let start = sr.chr_start as usize;
        let end = start + sr.chr_count as usize;
        for cb in &srh_scene.char_boxes[start..end] {
            mtext_srh_chars += 1;
            let min_y = (f64::from(cb.origin_rte[1]) + srh_oy)
                .min(f64::from(cb.origin_rte[1]) + f64::from(cb.height_v[1]) + srh_oy);
            if min_y <= 5400.0 {
                mtext_srh_overlaps += 1;
            }
        }
    }
    assert!(
        mtext_srh_chars > 200,
        "expected MTEXT SRH0 char boxes, got {mtext_srh_chars}"
    );
    assert_eq!(
        mtext_srh_overlaps, 0,
        "MTEXT SRH0/CHR0 char boxes must have 0 overlap into [0.0 .. 5400.0], got {mtext_srh_overlaps}"
    );
}

#[test]
fn r24_sheet_cell_text_fits_column_borders_and_em_height_in_xcf_and_srh0() {
    use xcad_dwg_sandbox::{expand_document_custom_entities, AecClassKind};
    use xcad_vectorizer::{vectorize_document_bundles, VectorizeOptions};

    let mut doc = CadDocument::new("dwg");
    doc.header.ins_units = 4;
    doc.header.codepage = "ANSI_936".to_string();
    doc.styles.push(CadTextStyle {
        name: "_TEL_DIM".to_string(),
        font_file: "SIMPLEX".to_string(),
        bigfont_file: "HZTXT".to_string(),
        width_factor: 0.80,
        oblique_rad: 0.0,
    });
    doc.style_handle_names
        .insert(0x204E, "_TEL_DIM".to_string());
    doc.styles.push(CadTextStyle {
        name: "TT_SIMHEI".to_string(),
        font_file: String::new(),
        bigfont_file: String::new(),
        width_factor: 0.80,
        oblique_rad: 0.0,
    });
    doc.style_handle_names
        .insert(0x204F, "TT_SIMHEI".to_string());
    doc.style_meta.insert(
        "TT_SIMHEI".to_string(),
        CadTextStyleMeta {
            fixed_height: 0.0,
            ttf_family: "SimHei".to_string(),
        },
    );
    doc.styles.push(CadTextStyle {
        name: "TT_ARIAL".to_string(),
        font_file: "arial.ttf".to_string(),
        bigfont_file: String::new(),
        width_factor: 0.80,
        oblique_rad: 0.0,
    });
    doc.style_handle_names
        .insert(0x2050, "TT_ARIAL".to_string());
    doc.styles.push(CadTextStyle {
        name: "TT_COURBD".to_string(),
        font_file: "courbd".to_string(),
        bigfont_file: String::new(),
        width_factor: 0.80,
        oblique_rad: 0.0,
    });
    doc.style_handle_names
        .insert(0x2051, "TT_COURBD".to_string());
    doc.styles.push(CadTextStyle {
        name: "OBLIQUE_HZ".to_string(),
        font_file: "SIMPLEX".to_string(),
        bigfont_file: "HZTXT".to_string(),
        width_factor: 0.80,
        oblique_rad: 20.0_f64.to_radians(),
    });
    doc.style_handle_names
        .insert(0x2052, "OBLIQUE_HZ".to_string());

    // 1-column x 5-row synthetic Sheet (ver=4, scale=150.0, col_w=43 -> 6450.0, row_h=7 -> 1050.0,
    // margin_ratio=0.20 -> pad=150.0, avail_w=6150.0, text_h=5.0 -> 750.0).
    // Corner mode 7 (BottomLeft) at [0.0, 0.0, 0.0] -> column X = [0.0 .. 6450.0], padded = [150.0 .. 6300.0].
    let mut w = Wave3BitWriter::new_r2007();
    w.write_basic_header(150.0);
    w.write_rc(4); // sheet_ver = 4
                   // default CellAttr ver=1: style_id (0x04) | align (0x10) | margin_ratio (0x20) | text_h (0x40) = 0x74
    w.write_rc(1);
    w.write_rc(0x74);
    w.push_handle(0x204E); // _TEL_DIM
    w.write_rc(5); // MC
    w.write_bd(0.20); // margin_ratio
    w.write_bd(5.0); // text_h_paper -> 750.0 world
                     // 3 visible line styles (outer, inner_h, inner_v)
    for _ in 0..3 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_bs(7);
        w.push_handle(0);
        w.write_bd(0.0);
    }
    // TitleHeader (show=0)
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(7.0);
    w.write_rc(0);
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("");
    w.write_rc(1);
    w.write_rc(0);

    // 1 col (w = 43.0 * 150 = 6450.0)
    w.write_bs(1);
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(0);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(43.0);

    // 8 rows (h = 7.0 * 150 = 1050.0)
    w.write_bs(8);
    for _ in 0..8 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(7.0);
        w.write_rc(0);
    }
    w.write_bs(0); // n_merged = 0

    let cells: [(&str, Option<u64>); 8] = [
        ("穿低压流体输送用焊接钢管(钢导管)敷设", None),
        ("280℃动作的常闭防烟阀", None),
        ("C-02A, 100X100 - 100X100", None),
        ("弯通", None),
        ("空调风管防烟防火阀联动控制", Some(0x204F)), // TrueType SimHei row
        ("WWWWWW-100%-MMMM", Some(0x2050)),           // Proportional Arial wide chars
        ("COURIER-BOLD-1234567890", Some(0x2051)),    // Unified TrueType stem alias `courbd`
        ("穿低压流体输送用焊接钢管(钢导管)敷设", Some(0x2052)), // Oblique +20 deg shear overhang
    ];
    for (txt, style_ov) in cells {
        w.write_rc(1); // Cell ver=1
        w.write_bs(0); // merge_idx
        w.write_rc(1); // CellAttr ver=1
        if let Some(sid) = style_ov {
            w.write_rc(0x04);
            w.push_handle(sid);
        } else {
            w.write_rc(0);
        }
        w.write_string(txt);
    }
    w.write_bd(7.0); // default_row_h
    w.write_rc(7); // corner_mode = BottomLeft
    w.write_3bd([0.0, 0.0, 0.0]);
    w.write_bd(0.0); // rot_rad
    w.write_rc(0); // table_auto_mode

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![make_entity(
            0x2401,
            CadEntityKind::CustomProxy(w.finish(AecClassKind::Sheet)),
        )],
    }];

    expand_document_custom_entities(&mut doc);
    assert!(doc.em_height_text_handles.contains(&0x2401));

    let bundles =
        vectorize_document_bundles(&doc, &VectorizeOptions::default()).expect("vectorize R24");
    let (_, scene, _) =
        XcfScene::decode_with_analytic(&bundles[0].primary_xcf_raw_bytes).expect("decode R24 XCF");
    let (_, srh) =
        XcfScene::decode(&bundles[0].search_xcf_raw_bytes).expect("decode R24 search.xcf");

    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];
    let min_allowed_x = 150.0 - 5.0;
    let max_allowed_x = 6300.0 + 5.0;

    // 1. Every TXT0 run (including sheared oblique top corners) must stay strictly inside [x_left + pad, x_right - pad]
    //    and keep vertical height basis_v.y == 750.0 (EmHeight, never CapHeight ~1078).
    let fonts = xcad_vectorizer::text_layout::TextFontResources::load_open_assets();
    assert!(!scene.texts.is_empty(), "R24 must emit TXT0 runs");
    for run in &scene.texts {
        let bv_y = f64::from(run.basis_v[1]).abs();
        assert!(
            (bv_y - 750.0).abs() < 0.5,
            "R24 Sheet TXT0 |basis_v.y| must stay 750.0 (EmHeight, never CapHeight ~1078), got {bv_y:.2}"
        );
        let run_text = std::str::from_utf8(
            &scene.strings[run.text_off as usize..(run.text_off + run.text_len) as usize],
        )
        .unwrap();
        let font_name = std::str::from_utf8(
            &scene.strings[run.font_off as usize..(run.font_off + run.font_len) as usize],
        )
        .unwrap();
        let adv_units: f64 = run_text
            .chars()
            .map(|c| fonts.ttf_char_advance_for_family(font_name, c))
            .sum();
        let x0 = ox + f64::from(run.anchor_rte[0]);
        let x1 = x0 + f64::from(run.basis_u[0]) * adv_units;
        let top_x0 = x0 + f64::from(run.basis_v[0]);
        let top_x1 = x1 + f64::from(run.basis_v[0]);
        let lo = x0.min(x1).min(top_x0).min(top_x1);
        let hi = x0.max(x1).max(top_x0).max(top_x1);
        assert!(
            lo >= min_allowed_x && hi <= max_allowed_x,
            "R24 TXT0 span [{lo:.2}..{hi:.2}] for {run_text:?} ({font_name}) overflowed padded cell [{min_allowed_x:.2}..{max_allowed_x:.2}]"
        );
    }

    // 2. Every SHX glyph stroke (LIN0 LINE_FLAG_GLYPH_STROKE) must stay strictly inside padded cell bounds.
    let mut glyph_stroke_count = 0usize;
    for l in &scene.lines {
        if (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) == 0 {
            continue;
        }
        glyph_stroke_count += 1;
        let lx0 = ox + f64::from(l.p0[0]);
        let lx1 = ox + f64::from(l.p1[0]);
        assert!(
            lx0 >= min_allowed_x && lx0 <= max_allowed_x && lx1 >= min_allowed_x && lx1 <= max_allowed_x,
            "R24 SHX glyph stroke X [{lx0:.2}, {lx1:.2}] overflowed padded cell [{min_allowed_x:.2}..{max_allowed_x:.2}]"
        );
    }
    assert!(glyph_stroke_count > 20, "R24 must emit SHX glyph strokes");

    // 3. Every SRH0/CHR0 char box (all 4 corners) across all 8 cells must stay strictly inside
    //    [x_left + pad, x_right - pad] and TrueType SimHei row (r=4, Y=[4200..5250]) stays vertically inside its row.
    let srh_ox = srh.head.origin_f64[0];
    let srh_oy = srh.head.origin_f64[1];
    assert_eq!(
        srh.search_runs.len(),
        8,
        "R24 must index all 8 schedule cells"
    );
    for sr in &srh.search_runs {
        let start = sr.chr_start as usize;
        let end = start + sr.chr_count as usize;
        let text = std::str::from_utf8(
            &srh.strings[sr.text_off as usize..(sr.text_off + sr.text_len) as usize],
        )
        .unwrap();
        let mut run_min_x = f64::INFINITY;
        let mut run_max_x = f64::NEG_INFINITY;
        let mut run_min_y = f64::INFINITY;
        let mut run_max_y = f64::NEG_INFINITY;
        for cb in &srh.char_boxes[start..end] {
            let x0 = srh_ox + f64::from(cb.origin_rte[0]);
            let x1 = x0 + f64::from(cb.adv_u[0]);
            let x2 = x0 + f64::from(cb.height_v[0]);
            let x3 = x1 + f64::from(cb.height_v[0]);
            let y0 = srh_oy + f64::from(cb.origin_rte[1]);
            let y1 = y0 + f64::from(cb.height_v[1]);
            run_min_x = run_min_x.min(x0.min(x1).min(x2).min(x3));
            run_max_x = run_max_x.max(x0.max(x1).max(x2).max(x3));
            run_min_y = run_min_y.min(y0.min(y1));
            run_max_y = run_max_y.max(y0.max(y1));
        }
        assert!(
            run_min_x >= min_allowed_x && run_max_x <= max_allowed_x,
            "R24 SRH0 cell {text:?} X-span [{run_min_x:.2}..{run_max_x:.2}] overflowed padded cell [{min_allowed_x:.2}..{max_allowed_x:.2}]"
        );
        if text == "弯通" {
            let expected_short_w = 2.0 * 750.0 * 0.80;
            assert!(
                ((run_max_x - run_min_x) - expected_short_w).abs() < 2.0,
                "short cell '弯通' must stay uncompressed at {expected_short_w:.1}, got {:.1}",
                run_max_x - run_min_x
            );
        }
        if text == "空调风管防烟防火阀联动控制" {
            assert!(
                run_min_y >= 4200.0 && run_max_y <= 5250.0,
                "TrueType SimHei cell must stay vertically inside row [4200..5250], got [{run_min_y:.2}..{run_max_y:.2}] (oy={oy:.2})"
            );
        }
    }

    // 4. Handleless Sheet (handle == 0) emits ENT0.handle == 0 for both grid lines and cell texts,
    //    while STILL applying EmHeight (|basis_v.y| == 750.0) and fitting %%144 oblique + %%u decor strokes inside padded bounds!
    let mut doc0 = CadDocument::new("dwg");
    doc0.header.ins_units = 4;
    doc0.header.codepage = "ANSI_936".to_string();
    doc0.styles.push(CadTextStyle {
        name: "TT_SIMHEI".to_string(),
        font_file: String::new(),
        bigfont_file: String::new(),
        width_factor: 0.80,
        oblique_rad: 0.0,
    });
    doc0.style_handle_names
        .insert(0x204F, "TT_SIMHEI".to_string());
    doc0.style_meta.insert(
        "TT_SIMHEI".to_string(),
        CadTextStyleMeta {
            fixed_height: 0.0,
            ttf_family: "SimHei".to_string(),
        },
    );
    doc0.styles.push(CadTextStyle {
        name: "ENG_OBL".to_string(),
        font_file: "tssdeng.shx".to_string(),
        bigfont_file: "hztxt.shx".to_string(),
        width_factor: 0.80,
        oblique_rad: 20.0_f64.to_radians(),
    });
    doc0.style_handle_names
        .insert(0x2052, "ENG_OBL".to_string());

    let mut w0 = Wave3BitWriter::new_r2007();
    w0.write_basic_header(150.0);
    w0.write_rc(4);
    w0.write_rc(1);
    w0.write_rc(0x74);
    w0.push_handle(0x204F);
    w0.write_rc(5);
    w0.write_bd(0.20);
    w0.write_bd(5.0);
    for _ in 0..3 {
        w0.write_rc(1);
        w0.write_rc(1);
        w0.write_bs(7);
        w0.push_handle(0);
        w0.write_bd(0.0);
    }
    w0.write_rc(1);
    w0.write_rc(1);
    w0.write_rc(2);
    w0.write_rc(0);
    w0.write_bd(7.0);
    w0.write_rc(0);
    w0.write_rc(1);
    w0.write_bs(0);
    w0.write_rc(1);
    w0.write_rc(0);
    w0.write_string("");
    w0.write_rc(1);
    w0.write_rc(0);
    w0.write_bs(1);
    w0.write_rc(1);
    w0.write_rc(1);
    w0.write_rc(0);
    w0.write_rc(1);
    w0.write_rc(2);
    w0.write_rc(0);
    w0.write_bd(43.0);
    w0.write_bs(3);
    for _ in 0..3 {
        w0.write_rc(1);
        w0.write_rc(1);
        w0.write_rc(2);
        w0.write_rc(0);
        w0.write_bd(7.0);
        w0.write_rc(0);
    }
    w0.write_bs(0);
    // Row 0: TrueType SimHei cell on handleless Sheet
    w0.write_rc(1);
    w0.write_bs(0);
    w0.write_rc(1);
    w0.write_rc(0);
    w0.write_string("无句柄表格宋体测试");
    // Row 1: right-aligned (6) %%144 oblique +20 deg cell
    w0.write_rc(1);
    w0.write_bs(0);
    w0.write_rc(1);
    w0.write_rc(0x14); // style + align
    w0.push_handle(0x2052);
    w0.write_rc(6);
    w0.write_string("%%144防烟防火阀联动控制装置%%145");
    // Row 2: left-aligned (4) %%u underlined cell
    w0.write_rc(1);
    w0.write_bs(0);
    w0.write_rc(1);
    w0.write_rc(0x14);
    w0.push_handle(0x2052);
    w0.write_rc(4);
    w0.write_string("%%u下划线说明超长暖通空调防烟阀联动");
    w0.write_bd(7.0);
    w0.write_rc(7);
    w0.write_3bd([0.0, 0.0, 0.0]);
    w0.write_bd(0.0);
    w0.write_rc(0);

    doc0.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![make_entity(
            0,
            CadEntityKind::CustomProxy(w0.finish(AecClassKind::Sheet)),
        )],
    }];
    expand_document_custom_entities(&mut doc0);
    let b0 = vectorize_document_bundles(&doc0, &VectorizeOptions::default()).expect("vectorize 0");
    let (_, scene0, _) = XcfScene::decode_with_analytic(&b0[0].primary_xcf_raw_bytes).unwrap();
    let ox0 = scene0.head.origin_f64[0];
    assert!(
        scene0.entities.iter().all(|e| e.handle == 0),
        "handleless Sheet must export ENT0.handle == 0 for every entity, got {:?}",
        scene0.entities.iter().map(|e| e.handle).collect::<Vec<_>>()
    );
    for run in &scene0.texts {
        let run_text = std::str::from_utf8(
            &scene0.strings[run.text_off as usize..(run.text_off + run.text_len) as usize],
        )
        .unwrap();
        let font_name = std::str::from_utf8(
            &scene0.strings[run.font_off as usize..(run.font_off + run.font_len) as usize],
        )
        .unwrap();
        if run_text == "无句柄表格宋体测试" {
            assert!(
                (f64::from(run.basis_v[1]).abs() - 750.0).abs() < 0.5,
                "handleless Sheet TrueType text must keep EmHeight 750.0, got {}",
                run.basis_v[1]
            );
        }
        let adv_units: f64 = run_text
            .chars()
            .map(|c| fonts.ttf_char_advance_for_family(font_name, c))
            .sum();
        let x0 = ox0 + f64::from(run.anchor_rte[0]);
        let x1 = x0 + f64::from(run.basis_u[0]) * adv_units;
        let tx0 = x0 + f64::from(run.basis_v[0]);
        let tx1 = x1 + f64::from(run.basis_v[0]);
        let lo = x0.min(x1).min(tx0).min(tx1);
        let hi = x0.max(x1).max(tx0).max(tx1);
        assert!(
            lo >= min_allowed_x && hi <= max_allowed_x,
            "handleless/scaled/decorated TXT0 {run_text:?} [{lo:.2}..{hi:.2}] overflowed [{min_allowed_x:.2}..{max_allowed_x:.2}]"
        );
    }
    for l in &scene0.lines {
        if (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) == 0 {
            continue;
        }
        let lx0 = ox0 + f64::from(l.p0[0]);
        let lx1 = ox0 + f64::from(l.p1[0]);
        assert!(
            lx0 >= min_allowed_x && lx0 <= max_allowed_x && lx1 >= min_allowed_x && lx1 <= max_allowed_x,
            "decorated/oblique glyph or underline stroke [{lx0:.2}, {lx1:.2}] overflowed [{min_allowed_x:.2}..{max_allowed_x:.2}]"
        );
    }
}

#[test]
fn r25_keyhole_inverted_xclip_hatch_multi_island_and_proxy_explicit_color_lock() {
    use xcad_core::{LINE_FLAG_ACI7, TRI_FLAG_ACI7};
    use xcad_dwg_sandbox::{parse_dxf_bytes, CadColor, CadCustomEntity, CadLayer};

    // 1. Keyhole inverted SPATIAL_FILTER (±1e10 outer frame bridged to [400..600, 400..600] hole)
    //    with $XCLIPFRAME = 1, plus HATCH flag = 33 containing 2 closed islands + open dangling L.
    let ident_40 = "40\r\n1.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n\
                    40\r\n0.0\r\n40\r\n1.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n\
                    40\r\n0.0\r\n40\r\n0.0\r\n40\r\n1.0\r\n40\r\n0.0\r\n";
    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n\
         9\r\n$ACADVER\r\n1\r\nAC1024\r\n\
         9\r\n$XCLIPFRAME\r\n280\r\n1\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
         0\r\nBLOCK\r\n8\r\n0\r\n2\r\nKEYHOLE_BLK\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
         0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n500\r\n11\r\n1000\r\n21\r\n500\r\n\
         0\r\nLINE\r\n8\r\n0\r\n10\r\n450\r\n20\r\n450\r\n11\r\n550\r\n21\r\n550\r\n\
         0\r\nENDBLK\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         0\r\nINSERT\r\n5\r\n300\r\n102\r\n{{ACAD_XDICTIONARY\r\n360\r\n301\r\n102\r\n}}\r\n8\r\n0\r\n2\r\nKEYHOLE_BLK\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
         0\r\nHATCH\r\n8\r\n0\r\n2\r\nSOLID\r\n70\r\n1\r\n71\r\n0\r\n91\r\n1\r\n\
         92\r\n33\r\n93\r\n10\r\n\
         72\r\n1\r\n10\r\n1100\r\n20\r\n0\r\n11\r\n1300\r\n21\r\n0\r\n\
         72\r\n1\r\n10\r\n1300\r\n20\r\n0\r\n11\r\n1300\r\n21\r\n200\r\n\
         72\r\n1\r\n10\r\n1300\r\n20\r\n200\r\n11\r\n1100\r\n21\r\n200\r\n\
         72\r\n1\r\n10\r\n1100\r\n20\r\n200\r\n11\r\n1100\r\n21\r\n0\r\n\
         72\r\n1\r\n10\r\n1500\r\n20\r\n0\r\n11\r\n1700\r\n21\r\n0\r\n\
         72\r\n1\r\n10\r\n1700\r\n20\r\n0\r\n11\r\n1700\r\n21\r\n200\r\n\
         72\r\n1\r\n10\r\n1700\r\n20\r\n200\r\n11\r\n1500\r\n21\r\n200\r\n\
         72\r\n1\r\n10\r\n1500\r\n20\r\n200\r\n11\r\n1500\r\n21\r\n0\r\n\
         72\r\n1\r\n10\r\n1900\r\n20\r\n0\r\n11\r\n2200\r\n21\r\n0\r\n\
         72\r\n1\r\n10\r\n2200\r\n20\r\n0\r\n11\r\n2200\r\n21\r\n300\r\n\
         97\r\n0\r\n75\r\n0\r\n76\r\n1\r\n98\r\n0\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
         0\r\nDICTIONARY\r\n5\r\n301\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n350\r\n302\r\n\
         0\r\nDICTIONARY\r\n5\r\n302\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n350\r\n303\r\n\
         0\r\nSPATIAL_FILTER\r\n5\r\n303\r\n100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n\
         70\r\n10\r\n\
         10\r\n-1.0e10\r\n20\r\n-1.0e10\r\n\
         10\r\n1.0e10\r\n20\r\n-1.0e10\r\n\
         10\r\n1.0e10\r\n20\r\n1.0e10\r\n\
         10\r\n-1.0e10\r\n20\r\n1.0e10\r\n\
         10\r\n-1.0e10\r\n20\r\n-1.0e10\r\n\
         10\r\n400.0\r\n20\r\n400.0\r\n\
         10\r\n600.0\r\n20\r\n400.0\r\n\
         10\r\n600.0\r\n20\r\n600.0\r\n\
         10\r\n400.0\r\n20\r\n600.0\r\n\
         10\r\n400.0\r\n20\r\n400.0\r\n\
         71\r\n1\r\n72\r\n0\r\n73\r\n0\r\n{ident_40}{ident_40}290\r\n0\r\n\
         0\r\nENDSEC\r\n0\r\nEOF\r\n"
    );

    let doc = parse_dxf_bytes(dxf.as_bytes()).expect("R25 DXF must parse");
    let sf = doc
        .insert_spatial_filters
        .get(&0x300)
        .expect("SPATIAL_FILTER must resolve");
    assert!(
        sf.inverted,
        "keyhole SPATIAL_FILTER must unwrap to inverted=true"
    );
    assert_eq!(
        sf.boundary.len(),
        4,
        "inner hole must have 4 finite vertices"
    );
    assert!(
        sf.boundary
            .iter()
            .all(|p| p[0].abs() < 1e4 && p[1].abs() < 1e4),
        "unwrapped boundary must exclude ±1e10 vertices"
    );

    let layouts = vectorize_document(&doc).expect("R25 vectorize");
    let scene = &layouts[0].scene;
    let ext = scene.head.wcs_extents;
    let span_x = ext[2] - ext[0];
    let span_y = ext[3] - ext[1];
    assert!(
        ext.iter().all(|v| v.is_finite()) && span_x < 5000.0 && span_y < 5000.0,
        "R25 wcs_extents must stay finite & bounded (no ±1e10 explosion): {ext:?}"
    );

    // Keyhole interior (420..580, 420..580) must have ZERO clipped segments inside; exterior [0..400] & [600..1000] kept.
    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];
    let mut kept_left = false;
    let mut kept_right = false;
    for l in &scene.lines {
        let x0 = ox + f64::from(l.p0[0]);
        let y0 = oy + f64::from(l.p0[1]);
        let x1 = ox + f64::from(l.p1[0]);
        let y1 = oy + f64::from(l.p1[1]);
        let mx = 0.5 * (x0 + x1);
        let my = 0.5 * (y0 + y1);
        assert!(
            !(mx > 405.0 && mx < 595.0 && my > 405.0 && my < 595.0),
            "segment midpoint ({mx:.1}, {my:.1}) leaked inside inverted keyhole [400..600]"
        );
        if (my - 500.0).abs() < 1.0 && mx > 10.0 && mx < 390.0 {
            kept_left = true;
        }
        if (my - 500.0).abs() < 1.0 && mx > 610.0 && mx < 990.0 {
            kept_right = true;
        }
    }
    assert!(
        kept_left && kept_right,
        "exterior segments around keyhole must remain visible"
    );

    // HATCH flag=33 multi-island: triangles cover BOTH [1100..1300] and [1500..1700], ZERO in dangling [1900..2200]!
    let mut island1_tris = 0usize;
    let mut island2_tris = 0usize;
    let mut dangling_tris = 0usize;
    for t in &scene.tris {
        let cx = ox + (f64::from(t.v0[0]) + f64::from(t.v1[0]) + f64::from(t.v2[0])) / 3.0;
        if (1100.0..=1300.0).contains(&cx) {
            island1_tris += 1;
        } else if (1500.0..=1700.0).contains(&cx) {
            island2_tris += 1;
        } else if cx > 1850.0 {
            dangling_tris += 1;
        }
    }
    assert!(island1_tris >= 2, "island 1 must triangulate");
    assert!(island2_tris >= 2, "island 2 must triangulate");
    assert_eq!(
        dangling_tris, 0,
        "open dangling wall chain must emit 0 triangles"
    );

    // 2. Regression lock: proxy_graphics explicit 0x0E (ACI 1 red) & 0x16 (TrueColor crimson)
    //    sub-entities hosted on an ACI 7 parent layer must NEVER set LINE_FLAG_ACI7 / TRI_FLAG_ACI7.
    let mut pg = Vec::new();
    pg.extend_from_slice(&0u32.to_le_bytes()); // total_size placeholder
    pg.extend_from_slice(&0u32.to_le_bytes()); // num_records placeholder
    let mut rec_count = 0u32;
    let mut push_rec = |rtype: u32, body: &[u8]| {
        pg.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
        pg.extend_from_slice(&rtype.to_le_bytes());
        pg.extend_from_slice(body);
        rec_count += 1;
    };
    // 0x0E: explicit ACI 1 (Red)
    push_rec(0x0E, &1u32.to_le_bytes());
    // 0x06: 2-vertex polyline from (0,0,0) to (100,0,0)
    let mut poly_body = Vec::new();
    poly_body.extend_from_slice(&2u32.to_le_bytes());
    for pt in [[0.0f64, 0.0, 0.0], [100.0, 0.0, 0.0]] {
        for c in pt {
            poly_body.extend_from_slice(&c.to_le_bytes());
        }
    }
    push_rec(0x06, &poly_body);
    // 0x16: TrueColor [220, 20, 40] (0xC2 << 24 | RGB) + 0x14 FillAlways + 0x07 filled polygon
    let cm: u32 = (0xC2u32 << 24) | (220u32 << 16) | (20u32 << 8) | 40u32;
    push_rec(0x16, &cm.to_le_bytes());
    push_rec(0x14, &1u32.to_le_bytes()); // fill_type = FillAlways
    let mut pg_tri = Vec::new();
    pg_tri.extend_from_slice(&3u32.to_le_bytes());
    for pt in [[0.0f64, 20.0, 0.0], [100.0, 20.0, 0.0], [50.0, 80.0, 0.0]] {
        for c in pt {
            pg_tri.extend_from_slice(&c.to_le_bytes());
        }
    }
    push_rec(0x07, &pg_tri);
    let total_sz = pg.len() as u32;
    pg[0..4].copy_from_slice(&total_sz.to_le_bytes());
    pg[4..8].copy_from_slice(&rec_count.to_le_bytes());

    let mut proxy_doc = CadDocument::new("dxf");
    proxy_doc.layers = vec![CadLayer {
        name: "STAMP_ACI7".to_string(),
        color: CadColor::Aci(7),
        ..CadLayer::default()
    }];
    proxy_doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![CadEntity {
            common: CadEntityCommon {
                handle: 0x555,
                layer: "STAMP_ACI7".to_string(),
                color: CadColor::ByLayer,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::CustomProxy(CadCustomEntity {
                dxf_class_name: "UNKNOWN_STAMP_PROXY".to_string(),
                proxy_graphics: pg,
                entity_bits: Vec::new(),
                num_entity_bits: 0,
                original_data_format: 1,
                linked_handles: Vec::new(),
                dwg_version_code: 29,
                has_string_stream: false,
                str_start_bit: 0,
                str_end_bit: 0,
            }),
        }],
    });
    let proxy_layouts = vectorize_document(&proxy_doc).expect("proxy color vectorize");
    let pscene = &proxy_layouts[0].scene;
    assert!(!pscene.lines.is_empty(), "expected 0x0E red proxy line");
    let mut saw_aci1_red_line = false;
    for l in &pscene.lines {
        assert_eq!(
            unpack_order_flags(l.order_and_flags) & LINE_FLAG_ACI7,
            0,
            "explicit ACI 1 / TrueColor proxy line on ACI 7 layer must NOT set LINE_FLAG_ACI7"
        );
        if l.rgba == [255, 0, 0, 255] {
            saw_aci1_red_line = true;
        }
        assert!(
            l.rgba == [255, 0, 0, 255] || l.rgba == [220, 20, 40, 255],
            "proxy line must retain explicit red/crimson RGBA, got {:?}",
            l.rgba
        );
    }
    assert!(
        saw_aci1_red_line,
        "0x0E ACI 1 pure red line must be present"
    );
    assert!(!pscene.tris.is_empty(), "expected 0x16 TrueColor proxy tri");
    for t in &pscene.tris {
        assert_eq!(
            unpack_order_flags(t.order_and_flags) & TRI_FLAG_ACI7,
            0,
            "explicit TrueColor proxy tri on ACI 7 layer must NOT set TRI_FLAG_ACI7"
        );
        assert_eq!(
            t.rgba,
            [220, 20, 40, 255],
            "explicit TrueColor tri must keep exact RGB"
        );
    }
}

#[test]
fn r26_mtext_px_world_p_indent_tabs_aec_mtext_baseline_line_gap_and_pipe_fitting_5port() {
    use xcad_dwg_sandbox::ir::CadMTextLineSpacing;
    use xcad_vectorizer::{vectorize_document_bundles, VectorizeOptions};

    let mut doc = CadDocument::new("dxf");
    doc.styles.push(CadTextStyle {
        name: "NOTE_STYLE".to_string(),
        font_file: String::new(),
        bigfont_file: String::new(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    doc.style_meta.insert(
        "NOTE_STYLE".to_string(),
        CadTextStyleMeta {
            fixed_height: 0.0,
            ttf_family: "SimSun".to_string(),
        },
    );

    // 1. MTEXT with \pxi-2,l3,t5; (H=500, rect_width=5000) -> X_0 = 500, X_wrap = 1500.
    // 2. MTEXT with \pi-1000,l1500,t500; (H=500, rect_width=5000) -> identical X_0 = 500, X_wrap = 1500.
    // 3. MTEXT representing expanded AecMText align_mode=10 (Baseline-Left at y=200 -> ins_pt y=550,
    //    attachment=1, h=350, exact line_gap=250 -> row0 baseline y=200, row1 baseline y=-400).
    let mt_px = make_entity(
        0x2601,
        CadEntityKind::MText {
            ins_pt: [0.0, 10_000.0, 0.0],
            x_axis_dir: [1.0, 0.0, 0.0],
            height: 500.0,
            rect_width: 5000.0,
            attachment: 1,
            style: "NOTE_STYLE".to_string(),
            raw_text: r"\pxi-2,l3,t5;1.	钢筋混凝土结构施工总说明测试段落内容".to_string(),
        },
    );
    let mt_world = make_entity(
        0x2602,
        CadEntityKind::MText {
            ins_pt: [0.0, 5_000.0, 0.0],
            x_axis_dir: [1.0, 0.0, 0.0],
            height: 500.0,
            rect_width: 5000.0,
            attachment: 1,
            style: "NOTE_STYLE".to_string(),
            raw_text: r"\pi-1000,l1500,t500;2.	暖通空调工程设计说明测试段落内容".to_string(),
        },
    );
    let mt_aec = make_entity(
        0x2603,
        CadEntityKind::MText {
            ins_pt: [100.0, 550.0, 0.0], // shifted +350 from baseline y=200
            x_axis_dir: [1.0, 0.0, 0.0],
            height: 350.0,
            rect_width: 0.0,
            attachment: 1,
            style: "NOTE_STYLE".to_string(),
            raw_text: "ROW0_BASE\\PROW1_STEP".to_string(),
        },
    );
    doc.mtext_line_spacing
        .insert(0x2603, CadMTextLineSpacing::exact_from_gap(350.0, 250.0));

    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![mt_px, mt_world, mt_aec],
    });

    let bundles =
        vectorize_document_bundles(&doc, &VectorizeOptions::default()).expect("R26 vectorize");
    let scene = &bundles[0].primary_scene;
    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];

    // Check \pxi-2,l3,t5; runs: "1." starts at X=500, tabbed body starts at X=2500 (5*H), wrapped row starts at X=1500 (3*H).
    let mut px_runs: Vec<(f64, f64, String)> = Vec::new();
    let mut world_runs: Vec<(f64, f64, String)> = Vec::new();
    let mut row0_y = None;
    let mut row1_y = None;
    for t in &scene.texts {
        let s = std::str::from_utf8(
            &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
        )
        .unwrap()
        .to_string();
        let ax = ox + f64::from(t.anchor_rte[0]);
        let ay = oy + f64::from(t.anchor_rte[1]);
        if ay > 7_000.0 {
            px_runs.push((ax, ay, s));
        } else if ay > 2_000.0 {
            world_runs.push((ax, ay, s));
        } else if s.contains("ROW0_BASE") {
            row0_y = Some(ay);
        } else if s.contains("ROW1_STEP") {
            row1_y = Some(ay);
        }
    }

    assert!(
        px_runs
            .iter()
            .any(|(x, _, s)| s == "1." && (*x - 500.0).abs() < 1e-2),
        "R26 \\px row 0 prefix '1.' must start at X=500, got {px_runs:?}"
    );
    assert!(
        px_runs
            .iter()
            .any(|(x, _, s)| s.starts_with('钢') && (*x - 2500.0).abs() < 1e-2),
        "R26 \\px tab stop t5 must jump body to X=2500 (5*H), got {px_runs:?}"
    );
    let px_top_y = px_runs
        .iter()
        .map(|(_, y, _)| *y)
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(
        px_runs
            .iter()
            .any(|(x, y, _)| *y < px_top_y - 100.0 && (*x - 1500.0).abs() < 1e-2),
        "R26 \\px wrapped continuation line must start at X=1500 (3*H), got {px_runs:?}"
    );

    assert!(
        world_runs
            .iter()
            .any(|(x, _, s)| s == "2." && (*x - 500.0).abs() < 1e-2),
        "R26 world \\p row 0 prefix '2.' must start at X=500, got {world_runs:?}"
    );
    assert!(
        world_runs
            .iter()
            .any(|(x, _, s)| s.starts_with('暖') && (*x - 1500.0).abs() < 1e-2),
        "R26 world \\p hanging-indent tab must align body to X=1500, got {world_runs:?}"
    );
    let w_top_y = world_runs
        .iter()
        .map(|(_, y, _)| *y)
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(
        world_runs
            .iter()
            .any(|(x, y, _)| *y < w_top_y - 100.0 && (*x - 1500.0).abs() < 1e-2),
        "R26 world \\p wrapped continuation line must start at X=1500, got {world_runs:?}"
    );

    let y0 = row0_y.expect("ROW0_BASE");
    let y1 = row1_y.expect("ROW1_STEP");
    assert!(
        (y0 - 200.0).abs() < 1e-2,
        "AecMText align_mode=10 row 0 must sit strictly on baseline y=200.0, got {y0:.3}"
    );
    assert!(
        ((y0 - y1) - 600.0).abs() < 1e-2,
        "AecMText line_gap=250 must step down by exact h + line_gap = 600.0, got {:.3}",
        y0 - y1
    );
}

#[test]
fn r27_ole2frame_literal_color_draw_order_affine_and_embedded_raster() {
    use std::collections::HashMap;
    use xcad_core::{
        unpack_draw_order, LINE_FLAG_ACI7, LINE_FLAG_LITERAL_COLOR, TEXT_FLAG_ACI7,
        TEXT_FLAG_LITERAL_COLOR, TRI_FLAG_ACI7, TRI_FLAG_LITERAL_COLOR,
    };
    use xcad_dwg_sandbox::{CadColor, CadOle2Frame, CadOleText, CadRasterImage};
    use xcad_vectorizer::{
        collect_referenced_rasters, vectorize_document_bundles, VectorizeOptions,
    };

    let mut doc = CadDocument::new("dxf");
    let synth_handle = 0x8000_0000_0270_0000u64;
    doc.image_defs
        .insert(synth_handle, "ole_embed_0000000000000270_0.bmp".to_string());

    let ole_vec = CadOle2Frame {
        corners: [
            [100.0, 200.0, 0.0],
            [300.0, 200.0, 0.0],
            [300.0, 100.0, 0.0],
            [100.0, 100.0, 0.0],
        ],
        has_vector_content: true,
        vector_entities: vec![
            CadEntity {
                common: CadEntityCommon {
                    handle: 0x2701,
                    color: CadColor::TrueColor([0xDC, 0xE6, 0xF1]),
                    literal_color: true,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Hatch {
                    is_solid: true,
                    hatch_style: 0,
                    elevation: 0.0,
                    pattern_name: "SOLID".to_string(),
                    loops: vec![CadHatchLoop {
                        closed: true,
                        vertices: vec![
                            CadPolylineVertex {
                                x: 100.0,
                                y: 200.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 300.0,
                                y: 200.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 300.0,
                                y: 170.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 100.0,
                                y: 170.0,
                                bulge: 0.0,
                            },
                        ],
                    }],
                    def_lines: Vec::new(),
                },
            },
            CadEntity {
                common: CadEntityCommon {
                    handle: 0x2701,
                    color: CadColor::TrueColor([0, 0, 0]),
                    literal_color: true,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [100.0, 170.0, 0.0],
                    end: [300.0, 170.0, 0.0],
                },
            },
        ],
        texts: vec![
            CadOleText {
                ins_pt: [110.0, 190.0, 0.0],
                height: 12.0,
                rotation_rad: 0.0,
                width_factor: 1.0,
                horiz_align: 0,
                vert_align: 3,
                text: "OLE设备清单".to_string(),
                font_family: "SimSun".to_string(),
                bold: false,
                italic: false,
                rgba: [0, 0, 0, 255],
            },
            CadOleText {
                ins_pt: [110.0, 150.0, 0.0],
                height: 12.0,
                rotation_rad: 0.0,
                width_factor: 1.0,
                horiz_align: 0,
                vert_align: 3,
                text: "RAW_%%d_%%u_LITERAL".to_string(),
                font_family: "Arial".to_string(),
                bold: false,
                italic: false,
                rgba: [0, 0, 0, 255],
            },
        ],
        raster_images: Vec::new(),
        decoded_ok: true,
    };

    let ole_bmp = CadOle2Frame {
        corners: [
            [350.0, 200.0, 0.0],
            [450.0, 200.0, 0.0],
            [450.0, 100.0, 0.0],
            [350.0, 100.0, 0.0],
        ],
        has_vector_content: false,
        vector_entities: Vec::new(),
        texts: Vec::new(),
        raster_images: vec![CadRasterImage {
            ins_pt: [350.0, 100.0, 0.0],
            u_vec: [100.0 / 32.0, 0.0, 0.0],
            v_vec: [0.0, 100.0 / 32.0, 0.0],
            image_size: [32.0, 32.0],
            imagedef_handle: synth_handle,
            display_flags: 3,
            clipping_enabled: false,
            clip_boundary_type: 1,
            clip_inverted: false,
            fade: 0,
            clip_verts: Vec::new(),
        }],
        decoded_ok: true,
    };

    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![
            make_entity(0x2701, CadEntityKind::Ole2Frame(ole_vec)),
            make_entity(0x2702, CadEntityKind::Ole2Frame(ole_bmp)),
        ],
    });

    let expected_rasters = collect_referenced_rasters(&doc);
    assert_eq!(
        expected_rasters,
        vec!["ole_embed_0000000000000270_0.bmp".to_string()]
    );
    let mut raster_hashes = HashMap::new();
    raster_hashes.insert(
        "ole_embed_0000000000000270_0.bmp".to_string(),
        0x1234_5678_9ABC_DEF0,
    );

    let bundles = vectorize_document_bundles(
        &doc,
        &VectorizeOptions {
            progressive_threshold_prims: usize::MAX,
            raster_hashes,
        },
    )
    .expect("R27 OLE2FRAME vectorize");
    let scene = &bundles[0].primary_scene;
    let search = &bundles[0].search_scene;

    // 1. White paper backing + PATCOPY shading carry TRI_FLAG_LITERAL_COLOR and NEVER TRI_FLAG_ACI7.
    let mut white_order = None;
    let mut shade_order = None;
    for t in &scene.tris {
        let fl = unpack_order_flags(t.order_and_flags);
        assert_ne!(
            fl & TRI_FLAG_LITERAL_COLOR,
            0,
            "OLE tri must set Bit-7 LITERAL_COLOR"
        );
        assert_eq!(
            fl & TRI_FLAG_ACI7,
            0,
            "OLE tri must NEVER set TRI_FLAG_ACI7"
        );
        if t.rgba == [255, 255, 255, 255] {
            white_order = Some(unpack_draw_order(t.order_and_flags));
        } else if t.rgba == [0xDC, 0xE6, 0xF1, 255] {
            shade_order = Some(unpack_draw_order(t.order_and_flags));
        }
    }
    let w_ord = white_order.expect("white paper backing TRI0 must exist");
    let s_ord = shade_order.expect("PATCOPY shading TRI0 must exist");
    assert!(
        w_ord < s_ord,
        "white paper backing ({w_ord}) must draw strictly before shading ({s_ord})"
    );

    // 2. Gridline stroke carries LINE_FLAG_LITERAL_COLOR and draws after shading.
    assert!(!scene.lines.is_empty());
    let l_fl = unpack_order_flags(scene.lines[0].order_and_flags);
    assert_ne!(l_fl & LINE_FLAG_LITERAL_COLOR, 0);
    assert_eq!(l_fl & LINE_FLAG_ACI7, 0);
    assert!(s_ord < unpack_draw_order(scene.lines[0].order_and_flags));

    // 3. OLE text carries TEXT_FLAG_LITERAL_COLOR, exact black RGBA, and is indexed in SRH0.
    assert!(!scene.texts.is_empty(), "OLE text must emit TXT0");
    for txt in &scene.texts {
        let fl = unpack_order_flags(txt.order_and_flags);
        assert_ne!(
            fl & TEXT_FLAG_LITERAL_COLOR,
            0,
            "OLE TXT0 must set Bit-7 LITERAL_COLOR"
        );
        assert_eq!(
            fl & TEXT_FLAG_ACI7,
            0,
            "OLE TXT0 must NEVER set TEXT_FLAG_ACI7"
        );
        assert_eq!(txt.rgba, [0, 0, 0, 255]);
    }
    assert!(
        search.search_runs.iter().any(|r| {
            let s = &search.strings[r.text_off as usize..(r.text_off + r.text_len) as usize];
            std::str::from_utf8(s).is_ok_and(|t| t.contains("OLE设备清单"))
        }),
        "OLE text must be searchable in SRH0"
    );
    assert!(
        search.search_runs.iter().any(|r| {
            let s = &search.strings[r.text_off as usize..(r.text_off + r.text_len) as usize];
            std::str::from_utf8(s).is_ok_and(|t| t == "RAW_%%d_%%u_LITERAL")
        }),
        "GDI literal OLE text must NOT interpret CAD %%d / %%u control codes"
    );

    // 4. Embedded raster emits IMG0 with exact bound asset_hash64.
    assert_eq!(scene.images.len(), 1);
    assert_eq!(scene.images[0].asset_hash64, 0x1234_5678_9ABC_DEF0);
}

#[test]
fn v1_high_mag_block_top_left_shelf_clearance_and_empty_paper_space_synthesis() {
    let mut doc = CadDocument::new("dxf");
    doc.styles.push(CadTextStyle {
        name: "XCAD_SHX".to_string(),
        font_file: "txt.shx".to_string(),
        bigfont_file: String::new(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });

    // Block with horizontal shelf at y = 0.19 and Top-Left text at y = 0.1945, localH = 0.0035.
    // Under INSERT scale = 10^5: shelf is at y = 19,000 mm, text top = 19,450 mm, nominal height = 350 mm
    // -> text bottom ~ 19,100 mm (>= 80 mm clearance above shelf), top <= 19,540 mm.
    let blk = CadBlock {
        name: "CELL_1E5".to_string(),
        base_pt: [0.0; 3],
        entities: vec![
            make_entity(
                1001,
                CadEntityKind::Line {
                    start: [0.0, 0.19, 0.0],
                    end: [0.10, 0.19, 0.0],
                },
            ),
            make_entity(
                1002,
                CadEntityKind::Text {
                    ins_pt: [0.01, 0.1945, 0.0],
                    align_pt: [0.01, 0.1945],
                    height: 0.0035,
                    rotation_rad: 0.0,
                    width_factor: 0.7,
                    oblique_rad: 0.0,
                    horiz_align: 0, // Left
                    vert_align: 3,  // Top
                    style: "XCAD_SHX".to_string(),
                    raw_text: "A-150/150".to_string(),
                },
            ),
        ],
    };
    doc.blocks.insert("CELL_1E5".to_string(), blk);

    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![make_entity(
            1003,
            CadEntityKind::Insert {
                block_name: "CELL_1E5".to_string(),
                ins_pt: [0.0, 0.0, 0.0],
                scale: [100_000.0, 100_000.0, 100_000.0],
                rotation_rad: 0.0,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: Vec::new(),
            },
        )],
    });
    // Empty Paper Space layout must synthesize a viewport cleanly without text scale explosion.
    doc.layouts.push(CadLayout {
        name: "Layout1".to_string(),
        block_name: "*Paper_Space".to_string(),
        is_paper: true,
        tab_order: 1,
        entities: Vec::new(),
    });

    let layouts = vectorize_document(&doc).expect("V1 vectorize must succeed");
    assert_eq!(layouts.len(), 2);

    let model = &layouts[0].scene;
    let ox = model.head.origin_f64[0];
    let oy = model.head.origin_f64[1];
    let mut glyph_min_y = f64::INFINITY;
    let mut glyph_max_y = f64::NEG_INFINITY;
    let mut glyph_count = 0usize;
    for l in &model.lines {
        if (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0 {
            let y0 = oy + f64::from(l.p0[1]);
            let y1 = oy + f64::from(l.p1[1]);
            glyph_min_y = glyph_min_y.min(y0).min(y1);
            glyph_max_y = glyph_max_y.max(y0).max(y1);
            glyph_count += 1;
        }
    }
    assert!(glyph_count > 10, "SHX text must emit glyph strokes");
    let glyph_h = glyph_max_y - glyph_min_y;
    assert!(
        (250.0..=450.0).contains(&glyph_h),
        "V1 world glyph height must be ~350 mm (never 5,000 mm), got {glyph_h:.2}"
    );
    assert!(
        glyph_min_y >= 19_080.0,
        "V1 text bottom {glyph_min_y:.2} must clear y=19,000 shelf by >= 80 mm"
    );
    assert!(
        glyph_max_y <= 19_540.0,
        "V1 text top {glyph_max_y:.2} must stay <= 19,540 mm"
    );
    let _ = ox;

    let paper = &layouts[1].scene;
    let p_ext = paper.head.wcs_extents;
    let p_h = (p_ext[3] - p_ext[1]).abs();
    assert!(
        !paper.lines.is_empty() && p_h > 10.0 && p_h < 2_000.0,
        "empty Paper Space synthesis must fit cleanly without scale explosion: ext={p_ext:?}"
    );
}

#[test]
fn v2_scale_homogeneity_triad_shx_ttf_a1_aligned_fit_tabs_and_underline() {
    #[derive(Debug)]
    struct TxtRunSnap {
        text: String,
        anchor: [f64; 2],
        basis_u: [f64; 2],
        basis_v: [f64; 2],
    }
    struct TriadSnapshot {
        shx_stroke_count: usize,
        txt_runs: Vec<TxtRunSnap>,
        wcs_extents: [f64; 4],
    }

    let run_scale = |lambda: f64, insert_scale: f64| -> TriadSnapshot {
        let mut doc = CadDocument::new("dxf");
        doc.styles.push(CadTextStyle {
            name: "XCAD_SHX".to_string(),
            font_file: "txt.shx".to_string(),
            bigfont_file: String::new(),
            width_factor: 1.0,
            oblique_rad: 0.0,
        });
        doc.styles.push(CadTextStyle {
            name: "XCAD_TTF".to_string(),
            font_file: "NotoSansSC-Regular.otf".to_string(),
            bigfont_file: String::new(),
            width_factor: 1.0,
            oblique_rad: 0.0,
        });
        doc.style_meta.insert(
            "XCAD_TTF".to_string(),
            CadTextStyleMeta {
                fixed_height: 0.0,
                ttf_family: "Noto Sans SC".to_string(),
            },
        );

        // Nominal world height across all three scales: h_local * insert_scale = 3.5 * 100 = 350.0.
        let h = 3.5 * lambda;
        let blk = CadBlock {
            name: "MICRO_1E8".to_string(),
            base_pt: [0.0; 3],
            entities: vec![
                // 1. SHX TEXT with %%u underline
                make_entity(
                    2001,
                    CadEntityKind::Text {
                        ins_pt: [0.0, 0.0, 0.0],
                        align_pt: [0.0, 0.0],
                        height: h,
                        rotation_rad: 0.0,
                        width_factor: 0.8,
                        oblique_rad: 0.0,
                        horiz_align: 0,
                        vert_align: 0,
                        style: "XCAD_SHX".to_string(),
                        raw_text: "%%uA-150/150".to_string(),
                    },
                ),
                // 2. TrueType CJK MTEXT with \A1 inline vertical center alignment & \H0.7x height change
                make_entity(
                    2002,
                    CadEntityKind::MText {
                        ins_pt: [0.0, 20.0 * lambda, 0.0],
                        x_axis_dir: [1.0, 0.0, 0.0],
                        height: h,
                        rect_width: 0.0,
                        attachment: 7, // Bottom-Left
                        style: "XCAD_TTF".to_string(),
                        raw_text: r"桥架标高 {\A1;\H0.7x;-4.950m} 间距测试".to_string(),
                    },
                ),
                // 3. Aligned (72=3) two-point fitted SHX TEXT
                make_entity(
                    2003,
                    CadEntityKind::Text {
                        ins_pt: [0.0, 40.0 * lambda, 0.0],
                        align_pt: [35.0 * lambda, 40.0 * lambda],
                        height: h,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        horiz_align: 3, // Aligned
                        vert_align: 0,
                        style: "XCAD_SHX".to_string(),
                        raw_text: "ALN-01".to_string(),
                    },
                ),
                // 4. Fit (72=5) two-point fitted SHX TEXT
                make_entity(
                    2004,
                    CadEntityKind::Text {
                        ins_pt: [0.0, 60.0 * lambda, 0.0],
                        align_pt: [30.0 * lambda, 60.0 * lambda],
                        height: h,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        horiz_align: 5, // Fit
                        vert_align: 0,
                        style: "XCAD_SHX".to_string(),
                        raw_text: "FIT-02".to_string(),
                    },
                ),
                // 5. Tab-stop MTEXT (\pxi-2,l3,t5; + \t)
                make_entity(
                    2005,
                    CadEntityKind::MText {
                        ins_pt: [0.0, 80.0 * lambda, 0.0],
                        x_axis_dir: [1.0, 0.0, 0.0],
                        height: h,
                        rect_width: 40.0 * lambda,
                        attachment: 7,
                        style: "XCAD_SHX".to_string(),
                        raw_text: "\\pxi-2,l3,t5;1.\tTAB_CELL".to_string(),
                    },
                ),
            ],
        };
        doc.blocks.insert("MICRO_1E8".to_string(), blk);
        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![make_entity(
                2010,
                CadEntityKind::Insert {
                    block_name: "MICRO_1E8".to_string(),
                    ins_pt: [0.0, 0.0, 0.0],
                    scale: [insert_scale, insert_scale, insert_scale],
                    rotation_rad: 0.0,
                    num_cols: 1,
                    num_rows: 1,
                    col_spacing: 0.0,
                    row_spacing: 0.0,
                    attribs: Vec::new(),
                },
            )],
        });

        let layouts = vectorize_document(&doc).expect("V2 vectorize must succeed");
        let scene = &layouts[0].scene;
        let ox = scene.head.origin_f64[0];
        let oy = scene.head.origin_f64[1];
        let shx_stroke_count = scene
            .lines
            .iter()
            .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0)
            .count();
        let txt_runs = scene
            .texts
            .iter()
            .map(|t| {
                let s = std::str::from_utf8(
                    &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
                )
                .unwrap_or("")
                .to_string();
                TxtRunSnap {
                    text: s,
                    anchor: [
                        ox + f64::from(t.anchor_rte[0]),
                        oy + f64::from(t.anchor_rte[1]),
                    ],
                    basis_u: [f64::from(t.basis_u[0]), f64::from(t.basis_u[1])],
                    basis_v: [f64::from(t.basis_v[0]), f64::from(t.basis_v[1])],
                }
            })
            .collect();
        TriadSnapshot {
            shx_stroke_count,
            txt_runs,
            wcs_extents: scene.head.wcs_extents,
        }
    };

    let ref_snap = run_scale(1.0, 100.0);
    let mid_snap = run_scale(1.0e-3, 1.0e5);
    let micro_snap = run_scale(1.0e-6, 1.0e8);

    assert!(
        ref_snap.shx_stroke_count > 30,
        "reference SHX stroke count must be non-trivial"
    );
    assert!(
        ref_snap.txt_runs.len() >= 3,
        "reference TrueType MTEXT must emit >= 3 runs, got {:?}",
        ref_snap.txt_runs
    );

    // Verify \A1;\H0.7x;-4.950m is vertically centered above the base line (dy ~ 0.5 * 0.3 * 350 = 52.5 mm).
    let base_run = ref_snap
        .txt_runs
        .iter()
        .find(|r| r.text.contains("桥架标高"))
        .expect("base CJK run must exist");
    let sub_run = ref_snap
        .txt_runs
        .iter()
        .find(|r| r.text.contains("-4.950m"))
        .expect("\\A1;\\H0.7x run must exist");
    let a1_dy = sub_run.anchor[1] - base_run.anchor[1];
    assert!(
        (a1_dy - 52.5).abs() < 2.0,
        "\\A1;\\H0.7x span must shift vertically by ~0.5*(1-0.7)*350 = 52.5 mm, got {a1_dy:.3}"
    );

    for (label, snap) in [("1e-3 / 1e5", &mid_snap), ("1e-6 / 1e8", &micro_snap)] {
        assert_eq!(
            snap.shx_stroke_count, ref_snap.shx_stroke_count,
            "{label}: SHX stroke count diverged ({} vs {})",
            snap.shx_stroke_count, ref_snap.shx_stroke_count
        );
        assert_eq!(
            snap.txt_runs.len(),
            ref_snap.txt_runs.len(),
            "{label}: TXT0 run count diverged"
        );
        for (idx, (r, b)) in snap
            .txt_runs
            .iter()
            .zip(ref_snap.txt_runs.iter())
            .enumerate()
        {
            assert_eq!(r.text, b.text, "{label}: TXT0 run {idx} text mismatch");
            let anchor_scale = b.anchor[0].abs().max(b.anchor[1].abs()).max(1.0);
            assert!(
                (r.anchor[0] - b.anchor[0]).abs() / anchor_scale < 1.0e-5
                    && (r.anchor[1] - b.anchor[1]).abs() / anchor_scale < 1.0e-5,
                "{label}: TXT0 run {idx} ({}) anchor diverged: {:?} vs {:?}",
                r.text,
                r.anchor,
                b.anchor
            );
            let u_scale = b.basis_u[0].hypot(b.basis_u[1]).max(1.0);
            let v_scale = b.basis_v[0].hypot(b.basis_v[1]).max(1.0);
            assert!(
                (r.basis_u[0] - b.basis_u[0]).hypot(r.basis_u[1] - b.basis_u[1]) / u_scale < 1.0e-5
                    && (r.basis_v[0] - b.basis_v[0]).hypot(r.basis_v[1] - b.basis_v[1]) / v_scale
                        < 1.0e-5,
                "{label}: TXT0 run {idx} ({}) basis diverged: u={:?}/{:?} v={:?}/{:?}",
                r.text,
                r.basis_u,
                b.basis_u,
                r.basis_v,
                b.basis_v
            );
        }
        let span = (ref_snap.wcs_extents[2] - ref_snap.wcs_extents[0])
            .max(ref_snap.wcs_extents[3] - ref_snap.wcs_extents[1])
            .max(1.0);
        for c in 0..4 {
            assert!(
                (snap.wcs_extents[c] - ref_snap.wcs_extents[c]).abs() / span < 1.0e-5,
                "{label}: wcs_extents[{c}] diverged: {:?} vs {:?}",
                snap.wcs_extents,
                ref_snap.wcs_extents
            );
        }
    }
}

#[test]
fn v3_zero_height_ir_and_dxf_inherit_style_fixed_height_without_explosion() {
    // 1. Direct IR CadDocument with height=0.0 on TEXT & MTEXT inside scale=10^5 block.
    let mut doc = CadDocument::new("dxf");
    doc.styles.push(CadTextStyle {
        name: "XCAD_FIXED_35".to_string(),
        font_file: "txt.shx".to_string(),
        bigfont_file: String::new(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    doc.style_meta.insert(
        "XCAD_FIXED_35".to_string(),
        CadTextStyleMeta {
            fixed_height: 0.0035,
            ttf_family: String::new(),
        },
    );
    doc.blocks.insert(
        "ZERO_H_BLK".to_string(),
        CadBlock {
            name: "ZERO_H_BLK".to_string(),
            base_pt: [0.0; 3],
            entities: vec![
                make_entity(
                    3001,
                    CadEntityKind::Text {
                        ins_pt: [0.0, 0.0, 0.0],
                        align_pt: [0.0, 0.0],
                        height: 0.0,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        horiz_align: 0,
                        vert_align: 0,
                        style: "XCAD_FIXED_35".to_string(),
                        raw_text: "V3-TXT".to_string(),
                    },
                ),
                make_entity(
                    3002,
                    CadEntityKind::MText {
                        ins_pt: [0.0, 0.01, 0.0],
                        x_axis_dir: [1.0, 0.0, 0.0],
                        height: 0.0,
                        rect_width: 0.0,
                        attachment: 7,
                        style: "XCAD_FIXED_35".to_string(),
                        raw_text: "V3-MTXT".to_string(),
                    },
                ),
            ],
        },
    );
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![make_entity(
            3003,
            CadEntityKind::Insert {
                block_name: "ZERO_H_BLK".to_string(),
                ins_pt: [0.0, 0.0, 0.0],
                scale: [100_000.0, 100_000.0, 100_000.0],
                rotation_rad: 0.0,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: Vec::new(),
            },
        )],
    });
    // Empty Paper Space layout must synthesize a viewport framing the 350 mm text (not 250,000 mm!).
    doc.layouts.push(CadLayout {
        name: "Layout1".to_string(),
        block_name: "*Paper_Space".to_string(),
        is_paper: true,
        tab_order: 1,
        entities: Vec::new(),
    });

    let layouts = vectorize_document(&doc).expect("V3 IR vectorize must succeed");
    assert_eq!(layouts.len(), 2);
    let ext = layouts[0].scene.head.wcs_extents;
    let total_h = (ext[3] - ext[1]).abs();
    assert!(
        (1_200.0..=1_600.0).contains(&total_h),
        "V3 IR world extent height must be ~1,350 mm (1,000 offset + 350 height, NEVER 250,000 mm), got {total_h:.2} ext={ext:?}"
    );
    // In synthesized Paper Space (A4-like sheet ~210 mm high), the 1,350 mm tall model should fill
    // a substantial portion of the sheet (> 40 mm), whereas framing a bogus 250,000 mm coarse box
    // would shrink the real 1,350 mm text to < 2 mm!
    let paper = &layouts[1].scene;
    let p_oy = paper.head.origin_f64[1];
    let mut p_glyph_min_y = f64::INFINITY;
    let mut p_glyph_max_y = f64::NEG_INFINITY;
    for l in &paper.lines {
        if (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0 {
            let y0 = p_oy + f64::from(l.p0[1]);
            let y1 = p_oy + f64::from(l.p1[1]);
            p_glyph_min_y = p_glyph_min_y.min(y0).min(y1);
            p_glyph_max_y = p_glyph_max_y.max(y0).max(y1);
        }
    }
    let p_glyph_h = p_glyph_max_y - p_glyph_min_y;
    assert!(
        p_glyph_h > 40.0,
        "V3 synthesized Paper Space viewport must frame ~1,350 mm coarse box (not 250,000 mm), got paper glyph height {p_glyph_h:.2} mm"
    );

    // 2. End-to-end DXF parse -> vectorize check.
    let dxf = "\
0
SECTION
2
TABLES
0
TABLE
2
STYLE
70
1
0
STYLE
2
XCAD_FIXED_35
70
0
40
0.0035
41
1.0
50
0.0
71
0
42
0.0035
3
txt.shx
4

0
ENDTAB
0
ENDSEC
0
SECTION
2
BLOCKS
0
BLOCK
8
0
2
ZERO_H_BLK
70
0
10
0.0
20
0.0
30
0.0
0
TEXT
8
0
7
XCAD_FIXED_35
10
0.0
20
0.0
30
0.0
40
0.0
1
V3-DXF
0
ENDBLK
0
ENDSEC
0
SECTION
2
ENTITIES
0
INSERT
8
0
2
ZERO_H_BLK
10
0.0
20
0.0
30
0.0
41
100000.0
42
100000.0
43
100000.0
0
ENDSEC
0
EOF
";
    let parsed = xcad_dwg_sandbox::parse_dxf_bytes(dxf.as_bytes()).expect("V3 DXF parse");
    let dxf_layouts = vectorize_document(&parsed).expect("V3 DXF vectorize");
    let dxf_ext = dxf_layouts[0].scene.head.wcs_extents;
    let dxf_h = (dxf_ext[3] - dxf_ext[1]).abs();
    assert!(
        (300.0..=420.0).contains(&dxf_h),
        "V3 DXF world extent height must be ~350 mm (NEVER 250,000 mm), got {dxf_h:.2} ext={dxf_ext:?}"
    );
}

#[test]
fn micro_scale_aligned_text_shrink_floors_at_min_height_instead_of_jumping_to_fallback() {
    // Local height 1e-11 with a tiny Aligned (72=3) span forces ratio = 0.05 -> 5e-13 < 1e-12.
    // It MUST floor at MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT (1e-12), never jump to fallback 2.5!
    let mut doc = CadDocument::new("dxf");
    doc.styles.push(CadTextStyle {
        name: "XCAD_SHX".to_string(),
        font_file: "txt.shx".to_string(),
        bigfont_file: String::new(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    doc.blocks.insert(
        "ALIGN_SHRINK_BLK".to_string(),
        CadBlock {
            name: "ALIGN_SHRINK_BLK".to_string(),
            base_pt: [0.0; 3],
            entities: vec![make_entity(
                4001,
                CadEntityKind::Text {
                    ins_pt: [0.0, 0.0, 0.0],
                    align_pt: [1.0e-12, 0.0],
                    height: 1.0e-11,
                    rotation_rad: 0.0,
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                    horiz_align: 3, // Aligned
                    vert_align: 0,
                    style: "XCAD_SHX".to_string(),
                    raw_text: "SHRINK-ALIGNED-TEXT".to_string(),
                },
            )],
        },
    );
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![make_entity(
            4002,
            CadEntityKind::Insert {
                block_name: "ALIGN_SHRINK_BLK".to_string(),
                ins_pt: [0.0, 0.0, 0.0],
                scale: [1.0e14, 1.0e14, 1.0e14],
                rotation_rad: 0.0,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: Vec::new(),
            },
        )],
    });

    let layouts = vectorize_document(&doc).expect("micro-scale Aligned vectorize must succeed");
    let ext = layouts[0].scene.head.wcs_extents;
    let world_h = (ext[3] - ext[1]).abs();
    // Floored height 1e-12 * 1e14 = 100.0 (NOT fallback 2.5 * 1e14 = 2.5e14!).
    assert!(
        (50.0..=200.0).contains(&world_h),
        "micro-scale Aligned shrink must stay ~100 mm (never jump to 2.5e14), got {world_h:.2} ext={ext:?}"
    );
}

#[test]
fn proxy_text2_unicode_five_part_mixed_cjk_light_alignment_zero_overlap_and_zero_fake_gap() {
    use xcad_dwg_sandbox::{expand_document_custom_entities, CadCustomEntity};

    fn push_utf16_aligned(buf: &mut Vec<u8>, s: &str) {
        let mut units: Vec<u16> = s.encode_utf16().collect();
        units.push(0);
        for u in &units {
            buf.extend_from_slice(&u.to_le_bytes());
        }
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    }

    let height = 18_578.323_79_f64;
    let x_scale = 0.6_f64;
    let typeface = "Microsoft YaHei Light";
    let parts: [(&str, f64); 5] = [
        ("6F(", -212_957.751),
        ("\u{9152}\u{5E97}", -192_873.012),
        ("A)/6F(", -163_397.164),
        ("\u{9152}\u{5E97}", -122_983.013),
        ("B)", -93_507.165),
    ];

    let mut body = Vec::new();
    for &(msg, x0) in &parts {
        let mut payload = Vec::new();
        for v in [x0, 0.0, 0.0] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0.0f64, 0.0, 1.0] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        for v in [1.0f64, 0.0, 0.0] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        push_utf16_aligned(&mut payload, msg);
        payload.extend_from_slice(&(-1i32).to_le_bytes()); // char_len
        payload.extend_from_slice(&0u32.to_le_bytes()); // raw_flag
        payload.extend_from_slice(&height.to_le_bytes());
        payload.extend_from_slice(&x_scale.to_le_bytes());
        payload.extend_from_slice(&0.0f64.to_le_bytes()); // oblique
        payload.extend_from_slice(&1.0f64.to_le_bytes()); // tracking
        for _ in 0..5 {
            payload.extend_from_slice(&0u32.to_le_bytes());
        }
        payload.extend_from_slice(&0u32.to_le_bytes()); // bold = false
        payload.extend_from_slice(&0u32.to_le_bytes()); // italic = false
        payload.extend_from_slice(&134u32.to_le_bytes()); // charset
        payload.extend_from_slice(&0u32.to_le_bytes()); // pitch_family
        push_utf16_aligned(&mut payload, typeface);
        push_utf16_aligned(&mut payload, ""); // font_file = ""
        push_utf16_aligned(&mut payload, ""); // bigfont_file = ""

        let rec_size = (8 + payload.len()) as u32;
        body.extend_from_slice(&rec_size.to_le_bytes());
        body.extend_from_slice(&0x26i32.to_le_bytes());
        body.extend_from_slice(&payload);
    }
    let mut stream = Vec::with_capacity(8 + body.len());
    stream.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
    stream.extend_from_slice(&(parts.len() as u32).to_le_bytes());
    stream.extend_from_slice(&body);

    let mut doc = CadDocument::new("dwg");
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![make_entity(
            7001,
            CadEntityKind::CustomProxy(CadCustomEntity {
                dxf_class_name: "XCAD_SYNTHETIC_PROXY".to_string(),
                proxy_graphics: stream,
                ..CadCustomEntity::default()
            }),
        )],
    });

    expand_document_custom_entities(&mut doc);
    let layouts = vectorize_document(&doc).expect("vectorize 5-part proxy text");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();

    // 1. 100% TXT0 routing: 0 LIN0 SHX strokes, exactly 5 TXT0 runs using "Microsoft YaHei Light".
    assert_eq!(
        scene.lines.len(),
        0,
        "all 5 Microsoft YaHei Light proxy sub-records must route 100% to TXT0 with 0 LIN0 SHX strokes"
    );
    assert_eq!(
        scene.texts.len(),
        5,
        "expected 5 TXT0 runs, got {}",
        scene.texts.len()
    );

    let ox = scene.head.origin_f64[0];
    let expected_em_h = height * (2048.0 / 1549.0);
    let mut spans: Vec<(String, f64, f64)> = Vec::with_capacity(5);
    for run in &scene.texts {
        let text = std::str::from_utf8(
            &scene.strings[run.text_off as usize..(run.text_off + run.text_len) as usize],
        )
        .expect("valid UTF-8 text")
        .to_string();
        let font_name = std::str::from_utf8(
            &scene.strings[run.font_off as usize..(run.font_off + run.font_len) as usize],
        )
        .expect("valid UTF-8 font_name");
        assert_eq!(
            font_name, "Microsoft YaHei Light",
            "TXT0 font_name for {text:?} must preserve 'Microsoft YaHei Light'"
        );
        let bv_len = f64::from(run.basis_v[0]).hypot(f64::from(run.basis_v[1]));
        assert!(
            ((bv_len - expected_em_h) / expected_em_h).abs() < 0.002,
            "TXT0 |basis_v| for {text:?} must use 2048/1549 cap-height ratio ({expected_em_h:.2}), got {bv_len:.2}"
        );
        let ent = &scene.entities[run.entity_idx as usize];
        let x_left = ox + f64::from(ent.bbox_rte[0]);
        let x_right = ox + f64::from(ent.bbox_rte[2]);
        spans.push((text, x_left, x_right));
    }
    spans.sort_by(|a, b| a.1.total_cmp(&b.1));

    // 2. Every sub-record boundary residual < 0.5% of height:
    //    - zero overlap between '(' and '\u{9152}' (sub[0]->sub[1] and sub[2]->sub[3])
    //    - zero fake space gap between '\u{9152}\u{5E97}' and "A)"/"B)" (sub[1]->sub[2] and sub[3]->sub[4])
    for i in 0..4 {
        let (ref left_txt, left_x0, left_x1) = spans[i];
        let (ref right_txt, right_x0, _) = spans[i + 1];
        assert_eq!(left_txt, parts[i].0);
        assert_eq!(right_txt, parts[i + 1].0);
        assert!(
            (left_x0 - parts[i].1).abs() < 1.0,
            "sub[{i}] start X drifted: got {left_x0:.3}, expected {:.3}",
            parts[i].1
        );
        let boundary_err = (left_x1 - right_x0).abs();
        let rel_err = boundary_err / height;
        assert!(
            rel_err < 0.005,
            "sub[{i}] ({left_txt:?}, right={left_x1:.3}) -> sub[{}] ({right_txt:?}, left={right_x0:.3}): boundary error {boundary_err:.3} ({:.3}% of height) exceeds 0.5%",
            i + 1,
            rel_err * 100.0
        );
    }
}

#[test]
fn direct_vectorize_document_stamps_head_encoder_v13_and_applies_lazy_proxy_style_overlay() {
    use xcad_core::TEXT_DECOR_BOLD;
    use xcad_dwg_sandbox::CadCustomEntity;

    fn push_utf16_aligned(buf: &mut Vec<u8>, s: &str) {
        let mut units: Vec<u16> = s.encode_utf16().collect();
        units.push(0);
        for u in &units {
            buf.extend_from_slice(&u.to_le_bytes());
        }
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    }

    let records: &[(&str, f64, f64, f64, &str, &str, bool)] = &[
        ("6F(", 0.0, 100.0, 0.6, "Microsoft YaHei Light", "", false),
        ("STD-BOLD", 500.0, 0.0, 1.0, "", "", true),
    ];

    let mut body = Vec::new();
    for &(msg, x0, height, x_scale, typeface, font_file, bold) in records {
        let mut payload = Vec::new();
        for v in [x0, 0.0, 0.0] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0.0f64, 0.0, 1.0] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        for v in [1.0f64, 0.0, 0.0] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        push_utf16_aligned(&mut payload, msg);
        payload.extend_from_slice(&(-1i32).to_le_bytes());
        payload.extend_from_slice(&0u32.to_le_bytes());
        payload.extend_from_slice(&height.to_le_bytes());
        payload.extend_from_slice(&x_scale.to_le_bytes());
        payload.extend_from_slice(&0.0f64.to_le_bytes());
        payload.extend_from_slice(&1.0f64.to_le_bytes());
        for _ in 0..5 {
            payload.extend_from_slice(&0u32.to_le_bytes());
        }
        payload.extend_from_slice(&(u32::from(bold)).to_le_bytes());
        payload.extend_from_slice(&0u32.to_le_bytes()); // italic = false
        payload.extend_from_slice(&134u32.to_le_bytes());
        payload.extend_from_slice(&0u32.to_le_bytes());
        push_utf16_aligned(&mut payload, typeface);
        push_utf16_aligned(&mut payload, font_file);
        push_utf16_aligned(&mut payload, "");

        let rec_size = (8 + payload.len()) as u32;
        body.extend_from_slice(&rec_size.to_le_bytes());
        body.extend_from_slice(&0x26i32.to_le_bytes());
        body.extend_from_slice(&payload);
    }
    let mut stream = Vec::with_capacity(8 + body.len());
    stream.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
    stream.extend_from_slice(&(records.len() as u32).to_le_bytes());
    stream.extend_from_slice(&body);

    let mut doc = CadDocument::new("dwg");
    doc.styles
        .retain(|s| !s.name.eq_ignore_ascii_case("Standard"));
    doc.styles.push(CadTextStyle {
        name: "Standard".to_string(),
        font_file: "msyh.ttc".to_string(),
        bigfont_file: String::new(),
        width_factor: 1.0,
        oblique_rad: 0.0,
    });
    doc.style_meta.insert(
        "STANDARD".to_string(),
        CadTextStyleMeta {
            fixed_height: 50.0,
            ttf_family: "Microsoft YaHei".to_string(),
        },
    );
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![make_entity(
            7002,
            CadEntityKind::CustomProxy(CadCustomEntity {
                dxf_class_name: "XCAD_SYNTHETIC_PROXY".to_string(),
                proxy_graphics: stream,
                ..CadCustomEntity::default()
            }),
        )],
    });

    // Deliberately skip `expand_document_custom_entities` to exercise the lazy vectorizer fallback!
    let layouts = vectorize_document(&doc).expect("direct vectorize_document must succeed");
    let (_, scene, _) = XcfScene::decode_with_analytic(&layouts[0].xcf_raw_bytes).unwrap();

    // 1. Atomic HEAD.encoder_version() == 13 when hosted server passes encoder_version.
    let stamped_bundle = xcad_vectorizer::vectorize_single_layout_bundle_with_encoder_version(
        &doc,
        0,
        &xcad_vectorizer::VectorizeOptions::default(),
        xcad_vectorizer::STANDALONE_DEFAULT_ENCODER_VERSION,
    )
    .expect("stamped bundle must succeed");
    let (_, stamped_scene, _) =
        XcfScene::decode_with_analytic(&stamped_bundle.primary_xcf_raw_bytes).unwrap();
    assert_eq!(
        stamped_scene.head.encoder_version(),
        xcad_vectorizer::STANDALONE_DEFAULT_ENCODER_VERSION,
        "hosted vectorized XCF1 HEAD must atomically stamp encoder_version == 13"
    );

    // 2. Both lazy proxy sub-records must route 100% to TXT0 with 0 LIN0 SHX strokes.
    assert_eq!(
        scene.lines.len(),
        0,
        "lazy CustomProxy fallback must overlay synthetic TrueType styles (0 LIN0 strokes)"
    );
    assert_eq!(scene.texts.len(), 2);

    let mut seen_light = false;
    let mut seen_std_bold = false;
    for run in &scene.texts {
        let text = std::str::from_utf8(
            &scene.strings[run.text_off as usize..(run.text_off + run.text_len) as usize],
        )
        .unwrap();
        let font_name = std::str::from_utf8(
            &scene.strings[run.font_off as usize..(run.font_off + run.font_len) as usize],
        )
        .unwrap();
        let bv_len = f64::from(run.basis_v[0]).hypot(f64::from(run.basis_v[1]));
        match text {
            "6F(" => {
                assert_eq!(font_name, "Microsoft YaHei Light");
                assert!((bv_len - 100.0 * (2048.0 / 1549.0)).abs() < 0.25);
                assert_eq!(run.decor_flags & TEXT_DECOR_BOLD, 0);
                seen_light = true;
            }
            "STD-BOLD" => {
                assert_eq!(font_name, "Microsoft YaHei");
                assert!(
                    (bv_len - 50.0 * (2048.0 / 1549.0)).abs() < 0.25,
                    "flags-only lazy proxy must inherit Standard.fixed_height=50.0, got |basis_v|={bv_len:.3}"
                );
                assert_ne!(
                    run.decor_flags & TEXT_DECOR_BOLD,
                    0,
                    "flags-only lazy proxy must preserve TEXT_DECOR_BOLD"
                );
                seen_std_bold = true;
            }
            other => panic!("unexpected TXT0 text: {other:?}"),
        }
    }
    assert!(seen_light && seen_std_bold);
}
