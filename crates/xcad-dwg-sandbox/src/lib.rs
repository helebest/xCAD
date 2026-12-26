//! xCAD CAD container sniffer, pure-Rust DXF parser, pure-Rust native DWG reader,
//! shared text control code decoder, and safe SHX/BigFont vector font VM.

pub mod aec;
pub mod dwg;
pub mod dxf;
pub mod ir;
pub mod ole;
pub mod proxy_graphics;
pub mod shx;
pub mod sniff;
pub mod text_codes;

pub use aec::{
    expand_custom_entity, expand_custom_entity_with_options, expand_document_custom_entities,
    expand_document_custom_entities_with_options, is_ephemeral_sheet_em_handle,
    lookup_cjk_advance_norm, AecBitStreamReader, AecCipherCursor, AecClassKind, AecEntityHeader,
    AecExpandOptions, AecExpandOutput, AecExpandTelemetry, StandardAecBitWriter,
    StandardAecClassKind, StandardAecEngine, StandardAecGroup, StandardAecReader,
    StandardDecodeOutcome, StandardStreamRemainders,
};
pub use dwg::{
    collect_bounded_spatial_filters, count_common_entity_handles, effective_sandbox_budget,
    extract_unknown_entity_custom_handles, locate_r2007_string_stream, parse_dwg_bytes,
    parse_dwg_bytes_with_options, CommonEntityHandleFlags, DwgRelease, DwgSandboxConfig,
    DEFAULT_DWG_MEMORY_CAP_BYTES, DEFAULT_DWG_TIMEOUT, DEFAULT_MAX_DWG_OBJECTS,
    LARGE_DWG_MEMORY_CAP_BYTES, LARGE_DWG_THRESHOLD_BYTES, LARGE_DWG_TIMEOUT,
    MAX_DWG_MEMORY_CAP_BYTES, MAX_TOTAL_SPATIAL_FILTER_VERTS,
};
pub use dxf::{encoding_from_dwgcodepage, parse_dxf_bytes, parse_dxf_bytes_with_options};
pub use encoding_rs::Encoding;
pub use ir::{
    chain_hatch_loop_edges, chain_hatch_loop_multi_cycles, resolve_effective_local_text_height,
    unwrap_keyhole_spatial_filter, CadBlock, CadColor, CadCustomEntity, CadDocument,
    CadEmbeddedRaster, CadEntity, CadEntityCommon, CadEntityKind, CadHatchDefLine, CadHatchLoop,
    CadLayer, CadLayout, CadLayoutMeta, CadLinetype, CadLinetypeElement, CadLineweight,
    CadMTextLineSpacing, CadOle2Frame, CadOleText, CadPolylineVertex, CadRasterImage, CadTextStyle,
    CadTextStyleFontFlags, CadTextStyleMeta, CadViewport, SandboxError,
    DEFAULT_FALLBACK_TEXT_HEIGHT, MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT,
};
pub use proxy_graphics::{
    expand_custom_proxies_fallback, has_drawable_proxy_graphics, ProxyGraphicsDecoder,
    ProxyGraphicsOutput,
};
pub use shx::{
    build_xcad_simplex_shx, ShxEvalState, ShxFont, ShxFormat, ShxGlyph, ShxStroke,
    MAX_SUBSHAPE_DEPTH,
};
pub use sniff::{sniff_container, ContainerFormat, TextEncoding, BINARY_DXF_MAGIC};
pub use text_codes::{
    decode_mtext, decode_single_line_text, decode_single_line_text_for_font,
    decode_unicode_and_mif_escapes, is_cjk_char, is_engineering_rebar_font, is_truetype_font_style,
    lookup_builtin_family_ascii_advance_norm, lookup_builtin_raw_family_ascii_advance_norm,
    map_percent_numeric_code, wrap_mtext_block, wrap_mtext_block_with_measure, DecodedTextBlock,
    DecodedTextSpan, InlineStyle, ParagraphFormatting, ResolvedParagraphFormatting, StackStyle,
    REBAR_ALT_PUA_BASE, REBAR_GRADE1_CHAR, REBAR_GRADE2_CHAR, REBAR_GRADE3_CHAR, REBAR_GRADE4_CHAR,
    REBAR_PUA_BASE, STEEL_SECTION_ALT_PUA_BASE, STEEL_SECTION_PUA_BASE,
};

