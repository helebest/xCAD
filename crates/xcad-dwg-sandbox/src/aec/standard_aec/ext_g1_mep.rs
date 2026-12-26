//! G1 Dual-Mode standard non-obfuscated DWG MEP entity decoders (6 classes):
//! `HvacDuctValve`, `HvacTerminal`, `HvacWaterEquipment`, `PlumbingEquipment`,
//! `PlumbingValve`, `HvacAxialFan`.
//!
//! Each class resolves its linked 2D symbol block handle first (scaling cleanly from the block's
//! native bounding box when available) and falls back to GB/T 50114 / GB/T 50106 parametric 2D
//! symbology when the block handle is absent or empty.

#![forbid(unsafe_code)]

use crate::aec::arch::{validate_aec_dim, validate_aec_entities, validate_aec_pt3};
use crate::aec::bitstream::AecError;
use crate::aec::standard_aec::base::{
    StandardAecReader, StandardDecodeOutcome, StandardPipeEquipmentBase, StandardPipeNodeBase,
    MAX_ID_ARRAY,
};
use crate::ir::{CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadPolylineVertex};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

const MAX_EQUIP_PORTS: usize = 64;
const MAX_PORT_KVS: usize = 256;

#[inline]
fn make_line(common: &CadEntityCommon, a: [f64; 2], b: [f64; 2], z: f64) -> CadEntity {
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Line {
            start: [a[0], a[1], z],
            end: [b[0], b[1], z],
        },
    }
}

#[inline]
fn make_circle(common: &CadEntityCommon, center: [f64; 3], radius: f64) -> CadEntity {
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Circle { center, radius },
    }
}

fn make_rect_polyline(
    common: &CadEntityCommon,
    center: [f64; 2],
    ux: f64,
    uy: f64,
    half_len: f64,
    half_w: f64,
    z: f64,
) -> CadEntity {
    let nx = -uy;
    let ny = ux;
    let corners = [
        [
            center[0] - ux * half_len - nx * half_w,
            center[1] - uy * half_len - ny * half_w,
        ],
        [
            center[0] + ux * half_len - nx * half_w,
            center[1] + uy * half_len - ny * half_w,
        ],
        [
            center[0] + ux * half_len + nx * half_w,
            center[1] + uy * half_len + ny * half_w,
        ],
        [
            center[0] - ux * half_len + nx * half_w,
            center[1] - uy * half_len + ny * half_w,
        ],
    ];
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::LwPolyline {
            closed: true,
            plinegen: false,
            elevation: z,
            const_width: 0.0,
            vertices: corners
                .iter()
                .map(|p| CadPolylineVertex {
                    x: p[0],
                    y: p[1],
                    bulge: 0.0,
                })
                .collect(),
        },
    }
}

fn resolve_style_name(doc: &CadDocument, style_id: u64) -> String {
    if style_id != 0 {
        if let Some(name) = doc.style_handle_names.get(&style_id) {
            return name.clone();
        }
    }
    "Standard".to_string()
}

fn upright_angle(mut ang: f64) -> f64 {
    ang = ang.rem_euclid(TAU);
    if ang > FRAC_PI_2 + 1.0e-4 && ang <= 3.0 * FRAC_PI_2 + 1.0e-4 {
        ang = (ang + PI).rem_euclid(TAU);
    }
    ang
}

fn make_text(
    common: &CadEntityCommon,
    pos: [f64; 3],
    height: f64,
    rotation_rad: f64,
    style: String,
    raw_text: String,
) -> CadEntity {
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Text {
            ins_pt: pos,
            align_pt: [pos[0], pos[1]],
            height: height.max(1.0e-3),
            rotation_rad,
            width_factor: 0.7,
            oblique_rad: 0.0,
            horiz_align: 1,
            vert_align: 2,
            style,
            raw_text,
        },
    }
}

