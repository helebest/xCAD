//! Behavioral parity tests for DXF & DWG parser and IR extensions.
//!
//! Covers:
//! - `$XCLIPFRAME` and `SPATIAL_FILTER` (`INSERT` -> `ACAD_FILTER` -> `SPATIAL`,
//!   front/back clip distance handling, nested block inserts, synthetic handles,
//!   and `ACAD_XREC_ROUNDTRIP` inverted clip boundaries).
//! - `$MIRRTEXT`, `$ATTMODE` (`0`/`1`/`2` `ATTRIB` visibility), `$PEXTMIN`, `$PEXTMAX`.
//! - `STYLE` fixed height & TrueType family metadata, complex `LTYPE` elements,
//!   and per-vertex polyline widths.

use xcad_dwg_sandbox::dwg_wasi::decode_xdw1_stream;
use xcad_dwg_sandbox::dxf::parse_dxf_bytes;
use xcad_dwg_sandbox::ir::CadEntityKind;

fn minimal_dxf(
    header_vars: &str,
    tables: &str,
    blocks: &str,
    entities: &str,
    objects: &str,
) -> String {
    format!(
        "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1015\n{header_vars}0\nENDSEC\n\
         0\nSECTION\n2\nTABLES\n{tables}0\nENDSEC\n\
         0\nSECTION\n2\nBLOCKS\n{blocks}0\nENDSEC\n\
         0\nSECTION\n2\nENTITIES\n{entities}0\nENDSEC\n\
         0\nSECTION\n2\nOBJECTS\n{objects}0\nENDSEC\n\
         0\nEOF\n"
    )
}

fn mat_groups(code: i32, vals: &[f64; 12]) -> String {
    let mut s = String::new();
    for v in vals {
        s.push_str(&format!("{code}\n{v}\n"));
    }
    s
}

#[test]
fn dxf_xclip_spatial_filter_with_front_clip_and_nested_block_insert() {
    let inv_orig_blk = [
        0.5, 0.0, 0.0, -10.0, 0.0, 0.5, 0.0, -20.0, 0.0, 0.0, 1.0, 0.0,
    ];
    let to_clip = [1.0, 0.0, 0.0, 5.0, 0.0, 1.0, 0.0, -3.0, 0.0, 0.0, 1.0, 0.0];
    let inv_mat_dxf = mat_groups(40, &inv_orig_blk);
    let to_clip_dxf = mat_groups(40, &to_clip);

    // Block OUTER contains a nested INSERT (without an explicit group 5 handle) referencing INNER
    // and carrying its own spatial filter via {ACAD_XDICTIONARY -> 360 -> 201}.
    let blocks = "\
0\nBLOCK\n8\n0\n2\nINNER\n70\n0\n10\n0\n20\n0\n30\n0\n\
0\nLINE\n8\n0\n10\n0\n20\n0\n11\n100\n21\n0\n\
0\nENDBLK\n\
0\nBLOCK\n8\n0\n2\nOUTER\n70\n0\n10\n0\n20\n0\n30\n0\n\
0\nINSERT\n102\n{ACAD_XDICTIONARY\n360\n201\n102\n}\n8\n0\n2\nINNER\n10\n10\n20\n20\n30\n0\n\
0\nENDBLK\n";

    // Top-level INSERT with explicit handle 100 referencing OUTER with front_clip=1 (extra group 40!)
    let entities = "\
0\nINSERT\n5\n100\n102\n{ACAD_XDICTIONARY\n360\n101\n102\n}\n8\n0\n2\nOUTER\n10\n20\n20\n40\n30\n0\n";

    let objects = format!(
        "\
0\nDICTIONARY\n5\n101\n100\nAcDbDictionary\n3\nACAD_FILTER\n350\n102\n\
0\nDICTIONARY\n5\n102\n100\nAcDbDictionary\n3\nSPATIAL\n350\n103\n\
0\nSPATIAL_FILTER\n5\n103\n100\nAcDbFilter\n100\nAcDbSpatialFilter\n\
70\n2\n10\n0.0\n20\n0.0\n10\n50.0\n20\n30.0\n\
210\n0.0\n220\n0.0\n230\n1.0\n11\n0.0\n21\n0.0\n31\n0.0\n\
71\n1\n72\n1\n40\n999.0\n73\n1\n41\n-500.0\n\
{inv_mat_dxf}{to_clip_dxf}290\n0\n\
0\nDICTIONARY\n5\n201\n100\nAcDbDictionary\n3\nACAD_FILTER\n360\n202\n\
0\nDICTIONARY\n5\n202\n100\nAcDbDictionary\n3\nSPATIAL\n360\n203\n\
0\nSPATIAL_FILTER\n5\n203\n100\nAcDbFilter\n100\nAcDbSpatialFilter\n\
70\n3\n10\n1.0\n20\n2.0\n10\n11.0\n20\n2.0\n10\n6.0\n20\n12.0\n\
71\n1\n72\n0\n73\n0\n\
{inv_mat_dxf}{to_clip_dxf}290\n1\n"
    );

    let dxf = minimal_dxf("9\n$XCLIPFRAME\n280\n2\n", "", blocks, entities, &objects);
    let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF should parse");

    assert_eq!(doc.header.xclipframe, 2);

    // Top-level INSERT handle 0x100
    let sf_top = doc
        .insert_spatial_filters
        .get(&0x100)
        .expect("top-level INSERT 0x100 should have spatial filter");
    assert!(sf_top.clip_enabled);
    assert!(!sf_top.inverted);
    assert_eq!(sf_top.boundary, vec![[0.0, 0.0], [50.0, 30.0]]);
    // Verify front_clip_dist (999.0) was consumed and did NOT shift the 24 matrix values!
    assert_eq!(sf_top.inv_orig_blk_row12, inv_orig_blk);
    assert_eq!(sf_top.to_clip_row12, to_clip);

    // Nested INSERT inside OUTER lacked group 5 -> must receive synthetic handle >= 0xF000_0000_0000_0000
    let outer_blk = doc.blocks.get("OUTER").expect("OUTER block exists");
    let nested_ins = outer_blk
        .entities
        .iter()
        .find(|e| matches!(e.kind, CadEntityKind::Insert { .. }))
        .expect("nested INSERT exists");
    assert!(
        nested_ins.common.handle >= 0xF000_0000_0000_0000,
        "missing group 5 INSERT must receive synthetic monotonic handle, got {:#x}",
        nested_ins.common.handle
    );
    let sf_nested = doc
        .insert_spatial_filters
        .get(&nested_ins.common.handle)
        .expect("nested INSERT should resolve its spatial filter");
    assert!(sf_nested.clip_enabled);
    assert!(sf_nested.inverted);
    assert_eq!(
        sf_nested.boundary,
        vec![[1.0, 2.0], [11.0, 2.0], [6.0, 12.0]]
    );
    assert_eq!(sf_nested.inv_orig_blk_row12, inv_orig_blk);
    assert_eq!(sf_nested.to_clip_row12, to_clip);
}

