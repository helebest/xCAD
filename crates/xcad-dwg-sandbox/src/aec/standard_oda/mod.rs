//! Standard non-obfuscated ODA parametric AEC/MEP engine (full 54-class coverage:
//! Core 20 + G1 15 + G2 12 + G3 7 + 3-stream zero-remainder telemetry).

#![forbid(unsafe_code)]

pub mod base;
pub mod core_arch;
pub mod core_mep;
pub mod ext_g1_arch;
pub mod ext_g1_mep;
pub mod ext_g2_derived;
pub mod ext_g3_shells;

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
pub use ext_g2_derived::{emit_std_circle_wall_geometry, StandardCircleWallDescriptor};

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
            // G1 Standalone Arch (9)
            StandardAecClassKind::BlockInsert => {
                StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    ext_g1_arch::parse_std_block_insert(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::DrawingIndex => {
                StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    ext_g1_arch::parse_std_drawing_index(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::RectStair => {
                StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    ext_g1_arch::parse_std_rect_stair(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::CutLine => StandardEngineItem::Arch(StandardArchParsed::Outcome(
                ext_g1_arch::parse_std_cut_line(&mut r, common)?,
            )),
            StandardAecClassKind::IndexPointer => {
                StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    ext_g1_arch::parse_std_index_pointer(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::LineStair => StandardEngineItem::Arch(
                StandardArchParsed::Outcome(ext_g1_arch::parse_std_line_stair(&mut r, common)?),
            ),
            StandardAecClassKind::SectionMark => {
                StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    ext_g1_arch::parse_std_section_mark(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::PromptSymbol => {
                StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    ext_g1_arch::parse_std_prompt_symbol(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::NorthThumb => {
                StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    ext_g1_arch::parse_std_north_thumb(&mut r, common, doc)?,
                ))
            }
            // G1 Dual-Mode MEP (6)
            StandardAecClassKind::HvacDuctValve => {
                StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    ext_g1_mep::parse_std_hvac_duct_valve(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::HvacTerminal => {
                StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    ext_g1_mep::parse_std_hvac_terminal(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::HvacWaterEquipment => {
                StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    ext_g1_mep::parse_std_hvac_water_equipment(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::PlumbingEquipment => {
                StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    ext_g1_mep::parse_std_plumbing_equipment(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::PlumbingValve => {
                StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    ext_g1_mep::parse_std_plumbing_valve(&mut r, common, doc)?,
                ))
            }
            StandardAecClassKind::HvacAxialFan => {
                StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    ext_g1_mep::parse_std_hvac_axial_fan(&mut r, common, doc)?,
                ))
            }
            // G2 Shared-Kernel Arch (8)
            StandardAecClassKind::CircleWall => {
                StandardEngineItem::Arch(ext_g2_derived::parse_std_circle_wall(&mut r, common)?)
            }
            StandardAecClassKind::PolyWall => {
                StandardEngineItem::Arch(ext_g2_derived::parse_std_poly_wall(&mut r, common)?)
            }
            StandardAecClassKind::SectWall | StandardAecClassKind::SectSlab => {
                StandardEngineItem::Arch(ext_g2_derived::parse_std_sect_wall_or_slab(
                    &mut r, common,
                )?)
            }
            StandardAecClassKind::SectBeam => {
                StandardEngineItem::Arch(ext_g2_derived::parse_std_sect_beam(&mut r, common)?)
            }
            StandardAecClassKind::ArcStair => StandardEngineItem::Arch(
                StandardArchParsed::Outcome(ext_g2_derived::parse_std_arc_stair(&mut r, common)?),
            ),
            StandardAecClassKind::CurveStair => StandardEngineItem::Arch(
                StandardArchParsed::Outcome(ext_g2_derived::parse_std_curve_stair(&mut r, common)?),
            ),
            StandardAecClassKind::LockedInsert => {
                StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    ext_g2_derived::parse_std_locked_insert(&mut r, common, doc)?,
                ))
            }
            // G2 Shared-Kernel MEP (4)
            StandardAecClassKind::MepPipeFlange => {
                StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    ext_g2_derived::parse_std_mep_pipe_flange(&mut r, common)?,
                ))
            }
            StandardAecClassKind::HvacFlange => StandardEngineItem::Mep(
                StandardMepParsed::Outcome(ext_g2_derived::parse_std_hvac_flange(&mut r, common)?),
            ),
            StandardAecClassKind::PlumbingPipeFlange => {
                StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    ext_g2_derived::parse_std_plumbing_pipe_flange(&mut r, common)?,
                ))
            }
            StandardAecClassKind::HvacValve => StandardEngineItem::Mep(StandardMepParsed::Outcome(
                ext_g2_derived::parse_std_hvac_valve(&mut r, common, doc)?,
            )),
            // G3 Non-Graphical / Dictionary / Abstract Base Shells (7 -> EmptyBySpec)
            StandardAecClassKind::ObjectDict => StandardEngineItem::Arch(
                StandardArchParsed::Outcome(ext_g3_shells::parse_std_object_dict(&mut r)?),
            ),
            StandardAecClassKind::SettingDict => StandardEngineItem::Arch(
                StandardArchParsed::Outcome(ext_g3_shells::parse_std_setting_dict(&mut r)?),
            ),
            StandardAecClassKind::MaterialDict => StandardEngineItem::Arch(
                StandardArchParsed::Outcome(ext_g3_shells::parse_std_material_dict(&mut r)?),
            ),
            StandardAecClassKind::FloorDef => StandardEngineItem::Arch(
                StandardArchParsed::Outcome(ext_g3_shells::parse_std_floor_def(&mut r)?),
            ),
            StandardAecClassKind::HvacAuxiliaryGraph => StandardEngineItem::Mep(
                StandardMepParsed::Outcome(ext_g3_shells::parse_std_hvac_auxiliary_graph(&mut r)?),
            ),
            StandardAecClassKind::MepPipeEquipmentBase => {
                StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    ext_g3_shells::parse_std_mep_pipe_equipment_base(&mut r)?,
                ))
            }
            StandardAecClassKind::MepPipeNodeBase => StandardEngineItem::Mep(
                StandardMepParsed::Outcome(ext_g3_shells::parse_std_mep_pipe_node_base(&mut r)?),
            ),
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
        // G2 CircleWall with entity_bits -> drawable!
        assert!(entity_is_drawable_block_content(&make_proxy(
            StandardAecClassKind::CircleWall,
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

    #[test]
    fn g1_arch_9_and_g1_mep_6_classes_decode_with_zero_remainder() {
        let mut doc = CadDocument::new("dwg");
        doc.block_handle_names
            .insert(0x9001, "BLK_SYM_2D".to_string());
        doc.blocks.insert(
            "BLK_SYM_2D".to_string(),
            crate::ir::CadBlock {
                name: "BLK_SYM_2D".to_string(),
                base_pt: [0.0, 0.0, 0.0],
                entities: vec![CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [1000.0, 1000.0, 0.0],
                    },
                }],
            },
        );
        let common = CadEntityCommon::default();

        // 21. BlockInsert (uses raw scale_3d, never multiplied by EntityBase.scale; 0 handles -> EmptyBySpec)
        let mut w_bi = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_bi.write_entity_base(0, None, 100.0, 0.0);
        w_bi.write_rc(0);
        w_bi.write_bl(0);
        w_bi.write_h(0x9001);
        w_bi.write_h(0);
        w_bi.write_3bd([500.0, 600.0, 0.0]);
        w_bi.write_3bd([2.0, 3.0, 1.0]);
        w_bi.write_bd(0.5);
        w_bi.write_3bd([0.0, 0.0, 1.0]);
        let r_bi = StandardOdaEngine::decode(
            StandardAecClassKind::BlockInsert,
            &w_bi.finish(
                StandardAecClassKind::BlockInsert.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_bi.remainders.is_zero_bit_remainder());
        assert!(matches!(
            r_bi.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(ref v)))
                if matches!(v[0].kind, CadEntityKind::Insert { scale, .. } if scale == [2.0, 3.0, 1.0])
        ));

        let mut w_bi_empty = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_bi_empty.write_entity_base(0, None, 100.0, 0.0);
        w_bi_empty.write_rc(0);
        w_bi_empty.write_bl(0);
        w_bi_empty.write_h(0);
        w_bi_empty.write_h(0);
        w_bi_empty.write_3bd([0.0, 0.0, 0.0]);
        w_bi_empty.write_3bd([1.0, 1.0, 1.0]);
        w_bi_empty.write_bd(0.0);
        w_bi_empty.write_3bd([0.0, 0.0, 1.0]);
        let r_bi_e = StandardOdaEngine::decode(
            StandardAecClassKind::BlockInsert,
            &w_bi_empty.finish(
                StandardAecClassKind::BlockInsert.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_bi_e.remainders.is_zero_bit_remainder());
        assert!(matches!(
            r_bi_e.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(
                StandardDecodeOutcome::EmptyBySpec
            ))
        ));

        // 22. DrawingIndex
        let mut w_di = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_di.write_symb_base(100.0, 0);
        w_di.write_rc(2);
        w_di.write_3bd([1000.0, 1000.0, 0.0]);
        w_di.write_bd(5.0);
        w_di.write_bd(0.0);
        w_di.write_t("J-01");
        w_di.write_t("A1");
        w_di.write_rc(0);
        w_di.write_b(true);
        w_di.write_t("NOTE");
        w_di.write_bd(100.0);
        w_di.write_bd(0.0);
        w_di.write_h(0);
        w_di.write_rc(0);
        w_di.write_b(true);
        w_di.write_3bd([1800.0, 1000.0, 0.0]);
        let r_di = StandardOdaEngine::decode(
            StandardAecClassKind::DrawingIndex,
            &w_di.finish(
                StandardAecClassKind::DrawingIndex.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_di.remainders.is_zero_bit_remainder());

        // 23. RectStair (both floor_pos=0 and floor_pos=1 with 0x400 label gate)
        for floor_pos in [0u8, 1u8] {
            let mut w_rs = StandardOdaBitWriter::new(33, "ANSI_1252");
            w_rs.write_entity_base(0, None, 100.0, 0.0);
            w_rs.write_rc(1); // ComposeStairBase c_ver = 1
            w_rs.write_bl(0x400);
            w_rs.write_rc(floor_pos);
            for d in [0.0, 280.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] {
                w_rs.write_bd(d);
            }
            w_rs.write_sbs(0);
            w_rs.write_bd(0.3);
            w_rs.write_bd(0.0);
            w_rs.write_3bd([0.0, 0.0, 0.0]);
            w_rs.write_bd(3.0);
            w_rs.write_bd(0.0);
            w_rs.write_bd(0.0);
            w_rs.write_bs(1);
            for _ in 0..6 {
                w_rs.write_h(0);
            }
            w_rs.write_t("UP");
            w_rs.write_t("DN");
            w_rs.write_h(0);
            w_rs.write_rc(1); // r_ver = 1
            w_rs.write_bd(1200.0);
            w_rs.write_bd(1200.0);
            w_rs.write_bs(8);
            w_rs.write_bs(8);
            w_rs.write_bd(2600.0);
            w_rs.write_rc(0);
            w_rs.write_rc(0);
            for _ in 0..6 {
                w_rs.write_bd(0.0);
            }
            let r_rs = StandardOdaEngine::decode(
                StandardAecClassKind::RectStair,
                &w_rs.finish(
                    StandardAecClassKind::RectStair.canonical_std_dxf_name(),
                    Vec::new(),
                ),
                &common,
                &doc,
            )
            .unwrap();
            assert!(r_rs.remainders.is_zero_bit_remainder());
        }

        // 24. CutLine
        let mut w_cl = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_cl.write_entity_base(0, None, 100.0, 0.0);
        w_cl.write_rc(1);
        w_cl.write_curve2d(false, &[([0.0, 0.0, 0.0], 0.0), ([3000.0, 0.0, 0.0], 0.0)]);
        w_cl.write_rc(0);
        w_cl.write_b(false);
        w_cl.write_rc(1);
        w_cl.write_rc(1);
        w_cl.write_b(false);
        w_cl.write_src(2);
        w_cl.write_bd(1.0);
        let r_cl = StandardOdaEngine::decode(
            StandardAecClassKind::CutLine,
            &w_cl.finish(
                StandardAecClassKind::CutLine.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_cl.remainders.is_zero_bit_remainder());

        // 25. IndexPointer
        let mut w_ip = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_ip.write_symb_base(100.0, 0);
        w_ip.write_rc(0);
        w_ip.write_rc(0);
        w_ip.write_3bd([0.0, 0.0, 0.0]);
        w_ip.write_3bd([500.0, 500.0, 0.0]);
        w_ip.write_bd(5.0);
        w_ip.write_bd(12.0);
        w_ip.write_bd(0.0);
        w_ip.write_t("TOP");
        w_ip.write_t("BOT");
        w_ip.write_bd(0.0);
        w_ip.write_h(0);
        w_ip.write_rc(0);
        w_ip.write_rc(1);
        w_ip.write_t("1");
        w_ip.write_t("A");
        let r_ip = StandardOdaEngine::decode(
            StandardAecClassKind::IndexPointer,
            &w_ip.finish(
                StandardAecClassKind::IndexPointer.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_ip.remainders.is_zero_bit_remainder());

        // 26. LineStair
        let mut w_ls = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_ls.write_entity_base(0, None, 100.0, 0.0);
        w_ls.write_rc(0);
        w_ls.write_bs(10);
        w_ls.write_bd(150.0);
        w_ls.write_rc(0x02); // diagonal break
        w_ls.write_bd(0.4);
        w_ls.write_bd(0.6);
        w_ls.write_bl(0);
        w_ls.write_bd(0.0);
        w_ls.write_bd(0.0);
        w_ls.write_bd(0.0);
        w_ls.write_h(0);
        w_ls.write_h(0);
        w_ls.write_rc(0);
        w_ls.write_bd(280.0);
        w_ls.write_bd(1200.0);
        w_ls.write_3bd([0.0, 0.0, 0.0]);
        w_ls.write_bd(0.0);
        w_ls.write_bd(0.0);
        let r_ls = StandardOdaEngine::decode(
            StandardAecClassKind::LineStair,
            &w_ls.finish(
                StandardAecClassKind::LineStair.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_ls.remainders.is_zero_bit_remainder());

        // 27. SectionMark
        let mut w_sm = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_sm.write_symb_base(100.0, 0);
        w_sm.write_rc(1);
        w_sm.write_bd(std::f64::consts::FRAC_PI_2);
        w_sm.write_b(true);
        w_sm.write_t("1-1");
        w_sm.write_3bd([0.0, 200.0, 0.0]);
        w_sm.write_3bd([4000.0, 200.0, 0.0]);
        w_sm.write_curve2d(false, &[([0.0, 0.0, 0.0], 0.0), ([4000.0, 0.0, 0.0], 0.0)]);
        w_sm.write_t("");
        w_sm.write_bd(3.0);
        w_sm.write_b(true);
        w_sm.write_rc(0);
        w_sm.write_3bd([0.0, 0.0, 0.0]);
        w_sm.write_3bd([0.0, 0.0, 0.0]);
        w_sm.write_h(0);
        let r_sm = StandardOdaEngine::decode(
            StandardAecClassKind::SectionMark,
            &w_sm.finish(
                StandardAecClassKind::SectionMark.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_sm.remainders.is_zero_bit_remainder());

        // 28. PromptSymbol
        let mut w_ps = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_ps.write_symb_base(100.0, 0);
        w_ps.write_rc(1);
        w_ps.write_bd(8.0);
        w_ps.write_bd(8.0);
        w_ps.write_bd(0.0);
        w_ps.write_t("P1");
        w_ps.write_rc(0);
        w_ps.write_3bd([500.0, 500.0, 0.0]);
        w_ps.write_bl(1);
        let r_ps = StandardOdaEngine::decode(
            StandardAecClassKind::PromptSymbol,
            &w_ps.finish(
                StandardAecClassKind::PromptSymbol.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_ps.remainders.is_zero_bit_remainder());

        // 29. NorthThumb
        let mut w_nt = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_nt.write_symb_base(100.0, 0);
        w_nt.write_rc(1);
        w_nt.write_3bd([1000.0, 1000.0, 0.0]);
        w_nt.write_bd(10.0);
        w_nt.write_bd(std::f64::consts::FRAC_PI_2);
        w_nt.write_bd(14.0);
        w_nt.write_bd(std::f64::consts::FRAC_PI_2);
        w_nt.write_t("N");
        let r_nt = StandardOdaEngine::decode(
            StandardAecClassKind::NorthThumb,
            &w_nt.finish(
                StandardAecClassKind::NorthThumb.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_nt.remainders.is_zero_bit_remainder());

        // 30. HvacDuctValve (block mode + parametric fallback)
        for h_body in [0x9001u64, 0u64] {
            let mut w_dv = StandardOdaBitWriter::new(33, "ANSI_1252");
            w_dv.write_pipe_node_base(0, 100.0, [2000.0, 2000.0, 0.0]);
            w_dv.write_rc(5);
            w_dv.write_bd(800.0);
            w_dv.write_bd(400.0);
            w_dv.write_bd(500.0);
            w_dv.write_t("FD");
            w_dv.write_bd(0.0);
            w_dv.write_h(h_body);
            for _ in 0..4 {
                w_dv.write_h(0);
            }
            w_dv.write_bl(0);
            w_dv.write_t("SA");
            w_dv.write_b(true);
            w_dv.write_sbs(0);
            w_dv.write_t("FD-1");
            w_dv.write_3bd([0.0, 500.0, 0.0]);
            w_dv.write_bd(3.5);
            w_dv.write_h(0);
            let r_dv = StandardOdaEngine::decode(
                StandardAecClassKind::HvacDuctValve,
                &w_dv.finish(
                    StandardAecClassKind::HvacDuctValve.canonical_std_dxf_name(),
                    Vec::new(),
                ),
                &common,
                &doc,
            )
            .unwrap();
            assert!(r_dv.remainders.is_zero_bit_remainder());
        }

        // 31. HvacTerminal
        let mut w_ht = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_ht.write_pipe_node_base(0, 100.0, [3000.0, 3000.0, 0.0]);
        w_ht.write_rc(4);
        w_ht.write_sbl(0);
        w_ht.write_t("SA");
        w_ht.write_t("SFK");
        w_ht.write_t("600x600");
        w_ht.write_bd(600.0);
        w_ht.write_bd(600.0);
        w_ht.write_bd(250.0);
        w_ht.write_bd(0.0);
        w_ht.write_bd(0.0);
        w_ht.write_3bd([3000.0, 3000.0, 0.0]);
        w_ht.write_bd(400.0);
        w_ht.write_bd(0.0);
        w_ht.write_bd(0.0);
        w_ht.write_h(0);
        w_ht.write_h(0);
        w_ht.write_id_array(&[]);
        w_ht.write_id_array(&[]);
        w_ht.write_sbs(0);
        w_ht.write_t("SFK-1");
        w_ht.write_3bd([0.0, 400.0, 0.0]);
        w_ht.write_bd(3.0);
        w_ht.write_h(0);
        w_ht.write_3bd([0.0, 0.0, 0.0]);
        let r_ht = StandardOdaEngine::decode(
            StandardAecClassKind::HvacTerminal,
            &w_ht.finish(
                StandardAecClassKind::HvacTerminal.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_ht.remainders.is_zero_bit_remainder());

        // 32. HvacWaterEquipment (all imp_type_id 0..=9 subtype tails!)
        for imp in 0..=9 {
            let mut w_we = StandardOdaBitWriter::new(33, "ANSI_1252");
            w_we.write_pipe_entity_base(imp, 100.0, [0.0, 0.0, 1.0]);
            w_we.write_rc(0);
            w_we.write_3bd([4000.0, 4000.0, 0.0]);
            w_we.write_sbl(0);
            w_we.write_rc(1);
            w_we.write_h(0);
            w_we.write_h(0);
            w_we.write_h(0);
            w_we.write_bd(1200.0);
            w_we.write_bd(800.0);
            w_we.write_bd(900.0);
            w_we.write_bd(0.0);
            w_we.write_sbl(0);
            for _ in 0..4 {
                w_we.write_t("");
            }
            w_we.write_sbl(0); // 0 ports
            w_we.write_bd(0.0); // v > 0
            match imp {
                0 => {
                    w_we.write_rc(1);
                    w_we.write_sbl(0);
                    w_we.write_bd(0.0);
                    w_we.write_sbl(0);
                }
                1 | 5 | 8 | 9 => {
                    w_we.write_rc(0);
                }
                2..=4 => {
                    w_we.write_rc(0);
                    w_we.write_sbl(0);
                }
                6 => {
                    w_we.write_rc(1);
                    w_we.write_3bd([0.0, 0.0, 0.0]);
                    w_we.write_3bd([0.0, 0.0, 0.0]);
                    w_we.write_bd(0.0);
                    w_we.write_3bd([0.0, 0.0, 0.0]);
                    for _ in 0..4 {
                        w_we.write_b(false);
                    }
                    w_we.write_h(0);
                    w_we.write_h(0);
                    w_we.write_t("");
                    w_we.write_t("");
                    w_we.write_bd(0.0);
                    w_we.write_bd(0.0);
                    w_we.write_b(false);
                    w_we.write_t("");
                    w_we.write_t("");
                    for _ in 0..6 {
                        w_we.write_sbl(0);
                    }
                    w_we.write_bd(0.0);
                    w_we.write_h(0);
                    w_we.write_h(0);
                    w_we.write_bd(0.0);
                    w_we.write_bd(0.0);
                }
                _ => {
                    w_we.write_rc(0);
                    w_we.write_3bd([0.0, 0.0, 0.0]);
                    w_we.write_sbl(0);
                    w_we.write_b(false);
                    w_we.write_h(0);
                    w_we.write_bd(0.0);
                    w_we.write_t("");
                    w_we.write_t("");
                    w_we.write_b(false);
                    for _ in 0..3 {
                        w_we.write_bd(0.0);
                    }
                    w_we.write_b(false);
                    w_we.write_bd(0.0);
                    w_we.write_bd(0.0);
                }
            }
            let r_we = StandardOdaEngine::decode(
                StandardAecClassKind::HvacWaterEquipment,
                &w_we.finish(
                    StandardAecClassKind::HvacWaterEquipment.canonical_std_dxf_name(),
                    Vec::new(),
                ),
                &common,
                &doc,
            )
            .unwrap();
            assert!(
                r_we.remainders.is_zero_bit_remainder(),
                "HvacWaterEquipment imp={imp} must have 0 remainder"
            );
        }

        // 33. PlumbingEquipment
        let mut w_pe = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_pe.write_pipe_entity_base(0, 100.0, [0.0, 0.0, 1.0]);
        w_pe.write_rc(0);
        w_pe.write_3bd([1500.0, 1500.0, 0.0]);
        w_pe.write_sbl(0);
        w_pe.write_rc(4);
        w_pe.write_t("PUMP");
        w_pe.write_3bd([1.0, 1.0, 1.0]);
        w_pe.write_bd(0.0);
        w_pe.write_h(0);
        w_pe.write_h(0);
        w_pe.write_b(false);
        w_pe.write_src(0);
        w_pe.write_sbl(0);
        w_pe.write_b(false);
        for _ in 0..16 {
            w_pe.write_bd(0.0);
        }
        w_pe.write_src(0);
        let r_pe = StandardOdaEngine::decode(
            StandardAecClassKind::PlumbingEquipment,
            &w_pe.finish(
                StandardAecClassKind::PlumbingEquipment.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_pe.remainders.is_zero_bit_remainder());

        // 34. PlumbingValve
        let mut w_pv = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_pv.write_pipe_node_base(0, 100.0, [2500.0, 2500.0, 0.0]);
        w_pv.write_rc(1);
        w_pv.write_t("GV");
        w_pv.write_bd(100.0);
        w_pv.write_bd(400.0);
        w_pv.write_bd(0.0);
        w_pv.write_bd(1.0);
        w_pv.write_b(true);
        w_pv.write_bd(0.0);
        w_pv.write_bs(0);
        w_pv.write_b(false);
        w_pv.write_bd(400.0);
        w_pv.write_bd(250.0);
        w_pv.write_bd(250.0);
        w_pv.write_bd(400.0);
        w_pv.write_h(0);
        w_pv.write_h(0);
        w_pv.write_3bd([1.0, 0.0, 0.0]);
        let r_pv = StandardOdaEngine::decode(
            StandardAecClassKind::PlumbingValve,
            &w_pv.finish(
                StandardAecClassKind::PlumbingValve.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_pv.remainders.is_zero_bit_remainder());

        // 35. HvacAxialFan
        let mut w_af = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_af.write_pipe_node_base(0, 100.0, [3500.0, 3500.0, 0.0]);
        w_af.write_rc(1);
        w_af.write_h(0x9001);
        w_af.write_b(false);
        w_af.write_h(0);
        w_af.write_t("AXF");
        w_af.write_t("SA");
        w_af.write_t("FAN");
        w_af.write_bd(800.0);
        w_af.write_bd(1000.0);
        w_af.write_bd(0.0);
        w_af.write_3bd([1.0, 0.0, 0.0]);
        w_af.write_b(false);
        w_af.write_b(false);
        w_af.write_sbl(0);
        w_af.write_bd(0.0);
        w_af.write_bd(0.0);
        w_af.write_b(false);
        w_af.write_bd(0.0);
        w_af.write_bd(0.0);
        w_af.write_sbl(0);
        w_af.write_sbl(0);
        for _ in 0..4 {
            w_af.write_bd(0.0);
        }
        w_af.write_3bd([0.0, 0.0, 0.0]);
        w_af.write_3bd([0.0, 0.0, 0.0]);
        w_af.write_bd(0.0);
        w_af.write_bd(0.0);
        w_af.write_b(false);
        w_af.write_h(0);
        w_af.write_bd(0.0);
        w_af.write_sbl(0);
        let r_af = StandardOdaEngine::decode(
            StandardAecClassKind::HvacAxialFan,
            &w_af.finish(
                StandardAecClassKind::HvacAxialFan.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_af.remainders.is_zero_bit_remainder());
    }

    #[test]
    fn g2_derived_12_and_g3_shells_7_decode_with_zero_remainder() {
        let mut doc = CadDocument::new("dwg");
        doc.blocks.insert(
            "LOCKED_BLK".to_string(),
            crate::ir::CadBlock {
                name: "LOCKED_BLK".to_string(),
                base_pt: [0.0, 0.0, 0.0],
                entities: vec![CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [100.0, 0.0, 0.0],
                    },
                }],
            },
        );
        let common = CadEntityCommon::default();

        // 36. CircleWall (+ polar Opening cutout test)
        let mut w_cw = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_wall_base(&mut w_cw, 120.0, 120.0);
        w_cw.write_rc(0);
        w_cw.write_3bd([2000.0, 2000.0, 0.0]);
        w_cw.write_bd(1500.0);
        let mut cw_common = common.clone();
        cw_common.handle = 0x5001;
        let r_cw = StandardOdaEngine::decode(
            StandardAecClassKind::CircleWall,
            &w_cw.finish(
                StandardAecClassKind::CircleWall.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &cw_common,
            &doc,
        )
        .unwrap();
        assert!(r_cw.remainders.is_zero_bit_remainder());
        if let StandardEngineItem::Arch(StandardArchParsed::CircleWall(cw)) = r_cw.item {
            let cut = StandardOpeningCutout {
                host_wall_id: 0x5001,
                center_pt: [2000.0, 3500.0, 0.0],
                width: 900.0,
                angle: 0.0,
                wall_w: 240.0,
            };
            let clipped = emit_std_circle_wall_geometry(&cw, &[&cut]);
            assert!(clipped
                .iter()
                .any(|e| matches!(e.kind, CadEntityKind::Arc { .. })));
            assert!(clipped
                .iter()
                .any(|e| matches!(e.kind, CadEntityKind::Line { .. })));
        } else {
            panic!("expected CircleWall");
        }

        // 37. PolyWall
        let mut w_pw = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_wall_base(&mut w_pw, 100.0, 100.0);
        w_pw.write_rc(0);
        w_pw.write_curve2d(
            false,
            &[
                ([0.0, 0.0, 0.0], 0.0),
                ([3000.0, 0.0, 0.0], 0.0),
                ([3000.0, 3000.0, 0.0], 0.0),
            ],
        );
        let r_pw = StandardOdaEngine::decode(
            StandardAecClassKind::PolyWall,
            &w_pw.finish(
                StandardAecClassKind::PolyWall.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_pw.remainders.is_zero_bit_remainder());

        // 38 & 39. SectWall & SectSlab
        for kind in [
            StandardAecClassKind::SectWall,
            StandardAecClassKind::SectSlab,
        ] {
            let mut w_sw = StandardOdaBitWriter::new(33, "ANSI_1252");
            write_wall_base(&mut w_sw, 100.0, 100.0);
            w_sw.write_rc(0);
            w_sw.write_3bd([0.0, 0.0, 0.0]);
            w_sw.write_3bd([4000.0, 0.0, 0.0]);
            w_sw.write_bd(0.0);
            w_sw.write_rc(0); // s_ver
            let r_sw = StandardOdaEngine::decode(
                kind,
                &w_sw.finish(kind.canonical_std_dxf_name(), Vec::new()),
                &common,
                &doc,
            )
            .unwrap();
            assert!(r_sw.remainders.is_zero_bit_remainder());
        }

        // 40. SectBeam
        let mut w_sb = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_column_base(&mut w_sb, "CONCRETE");
        w_sb.write_rc(0);
        w_sb.write_src(0);
        w_sb.write_curve2d(
            true,
            &[
                ([0.0, 0.0, 0.0], 0.0),
                ([400.0, 0.0, 0.0], 0.0),
                ([400.0, 600.0, 0.0], 0.0),
                ([0.0, 600.0, 0.0], 0.0),
            ],
        );
        w_sb.write_sbl(0);
        w_sb.write_rc(0);
        w_sb.write_rc(0); // s_ver
        let r_sb = StandardOdaEngine::decode(
            StandardAecClassKind::SectBeam,
            &w_sb.finish(
                StandardAecClassKind::SectBeam.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_sb.remainders.is_zero_bit_remainder());

        // 41. ArcStair
        let mut w_as = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_as.write_entity_base(0, None, 100.0, 0.0);
        w_as.write_rc(0);
        w_as.write_bs(8);
        w_as.write_bd(150.0);
        w_as.write_rc(0);
        w_as.write_bd(0.0);
        w_as.write_bd(0.0);
        w_as.write_bl(0);
        w_as.write_bd(0.0);
        w_as.write_bd(0.0);
        w_as.write_bd(0.0);
        w_as.write_h(0);
        w_as.write_h(0);
        w_as.write_rc(0);
        w_as.write_3bd([0.0, 0.0, 0.0]);
        w_as.write_bd(1000.0);
        w_as.write_bd(2200.0);
        w_as.write_bd(0.0);
        w_as.write_bd(std::f64::consts::PI);
        let r_as = StandardOdaEngine::decode(
            StandardAecClassKind::ArcStair,
            &w_as.finish(
                StandardAecClassKind::ArcStair.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_as.remainders.is_zero_bit_remainder());

        // 42. CurveStair
        let mut w_cs = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_cs.write_entity_base(0, None, 100.0, 0.0);
        w_cs.write_rc(0);
        w_cs.write_bs(6);
        w_cs.write_bd(150.0);
        w_cs.write_rc(0);
        w_cs.write_bd(0.0);
        w_cs.write_bd(0.0);
        w_cs.write_bl(0);
        w_cs.write_bd(0.0);
        w_cs.write_bd(0.0);
        w_cs.write_bd(0.0);
        w_cs.write_h(0);
        w_cs.write_h(0);
        w_cs.write_rc(1);
        w_cs.write_3bd([0.0, 0.0, 0.0]);
        w_cs.write_3bd([3000.0, 0.0, 0.0]);
        w_cs.write_bd(0.3);
        w_cs.write_3bd([0.0, 1200.0, 0.0]);
        w_cs.write_3bd([3000.0, 1200.0, 0.0]);
        w_cs.write_bd(0.3);
        w_cs.write_bd(0.0);
        let r_cs = StandardOdaEngine::decode(
            StandardAecClassKind::CurveStair,
            &w_cs.finish(
                StandardAecClassKind::CurveStair.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_cs.remainders.is_zero_bit_remainder());

        // 43. LockedInsert (case-insensitive match -> identity Insert)
        let mut w_li = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_li.write_entity_base(0, None, 100.0, 0.0);
        w_li.write_rc(0);
        w_li.write_sbl(1);
        w_li.write_t("locked_blk");
        w_li.write_t("k");
        let r_li = StandardOdaEngine::decode(
            StandardAecClassKind::LockedInsert,
            &w_li.finish(
                StandardAecClassKind::LockedInsert.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_li.remainders.is_zero_bit_remainder());
        assert!(matches!(
            r_li.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(ref v)))
                if matches!(&v[0].kind, CadEntityKind::Insert { block_name, .. } if block_name == "LOCKED_BLK")
        ));

        // 44..46. MepPipeFlange, HvacFlange, PlumbingPipeFlange
        let write_flange_base = |w: &mut StandardOdaBitWriter| {
            w.write_pipe_sys_base(0, 100.0, [0.0, 0.0, 1.0]);
            w.write_rc(0);
            w.write_rc(0);
            w.write_3bd([1000.0, 1000.0, 0.0]);
            w.write_3bd([1.0, 0.0, 0.0]);
            w.write_bd(240.0);
            w.write_bd(30.0);
            w.write_src(0);
        };
        let mut w_mf = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_flange_base(&mut w_mf);
        assert!(StandardOdaEngine::decode(
            StandardAecClassKind::MepPipeFlange,
            &w_mf.finish(
                StandardAecClassKind::MepPipeFlange.canonical_std_dxf_name(),
                Vec::new()
            ),
            &common,
            &doc,
        )
        .unwrap()
        .remainders
        .is_zero_bit_remainder());

        let mut w_hf = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_flange_base(&mut w_hf);
        w_hf.write_rc(0);
        w_hf.write_sbl(0);
        w_hf.write_bd(200.0);
        w_hf.write_bd(25.0);
        w_hf.write_t("FL");
        assert!(StandardOdaEngine::decode(
            StandardAecClassKind::HvacFlange,
            &w_hf.finish(
                StandardAecClassKind::HvacFlange.canonical_std_dxf_name(),
                Vec::new()
            ),
            &common,
            &doc,
        )
        .unwrap()
        .remainders
        .is_zero_bit_remainder());

        let mut w_pf = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_flange_base(&mut w_pf);
        w_pf.write_rc(0);
        w_pf.write_bd(150.0);
        w_pf.write_src(0);
        w_pf.write_h(0);
        assert!(StandardOdaEngine::decode(
            StandardAecClassKind::PlumbingPipeFlange,
            &w_pf.finish(
                StandardAecClassKind::PlumbingPipeFlange.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap()
        .remainders
        .is_zero_bit_remainder());

        // 47. HvacValve
        let mut w_hv = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_hv.write_pipe_node_base(0, 100.0, [2000.0, 2000.0, 0.0]);
        w_hv.write_rc(1);
        w_hv.write_h(0);
        w_hv.write_h(0);
        w_hv.write_h(0);
        w_hv.write_bd(350.0);
        w_hv.write_sbl(0);
        w_hv.write_t("CHW");
        w_hv.write_t("DN100");
        w_hv.write_bd(1.0);
        w_hv.write_b(false);
        w_hv.write_bd(0.0);
        w_hv.write_bd(0.0);
        w_hv.write_bd(0.0);
        w_hv.write_b(false);
        assert!(StandardOdaEngine::decode(
            StandardAecClassKind::HvacValve,
            &w_hv.finish(
                StandardAecClassKind::HvacValve.canonical_std_dxf_name(),
                Vec::new()
            ),
            &common,
            &doc,
        )
        .unwrap()
        .remainders
        .is_zero_bit_remainder());

        // 48..54. All 7 G3 Non-Graphical Shells -> EmptyBySpec + exact 0 remainder!
        let mut w_od = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_od.write_rc(1);
        w_od.write_empty_prop_map();
        w_od.write_bl(0);
        let r_od = StandardOdaEngine::decode(
            StandardAecClassKind::ObjectDict,
            &w_od.finish(
                StandardAecClassKind::ObjectDict.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_od.remainders.is_zero_bit_remainder());
        assert!(matches!(
            r_od.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(
                StandardDecodeOutcome::EmptyBySpec
            ))
        ));

        let mut w_sd = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_sd.write_rc(0);
        w_sd.write_empty_prop_map();
        w_sd.write_rc(2);
        w_sd.write_bl(0);
        w_sd.write_t("SET");
        w_sd.write_rc(0);
        for _ in 0..4 {
            w_sd.write_bd(0.0);
        }
        w_sd.write_rc(0);
        w_sd.write_b(false);
        for _ in 0..3 {
            w_sd.write_b(false);
        }
        w_sd.write_rc(0);
        w_sd.write_rc(0);
        let r_sd = StandardOdaEngine::decode(
            StandardAecClassKind::SettingDict,
            &w_sd.finish(
                StandardAecClassKind::SettingDict.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_sd.remainders.is_zero_bit_remainder());
        assert!(matches!(
            r_sd.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(
                StandardDecodeOutcome::EmptyBySpec
            ))
        ));

        let mut w_md = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_md.write_rc(0);
        w_md.write_empty_prop_map();
        w_md.write_rc(0);
        w_md.write_bd(0.0);
        w_md.write_bd(0.0);
        w_md.write_t("MAT1");
        w_md.write_t("MAT2");
        w_md.write_bs(0);
        w_md.write_bs(0);
        w_md.write_b(false);
        w_md.write_b(false);
        w_md.write_h(0);
        w_md.write_h(0);
        w_md.write_rc(0);
        w_md.write_b(false);
        let r_md = StandardOdaEngine::decode(
            StandardAecClassKind::MaterialDict,
            &w_md.finish(
                StandardAecClassKind::MaterialDict.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_md.remainders.is_zero_bit_remainder());
        assert!(matches!(
            r_md.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(
                StandardDecodeOutcome::EmptyBySpec
            ))
        ));

        let mut w_fd = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_fd.write_entity_base(0, None, 100.0, 0.0);
        w_fd.write_rc(0);
        w_fd.write_t("F1");
        w_fd.write_bd(0.0);
        w_fd.write_3bd([1.0e7, 1.0e7, 0.0]);
        w_fd.write_bd(3600.0);
        w_fd.write_h(0);
        w_fd.write_bd(120.0);
        w_fd.write_bl(0);
        w_fd.write_b(true);
        w_fd.write_3bd([1.0e7, 1.0e7, 0.0]);
        w_fd.write_3bd([1.001e7, 1.001e7, 0.0]);
        let r_fd = StandardOdaEngine::decode(
            StandardAecClassKind::FloorDef,
            &w_fd.finish(
                StandardAecClassKind::FloorDef.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_fd.remainders.is_zero_bit_remainder());
        assert!(matches!(
            r_fd.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(
                StandardDecodeOutcome::EmptyBySpec
            ))
        ));

        let mut w_ag = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_ag.write_pipe_base(0, 100.0, [0.0, 0.0, 1.0]);
        w_ag.write_rc(0);
        w_ag.write_bd(0.0);
        w_ag.write_rc(0);
        for _ in 0..6 {
            w_ag.write_3bd([0.0, 0.0, 0.0]);
        }
        w_ag.write_b(false);
        w_ag.write_b(false);
        w_ag.write_bd(0.0);
        w_ag.write_bd(0.0);
        w_ag.write_sbl(0);
        w_ag.write_bd(0.0);
        let r_ag = StandardOdaEngine::decode(
            StandardAecClassKind::HvacAuxiliaryGraph,
            &w_ag.finish(
                StandardAecClassKind::HvacAuxiliaryGraph.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_ag.remainders.is_zero_bit_remainder());
        assert!(matches!(
            r_ag.item,
            StandardEngineItem::Mep(StandardMepParsed::Outcome(
                StandardDecodeOutcome::EmptyBySpec
            ))
        ));

        let mut w_peb = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_peb.write_pipe_entity_base(0, 100.0, [0.0, 0.0, 1.0]);
        w_peb.write_rc(0);
        w_peb.write_3bd([0.0, 0.0, 0.0]);
        w_peb.write_sbl(0);
        let r_peb = StandardOdaEngine::decode(
            StandardAecClassKind::MepPipeEquipmentBase,
            &w_peb.finish(
                StandardAecClassKind::MepPipeEquipmentBase.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_peb.remainders.is_zero_bit_remainder());
        assert!(matches!(
            r_peb.item,
            StandardEngineItem::Mep(StandardMepParsed::Outcome(
                StandardDecodeOutcome::EmptyBySpec
            ))
        ));

        let mut w_pnb = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_pnb.write_pipe_node_base(0, 100.0, [0.0, 0.0, 0.0]);
        let r_pnb = StandardOdaEngine::decode(
            StandardAecClassKind::MepPipeNodeBase,
            &w_pnb.finish(
                StandardAecClassKind::MepPipeNodeBase.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_pnb.remainders.is_zero_bit_remainder());
        assert!(matches!(
            r_pnb.item,
            StandardEngineItem::Mep(StandardMepParsed::Outcome(
                StandardDecodeOutcome::EmptyBySpec
            ))
        ));
    }

    #[test]
    fn iter4_round1_geometry_and_fallback_hardening() {
        let mut doc = CadDocument::new("dwg");
        // Empty block (no drawable entities) + missing block handle + 1D symbol block
        doc.block_handle_names
            .insert(0x901, "EMPTY_MEP_BLK".to_string());
        doc.blocks.insert(
            "EMPTY_MEP_BLK".to_string(),
            crate::ir::CadBlock {
                name: "EMPTY_MEP_BLK".to_string(),
                base_pt: [0.0, 0.0, 0.0],
                entities: Vec::new(),
            },
        );
        doc.block_handle_names
            .insert(0x902, "MISSING_MEP_BLK".to_string());
        doc.block_handle_names
            .insert(0x903, "ONE_D_BLK".to_string());
        doc.blocks.insert(
            "ONE_D_BLK".to_string(),
            crate::ir::CadBlock {
                name: "ONE_D_BLK".to_string(),
                base_pt: [0.0, 0.0, 0.0],
                entities: vec![CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [100.0, 0.0, 0.0],
                    },
                }],
            },
        );
        let common = CadEntityCommon::default();

        // 1. PolyWall hosted opening must NOT cut a phantom doorway into opposite parallel segment.
        let mut w_pw = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_wall_base(&mut w_pw, 100.0, 100.0);
        w_pw.write_rc(0);
        w_pw.write_curve2d(
            true,
            &[
                ([0.0, 0.0, 0.0], 0.0),
                ([4000.0, 0.0, 0.0], 0.0),
                ([4000.0, 3000.0, 0.0], 0.0),
                ([0.0, 3000.0, 0.0], 0.0),
            ],
        );
        let mut pw_common = common.clone();
        pw_common.handle = 0x7100;
        let r_pw = StandardOdaEngine::decode(
            StandardAecClassKind::PolyWall,
            &w_pw.finish(
                StandardAecClassKind::PolyWall.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &pw_common,
            &doc,
        )
        .unwrap();
        let StandardEngineItem::Arch(StandardArchParsed::PolyWall(segs)) = r_pw.item else {
            panic!("expected PolyWall segments");
        };
        assert_eq!(segs.len(), 4);
        let cut = StandardOpeningCutout {
            host_wall_id: 0x7100,
            center_pt: [2000.0, 0.0, 0.0],
            width: 900.0,
            angle: 0.0,
            wall_w: 200.0,
        };
        let bot_ents = emit_std_wall_geometry(&segs[0], &[&cut]);
        let top_ents = emit_std_wall_geometry(&segs[2], &[&cut]);
        let top_unclipped = emit_std_wall_geometry(&segs[2], &[]);
        // Bottom segment IS split into 2 spans (more lines than unbroken 4-line wall).
        assert!(
            bot_ents.len() > top_unclipped.len(),
            "hosted opening must cut bottom PolyWall segment"
        );
        // Opposite parallel top segment (3000mm away) must stay completely unbroken!
        assert_eq!(
            top_ents.len(),
            top_unclipped.len(),
            "opposite PolyWall segment must not get a phantom opening cutout"
        );

        // 2. Empty/missing MEP symbol blocks must fall back to GB/T parametric symbology (not invisible Insert),
        //    and LockedInsert referencing an empty block must return EmptyBySpec.
        for bad_h in [0x901_u64, 0x902_u64] {
            // HvacDuctValve
            let mut w_dv = StandardOdaBitWriter::new(33, "ANSI_1252");
            w_dv.write_pipe_node_base(0, 100.0, [1000.0, 1000.0, 0.0]);
            w_dv.write_rc(0);
            w_dv.write_bd(500.0);
            w_dv.write_bd(300.0);
            w_dv.write_bd(400.0);
            w_dv.write_t("FD");
            w_dv.write_bd(0.0);
            w_dv.write_h(bad_h);
            w_dv.write_h(bad_h);
            w_dv.write_h(0);
            w_dv.write_h(0);
            w_dv.write_h(0);
            w_dv.write_bl(0);
            w_dv.write_t("SA");
            w_dv.write_b(true);
            let r_dv = StandardOdaEngine::decode(
                StandardAecClassKind::HvacDuctValve,
                &w_dv.finish(
                    StandardAecClassKind::HvacDuctValve.canonical_std_dxf_name(),
                    Vec::new(),
                ),
                &common,
                &doc,
            )
            .unwrap();
            let StandardEngineItem::Mep(StandardMepParsed::Outcome(
                StandardDecodeOutcome::Handled(ents),
            )) = r_dv.item
            else {
                panic!("expected Handled parametric fallback for HvacDuctValve");
            };
            assert!(!ents.is_empty());
            assert!(
                !ents
                    .iter()
                    .any(|e| matches!(e.kind, CadEntityKind::Insert { .. })),
                "empty/missing block handle {bad_h:#x} must not emit invisible Insert"
            );

            // HvacValve
            let mut w_hv = StandardOdaBitWriter::new(33, "ANSI_1252");
            w_hv.write_pipe_node_base(0, 100.0, [2000.0, 2000.0, 0.0]);
            w_hv.write_rc(0);
            w_hv.write_h(bad_h);
            w_hv.write_h(0);
            w_hv.write_h(0);
            w_hv.write_bd(180.0);
            w_hv.write_sbl(0);
            w_hv.write_t("CHW");
            w_hv.write_t("DN50");
            w_hv.write_bd(1.0);
            w_hv.write_b(false);
            w_hv.write_bd(0.0);
            w_hv.write_bd(0.0);
            w_hv.write_bd(0.0);
            let r_hv = StandardOdaEngine::decode(
                StandardAecClassKind::HvacValve,
                &w_hv.finish(
                    StandardAecClassKind::HvacValve.canonical_std_dxf_name(),
                    Vec::new(),
                ),
                &common,
                &doc,
            )
            .unwrap();
            let StandardEngineItem::Mep(StandardMepParsed::Outcome(
                StandardDecodeOutcome::Handled(ents),
            )) = r_hv.item
            else {
                panic!("expected Handled parametric fallback for HvacValve");
            };
            assert!(!ents.is_empty());
            assert!(!ents
                .iter()
                .any(|e| matches!(e.kind, CadEntityKind::Insert { .. })));
        }

        // LockedInsert pointing to EMPTY_MEP_BLK -> EmptyBySpec
        let mut w_li = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_li.write_entity_base(0, None, 100.0, 0.0);
        w_li.write_rc(0);
        w_li.write_sbl(1);
        w_li.write_t("empty_mep_blk");
        w_li.write_t("");
        let r_li = StandardOdaEngine::decode(
            StandardAecClassKind::LockedInsert,
            &w_li.finish(
                StandardAecClassKind::LockedInsert.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(matches!(
            r_li.item,
            StandardEngineItem::Arch(StandardArchParsed::Outcome(
                StandardDecodeOutcome::EmptyBySpec
            ))
        ));

        // 3. 1D symbol block must NOT explode scale to 6,000,000x, and small valid dims (> 1.0) are preserved.
        let build_term = |w_mm: f64, h_mm: f64, blk_h: u64| {
            let mut w_ht = StandardOdaBitWriter::new(33, "ANSI_1252");
            w_ht.write_pipe_node_base(0, 100.0, [500.0, 500.0, 0.0]);
            w_ht.write_rc(0);
            w_ht.write_sbl(0);
            w_ht.write_t("SA");
            w_ht.write_t("Diffuser");
            w_ht.write_t("D60");
            w_ht.write_bd(w_mm);
            w_ht.write_bd(h_mm);
            w_ht.write_bd(100.0);
            w_ht.write_bd(0.0);
            w_ht.write_bd(0.0);
            w_ht.write_3bd([0.0, 0.0, 0.0]);
            w_ht.write_bd(0.0);
            w_ht.write_bd(0.0);
            w_ht.write_bd(0.0);
            w_ht.write_h(blk_h);
            w_ht.write_h(0);
            w_ht.write_bl(0);
            w_ht.write_bl(0);
            w_ht.finish(
                StandardAecClassKind::HvacTerminal.canonical_std_dxf_name(),
                Vec::new(),
            )
        };
        let r_1d = StandardOdaEngine::decode(
            StandardAecClassKind::HvacTerminal,
            &build_term(600.0, 600.0, 0x903),
            &common,
            &doc,
        )
        .unwrap();
        let StandardEngineItem::Mep(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
            ents_1d,
        ))) = r_1d.item
        else {
            panic!("expected Handled Insert for 1D symbol block");
        };
        match &ents_1d[0].kind {
            CadEntityKind::Insert { scale, .. } => {
                assert!((scale[0] - 6.0).abs() < 1.0e-6, "sx={}", scale[0]);
                assert!(
                    (scale[1] - 6.0).abs() < 1.0e-6,
                    "1D block must use uniform scale instead of dividing by 1e-4, got sy={}",
                    scale[1]
                );
            }
            other => panic!("expected Insert, got {other:?}"),
        }

        let r_small = StandardOdaEngine::decode(
            StandardAecClassKind::HvacTerminal,
            &build_term(60.0, 40.0, 0),
            &common,
            &doc,
        )
        .unwrap();
        let StandardEngineItem::Mep(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
            ents_small,
        ))) = r_small.item
        else {
            panic!("expected Handled parametric small terminal");
        };
        if let CadEntityKind::LwPolyline { vertices, .. } = &ents_small[0].kind {
            let min_x = vertices.iter().map(|v| v.x).fold(f64::INFINITY, f64::min);
            let max_x = vertices
                .iter()
                .map(|v| v.x)
                .fold(f64::NEG_INFINITY, f64::max);
            let min_y = vertices.iter().map(|v| v.y).fold(f64::INFINITY, f64::min);
            let max_y = vertices
                .iter()
                .map(|v| v.y)
                .fold(f64::NEG_INFINITY, f64::max);
            assert!(
                ((max_x - min_x) - 60.0).abs() < 1.0e-6,
                "small width 60 must be preserved, got {}",
                max_x - min_x
            );
            assert!(
                ((max_y - min_y) - 40.0).abs() < 1.0e-6,
                "small height 40 must be preserved, got {}",
                max_y - min_y
            );
        } else {
            panic!("expected outer LwPolyline frame");
        }

        // 4. RectStair bottom-floor negative-slope diagonal cut (x_top < x_bot) preserves clipped treads.
        let mut w_rs = StandardOdaBitWriter::new(33, "ANSI_1252");
        w_rs.write_entity_base(0, None, 100.0, 0.0);
        w_rs.write_rc(1); // ComposeStairBase c_ver = 1
        w_rs.write_bl(0);
        w_rs.write_rc(0); // floor_pos = 0 (bottom floor)
        for d in [0.0, 300.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] {
            w_rs.write_bd(d); // dims[1] = tread_w = 300.0
        }
        w_rs.write_sbs(0);
        w_rs.write_bd(-std::f64::consts::FRAC_PI_4); // cut_angle = -pi/4 -> slope = -1.0 (x_bot=2250, x_top=1050)
        w_rs.write_bd(0.0); // rotation
        w_rs.write_3bd([0.0, 0.0, 0.0]); // pos
        w_rs.write_bd(3.0);
        w_rs.write_bd(0.0);
        w_rs.write_bd(0.0);
        w_rs.write_bs(1);
        for _ in 0..6 {
            w_rs.write_h(0);
        }
        w_rs.write_t("");
        w_rs.write_t("");
        w_rs.write_h(0);
        w_rs.write_rc(1); // r_ver = 1
        w_rs.write_bd(1200.0); // flight1_w
        w_rs.write_bd(1200.0); // landing_depth
        w_rs.write_bs(10); // steps1 (run1 = 3000)
        w_rs.write_bs(10); // steps2
        w_rs.write_bd(2600.0); // total_w
        w_rs.write_rc(0);
        w_rs.write_rc(0);
        for _ in 0..6 {
            w_rs.write_bd(0.0);
        }
        let r_rs = StandardOdaEngine::decode(
            StandardAecClassKind::RectStair,
            &w_rs.finish(
                StandardAecClassKind::RectStair.canonical_std_dxf_name(),
                Vec::new(),
            ),
            &common,
            &doc,
        )
        .unwrap();
        assert!(r_rs.remainders.is_zero_bit_remainder());
        let StandardEngineItem::Arch(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
            stair_ents,
        ))) = r_rs.item
        else {
            panic!("expected Handled RectStair");
        };
        // Check partially clipped vertical tread lines at x = 1200, 1500, 1800, 2100 (each starting at y=0).
        for (tx, expected_y1) in [
            (1200.0, 1050.0),
            (1500.0, 750.0),
            (1800.0, 450.0),
            (2100.0, 150.0),
        ] {
            let found = stair_ents.iter().any(|e| {
                matches!(
                    e.kind,
                    CadEntityKind::Line { start, end }
                        if (start[0] - tx).abs() < 1.0e-3
                            && (end[0] - tx).abs() < 1.0e-3
                            && start[1].abs() < 1.0e-3
                            && (end[1] - expected_y1).abs() < 1.0e-3
                )
            });
            assert!(
                found,
                "negative-slope RectStair must keep clipped tread at x={tx} up to y={expected_y1}"
            );
        }

        // 5a. CircleWall with opening at 90 deg must NOT emit artificial seam jambs at 0 / TAU.
        let cw = crate::aec::standard_oda::ext_g2_derived::StandardCircleWallDescriptor {
            handle: 0x7200,
            common: common.clone(),
            center: [2000.0, 2000.0, 0.0],
            radius: 1500.0,
            left_w: 120.0,
            right_w: 120.0,
        };
        let cw_cut = StandardOpeningCutout {
            host_wall_id: 0x7200,
            center_pt: [2000.0, 3500.0, 0.0],
            width: 900.0,
            angle: 0.0,
            wall_w: 240.0,
        };
        let cw_ents = emit_std_circle_wall_geometry(&cw, &[&cw_cut]);
        let arc_count = cw_ents
            .iter()
            .filter(|e| matches!(e.kind, CadEntityKind::Arc { .. }))
            .count();
        let jamb_count = cw_ents
            .iter()
            .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
            .count();
        assert_eq!(
            arc_count, 2,
            "single opening must merge wraparound into 1 outer + 1 inner arc"
        );
        assert_eq!(
            jamb_count, 2,
            "single opening must emit only 2 jambs (no +X seam jambs)"
        );
        assert!(
            !cw_ents.iter().any(|e| matches!(
                e.kind,
                CadEntityKind::Line { start, end }
                    if (start[1] - 2000.0).abs() < 1.0e-3
                        && (end[1] - 2000.0).abs() < 1.0e-3
                        && start[0] > 2000.0
            )),
            "must not emit artificial seam jamb along +X (angle 0)"
        );

        // 5b. validate_aec_dim rejects out-of-range wall widths on CircleWall and PolyWall.
        let mut w_bad_cw = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_wall_base(&mut w_bad_cw, 1.0e12, 120.0);
        w_bad_cw.write_rc(0);
        w_bad_cw.write_3bd([0.0, 0.0, 0.0]);
        w_bad_cw.write_bd(1500.0);
        assert!(
            StandardOdaEngine::decode(
                StandardAecClassKind::CircleWall,
                &w_bad_cw.finish(
                    StandardAecClassKind::CircleWall.canonical_std_dxf_name(),
                    Vec::new(),
                ),
                &common,
                &doc,
            )
            .is_err(),
            "CircleWall must reject out-of-range left_w"
        );

        let mut w_bad_pw = StandardOdaBitWriter::new(33, "ANSI_1252");
        write_wall_base(&mut w_bad_pw, 120.0, 1.0e12);
        w_bad_pw.write_rc(0);
        w_bad_pw.write_curve2d(false, &[([0.0, 0.0, 0.0], 0.0), ([1000.0, 0.0, 0.0], 0.0)]);
        assert!(
            StandardOdaEngine::decode(
                StandardAecClassKind::PolyWall,
                &w_bad_pw.finish(
                    StandardAecClassKind::PolyWall.canonical_std_dxf_name(),
                    Vec::new(),
                ),
                &common,
                &doc,
            )
            .is_err(),
            "PolyWall must reject out-of-range right_w"
        );
    }
}