/// Computes the 2D XY bounding span `(width, height)` of a block definition when its geometry is
/// present in `doc.blocks`.
pub(crate) fn block_2d_bbox_span(doc: &CadDocument, block_name: &str) -> Option<(f64, f64)> {
    let blk = doc.blocks.get(block_name)?;
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut acc = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    };
    for ent in &blk.entities {
        match &ent.kind {
            CadEntityKind::Line { start, end } => {
                acc(start[0], start[1]);
                acc(end[0], end[1]);
            }
            CadEntityKind::LwPolyline { vertices, .. } => {
                for v in vertices {
                    acc(v.x, v.y);
                }
            }
            CadEntityKind::Circle { center, radius }
            | CadEntityKind::Arc { center, radius, .. } => {
                acc(center[0] - radius, center[1] - radius);
                acc(center[0] + radius, center[1] + radius);
            }
            CadEntityKind::Solid { corners, .. } => {
                for c in corners {
                    acc(c[0], c[1]);
                }
            }
            CadEntityKind::Point { pos } => acc(pos[0], pos[1]),
            _ => {}
        }
    }
    if min_x.is_finite() && max_x.is_finite() && min_y.is_finite() && max_y.is_finite() {
        let w = (max_x - min_x).abs();
        let h = (max_y - min_y).abs();
        if w > 1.0 || h > 1.0 {
            return Some((w, h));
        }
    }
    None
}

const MIN_MEP_BLOCK_SCALE: f64 = 0.01;
const MAX_MEP_BLOCK_SCALE: f64 = 1000.0;

/// Preserves valid positive decoded MEP dimensions (`> 1.0`), falling back to `default_mm`
/// only when the decoded value is non-finite or degenerate (`<= 1.0`).
#[inline]
fn resolve_mep_dim(raw: f64, default_mm: f64) -> f64 {
    if raw.is_finite() && raw.abs() > 1.0 {
        raw.abs()
    } else {
        default_mm
    }
}

/// Resolves a block handle only when the target `CadBlock` exists in `doc.blocks` and contains at
/// least one drawable entity, preventing invisible `Insert` references from suppressing parametric
/// GB/T fallback symbology.
pub(crate) fn resolve_drawable_block_by_handle(doc: &CadDocument, handle: u64) -> Option<&str> {
    if handle == 0 {
        return None;
    }
    let bname = doc.block_handle_names.get(&handle)?;
    let blk = doc.blocks.get(bname)?;
    if blk
        .entities
        .iter()
        .any(crate::aec::entity_is_drawable_block_content)
    {
        Some(bname.as_str())
    } else {
        None
    }
}

/// Derives safe 2D scale factors from `block_2d_bbox_span`. For 1D symbol blocks (only one axis
/// `> 1.0`), derives uniform scale from the non-degenerate axis instead of dividing by a tiny
/// clamped zero span, and clamps both axes to `[MIN_MEP_BLOCK_SCALE, MAX_MEP_BLOCK_SCALE]`.
fn scale_from_block_bbox(
    doc: &CadDocument,
    block_name: &str,
    target_x: f64,
    target_y: f64,
) -> (f64, f64) {
    let Some((bw, bh)) = block_2d_bbox_span(doc, block_name) else {
        return (1.0, 1.0);
    };
    let (sx, sy) = if bw > 1.0 && bh > 1.0 {
        (target_x / bw, target_y / bh)
    } else if bw > 1.0 {
        let u = target_x / bw;
        (u, u)
    } else if bh > 1.0 {
        let u = target_y / bh;
        (u, u)
    } else {
        (1.0, 1.0)
    };
    (
        sx.clamp(MIN_MEP_BLOCK_SCALE, MAX_MEP_BLOCK_SCALE),
        sy.clamp(MIN_MEP_BLOCK_SCALE, MAX_MEP_BLOCK_SCALE),
    )
}

pub(crate) fn make_insert(
    common: &CadEntityCommon,
    block_name: String,
    ins_pt: [f64; 3],
    scale: [f64; 3],
    rotation_rad: f64,
) -> CadEntity {
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Insert {
            block_name,
            ins_pt,
            scale,
            rotation_rad,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    }
}

/// Shared GB/T 50106 / GB/T 50114 bowtie double-triangle valve symbol.
pub(crate) fn emit_bowtie_valve(
    common: &CadEntityCommon,
    center: [f64; 3],
    rot_rad: f64,
    half_len: f64,
    half_h: f64,
) -> Vec<CadEntity> {
    let (sr, cr) = rot_rad.sin_cos();
    let nx = -sr;
    let ny = cr;
    let z = center[2];
    let p1 = [
        center[0] - half_len * cr - half_h * nx,
        center[1] - half_len * sr - half_h * ny,
    ];
    let p2 = [
        center[0] - half_len * cr + half_h * nx,
        center[1] - half_len * sr + half_h * ny,
    ];
    let p3 = [
        center[0] + half_len * cr - half_h * nx,
        center[1] + half_len * sr - half_h * ny,
    ];
    let p4 = [
        center[0] + half_len * cr + half_h * nx,
        center[1] + half_len * sr + half_h * ny,
    ];
    vec![
        make_line(common, p1, p2, z),
        make_line(common, p3, p4, z),
        make_line(common, p1, p4, z),
        make_line(common, p2, p3, z),
    ]
}

