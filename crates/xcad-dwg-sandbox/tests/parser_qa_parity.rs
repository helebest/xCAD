//! Behavioral parity tests for DXF & DWG parser and IR extensions.
//!
//! Covers:
//! - `$XCLIPFRAME` and `SPATIAL_FILTER` (`INSERT` -> `ACAD_FILTER` -> `SPATIAL`,
//!   front/back clip distance handling, nested block inserts, synthetic handles,
//!   and `ACAD_XREC_ROUNDTRIP` inverted clip boundaries).
//! - `$MIRRTEXT`, `$ATTMODE` (`0`/`1`/`2` `ATTRIB` visibility), `$PEXTMIN`, `$PEXTMAX`.
//! - `STYLE` fixed height & TrueType family metadata, complex `LTYPE` elements,
//!   and per-vertex polyline widths.

use xcad_dwg_sandbox::dwg::{collect_bounded_spatial_filters, parse_dwg_bytes, DwgSandboxConfig};
use xcad_dwg_sandbox::dxf::parse_dxf_bytes;
use xcad_dwg_sandbox::ir::{CadEntityKind, CadSpatialFilter};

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
fn pure_rust_dwg_reader_parses_dwg_fixtures_with_valid_header_and_metadata() {
    use std::path::Path;

    let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    let cfg = DwgSandboxConfig::default();

    for name in ["sample_r2000_cp936.dwg", "sample_r2000_paper_vp.dwg"] {
        let bytes = std::fs::read(fixtures_dir.join(name))
            .unwrap_or_else(|e| panic!("failed to read {name}: {e}"));
        let doc = parse_dwg_bytes(&bytes, &cfg)
            .unwrap_or_else(|e| panic!("pure-Rust DWG decode failed for {name}: {e}"));
        assert_eq!(doc.source_format, "dwg");
        assert_eq!(doc.header.version, "AC1015");
        assert!(doc.header.attmode <= 2, "{name}: attmode out of range");
        assert!(doc.header.mirrtext <= 1, "{name}: mirrtext out of range");
        assert!(!doc.layouts.is_empty(), "{name}: expected layouts");
        assert!(!doc.layers.is_empty(), "{name}: expected layers");
        assert!(
            !doc.layer_table_order.is_empty(),
            "{name}: expected layer table order"
        );
        assert!(
            doc.linetype_table_order.len() >= 2
                && doc.linetype_table_order[0].eq_ignore_ascii_case("BYBLOCK")
                && doc.linetype_table_order[1].eq_ignore_ascii_case("BYLAYER"),
            "{name}: linetype_table_order must preserve BYBLOCK/BYLAYER prefix"
        );
    }
}