#[test]
fn dxf_xclip_spatial_filter_xrecord_roundtrip_inverted_boundary() {
    let ident = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let ident_dxf = mat_groups(40, &ident);

    let blocks = "\
0\nBLOCK\n8\n0\n2\nBOX\n70\n0\n10\n0\n20\n0\n30\n0\n\
0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n10\n\
0\nENDBLK\n";
    let entities = "\
0\nINSERT\n5\n300\n102\n{ACAD_XDICTIONARY\n360\n301\n102\n}\n8\n0\n2\nBOX\n10\n0\n20\n0\n30\n0\n";

    // SPATIAL_FILTER stores a keyhole fallback boundary in DXF 10/20, while its extension
    // dictionary points to ACAD_XREC_ROUNDTRIP XRECORD encoding inverted=1 + true 4-pt boundary.
    let objects = format!(
        "\
0\nDICTIONARY\n5\n301\n100\nAcDbDictionary\n3\nACAD_FILTER\n350\n302\n\
0\nDICTIONARY\n5\n302\n100\nAcDbDictionary\n3\nSPATIAL\n350\n303\n\
0\nSPATIAL_FILTER\n5\n303\n102\n{{ACAD_XDICTIONARY\n360\n304\n102\n}}\n100\nAcDbFilter\n100\nAcDbSpatialFilter\n\
70\n2\n10\n-1000.0\n20\n-1000.0\n10\n1000.0\n20\n1000.0\n\
71\n1\n72\n0\n73\n0\n\
{ident_dxf}{ident_dxf}\
0\nDICTIONARY\n5\n304\n100\nAcDbDictionary\n3\nACAD_XREC_ROUNDTRIP\n350\n305\n\
0\nXRECORD\n5\n305\n100\nAcDbXrecord\n280\n1\n70\n1\n90\n4\n\
10\n10.0\n20\n10.0\n\
10\n40.0\n20\n10.0\n\
10\n40.0\n20\n40.0\n\
10\n10.0\n20\n40.0\n"
    );

    let dxf = minimal_dxf("", "", blocks, entities, &objects);
    let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF should parse");

    let sf = doc
        .insert_spatial_filters
        .get(&0x300)
        .expect("INSERT 0x300 should have spatial filter");
    assert!(sf.clip_enabled);
    assert!(
        sf.inverted,
        "ACAD_XREC_ROUNDTRIP flag=1 must set inverted=true"
    );
    assert_eq!(
        sf.boundary,
        vec![[10.0, 10.0], [40.0, 10.0], [40.0, 40.0], [10.0, 40.0]]
    );
}