/// 30. `StandardAecClassKind::HvacDuctValve`
pub fn parse_std_hvac_duct_valve(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let nb = StandardPipeNodeBase::read(r)?;
    let v = r.read_rc()?;
    if v > 5 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let duct_w = r.read_bd()?;
    let valve_len = r.read_bd()?;
    let _duct_h = r.read_bd()?;
    let _spec_str = r.read_t()?;
    let rot_rad = r.read_bd()?;
    let h_body = r.read_h();
    let h_actuator = r.read_h();
    let _h_extra = r.read_h();
    let _h_tmp = r.read_h();
    let _h_riser = r.read_h();
    let _flags_u32 = r.read_bl()?;
    let _sys_name = r.read_t()?;
    let has_actuator = r.read_b()?;
    if v > 0 {
        if v < 4 {
            let _ = r.read_b()?;
        } else {
            let _ = r.read_sbs()?;
        }
    }
    let (label_text, label_off) = if v > 1 {
        (r.read_t()?, r.read_3bd()?)
    } else {
        (String::new(), [0.0; 3])
    };
    let text_h_mm = if v > 2 { r.read_bd()? } else { 3.0 };
    let h_text_style = if v > 4 { r.read_h() } else { 0 };

    let center = nb.equip.center;
    validate_aec_pt3(center)?;
    validate_aec_dim(duct_w)?;
    validate_aec_dim(valve_len)?;
    let s = nb.equip.pipe_ent.sys.entity.scale;
    let w = resolve_mep_dim(duct_w, 100.0);
    let len = resolve_mep_dim(valve_len, 80.0);
    let rot = if rot_rad.is_finite() { rot_rad } else { 0.0 };
    let mut out = Vec::new();

    if let Some(bname) = resolve_drawable_block_by_handle(doc, h_body) {
        let (sx, sy) = scale_from_block_bbox(doc, bname, len, w);
        out.push(make_insert(
            common,
            bname.to_string(),
            center,
            [sx, sy, 1.0],
            rot,
        ));
        if has_actuator {
            if let Some(act_name) = resolve_drawable_block_by_handle(doc, h_actuator) {
                out.push(make_insert(
                    common,
                    act_name.to_string(),
                    center,
                    [1.0, 1.0, 1.0],
                    rot,
                ));
            }
        }
    }

    if out.is_empty() {
        // Parametric GB/T 50114 damper box + diagonal blade + actuator stem.
        let (sr, cr) = rot.sin_cos();
        let nx = -sr;
        let ny = cr;
        let hl = 0.5 * len;
        let hw = 0.5 * w;
        let z = center[2];
        out.push(make_rect_polyline(
            common,
            [center[0], center[1]],
            cr,
            sr,
            hl,
            hw,
            z,
        ));
        let diag_a = [center[0] - hl * cr - hw * nx, center[1] - hl * sr - hw * ny];
        let diag_b = [center[0] + hl * cr + hw * nx, center[1] + hl * sr + hw * ny];
        out.push(make_line(common, diag_a, diag_b, z));
        if has_actuator {
            let stem0 = [center[0] + hw * nx, center[1] + hw * ny];
            let stem1 = [
                center[0] + (hw + 0.35 * len) * nx,
                center[1] + (hw + 0.35 * len) * ny,
            ];
            out.push(make_line(common, stem0, stem1, z));
            out.push(make_circle(
                common,
                [stem1[0], stem1[1], z],
                (0.15 * len).max(4.0),
            ));
        }
    }

    if !label_text.trim().is_empty() {
        let th = if text_h_mm.is_finite() && text_h_mm > 0.1 {
            text_h_mm * s
        } else {
            3.0 * s
        };
        let (sr, cr) = rot.sin_cos();
        let lp = if label_off[0].hypot(label_off[1]) > 1.0e-3 {
            [
                center[0] + label_off[0],
                center[1] + label_off[1],
                center[2],
            ]
        } else {
            [
                center[0] - sr * (0.5 * w + 0.8 * th),
                center[1] + cr * (0.5 * w + 0.8 * th),
                center[2],
            ]
        };
        out.push(make_text(
            common,
            lp,
            th,
            upright_angle(rot),
            resolve_style_name(doc, h_text_style),
            label_text.trim().to_string(),
        ));
    }

    validate_aec_entities(&out)?;
    Ok(StandardDecodeOutcome::Handled(out))
}