/// Parses arbitrary CAD bytes (DWG, Binary DXF, or ASCII DXF) purely by magic-byte sniffing,
/// completely ignoring filename extensions.
pub fn parse_cad_bytes(
    bytes: &[u8],
    config: &DwgSandboxConfig,
) -> Result<CadDocument, SandboxError> {
    parse_cad_bytes_with_options(bytes, config, &AecExpandOptions::default()).map(|(doc, _)| doc)
}

/// Parses arbitrary CAD bytes with explicit [`AecExpandOptions`], returning both the normalized
/// [`CadDocument`] and custom-entity routing/remainder telemetry.
pub fn parse_cad_bytes_with_options(
    bytes: &[u8],
    config: &DwgSandboxConfig,
    expand_opts: &AecExpandOptions,
) -> Result<(CadDocument, AecExpandTelemetry), SandboxError> {
    match sniff_container(bytes) {
        ContainerFormat::Dwg { .. } => parse_dwg_bytes_with_options(bytes, config, expand_opts),
        ContainerFormat::BinaryDxf | ContainerFormat::AsciiDxf { .. } => {
            parse_dxf_bytes_with_options(bytes, expand_opts)
        }
        ContainerFormat::Unknown => Err(SandboxError::UnsupportedFormat(
            "unrecognized CAD container magic".to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::path::Path;

    #[test]
    fn native_rust_dwg_parses_r2000_cp936_dwg_and_wrong_extension_magic_sniff() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sample_r2000_cp936.dwg");
        let bytes = std::fs::read(&fixture).expect("sample_r2000_cp936.dwg fixture must exist");
        assert_eq!(
            sniff_container(&bytes),
            ContainerFormat::Dwg {
                version: "AC1015".to_string()
            }
        );

        let cfg = DwgSandboxConfig::default();
        let doc1 = parse_cad_bytes(&bytes, &cfg).expect("pure-Rust DWG decode must succeed");
        let doc2 = parse_dwg_bytes(&bytes, &cfg).expect("direct DWG decode must succeed");
        assert_eq!(doc1.source_format, "dwg");
        assert_eq!(doc2.source_format, "dwg");
        assert_eq!(doc1.header.version, "AC1015");
        assert_eq!(doc1.layouts.len(), doc2.layouts.len());

        let model = doc1
            .layouts
            .iter()
            .find(|l| !l.is_paper)
            .expect("model layout must exist");

        let mut saw_line = false;
        let mut saw_circle = false;
        let mut saw_closed_poly = false;
        let mut saw_chinese_text = false;

        for ent in &model.entities {
            match &ent.kind {
                CadEntityKind::Line { .. } => saw_line = true,
                CadEntityKind::Circle { radius, .. } => {
                    assert!((*radius - 100.0).abs() < 1e-6);
                    saw_circle = true;
                }
                CadEntityKind::LwPolyline {
                    closed, vertices, ..
                } => {
                    assert!(
                        *closed,
                        "DWG LWPOLYLINE 0x200 flag must normalize to closed=true"
                    );
                    assert_eq!(vertices.len(), 4);
                    saw_closed_poly = true;
                }
                CadEntityKind::Text { raw_text, .. } => {
                    let decoded = decode_single_line_text(raw_text).plain_text();
                    assert!(
                        decoded.contains("建筑平面图"),
                        "pre-R2007 CP936 Chinese text must decode cleanly, got: {decoded:?} (raw={raw_text:?})"
                    );
                    assert!(
                        decoded.contains("⌀25"),
                        "%%c must decode to diameter symbol"
                    );
                    assert!(
                        decoded.contains(REBAR_GRADE3_CHAR),
                        "%%132 must decode to rebar Grade III PUA glyph"
                    );
                    saw_chinese_text = true;
                }
                _ => {}
            }
        }

        assert!(saw_line, "expected LINE entity from DWG");
        assert!(saw_circle, "expected CIRCLE entity from DWG");
        assert!(
            saw_closed_poly,
            "expected closed LWPOLYLINE entity from DWG"
        );
        assert!(
            saw_chinese_text,
            "expected CP936 Chinese TEXT entity from DWG"
        );

        // Verify DWG LWPOLYLINE PLINEGEN flag bit 0x100 (256), NOT 0x80.
        assert_eq!(
            CadDocument::decode_dwg_lwpolyline_flags(0x0200),
            (true, false)
        );
        assert_eq!(
            CadDocument::decode_dwg_lwpolyline_flags(0x0100),
            (false, true)
        );
        assert_eq!(
            CadDocument::decode_dwg_lwpolyline_flags(0x0300),
            (true, true)
        );
        assert_eq!(
            CadDocument::decode_dwg_lwpolyline_flags(0x0080),
            (false, false)
        );

        // Verify real binary DWG paper-space viewport fixup (id=1, 2, active=true) and exact 0.01 mm lineweights.
        let vp_fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sample_r2000_paper_vp.dwg");
        let vp_bytes = std::fs::read(&vp_fixture).expect("sample_r2000_paper_vp.dwg must exist");
        let vp_doc =
            parse_cad_bytes(&vp_bytes, &cfg).expect("DWG paper viewport decode must succeed");

        let model_vp = vp_doc
            .layouts
            .iter()
            .find(|l| !l.is_paper)
            .expect("model layout");
        let line_ent = model_vp
            .entities
            .iter()
            .find(|e| matches!(e.kind, CadEntityKind::Line { .. }))
            .expect("model line must exist");
        assert_eq!(
            line_ent.common.lineweight,
            CadLineweight::Mm100(35),
            "DWG lineweight 0.35 mm must stay 35 (0.01 mm units), not divided by 10"
        );

        let paper_vp = vp_doc
            .layouts
            .iter()
            .find(|l| l.is_paper)
            .expect("paper layout");
        let vps: Vec<&CadViewport> = paper_vp
            .entities
            .iter()
            .filter_map(|e| match &e.kind {
                CadEntityKind::Viewport(vp) => Some(vp),
                _ => None,
            })
            .collect();
        assert!(
            vps.len() >= 2,
            "expected overall paper viewport (id=1) + model viewport (id=2), got {}",
            vps.len()
        );
        assert!(
            vps.iter().any(|vp| vp.id >= 2 && vp.active),
            "binary DWG paper viewport id>=2 must be active (not dropped with id=0/on_off=0): {vps:?}"
        );
    }

    // P-03: Container sniffer, DXF state machine, text_codes.rs, and SHX VM must terminate
    // in finite steps with zero panics or arithmetic overflows on arbitrary mutated bytes.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p03_total_safety_on_arbitrary_bytes(
            raw in prop::collection::vec(any::<u8>(), 0..2048),
            text in ".*",
            glyph_code in 0u32..512u32,
        ) {
            let _ = sniff_container(&raw);
            let _ = parse_dxf_bytes(&raw);

            // Fuzz the pure-Rust DWG parser with raw and version-prefixed malformed payloads.
            let dwg_cfg = DwgSandboxConfig {
                max_memory_bytes: 16 * 1024 * 1024,
                max_objects: 4_096,
                ..DwgSandboxConfig::default()
            };
            let _ = parse_dwg_bytes(&raw, &dwg_cfg);
            for magic in [b"AC1015", b"AC1018", b"AC1024", b"AC1027", b"AC1032"] {
                let mut prefixed = Vec::with_capacity(6 + raw.len());
                prefixed.extend_from_slice(magic);
                prefixed.extend_from_slice(&raw);
                let _ = parse_dwg_bytes(&prefixed, &dwg_cfg);
            }

            let single = decode_single_line_text(&text);
            let _ = single.plain_text();
            let mtext = decode_mtext(&text);
            let wrapped = wrap_mtext_block(&mtext, 10.0, 40.0);
            let _ = wrapped.plain_text();

            // Mutate arbitrary bytes directly as SHX and with valid SHX headers to exercise all VM opcodes.
            if let Ok(font) = ShxFont::parse(&raw) {
                let _ = font.eval_glyph(glyph_code);
            }
            let mut unifont_mut = b"AutoCAD-86 unifont 1.0\r\n\x1a\x01\x00\x00\x00\x08\x00F\0\x06\x02\x00\x00\x00\x00\x41\x00".to_vec();
            let bc_len = (raw.len().min(512)) as u16;
            unifont_mut.extend_from_slice(&bc_len.to_le_bytes());
            unifont_mut.extend_from_slice(&raw[..bc_len as usize]);
            if let Ok(font) = ShxFont::parse(&unifont_mut) {
                if let Some(g) = font.eval_glyph(0x41) {
                    prop_assert!(g.advance.is_finite());
                    for s in &g.strokes {
                        prop_assert!(s.p0[0].is_finite() && s.p0[1].is_finite());
                        prop_assert!(s.p1[0].is_finite() && s.p1[1].is_finite());
                    }
                }
            }
        }
    }
}
