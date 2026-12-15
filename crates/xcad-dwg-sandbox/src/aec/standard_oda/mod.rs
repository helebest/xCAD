//! Standard non-obfuscated ODA parametric AEC/MEP engine (Core 20 classes + 3-stream
//! zero-remainder telemetry).

#![forbid(unsafe_code)]

pub mod base;
pub mod core_arch;
pub mod core_mep;

pub use base::{
    StandardArchObjectBase, StandardColumnBase, StandardComposeStairBase, StandardCurve2d,
    StandardCurveVertex, StandardDecodeOutcome, StandardEntityBase, StandardOdaBitWriter,
    StandardOdaReader, StandardOpeningBase, StandardPipeBase, StandardPipeConnector,
    StandardPipeEntityBase, StandardPipeEquipmentBase, StandardPipeFlangeBase,
    StandardPipeNodeBase, StandardPipeSysBase, StandardPropValue, StandardPropertyMap,
    StandardReaderSnapshot, StandardStairBase, StandardStreamRemainders, StandardSymbBase,
    StandardWallBase,
};
pub use core_arch::{
    emit_std_wall_geometry, try_extract_std_opening_cutout, StandardArchParsed,
    StandardOpeningCutout, StandardWallDescriptor,
};
pub use core_mep::StandardMepParsed;

use crate::aec::bitstream::AecError;
use crate::aec::class_registry::StandardAecClassKind;
use crate::ir::{CadCustomEntity, CadDocument, CadEntityCommon};

/// Unified dispatch output from [`StandardOdaEngine::decode`], paired with 3-stream remainder
/// telemetry for verification and corpus auditing.
#[derive(Clone, Debug)]
pub enum StandardEngineItem {
    Arch(StandardArchParsed),
    Mep(StandardMepParsed),
}

/// Decoded result together with unread bit/handle remainders across all 3 logical channels.
#[derive(Clone, Debug)]
pub struct StandardEngineDecodeResult {
    pub item: StandardEngineItem,
    pub remainders: StandardStreamRemainders,
}

/// Stateless parametric decoder dispatcher for registered [`StandardAecClassKind`] entities.
pub struct StandardOdaEngine;