/// 31. `StandardAecClassKind::HvacTerminal`
pub fn parse_std_hvac_terminal(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let nb = StandardPipeNodeBase::read(r)?;
    let v = r.read_rc()?;
    if v > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let term_type = r.read_sbl()?;
    let _sys_name = r.read_t()?;
    let _kind_name = r.read_t()?;
    let _model_code = r.read_t()?;
    let width = r.read_bd()?;
    let height = r.read_bd()?;
    let _depth = r.read_bd()?;
    let _d200 = r.read_bd()?;
    let rot_rad = r.read_bd()?;
    let _pt268 = r.read_3bd()?;
    let _air_flow = r.read_bd()?;
    let _d218 = r.read_bd()?;
    let _d220 = r.read_bd()?;
    let h_block_2d = r.read_h();
    let _h_block_3d = r.read_h();
    let _ids1 = r.read_id_array(MAX_ID_ARRAY)?;
    let _ids2 = r.read_id_array(MAX_ID_ARRAY)?;
    if v > 0 {
        let _flip_mode = r.read_sbs()?;
    }
    let (label_text, label_off, text_h_mm) = if v > 1 {
        (r.read_t()?, r.read_3bd()?, r.read_bd()?)
    } else {
        (String::new(), [0.0; 3], 3.0)
    };
    let h_text_style = if v > 2 { r.read_h() } else { 0 };
    if v > 3 {
        let _off_3d = r.read_3bd()?;
    }

    let center = nb.equip.center;
    validate_aec_pt3(center)?;
    validate_aec_dim(width)?;
    validate_aec_dim(height)?;
    let s = nb.equip.pipe_ent.sys.entity.scale;
    let w = resolve_mep_dim(width, 150.0);
    let h = resolve_mep_dim(height, 150.0);
    let rot = if rot_rad.is_finite() { rot_rad } else { 0.0 };
    let mut out = Vec::new();

    if let Some(bname) = resolve_drawable_block_by_handle(doc, h_block_2d) {
        let (sx, sy) = scale_from_block_bbox(doc, bname, w, h);
        out.push(make_insert(
            common,
            bname.to_string(),
            center,
            [sx, sy, 1.0],
            rot,
        ));
    }

    if out.is_empty() {
        // GB/T 50114 concentric diffuser boxes + X blades or louver slats.
        let (sr, cr) = rot.sin_cos();
        let nx = -sr;
        let ny = cr;
        let hw = 0.5 * w;
        let hh = 0.5 * h;
        let z = center[2];
        out.push(make_rect_polyline(
            common,
            [center[0], center[1]],
            cr,
            sr,
            hw,
            hh,
            z,
        ));
        if term_type == 1 {
            // Louver slats
            for frac in [-0.5, 0.0, 0.5] {
                let off = frac * hh;
                out.push(make_line(
                    common,
                    [
                        center[0] - hw * cr + off * nx,
                        center[1] - hw * sr + off * ny,
                    ],
                    [
                        center[0] + hw * cr + off * nx,
                        center[1] + hw * sr + off * ny,
                    ],
                    z,
                ));
            }
        } else {
            // Concentric diffuser + diagonal X blades
            out.push(make_rect_polyline(
                common,
                [center[0], center[1]],
                cr,
                sr,
                0.65 * hw,
                0.65 * hh,
                z,
            ));
            let c0 = [center[0] - hw * cr - hh * nx, center[1] - hw * sr - hh * ny];
            let c1 = [center[0] + hw * cr - hh * nx, center[1] + hw * sr - hh * ny];
            let c2 = [center[0] + hw * cr + hh * nx, center[1] + hw * sr + hh * ny];
            let c3 = [center[0] - hw * cr + hh * nx, center[1] - hw * sr + hh * ny];
            out.push(make_line(common, c0, c2, z));
            out.push(make_line(common, c1, c3, z));
        }
    }

    if !label_text.trim().is_empty() {
        let th = if text_h_mm.is_finite() && text_h_mm > 0.1 {
            text_h_mm * s
        } else {
            3.0 * s
        };
        let lp = if label_off[0].hypot(label_off[1]) > 1.0e-3 {
            [
                center[0] + label_off[0],
                center[1] + label_off[1],
                center[2],
            ]
        } else {
            [center[0], center[1] + 0.5 * h + 0.8 * th, center[2]]
        };
        out.push(make_text(
            common,
            lp,
            th,
            upright_angle(rot),
            resolve_style_name(doc, h_text_style),
            label_text.trim().to_string(),
        ));
    }

    validate_aec_entities(&out)?;
    Ok(StandardDecodeOutcome::Handled(out))
}