#[test]
fn dxf_header_mirrtext_pext_and_attmode_modes_0_1_2() {
    let blk = "\
0\nBLOCK\n8\n0\n2\nTAGBLK\n70\n0\n10\n0\n20\n0\n30\n0\n\
0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n0\n\
0\nENDBLK\n";

    // An INSERT with 3 ATTRIBs:
    // 1) visible (70=0)
    // 2) flag-hidden (70=1, 60 absent)
    // 3) flag-hidden AND entity-invisible (70=1, 60=1)
    let ents = "\
0\nINSERT\n5\nA1\n8\n0\n66\n1\n2\nTAGBLK\n10\n0\n20\n0\n\
0\nATTRIB\n8\n0\n10\n1\n20\n1\n40\n3\n1\nVIS\n70\n0\n\
0\nATTRIB\n8\n0\n10\n1\n20\n5\n40\n3\n1\nFLAG_HID\n70\n1\n\
0\nATTRIB\n8\n0\n60\n1\n10\n1\n20\n9\n40\n3\n1\nENT_INV\n70\n1\n\
0\nSEQEND\n";

    // Case 1: $MIRRTEXT=1, $ATTMODE=0, valid $PEXTMIN/$PEXTMAX
    let h0 = "\
9\n$MIRRTEXT\n70\n1\n\
9\n$ATTMODE\n70\n0\n\
9\n$PEXTMIN\n10\n-10.0\n20\n-20.0\n30\n0.0\n\
9\n$PEXTMAX\n10\n420.0\n20\n297.0\n30\n0.0\n";
    let d0 = parse_dxf_bytes(minimal_dxf(h0, "", blk, ents, "").as_bytes()).unwrap();
    assert_eq!(d0.header.mirrtext, 1);
    assert_eq!(d0.header.attmode, 0);
    assert_eq!(d0.header.pextmin, Some([-10.0, -20.0, 0.0]));
    assert_eq!(d0.header.pextmax, Some([420.0, 297.0, 0.0]));
    match &d0.layouts[0].entities[0].kind {
        CadEntityKind::Insert { attribs, .. } => {
            assert!(attribs.is_empty(), "ATTMODE=0 must suppress all ATTRIBs");
        }
        other => panic!("expected Insert, got {other:?}"),
    }

    // Case 2: default $MIRRTEXT=0, $ATTMODE=1, inverted sentinel $PEXTMIN > $PEXTMAX -> None
    let h1 = "\
9\n$PEXTMIN\n10\n1e20\n20\n1e20\n30\n1e20\n\
9\n$PEXTMAX\n10\n-1e20\n20\n-1e20\n30\n-1e20\n";
    let d1 = parse_dxf_bytes(minimal_dxf(h1, "", blk, ents, "").as_bytes()).unwrap();
    assert_eq!(d1.header.mirrtext, 0);
    assert_eq!(d1.header.attmode, 1);
    assert_eq!(d1.header.pextmin, None);
    assert_eq!(d1.header.pextmax, None);
    match &d1.layouts[0].entities[0].kind {
        CadEntityKind::Insert { attribs, .. } => {
            assert_eq!(attribs.len(), 1, "ATTMODE=1 keeps only non-hidden ATTRIBs");
            match &attribs[0].kind {
                CadEntityKind::Text { raw_text, .. } => assert_eq!(raw_text, "VIS"),
                other => panic!("expected Text, got {other:?}"),
            }
        }
        other => panic!("expected Insert, got {other:?}"),
    }

    // Case 3: $ATTMODE=2 emits all ATTRIBs including flag-hidden with invisible=false unless 60=1
    let h2 = "9\n$ATTMODE\n70\n2\n";
    let d2 = parse_dxf_bytes(minimal_dxf(h2, "", blk, ents, "").as_bytes()).unwrap();
    assert_eq!(d2.header.attmode, 2);
    match &d2.layouts[0].entities[0].kind {
        CadEntityKind::Insert { attribs, .. } => {
            assert_eq!(attribs.len(), 3, "ATTMODE=2 must emit all 3 ATTRIBs");
            let summary: Vec<(&str, bool)> = attribs
                .iter()
                .map(|a| match &a.kind {
                    CadEntityKind::Text { raw_text, .. } => (raw_text.as_str(), a.common.invisible),
                    other => panic!("expected Text, got {other:?}"),
                })
                .collect();
            assert_eq!(
                summary,
                vec![("VIS", false), ("FLAG_HID", false), ("ENT_INV", true)]
            );
        }
        other => panic!("expected Insert, got {other:?}"),
    }
}

#[test]
fn dxf_style_meta_complex_ltype_and_per_vertex_polyline_widths() {
    // Note: LTYPE table precedes STYLE table in standard DXF! Style handle 55 must still resolve.
    let tables = "\
0\nTABLE\n2\nLTYPE\n\
0\nLTYPE\n2\nGasLine\n70\n0\n3\nGas line\n72\n65\n73\n3\n40\n12.0\n\
49\n5.0\n74\n0\n\
49\n-2.0\n74\n10\n75\n0\n340\n55\n46\n0.5\n50\n30.0\n44\n-1.5\n45\n-0.75\n9\nGAS\n\
49\n-5.0\n74\n0\n\
0\nENDTAB\n\
0\nTABLE\n2\nSTYLE\n\
0\nSTYLE\n5\n55\n2\nTtfNote\n70\n0\n40\n3.5\n41\n0.8\n50\n0.0\n3\nsimhei.ttf\n4\n\n\
1001\nACAD\n1000\nSimHei\n1071\n0\n\
0\nENDTAB\n";

    // 1) LWPOLYLINE without group 5 handle, with variable per-vertex start/end widths
    // 2) LWPOLYLINE with all zero widths -> must NOT appear in polyline_vertex_widths
    // 3) Legacy 2D POLYLINE + VERTEX with explicit handle 88 and per-vertex widths
    let entities = "\
0\nLWPOLYLINE\n8\n0\n70\n0\n90\n3\n\
10\n0.0\n20\n0.0\n40\n2.0\n41\n4.0\n\
10\n10.0\n20\n0.0\n40\n4.0\n41\n0.0\n\
10\n20.0\n20\n0.0\n\
0\nLWPOLYLINE\n5\n77\n8\n0\n70\n0\n90\n2\n\
10\n0.0\n20\n10.0\n\
10\n10.0\n20\n10.0\n\
0\nPOLYLINE\n5\n88\n8\n0\n66\n1\n70\n0\n40\n1.0\n41\n1.0\n\
0\nVERTEX\n8\n0\n10\n0.0\n20\n20.0\n40\n3.0\n41\n1.5\n\
0\nVERTEX\n8\n0\n10\n15.0\n20\n20.0\n\
0\nSEQEND\n";

    let dxf = minimal_dxf("", tables, "", entities, "");
    let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF should parse");

    // 1. STYLE metadata
    let sm = doc
        .style_meta
        .get("TTFNOTE")
        .expect("style_meta should contain uppercase TTFNOTE");
    assert!((sm.fixed_height - 3.5).abs() < 1e-9);
    assert_eq!(sm.ttf_family, "SimHei");

    // 2. Complex LTYPE (parallel Vec matching elements.len() == 3)
    let lt = doc
        .linetypes
        .iter()
        .find(|l| l.name.eq_ignore_ascii_case("GasLine"))
        .expect("GasLine linetype");
    assert_eq!(lt.elements.len(), 3);
    let complex = doc
        .linetype_complex_elements
        .get("GASLINE")
        .expect("linetype_complex_elements should contain uppercase GASLINE");
    assert_eq!(complex.len(), lt.elements.len());
    assert!(complex[0].is_none());
    assert!(complex[2].is_none());
    let c1 = complex[1].as_ref().expect("element 1 complex spec");
    assert_eq!(c1.shape_number, 0);
    assert_eq!(c1.style_name, "TtfNote");
    assert!((c1.scale - 0.5).abs() < 1e-9);
    assert!((c1.rotation_rad - 30.0_f64.to_radians()).abs() < 1e-9);
    assert!((c1.offset_x - (-1.5)).abs() < 1e-9);
    assert!((c1.offset_y - (-0.75)).abs() < 1e-9);
    assert_eq!(c1.text, "GAS");

    // 3. Per-vertex polyline widths
    let model = &doc.layouts[0].entities;
    assert_eq!(model.len(), 3);
    let lw_handle = model[0].common.handle;
    assert!(
        lw_handle >= 0xF000_0000_0000_0000,
        "LWPOLYLINE lacking group 5 with non-zero widths must get synthetic handle, got {lw_handle:#x}"
    );
    assert_eq!(
        doc.polyline_vertex_widths.get(&lw_handle),
        Some(&vec![[2.0, 4.0], [4.0, 0.0], [0.0, 0.0]])
    );
    assert!(
        !doc.polyline_vertex_widths.contains_key(&0x77),
        "zero-width LWPOLYLINE must not populate polyline_vertex_widths"
    );
    assert_eq!(
        doc.polyline_vertex_widths.get(&0x88),
        Some(&vec![[3.0, 1.5], [1.0, 1.0]])
    );
}