impl StandardOdaEngine {
    /// Decodes a single [`CadCustomEntity`] of class `kind` from its non-obfuscated standard ODA
    /// bitstream, returning the parsed domain item along with 3-stream remainder counters.
    pub fn decode(
        kind: StandardAecClassKind,
        custom: &CadCustomEntity,
        common: &CadEntityCommon,
        doc: &CadDocument,
    ) -> Result<StandardEngineDecodeResult, AecError> {
        if custom.entity_bits.is_empty() {
            return Ok(StandardEngineDecodeResult {
                item: StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    StandardDecodeOutcome::Unhandled,
                )),
                remainders: StandardStreamRemainders::default(),
            });
        }
        let mut r = StandardOdaReader::from_custom_entity(custom, &doc.header.codepage);
        let item = match kind {
            // Core 13 Architectural classes
            StandardAecClassKind::Arrow => {
                StandardEngineItem::Arch(core_arch::parse_std_arrow(&mut r, common, doc)?)
            }
            StandardAecClassKind::Wall => {
                StandardEngineItem::Arch(core_arch::parse_std_wall(&mut r, common)?)
            }
            StandardAecClassKind::Opening => {
                StandardEngineItem::Arch(core_arch::parse_std_opening(&mut r, common, doc)?)
            }
            StandardAecClassKind::Column => {
                StandardEngineItem::Arch(core_arch::parse_std_column(&mut r, common)?)
            }
            StandardAecClassKind::AxisLabel => {
                StandardEngineItem::Arch(core_arch::parse_std_axis_label(&mut r, common, doc)?)
            }
            StandardAecClassKind::SymbElevation => {
                StandardEngineItem::Arch(core_arch::parse_std_symb_elevation(&mut r, common, doc)?)
            }
            StandardAecClassKind::Text => {
                StandardEngineItem::Arch(core_arch::parse_std_text(&mut r, common, doc)?)
            }
            StandardAecClassKind::MText => {
                StandardEngineItem::Arch(core_arch::parse_std_mtext(&mut r, common, doc)?)
            }
            StandardAecClassKind::MultiLeader => {
                StandardEngineItem::Arch(core_arch::parse_std_multi_leader(&mut r, common, doc)?)
            }
            StandardAecClassKind::Dimension => {
                StandardEngineItem::Arch(core_arch::parse_std_dimension(&mut r, common, doc)?)
            }
            StandardAecClassKind::Sheet => {
                StandardEngineItem::Arch(core_arch::parse_std_sheet(&mut r, common, doc)?)
            }
            StandardAecClassKind::Space => {
                StandardEngineItem::Arch(core_arch::parse_std_space(&mut r, common, doc)?)
            }
            StandardAecClassKind::DrawingName => {
                StandardEngineItem::Arch(core_arch::parse_std_drawing_name(&mut r, common, doc)?)
            }
            // Core 7 MEP classes
            StandardAecClassKind::PlumbingFitting => {
                StandardEngineItem::Mep(core_mep::parse_std_plumbing_fitting(&mut r, common)?)
            }
            StandardAecClassKind::PlumbingPipe => {
                StandardEngineItem::Mep(core_mep::parse_std_plumbing_pipe(&mut r, common)?)
            }
            StandardAecClassKind::HvacDuct => {
                StandardEngineItem::Mep(core_mep::parse_std_hvac_duct(&mut r, common)?)
            }
            StandardAecClassKind::HvacDuctFitting => {
                StandardEngineItem::Mep(core_mep::parse_std_hvac_duct_fitting(&mut r, common)?)
            }
            StandardAecClassKind::HvacDuctFlange => {
                StandardEngineItem::Mep(core_mep::parse_std_hvac_duct_flange(&mut r, common)?)
            }
            StandardAecClassKind::HvacPipeFitting => {
                StandardEngineItem::Mep(core_mep::parse_std_hvac_pipe_fitting(&mut r, common)?)
            }
            StandardAecClassKind::HvacLabel => {
                StandardEngineItem::Mep(core_mep::parse_std_hvac_label(&mut r, common, doc)?)
            }
            // Remaining 34 extended classes (reserved for Iteration 4).
            _ => StandardEngineItem::Arch(StandardArchParsed::Outcome(
                StandardDecodeOutcome::Unhandled,
            )),
        };

        Ok(StandardEngineDecodeResult {
            item,
            remainders: r.remainders(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aec::{
        expand_document_custom_entities_with_options, AecExpandOptions, StandardAecClassKind,
    };
    use crate::ir::{CadEntity, CadEntityKind, CadLayout};

    fn build_selection_marker_only_proxy() -> Vec<u8> {
        let mut out = Vec::new();
        let total: u32 = 8 + 12;
        out.extend_from_slice(&total.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&12u32.to_le_bytes());
        out.extend_from_slice(&0x13u32.to_le_bytes());
        out.extend_from_slice(&7u32.to_le_bytes());
        out
    }

    fn build_drawable_line_proxy(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<u8> {
        let mut out = Vec::new();
        let total: u32 = 8 + 60;
        out.extend_from_slice(&total.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&60u32.to_le_bytes());
        out.extend_from_slice(&6u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        for v in [x0, y0, 0.0, x1, y1, 0.0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    fn write_column_base(w: &mut StandardOdaBitWriter, mat_name: &str) {
        w.write_entity_base(1, None, 100.0, 0.0);
        w.write_rc(3); // ver = 3 (includes mat_name1, mat_name2)
        w.write_bd(3000.0);
        w.write_rc(0);
        w.write_bd(0.0);
        w.write_id_array(&[]);
        w.write_id_array(&[]);
        w.write_id_array(&[]);
        w.write_sbl(0); // n2d
        w.write_t(mat_name);
        w.write_t("");
    }

    fn write_wall_base(w: &mut StandardOdaBitWriter, left_w: f64, right_w: f64) {
        write_column_base(w, "CONCRETE");
        w.write_rc(0); // wb_ver = 0
        w.write_bl(0); // wall_type
        w.write_rc(1); // wall_mat concrete
        w.write_bd(left_w);
        w.write_bd(right_w);
        w.write_bd(0.0);
        w.write_bd(0.0);
        w.write_sbl(0); // n_skins
        w.write_id_array(&[]);
    }

    fn write_duct_base(w: &mut StandardOdaBitWriter, width: f64, height: f64) {
        w.write_rc(0);
        w.write_bl(0);
        w.write_bd(width);
        w.write_bd(height);
        w.write_b(false);
        w.write_b(false);
        w.write_b(false);
        w.write_t("SA");
        for _ in 0..5 {
            w.write_rc(0);
            w.write_h(0);
            w.write_bd(0.0);
            w.write_bd(0.0);
        }
        w.write_id_array(&[]);
        w.write_id_array(&[]);
        w.write_b(false);
        w.write_bd(0.0);
    }

    #[test]
    fn property_map_decodes_all_value_types_and_enforces_depth_limit() {
        let mut w = StandardOdaBitWriter::new(33, "ANSI_1252");
        w.write_sbl(12);
        w.write_t("k_bool");
        w.write_sbs(0);
        w.write_b(true);
        w.write_t("k_i8");
        w.write_sbs(1);
        w.write_src(-5);
        w.write_t("k_u8");
        w.write_sbs(3);
        w.write_rc(200);
        w.write_t("k_i16");
        w.write_sbs(4);
        w.write_sbs(-300);
        w.write_t("k_u16");
        w.write_sbs(5);
        w.write_bs(512);
        w.write_t("k_i32");
        w.write_sbs(6);
        w.write_sbl(-99_999);
        w.write_t("k_u32");
        w.write_sbs(7);
        w.write_bl(123_456);
        w.write_t("k_str");
        w.write_sbs(101);
        w.write_t("VAL_STR");
        w.write_t("k_f64");
        w.write_sbs(200);
        w.write_bd(12.5);
        w.write_t("k_pt2");
        w.write_sbs(201);
        w.write_2rd([1.0, 2.0]);
        w.write_t("k_pt3");
        w.write_sbs(202);
        w.write_3bd([3.0, 4.0, 5.0]);
        w.write_t("k_nested");
        w.write_sbs(100);
        w.write_sbl(2);
        w.write_t("k_h");
        w.write_sbs(206);
        w.write_h(0x55AA);
        w.write_t("k_rl");
        w.write_sbs(210);
        w.write_rl(0xDEAD_BEEF);

        let custom = w.finish("PROP_TEST", Vec::new());
        let mut r = StandardOdaReader::from_custom_entity(&custom, "ANSI_1252");
        let pm = StandardPropertyMap::read(&mut r).expect("PropertyMap must decode");
        assert!(r.remainders().is_zero_bit_remainder());
        assert_eq!(r.remainders().handles_left, 0);
        assert_eq!(
            pm.entries.get("k_bool"),
            Some(&StandardPropValue::Bool(true))
        );
        assert_eq!(
            pm.entries.get("k_str"),
            Some(&StandardPropValue::Str("VAL_STR".to_string()))
        );

        // Depth > MAX_PROP_DEPTH must fail cleanly with RecursionLimit.
        let mut deep = StandardOdaBitWriter::new(33, "ANSI_1252");
        for _ in 0..10 {
            deep.write_sbl(1);
            deep.write_t("n");
            deep.write_sbs(100);
        }
        deep.write_sbl(0);
        let deep_custom = deep.finish("DEEP", Vec::new());
        let mut dr = StandardOdaReader::from_custom_entity(&deep_custom, "ANSI_1252");
        assert_eq!(
            StandardPropertyMap::read(&mut dr),
            Err(AecError::RecursionLimit)
        );
    }

    #[test]
    fn core_13_arch_classes_decode_with_exact_three_stream_zero_remainder() {
        let doc = CadDocument::new("dwg");
        let common = CadEntityCommon::default();

        // 1. Arrow (non-empty + 0-vertex EmptyBySpec guard)
        let mut w_arrow_empty = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_arrow_empty.write_symb_base(100.0, 0);
        w_arrow_empty.write_rc(0);
        w_arrow_empty.write_t("");
        w_arrow_empty.write_3bd([0.0, 0.0, 0.0]);
        w_arrow_empty.write_t("");
        w_arrow_empty.write_3bd([0.0, 0.0, 0.0]);
        w_arrow_empty.write_bd(3.0);
        w_arrow_empty.write_curve2d(false, &[]);
        w_arrow_empty.write_rc(0);
        w_arrow_empty.write_rc(0);
        w_arrow_empty.write_bd(0.3);
        let res_empty_arrow = StandardOdaEngine::decode(
            StandardAecClassKind::Arrow,
            &w_arrow_empty.finish(
                StandardAecClassKind::Arrow.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_empty_arrow.remainders.is_zero_bit_remainder());
        assert!(matches!(
            res_empty_arrow.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(
                StandardDecodeOutcome::EmptyBySpec
            ))
        ));

        let mut w_arrow = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_arrow.write_symb_base(100.0, 0);
        w_arrow.write_rc(0);
        w_arrow.write_t("UP");
        w_arrow.write_3bd([500.0, 200.0, 0.0]);
        w_arrow.write_t("DN");
        w_arrow.write_3bd([500.0, -200.0, 0.0]);
        w_arrow.write_bd(3.0);
        w_arrow.write_curve2d(false, &[([0.0, 0.0, 0.0], 0.0), ([1000.0, 0.0, 0.0], 0.0)]);
        w_arrow.write_rc(0);
        w_arrow.write_rc(0);
        w_arrow.write_bd(0.3);
        let res_arrow = StandardOdaEngine::decode(
            StandardAecClassKind::Arrow,
            &w_arrow.finish(
                StandardAecClassKind::Arrow.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_arrow.remainders.is_zero_bit_remainder());
        assert!(matches!(
            res_arrow.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(ref v)))
                if v.len() >= 4
        ));

        // 2. Wall (R2018 with has_string_stream = true via CONCRETE material)
        let mut w_wall = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_wall_base(&mut w_wall, 120.0, 120.0);
        w_wall.write_rc(0);
        w_wall.write_3bd([0.0, 0.0, 0.0]);
        w_wall.write_3bd([6000.0, 0.0, 0.0]);
        w_wall.write_bd(0.0);
        let mut wall_common = common.clone();
        wall_common.handle = 0x101;
        let res_wall = StandardOdaEngine::decode(
            StandardAecClassKind::Wall,
            &w_wall.finish(
                StandardAecClassKind::Wall.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &wall_common,
            &doc,
        )
        .unwrap();
        assert!(res_wall.remainders.is_zero_bit_remainder());

        // 3. Opening (clips hosted wall 0x101)
        let mut w_op = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_op.write_entity_base(0, None, 100.0, 0.0);
        w_op.write_rc(0);
        w_op.write_bl(0);
        w_op.write_t("M1021");
        w_op.write_3bd([3000.0, 300.0, 0.0]);
        w_op.write_h(0);
        w_op.write_bs(7);
        for d in [3.5, 0.0, 2100.0, 0.0, 240.0, 0.0, 0.0, 0.0, 0.0, 0.0] {
            w_op.write_bd(d);
        }
        w_op.write_curve2d(false, &[]);
        for _ in 0..4 {
            w_op.write_h(0);
        }
        w_op.write_bd(0.0);
        w_op.write_bd(0.0);
        w_op.write_rc(0);
        w_op.write_bl(0);
        w_op.write_h(0x101);
        w_op.write_src(0);
        w_op.write_3bd([3000.0, 0.0, 0.0]);
        w_op.write_bd(1000.0);
        w_op.write_bd(0.0);
        w_op.write_rc(0);
        w_op.write_h(0);
        w_op.write_h(0);
        w_op.write_bd(0.0);
        w_op.write_bd(0.0);
        w_op.write_bd(0.0);
        w_op.write_src(0);
        w_op.write_bd(0.0);
        let res_op = StandardOdaEngine::decode(
            StandardAecClassKind::Opening,
            &w_op.finish(
                StandardAecClassKind::Opening.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_op.remainders.is_zero_bit_remainder());
        if let (
            StandardEngineItem::Arch(StandardArchParsed::Wall(wd)),
            StandardEngineItem::Arch(StandardArchParsed::Opening { cutout, .. }),
        ) = (&res_wall.item, &res_op.item)
        {
            let clipped = emit_std_wall_geometry(wd, &[cutout]);
            // 2 split spans × (4 wall lines + 1 concrete hatch) = 10 primitives.
            assert_eq!(clipped.len(), 10);
        } else {
            panic!("expected Wall + Opening pair");
        }

        // 4. Column (has_string_stream == false in R2018 when ver == 0!)
        let mut w_col = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_col.write_entity_base(0, None, 100.0, 0.0);
        w_col.write_rc(0); // ColumnBase ver = 0 -> NO strings!
        w_col.write_bd(3000.0);
        w_col.write_h(0);
        w_col.write_rc(0);
        w_col.write_bd(0.0);
        w_col.write_h(0);
        w_col.write_id_array(&[]);
        w_col.write_id_array(&[]);
        w_col.write_id_array(&[]);
        w_col.write_rc(0); // Column v = 0
        w_col.write_src(0);
        w_col.write_curve2d(
            true,
            &[
                ([0.0, 0.0, 0.0], 0.0),
                ([600.0, 0.0, 0.0], 0.0),
                ([600.0, 600.0, 0.0], 0.0),
                ([0.0, 600.0, 0.0], 0.0),
            ],
        );
        w_col.write_sbl(0);
        w_col.write_rc(0); // fill_flag == 0 -> SOLID hatch
        let col_custom = w_col.finish(
            StandardAecClassKind::Column.canonical_std_dxf_name(),
            Vec::new(),
        );
        assert!(!col_custom.has_string_stream);
        let res_col =
            StandardOdaEngine::decode(StandardAecClassKind::Column, &col_custom, &common, &doc)
                .unwrap();
        assert!(res_col.remainders.is_zero_bit_remainder());
        assert!(matches!(
            res_col.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(ref v)))
                if v.iter().any(|e| matches!(e.kind, CadEntityKind::Hatch { is_solid: true, .. }))
        ));

        // 5. AxisLabel
        let mut w_ax = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_ax.write_symb_base(100.0, 0);
        w_ax.write_rc(0);
        w_ax.write_curve2d(false, &[([0.0, 0.0, 0.0], 0.0), ([0.0, 5000.0, 0.0], 0.0)]);
        w_ax.write_bs(2);
        for (lbl, sp) in [("1", 0.0), ("2", 3600.0)] {
            w_ax.write_t(lbl);
            w_ax.write_bd(sp);
            w_ax.write_bd(0.0);
            w_ax.write_bd(0.0);
            w_ax.write_bs(0);
        }
        w_ax.write_bs(0);
        w_ax.write_bd(0.0);
        w_ax.write_bd(2.0);
        w_ax.write_bd(2.0);
        w_ax.write_bd(4.0);
        w_ax.write_b(false);
        let res_ax = StandardOdaEngine::decode(
            StandardAecClassKind::AxisLabel,
            &w_ax.finish(
                StandardAecClassKind::AxisLabel.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_ax.remainders.is_zero_bit_remainder());

        // 6. SymbElevation
        let mut w_el = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_el.write_symb_base(100.0, 0);
        w_el.write_rc(0);
        w_el.write_rc(0);
        w_el.write_3bd([1000.0, 2000.0, 0.0]);
        w_el.write_t("±0.000$3.600");
        w_el.write_bd(12.0);
        w_el.write_bd(0.0);
        w_el.write_bd(0.0);
        w_el.write_bd(0.0);
        w_el.write_3bd([0.0, 0.0, 0.0]);
        w_el.write_rc(0);
        w_el.write_t("");
        w_el.write_3bd([0.0, 0.0, 0.0]);
        let res_el = StandardOdaEngine::decode(
            StandardAecClassKind::SymbElevation,
            &w_el.finish(
                StandardAecClassKind::SymbElevation.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_el.remainders.is_zero_bit_remainder());

        // 7. Text (with ^U/^D super/subscript)
        let mut w_txt = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_txt.write_entity_base(0, None, 100.0, 0.0);
        w_txt.write_rc(0);
        w_txt.write_t("H^U2^UO^D1^D");
        w_txt.write_bd(3.5);
        w_txt.write_bd(0.7);
        w_txt.write_bd(0.0);
        w_txt.write_bd(0.0);
        w_txt.write_rc(0);
        w_txt.write_3bd([100.0, 100.0, 0.0]);
        w_txt.write_3bd([0.0, 0.0, 0.0]);
        w_txt.write_h(0);
        let res_txt = StandardOdaEngine::decode(
            StandardAecClassKind::Text,
            &w_txt.finish(
                StandardAecClassKind::Text.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_txt.remainders.is_zero_bit_remainder());

        // 8. MText (exact line_gap_mm)
        let mut w_mt = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_mt.write_entity_base(0, None, 100.0, 0.0);
        w_mt.write_rc(0);
        w_mt.write_t("Line1\\PLine2");
        w_mt.write_bd(3.5);
        w_mt.write_bd(0.7);
        w_mt.write_bd(0.0);
        w_mt.write_bd(0.0);
        w_mt.write_rc(10);
        w_mt.write_3bd([100.0, 200.0, 0.0]);
        w_mt.write_3bd([0.0, 0.0, 0.0]);
        w_mt.write_h(0);
        w_mt.write_rc(0);
        w_mt.write_bd(50.0);
        w_mt.write_bd(2.0);
        w_mt.write_rc(0);
        w_mt.write_t("");
        let res_mt = StandardOdaEngine::decode(
            StandardAecClassKind::MText,
            &w_mt.finish(
                StandardAecClassKind::MText.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_mt.remainders.is_zero_bit_remainder());
        assert!(matches!(
            res_mt.item,
            StandardEngineItem::Arch(StandardArchParsed::MText {
                line_spacing: Some(_),
                ..
            })
        ));

        // 9. MultiLeader
        let mut w_ml = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_ml.write_symb_base(100.0, 0);
        w_ml.write_rc(1);
        w_ml.write_3bd([2000.0, 2000.0, 0.0]);
        w_ml.write_bd(15.0);
        w_ml.write_bd(3.0);
        w_ml.write_bl(2);
        w_ml.write_3bd([1000.0, 1000.0, 0.0]);
        w_ml.write_3bd([1200.0, 800.0, 0.0]);
        w_ml.write_t("TOP_ML");
        w_ml.write_t("BOT_ML");
        w_ml.write_rc(0);
        w_ml.write_bd(0.5);
        w_ml.write_rc(0);
        w_ml.write_b(true);
        w_ml.write_b(false);
        w_ml.write_bd(0.0);
        w_ml.write_bd(0.0);
        let res_ml = StandardOdaEngine::decode(
            StandardAecClassKind::MultiLeader,
            &w_ml.finish(
                StandardAecClassKind::MultiLeader.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_ml.remainders.is_zero_bit_remainder());

        // 10. Dimension
        let mut w_dim = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_dim.write_entity_base(0, None, 100.0, 0.0);
        w_dim.write_rc(0);
        w_dim.write_3bd([0.0, 0.0, 0.0]);
        w_dim.write_bd(0.0);
        w_dim.write_bd(10.0);
        w_dim.write_bd(0.0);
        w_dim.write_bd(0.0);
        w_dim.write_h(0);
        w_dim.write_bs(0);
        w_dim.write_bd(0.0);
        w_dim.write_sbl(3);
        w_dim.write_bd(0.0);
        w_dim.write_bd(3600.0);
        w_dim.write_bd(4200.0);
        w_dim.write_sbl(0);
        w_dim.write_sbl(1);
        w_dim.write_bs(0);
        w_dim.write_t("3600_OVR");
        let res_dim = StandardOdaEngine::decode(
            StandardAecClassKind::Dimension,
            &w_dim.finish(
                StandardAecClassKind::Dimension.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_dim.remainders.is_zero_bit_remainder());

        // 11. Sheet (v=1 with grow_dir=1 bottom-up)
        let mut w_sh = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_sh.write_entity_base(0, None, 100.0, 0.0);
        w_sh.write_rc(1); // v=1 -> trailing extra_u32
        w_sh.write_rc(1);
        w_sh.write_rc(0);
        for _ in 0..3 {
            w_sh.write_rc(1);
            w_sh.write_rc(0);
        }
        // TitleHeader
        w_sh.write_rc(1);
        w_sh.write_rc(1);
        w_sh.write_rc(0);
        w_sh.write_rc(0);
        w_sh.write_bd(8.0);
        w_sh.write_rc(0);
        w_sh.write_rc(1);
        w_sh.write_bs(0);
        w_sh.write_rc(1);
        w_sh.write_rc(0);
        w_sh.write_t("TITLE");
        w_sh.write_rc(1);
        w_sh.write_rc(1);
        w_sh.write_bd(7.0);
        w_sh.write_rc(4); // Center
        w_sh.write_3bd([1000.0, 1000.0, 0.0]);
        w_sh.write_bd(0.0);
        w_sh.write_rc(0);
        w_sh.write_bs(2);
        for _ in 0..2 {
            w_sh.write_rc(1);
            w_sh.write_rc(1);
            w_sh.write_rc(0);
            w_sh.write_rc(1);
            w_sh.write_rc(0);
            w_sh.write_rc(0);
            w_sh.write_bd(20.0);
        }
        w_sh.write_bs(1);
        w_sh.write_rc(1);
        w_sh.write_rc(1);
        w_sh.write_rc(0);
        w_sh.write_rc(0);
        w_sh.write_bd(7.0);
        w_sh.write_rc(0);
        w_sh.write_bs(0);
        for cell_txt in ["C1", "C2"] {
            w_sh.write_rc(1);
            w_sh.write_bs(0);
            w_sh.write_rc(1);
            w_sh.write_rc(0);
            w_sh.write_t(cell_txt);
        }
        w_sh.write_bl(1); // grow_dir = bottom-up
        let res_sh = StandardOdaEngine::decode(
            StandardAecClassKind::Sheet,
            &w_sh.finish(
                StandardAecClassKind::Sheet.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_sh.remainders.is_zero_bit_remainder());

        // 12. Space (polymorphic ver=2 + shoelace area in m^2)
        let mut w_sp = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_sp.write_entity_base(2, Some(0), 100.0, 0.0);
        w_sp.write_rc(0);
        w_sp.write_3bd([2000.0, 1500.0, 0.0]);
        w_sp.write_t("101");
        w_sp.write_t("会议室");
        w_sp.write_curve2d(
            true,
            &[
                ([0.0, 0.0, 0.0], 0.0),
                ([4000.0, 0.0, 0.0], 0.0),
                ([4000.0, 3000.0, 0.0], 0.0),
                ([0.0, 3000.0, 0.0], 0.0),
            ],
        );
        w_sp.write_curve2d(false, &[]);
        w_sp.write_bl(0x02);
        w_sp.write_h(0);
        w_sp.write_bd(4.0);
        w_sp.write_bd(0.0);
        w_sp.write_bd(100.0);
        w_sp.write_id_array(&[]);
        w_sp.write_id_array(&[]);
        w_sp.write_src(0);
        w_sp.write_t("");
        w_sp.write_bs(0);
        w_sp.write_h(0);
        w_sp.write_bd(0.0);
        w_sp.write_bd(0.0);
        w_sp.write_rc(0);
        w_sp.write_t("");
        w_sp.write_bs(0);
        let res_sp = StandardOdaEngine::decode(
            StandardAecClassKind::Space,
            &w_sp.finish(
                StandardAecClassKind::Space.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_sp.remainders.is_zero_bit_remainder());
        if let StandardEngineItem::Arch(StandardArchParsed::Outcome(
            StandardDecodeOutcome::Handled(ents),
        )) = res_sp.item
        {
            assert!(ents.iter().any(|e| matches!(
                &e.kind,
                CadEntityKind::Text { raw_text, .. } if raw_text == "12.00m²"
            )));
        } else {
            panic!("expected Space Handled");
        }

        // 13. DrawingName
        let mut w_dn = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_dn.write_symb_base(100.0, 0);
        w_dn.write_rc(0);
        w_dn.write_3bd([5000.0, 500.0, 0.0]);
        w_dn.write_t("首层平面图");
        w_dn.write_t("1:100");
        w_dn.write_bd(4.0);
        w_dn.write_bd(0.75);
        w_dn.write_bd(0.7);
        w_dn.write_b(true);
        w_dn.write_rc(1);
        w_dn.write_h(0);
        let res_dn = StandardOdaEngine::decode(
            StandardAecClassKind::DrawingName,
            &w_dn.finish(
                StandardAecClassKind::DrawingName.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_dn.remainders.is_zero_bit_remainder());
    }

    #[test]
    fn core_7_mep_classes_decode_with_exact_three_stream_zero_remainder_and_guards() {
        let doc = CadDocument::new("dwg");
        let common = CadEntityCommon::default();

        // 14. PlumbingFitting (with vertical riser branch)
        let mut w_pf = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_pf.write_pipe_node_base(3, 100.0, [1000.0, 1000.0, 0.0]);
        w_pf.write_rc(1);
        w_pf.write_bd(0.0);
        w_pf.write_h(0);
        w_pf.write_src(0);
        w_pf.write_bl(2);
        for (pt, dir) in [
            ([1400.0, 1000.0, 0.0], [1.0, 0.0, 0.0]),
            ([1000.0, 1000.0, 300.0], [0.0, 0.0, 1.0]),
        ] {
            w_pf.write_bd(100.0);
            w_pf.write_bd(110.0);
            w_pf.write_3bd(pt);
            w_pf.write_b(false);
            w_pf.write_b(false);
            w_pf.write_bd(0.0);
            w_pf.write_3bd(dir);
            w_pf.write_bl(0);
            w_pf.write_bd(0.0);
        }
        w_pf.write_t("J");
        w_pf.write_h(0);
        w_pf.write_b(false);
        let res_pf = StandardOdaEngine::decode(
            StandardAecClassKind::PlumbingFitting,
            &w_pf.finish(
                StandardAecClassKind::PlumbingFitting.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_pf.remainders.is_zero_bit_remainder());

        // 15. PlumbingPipe (imp=0 horizontal, imp=1 riser circle, imp=2 270-deg arc)
        for imp in [0, 1, 2] {
            let mut w_pp = StandardOdaBitWriter::new(33, "ANSI_1252");
            w_pp.write_pipe_base(imp, 100.0, [0.0, 0.0, 1.0]);
            w_pp.write_rc(0);
            w_pp.write_t("J");
            w_pp.write_t("DN100");
            w_pp.write_bd(100.0);
            w_pp.write_bl(0);
            w_pp.write_bd(110.0);
            w_pp.write_h(0);
            w_pp.write_src(0);
            w_pp.write_src(0);
            w_pp.write_t("");
            w_pp.write_bd(0.0);
            w_pp.write_h(0);
            w_pp.write_b(false);
            match imp {
                0 => {
                    w_pp.write_3bd([0.0, 0.0, 0.0]);
                    w_pp.write_3bd([2000.0, 0.0, 0.0]);
                    w_pp.write_bd(0.0);
                    w_pp.write_bd(0.0);
                    w_pp.write_bd(0.0);
                    w_pp.write_bl(0);
                }
                1 => {
                    w_pp.write_3bd([500.0, 500.0, 0.0]);
                    w_pp.write_bl(0);
                    w_pp.write_bd(1.5);
                    w_pp.write_bd(0.0);
                    w_pp.write_bd(0.0);
                }
                _ => {
                    w_pp.write_3bd([500.0, 500.0, 0.0]);
                    w_pp.write_bd(1.5);
                    w_pp.write_bd(0.0);
                    w_pp.write_bd(0.0);
                    w_pp.write_src(0);
                }
            }
            let res_pp = StandardOdaEngine::decode(
                StandardAecClassKind::PlumbingPipe,
                &w_pp.finish(
                    StandardAecClassKind::PlumbingPipe.canonical_std_dxf_name(),
                    Vec::new(),
                ),
                &common,
                &doc,
            )
            .unwrap();
            assert!(
                res_pp.remainders.is_zero_bit_remainder(),
                "PlumbingPipe imp={imp} must have 0 remainder"
            );
        }

        // 16. HvacDuct (imp=0 straight, imp=1 GB/T 50114 riser, imp=2 multi-seg)
        for imp in [0, 1, 2] {
            let mut w_hd = StandardOdaBitWriter::new(33, "ANSI_1252");
            w_hd.write_pipe_base(imp, 100.0, [1.0, 0.0, 0.0]);
            write_duct_base(&mut w_hd, 800.0, 500.0);
            match imp {
                0 => {
                    w_hd.write_3bd([0.0, 0.0, 0.0]);
                    w_hd.write_3bd([4000.0, 0.0, 0.0]);
                    w_hd.write_bd(0.0);
                    w_hd.write_b(false);
                }
                1 => {
                    w_hd.write_3bd([2000.0, 2000.0, 0.0]);
                    w_hd.write_b(true);
                    w_hd.write_bd(3000.0);
                    w_hd.write_b(false);
                    w_hd.write_b(false);
                }
                _ => {
                    w_hd.write_curve2d(
                        false,
                        &[
                            ([0.0, 0.0, 0.0], 0.0),
                            ([1000.0, 0.0, 0.0], 0.0),
                            ([1000.0, 1000.0, 0.0], 0.0),
                        ],
                    );
                }
            }
            let res_hd = StandardOdaEngine::decode(
                StandardAecClassKind::HvacDuct,
                &w_hd.finish(
                    StandardAecClassKind::HvacDuct.canonical_std_dxf_name(),
                    Vec::new(),
                ),
                &common,
                &doc,
            )
            .unwrap();
            assert!(
                res_hd.remainders.is_zero_bit_remainder(),
                "HvacDuct imp={imp} must have 0 remainder"
            );
        }

        // 17. HvacDuctFitting (normal + zero-size degenerate Unhandled guard)
        let build_df = |center: [f64; 3], w: f64, h: f64, arm: f64| {
            let mut w_df = StandardOdaBitWriter::new(33, "ANSI_1252");
            w_df.write_pipe_node_base(0, 100.0, center);
            w_df.write_rc(0);
            w_df.write_t("SA");
            w_df.write_t("");
            w_df.write_b(false);
            w_df.write_b(false);
            for _ in 0..4 {
                w_df.write_rc(0);
                w_df.write_h(0);
                w_df.write_bd(0.0);
                w_df.write_bd(0.0);
            }
            w_df.write_bd(0.0);
            w_df.write_bl(2);
            for dir in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
                w_df.write_rc(1);
                w_df.write_bl(0);
                w_df.write_bd(w);
                w_df.write_bd(h);
                w_df.write_3bd(center);
                w_df.write_3bd(dir);
                w_df.write_3bd([0.0, 0.0, 1.0]);
                w_df.write_bd(arm);
            }
            w_df.write_rc(0);
            w_df.write_b(false);
            w_df.write_bd(0.0);
            w_df.finish(
                StandardAecClassKind::HvacDuctFitting.canonical_std_dxf_name(),
                Vec::new(),
            )
        };
        let res_df_ok = StandardOdaEngine::decode(
            StandardAecClassKind::HvacDuctFitting,
            &build_df([3000.0, 3000.0, 0.0], 600.0, 400.0, 300.0),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_df_ok.remainders.is_zero_bit_remainder());
        assert!(matches!(
            res_df_ok.item,
            StandardEngineItem::Mep(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
                _
            )))
        ));
        let res_df_zero = StandardOdaEngine::decode(
            StandardAecClassKind::HvacDuctFitting,
            &build_df([0.0, 0.0, 0.0], 0.0, 0.0, 0.0),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_df_zero.remainders.is_zero_bit_remainder());
        assert!(matches!(
            res_df_zero.item,
            StandardEngineItem::Mep(StandardMepParsed::Outcome(StandardDecodeOutcome::Unhandled))
        ));

        // 18. HvacDuctFlange (vertical concentric + horizontal bar)
        let mut w_fl = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_fl.write_pipe_sys_base(0, 100.0, [1.0, 0.0, 0.0]);
        w_fl.write_rc(0);
        w_fl.write_rc(0);
        w_fl.write_3bd([500.0, 500.0, 0.0]);
        w_fl.write_3bd([0.0, 0.0, 1.0]);
        w_fl.write_bd(0.0);
        w_fl.write_bd(0.0);
        w_fl.write_src(0);
        w_fl.write_rc(0);
        w_fl.write_bl(0);
        w_fl.write_b(false);
        w_fl.write_bd(30.0);
        w_fl.write_bd(800.0);
        w_fl.write_bd(500.0);
        w_fl.write_t("FL");
        w_fl.write_bl(0);
        let res_fl = StandardOdaEngine::decode(
            StandardAecClassKind::HvacDuctFlange,
            &w_fl.finish(
                StandardAecClassKind::HvacDuctFlange.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_fl.remainders.is_zero_bit_remainder());

        // 19. HvacPipeFitting (imp == 8 VRF branch equilateral triangle + 2 stubs)
        let mut w_vrf = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_vrf.write_pipe_node_base(8, 100.0, [5000.0, 5000.0, 0.0]);
        w_vrf.write_rc(0);
        w_vrf.write_t("VRF");
        w_vrf.write_b(false);
        w_vrf.write_b(false);
        w_vrf.write_bd(0.0);
        w_vrf.write_t("");
        w_vrf.write_b(false);
        w_vrf.write_bd(0.0);
        for _ in 0..4 {
            w_vrf.write_rc(0);
            w_vrf.write_h(0);
            w_vrf.write_bd(0.0);
            w_vrf.write_bd(0.0);
        }
        w_vrf.write_bl(1);
        w_vrf.write_rc(0);
        w_vrf.write_bl(0);
        w_vrf.write_bd(100.0);
        w_vrf.write_bd(100.0);
        w_vrf.write_3bd([5000.0, 5000.0, 0.0]);
        w_vrf.write_3bd([1.0, 0.0, 0.0]);
        w_vrf.write_3bd([0.0, 0.0, 1.0]);
        w_vrf.write_bl(0);
        w_vrf.write_rc(0);
        w_vrf.write_b(false);
        w_vrf.write_bd(300.0);
        w_vrf.write_bd(120.0);
        w_vrf.write_bl(0);
        w_vrf.write_b(false);
        w_vrf.write_bl(0);
        w_vrf.write_bd(0.0);
        let res_vrf = StandardOdaEngine::decode(
            StandardAecClassKind::HvacPipeFitting,
            &w_vrf.finish(
                StandardAecClassKind::HvacPipeFitting.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_vrf.remainders.is_zero_bit_remainder());
        assert!(matches!(
            res_vrf.item,
            StandardEngineItem::Mep(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(ref v)))
                if v.len() == 3
        ));

        // 20. HvacLabel (imp=0 duct callout)
        let mut w_hl = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_hl.write_entity_base(2, Some(0), 100.0, 0.0);
        w_hl.write_rc(0);
        w_hl.write_bl(1);
        w_hl.write_rc(0);
        w_hl.write_t("SA-800x500");
        w_hl.write_t("");
        w_hl.write_t("");
        w_hl.write_t("");
        w_hl.write_bl(0);
        w_hl.write_bl(0);
        w_hl.write_b(false);
        w_hl.write_t("");
        w_hl.write_bl(0);
        w_hl.write_bd(4.0);
        w_hl.write_h(0);
        for _ in 0..4 {
            w_hl.write_bd(0.0);
        }
        for _ in 0..3 {
            w_hl.write_h(0);
        }
        w_hl.write_bd(0.8);
        w_hl.write_b(false);
        w_hl.write_h(0);
        w_hl.write_3bd([2200.0, 4400.0, 0.0]);
        w_hl.write_3bd([3000.0, 6200.0, 0.0]);
        w_hl.write_3bd([2600.0, 4800.0, 0.0]);
        w_hl.write_bd(0.0);
        w_hl.write_bl(0);
        w_hl.write_bl(0);
        w_hl.write_bl(0);
        w_hl.write_bd(0.0);
        w_hl.write_b(false);
        let res_hl = StandardOdaEngine::decode(
            StandardAecClassKind::HvacLabel,
            &w_hl.finish(
                StandardAecClassKind::HvacLabel.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(res_hl.remainders.is_zero_bit_remainder());
    }

    #[test]
    fn hybrid_gate_routes_drawable_proxy_vs_selection_marker_shell_and_force_parametric() {
        let mut w_wall = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_wall_base(&mut w_wall, 120.0, 120.0);
        w_wall.write_rc(0);
        w_wall.write_3bd([0.0, 0.0, 0.0]);
        w_wall.write_3bd([4000.0, 0.0, 0.0]);
        w_wall.write_bd(0.0);

        let drawable_custom = w_wall.finish(
            StandardAecClassKind::Wall.canonical_std_dxf_name(),
            build_drawable_line_proxy(10.0, 10.0, 999.0, 10.0),
        );
        let shell_custom = w_wall.finish(
            StandardAecClassKind::Wall.canonical_std_dxf_name(),
            build_selection_marker_only_proxy(),
        );

        let make_doc = || {
            let mut doc = CadDocument::new("dwg");
            doc.layouts.push(CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: vec![
                    CadEntity {
                        common: CadEntityCommon::default(),
                        kind: CadEntityKind::CustomProxy(drawable_custom.clone()),
                    },
                    CadEntity {
                        common: CadEntityCommon::default(),
                        kind: CadEntityKind::CustomProxy(shell_custom.clone()),
                    },
                ],
            });
            doc
        };

        // Hybrid default: 1 proxy fast-path + 1 native parametric (0x13 shell bypassed).
        let mut doc_hybrid = make_doc();
        let tel_hybrid = expand_document_custom_entities_with_options(
            &mut doc_hybrid,
            &AecExpandOptions {
                force_parametric: false,
            },
        );
        assert_eq!(tel_hybrid.proxy_fastpath, 1);
        assert_eq!(tel_hybrid.native_parametric, 1);
        assert_eq!(tel_hybrid.std_decoded, 1);
        assert_eq!(tel_hybrid.std_zero_rem, 1);

        // force_parametric: BOTH entities decode natively with 2/2 zero-remainder!
        let mut doc_fp = make_doc();
        let tel_fp = expand_document_custom_entities_with_options(
            &mut doc_fp,
            &AecExpandOptions {
                force_parametric: true,
            },
        );
        assert_eq!(tel_fp.proxy_fastpath, 0);
        assert_eq!(tel_fp.native_parametric, 2);
        assert_eq!(tel_fp.std_decoded, 2);
        assert_eq!(tel_fp.std_zero_rem, 2);
    }

    #[test]
    fn symb_effective_scale_handles_relative_multiplier_and_absolute_scale() {
        let eval_scale = |ent_scale: f64, sym_scale: f64| -> f64 {
            let mut w = StandardOdaBitWriter::new(33, "ANSI_1252");
            w.write_entity_base(1, None, ent_scale, 0.0);
            w.write_rc(0);
            w.write_bs(0);
            w.write_bd(sym_scale);
            w.write_h(0);
            let custom = w.finish("SYMB_TEST", Vec::new());
            let mut r = StandardOdaReader::from_custom_entity(&custom, "ANSI_1252");
            let sb = StandardSymbBase::read(&mut r).unwrap();
            assert!(r.remainders().is_zero_bit_remainder());
            sb.effective_scale()
        };

        assert!((eval_scale(100.0, 1.0) - 100.0).abs() < 1e-6);
        assert!((eval_scale(100.0, 2.0) - 200.0).abs() < 1e-6);
        assert!((eval_scale(100.0, 100.0) - 100.0).abs() < 1e-6);
        assert!((eval_scale(100.0, 0.0) - 100.0).abs() < 1e-6);
    }

    #[test]
    fn curved_wall_subtracts_hosted_opening_and_emits_radial_jamb_caps() {
        // Semicircular wall (bulge = 1.0) centered at (0, 0), radius 2000 from (2000, 0) to (-2000, 0).
        let wall = StandardWallDescriptor {
            handle: 0x3301,
            common: CadEntityCommon::default(),
            start_pt: [2000.0, 0.0, 0.0],
            end_pt: [-2000.0, 0.0, 0.0],
            bulge: 1.0,
            left_w: 120.0,
            right_w: 120.0,
            wall_type: 0,
            is_concrete: false,
        };
        // Hosted Opening at the top midpoint (0, 2000) with width 1000.
        let cutout = StandardOpeningCutout {
            host_wall_id: 0x3301,
            center_pt: [0.0, 2000.0, 0.0],
            width: 1000.0,
            angle: 0.0,
            wall_w: 240.0,
        };
        let ents = emit_std_wall_geometry(&wall, &[&cutout]);
        let arcs = ents
            .iter()
            .filter(|e| matches!(e.kind, CadEntityKind::Arc { .. }))
            .count();
        let caps = ents
            .iter()
            .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
            .count();
        assert_eq!(
            arcs, 4,
            "curved wall split by 1 opening must emit 4 arcs (2 spans × inner/outer)"
        );
        assert_eq!(
            caps, 4,
            "2 curved wall spans must emit 4 radial end/jamb caps"
        );
    }

    #[test]
    fn block_drawable_check_rejects_non_graphical_and_empty_standard_proxies() {
        use crate::aec::entity_is_drawable_block_content;

        let make_proxy = |kind: StandardAecClassKind, bits: Vec<u8>, pg: Vec<u8>| CadEntity {
            common: CadEntityCommon::default(),
            kind: CadEntityKind::CustomProxy(crate::ir::CadCustomEntity {
                dxf_class_name: kind.canonical_std_dxf_name().to_string(),
                entity_bits: bits,
                proxy_graphics: pg,
                ..crate::ir::CadCustomEntity::default()
            }),
        };

        // G3 non-graphical shell without drawable proxy graphics -> NOT drawable block content.
        assert!(!entity_is_drawable_block_content(&make_proxy(
            StandardAecClassKind::ObjectDict,
            vec![1, 2, 3],
            build_selection_marker_only_proxy(),
        )));
        // Core20 Wall with empty entity_bits and only 0x13 shell -> NOT drawable.
        assert!(!entity_is_drawable_block_content(&make_proxy(
            StandardAecClassKind::Wall,
            Vec::new(),
            build_selection_marker_only_proxy(),
        )));
        // Core20 Wall with entity_bits -> drawable.
        assert!(entity_is_drawable_block_content(&make_proxy(
            StandardAecClassKind::Wall,
            vec![1, 2, 3],
            build_selection_marker_only_proxy(),
        )));
        // Any class with drawable proxy graphics -> drawable.
        assert!(entity_is_drawable_block_content(&make_proxy(
            StandardAecClassKind::ObjectDict,
            Vec::new(),
            build_drawable_line_proxy(0.0, 0.0, 100.0, 0.0),
        )));
    }
}