#[test]
fn pure_rust_dwg_reader_enforces_object_and_version_guardrails() {
    use std::path::Path;
    use xcad_dwg_sandbox::SandboxError;

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sample_r2000_cp936.dwg");
    let bytes = std::fs::read(&fixture).expect("read fixture");
    let tiny_cfg = DwgSandboxConfig {
        max_objects: 2,
        ..DwgSandboxConfig::default()
    };
    assert!(matches!(
        parse_dwg_bytes(&bytes, &tiny_cfg),
        Err(SandboxError::MemoryLimitExceeded(_))
    ));
    assert!(matches!(
        parse_dwg_bytes(b"AC1021\x00\x00\x00\x00", &DwgSandboxConfig::default()),
        Err(SandboxError::UnsupportedFormat(_))
    ));

    // Zero timeout must fail deterministically with SandboxError::Timeout.
    let zero_timeout_cfg = DwgSandboxConfig {
        timeout: std::time::Duration::ZERO,
        ..DwgSandboxConfig::default()
    };
    assert!(matches!(
        parse_dwg_bytes(&bytes, &zero_timeout_cfg),
        Err(SandboxError::Timeout(_))
    ));

    // Tiny memory budget on R2000 must fail with SandboxError::MemoryLimitExceeded.
    let tiny_mem_cfg = DwgSandboxConfig {
        max_memory_bytes: 128,
        ..DwgSandboxConfig::default()
    };
    assert!(matches!(
        parse_dwg_bytes(&bytes, &tiny_mem_cfg),
        Err(SandboxError::MemoryLimitExceeded(_))
    ));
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
fn spatial_filter_total_vertex_budget_caps_shared_dxf_and_dwg_filters() {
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

    // 2. Native DWG collector: 100 spatial filter records with 4,000 vertices each.
    let ident: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let boundary: Vec<[f64; 2]> = (0..verts_per_filter).map(|v| [v as f64, 1.0]).collect();
    let entries = (0..insert_count).map(|i| {
        (
            (0x2000 + i) as u64,
            CadSpatialFilter {
                boundary: boundary.clone(),
                clip_enabled: true,
                inverted: false,
                inv_orig_blk_row12: ident,
                to_clip_row12: ident,
            },
        )
    });
    let mut dwg_filters = std::collections::BTreeMap::new();
    collect_bounded_spatial_filters(entries, &mut dwg_filters);
    let dwg_total_verts: usize = dwg_filters.values().map(|sf| sf.boundary.len()).sum();
    assert!(
        dwg_total_verts <= 250_000,
        "DWG total spatial filter vertices ({dwg_total_verts}) exceeded 250,000 cap"
    );
    assert_eq!(
        dwg_filters.len(),
        250_000 / verts_per_filter,
        "DWG should accept exactly 62 filters (248,000 verts) before halting at cap"
    );
}

#[test]
fn pure_rust_dwg_r2010_value_level_metadata_and_spatial_filter_parity() {
    use xcad_dwg_sandbox::dwg::container_r2004::unmask_r2004_header;
    use xcad_dwg_sandbox::{CadEntityKind, SandboxError};

    struct Bw {
        buf: Vec<u8>,
        bits: usize,
    }
    impl Bw {
        fn new() -> Self {
            Self {
                buf: Vec::new(),
                bits: 0,
            }
        }
        fn bit(&mut self, b: bool) {
            if self.bits.is_multiple_of(8) {
                self.buf.push(0);
            }
            if b {
                self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
            }
            self.bits += 1;
        }
        fn u(&mut self, v: u64, n: usize) {
            for i in (0..n).rev() {
                self.bit(((v >> i) & 1) != 0);
            }
        }
        fn rc(&mut self, v: u8) {
            self.u(u64::from(v), 8);
        }
        fn bytes(&mut self, slice: &[u8]) {
            for &b in slice {
                self.rc(b);
            }
        }
        fn rs(&mut self, v: u16) {
            self.bytes(&v.to_le_bytes());
        }
        fn bs(&mut self, v: u16) {
            if v == 0 {
                self.u(2, 2);
            } else if v == 256 {
                self.u(3, 2);
            } else if v < 256 {
                self.u(1, 2);
                self.rc(v as u8);
            } else {
                self.u(0, 2);
                self.rs(v);
            }
        }
        fn bl(&mut self, v: u32) {
            if v == 0 {
                self.u(2, 2);
            } else if v < 256 {
                self.u(1, 2);
                self.rc(v as u8);
            } else {
                self.u(0, 2);
                self.bytes(&v.to_le_bytes());
            }
        }
        fn bd(&mut self, v: f64) {
            if v == 0.0 {
                self.u(2, 2);
            } else if v == 1.0 {
                self.u(1, 2);
            } else {
                self.u(0, 2);
                self.bytes(&v.to_le_bytes());
            }
        }
        fn rd(&mut self, v: f64) {
            self.bytes(&v.to_le_bytes());
        }
        fn bot(&mut self, v: u16) {
            if v < 0x100 {
                self.u(0, 2);
                self.rc(v as u8);
            } else if (0x1F0..0x2F0).contains(&v) {
                self.u(1, 2);
                self.rc((v - 0x1F0) as u8);
            } else {
                self.u(2, 2);
                self.rs(v);
            }
        }
        fn tu(&mut self, s: &str) {
            let units: Vec<u16> = s.encode_utf16().collect();
            self.bs(units.len() as u16);
            for u in units {
                self.rs(u);
            }
        }
        fn h_abs(&mut self, code: u8, val: u64) {
            if val == 0 {
                self.rc(code << 4);
            } else if val <= 0xFF {
                self.rc((code << 4) | 1);
                self.rc(val as u8);
            } else {
                self.rc((code << 4) | 2);
                self.rc((val >> 8) as u8);
                self.rc((val & 0xFF) as u8);
            }
        }
        fn append_bits(&mut self, other: &Bw) {
            for i in 0..other.bits {
                let b = (other.buf[i >> 3] >> (7 - (i & 7))) & 1;
                self.bit(b != 0);
            }
        }
    }

    fn push_umc(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    fn push_mc_pos(out: &mut Vec<u8>, mut v: u64) {
        loop {
            if v < 0x40 {
                out.push(v as u8);
                break;
            }
            out.push(((v & 0x7F) as u8) | 0x80);
            v >>= 7;
        }
    }
    fn encode_lz77_literals(raw: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(raw.len() + 8);
        if raw.len() <= 18 {
            out.push((raw.len() - 3) as u8);
        } else {
            out.push(0x00);
            let mut rem = raw.len() - 18;
            while rem > 0xFF {
                out.push(0x00);
                rem -= 0xFF;
            }
            out.push(rem as u8);
        }
        out.extend_from_slice(raw);
        out.push(0x11);
        out
    }

    let pack_r2010_obj = |dat: &Bw, str_opt: Option<&Bw>, hdl: &Bw| -> Vec<u8> {
        let mut body = Bw::new();
        body.append_bits(dat);
        if let Some(sb) = str_opt {
            body.append_bits(sb);
            body.rs(sb.bits as u16);
            body.bit(true);
        } else {
            body.bit(false);
        }
        let bitsize = body.bits;
        body.append_bits(hdl);
        let total_bytes = body.bits.div_ceil(8);
        let total_bits = total_bytes * 8;
        let hdl_bits = total_bits - bitsize;
        let mut raw = body.buf;
        raw.resize(total_bytes, 0);

        let mut rec = Vec::new();
        rec.extend_from_slice(&(total_bytes as u16).to_le_bytes());
        push_umc(&mut rec, hdl_bits as u64);
        rec.extend_from_slice(&raw);
        rec
    };

    // 1. AcDb:Header with non-default LTSCALE=2.5, PSLTSCALE=false, MIRRTEXT=1, ATTMODE=2.
    let mut hdat = Bw::new();
    for _ in 0..4 {
        hdat.bd(1.0);
    }
    hdat.bl(0);
    hdat.bl(0);
    hdat.bit(true); // dimaso
    hdat.bit(true); // dimsho
    hdat.bit(false); // plinegen
    hdat.bit(false); // orthomode
    hdat.bit(true); // regenmode
    hdat.bit(true); // fillmode
    hdat.bit(false); // qtextmode
    hdat.bit(false); // PSLTSCALE = false
    hdat.bit(false); // limcheck
    hdat.bit(false); // unk11
    hdat.bit(true); // usrtimer
    hdat.bit(false); // skpoly
    hdat.bit(false); // angdir
    hdat.bit(false); // splframe
    hdat.bit(true); // MIRRTEXT = 1
    hdat.bit(true); // worldview
    hdat.bit(true); // tilemode
    hdat.bit(false); // plimcheck
    hdat.bit(true); // visretain
    hdat.bit(false); // dispsilh
    hdat.bit(false); // pellipse
    hdat.bs(1);
    hdat.bs(3020);
    hdat.bs(2);
    hdat.bs(4);
    hdat.bs(0);
    hdat.bs(0);
    hdat.bs(2); // ATTMODE = 2
    hdat.bs(0);
    for _ in 0..3 {
        hdat.bl(0);
    }
    for _ in 0..19 {
        hdat.bs(0);
    }
    hdat.bd(2.5); // LTSCALE = 2.5
    for _ in 0..20 {
        hdat.bd(0.0);
    }
    for _ in 0..11 {
        hdat.bl(0);
    }
    hdat.bs(256); // CECOLOR
    hdat.bl(0);
    hdat.rc(0);
    hdat.h_abs(0, 0x200); // HANDSEED
    hdat.bit(false); // no string stream
    let hdr_bitsize = (hdat.bits + 32) as u32;
    for h in [0x10u64, 0x11, 0x12, 0x13, 0x14, 0x15] {
        hdat.h_abs(0, h);
    }
    let mut header_sec = vec![
        0xCF, 0x7B, 0x1F, 0x23, 0xFD, 0xDE, 0x38, 0xA9, 0x5F, 0x7C, 0x68, 0xB8, 0x4E, 0x6D, 0x33,
        0x5F,
    ];
    header_sec.extend_from_slice(&(hdat.buf.len() as u32).to_le_bytes());
    header_sec.extend_from_slice(&hdr_bitsize.to_le_bytes());
    header_sec.extend_from_slice(&hdat.buf);

    // 2. AcDb:Classes registering dynamic types 500 = SPATIAL_FILTER and 501 = XRECORD.
    let mut cdat = Bw::new();
    cdat.bs(501); // max_num
    cdat.rc(0);
    cdat.rc(0);
    cdat.bit(true);
    let mut cstr = Bw::new();
    for (cnum, cpp, dxf) in [
        (500u16, "AcDbSpatialFilter", "SPATIAL_FILTER"),
        (501u16, "AcDbXrecord", "XRECORD"),
    ] {
        cdat.bs(cnum);
        cdat.bs(0); // proxy_flags
        cdat.bit(false); // was_zombie
        cdat.bs(0x01F3); // item_class_id (object)
        for _ in 0..5 {
            cdat.bl(0);
        }
        cstr.tu("ObjectDBX Classes");
        cstr.tu(cpp);
        cstr.tu(dxf);
    }
    let mut cbody = Bw::new();
    cbody.append_bits(&cdat);
    cbody.append_bits(&cstr);
    cbody.rs(cstr.bits as u16);
    cbody.bit(true);
    let cls_bitsize = (cbody.bits + 32) as u32;
    let mut classes_sec = vec![
        0x8D, 0xA1, 0xC4, 0xB8, 0xC4, 0xA9, 0xF8, 0xC5, 0xC0, 0xDC, 0xF4, 0x5F, 0xE7, 0xCF, 0xB6,
        0x8A,
    ];
    classes_sec.extend_from_slice(&(cbody.buf.len() as u32).to_le_bytes());
    classes_sec.extend_from_slice(&cls_bitsize.to_le_bytes());
    classes_sec.extend_from_slice(&cbody.buf);

    // 3. Build AcDb:AcDbObjects records (ascending handles):
    //    0x10: APPID "ACAD"
    //    0x11: STYLE "CJK_STYLE" (fixed_height=3.5, multi-item ACAD EED -> "Noto Sans SC")
    //    0x12: LTYPE "GAS_LINE" (complex UTF-16LE strings_area -> "GAS", style_handle=0x11)
    //    0x20: BLOCK_HEADER "*Model_Space" (owns 0x30 LWPOLYLINE, 0x31 INSERT)
    //    0x21: BLOCK_HEADER "CLIP_BLK" (owns nothing; target of INSERT 0x31)
    //    0x30: LWPOLYLINE with per-vertex widths [[1.5, 2.5], [0.0, 0.0]]
    //    0x31: INSERT of CLIP_BLK (0x21) with xdic=0x40
    //    0x40: DICTIONARY {"ACAD_FILTER" -> 0x41}
    //    0x41: DICTIONARY {"SPATIAL" -> 0x42}
    //    0x42: SPATIAL_FILTER (type 500, xdic=0x43, matrices)
    //    0x43: DICTIONARY {"ACAD_XREC_ROUNDTRIP" -> 0x44}
    //    0x44: XRECORD (type 501, group 320 handle + 102 ACAD_INVERTEDCLIP_ROUNDTRIP + 2 pts + COMPARE decoy)
    let mut records: Vec<(u64, Vec<u8>)> = Vec::new();

    // 0x10 APPID (type 67)
    {
        let mut d = Bw::new();
        d.bot(67);
        d.h_abs(0, 0x10);
        d.bs(0); // EED
        d.bl(0);
        d.bit(true);
        d.bs(0); // xref_resolved
        let mut s = Bw::new();
        s.tu("ACAD");
        let mut h = Bw::new();
        h.h_abs(4, 1); // owner
        h.h_abs(0, 0); // xref
        records.push((0x10, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x11 STYLE (type 53)
    {
        let mut eed_raw = Vec::new();
        eed_raw.push(2);
        eed_raw.push(0); // '{'
        eed_raw.push(70);
        eed_raw.extend_from_slice(&1i16.to_le_bytes());
        eed_raw.push(0); // UTF-16LE string
        let fam: Vec<u16> = "Noto Sans SC".encode_utf16().collect();
        eed_raw.extend_from_slice(&(fam.len() as u16).to_le_bytes());
        for u in fam {
            eed_raw.extend_from_slice(&u.to_le_bytes());
        }
        eed_raw.push(2);
        eed_raw.push(1); // '}'

        let mut d = Bw::new();
        d.bot(53);
        d.h_abs(0, 0x11);
        d.bs(eed_raw.len() as u16);
        d.h_abs(0, 0x10); // app_handle = ACAD
        d.bytes(&eed_raw);
        d.bs(0); // EED terminator
        d.bl(0); // num_reactors
        d.bit(true); // is_xdic_missing
        d.bs(0); // is_xref_resolved
        d.bit(false); // is_shape
        d.bit(false); // is_vertical
        d.bd(3.5); // fixed_height = 3.5
        d.bd(0.85); // width_factor
        d.bd(0.0); // oblique_rad
        d.rc(0); // generation
        d.bd(3.5); // last_height
        let mut s = Bw::new();
        s.tu("CJK_STYLE");
        s.tu("simsun.ttf");
        s.tu("");
        let mut h = Bw::new();
        h.h_abs(4, 1);
        h.h_abs(0, 0);
        records.push((0x11, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x12 LTYPE (type 57)
    {
        let mut d = Bw::new();
        d.bot(57);
        d.h_abs(0, 0x12);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        d.bd(12.0); // pattern_length
        d.rc(b'A');
        d.rc(1); // num_dashes
        d.bd(-2.0); // length
        d.bs(0); // complex_shapecode
        d.rd(0.0); // offset_x
        d.rd(-0.5); // offset_y
        d.bd(1.25); // scale
        d.bd(0.0); // rotation
        d.bs(2); // shape_flag = text
        let mut area = vec![0u8; 512];
        for (i, u) in "GAS".encode_utf16().enumerate() {
            let le = u.to_le_bytes();
            area[i * 2] = le[0];
            area[i * 2 + 1] = le[1];
        }
        d.bytes(&area);
        let mut s = Bw::new();
        s.tu("GAS_LINE");
        s.tu("Gas ----GAS----");
        let mut h = Bw::new();
        h.h_abs(4, 1);
        h.h_abs(0, 0);
        h.h_abs(4, 0x11); // dash style_handle = CJK_STYLE
        records.push((0x12, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x20 BLOCK_HEADER "*Model_Space" (type 49) owning 0x30 and 0x31
    {
        let mut d = Bw::new();
        d.bot(49);
        d.h_abs(0, 0x20);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        for _ in 0..5 {
            d.bit(false);
        }
        d.bl(2); // num_owned = 2
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.rc(0); // num_inserts
        d.bl(0); // preview_size
        d.bs(0);
        d.bit(true);
        d.rc(0);
        let mut s = Bw::new();
        s.tu("*Model_Space");
        s.tu("");
        s.tu("");
        let mut h = Bw::new();
        h.h_abs(4, 1); // owner
        h.h_abs(0, 0); // xref
        h.h_abs(0, 0); // block_entity
        h.h_abs(4, 0x30); // owned 0: LWPOLYLINE
        h.h_abs(4, 0x31); // owned 1: INSERT
        h.h_abs(0, 0); // endblk
        h.h_abs(0, 0); // layout
        records.push((0x20, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x21 BLOCK_HEADER "CLIP_BLK" (type 49)
    {
        let mut d = Bw::new();
        d.bot(49);
        d.h_abs(0, 0x21);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        for _ in 0..5 {
            d.bit(false);
        }
        d.bl(0);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.rc(0);
        d.bl(0);
        d.bs(0);
        d.bit(true);
        d.rc(0);
        let mut s = Bw::new();
        s.tu("CLIP_BLK");
        s.tu("");
        s.tu("");
        let mut h = Bw::new();
        h.h_abs(4, 1);
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        records.push((0x21, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // Helper: write R2010 common entity header into `d`
    let write_r2010_ent_hdr = |d: &mut Bw, raw_type: u16, handle: u64, is_xdic_missing: bool| {
        d.bot(raw_type);
        d.h_abs(0, handle);
        d.bs(0); // EED
        d.bit(false); // preview_exists
        d.u(2, 2); // entmode = 2 (model space)
        d.bl(0); // num_reactors
        d.bit(is_xdic_missing);
        d.bs(256); // ENC ByLayer
        d.bd(1.0); // ltype_scale
        d.u(0, 2); // ltype_flags
        d.u(0, 2); // material_flags
        d.u(0, 2); // plotstyle_flags
        d.rc(0); // shadow_flags
        d.bit(false);
        d.bit(false);
        d.bit(false);
        d.bs(0); // invisible
        d.rc(29); // linewt
    };

    // 0x30 LWPOLYLINE (type 77) with per-vertex widths [[1.5, 2.5], [0.0, 0.0]]
    {
        let mut d = Bw::new();
        write_r2010_ent_hdr(&mut d, 77, 0x30, true);
        d.bs(32); // flag = has per-vertex widths
        d.bl(2); // num_points
        d.bl(1); // num_widths
        d.rd(0.0);
        d.rd(0.0);
        d.u(3, 2);
        d.rd(100.0);
        d.u(0, 2);
        d.bd(1.5);
        d.bd(2.5);
        let mut h = Bw::new();
        h.h_abs(4, 1); // layer
        records.push((0x30, pack_r2010_obj(&d, None, &h)));
    }

    // 0x31 INSERT (type 7) referencing CLIP_BLK (0x21) with xdic=0x40
    {
        let mut d = Bw::new();
        write_r2010_ent_hdr(&mut d, 7, 0x31, false);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0); // ins_pt
        d.u(3, 2); // scale = [1, 1, 1]
        d.bd(0.0); // rotation
        d.bd(0.0);
        d.bd(0.0);
        d.bd(1.0); // extrusion
        d.bit(false); // has_attribs
        let mut h = Bw::new();
        h.h_abs(4, 0x40); // xdic_handle
        h.h_abs(4, 1); // layer
        h.h_abs(4, 0x21); // block_header_handle
        records.push((0x31, pack_r2010_obj(&d, None, &h)));
    }

    // Helper: DICTIONARY (type 42) with 1 entry (key -> val_handle)
    let make_dict = |handle: u64, key: &str, val_handle: u64| -> Vec<u8> {
        let mut d = Bw::new();
        d.bot(42);
        d.h_abs(0, handle);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bl(1); // num_items
        d.bs(0); // cloning
        d.rc(0); // is_hardowner
        let mut s = Bw::new();
        s.tu(key);
        let mut h = Bw::new();
        h.h_abs(4, 1); // owner
        h.h_abs(4, val_handle);
        pack_r2010_obj(&d, Some(&s), &h)
    };
    records.push((0x40, make_dict(0x40, "ACAD_FILTER", 0x41)));
    records.push((0x41, make_dict(0x41, "SPATIAL", 0x42)));

    // 0x42 SPATIAL_FILTER (dynamic type 500, xdic=0x43)
    let inv_mat: [f64; 12] = [2.0, 0.0, 0.0, 10.0, 0.0, 2.0, 0.0, 20.0, 0.0, 0.0, 1.0, 0.0];
    let to_clip: [f64; 12] = [
        0.5, 0.0, 0.0, -5.0, 0.0, 0.5, 0.0, -10.0, 0.0, 0.0, 1.0, 0.0,
    ];
    {
        let mut d = Bw::new();
        d.bot(500);
        d.h_abs(0, 0x42);
        d.bs(0);
        d.bl(0);
        d.bit(false); // is_xdic_missing = false -> xdic = 0x43
        d.bs(2); // num_pts
        d.rd(0.0);
        d.rd(0.0);
        d.rd(100.0);
        d.rd(100.0);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(1.0); // extrusion
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0); // origin
        d.bs(1); // clip_enabled
        d.bs(0); // front_clip_on
        d.bs(0); // back_clip_on
        for v in inv_mat {
            d.bd(v);
        }
        for v in to_clip {
            d.bd(v);
        }
        let mut h = Bw::new();
        h.h_abs(4, 0x41); // owner
        h.h_abs(4, 0x43); // xdic
        records.push((0x42, pack_r2010_obj(&d, None, &h)));
    }
    records.push((0x43, make_dict(0x43, "ACAD_XREC_ROUNDTRIP", 0x44)));

    // 0x44 XRECORD (dynamic type 501) with group 320 8-byte handle + 102 inverted clip + COMPARE decoy
    {
        let mut xdata = Vec::new();
        // group 320 (8-byte handle)
        xdata.extend_from_slice(&320u16.to_le_bytes());
        xdata.extend_from_slice(&0x0000_0000_0000_0031u64.to_le_bytes());
        // group 102 ACAD_INVERTEDCLIP_ROUNDTRIP
        let m1: Vec<u16> = "ACAD_INVERTEDCLIP_ROUNDTRIP".encode_utf16().collect();
        xdata.extend_from_slice(&102u16.to_le_bytes());
        xdata.extend_from_slice(&(m1.len() as u16).to_le_bytes());
        for u in m1 {
            xdata.extend_from_slice(&u.to_le_bytes());
        }
        for pt in [[15.0f64, 15.0, 0.0], [85.0, 85.0, 0.0]] {
            xdata.extend_from_slice(&10u16.to_le_bytes());
            for c in pt {
                xdata.extend_from_slice(&c.to_le_bytes());
            }
        }
        // group 102 COMPARE decoy points (must be excluded)
        let m2: Vec<u16> = "ACAD_INVERTEDCLIP_ROUNDTRIP_COMPARE"
            .encode_utf16()
            .collect();
        xdata.extend_from_slice(&102u16.to_le_bytes());
        xdata.extend_from_slice(&(m2.len() as u16).to_le_bytes());
        for u in m2 {
            xdata.extend_from_slice(&u.to_le_bytes());
        }
        xdata.extend_from_slice(&10u16.to_le_bytes());
        for c in [999.0f64, 999.0, 0.0] {
            xdata.extend_from_slice(&c.to_le_bytes());
        }

        let mut d = Bw::new();
        d.bot(501);
        d.h_abs(0, 0x44);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bl(xdata.len() as u32);
        d.bytes(&xdata);
        let mut h = Bw::new();
        h.h_abs(4, 0x43);
        records.push((0x44, pack_r2010_obj(&d, None, &h)));
    }

    // Assemble AcDb:AcDbObjects + AcDb:Handles
    let mut objects_sec = Vec::new();
    let mut hbody = Vec::new();
    let mut prev_h = 0u64;
    let mut prev_off = 0u64;
    for (handle, rec) in &records {
        let off = objects_sec.len() as u64;
        push_umc(&mut hbody, handle - prev_h);
        push_mc_pos(&mut hbody, off - prev_off);
        prev_h = *handle;
        prev_off = off;
        objects_sec.extend_from_slice(rec);
    }
    let mut handles_sec = Vec::new();
    handles_sec.extend_from_slice(&((2 + hbody.len()) as u16).to_be_bytes());
    handles_sec.extend_from_slice(&hbody);
    handles_sec.extend_from_slice(&[0u8; 2]);
    handles_sec.extend_from_slice(&2u16.to_be_bytes());
    handles_sec.extend_from_slice(&[0u8; 2]);

    // Pack R2010 AC1024 container with LZ77 compressed sections & negative free-page gap
    let sections = [
        ("AcDb:Header", header_sec),
        ("AcDb:Classes", classes_sec),
        ("AcDb:Handles", handles_sec),
        ("AcDb:AcDbObjects", objects_sec),
    ];
    let mut file = vec![0u8; 0x100];
    file[0..6].copy_from_slice(b"AC1024");
    file[0x12] = 0;
    file[0x13..0x15].copy_from_slice(&30u16.to_le_bytes());

    let mut page_map_raw = Vec::new();
    let mut info_raw = Vec::new();
    info_raw.extend_from_slice(&(sections.len() as u32).to_le_bytes());
    info_raw.extend_from_slice(&[0u8; 16]);

    let mut next_pid = 1i32;
    for (idx, (name, payload)) in sections.iter().enumerate() {
        if idx == 2 {
            // Free-space gap record (negative page id + 16 extra bytes)
            let gap = 0x20u32;
            file.extend_from_slice(&vec![0xAAu8; gap as usize]);
            page_map_raw.extend_from_slice(&(-1i32).to_le_bytes());
            page_map_raw.extend_from_slice(&gap.to_le_bytes());
            page_map_raw.extend_from_slice(&[0u8; 16]);
        }
        let comp = encode_lz77_literals(payload);
        let addr = file.len() as u32;
        let pid = next_pid;
        next_pid += 1;
        let sec_mask = 0x4164536Bu32 ^ addr;
        for w in [
            0x4163043Bu32,
            (idx + 1) as u32,
            comp.len() as u32,
            payload.len() as u32,
            0,
            0,
            0,
            0,
        ] {
            file.extend_from_slice(&(w ^ sec_mask).to_le_bytes());
        }
        file.extend_from_slice(&comp);
        page_map_raw.extend_from_slice(&pid.to_le_bytes());
        page_map_raw.extend_from_slice(&((32 + comp.len()) as u32).to_le_bytes());

        info_raw.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        info_raw.extend_from_slice(&1u32.to_le_bytes());
        info_raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u32.to_le_bytes());
        info_raw.extend_from_slice(&2u32.to_le_bytes()); // LZ77
        info_raw.extend_from_slice(&((idx + 1) as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u32.to_le_bytes());
        let mut nbuf = [0u8; 64];
        nbuf[..name.len()].copy_from_slice(name.as_bytes());
        info_raw.extend_from_slice(&nbuf);
        info_raw.extend_from_slice(&pid.to_le_bytes());
        info_raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u64.to_le_bytes());
    }

    let info_pid = next_pid;
    next_pid += 1;
    let info_comp = encode_lz77_literals(&info_raw);
    file.extend_from_slice(&0x4163003Bu32.to_le_bytes());
    file.extend_from_slice(&(info_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&(info_comp.len() as u32).to_le_bytes());
    file.extend_from_slice(&2u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&info_comp);
    page_map_raw.extend_from_slice(&info_pid.to_le_bytes());
    page_map_raw.extend_from_slice(&((20 + info_comp.len()) as u32).to_le_bytes());

    let map_pid = next_pid;
    let map_addr = file.len() as u64;
    let map_comp = encode_lz77_literals(&page_map_raw);
    file.extend_from_slice(&0x41630E3Bu32.to_le_bytes());
    file.extend_from_slice(&(page_map_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&(map_comp.len() as u32).to_le_bytes());
    file.extend_from_slice(&2u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&map_comp);

    let mut plain_hdr = vec![0u8; 0x80];
    plain_hdr[0..11].copy_from_slice(b"AcFssFcAJMB");
    plain_hdr[0x50..0x54].copy_from_slice(&map_pid.to_le_bytes());
    plain_hdr[0x54..0x5C].copy_from_slice(&(map_addr - 0x100).to_le_bytes());
    plain_hdr[0x5C..0x60].copy_from_slice(&info_pid.to_le_bytes());
    plain_hdr[0x60..0x64].copy_from_slice(&(map_pid + 10).to_le_bytes());
    file[0x80..0x100].copy_from_slice(&unmask_r2004_header(&plain_hdr));

    // Parse via public `parse_dwg_bytes` and assert every value-level invariant!
    let doc = parse_dwg_bytes(&file, &DwgSandboxConfig::default())
        .expect("native R2010 AC1024 DWG must decode cleanly");
    assert_eq!(doc.source_format, "dwg");
    assert_eq!(doc.header.version, "AC1024");
    assert!((doc.header.ltscale - 2.5).abs() < 1e-9);
    assert!(!doc.header.psltscale);
    assert_eq!(doc.header.mirrtext, 1);
    assert_eq!(doc.header.attmode, 2);

    // STYLE fixed_height + multi-item ACAD EED ttf_family
    let st_meta = doc
        .style_meta
        .get("CJK_STYLE")
        .expect("CJK_STYLE style_meta must exist");
    assert!((st_meta.fixed_height - 3.5).abs() < 1e-9);
    assert_eq!(st_meta.ttf_family, "Noto Sans SC");

    // Complex LTYPE UTF-16LE strings_area
    let lt_elems = doc
        .linetype_complex_elements
        .get("GAS_LINE")
        .expect("GAS_LINE complex linetype must exist");
    assert_eq!(lt_elems.len(), 1);
    let gas = lt_elems[0].as_ref().expect("GAS text dash");
    assert_eq!(gas.text, "GAS");
    assert_eq!(gas.style_name, "CJK_STYLE");

    // LWPOLYLINE per-vertex widths
    assert_eq!(
        doc.polyline_vertex_widths.get(&0x30).map(|v| v.as_slice()),
        Some(&[[1.5, 2.5], [0.0, 0.0]][..])
    );
    let model = doc
        .layouts
        .iter()
        .find(|l| !l.is_paper)
        .expect("Model layout");
    assert!(model
        .entities
        .iter()
        .any(|e| matches!(e.kind, CadEntityKind::LwPolyline { .. })));

    // INSERT SPATIAL_FILTER + XRECORD group 320 + ACAD_INVERTEDCLIP_ROUNDTRIP + matrices
    let sf = doc
        .insert_spatial_filters
        .get(&0x31)
        .expect("INSERT 0x31 spatial filter must be resolved");
    assert!(sf.clip_enabled);
    assert!(sf.inverted);
    assert_eq!(sf.boundary, vec![[15.0, 15.0], [85.0, 85.0]]);
    assert_eq!(sf.inv_orig_blk_row12, inv_mat);
    assert_eq!(sf.to_clip_row12, to_clip);

    // Post-unpack byte budget guardrail: tight cap below decoded entity + section bytes must fail.
    assert!(matches!(
        parse_dwg_bytes(
            &file,
            &DwgSandboxConfig {
                max_memory_bytes: 2048,
                ..DwgSandboxConfig::default()
            },
        ),
        Err(SandboxError::MemoryLimitExceeded(_))
    ));
}

#[test]
fn pure_rust_dwg_parse_caps_100_inserts_sharing_4000_vertex_spatial_filter_at_250k() {
    use xcad_dwg_sandbox::dwg::container_r2004::unmask_r2004_header;

    struct Bw {
        buf: Vec<u8>,
        bits: usize,
    }
    impl Bw {
        fn new() -> Self {
            Self {
                buf: Vec::new(),
                bits: 0,
            }
        }
        fn bit(&mut self, b: bool) {
            if self.bits.is_multiple_of(8) {
                self.buf.push(0);
            }
            if b {
                self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
            }
            self.bits += 1;
        }
        fn u(&mut self, v: u64, n: usize) {
            for i in (0..n).rev() {
                self.bit(((v >> i) & 1) != 0);
            }
        }
        fn rc(&mut self, v: u8) {
            self.u(u64::from(v), 8);
        }
        fn bytes(&mut self, slice: &[u8]) {
            for &b in slice {
                self.rc(b);
            }
        }
        fn rs(&mut self, v: u16) {
            self.bytes(&v.to_le_bytes());
        }
        fn bs(&mut self, v: u16) {
            if v == 0 {
                self.u(2, 2);
            } else if v == 256 {
                self.u(3, 2);
            } else if v < 256 {
                self.u(1, 2);
                self.rc(v as u8);
            } else {
                self.u(0, 2);
                self.rs(v);
            }
        }
        fn bl(&mut self, v: u32) {
            if v == 0 {
                self.u(2, 2);
            } else if v < 256 {
                self.u(1, 2);
                self.rc(v as u8);
            } else {
                self.u(0, 2);
                self.bytes(&v.to_le_bytes());
            }
        }
        fn bd(&mut self, v: f64) {
            if v == 0.0 {
                self.u(2, 2);
            } else if v == 1.0 {
                self.u(1, 2);
            } else {
                self.u(0, 2);
                self.bytes(&v.to_le_bytes());
            }
        }
        fn rd(&mut self, v: f64) {
            self.bytes(&v.to_le_bytes());
        }
        fn bot(&mut self, v: u16) {
            if v < 0x100 {
                self.u(0, 2);
                self.rc(v as u8);
            } else if (0x1F0..0x2F0).contains(&v) {
                self.u(1, 2);
                self.rc((v - 0x1F0) as u8);
            } else {
                self.u(2, 2);
                self.rs(v);
            }
        }
        fn tu(&mut self, s: &str) {
            let units: Vec<u16> = s.encode_utf16().collect();
            self.bs(units.len() as u16);
            for u in units {
                self.rs(u);
            }
        }
        fn h_abs(&mut self, code: u8, val: u64) {
            if val == 0 {
                self.rc(code << 4);
            } else if val <= 0xFF {
                self.rc((code << 4) | 1);
                self.rc(val as u8);
            } else {
                self.rc((code << 4) | 2);
                self.rc((val >> 8) as u8);
                self.rc((val & 0xFF) as u8);
            }
        }
        fn append_bits(&mut self, other: &Bw) {
            for i in 0..other.bits {
                let b = (other.buf[i >> 3] >> (7 - (i & 7))) & 1;
                self.bit(b != 0);
            }
        }
    }
    fn push_ms(out: &mut Vec<u8>, v: usize) {
        if v < 0x8000 {
            out.extend_from_slice(&(v as u16).to_le_bytes());
        } else {
            let lo = ((v & 0x7FFF) as u16) | 0x8000;
            let hi = ((v >> 15) & 0x7FFF) as u16;
            out.extend_from_slice(&lo.to_le_bytes());
            out.extend_from_slice(&hi.to_le_bytes());
        }
    }
    fn push_umc(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    fn push_mc_pos(out: &mut Vec<u8>, mut v: u64) {
        loop {
            if v < 0x40 {
                out.push(v as u8);
                break;
            }
            out.push(((v & 0x7F) as u8) | 0x80);
            v >>= 7;
        }
    }
    let pack_r2010_obj = |dat: &Bw, str_opt: Option<&Bw>, hdl: &Bw| -> Vec<u8> {
        let mut body = Bw::new();
        body.append_bits(dat);
        if let Some(sb) = str_opt {
            body.append_bits(sb);
            body.rs(sb.bits as u16);
            body.bit(true);
        } else {
            body.bit(false);
        }
        let bitsize = body.bits;
        body.append_bits(hdl);
        let total_bytes = body.bits.div_ceil(8);
        let hdl_bits = total_bytes * 8 - bitsize;
        let mut raw = body.buf;
        raw.resize(total_bytes, 0);
        let mut rec = Vec::new();
        push_ms(&mut rec, total_bytes);
        push_umc(&mut rec, hdl_bits as u64);
        rec.extend_from_slice(&raw);
        rec
    };

    // Minimal AcDb:Header (no sentinel -> default CadHeader)
    let header_sec = b"MINIMAL_HEADER_SEC".to_vec();

    // AcDb:Classes registering 500 = SPATIAL_FILTER
    let mut cdat = Bw::new();
    cdat.bs(500);
    cdat.rc(0);
    cdat.rc(0);
    cdat.bit(true);
    cdat.bs(500);
    cdat.bs(0);
    cdat.bit(false);
    cdat.bs(0x01F3);
    for _ in 0..5 {
        cdat.bl(0);
    }
    let mut cstr = Bw::new();
    cstr.tu("ObjectDBX Classes");
    cstr.tu("AcDbSpatialFilter");
    cstr.tu("SPATIAL_FILTER");
    let mut cbody = Bw::new();
    cbody.append_bits(&cdat);
    cbody.append_bits(&cstr);
    cbody.rs(cstr.bits as u16);
    cbody.bit(true);
    let cls_bitsize = (cbody.bits + 32) as u32;
    let mut classes_sec = vec![
        0x8D, 0xA1, 0xC4, 0xB8, 0xC4, 0xA9, 0xF8, 0xC5, 0xC0, 0xDC, 0xF4, 0x5F, 0xE7, 0xCF, 0xB6,
        0x8A,
    ];
    classes_sec.extend_from_slice(&(cbody.buf.len() as u32).to_le_bytes());
    classes_sec.extend_from_slice(&cls_bitsize.to_le_bytes());
    classes_sec.extend_from_slice(&cbody.buf);

    let insert_count = 100u64;
    let verts_per_filter = 4_000usize;
    let mut records: Vec<(u64, Vec<u8>)> = Vec::new();

    // 0x20: *Model_Space owning 100 INSERTs (0x100..0x164)
    {
        let mut d = Bw::new();
        d.bot(49);
        d.h_abs(0, 0x20);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        for _ in 0..5 {
            d.bit(false);
        }
        d.bl(insert_count as u32);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.rc(0);
        d.bl(0);
        d.bs(0);
        d.bit(true);
        d.rc(0);
        let mut s = Bw::new();
        s.tu("*Model_Space");
        s.tu("");
        s.tu("");
        let mut h = Bw::new();
        h.h_abs(4, 1);
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        for i in 0..insert_count {
            h.h_abs(4, 0x100 + i);
        }
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        records.push((0x20, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x21: target block "SHARED_BLK"
    {
        let mut d = Bw::new();
        d.bot(49);
        d.h_abs(0, 0x21);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        for _ in 0..5 {
            d.bit(false);
        }
        d.bl(0);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.rc(0);
        d.bl(0);
        d.bs(0);
        d.bit(true);
        d.rc(0);
        let mut s = Bw::new();
        s.tu("SHARED_BLK");
        s.tu("");
        s.tu("");
        let mut h = Bw::new();
        h.h_abs(4, 1);
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        records.push((0x21, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x40: DICTIONARY {"ACAD_FILTER" -> 0x41}, 0x41: DICTIONARY {"SPATIAL" -> 0x42}
    let make_dict = |handle: u64, key: &str, val_handle: u64| -> Vec<u8> {
        let mut d = Bw::new();
        d.bot(42);
        d.h_abs(0, handle);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bl(1);
        d.bs(0);
        d.rc(0);
        let mut s = Bw::new();
        s.tu(key);
        let mut h = Bw::new();
        h.h_abs(4, 1);
        h.h_abs(4, val_handle);
        pack_r2010_obj(&d, Some(&s), &h)
    };
    records.push((0x40, make_dict(0x40, "ACAD_FILTER", 0x41)));
    records.push((0x41, make_dict(0x41, "SPATIAL", 0x42)));

    // 0x42: shared 4,000-vertex SPATIAL_FILTER (type 500)
    {
        let mut d = Bw::new();
        d.bot(500);
        d.h_abs(0, 0x42);
        d.bs(0);
        d.bl(0);
        d.bit(true); // no xdic
        d.bs(verts_per_filter as u16);
        for v in 0..verts_per_filter {
            d.rd(v as f64);
            d.rd(1.0);
        }
        d.bd(0.0);
        d.bd(0.0);
        d.bd(1.0);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.bs(1); // clip_enabled
        d.bs(0);
        d.bs(0);
        let ident: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        for v in ident.iter().chain(ident.iter()) {
            d.bd(*v);
        }
        let mut h = Bw::new();
        h.h_abs(4, 0x41);
        records.push((0x42, pack_r2010_obj(&d, None, &h)));
    }

    // 100 INSERT entities (0x100..0x164), all pointing xdic -> 0x40 (sharing 4,000-vertex filter)
    for i in 0..insert_count {
        let handle = 0x100 + i;
        let mut d = Bw::new();
        d.bot(7);
        d.h_abs(0, handle);
        d.bs(0);
        d.bit(false);
        d.u(2, 2);
        d.bl(0);
        d.bit(false); // xdic present -> 0x40
        d.bs(256);
        d.bd(1.0);
        d.u(0, 2);
        d.u(0, 2);
        d.u(0, 2);
        d.rc(0);
        d.bit(false);
        d.bit(false);
        d.bit(false);
        d.bs(0);
        d.rc(29);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.u(3, 2);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(1.0);
        d.bit(false);
        let mut h = Bw::new();
        h.h_abs(4, 0x40); // shared xdic
        h.h_abs(4, 1);
        h.h_abs(4, 0x21);
        records.push((handle, pack_r2010_obj(&d, None, &h)));
    }

    // Build AcDb:AcDbObjects + AcDb:Handles
    let mut objects_sec = Vec::new();
    let mut hbody = Vec::new();
    let mut prev_h = 0u64;
    let mut prev_off = 0u64;
    for (handle, rec) in &records {
        let off = objects_sec.len() as u64;
        push_umc(&mut hbody, handle - prev_h);
        push_mc_pos(&mut hbody, off - prev_off);
        prev_h = *handle;
        prev_off = off;
        objects_sec.extend_from_slice(rec);
    }
    let mut handles_sec = Vec::new();
    handles_sec.extend_from_slice(&((2 + hbody.len()) as u16).to_be_bytes());
    handles_sec.extend_from_slice(&hbody);
    handles_sec.extend_from_slice(&[0u8; 2]);
    handles_sec.extend_from_slice(&2u16.to_be_bytes());
    handles_sec.extend_from_slice(&[0u8; 2]);

    // Pack R2010 container with uncompressed data pages (compressed=1) for fast test build
    let sections = [
        ("AcDb:Header", header_sec),
        ("AcDb:Classes", classes_sec),
        ("AcDb:Handles", handles_sec),
        ("AcDb:AcDbObjects", objects_sec),
    ];
    let mut file = vec![0u8; 0x100];
    file[0..6].copy_from_slice(b"AC1024");
    file[0x12] = 0;
    file[0x13..0x15].copy_from_slice(&30u16.to_le_bytes());

    let mut page_map_raw = Vec::new();
    let mut info_raw = Vec::new();
    info_raw.extend_from_slice(&(sections.len() as u32).to_le_bytes());
    info_raw.extend_from_slice(&[0u8; 16]);
    let mut next_pid = 1i32;
    for (idx, (name, payload)) in sections.iter().enumerate() {
        let addr = file.len() as u32;
        let pid = next_pid;
        next_pid += 1;
        let sec_mask = 0x4164536Bu32 ^ addr;
        for w in [
            0x4163043Bu32,
            (idx + 1) as u32,
            payload.len() as u32,
            payload.len() as u32,
            0,
            0,
            0,
            0,
        ] {
            file.extend_from_slice(&(w ^ sec_mask).to_le_bytes());
        }
        file.extend_from_slice(payload);
        page_map_raw.extend_from_slice(&pid.to_le_bytes());
        page_map_raw.extend_from_slice(&((32 + payload.len()) as u32).to_le_bytes());

        info_raw.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        info_raw.extend_from_slice(&1u32.to_le_bytes());
        info_raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u32.to_le_bytes());
        info_raw.extend_from_slice(&1u32.to_le_bytes()); // uncompressed
        info_raw.extend_from_slice(&((idx + 1) as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u32.to_le_bytes());
        let mut nbuf = [0u8; 64];
        nbuf[..name.len()].copy_from_slice(name.as_bytes());
        info_raw.extend_from_slice(&nbuf);
        info_raw.extend_from_slice(&pid.to_le_bytes());
        info_raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u64.to_le_bytes());
    }
    let info_pid = next_pid;
    next_pid += 1;
    file.extend_from_slice(&0x4163003Bu32.to_le_bytes());
    file.extend_from_slice(&(info_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&(info_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&1u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&info_raw);
    page_map_raw.extend_from_slice(&info_pid.to_le_bytes());
    page_map_raw.extend_from_slice(&((20 + info_raw.len()) as u32).to_le_bytes());

    let map_pid = next_pid;
    let map_addr = file.len() as u64;
    file.extend_from_slice(&0x41630E3Bu32.to_le_bytes());
    file.extend_from_slice(&(page_map_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&(page_map_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&1u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&page_map_raw);

    let mut plain_hdr = vec![0u8; 0x80];
    plain_hdr[0..11].copy_from_slice(b"AcFssFcAJMB");
    plain_hdr[0x50..0x54].copy_from_slice(&map_pid.to_le_bytes());
    plain_hdr[0x54..0x5C].copy_from_slice(&(map_addr - 0x100).to_le_bytes());
    plain_hdr[0x5C..0x60].copy_from_slice(&info_pid.to_le_bytes());
    plain_hdr[0x60..0x64].copy_from_slice(&(map_pid + 10).to_le_bytes());
    file[0x80..0x100].copy_from_slice(&unmask_r2004_header(&plain_hdr));

    let doc = parse_dwg_bytes(&file, &DwgSandboxConfig::default())
        .expect("parse_dwg_bytes must succeed and cap shared spatial filters");
    let total_verts: usize = doc
        .insert_spatial_filters
        .values()
        .map(|sf| sf.boundary.len())
        .sum();
    assert!(
        total_verts <= 250_000,
        "total spatial filter vertices ({total_verts}) exceeded 250,000 cap"
    );
    assert_eq!(
        doc.insert_spatial_filters.len(),
        250_000 / verts_per_filter,
        "must cap 100 x 4000-vertex shared filters at exactly 62 filters (248,000 verts)"
    );
}

#[test]
fn v3_dxf_zero_height_inherits_style_fixed_height_even_with_out_of_order_sections_and_textsize() {
    // Out-of-order DXF: ENTITIES & BLOCKS appear BEFORE TABLES, and $TEXTSIZE = 0.2 must NOT
    // override the C1 -> C2 (STYLE.fixed_height) -> C3 (2.5) resolution truth table.
    let dxf = "\
0
SECTION
2
HEADER
9
$ACADVER
1
AC1024
9
$TEXTSIZE
40
0.2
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
BLK_TEXT_ZERO
0
MTEXT
8
0
7
XCAD_FIXED_35
10
0.0
20
0.01
30
0.0
40
0.0
41
0.0
71
1
1
BLK_MTEXT_ZERO
0
ENDBLK
0
ENDSEC
0
SECTION
2
ENTITIES
0
TEXT
8
0
7
XCAD_FIXED_35
10
1.0
20
2.0
30
0.0
1
TOP_TEXT_OMITTED
0
MTEXT
8
0
7
XCAD_FIXED_35
10
1.0
20
3.0
30
0.0
40
0.0
41
0.0
71
1
1
TOP_MTEXT_ZERO
0
TEXT
8
0
7
XCAD_VAR_ZERO
10
1.0
20
4.0
30
0.0
40
0.0
1
VAR_STYLE_ZERO
0
TEXT
8
0
7
XCAD_FIXED_35
10
1.0
20
5.0
30
0.0
40
0.0000035
1
MICRO_EXPLICIT
0
INSERT
8
0
2
ZERO_H_BLK
66
1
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
ATTRIB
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
2
TAG_ZERO
1
ATTRIB_ZERO_H
70
0
0
SEQEND
0
ENDSEC
0
SECTION
2
TABLES
0
TABLE
2
STYLE
70
2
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
STYLE
2
XCAD_VAR_ZERO
70
0
40
0.0
41
1.0
50
0.0
71
0
42
2.5
3
txt.shx
4

0
ENDTAB
0
ENDSEC
0
EOF
";

    let doc = parse_dxf_bytes(dxf.as_bytes()).expect("synthetic V3 DXF must parse");
    let blk = doc
        .blocks
        .get("ZERO_H_BLK")
        .expect("ZERO_H_BLK block must exist");
    let mut blk_text_h = None;
    let mut blk_mtext_h = None;
    for ent in &blk.entities {
        match &ent.kind {
            CadEntityKind::Text {
                raw_text, height, ..
            } if raw_text == "BLK_TEXT_ZERO" => blk_text_h = Some(*height),
            CadEntityKind::MText {
                raw_text, height, ..
            } if raw_text == "BLK_MTEXT_ZERO" => blk_mtext_h = Some(*height),
            _ => {}
        }
    }
    assert!(
        (blk_text_h.expect("BLK_TEXT_ZERO") - 0.0035).abs() < 1e-12,
        "block TEXT height=0 must inherit STYLE.fixed_height=0.0035, got {blk_text_h:?}"
    );
    assert!(
        (blk_mtext_h.expect("BLK_MTEXT_ZERO") - 0.0035).abs() < 1e-12,
        "block MTEXT height=0 must inherit STYLE.fixed_height=0.0035, got {blk_mtext_h:?}"
    );

    let model = doc
        .layouts
        .iter()
        .find(|l| !l.is_paper)
        .expect("Model layout must exist");
    let mut top_text_h = None;
    let mut top_mtext_h = None;
    let mut var_zero_h = None;
    let mut micro_explicit_h = None;
    let mut attrib_zero_h = None;
    for ent in &model.entities {
        match &ent.kind {
            CadEntityKind::Text {
                raw_text, height, ..
            } => match raw_text.as_str() {
                "TOP_TEXT_OMITTED" => top_text_h = Some(*height),
                "VAR_STYLE_ZERO" => var_zero_h = Some(*height),
                "MICRO_EXPLICIT" => micro_explicit_h = Some(*height),
                _ => {}
            },
            CadEntityKind::MText {
                raw_text, height, ..
            } if raw_text == "TOP_MTEXT_ZERO" => top_mtext_h = Some(*height),
            CadEntityKind::Insert { attribs, .. } => {
                for a in attribs {
                    if let CadEntityKind::Text {
                        raw_text, height, ..
                    } = &a.kind
                    {
                        if raw_text == "ATTRIB_ZERO_H" {
                            attrib_zero_h = Some(*height);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    assert!(
        (top_text_h.expect("TOP_TEXT_OMITTED") - 0.0035).abs() < 1e-12,
        "top TEXT with omitted group 40 must inherit STYLE.fixed_height=0.0035, got {top_text_h:?}"
    );
    assert!(
        (top_mtext_h.expect("TOP_MTEXT_ZERO") - 0.0035).abs() < 1e-12,
        "top MTEXT height=0 must inherit STYLE.fixed_height=0.0035, got {top_mtext_h:?}"
    );
    assert!(
        (attrib_zero_h.expect("ATTRIB_ZERO_H") - 0.0035).abs() < 1e-12,
        "ATTRIB height=0 must inherit STYLE.fixed_height=0.0035, got {attrib_zero_h:?}"
    );
    assert!(
        (var_zero_h.expect("VAR_STYLE_ZERO") - 2.5).abs() < 1e-12,
        "STYLE.fixed_height=0 must fall back to 2.5 (not $TEXTSIZE=0.2), got {var_zero_h:?}"
    );
    assert!(
        (micro_explicit_h.expect("MICRO_EXPLICIT") - 3.5e-6).abs() < 1e-15,
        "explicit micro height 3.5e-6 must be preserved verbatim, got {micro_explicit_h:?}"
    );
}

#[test]
fn v3_binary_dwg_zero_height_inherits_style_fixed_height_for_text_mtext_and_attrib() {
    use xcad_dwg_sandbox::dwg::container_r2004::unmask_r2004_header;

    struct Bw {
        buf: Vec<u8>,
        bits: usize,
    }
    impl Bw {
        fn new() -> Self {
            Self {
                buf: Vec::new(),
                bits: 0,
            }
        }
        fn bit(&mut self, b: bool) {
            if self.bits.is_multiple_of(8) {
                self.buf.push(0);
            }
            if b {
                self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
            }
            self.bits += 1;
        }
        fn u(&mut self, v: u64, n: usize) {
            for i in (0..n).rev() {
                self.bit(((v >> i) & 1) != 0);
            }
        }
        fn rc(&mut self, v: u8) {
            self.u(u64::from(v), 8);
        }
        fn bytes(&mut self, slice: &[u8]) {
            for &b in slice {
                self.rc(b);
            }
        }
        fn rs(&mut self, v: u16) {
            self.bytes(&v.to_le_bytes());
        }
        fn bs(&mut self, v: u16) {
            if v == 0 {
                self.u(2, 2);
            } else if v == 256 {
                self.u(3, 2);
            } else if v < 256 {
                self.u(1, 2);
                self.rc(v as u8);
            } else {
                self.u(0, 2);
                self.rs(v);
            }
        }
        fn bl(&mut self, v: u32) {
            if v == 0 {
                self.u(2, 2);
            } else if v < 256 {
                self.u(1, 2);
                self.rc(v as u8);
            } else {
                self.u(0, 2);
                self.bytes(&v.to_le_bytes());
            }
        }
        fn bd(&mut self, v: f64) {
            if v == 0.0 {
                self.u(2, 2);
            } else if v == 1.0 {
                self.u(1, 2);
            } else {
                self.u(0, 2);
                self.bytes(&v.to_le_bytes());
            }
        }
        fn rd(&mut self, v: f64) {
            self.bytes(&v.to_le_bytes());
        }
        fn bot(&mut self, v: u16) {
            if v < 0x100 {
                self.u(0, 2);
                self.rc(v as u8);
            } else if (0x1F0..0x2F0).contains(&v) {
                self.u(1, 2);
                self.rc((v - 0x1F0) as u8);
            } else {
                self.u(2, 2);
                self.rs(v);
            }
        }
        fn tu(&mut self, s: &str) {
            let units: Vec<u16> = s.encode_utf16().collect();
            self.bs(units.len() as u16);
            for u in units {
                self.rs(u);
            }
        }
        fn h_abs(&mut self, code: u8, val: u64) {
            if val == 0 {
                self.rc(code << 4);
            } else if val <= 0xFF {
                self.rc((code << 4) | 1);
                self.rc(val as u8);
            } else {
                self.rc((code << 4) | 2);
                self.rc((val >> 8) as u8);
                self.rc((val & 0xFF) as u8);
            }
        }
        fn append_bits(&mut self, other: &Bw) {
            for i in 0..other.bits {
                let b = (other.buf[i >> 3] >> (7 - (i & 7))) & 1;
                self.bit(b != 0);
            }
        }
    }
    fn push_umc(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    fn push_mc_pos(out: &mut Vec<u8>, mut v: u64) {
        loop {
            if v < 0x40 {
                out.push(v as u8);
                break;
            }
            out.push(((v & 0x7F) as u8) | 0x80);
            v >>= 7;
        }
    }
    let pack_r2010_obj = |dat: &Bw, str_opt: Option<&Bw>, hdl: &Bw| -> Vec<u8> {
        let mut body = Bw::new();
        body.append_bits(dat);
        if let Some(sb) = str_opt {
            body.append_bits(sb);
            body.rs(sb.bits as u16);
            body.bit(true);
        } else {
            body.bit(false);
        }
        let bitsize = body.bits;
        body.append_bits(hdl);
        let total_bytes = body.bits.div_ceil(8);
        let total_bits = total_bytes * 8;
        let hdl_bits = total_bits - bitsize;
        let mut raw = body.buf;
        raw.resize(total_bytes, 0);

        let mut rec = Vec::new();
        rec.extend_from_slice(&(total_bytes as u16).to_le_bytes());
        push_umc(&mut rec, hdl_bits as u64);
        rec.extend_from_slice(&raw);
        rec
    };

    // Minimal R2010 Header (ATTMODE=2).
    let mut hdat = Bw::new();
    for _ in 0..4 {
        hdat.bd(1.0);
    }
    hdat.bl(0);
    hdat.bl(0);
    for b in [
        true, true, false, false, true, true, false, true, false, false, true, false, false, false,
        false, true, true, false, true, false, false,
    ] {
        hdat.bit(b);
    }
    hdat.bs(1);
    hdat.bs(3020);
    hdat.bs(2);
    hdat.bs(4);
    hdat.bs(0);
    hdat.bs(0);
    hdat.bs(2); // ATTMODE = 2
    hdat.bs(0);
    for _ in 0..3 {
        hdat.bl(0);
    }
    for _ in 0..19 {
        hdat.bs(0);
    }
    hdat.bd(1.0);
    for _ in 0..20 {
        hdat.bd(0.0);
    }
    for _ in 0..11 {
        hdat.bl(0);
    }
    hdat.bs(256);
    hdat.bl(0);
    hdat.rc(0);
    hdat.h_abs(0, 0x200);
    hdat.bit(false);
    let hdr_bitsize = (hdat.bits + 32) as u32;
    for h in [0x10u64, 0x11, 0x12, 0x13, 0x14, 0x15] {
        hdat.h_abs(0, h);
    }
    let mut header_sec = vec![
        0xCF, 0x7B, 0x1F, 0x23, 0xFD, 0xDE, 0x38, 0xA9, 0x5F, 0x7C, 0x68, 0xB8, 0x4E, 0x6D, 0x33,
        0x5F,
    ];
    header_sec.extend_from_slice(&(hdat.buf.len() as u32).to_le_bytes());
    header_sec.extend_from_slice(&hdr_bitsize.to_le_bytes());
    header_sec.extend_from_slice(&hdat.buf);

    // Empty AcDb:Classes section.
    let mut cdat = Bw::new();
    cdat.bs(500);
    cdat.rc(0);
    cdat.rc(0);
    cdat.bit(true);
    cdat.bit(false);
    let cls_bitsize = (cdat.bits + 32) as u32;
    let mut classes_sec = vec![
        0x8D, 0xA1, 0xC4, 0xB8, 0xC4, 0xA9, 0xF8, 0xC5, 0xC0, 0xDC, 0xF4, 0x5F, 0xE7, 0xCF, 0xB6,
        0x8A,
    ];
    classes_sec.extend_from_slice(&(cdat.buf.len() as u32).to_le_bytes());
    classes_sec.extend_from_slice(&cls_bitsize.to_le_bytes());
    classes_sec.extend_from_slice(&cdat.buf);

    let write_r2010_ent_hdr = |d: &mut Bw, raw_type: u16, handle: u64, entmode: u64| {
        d.bot(raw_type);
        d.h_abs(0, handle);
        d.bs(0); // EED
        d.bit(false); // preview_exists
        d.u(entmode, 2);
        d.bl(0); // num_reactors
        d.bit(true); // is_xdic_missing
        d.bs(256); // ENC ByLayer
        d.bd(1.0); // ltype_scale
        d.u(0, 2); // ltype_flags
        d.u(0, 2); // material_flags
        d.u(0, 2); // plotstyle_flags
        d.rc(0); // shadow_flags
        d.bit(false);
        d.bit(false);
        d.bit(false);
        d.bs(0); // invisible
        d.rc(29); // linewt
    };

    let mut records: Vec<(u64, Vec<u8>)> = Vec::new();

    // 0x11 STYLE "XCAD_FIXED_35" with fixed_height = 0.0035
    {
        let mut d = Bw::new();
        d.bot(53);
        d.h_abs(0, 0x11);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        d.bit(false);
        d.bit(false);
        d.bd(0.0035); // fixed_height
        d.bd(1.0);
        d.bd(0.0);
        d.rc(0);
        d.bd(0.0035);
        let mut s = Bw::new();
        s.tu("XCAD_FIXED_35");
        s.tu("txt.shx");
        s.tu("");
        let mut h = Bw::new();
        h.h_abs(4, 1);
        h.h_abs(0, 0);
        records.push((0x11, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x20 BLOCK_HEADER "*Model_Space" owning INSERT 0x32
    {
        let mut d = Bw::new();
        d.bot(49);
        d.h_abs(0, 0x20);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        for _ in 0..5 {
            d.bit(false);
        }
        d.bl(1); // num_owned = 1
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.rc(0);
        d.bl(0);
        d.bs(0);
        d.bit(true);
        d.rc(0);
        let mut s = Bw::new();
        s.tu("*Model_Space");
        s.tu("");
        s.tu("");
        let mut h = Bw::new();
        h.h_abs(4, 1);
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        h.h_abs(4, 0x32); // owned: INSERT
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        records.push((0x20, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x21 BLOCK_HEADER "ZERO_H_BLK" owning TEXT 0x30 and MTEXT 0x31
    {
        let mut d = Bw::new();
        d.bot(49);
        d.h_abs(0, 0x21);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        for _ in 0..5 {
            d.bit(false);
        }
        d.bl(2); // num_owned = 2
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.rc(0);
        d.bl(0);
        d.bs(0);
        d.bit(true);
        d.rc(0);
        let mut s = Bw::new();
        s.tu("ZERO_H_BLK");
        s.tu("");
        s.tu("");
        let mut h = Bw::new();
        h.h_abs(4, 1);
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        h.h_abs(4, 0x30); // TEXT
        h.h_abs(4, 0x31); // MTEXT
        h.h_abs(0, 0);
        h.h_abs(0, 0);
        records.push((0x21, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x30 TEXT (type 1) inside ZERO_H_BLK with raw height = 0.0 and style = 0x11
    {
        let mut d = Bw::new();
        write_r2010_ent_hdr(&mut d, 1, 0x30, 0);
        d.rc(0xFF); // dataflags: only ins_pt, be, bt, height, text_value
        d.rd(0.0);
        d.rd(0.0);
        d.bit(true); // be = [0, 0, 1]
        d.bit(true); // bt = 0.0
        d.rd(0.0); // raw height = 0.0
        let mut s = Bw::new();
        s.tu("DWG_TEXT_ZERO");
        let mut h = Bw::new();
        h.h_abs(4, 0x21); // owner
        h.h_abs(4, 1); // layer
        h.h_abs(4, 0x11); // style = XCAD_FIXED_35
        records.push((0x30, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x31 MTEXT (type 44) inside ZERO_H_BLK with raw text_height = 0.0 and style = 0x11
    {
        let mut d = Bw::new();
        write_r2010_ent_hdr(&mut d, 44, 0x31, 0);
        d.bd(0.0);
        d.bd(0.01);
        d.bd(0.0); // ins_pt
        d.bd(0.0);
        d.bd(0.0);
        d.bd(1.0); // extrusion
        d.bd(1.0);
        d.bd(0.0);
        d.bd(0.0); // x_axis_dir
        d.bd(0.0); // rect_width
        d.bd(0.0); // rect_height (R2007+)
        d.bd(0.0); // raw text_height = 0.0
        d.bs(1); // attachment
        d.bs(5); // flow_dir
        d.bd(0.0); // extents_height
        d.bd(0.0); // extents_width
        d.bs(1); // ls_style
        d.bd(1.0); // ls_factor
        let mut s = Bw::new();
        s.tu("DWG_MTEXT_ZERO");
        let mut h = Bw::new();
        h.h_abs(4, 0x21); // owner
        h.h_abs(4, 1); // layer
        h.h_abs(4, 0x11); // style = XCAD_FIXED_35
        records.push((0x31, pack_r2010_obj(&d, Some(&s), &h)));
    }

    // 0x32 INSERT (type 7) in *Model_Space referencing ZERO_H_BLK with scale 10^5 and ATTRIB 0x33
    {
        let mut d = Bw::new();
        write_r2010_ent_hdr(&mut d, 7, 0x32, 2);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0); // ins_pt
        d.u(2, 2); // uniform scale
        d.rd(100_000.0);
        d.bd(0.0); // rotation
        d.bd(0.0);
        d.bd(0.0);
        d.bd(1.0); // extrusion
        d.bit(true); // has_attribs
        d.bl(1); // num_owned (R2004+)
        let mut h = Bw::new();
        h.h_abs(4, 1); // layer
        h.h_abs(4, 0x21); // block_header_handle
        h.h_abs(4, 0x33); // owned ATTRIB handle
        records.push((0x32, pack_r2010_obj(&d, None, &h)));
    }

    // 0x33 ATTRIB (type 2) owned by INSERT 0x32 with raw height = 0.0 and style = 0x11
    {
        let mut d = Bw::new();
        write_r2010_ent_hdr(&mut d, 2, 0x33, 0);
        d.rc(0xFF);
        d.rd(0.0);
        d.rd(0.0);
        d.bit(true); // be = [0, 0, 1]
        d.bit(true); // bt = 0.0
        d.rd(0.0); // raw height = 0.0
        d.rc(0); // is_locked_in_block (R2010+)
        d.bs(0); // field_length
        d.rc(0); // flags (visible)
        d.bit(false); // lock_pos (R2007+)
        let mut s = Bw::new();
        s.tu("DWG_ATTRIB_ZERO");
        s.tu("TAG_ZERO");
        let mut h = Bw::new();
        h.h_abs(4, 0x32); // owner
        h.h_abs(4, 1); // layer
        h.h_abs(4, 0x11); // style = XCAD_FIXED_35
        records.push((0x33, pack_r2010_obj(&d, Some(&s), &h)));
    }

    let mut objects_sec = Vec::new();
    let mut hbody = Vec::new();
    let mut prev_h = 0u64;
    let mut prev_off = 0u64;
    for (handle, rec) in &records {
        let off = objects_sec.len() as u64;
        push_umc(&mut hbody, handle - prev_h);
        push_mc_pos(&mut hbody, off - prev_off);
        prev_h = *handle;
        prev_off = off;
        objects_sec.extend_from_slice(rec);
    }
    let mut handles_sec = Vec::new();
    handles_sec.extend_from_slice(&((2 + hbody.len()) as u16).to_be_bytes());
    handles_sec.extend_from_slice(&hbody);
    handles_sec.extend_from_slice(&[0u8; 2]);
    handles_sec.extend_from_slice(&2u16.to_be_bytes());
    handles_sec.extend_from_slice(&[0u8; 2]);

    let sections = [
        ("AcDb:Header", header_sec),
        ("AcDb:Classes", classes_sec),
        ("AcDb:Handles", handles_sec),
        ("AcDb:AcDbObjects", objects_sec),
    ];
    let mut file = vec![0u8; 0x100];
    file[0..6].copy_from_slice(b"AC1024");
    file[0x12] = 0;
    file[0x13..0x15].copy_from_slice(&30u16.to_le_bytes());

    let mut page_map_raw = Vec::new();
    let mut info_raw = Vec::new();
    info_raw.extend_from_slice(&(sections.len() as u32).to_le_bytes());
    info_raw.extend_from_slice(&[0u8; 16]);
    let mut next_pid = 1i32;
    for (idx, (name, payload)) in sections.iter().enumerate() {
        let addr = file.len() as u32;
        let pid = next_pid;
        next_pid += 1;
        let sec_mask = 0x4164536Bu32 ^ addr;
        for w in [
            0x4163043Bu32,
            (idx + 1) as u32,
            payload.len() as u32,
            payload.len() as u32,
            0,
            0,
            0,
            0,
        ] {
            file.extend_from_slice(&(w ^ sec_mask).to_le_bytes());
        }
        file.extend_from_slice(payload);
        page_map_raw.extend_from_slice(&pid.to_le_bytes());
        page_map_raw.extend_from_slice(&((32 + payload.len()) as u32).to_le_bytes());

        info_raw.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        info_raw.extend_from_slice(&1u32.to_le_bytes());
        info_raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u32.to_le_bytes());
        info_raw.extend_from_slice(&1u32.to_le_bytes());
        info_raw.extend_from_slice(&((idx + 1) as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u32.to_le_bytes());
        let mut nbuf = [0u8; 64];
        nbuf[..name.len()].copy_from_slice(name.as_bytes());
        info_raw.extend_from_slice(&nbuf);
        info_raw.extend_from_slice(&pid.to_le_bytes());
        info_raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u64.to_le_bytes());
    }
    let info_pid = next_pid;
    next_pid += 1;
    file.extend_from_slice(&0x4163003Bu32.to_le_bytes());
    file.extend_from_slice(&(info_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&(info_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&1u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&info_raw);
    page_map_raw.extend_from_slice(&info_pid.to_le_bytes());
    page_map_raw.extend_from_slice(&((20 + info_raw.len()) as u32).to_le_bytes());

    let map_pid = next_pid;
    let map_addr = file.len() as u64;
    file.extend_from_slice(&0x41630E3Bu32.to_le_bytes());
    file.extend_from_slice(&(page_map_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&(page_map_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&1u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&page_map_raw);

    let mut plain_hdr = vec![0u8; 0x80];
    plain_hdr[0..11].copy_from_slice(b"AcFssFcAJMB");
    plain_hdr[0x50..0x54].copy_from_slice(&map_pid.to_le_bytes());
    plain_hdr[0x54..0x5C].copy_from_slice(&(map_addr - 0x100).to_le_bytes());
    plain_hdr[0x5C..0x60].copy_from_slice(&info_pid.to_le_bytes());
    plain_hdr[0x60..0x64].copy_from_slice(&(map_pid + 10).to_le_bytes());
    file[0x80..0x100].copy_from_slice(&unmask_r2004_header(&plain_hdr));

    let doc = parse_dwg_bytes(&file, &DwgSandboxConfig::default())
        .expect("synthetic V3 R2010 DWG must parse cleanly");
    let blk = doc
        .blocks
        .get("ZERO_H_BLK")
        .expect("ZERO_H_BLK block must exist");
    let mut text_h = None;
    let mut mtext_h = None;
    for ent in &blk.entities {
        match &ent.kind {
            CadEntityKind::Text {
                raw_text, height, ..
            } if raw_text == "DWG_TEXT_ZERO" => text_h = Some(*height),
            CadEntityKind::MText {
                raw_text, height, ..
            } if raw_text == "DWG_MTEXT_ZERO" => mtext_h = Some(*height),
            _ => {}
        }
    }
    assert!(
        (text_h.expect("DWG_TEXT_ZERO") - 0.0035).abs() < 1e-12,
        "DWG block TEXT height=0 must inherit STYLE.fixed_height=0.0035, got {text_h:?}"
    );
    assert!(
        (mtext_h.expect("DWG_MTEXT_ZERO") - 0.0035).abs() < 1e-12,
        "DWG block MTEXT height=0 must inherit STYLE.fixed_height=0.0035, got {mtext_h:?}"
    );

    let model = doc
        .layouts
        .iter()
        .find(|l| !l.is_paper)
        .expect("Model layout");
    let mut attrib_h = None;
    for ent in &model.entities {
        if let CadEntityKind::Insert { attribs, .. } = &ent.kind {
            for a in attribs {
                if let CadEntityKind::Text {
                    raw_text, height, ..
                } = &a.kind
                {
                    if raw_text == "DWG_ATTRIB_ZERO" {
                        attrib_h = Some(*height);
                    }
                }
            }
        }
    }
    assert!(
        (attrib_h.expect("DWG_ATTRIB_ZERO") - 0.0035).abs() < 1e-12,
        "DWG INSERT ATTRIB height=0 must inherit STYLE.fixed_height=0.0035, got {attrib_h:?}"
    );
}

#[test]
fn micro_scale_paragraph_indent_tabs_and_wrap_preserve_scale_homogeneity() {
    use xcad_dwg_sandbox::{decode_mtext, is_cjk_char, wrap_mtext_block_with_measure};

    let h_ref = 350.0_f64;

    // 1a. Relative \pxi-2,l3,t5; scales linearly across H = 350.0, 0.0035 (1e-5x), and 3.5e-6 (1e-8x).
    let px_block = decode_mtext(r"\pxi-2,l3,t5;1.	ABCDEFGH");
    let px_fmt = &px_block.paragraph_formats[0];
    let px_ref_x0 = px_fmt.line_start_x(true, h_ref);
    let px_ref_x1 = px_fmt.line_start_x(false, h_ref);
    let px_ref_tab = px_fmt.next_tab_stop_world(px_ref_x0 + 1.2 * h_ref, h_ref);
    let px_ref_wrap =
        wrap_mtext_block_with_measure(&px_block, h_ref, 1.0, 10.0 * h_ref, |ch, _st, eh, wf| {
            eh * wf * if is_cjk_char(ch) { 1.0 } else { 0.6 }
        });

    for lambda in [1.0e-5_f64, 1.0e-8_f64] {
        let h = h_ref * lambda;
        let x0 = px_fmt.line_start_x(true, h);
        let x1 = px_fmt.line_start_x(false, h);
        let tab = px_fmt.next_tab_stop_world(x0 + 1.2 * h, h);
        assert!(
            ((x0 / lambda) - px_ref_x0).abs() < 1.0e-9,
            "\\px lambda={lambda}: first-line offset {x0} scaled to {}, expected {px_ref_x0}",
            x0 / lambda
        );
        assert!(
            ((x1 / lambda) - px_ref_x1).abs() < 1.0e-9,
            "\\px lambda={lambda}: wrap offset {x1} scaled to {}, expected {px_ref_x1}",
            x1 / lambda
        );
        assert!(
            ((tab / lambda) - px_ref_tab).abs() < 1.0e-9,
            "\\px lambda={lambda}: tab stop {tab} scaled to {}, expected {px_ref_tab}",
            tab / lambda
        );
        let wrapped =
            wrap_mtext_block_with_measure(&px_block, h, 1.0, 10.0 * h, |ch, _st, eh, wf| {
                eh * wf * if is_cjk_char(ch) { 1.0 } else { 0.6 }
            });
        assert_eq!(
            wrapped.paragraphs.len(),
            px_ref_wrap.paragraphs.len(),
            "\\px lambda={lambda}: wrapped line count diverged"
        );
        for (i, (&ox, &ref_ox)) in wrapped
            .line_x_offsets
            .iter()
            .zip(px_ref_wrap.line_x_offsets.iter())
            .enumerate()
        {
            assert!(
                ((ox / lambda) - ref_ox).abs() < 1.0e-9,
                "\\px lambda={lambda} line {i}: offset {} vs {ref_ox}",
                ox / lambda
            );
        }
    }

    // 1b. Proportionally scaled world-unit \pi{-2*H},l{3*H},t{5*H}; scales linearly across
    //     H = 350.0, 0.0035 (1e-5x), and 3.5e-6 (1e-8x) with identical wrapping & tab stops.
    let make_world_p_block = |h: f64| {
        decode_mtext(&format!(
            "\\pi{:.12},l{:.12},t{:.12};1.\tABCDEFGH",
            -2.0 * h,
            3.0 * h,
            5.0 * h
        ))
    };
    let wp_ref_block = make_world_p_block(h_ref);
    let wp_ref_fmt = &wp_ref_block.paragraph_formats[0];
    let wp_ref_x0 = wp_ref_fmt.line_start_x(true, h_ref);
    let wp_ref_x1 = wp_ref_fmt.line_start_x(false, h_ref);
    let wp_ref_tab = wp_ref_fmt.next_tab_stop_world(wp_ref_x0 + 1.2 * h_ref, h_ref);
    let wp_ref_wrap = wrap_mtext_block_with_measure(
        &wp_ref_block,
        h_ref,
        1.0,
        10.0 * h_ref,
        |ch, _st, eh, wf| eh * wf * if is_cjk_char(ch) { 1.0 } else { 0.6 },
    );
    assert!((wp_ref_x0 - px_ref_x0).abs() < 1.0e-9);
    assert!((wp_ref_x1 - px_ref_x1).abs() < 1.0e-9);
    assert!((wp_ref_tab - px_ref_tab).abs() < 1.0e-9);

    for lambda in [1.0e-5_f64, 1.0e-8_f64] {
        let h = h_ref * lambda;
        let block = make_world_p_block(h);
        let fmt = &block.paragraph_formats[0];
        let x0 = fmt.line_start_x(true, h);
        let x1 = fmt.line_start_x(false, h);
        let tab = fmt.next_tab_stop_world(x0 + 1.2 * h, h);
        assert!(
            ((x0 / lambda) - wp_ref_x0).abs() < 1.0e-6,
            "world \\p lambda={lambda}: first-line offset {x0} scaled to {}, expected {wp_ref_x0}",
            x0 / lambda
        );
        assert!(
            ((x1 / lambda) - wp_ref_x1).abs() < 1.0e-6,
            "world \\p lambda={lambda}: wrap offset {x1} scaled to {}, expected {wp_ref_x1}",
            x1 / lambda
        );
        assert!(
            ((tab / lambda) - wp_ref_tab).abs() < 1.0e-6,
            "world \\p lambda={lambda}: tab stop {tab} scaled to {}, expected {wp_ref_tab}",
            tab / lambda
        );
        let wrapped = wrap_mtext_block_with_measure(&block, h, 1.0, 10.0 * h, |ch, _st, eh, wf| {
            eh * wf * if is_cjk_char(ch) { 1.0 } else { 0.6 }
        });
        assert_eq!(
            wrapped.paragraphs.len(),
            wp_ref_wrap.paragraphs.len(),
            "world \\p lambda={lambda}: wrapped line count diverged"
        );
    }

    // 2. Sub-unit height H = 0.5 (e.g. imperial/meter drawings): \p without 'x' stays world-unit,
    //    while \px with 'x' stays relative em multiple.
    let sub_p1 = decode_mtext(r"\pl1;SubUnitWorld1");
    assert!(
        (sub_p1.paragraph_formats[0].resolve_world(0.5).left_indent - 1.0).abs() < 1.0e-9,
        "\\pl1; at H=0.5 must resolve to 1.0 world units"
    );
    let sub_p3 = decode_mtext(r"\pl3;SubUnitWorld3");
    assert!(
        (sub_p3.paragraph_formats[0].resolve_world(0.5).left_indent - 3.0).abs() < 1.0e-9,
        "\\pl3; at H=0.5 must resolve to 3.0 world units"
    );
    let sub_px1 = decode_mtext(r"\pxl1;SubUnitRel1");
    assert!(
        (sub_px1.paragraph_formats[0].resolve_world(0.5).left_indent - 0.5).abs() < 1.0e-9,
        "\\pxl1; at H=0.5 must resolve to 0.5 (1.0 em)"
    );

    // 3. Ordinary world-unit \pl20; at H = 100.0 preserves 20.0 world units.
    let p_small_world = decode_mtext(r"\pl20;SmallWorldIndent");
    let resolved_small = p_small_world.paragraph_formats[0].resolve_world(100.0);
    assert!(
        (resolved_small.left_indent - 20.0).abs() < 1.0e-9,
        "\\pl20; at H=100.0 must preserve world-unit 20.0, got {}",
        resolved_small.left_indent
    );

    // 4. Legacy H = 500.0 world-unit (\pi-1000,l1500,t500;) and small-value compat (\pi-2,l3;).
    let p_world = decode_mtext(r"\pi-1000,l1500,t500;1.	LegacyWorld");
    let resolved = p_world.paragraph_formats[0].resolve_world(500.0);
    assert!((resolved.first_indent - (-1000.0)).abs() < 1.0e-9);
    assert!((resolved.left_indent - 1500.0).abs() < 1.0e-9);
    assert_eq!(resolved.tab_stops, vec![500.0]);

    let p_compat = decode_mtext(r"\pi-2,l3;LegacyCompat");
    let resolved_compat = p_compat.paragraph_formats[0].resolve_world(500.0);
    assert!((resolved_compat.first_indent - (-1000.0)).abs() < 1.0e-9);
    assert!((resolved_compat.left_indent - 1500.0).abs() < 1.0e-9);
}

struct SyntheticText2Record<'a> {
    msg: &'a str,
    pos: [f64; 3],
    height: f64,
    x_scale: f64,
    typeface: &'a str,
    font_file: &'a str,
    bigfont_file: &'a str,
    bold: bool,
    italic: bool,
}

fn build_text2_unicode_proxy_stream(records: &[SyntheticText2Record<'_>]) -> Vec<u8> {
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

    let mut body = Vec::new();
    for rec in records {
        let mut payload = Vec::new();
        for v in rec.pos {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0.0f64, 0.0, 1.0] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        for v in [1.0f64, 0.0, 0.0] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        push_utf16_aligned(&mut payload, rec.msg);
        payload.extend_from_slice(&(-1i32).to_le_bytes()); // char_len
        payload.extend_from_slice(&0u32.to_le_bytes()); // raw_flag
        payload.extend_from_slice(&rec.height.to_le_bytes());
        payload.extend_from_slice(&rec.x_scale.to_le_bytes());
        payload.extend_from_slice(&0.0f64.to_le_bytes()); // oblique
        payload.extend_from_slice(&1.0f64.to_le_bytes()); // tracking
        for _ in 0..5 {
            payload.extend_from_slice(&0u32.to_le_bytes()); // backward/upside/vert/over/under
        }
        payload.extend_from_slice(&(u32::from(rec.bold)).to_le_bytes());
        payload.extend_from_slice(&(u32::from(rec.italic)).to_le_bytes());
        payload.extend_from_slice(&134u32.to_le_bytes()); // charset
        payload.extend_from_slice(&0u32.to_le_bytes()); // pitch_family
        push_utf16_aligned(&mut payload, rec.typeface);
        push_utf16_aligned(&mut payload, rec.font_file);
        push_utf16_aligned(&mut payload, rec.bigfont_file);

        let rec_size = (8 + payload.len()) as u32;
        body.extend_from_slice(&rec_size.to_le_bytes());
        body.extend_from_slice(&0x26i32.to_le_bytes());
        body.extend_from_slice(&payload);
    }

    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

#[test]
fn proxy_graphics_text2_unicode_propagates_gdi_typeface_flags_and_distinct_style_hashes() {
    use xcad_dwg_sandbox::{
        expand_custom_proxies_fallback, expand_document_custom_entities, CadCustomEntity,
        CadDocument, CadEntity, CadEntityCommon, CadLayout, CadTextStyleFontFlags,
    };

    let stream = build_text2_unicode_proxy_stream(&[
        SyntheticText2Record {
            msg: "6F(",
            pos: [0.0, 0.0, 0.0],
            height: 100.0,
            x_scale: 0.6,
            typeface: "Microsoft YaHei Light",
            font_file: "",
            bigfont_file: "",
            bold: true,
            italic: true,
        },
        SyntheticText2Record {
            msg: "6F(",
            pos: [100.0, 0.0, 0.0],
            height: 100.0,
            x_scale: 0.6,
            typeface: "Microsoft YaHei Light",
            font_file: "",
            bigfont_file: "",
            bold: false,
            italic: false,
        },
        SyntheticText2Record {
            msg: "SHX",
            pos: [200.0, 0.0, 0.0],
            height: 100.0,
            x_scale: 1.0,
            typeface: "",
            font_file: "simplex.shx",
            bigfont_file: "gbcbig.shx",
            bold: false,
            italic: false,
        },
    ]);

    let make_doc = || {
        let mut doc = CadDocument::new("DWG");
        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(CadCustomEntity {
                    dxf_class_name: "XCAD_SYNTHETIC_PROXY".to_string(),
                    proxy_graphics: stream.clone(),
                    ..CadCustomEntity::default()
                }),
            }],
        });
        doc
    };

    // Legacy FNV-1a hash of ("simplex.shx", "gbcbig.shx") when typeface="" && !bold && !italic.
    let expected_legacy_shx_style = {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in b"simplex.shx" {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xFF;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        for b in b"gbcbig.shx" {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("__xcad_proxy_style_{h:016x}")
    };

    for use_aec_expander in [true, false] {
        let mut doc = make_doc();
        if use_aec_expander {
            expand_document_custom_entities(&mut doc);
        } else {
            expand_custom_proxies_fallback(&mut doc);
        }

        let ents = &doc.layouts[0].entities;
        assert_eq!(ents.len(), 3, "mode={use_aec_expander}: expected 3 texts");

        let style_names: Vec<&str> = ents
            .iter()
            .map(|e| match &e.kind {
                CadEntityKind::Text { style, .. } => style.as_str(),
                other => panic!("expected Text, got {other:?}"),
            })
            .collect();

        // 1. Bold+italic TrueType style vs regular TrueType style must not collide.
        assert_ne!(
            style_names[0], style_names[1],
            "mode={use_aec_expander}: bold/italic flags must produce distinct style names"
        );
        assert_ne!(style_names[0], style_names[2]);
        assert_ne!(style_names[1], style_names[2]);

        // 2. Pure SHX (empty typeface, !bold, !italic) keeps exact legacy hash.
        assert_eq!(
            style_names[2], expected_legacy_shx_style,
            "mode={use_aec_expander}: pure SHX proxy style must keep exact legacy hash"
        );

        // 3. First style: font_file == "", style_meta.ttf_family == "Microsoft YaHei Light", bold+italic true.
        let st0 = doc
            .styles
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(style_names[0]))
            .expect("style[0] must be registered on doc.styles");
        assert_eq!(
            st0.font_file, "",
            "mode={use_aec_expander}: GDI typeface must not masquerade as CadTextStyle.font_file"
        );
        let key0 = style_names[0].to_ascii_uppercase();
        let meta0 = doc
            .style_meta
            .get(&key0)
            .expect("style[0] must populate doc.style_meta");
        assert_eq!(meta0.ttf_family, "Microsoft YaHei Light");
        let flags0 = doc
            .style_font_flags
            .get(&key0)
            .copied()
            .expect("style[0] must populate doc.style_font_flags");
        assert_eq!(
            flags0,
            CadTextStyleFontFlags {
                bold: true,
                italic: true,
            }
        );

        // 4. Second style (regular): style_meta populated, style_font_flags absent.
        let key1 = style_names[1].to_ascii_uppercase();
        let meta1 = doc
            .style_meta
            .get(&key1)
            .expect("style[1] must populate doc.style_meta");
        assert_eq!(meta1.ttf_family, "Microsoft YaHei Light");
        assert!(
            !doc.style_font_flags.contains_key(&key1),
            "mode={use_aec_expander}: regular style must not emit spurious bold/italic flags"
        );
    }
}

#[test]
fn truetype_font_style_detection_is_source_aware_and_preserves_custom_shx_boundary() {
    use xcad_dwg_sandbox::{
        expand_document_custom_entities, is_truetype_font_style, CadCustomEntity, CadDocument,
        CadEntity, CadEntityCommon, CadLayout,
    };

    // 1. Source-aware GDI typeface ("Technical", empty font_file) via 0x26 Text2Unicode.
    let stream = build_text2_unicode_proxy_stream(&[SyntheticText2Record {
        msg: "TECH-01",
        pos: [0.0, 0.0, 0.0],
        height: 100.0,
        x_scale: 1.0,
        typeface: "Technical",
        font_file: "",
        bigfont_file: "",
        bold: false,
        italic: false,
    }]);
    let mut doc = CadDocument::new("DWG");
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: vec![CadEntity {
            common: CadEntityCommon::default(),
            kind: CadEntityKind::CustomProxy(CadCustomEntity {
                dxf_class_name: "XCAD_SYNTHETIC_PROXY".to_string(),
                proxy_graphics: stream,
                ..CadCustomEntity::default()
            }),
        }],
    });
    expand_document_custom_entities(&mut doc);

    let style_name = match &doc.layouts[0].entities[0].kind {
        CadEntityKind::Text { style, .. } => style.as_str(),
        other => panic!("expected Text, got {other:?}"),
    };
    let st = doc
        .styles
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(style_name))
        .expect("synthetic style must exist");
    let ttf_family = doc
        .style_meta
        .get(&style_name.to_ascii_uppercase())
        .map(|m| m.ttf_family.as_str())
        .unwrap_or("");
    assert_eq!(st.font_file, "");
    assert_eq!(ttf_family, "Technical");
    assert!(
        is_truetype_font_style(&st.font_file, ttf_family),
        "source-aware GDI typeface 'Technical' must resolve as TrueType"
    );

    // 2. Mainstream extensionless TrueType font_file variants must resolve as TrueType.
    for ttf_name in [
        "msyhl",
        "Microsoft YaHei Light",
        "Microsoft YaHei UI",
        "DengXian Light",
        "dengl",
        "Arial Narrow",
        "arialn",
        "calibri",
        "Segoe UI",
        "PingFang SC",
    ] {
        assert!(
            is_truetype_font_style(ttf_name, ""),
            "mainstream extensionless TrueType '{ttf_name}' must resolve as TrueType"
        );
    }

    // 3. Custom extensionless engineering SHX names must strictly remain SHX (false).
    for shx_name in ["JZFZ_ENA", "SYSZ", "$ GAD E", "COMPLEX", "GBENOR"] {
        assert!(
            !is_truetype_font_style(shx_name, ""),
            "custom extensionless SHX '{shx_name}' must NOT be misclassified as TrueType"
        );
    }
}

#[test]
fn proxy_graphics_text2_flags_only_inherits_standard_style_and_fixed_height() {
    use xcad_dwg_sandbox::{
        expand_custom_proxies_fallback, expand_document_custom_entities, CadCustomEntity,
        CadDocument, CadEntity, CadEntityCommon, CadLayout, CadTextStyle, CadTextStyleFontFlags,
        CadTextStyleMeta,
    };

    // 0x26 Text2Unicode with bold=true, italic=false and ALL font fields empty.
    let stream = build_text2_unicode_proxy_stream(&[SyntheticText2Record {
        msg: "BOLD-STD",
        pos: [0.0, 0.0, 0.0],
        height: 0.0,
        x_scale: 1.0,
        typeface: "",
        font_file: "",
        bigfont_file: "",
        bold: true,
        italic: false,
    }]);

    let make_doc = || {
        let mut doc = CadDocument::new("DWG");
        doc.styles
            .retain(|s| !s.name.eq_ignore_ascii_case("Standard"));
        doc.styles.push(CadTextStyle {
            name: "Standard".to_string(),
            font_file: "msyh.ttc".to_string(),
            bigfont_file: String::new(),
            width_factor: 0.85,
            oblique_rad: 0.0,
        });
        doc.style_meta.insert(
            "STANDARD".to_string(),
            CadTextStyleMeta {
                fixed_height: 3.5,
                ttf_family: "Microsoft YaHei".to_string(),
            },
        );
        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(CadCustomEntity {
                    dxf_class_name: "XCAD_SYNTHETIC_PROXY".to_string(),
                    proxy_graphics: stream.clone(),
                    ..CadCustomEntity::default()
                }),
            }],
        });
        doc
    };

    for use_aec_expander in [true, false] {
        let mut doc = make_doc();
        if use_aec_expander {
            expand_document_custom_entities(&mut doc);
        } else {
            expand_custom_proxies_fallback(&mut doc);
        }

        let (style_name, emitted_height) = match &doc.layouts[0].entities[0].kind {
            CadEntityKind::Text { style, height, .. } => (style.as_str(), *height),
            other => panic!("expected Text, got {other:?}"),
        };
        assert_ne!(style_name, "Standard");
        assert!(
            (emitted_height - 3.5).abs() < 1.0e-9,
            "mode={use_aec_expander}: zero-height flags-only 0x26 record must inherit Standard.fixed_height (3.5), not fallback 2.5, got {emitted_height}"
        );

        let st = doc
            .styles
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(style_name))
            .expect("flags-only synthetic style must be registered");
        assert_eq!(
            st.font_file, "msyh.ttc",
            "mode={use_aec_expander}: flags-only proxy style must inherit Standard.font_file"
        );
        assert!(
            (st.width_factor - 0.85).abs() < 1.0e-9,
            "mode={use_aec_expander}: flags-only proxy style must inherit Standard.width_factor"
        );

        let key = style_name.to_ascii_uppercase();
        let meta = doc
            .style_meta
            .get(&key)
            .expect("flags-only proxy style must inherit Standard style_meta");
        assert_eq!(meta.ttf_family, "Microsoft YaHei");
        assert!(
            (meta.fixed_height - 3.5).abs() < 1.0e-9,
            "mode={use_aec_expander}: flags-only proxy style must inherit Standard.fixed_height"
        );

        let flags = doc
            .style_font_flags
            .get(&key)
            .copied()
            .expect("flags-only proxy style must preserve bold/italic flags");
        assert_eq!(
            flags,
            CadTextStyleFontFlags {
                bold: true,
                italic: false,
            }
        );
    }
}

#[test]
fn proxy_graphics_text2_mixed_explicit_and_flags_only_preserve_distinct_styles_both_orders() {
    use xcad_dwg_sandbox::{
        expand_document_custom_entities, CadCustomEntity, CadDocument, CadEntity, CadEntityCommon,
        CadLayout, CadTextStyle, CadTextStyleMeta,
    };

    let explicit_rec = || SyntheticText2Record {
        msg: "EXPLICIT-BOLD",
        pos: [0.0, 0.0, 0.0],
        height: 0.0,
        x_scale: 1.0,
        typeface: "Microsoft YaHei",
        font_file: "msyh.ttc",
        bigfont_file: "",
        bold: true,
        italic: false,
    };
    let flags_only_rec = || SyntheticText2Record {
        msg: "STD-BOLD",
        pos: [100.0, 0.0, 0.0],
        height: 0.0,
        x_scale: 1.0,
        typeface: "",
        font_file: "",
        bigfont_file: "",
        bold: true,
        italic: false,
    };

    for explicit_first in [true, false] {
        let recs = if explicit_first {
            vec![explicit_rec(), flags_only_rec()]
        } else {
            vec![flags_only_rec(), explicit_rec()]
        };
        let stream = build_text2_unicode_proxy_stream(&recs);

        let mut doc = CadDocument::new("DWG");
        doc.styles
            .retain(|s| !s.name.eq_ignore_ascii_case("Standard"));
        doc.styles.push(CadTextStyle {
            name: "Standard".to_string(),
            font_file: "msyh.ttc".to_string(),
            bigfont_file: String::new(),
            width_factor: 0.85,
            oblique_rad: 0.0,
        });
        doc.style_meta.insert(
            "STANDARD".to_string(),
            CadTextStyleMeta {
                fixed_height: 3.5,
                ttf_family: "Microsoft YaHei".to_string(),
            },
        );
        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(CadCustomEntity {
                    dxf_class_name: "XCAD_SYNTHETIC_PROXY".to_string(),
                    proxy_graphics: stream,
                    ..CadCustomEntity::default()
                }),
            }],
        });

        expand_document_custom_entities(&mut doc);

        let ents = &doc.layouts[0].entities;
        assert_eq!(ents.len(), 2);

        let mut exp_style = None;
        let mut exp_h = None;
        let mut std_style = None;
        let mut std_h = None;
        for ent in ents {
            match &ent.kind {
                CadEntityKind::Text {
                    raw_text,
                    style,
                    height,
                    ..
                } if raw_text == "EXPLICIT-BOLD" => {
                    exp_style = Some(style.as_str());
                    exp_h = Some(*height);
                }
                CadEntityKind::Text {
                    raw_text,
                    style,
                    height,
                    ..
                } if raw_text == "STD-BOLD" => {
                    std_style = Some(style.as_str());
                    std_h = Some(*height);
                }
                other => panic!("unexpected entity: {other:?}"),
            }
        }
        let exp_style = exp_style.expect("explicit text must exist");
        let std_style = std_style.expect("flags-only text must exist");
        let exp_h = exp_h.unwrap();
        let std_h = std_h.unwrap();

        assert_ne!(
            exp_style, std_style,
            "explicit_first={explicit_first}: explicit and flags-only Standard-inherited styles must never collide"
        );
        assert!(
            (exp_h - 2.5).abs() < 1.0e-9,
            "explicit_first={explicit_first}: explicit zero-height record must resolve to fallback 2.5, got {exp_h}"
        );
        assert!(
            (std_h - 3.5).abs() < 1.0e-9,
            "explicit_first={explicit_first}: flags-only zero-height record must inherit Standard.fixed_height 3.5, got {std_h}"
        );
        let st_exp = doc
            .styles
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(exp_style))
            .expect("explicit synthetic style registered");
        let st_std = doc
            .styles
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(std_style))
            .expect("Standard-inherited synthetic style registered");
        assert!((st_exp.width_factor - 1.0).abs() < 1.0e-9);
        assert!((st_std.width_factor - 0.85).abs() < 1.0e-9);
    }
}