/// 32. `StandardAecClassKind::HvacWaterEquipment` (polymorphic `imp 0..=9`)
pub fn parse_std_hvac_water_equipment(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let eb = StandardPipeEquipmentBase::read(r)?;
    let imp = eb.pipe_ent.sys.entity.imp_type_id;

    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let h_block_2d = r.read_h();
    let _h_block_3d = r.read_h();
    let _h_block_aux = r.read_h();
    let width = r.read_bd()?;
    let depth = r.read_bd()?;
    let _height = r.read_bd()?;
    let rot_rad = r.read_bd()?;
    let _equip_flags = r.read_sbl()?;
    for _ in 0..4 {
        let _ = r.read_t()?;
    }

    let n_ports_i = r.read_sbl()?;
    if n_ports_i < 0 || (n_ports_i as usize) > MAX_EQUIP_PORTS {
        return Err(AecError::InvalidCount(n_ports_i as usize));
    }
    let mut port_pts: Vec<([f64; 3], [f64; 3])> = Vec::with_capacity(n_ports_i as usize);
    for _ in 0..(n_ports_i as usize) {
        let pv = r.read_rc()?;
        if pv > 2 {
            return Err(AecError::UnsupportedVersion(u16::from(pv)));
        }
        let _s1 = r.read_t()?;
        let _s2 = r.read_t()?;
        let pt = r.read_3bd()?;
        let dir = r.read_3bd()?;
        let _d0 = r.read_bd()?;
        let _i1 = r.read_sbl()?;
        let _i2 = r.read_sbl()?;
        let _d1 = r.read_bd()?;
        let _d2 = r.read_bd()?;
        let n_kv_i = r.read_sbl()?;
        if n_kv_i < 0 || (n_kv_i as usize) > MAX_PORT_KVS {
            return Err(AecError::InvalidCount(n_kv_i as usize));
        }
        for _ in 0..(n_kv_i as usize) {
            let _k = r.read_t()?;
            let _val = r.read_t()?;
        }
        let _s3 = r.read_t()?;
        if pv > 1 {
            let _ = r.read_bd()?;
        }
        port_pts.push((pt, dir));
    }
    if v > 0 {
        let _ = r.read_bd()?;
    }

    // Polymorphic subtype tails for `imp_type_id ∈ 0..=9`.
    match imp {
        0 => {
            let sv = r.read_rc()?;
            if sv > 1 {
                return Err(AecError::UnsupportedVersion(u16::from(sv)));
            }
            let _ = r.read_sbl()?;
            if sv > 0 {
                let _ = r.read_bd()?;
                let _ = r.read_sbl()?;
            }
        }
        1 | 5 | 8 | 9 => {
            let sv = r.read_rc()?;
            if sv > 0 {
                return Err(AecError::UnsupportedVersion(u16::from(sv)));
            }
        }
        2..=4 => {
            let sv = r.read_rc()?;
            if sv > 0 {
                return Err(AecError::UnsupportedVersion(u16::from(sv)));
            }
            let _ = r.read_sbl()?;
        }
        6 => {
            let sv = r.read_rc()?;
            if sv > 1 {
                return Err(AecError::UnsupportedVersion(u16::from(sv)));
            }
            let _ = r.read_3bd()?;
            let _ = r.read_3bd()?;
            let _ = r.read_bd()?;
            let _ = r.read_3bd()?;
            for _ in 0..4 {
                let _ = r.read_b()?;
            }
            let _ = r.read_h();
            let _ = r.read_h();
            let _ = r.read_t()?;
            let _ = r.read_t()?;
            let _ = r.read_bd()?;
            let _ = r.read_bd()?;
            let _ = r.read_b()?;
            let _ = r.read_t()?;
            let _ = r.read_t()?;
            for _ in 0..6 {
                let _ = r.read_sbl()?;
            }
            let _ = r.read_bd()?;
            if sv > 0 {
                let _ = r.read_h();
                let _ = r.read_h();
                let _ = r.read_bd()?;
                let _ = r.read_bd()?;
            }
        }
        7 => {
            let sv = r.read_rc()?;
            if sv > 0 {
                return Err(AecError::UnsupportedVersion(u16::from(sv)));
            }
            let _ = r.read_3bd()?;
            let _ = r.read_sbl()?;
            let _ = r.read_b()?;
            let _ = r.read_h();
            let _ = r.read_bd()?;
            let _ = r.read_t()?;
            let _ = r.read_t()?;
            let _ = r.read_b()?;
            for _ in 0..3 {
                let _ = r.read_bd()?;
            }
            let _ = r.read_b()?;
            let _ = r.read_bd()?;
            let _ = r.read_bd()?;
        }
        _ => {}
    }

    let center = eb.center;
    validate_aec_pt3(center)?;
    validate_aec_dim(width)?;
    validate_aec_dim(depth)?;
    let w = resolve_mep_dim(width, 250.0);
    let d = resolve_mep_dim(depth, 200.0);
    let rot = if rot_rad.is_finite() { rot_rad } else { 0.0 };

    if let Some(bname) = resolve_drawable_block_by_handle(doc, h_block_2d) {
        let (sx, sy) = scale_from_block_bbox(doc, bname, w, d);
        let out = vec![make_insert(
            common,
            bname.to_string(),
            center,
            [sx, sy, 1.0],
            rot,
        )];
        validate_aec_entities(&out)?;
        return Ok(StandardDecodeOutcome::Handled(out));
    }

    // Parametric fallback: `width × depth` equipment frame + internal cross + port stubs.
    let (sr, cr) = rot.sin_cos();
    let nx = -sr;
    let ny = cr;
    let hw = 0.5 * w;
    let hd = 0.5 * d;
    let z = center[2];
    let mut out = vec![make_rect_polyline(
        common,
        [center[0], center[1]],
        cr,
        sr,
        hw,
        hd,
        z,
    )];
    let c0 = [center[0] - hw * cr - hd * nx, center[1] - hw * sr - hd * ny];
    let c1 = [center[0] + hw * cr - hd * nx, center[1] + hw * sr - hd * ny];
    let c2 = [center[0] + hw * cr + hd * nx, center[1] + hw * sr + hd * ny];
    let c3 = [center[0] - hw * cr + hd * nx, center[1] - hw * sr + hd * ny];
    out.push(make_line(common, c0, c2, z));
    out.push(make_line(common, c1, c3, z));

    for (pt, dir) in port_pts {
        if validate_aec_pt3(pt).is_ok() {
            let xy = dir[0].hypot(dir[1]);
            let stub = (0.15 * w.min(d)).clamp(40.0, 180.0);
            if xy > 1.0e-4 {
                let ux = dir[0] / xy;
                let uy = dir[1] / xy;
                out.push(make_line(
                    common,
                    [pt[0], pt[1]],
                    [pt[0] + ux * stub, pt[1] + uy * stub],
                    z,
                ));
            }
        }
    }

    validate_aec_entities(&out)?;
    Ok(StandardDecodeOutcome::Handled(out))
}