#[test]
fn xdw_v5_decodes_header_vars_style_meta_complex_ltype_widths_and_spatial_filter() {
    let mut buf = Vec::new();
    let push_str = |b: &mut Vec<u8>, s: &str| {
        b.push(1); // UTF-8
        b.extend_from_slice(&(s.len() as u32).to_le_bytes());
        b.extend_from_slice(s.as_bytes());
    };

    // Magic & XDW version 5
    buf.extend_from_slice(b"XDW1");
    buf.extend_from_slice(&5u16.to_le_bytes());
    buf.extend_from_slice(&27u16.to_le_bytes()); // R2007
    buf.extend_from_slice(&30u16.to_le_bytes()); // codepage
    buf.push(1); // is_r2007
    buf.push(1); // psltscale
    buf.push(1); // measurement
    buf.push(0); // reserved
    buf.extend_from_slice(&4u16.to_le_bytes()); // ins_units (mm)
    buf.extend_from_slice(&1.0f64.to_le_bytes()); // ltscale
    for v in [0.0f64, 0.0, 0.0, 100.0, 100.0, 0.0] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    push_str(&mut buf, "ANSI_936");

    // XDW v5 header additions: mirrtext, xclipframe, attmode, pextmin, pextmax
    buf.push(1); // mirrtext
    buf.push(2); // xclipframe
    buf.push(2); // attmode
    for v in [-5.0f64, -10.0, 0.0, 297.0, 210.0, 0.0] {
        buf.extend_from_slice(&v.to_le_bytes());
    }

    // 1. Layers (0 -> defaults "0")
    buf.extend_from_slice(&0u32.to_le_bytes());

    // 2. Linetypes (1 complex linetype with 2 dashes)
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&0x20u64.to_le_bytes());
    push_str(&mut buf, "HotWater");
    buf.extend_from_slice(&10.0f64.to_le_bytes());
    buf.extend_from_slice(&2u32.to_le_bytes());
    // Dash 0: plain solid dash
    buf.extend_from_slice(&5.0f64.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.push(0); // has_complex = 0
                 // Dash 1: complex text dash (rotation already radians in DWG!)
    buf.extend_from_slice(&(-5.0f64).to_le_bytes());
    buf.extend_from_slice(&10u16.to_le_bytes()); // text + upright
    buf.push(1); // has_complex = 1
    buf.extend_from_slice(&0u16.to_le_bytes()); // shape_number
    push_str(&mut buf, "NoteStyle");
    buf.extend_from_slice(&0.75f64.to_le_bytes()); // scale
    buf.extend_from_slice(&std::f64::consts::FRAC_PI_6.to_le_bytes()); // rotation_rad
    buf.extend_from_slice(&(-1.0f64).to_le_bytes()); // offset_x
    buf.extend_from_slice(&(-0.5f64).to_le_bytes()); // offset_y
    push_str(&mut buf, "HW");

    // 3. Text Styles (1 style with fixed_height + ttf_family)
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&0x30u64.to_le_bytes());
    push_str(&mut buf, "NoteStyle");
    push_str(&mut buf, "simsun.ttc");
    push_str(&mut buf, "");
    buf.extend_from_slice(&0.8f64.to_le_bytes()); // width_factor
    buf.extend_from_slice(&0.0f64.to_le_bytes()); // oblique_rad
    buf.extend_from_slice(&4.0f64.to_le_bytes()); // fixed_height (v5)
    push_str(&mut buf, "SimSun"); // ttf_family (v5)

    // 4. Symbol table orders (empty -> auto fallback)
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    // 5. IMAGEDEFs (0)
    buf.extend_from_slice(&0u32.to_le_bytes());

    // 6. Blocks (1: *Model_Space with 1 LWPOLYLINE carrying per-vertex widths)
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&0x1Fu64.to_le_bytes());
    push_str(&mut buf, "*Model_Space");
    for _ in 0..3 {
        buf.extend_from_slice(&0.0f64.to_le_bytes());
    }
    buf.push(1); // is_layout
    push_str(&mut buf, "Model");
    buf.push(0); // is_paper
    buf.extend_from_slice(&0i16.to_le_bytes());
    buf.extend_from_slice(&1u32.to_le_bytes()); // 1 entity
                                                // ENT_LWPOLYLINE (kind=2), handle=0x500
    buf.push(2);
    buf.extend_from_slice(&0x500u64.to_le_bytes());
    push_str(&mut buf, "0");
    push_str(&mut buf, "BYLAYER");
    buf.extend_from_slice(&256i16.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.push(255);
    buf.extend_from_slice(&(-1i16).to_le_bytes());
    buf.extend_from_slice(&1.0f64.to_le_bytes());
    buf.push(0); // invisible
    for v in [0.0f64, 0.0, 1.0] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    buf.extend_from_slice(&0u16.to_le_bytes()); // flag
    buf.extend_from_slice(&0.0f64.to_le_bytes()); // elevation
    buf.extend_from_slice(&0.0f64.to_le_bytes()); // const_width
    buf.extend_from_slice(&2u32.to_le_bytes()); // 2 verts
    for v in [0.0f64, 0.0, 0.0, 10.0, 0.0, 0.0] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    // v5 per-vertex widths
    buf.push(1); // has_widths
    for v in [1.5f64, 3.0, 3.0, 0.5] {
        buf.extend_from_slice(&v.to_le_bytes());
    }

    // 7. XDW v5 insert_spatial_filters (1 entry for INSERT handle 0x900)
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&0x900u64.to_le_bytes());
    buf.push(1); // clip_enabled
    buf.push(1); // inverted
    buf.extend_from_slice(&2u32.to_le_bytes()); // 2 boundary points
    for v in [0.0f64, 0.0, 50.0, 25.0] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    let inv_mat = [
        1.0f64, 0.0, 0.0, -5.0, 0.0, 1.0, 0.0, -6.0, 0.0, 0.0, 1.0, 0.0,
    ];
    let to_clip = [
        2.0f64, 0.0, 0.0, 1.0, 0.0, 2.0, 0.0, 2.0, 0.0, 0.0, 1.0, 0.0,
    ];
    for v in inv_mat {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    for v in to_clip {
        buf.extend_from_slice(&v.to_le_bytes());
    }

    let doc = decode_xdw1_stream(&buf, "AC1021").expect("XDW v5 stream must decode");
    assert_eq!(doc.header.mirrtext, 1);
    assert_eq!(doc.header.xclipframe, 2);
    assert_eq!(doc.header.attmode, 2);
    assert_eq!(doc.header.pextmin, Some([-5.0, -10.0, 0.0]));
    assert_eq!(doc.header.pextmax, Some([297.0, 210.0, 0.0]));

    let sm = doc.style_meta.get("NOTESTYLE").expect("NOTESTYLE meta");
    assert!((sm.fixed_height - 4.0).abs() < 1e-9);
    assert_eq!(sm.ttf_family, "SimSun");

    let ce = doc
        .linetype_complex_elements
        .get("HOTWATER")
        .expect("HOTWATER complex elements");
    assert_eq!(ce.len(), 2);
    assert!(ce[0].is_none());
    let c1 = ce[1].as_ref().expect("dash 1 complex element");
    assert_eq!(c1.style_name, "NoteStyle");
    assert!((c1.scale - 0.75).abs() < 1e-9);
    assert!((c1.rotation_rad - std::f64::consts::FRAC_PI_6).abs() < 1e-9);
    assert!((c1.offset_x - (-1.0)).abs() < 1e-9);
    assert!((c1.offset_y - (-0.5)).abs() < 1e-9);
    assert_eq!(c1.text, "HW");

    assert_eq!(
        doc.polyline_vertex_widths.get(&0x500),
        Some(&vec![[1.5, 3.0], [3.0, 0.5]])
    );

    let sf = doc
        .insert_spatial_filters
        .get(&0x900)
        .expect("spatial filter for 0x900");
    assert!(sf.clip_enabled);
    assert!(sf.inverted);
    assert_eq!(sf.boundary, vec![[0.0, 0.0], [50.0, 25.0]]);
    assert_eq!(sf.inv_orig_blk_row12, inv_mat);
    assert_eq!(sf.to_clip_row12, to_clip);
}

