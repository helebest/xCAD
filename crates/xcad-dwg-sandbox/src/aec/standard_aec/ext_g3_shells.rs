//! G3 Non-Graphical / Dictionary / Metadata / Abstract Base Shell decoders (7 classes):
//! `ObjectDict`, `SettingDict`, `MaterialDict`, `FloorDef`, `HvacAuxiliaryGraph`,
//! `MepPipeEquipmentBase`, `MepPipeNodeBase`.
//!
//! Every class consumes its exact standard AEC bitstream to 3-stream zero-remainder and returns
//! `StandardDecodeOutcome::EmptyBySpec` (`0` primitives, `0` extents pollution).

#![forbid(unsafe_code)]

use crate::aec::bitstream::AecError;
use crate::aec::standard_aec::base::{
    StandardAecReader, StandardArchObjectBase, StandardDecodeOutcome, StandardEntityBase,
    StandardPipeBase, StandardPipeEquipmentBase, StandardPipeNodeBase,
};

/// 48. `StandardAecClassKind::ObjectDict`
pub fn parse_std_object_dict(
    r: &mut StandardAecReader<'_>,
) -> Result<StandardDecodeOutcome, AecError> {
    let _base = StandardArchObjectBase::read(r)?;
    Ok(StandardDecodeOutcome::EmptyBySpec)
}

/// 49. `StandardAecClassKind::SettingDict`
pub fn parse_std_setting_dict(
    r: &mut StandardAecReader<'_>,
) -> Result<StandardDecodeOutcome, AecError> {
    let _base = StandardArchObjectBase::read(r)?;
    let v = r.read_rc()?;
    if v > 2 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    if v > 0 {
        let _setting_flags = r.read_bl()?;
    }
    let _name = r.read_t()?;
    let _mode = r.read_rc()?;
    for _ in 0..4 {
        let _ = r.read_bd()?;
    }
    if v > 0 {
        let _ = r.read_rc()?;
        let _ = r.read_b()?;
    }
    for _ in 0..3 {
        let _ = r.read_b()?;
    }
    if v > 1 {
        let _ = r.read_rc()?;
        let _ = r.read_rc()?;
    }
    Ok(StandardDecodeOutcome::EmptyBySpec)
}

/// 50. `StandardAecClassKind::MaterialDict`
pub fn parse_std_material_dict(
    r: &mut StandardAecReader<'_>,
) -> Result<StandardDecodeOutcome, AecError> {
    let _base = StandardArchObjectBase::read(r)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _ = r.read_bd()?;
    let _ = r.read_bd()?;
    let _ = r.read_t()?;
    let _ = r.read_t()?;
    let _ = r.read_bs()?;
    let _ = r.read_bs()?;
    let _ = r.read_b()?;
    let _ = r.read_b()?;
    let _ = r.read_h();
    let _ = r.read_h();
    let _ = r.read_rc()?;
    let _ = r.read_b()?;
    Ok(StandardDecodeOutcome::EmptyBySpec)
}

/// 51. `StandardAecClassKind::FloorDef` (`min_pt`/`max_pt` NEVER emit geometry or stretch extents!)
pub fn parse_std_floor_def(
    r: &mut StandardAecReader<'_>,
) -> Result<StandardDecodeOutcome, AecError> {
    let _eb = StandardEntityBase::read(r, false)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _floor_name = r.read_t()?;
    let _elevation = r.read_bd()?;
    let _base_pt = r.read_3bd()?;
    let _floor_h = r.read_bd()?;
    let _ref_id = r.read_h();
    let _slab_thick = r.read_bd()?;
    let _floor_flags = r.read_bl()?;
    let _is_active = r.read_b()?;
    let _min_pt = r.read_3bd()?;
    let _max_pt = r.read_3bd()?;
    Ok(StandardDecodeOutcome::EmptyBySpec)
}

/// 52. `StandardAecClassKind::HvacAuxiliaryGraph`
pub fn parse_std_hvac_auxiliary_graph(
    r: &mut StandardAecReader<'_>,
) -> Result<StandardDecodeOutcome, AecError> {
    let _pb = StandardPipeBase::read(r)?;
    let base_ver = r.read_rc()?;
    if base_ver > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(base_ver)));
    }
    let _d0 = r.read_bd()?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    for _ in 0..6 {
        let _ = r.read_3bd()?;
    }
    let _ = r.read_b()?;
    let _ = r.read_b()?;
    let _ = r.read_bd()?;
    let _ = r.read_bd()?;
    let _ = r.read_sbl()?;
    let _ = r.read_bd()?;
    Ok(StandardDecodeOutcome::EmptyBySpec)
}

/// 53. `StandardAecClassKind::MepPipeEquipmentBase`
pub fn parse_std_mep_pipe_equipment_base(
    r: &mut StandardAecReader<'_>,
) -> Result<StandardDecodeOutcome, AecError> {
    let _eb = StandardPipeEquipmentBase::read(r)?;
    Ok(StandardDecodeOutcome::EmptyBySpec)
}

/// 54. `StandardAecClassKind::MepPipeNodeBase`
pub fn parse_std_mep_pipe_node_base(
    r: &mut StandardAecReader<'_>,
) -> Result<StandardDecodeOutcome, AecError> {
    let _nb = StandardPipeNodeBase::read(r)?;
    Ok(StandardDecodeOutcome::EmptyBySpec)
}