/// 33. `StandardAecClassKind::PlumbingEquipment`
pub fn parse_std_plumbing_equipment(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let eb = StandardPipeEquipmentBase::read(r)?;
    let s = eb.pipe_ent.sys.entity.scale;
    let v = r.read_rc()?;
    if v > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _equip_name = r.read_t()?;
    let scale_vec = r.read_3bd()?;
    let rot_rad = r.read_bd()?;
    let h_block = r.read_h();
    let _h_block_3d = r.read_h();
    let _b0 = r.read_b()?;
    let _rc0 = r.read_src()?;

    let n_ports_i = r.read_sbl()?;
    if n_ports_i < 0 || (n_ports_i as usize) > MAX_EQUIP_PORTS {
        return Err(AecError::InvalidCount(n_ports_i as usize));
    }
    let mut port_pts: Vec<([f64; 3], [f64; 3])> = Vec::with_capacity(n_ports_i as usize);
    for _ in 0..(n_ports_i as usize) {
        let _s1 = r.read_t()?;
        let _s2 = r.read_t()?;
        let _dn = r.read_bd()?;
        let pt = r.read_3bd()?;
        let _b1 = r.read_b()?;
        let dir = r.read_3bd()?;
        let _norm = r.read_3bd()?;
        let _d1 = r.read_bd()?;
        if v > 0 {
            let _ = r.read_3bd()?;
        }
        port_pts.push((pt, dir));
    }
    let use_raw_scale = if v > 1 { r.read_b()? } else { false };
    if v > 2 {
        for _ in 0..16 {
            let _ = r.read_bd()?;
        }
    }
    let scale_mode = if v > 3 { r.read_src()? } else { 0 };

    let center = eb.center;
    validate_aec_pt3(center)?;
    let rot = if rot_rad.is_finite() { rot_rad } else { 0.0 };
    let clean = |v: f64| {
        if v.is_finite() && v.abs() > 1.0e-4 {
            v
        } else {
            1.0
        }
    };

    if let Some(bname) = resolve_drawable_block_by_handle(doc, h_block) {
        let factor = if use_raw_scale || scale_mode != 0 {
            1.0
        } else {
            s / 100.0
        };
        let out = vec![make_insert(
            common,
            bname.to_string(),
            center,
            [
                clean(scale_vec[0]) * factor,
                clean(scale_vec[1]) * factor,
                clean(scale_vec[2]) * factor,
            ],
            rot,
        )];
        validate_aec_entities(&out)?;
        return Ok(StandardDecodeOutcome::Handled(out));
    }

    // Parametric fallback: equipment box + center circle + port stubs.
    let half = (2.5 * s).clamp(120.0, 500.0);
    let (sr, cr) = rot.sin_cos();
    let z = center[2];
    let mut out = vec![
        make_rect_polyline(common, [center[0], center[1]], cr, sr, half, half * 0.75, z),
        make_circle(common, center, half * 0.45),
    ];
    for (pt, dir) in port_pts {
        if validate_aec_pt3(pt).is_ok() {
            let xy = dir[0].hypot(dir[1]);
            if xy > 1.0e-4 {
                let ux = dir[0] / xy;
                let uy = dir[1] / xy;
                out.push(make_line(
                    common,
                    [pt[0], pt[1]],
                    [pt[0] + ux * 80.0, pt[1] + uy * 80.0],
                    z,
                ));
            }
        }
    }
    validate_aec_entities(&out)?;
    Ok(StandardDecodeOutcome::Handled(out))
}