#[test]
fn real_wasi_xdw_v5_parses_dwg_fixtures_with_valid_header_and_metadata() {
    use std::path::Path;
    use xcad_dwg_sandbox::dwg_wasi::decode_xdw1_stream;
    use xcad_dwg_sandbox::{DwgSandboxConfig, WasiDwgSandbox};

    let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    let sandbox = WasiDwgSandbox::new(DwgSandboxConfig::default());

    for name in ["sample_r2000_cp936.dwg", "sample_r2000_paper_vp.dwg"] {
        let bytes = std::fs::read(fixtures_dir.join(name))
            .unwrap_or_else(|e| panic!("failed to read {name}: {e}"));
        let xdw = sandbox
            .parse_dwg_to_xdw_stream(&bytes)
            .unwrap_or_else(|e| panic!("WASI XDW stream generation failed for {name}: {e}"));
        assert!(xdw.len() >= 16, "{name}: XDW stream unexpectedly short");
        assert_eq!(&xdw[0..4], b"XDW1", "{name}: expected XDW1 magic");
        let stream_version = u16::from_le_bytes([xdw[4], xdw[5]]);
        assert_eq!(
            stream_version, 5,
            "{name}: real libredwg_wasi.wasm must emit XDW v5 (stale v4 wasm rejected)"
        );

        let ver = std::str::from_utf8(&bytes[0..6]).unwrap_or("AC1015");
        let doc = decode_xdw1_stream(&xdw, ver)
            .unwrap_or_else(|e| panic!("XDW v5 decode failed for {name}: {e}"));
        assert_eq!(doc.source_format, "dwg");
        assert!(doc.header.attmode <= 2, "{name}: attmode out of range");
        assert!(doc.header.mirrtext <= 1, "{name}: mirrtext out of range");
        assert!(!doc.layouts.is_empty(), "{name}: expected layouts");
    }
}