/// 34. `StandardAecClassKind::PlumbingValve`
pub fn parse_std_plumbing_valve(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let nb = StandardPipeNodeBase::read(r)?;
    let s = nb.equip.pipe_ent.sys.entity.scale;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _valve_name = r.read_t()?;
    let _d1 = r.read_bd()?;
    let nominal_len = r.read_bd()?;
    let _d3 = r.read_bd()?;
    let size_factor = r.read_bd()?;
    let use_fixed_len = r.read_b()?;
    let rot_rad = r.read_bd()?;
    let _flip_mode = r.read_bs()?;
    let _has_bypass = r.read_b()?;
    let _span1 = r.read_bd()?;
    let _span2 = r.read_bd()?;
    let _ref_h = r.read_bd()?;
    let ref_w = r.read_bd()?;
    let h_block = r.read_h();
    let _h_block_aux = r.read_h();
    if v > 0 {
        let _axis_dir = r.read_3bd()?;
    }

    let center = nb.equip.center;
    validate_aec_pt3(center)?;
    let rot = if rot_rad.is_finite() { rot_rad } else { 0.0 };

    if let Some(bname) = resolve_drawable_block_by_handle(doc, h_block) {
        let sc = if use_fixed_len && ref_w.is_finite() && ref_w > 1.0e-3 && nominal_len > 1.0e-3 {
            (nominal_len / ref_w).clamp(MIN_MEP_BLOCK_SCALE, MAX_MEP_BLOCK_SCALE)
        } else {
            let sf = if size_factor.is_finite() && size_factor > 1.0e-3 {
                size_factor
            } else {
                1.0
            };
            ((s / 100.0) * sf).clamp(MIN_MEP_BLOCK_SCALE, MAX_MEP_BLOCK_SCALE)
        };
        let out = vec![make_insert(
            common,
            bname.to_string(),
            center,
            [sc, sc, sc],
            rot,
        )];
        validate_aec_entities(&out)?;
        return Ok(StandardDecodeOutcome::Handled(out));
    }

    // GB/T 50106 bowtie double-triangle valve symbol.
    let half_len = if use_fixed_len && nominal_len.is_finite() && nominal_len.abs() > 1.0 {
        0.5 * nominal_len.abs()
    } else {
        (1.8 * s).clamp(80.0, 400.0)
    };
    let out = emit_bowtie_valve(common, center, rot, half_len, half_len * 0.6);
    validate_aec_entities(&out)?;
    Ok(StandardDecodeOutcome::Handled(out))
}

/// 35. `StandardAecClassKind::HvacAxialFan`
pub fn parse_std_hvac_axial_fan(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let nb = StandardPipeNodeBase::read(r)?;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let h_block = r.read_h();
    let _is_schematic = r.read_b()?;
    let _h_block_3d = r.read_h();
    let _model_name = r.read_t()?;
    let _sys_name = r.read_t()?;
    let _kind_name = r.read_t()?;
    let width = r.read_bd()?;
    let length = r.read_bd()?;
    let _elev_val = r.read_bd()?;
    let flow_dir = r.read_3bd()?;
    let _has_in_flex = r.read_b()?;
    let _has_out_flex = r.read_b()?;
    let _flex_flag = r.read_sbl()?;
    let _d1 = r.read_bd()?;
    let _d2 = r.read_bd()?;
    let _b_mid = r.read_b()?;
    let _in_flex_len = r.read_bd()?;
    let _out_flex_len = r.read_bd()?;
    let _i1 = r.read_sbl()?;
    let _i2 = r.read_sbl()?;
    for _ in 0..4 {
        let _ = r.read_bd()?;
    }
    let _p1 = r.read_3bd()?;
    let _p2 = r.read_3bd()?;
    let _d3 = r.read_bd()?;
    let _d4 = r.read_bd()?;
    let _b_tail = r.read_b()?;
    if v > 0 {
        let _h_aux = r.read_h();
        let _ = r.read_bd()?;
        let _ = r.read_sbl()?;
    }

    let center = nb.equip.center;
    validate_aec_pt3(center)?;
    validate_aec_dim(width)?;
    validate_aec_dim(length)?;
    let w = resolve_mep_dim(width, 200.0);
    let len = resolve_mep_dim(length, 250.0);
    let rot = if flow_dir[0].is_finite()
        && flow_dir[1].is_finite()
        && flow_dir[0].hypot(flow_dir[1]) > 1.0e-6
    {
        flow_dir[1].atan2(flow_dir[0])
    } else {
        0.0
    };

    if let Some(bname) = resolve_drawable_block_by_handle(doc, h_block) {
        let (sx, sy) = match block_2d_bbox_span(doc, bname) {
            Some((bw, bh)) if (800.0..=1200.0).contains(&bw) && (800.0..=1200.0).contains(&bh) => (
                (len / 1000.0).clamp(MIN_MEP_BLOCK_SCALE, MAX_MEP_BLOCK_SCALE),
                (w / 1000.0).clamp(MIN_MEP_BLOCK_SCALE, MAX_MEP_BLOCK_SCALE),
            ),
            _ => (1.0, 1.0),
        };
        let out = vec![make_insert(
            common,
            bname.to_string(),
            center,
            [sx, sy, 1.0],
            rot,
        )];
        validate_aec_entities(&out)?;
        return Ok(StandardDecodeOutcome::Handled(out));
    }

    // Parametric fallback: fan casing + impeller circle + flow chevron.
    let (sr, cr) = rot.sin_cos();
    let nx = -sr;
    let ny = cr;
    let hl = 0.5 * len;
    let hw = 0.5 * w;
    let z = center[2];
    let rad = (0.42 * w.min(len)).max(1.0);

    let tip = [center[0] + cr * (0.7 * rad), center[1] + sr * (0.7 * rad)];
    let wing_base = [center[0] - cr * (0.35 * rad), center[1] - sr * (0.35 * rad)];
    let wing_l = [
        wing_base[0] + nx * (0.45 * rad),
        wing_base[1] + ny * (0.45 * rad),
    ];
    let wing_r = [
        wing_base[0] - nx * (0.45 * rad),
        wing_base[1] - ny * (0.45 * rad),
    ];

    let out = vec![
        make_rect_polyline(common, [center[0], center[1]], cr, sr, hl, hw, z),
        make_circle(common, center, rad),
        make_line(common, wing_l, tip, z),
        make_line(common, wing_r, tip, z),
    ];
    validate_aec_entities(&out)?;
    Ok(StandardDecodeOutcome::Handled(out))
}