#[test]
fn dxf_xclip_acad_invertedclip_roundtrip_102_section_excludes_compare_points() {
    // Real AutoCAD ACAD_XREC_ROUNDTRIP XRECORD uses `280=1` (no `70=1` tag) and
    // named `102` section `ACAD_INVERTEDCLIP_ROUNDTRIP`, followed by
    // `102` `ACAD_INVERTEDCLIP_ROUNDTRIP_COMPARE` whose points must NOT be mixed in.
    // Also includes `{ACAD_REACTORS` before `AcDbXrecord` to ensure pre-AcDbXrecord
    // `102` reactor markers do not interfere with XRECORD section parsing.
    let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$XCLIPFRAME\r\n280\r\n1\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n2\r\nHOLE_BLK\r\n10\r\n0.0\r\n20\r\n0.0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n100.0\r\n21\r\n100.0\r\n\
0\r\nENDBLK\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nINSERT\r\n5\r\n400\r\n\
102\r\n{ACAD_XDICTIONARY\r\n360\r\n401\r\n102\r\n}\r\n\
100\r\nAcDbEntity\r\n8\r\n0\r\n100\r\nAcDbBlockReference\r\n\
2\r\nHOLE_BLK\r\n10\r\n0.0\r\n20\r\n0.0\r\n\
0\r\nINSERT\r\n5\r\n410\r\n\
102\r\n{ACAD_XDICTIONARY\r\n360\r\n411\r\n102\r\n}\r\n\
100\r\nAcDbEntity\r\n8\r\n0\r\n100\r\nAcDbBlockReference\r\n\
2\r\nHOLE_BLK\r\n10\r\n200.0\r\n20\r\n0.0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
0\r\nDICTIONARY\r\n5\r\n401\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n360\r\n402\r\n\
0\r\nDICTIONARY\r\n5\r\n402\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n360\r\n403\r\n\
0\r\nSPATIAL_FILTER\r\n5\r\n403\r\n\
102\r\n{ACAD_XDICTIONARY\r\n360\r\n404\r\n102\r\n}\r\n\
100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n\
70\r\n4\r\n\
10\r\n0.0\r\n20\r\n0.0\r\n\
10\r\n100.0\r\n20\r\n0.0\r\n\
10\r\n100.0\r\n20\r\n100.0\r\n\
10\r\n0.0\r\n20\r\n100.0\r\n\
71\r\n1\r\n72\r\n0\r\n73\r\n0\r\n\
0\r\nDICTIONARY\r\n5\r\n404\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_XREC_ROUNDTRIP\r\n360\r\n405\r\n\
0\r\nXRECORD\r\n5\r\n405\r\n\
102\r\n{ACAD_REACTORS\r\n330\r\n404\r\n102\r\n}\r\n\
100\r\nAcDbXrecord\r\n\
280\r\n1\r\n\
102\r\nACAD_INVERTEDCLIP_ROUNDTRIP\r\n\
10\r\n15.0\r\n20\r\n15.0\r\n30\r\n0.0\r\n\
10\r\n85.0\r\n20\r\n15.0\r\n30\r\n0.0\r\n\
10\r\n85.0\r\n20\r\n85.0\r\n30\r\n0.0\r\n\
10\r\n15.0\r\n20\r\n85.0\r\n30\r\n0.0\r\n\
102\r\nACAD_INVERTEDCLIP_ROUNDTRIP_COMPARE\r\n\
10\r\n999.0\r\n20\r\n999.0\r\n30\r\n0.0\r\n\
10\r\n888.0\r\n20\r\n888.0\r\n30\r\n0.0\r\n\
0\r\nDICTIONARY\r\n5\r\n411\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n360\r\n412\r\n\
0\r\nDICTIONARY\r\n5\r\n412\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n360\r\n413\r\n\
0\r\nSPATIAL_FILTER\r\n5\r\n413\r\n\
102\r\n{ACAD_XDICTIONARY\r\n360\r\n414\r\n102\r\n}\r\n\
100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n\
70\r\n2\r\n10\r\n0.0\r\n20\r\n0.0\r\n10\r\n50.0\r\n20\r\n50.0\r\n\
71\r\n1\r\n72\r\n0\r\n73\r\n0\r\n\
0\r\nDICTIONARY\r\n5\r\n414\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_XREC_ROUNDTRIP\r\n360\r\n415\r\n\
0\r\nXRECORD\r\n5\r\n415\r\n\
100\r\nAcDbXrecord\r\n\
280\r\n1\r\n\
102\r\nACAD_OTHER_ROUNDTRIP\r\n\
10\r\n777.0\r\n20\r\n777.0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
    let sf_inv = doc
        .insert_spatial_filters
        .get(&0x400)
        .expect("spatial filter for 0x400 must exist");
    assert!(sf_inv.clip_enabled);
    assert!(
        sf_inv.inverted,
        "ACAD_INVERTEDCLIP_ROUNDTRIP 102 section must set inverted=true even without 70=1"
    );
    assert_eq!(
        sf_inv.boundary,
        vec![[15.0, 15.0], [85.0, 15.0], [85.0, 85.0], [15.0, 85.0]],
        "boundary must come strictly from ACAD_INVERTEDCLIP_ROUNDTRIP and exclude COMPARE points"
    );

    let sf_other = doc
        .insert_spatial_filters
        .get(&0x410)
        .expect("spatial filter for 0x410 must exist");
    assert!(
        !sf_other.inverted,
        "unrelated 102 section must not trigger inverted=true"
    );
    assert_eq!(sf_other.boundary, vec![[0.0, 0.0], [50.0, 50.0]]);
}

#[test]
fn dxf_xclip_spatial_filter_back_clip_as_group_40_and_group_41() {
    // INSERT 500: front_clip (72=1, 40=5.0) + back_clip as group 40 (73=1, 40=-5.0)
    // INSERT 510: no front_clip (72=0) + back_clip as group 40 (73=1, 40=-12.0)
    // INSERT 520: front_clip (72=1, 40=3.0) + back_clip as standard group 41 (73=1, 41=-9.0)
    let inv_mat: [f64; 12] = [2.0, 0.0, 0.0, 10.0, 0.0, 2.0, 0.0, 20.0, 0.0, 0.0, 1.0, 0.0];
    let to_clip: [f64; 12] = [
        0.5, 0.0, 0.0, -5.0, 0.0, 0.5, 0.0, -10.0, 0.0, 0.0, 1.0, 0.0,
    ];
    let mut mat_dxf = String::new();
    for v in inv_mat.iter().chain(to_clip.iter()) {
        mat_dxf.push_str(&format!("40\r\n{v}\r\n"));
    }

    let dxf = format!(
        "\
0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$XCLIPFRAME\r\n280\r\n2\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n2\r\nBC_BLK\r\n10\r\n0.0\r\n20\r\n0.0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n10.0\r\n21\r\n10.0\r\n\
0\r\nENDBLK\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nINSERT\r\n5\r\n500\r\n102\r\n{{ACAD_XDICTIONARY\r\n360\r\n501\r\n102\r\n}}\r\n\
100\r\nAcDbEntity\r\n8\r\n0\r\n100\r\nAcDbBlockReference\r\n2\r\nBC_BLK\r\n10\r\n0.0\r\n20\r\n0.0\r\n\
0\r\nINSERT\r\n5\r\n510\r\n102\r\n{{ACAD_XDICTIONARY\r\n360\r\n511\r\n102\r\n}}\r\n\
100\r\nAcDbEntity\r\n8\r\n0\r\n100\r\nAcDbBlockReference\r\n2\r\nBC_BLK\r\n10\r\n50.0\r\n20\r\n0.0\r\n\
0\r\nINSERT\r\n5\r\n520\r\n102\r\n{{ACAD_XDICTIONARY\r\n360\r\n521\r\n102\r\n}}\r\n\
100\r\nAcDbEntity\r\n8\r\n0\r\n100\r\nAcDbBlockReference\r\n2\r\nBC_BLK\r\n10\r\n100.0\r\n20\r\n0.0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
0\r\nDICTIONARY\r\n5\r\n501\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n360\r\n502\r\n\
0\r\nDICTIONARY\r\n5\r\n502\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n360\r\n503\r\n\
0\r\nSPATIAL_FILTER\r\n5\r\n503\r\n100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n\
70\r\n2\r\n10\r\n1.0\r\n20\r\n2.0\r\n10\r\n9.0\r\n20\r\n8.0\r\n\
71\r\n1\r\n72\r\n1\r\n40\r\n5.0\r\n73\r\n1\r\n40\r\n-5.0\r\n{mat_dxf}\
0\r\nDICTIONARY\r\n5\r\n511\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n360\r\n512\r\n\
0\r\nDICTIONARY\r\n5\r\n512\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n360\r\n513\r\n\
0\r\nSPATIAL_FILTER\r\n5\r\n513\r\n100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n\
70\r\n2\r\n10\r\n1.0\r\n20\r\n2.0\r\n10\r\n9.0\r\n20\r\n8.0\r\n\
71\r\n1\r\n72\r\n0\r\n73\r\n1\r\n40\r\n-12.0\r\n{mat_dxf}\
0\r\nDICTIONARY\r\n5\r\n521\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n360\r\n522\r\n\
0\r\nDICTIONARY\r\n5\r\n522\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n360\r\n523\r\n\
0\r\nSPATIAL_FILTER\r\n5\r\n523\r\n100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n\
70\r\n2\r\n10\r\n1.0\r\n20\r\n2.0\r\n10\r\n9.0\r\n20\r\n8.0\r\n\
71\r\n1\r\n72\r\n1\r\n40\r\n3.0\r\n73\r\n1\r\n41\r\n-9.0\r\n{mat_dxf}\
0\r\nENDSEC\r\n0\r\nEOF\r\n"
    );

    let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
    for handle in [0x500u64, 0x510u64, 0x520u64] {
        let sf = doc
            .insert_spatial_filters
            .get(&handle)
            .unwrap_or_else(|| panic!("spatial filter for 0x{handle:x} must exist"));
        assert!(sf.clip_enabled);
        assert_eq!(sf.boundary, vec![[1.0, 2.0], [9.0, 8.0]]);
        assert_eq!(
            sf.inv_orig_blk_row12, inv_mat,
            "handle 0x{handle:x}: inv_orig_blk_row12 must not shift"
        );
        assert_eq!(
            sf.to_clip_row12, to_clip,
            "handle 0x{handle:x}: to_clip_row12 must not shift"
        );
    }
}

#[test]
fn spatial_filter_total_vertex_budget_caps_shared_dxf_and_xdw_v5_filters() {
    use xcad_dwg_sandbox::dwg_wasi::decode_xdw1_stream;

    // 1. DXF: 100 INSERTs all pointing at one shared 4,000-vertex SPATIAL_FILTER
    //    (would expand to 400,000 vertices without the cumulative 250,000 cap).
    let verts_per_filter = 4_000usize;
    let insert_count = 100usize;
    let mut dxf = String::with_capacity(256 * 1024);
    dxf.push_str(
        "\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n2\r\nBIG_CLIP_BLK\r\n10\r\n0.0\r\n20\r\n0.0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n10.0\r\n21\r\n10.0\r\n\
0\r\nENDBLK\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n",
    );
    for i in 0..insert_count {
        let h = 0x1000 + i;
        dxf.push_str(&format!(
            "0\r\nINSERT\r\n5\r\n{h:X}\r\n\
102\r\n{{ACAD_XDICTIONARY\r\n360\r\n9001\r\n102\r\n}}\r\n\
100\r\nAcDbEntity\r\n8\r\n0\r\n100\r\nAcDbBlockReference\r\n\
2\r\nBIG_CLIP_BLK\r\n10\r\n0.0\r\n20\r\n0.0\r\n"
        ));
    }
    dxf.push_str(
        "\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
0\r\nDICTIONARY\r\n5\r\n9001\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n360\r\n9002\r\n\
0\r\nDICTIONARY\r\n5\r\n9002\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n360\r\n9003\r\n\
0\r\nSPATIAL_FILTER\r\n5\r\n9003\r\n100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n",
    );
    dxf.push_str(&format!("70\r\n{verts_per_filter}\r\n"));
    for v in 0..verts_per_filter {
        dxf.push_str(&format!("10\r\n{v}.0\r\n20\r\n1.0\r\n"));
    }
    dxf.push_str("71\r\n1\r\n72\r\n0\r\n73\r\n0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n");

    let dxf_doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
    let dxf_total_verts: usize = dxf_doc
        .insert_spatial_filters
        .values()
        .map(|sf| sf.boundary.len())
        .sum();
    assert!(
        dxf_total_verts <= 250_000,
        "DXF total spatial filter vertices ({dxf_total_verts}) exceeded 250,000 cap"
    );
    assert_eq!(
        dxf_doc.insert_spatial_filters.len(),
        250_000 / verts_per_filter,
        "DXF should accept exactly 62 filters (248,000 verts) before halting at cap"
    );

    // 2. XDW v5: 100 spatial filter records with 4,000 vertices each.
    let mut s = Vec::with_capacity(64 * 1024);
    s.extend_from_slice(b"XDW1");
    s.extend_from_slice(&5u16.to_le_bytes()); // version 5
    s.extend_from_slice(&23u16.to_le_bytes()); // R2000
    s.extend_from_slice(&30u16.to_le_bytes());
    s.push(0); // is_r2007_plus
    s.push(1); // psltscale
    s.push(1); // measurement
    s.push(0); // reserved
    s.extend_from_slice(&4u16.to_le_bytes()); // insunits
    s.extend_from_slice(&1.0f64.to_le_bytes()); // ltscale
    for _ in 0..6 {
        s.extend_from_slice(&0.0f64.to_le_bytes()); // extmin/extmax
    }
    s.push(1); // dwgcodepage utf8 empty
    s.extend_from_slice(&0u32.to_le_bytes());
    // v5 header extensions
    s.push(0); // mirrtext
    s.push(0); // xclipframe
    s.push(1); // attmode
    for _ in 0..6 {
        s.extend_from_slice(&0.0f64.to_le_bytes()); // pextmin/pextmax
    }
    // Sections 1..6 empty: layers, linetypes, styles, layer_order, ltype_order, imagedefs, blocks
    for _ in 0..7 {
        s.extend_from_slice(&0u32.to_le_bytes());
    }
    // Section 7: 100 spatial filters * 4,000 verts each
    let ident: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    s.extend_from_slice(&(insert_count as u32).to_le_bytes());
    for i in 0..insert_count {
        s.extend_from_slice(&((0x2000 + i) as u64).to_le_bytes());
        s.push(1); // clip_enabled
        s.push(0); // inverted
        s.extend_from_slice(&(verts_per_filter as u32).to_le_bytes());
        for v in 0..verts_per_filter {
            s.extend_from_slice(&(v as f64).to_le_bytes());
            s.extend_from_slice(&1.0f64.to_le_bytes());
        }
        for val in ident.iter().chain(ident.iter()) {
            s.extend_from_slice(&val.to_le_bytes());
        }
    }

    let xdw_doc = decode_xdw1_stream(&s, "AC1015").expect("XDW v5 decode must succeed");
    let xdw_total_verts: usize = xdw_doc
        .insert_spatial_filters
        .values()
        .map(|sf| sf.boundary.len())
        .sum();
    assert!(
        xdw_total_verts <= 250_000,
        "XDW v5 total spatial filter vertices ({xdw_total_verts}) exceeded 250,000 cap"
    );
    assert_eq!(
        xdw_doc.insert_spatial_filters.len(),
        250_000 / verts_per_filter,
        "XDW v5 should accept exactly 62 filters (248,000 verts) before halting at cap"
    );
}
