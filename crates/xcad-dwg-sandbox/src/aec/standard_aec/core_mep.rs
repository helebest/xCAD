//! Core 7 standard non-obfuscated DWG MEP entity decoders and 2D parametric geometry
//! generators (`PlumbingFitting`, `PlumbingPipe`, `HvacDuct`, `HvacDuctFitting`,
//! `HvacDuctFlange`, `HvacPipeFitting`, `HvacLabel`).

#![forbid(unsafe_code)]

use crate::aec::arch::{validate_aec_dim, validate_aec_entities, validate_aec_pt3};
use crate::aec::bitstream::AecError;
use crate::aec::mep::{MepSegmentDescriptor, MepSystemKind};
use crate::aec::standard_aec::base::{
    StandardAecReader, StandardDecodeOutcome, StandardEntityBase, StandardPipeBase,
    StandardPipeNodeBase, StandardPipeSysBase, MAX_ID_ARRAY,
};
use crate::ir::{CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadPolylineVertex};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

const MAX_BRANCHES: usize = 64;
const MAX_LABEL_ITEMS: usize = 128;

/// Structured output for a single Core MEP standard AEC entity.
#[derive(Clone, Debug)]
pub enum StandardMepParsed {
    Outcome(StandardDecodeOutcome),
    Segment(Box<MepSegmentDescriptor>),
}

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

#[inline]
fn make_arc(
    common: &CadEntityCommon,
    center: [f64; 3],
    radius: f64,
    start_angle_rad: f64,
    end_angle_rad: f64,
) -> CadEntity {
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Arc {
            center,
            radius,
            start_angle_rad,
            end_angle_rad,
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

/// Shared `BranchDef` used by `HvacDuctFitting` and `HvacPipeFitting`.
#[derive(Clone, Debug)]
struct DuctBranchDef {
    _shape: u32,
    w: f64,
    h: f64,
    pt: [f64; 3],
    dir: [f64; 3],
    _norm: [f64; 3],
    arm_len: f64,
}

fn read_branch_def_list(r: &mut StandardAecReader<'_>) -> Result<Vec<DuctBranchDef>, AecError> {
    let n = r.read_bl()? as usize;
    if n > MAX_BRANCHES {
        return Err(AecError::InvalidCount(n));
    }
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let bv = r.read_rc()?;
        if bv > 1 {
            return Err(AecError::UnsupportedVersion(u16::from(bv)));
        }
        let shape = r.read_bl()?;
        let w = r.read_bd()?;
        let h = r.read_bd()?;
        let pt = r.read_3bd()?;
        let dir = r.read_3bd()?;
        let norm = r.read_3bd()?;
        let arm_len = if bv > 0 { r.read_bd()? } else { 0.0 };
        out.push(DuctBranchDef {
            _shape: shape,
            w,
            h,
            pt,
            dir,
            _norm: norm,
            arm_len,
        });
    }
    Ok(out)
}

/// 14. `StandardAecClassKind::PlumbingFitting`
pub fn parse_std_plumbing_fitting(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardMepParsed, AecError> {
    let nb = StandardPipeNodeBase::read(r)?;
    let imp = nb.equip.pipe_ent.sys.entity.imp_type_id;
    let from_tz = nb.equip.pipe_ent.sys.entity.props.contains_key("FROM_TZ");

    let v = r.read_rc()?;
    if v > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _d0 = r.read_bd()?;
    let _h0 = r.read_h();
    let style = r.read_src()?;
    let n_branches = r.read_bl()? as usize;
    if n_branches > MAX_BRANCHES {
        return Err(AecError::InvalidCount(n_branches));
    }

    struct PlumbBranch {
        dn: f64,
        od: f64,
        pt: [f64; 3],
        dir: [f64; 3],
    }
    let mut branches = Vec::with_capacity(n_branches);
    for _ in 0..n_branches {
        let dn = r.read_bd()?;
        let od = r.read_bd()?;
        let pt = r.read_3bd()?;
        let _b1 = r.read_b()?;
        let _b2 = r.read_b()?;
        let _d_b = r.read_bd()?;
        let dir = r.read_3bd()?;
        let _bl_b = r.read_bl()?;
        if v > 0 {
            let _ = r.read_bd()?;
        }
        if from_tz {
            let _ = r.read_bd()?;
            let _ = r.read_bd()?;
        }
        branches.push(PlumbBranch { dn, od, pt, dir });
    }
    let _sys_name = r.read_t()?;
    if v < 1 {
        let _ = r.read_bd()?;
    }
    let _h_tail = r.read_h();
    let _b_tail = r.read_b()?;
    if v > 1 {
        let _ = r.read_bd()?;
    }
    if v > 2 {
        let _ = r.read_bd()?;
    }
    if matches!(imp, 2 | 7) && r.data_bits_left() >= 4 {
        let snap = r.snapshot();
        if r.read_bd().is_ok() && r.read_bd().is_ok() {
            let _ = r.read_h();
        } else {
            r.restore(snap);
        }
    }

    let center = nb.equip.center;
    validate_aec_pt3(center)?;
    let z = center[2];
    let mut out = Vec::new();
    let is_reducer = matches!(imp, 1 | 6);

    for br in &branches {
        validate_aec_pt3(br.pt)?;
        let eff_od = if br.od.is_finite() && br.od > 1.0 {
            br.od
        } else if br.dn.is_finite() && br.dn > 1.0 {
            br.dn
        } else {
            50.0
        };
        let d_len = (br.dir[0] * br.dir[0] + br.dir[1] * br.dir[1] + br.dir[2] * br.dir[2]).sqrt();
        let dz_unit = if d_len > 1.0e-6 {
            (br.dir[2] / d_len).abs()
        } else {
            0.0
        };
        if dz_unit > 0.7 {
            let r_riser = (0.45 * eff_od).clamp(8.0, 45.0);
            out.push(make_circle(common, center, r_riser));
            continue;
        }

        let dx = br.pt[0] - center[0];
        let dy = br.pt[1] - center[1];
        let arm_len = dx.hypot(dy);
        let (ux, uy, tip) = if arm_len > 1.0e-4 {
            (dx / arm_len, dy / arm_len, [br.pt[0], br.pt[1]])
        } else {
            let xy = br.dir[0].hypot(br.dir[1]);
            if xy <= 1.0e-6 {
                continue;
            }
            let ux = br.dir[0] / xy;
            let uy = br.dir[1] / xy;
            let stub = (eff_od * 1.2).clamp(40.0, 150.0);
            (ux, uy, [center[0] + ux * stub, center[1] + uy * stub])
        };
        let nx = -uy;
        let ny = ux;

        if style == 1 {
            // Double-line walls (±od/2) + end cap.
            let hw = 0.5 * eff_od;
            let c_l = [center[0] + nx * hw, center[1] + ny * hw];
            let c_r = [center[0] - nx * hw, center[1] - ny * hw];
            let t_l = [tip[0] + nx * hw, tip[1] + ny * hw];
            let t_r = [tip[0] - nx * hw, tip[1] - ny * hw];
            out.push(make_line(common, c_l, t_l, z));
            out.push(make_line(common, c_r, t_r, z));
            out.push(make_line(common, t_l, t_r, z));
        } else {
            // Single-line arm center -> tip (+ reducer taper ticks).
            out.push(make_line(common, [center[0], center[1]], tip, z));
            if is_reducer {
                let tick_hw = (0.35 * eff_od).clamp(10.0, 45.0);
                out.push(make_line(
                    common,
                    [tip[0] - nx * tick_hw, tip[1] - ny * tick_hw],
                    [tip[0] + nx * tick_hw, tip[1] + ny * tick_hw],
                    z,
                ));
            }
        }
    }

    if out.is_empty() && !branches.is_empty() {
        out.push(make_circle(common, center, 25.0));
    }

    validate_aec_entities(&out)?;
    if out.is_empty() {
        Ok(StandardMepParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ))
    } else {
        Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
            out,
        )))
    }
}

/// 15. `StandardAecClassKind::PlumbingPipe`
pub fn parse_std_plumbing_pipe(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardMepParsed, AecError> {
    let pb = StandardPipeBase::read(r)?;
    let imp = pb.pipe_ent.sys.entity.imp_type_id;
    let s = pb.pipe_ent.sys.entity.scale;

    // WtPipeBase
    let v = r.read_rc()?;
    if v > 2 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _s1 = r.read_t()?;
    let _s2 = r.read_t()?;
    let dn = r.read_bd()?;
    let _bl1 = r.read_bl()?;
    let _d1 = r.read_bd()?;
    let _h1 = r.read_h();
    let line_mode = r.read_src()?;
    let _src1 = r.read_src()?;
    let _s3 = r.read_t()?;
    let _d2 = r.read_bd()?;
    let _h2 = r.read_h();
    let _b1 = r.read_b()?;
    if v > 0 {
        let _ = r.read_src()?;
    }
    if v > 1 {
        let _ = r.read_src()?;
    }

    match imp {
        0 => {
            // Horizontal pipe: supports both direct `3BD p1, 3BD p2, 3*BD, BL` and `RC sv (<=2)` prefix.
            let snap = r.snapshot();
            let direct_res = (|| -> Result<([f64; 3], [f64; 3]), AecError> {
                let p1 = r.read_3bd()?;
                let p2 = r.read_3bd()?;
                let _ = r.read_bd()?;
                let _ = r.read_bd()?;
                let _ = r.read_bd()?;
                let _ = r.read_bl()?;
                validate_aec_pt3(p1)?;
                validate_aec_pt3(p2)?;
                Ok((p1, p2))
            })();

            let (p1, p2) = match direct_res {
                Ok(pts) if r.data_bits_left() == 0 => pts,
                direct_other => {
                    let after_direct = r.snapshot();
                    r.restore(snap);
                    let sv_res = (|| -> Result<([f64; 3], [f64; 3]), AecError> {
                        let sv = r.read_rc()?;
                        if sv > 2 {
                            return Err(AecError::UnsupportedVersion(u16::from(sv)));
                        }
                        let p1 = r.read_3bd()?;
                        let p2 = r.read_3bd()?;
                        let _ = r.read_bd()?;
                        let _ = r.read_bd()?;
                        let _ = r.read_bd()?;
                        let _ = r.read_bl()?;
                        if sv > 0 {
                            let _ = r.read_3bd()?;
                        }
                        if sv > 1 {
                            let _ = r.read_3bd()?;
                        }
                        if sv > 2 {
                            let _ = r.read_b()?;
                            let _ = r.read_b()?;
                        }
                        validate_aec_pt3(p1)?;
                        validate_aec_pt3(p2)?;
                        Ok((p1, p2))
                    })();
                    match sv_res {
                        Ok(pts) => pts,
                        Err(sv_err) => {
                            if let Ok(pts) = direct_other {
                                r.restore(after_direct);
                                pts
                            } else {
                                return Err(sv_err);
                            }
                        }
                    }
                }
            };

            let width = if dn.is_finite() && dn.abs() > 1.0 {
                dn.abs()
            } else {
                100.0
            };
            let xy_dist = (p2[0] - p1[0]).hypot(p2[1] - p1[1]);
            if xy_dist < 1.0e-4 {
                let rad = (0.5 * width).clamp(25.0, 200.0);
                return Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
                    vec![make_circle(common, p1, rad)],
                )));
            }

            let is_double = line_mode != 0;
            Ok(StandardMepParsed::Segment(Box::new(MepSegmentDescriptor {
                handle: common.handle,
                common: common.clone(),
                system_kind: if is_double {
                    MepSystemKind::DoublePipe
                } else {
                    MepSystemKind::SinglePipe
                },
                start_pt: p1,
                end_pt: p2,
                mid_pt: None,
                width,
                is_double_line: is_double,
                show_centerline: is_double,
                show_rungs: false,
                rung_spacing: 0.0,
                edge_line_width: 0.0,
                label_top: String::new(),
                label_bottom: String::new(),
                unit_scale: s,
            })))
        }
        1 => {
            // Vertical riser circle.
            let pt = r.read_3bd()?;
            let _bl = r.read_bl()?;
            let radius_factor = r.read_bd()?;
            let _d1 = r.read_bd()?;
            let _d2 = r.read_bd()?;
            validate_aec_pt3(pt)?;
            let rad = if radius_factor.is_finite() && radius_factor > 0.05 {
                radius_factor * s
            } else {
                0.5 * dn.abs().max(50.0)
            };
            Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
                vec![make_circle(common, pt, rad.max(10.0))],
            )))
        }
        2 => {
            // 270-degree riser break arc.
            let pt = r.read_3bd()?;
            let radius_factor = r.read_bd()?;
            let _d1 = r.read_bd()?;
            let _d2 = r.read_bd()?;
            let _flags = r.read_src()?;
            validate_aec_pt3(pt)?;
            let rad = if radius_factor.is_finite() && radius_factor > 0.05 {
                radius_factor * s
            } else {
                0.5 * dn.abs().max(50.0)
            };
            Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
                vec![make_arc(common, pt, rad.max(10.0), 0.0, 1.5 * PI)],
            )))
        }
        _ => Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Unhandled)),
    }
}

/// 16. `StandardAecClassKind::HvacDuct`
pub fn parse_std_hvac_duct(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardMepParsed, AecError> {
    let pb = StandardPipeBase::read(r)?;
    let imp = pb.pipe_ent.sys.entity.imp_type_id;
    let s = pb.pipe_ent.sys.entity.scale;
    let normal = pb.pipe_ent.sys.normal;

    // DuctBase
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let shape = r.read_bl()?;
    let width = r.read_bd()?;
    let height = r.read_bd()?;
    let _b1 = r.read_b()?;
    let _b2 = r.read_b()?;
    let _b3 = r.read_b()?;
    let _sys_name = r.read_t()?;
    for _ in 0..5 {
        let _ = r.read_rc()?;
        let _ = r.read_h();
        let _ = r.read_bd()?;
        let _ = r.read_bd()?;
    }
    let _ids1 = r.read_id_array(MAX_ID_ARRAY)?;
    let _ids2 = r.read_id_array(MAX_ID_ARRAY)?;
    let _b4 = r.read_b()?;
    let _d4 = r.read_bd()?;
    if v > 0 {
        let _ = r.read_b()?;
        let _ = r.read_bd()?;
    }

    validate_aec_dim(width)?;
    validate_aec_dim(height)?;
    let w = width.abs().max(50.0);
    let h = height.abs().max(50.0);

    match imp {
        0 => {
            // Straight duct: probe direct `3BD p1, 3BD p2, BD rot, B` vs optional leading `RC sv`.
            let snap = r.snapshot();
            let direct_res = (|| -> Result<([f64; 3], [f64; 3]), AecError> {
                let p1 = r.read_3bd()?;
                let p2 = r.read_3bd()?;
                let _rot = r.read_bd()?;
                let _flag = r.read_b()?;
                validate_aec_pt3(p1)?;
                validate_aec_pt3(p2)?;
                Ok((p1, p2))
            })();

            let (p1, p2) = match direct_res {
                Ok(pts) if r.data_bits_left() == 0 => pts,
                direct_other => {
                    let after_direct = r.snapshot();
                    r.restore(snap);
                    let sv_res = (|| -> Result<([f64; 3], [f64; 3]), AecError> {
                        let sv = r.read_rc()?;
                        if sv > 2 {
                            return Err(AecError::UnsupportedVersion(u16::from(sv)));
                        }
                        let p1 = r.read_3bd()?;
                        let p2 = r.read_3bd()?;
                        let _rot = r.read_bd()?;
                        let _flag = r.read_b()?;
                        validate_aec_pt3(p1)?;
                        validate_aec_pt3(p2)?;
                        Ok((p1, p2))
                    })();
                    match sv_res {
                        Ok(pts) => pts,
                        Err(sv_err) => {
                            if let Ok(pts) = direct_other {
                                r.restore(after_direct);
                                pts
                            } else {
                                return Err(sv_err);
                            }
                        }
                    }
                }
            };

            Ok(StandardMepParsed::Segment(Box::new(MepSegmentDescriptor {
                handle: common.handle,
                common: common.clone(),
                system_kind: MepSystemKind::HvacDuct,
                start_pt: p1,
                end_pt: p2,
                mid_pt: None,
                width: w,
                is_double_line: true,
                show_centerline: true,
                show_rungs: false,
                rung_spacing: 0.0,
                edge_line_width: 0.0,
                label_top: String::new(),
                label_bottom: String::new(),
                unit_scale: s,
            })))
        }
        1 => {
            // Vertical shaft riser (GB/T 50114): rectangular cross-section `height × width`
            // oriented by `XY(normal)` + 2-segment diagonal riser symbol (or circle + crosshair).
            let pt = r.read_3bd()?;
            let _b_up = r.read_b()?;
            let _riser_h = r.read_bd()?;
            let _b_extra1 = r.read_b()?;
            let _b_extra2 = r.read_b()?;
            validate_aec_pt3(pt)?;

            let z = pt[2];
            let mut out = Vec::new();
            if shape == 1 {
                let rad = 0.5 * w;
                out.push(make_circle(common, pt, rad));
                out.push(make_line(
                    common,
                    [pt[0] - rad, pt[1]],
                    [pt[0] + rad, pt[1]],
                    z,
                ));
                out.push(make_line(
                    common,
                    [pt[0], pt[1] - rad],
                    [pt[0], pt[1] + rad],
                    z,
                ));
            } else {
                let xy_len = normal[0].hypot(normal[1]);
                let (ux, uy) = if xy_len > 1.0e-6 {
                    (normal[0] / xy_len, normal[1] / xy_len)
                } else {
                    (1.0, 0.0)
                };
                let nx = -uy;
                let ny = ux;
                let hl = 0.5 * h;
                let hw = 0.5 * w;
                out.push(make_rect_polyline(
                    common,
                    [pt[0], pt[1]],
                    ux,
                    uy,
                    hl,
                    hw,
                    z,
                ));
                // 2-segment diagonal riser symbol per GB/T 50114.
                let c0 = [pt[0] - ux * hl - nx * hw, pt[1] - uy * hl - ny * hw];
                let c1 = [pt[0] + ux * hl + nx * hw, pt[1] + uy * hl + ny * hw];
                let c2 = [pt[0] + ux * hl - nx * hw, pt[1] + uy * hl - ny * hw];
                out.push(make_line(common, c0, c1, z));
                out.push(make_line(common, c2, [pt[0], pt[1]], z));
            }
            Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
                out,
            )))
        }
        2..=4 => {
            // Multi-segment / flex connector polyline duct walls.
            let curve = r.read_curve2d()?;
            if curve.pts.len() < 2 {
                return Ok(StandardMepParsed::Outcome(
                    StandardDecodeOutcome::EmptyBySpec,
                ));
            }
            let hw = 0.5 * w;
            let mut out = Vec::new();
            for pair in curve.pts.windows(2) {
                let a = pair[0].pt;
                let b = pair[1].pt;
                validate_aec_pt3(a)?;
                validate_aec_pt3(b)?;
                let dx = b[0] - a[0];
                let dy = b[1] - a[1];
                let len = dx.hypot(dy);
                if len <= 1.0e-6 {
                    continue;
                }
                let nx = -dy / len;
                let ny = dx / len;
                let z = 0.5 * (a[2] + b[2]);
                out.push(make_line(
                    common,
                    [a[0] + nx * hw, a[1] + ny * hw],
                    [b[0] + nx * hw, b[1] + ny * hw],
                    z,
                ));
                out.push(make_line(
                    common,
                    [a[0] - nx * hw, a[1] - ny * hw],
                    [b[0] - nx * hw, b[1] - ny * hw],
                    z,
                ));
            }
            if out.is_empty() {
                Ok(StandardMepParsed::Outcome(
                    StandardDecodeOutcome::EmptyBySpec,
                ))
            } else {
                Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
                    out,
                )))
            }
        }
        _ => Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Unhandled)),
    }
}

/// 17. `StandardAecClassKind::HvacDuctFitting`
pub fn parse_std_hvac_duct_fitting(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardMepParsed, AecError> {
    let nb = StandardPipeNodeBase::read(r)?;
    let v = r.read_rc()?;
    if v > 2 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _s1 = r.read_t()?;
    let _s2 = r.read_t()?;
    let _b1 = r.read_b()?;
    let _b2 = r.read_b()?;
    for _ in 0..4 {
        let _ = r.read_rc()?;
        let _ = r.read_h();
        let _ = r.read_bd()?;
        let _ = r.read_bd()?;
    }
    let _d0 = r.read_bd()?;
    let branches = read_branch_def_list(r)?;
    let n_flange = usize::from(r.read_rc()?);
    for _ in 0..n_flange {
        let _ = r.read_h();
        let _ = r.read_rc()?;
    }
    let _b3 = r.read_b()?;
    let _d1 = r.read_bd()?;
    if v > 0 {
        let _ = r.read_b()?;
    }
    if v > 1 {
        let _ = r.read_b()?;
        let _ = r.read_bd()?;
    }

    let center = nb.equip.center;
    validate_aec_pt3(center)?;

    // Zero-size degenerate guard: never emit ghost primitives at the origin.
    let at_origin =
        center[0].abs() <= 1.0e-6 && center[1].abs() <= 1.0e-6 && center[2].abs() <= 1.0e-6;
    let all_zero_branches = branches
        .iter()
        .all(|b| b.w.abs() <= 1.0e-6 && b.h.abs() <= 1.0e-6 && b.arm_len.abs() <= 1.0e-6);
    if at_origin && all_zero_branches {
        return Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Unhandled));
    }

    let z = center[2];
    let mut out = Vec::new();
    let mut ports: Vec<([f64; 2], [f64; 2], f64, f64)> = Vec::with_capacity(branches.len());

    for br in &branches {
        validate_aec_pt3(br.pt)?;
        let xy = br.dir[0].hypot(br.dir[1]);
        if xy <= 1.0e-6 {
            continue;
        }
        let ux = br.dir[0] / xy;
        let uy = br.dir[1] / xy;
        let nx = -uy;
        let ny = ux;
        let arm = if br.arm_len.is_finite() && br.arm_len > 0.0 {
            br.arm_len
        } else {
            0.0
        };
        let end_pt = [br.pt[0] + ux * arm, br.pt[1] + uy * arm];
        let hw = 0.5 * br.w.abs().max(50.0);
        let left = [end_pt[0] + nx * hw, end_pt[1] + ny * hw];
        let right = [end_pt[0] - nx * hw, end_pt[1] - ny * hw];
        // Branch end face.
        out.push(make_line(common, left, right, z));
        let ang = (end_pt[1] - center[1]).atan2(end_pt[0] - center[0]);
        ports.push((left, right, ang, hw));
    }

    if ports.len() >= 2 {
        ports.sort_by(|a, b| a.2.total_cmp(&b.2));
        for i in 0..ports.len() {
            let cur = ports[i];
            let nxt = ports[(i + 1) % ports.len()];
            out.push(make_line(common, cur.0, nxt.1, z));
        }
    } else if ports.len() == 1 {
        let (l, r_pt, _, _) = ports[0];
        out.push(make_line(common, [center[0], center[1]], l, z));
        out.push(make_line(common, [center[0], center[1]], r_pt, z));
    }

    validate_aec_entities(&out)?;
    if out.is_empty() {
        Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Unhandled))
    } else {
        Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
            out,
        )))
    }
}

/// 18. `StandardAecClassKind::HvacDuctFlange`
pub fn parse_std_hvac_duct_flange(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardMepParsed, AecError> {
    let sys = StandardPipeSysBase::read(r)?;
    let _v1 = r.read_rc()?;
    let _v2 = r.read_rc()?;
    let pt = r.read_3bd()?;
    let dir = r.read_3bd()?;
    let _d1 = r.read_bd()?;
    let _d2 = r.read_bd()?;
    let _shape = r.read_src()?;
    let _rc3 = r.read_rc()?;
    let _bl1 = r.read_bl()?;
    let _b1 = r.read_b()?;
    let overhang = r.read_bd()?;
    let duct_w = r.read_bd()?;
    let duct_h = r.read_bd()?;
    let _spec = r.read_t()?;
    let _bl2 = r.read_bl()?;

    validate_aec_pt3(pt)?;
    validate_aec_dim(duct_w)?;
    validate_aec_dim(duct_h)?;
    let w = duct_w.abs().max(50.0);
    let h = duct_h.abs().max(50.0);
    let ov = if overhang.is_finite() && overhang > 0.0 {
        overhang
    } else {
        25.0
    };
    let z = pt[2];

    let d_len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
    let is_vertical = d_len > 1.0e-6 && (dir[2] / d_len).abs() > 0.7;

    let mut out = Vec::new();
    if is_vertical {
        let n_xy = sys.normal[0].hypot(sys.normal[1]);
        let (ux, uy) = if n_xy > 1.0e-6 {
            (sys.normal[0] / n_xy, sys.normal[1] / n_xy)
        } else {
            (1.0, 0.0)
        };
        out.push(make_rect_polyline(
            common,
            [pt[0], pt[1]],
            ux,
            uy,
            0.5 * w,
            0.5 * h,
            z,
        ));
        out.push(make_rect_polyline(
            common,
            [pt[0], pt[1]],
            ux,
            uy,
            0.5 * w + ov,
            0.5 * h + ov,
            z,
        ));
    } else {
        let xy = dir[0].hypot(dir[1]);
        let (ux, uy) = if xy > 1.0e-6 {
            (dir[0] / xy, dir[1] / xy)
        } else {
            (1.0, 0.0)
        };
        let nx = -uy;
        let ny = ux;
        let half = 0.5 * w + ov;
        out.push(make_line(
            common,
            [pt[0] - nx * half, pt[1] - ny * half],
            [pt[0] + nx * half, pt[1] + ny * half],
            z,
        ));
    }

    Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
        out,
    )))
}

/// 19. `StandardAecClassKind::HvacPipeFitting` (including `imp == 8` VRF refrigerant branch triangle)
pub fn parse_std_hvac_pipe_fitting(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardMepParsed, AecError> {
    let nb = StandardPipeNodeBase::read(r)?;
    let imp = nb.equip.pipe_ent.sys.entity.imp_type_id;

    let _v0 = r.read_rc()?;
    let _s0 = r.read_t()?;
    let _b0 = r.read_b()?;
    let _b1 = r.read_b()?;
    let _d0 = r.read_bd()?;
    let _s1 = r.read_t()?;
    let _b2 = r.read_b()?;
    let _d1 = r.read_bd()?;
    for _ in 0..4 {
        let _ = r.read_rc()?;
        let _ = r.read_h();
        let _ = r.read_bd()?;
        let _ = r.read_bd()?;
    }
    let branches = read_branch_def_list(r)?;
    let _bl_tail = r.read_bl()?;

    let center = nb.equip.center;
    validate_aec_pt3(center)?;
    let z = center[2];

    if imp == 8 {
        // VRF refrigerant branch joint: equilateral triangle + 2 parallel outlet stubs.
        let v = r.read_rc()?;
        if v > 1 {
            return Err(AecError::UnsupportedVersion(u16::from(v)));
        }
        let b_flip = r.read_b()?;
        let tri_height = r.read_bd()?;
        let stub_len = r.read_bd()?;
        let _bl1 = r.read_bl()?;
        let _b3 = r.read_b()?;
        let _bl2 = r.read_bl()?;
        let _d2 = r.read_bd()?;
        if v > 0 {
            let _ = r.read_bl()?;
        }

        validate_aec_dim(tri_height)?;
        validate_aec_dim(stub_len)?;
        let h = if tri_height.is_finite() && tri_height > 1.0 {
            tri_height
        } else {
            150.0
        };
        let stub = if stub_len.is_finite() && stub_len > 1.0 {
            stub_len
        } else {
            80.0
        };

        let raw_dir = branches.first().map_or([1.0, 0.0, 0.0], |b| b.dir);
        let xy = raw_dir[0].hypot(raw_dir[1]);
        let sign = if b_flip { -1.0 } else { 1.0 };
        let (ux, uy) = if xy > 1.0e-6 {
            (sign * raw_dir[0] / xy, sign * raw_dir[1] / xy)
        } else {
            (sign, 0.0)
        };
        let nx = -uy;
        let ny = ux;

        // Equilateral triangle of height `h` and base `(2 / sqrt(3)) * h`.
        let half_base = h / 3.0_f64.sqrt();
        let apex = [center[0], center[1]];
        let base_mid = [apex[0] + ux * h, apex[1] + uy * h];
        let base_l = [base_mid[0] + nx * half_base, base_mid[1] + ny * half_base];
        let base_r = [base_mid[0] - nx * half_base, base_mid[1] - ny * half_base];

        let out_l_start = [
            base_mid[0] + nx * (0.5 * half_base),
            base_mid[1] + ny * (0.5 * half_base),
        ];
        let out_r_start = [
            base_mid[0] - nx * (0.5 * half_base),
            base_mid[1] - ny * (0.5 * half_base),
        ];
        let out_l_end = [out_l_start[0] + ux * stub, out_l_start[1] + uy * stub];
        let out_r_end = [out_r_start[0] + ux * stub, out_r_start[1] + uy * stub];

        let tri_poly = CadEntity {
            common: common.clone(),
            kind: CadEntityKind::LwPolyline {
                closed: true,
                plinegen: false,
                elevation: z,
                const_width: 0.0,
                vertices: vec![
                    CadPolylineVertex {
                        x: apex[0],
                        y: apex[1],
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: base_l[0],
                        y: base_l[1],
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: base_r[0],
                        y: base_r[1],
                        bulge: 0.0,
                    },
                ],
            },
        };
        let out = vec![
            tri_poly,
            make_line(common, out_l_start, out_l_end, z),
            make_line(common, out_r_start, out_r_end, z),
        ];
        return Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
            out,
        )));
    }

    // Generic HVAC pipe fitting arms.
    let mut out = Vec::new();
    for br in &branches {
        validate_aec_pt3(br.pt)?;
        let dx = br.pt[0] - center[0];
        let dy = br.pt[1] - center[1];
        if dx.hypot(dy) > 1.0e-4 {
            out.push(make_line(
                common,
                [center[0], center[1]],
                [br.pt[0], br.pt[1]],
                z,
            ));
        }
    }
    if out.is_empty() && !branches.is_empty() {
        out.push(make_circle(common, center, 25.0));
    }
    if out.is_empty() {
        Ok(StandardMepParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ))
    } else {
        Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
            out,
        )))
    }
}

/// 20. `StandardAecClassKind::HvacLabel` (`imp == 0` duct label, `imp == 100` equip label)
pub fn parse_std_hvac_label(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardMepParsed, AecError> {
    let eb = StandardEntityBase::read(r, true)?;
    let imp = eb.imp_type_id;
    let s = eb.scale;

    let v = r.read_rc()?;
    if v > 2 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let n_items = r.read_bl()? as usize;
    if n_items > MAX_LABEL_ITEMS {
        return Err(AecError::InvalidCount(n_items));
    }
    let mut item_texts: Vec<String> = Vec::with_capacity(n_items.min(16));
    for _ in 0..n_items {
        let _rc = r.read_rc()?;
        let t1 = r.read_t()?;
        let t2 = r.read_t()?;
        let t3 = r.read_t()?;
        let t4 = r.read_t()?;
        let _bl1 = r.read_bl()?;
        let _bl2 = r.read_bl()?;
        let _b = r.read_b()?;
        let t5 = r.read_t()?;
        let mut parts = Vec::new();
        for part in [t1, t2, t3, t4, t5] {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
        if !parts.is_empty() {
            item_texts.push(parts.join(" "));
        }
    }

    let _bl_mid = r.read_bl()?;
    let text_h_mm = r.read_bd()?;
    // style_block: H, 4*BD, 3*H, BD width_factor, B
    let style_id = r.read_h();
    for _ in 0..4 {
        let _ = r.read_bd()?;
    }
    for _ in 0..3 {
        let _ = r.read_h();
    }
    let width_factor = r.read_bd()?;
    let _b_style = r.read_b()?;
    let _host_id = r.read_h();
    if v > 0 {
        let _ = r.read_bd()?;
    }
    if v > 1 {
        let _ = r.read_b()?;
        let _ = r.read_b()?;
    }

    let (text_pos, attach_pt, elbow_pt, rot_rad) = if imp == 0 {
        let tp = r.read_3bd()?;
        let ap = r.read_3bd()?;
        let ep = r.read_3bd()?;
        let rot = r.read_bd()?;
        let _ = r.read_bl()?;
        let _ = r.read_bl()?;
        let _ = r.read_bl()?;
        let _ = r.read_bd()?;
        let _ = r.read_b()?;
        (tp, Some(ap), Some(ep), rot)
    } else if r.data_bits_left() >= 6 {
        let tp = r.read_3bd()?;
        let ap = if r.data_bits_left() >= 6 {
            r.read_3bd().ok()
        } else {
            None
        };
        let ep = if r.data_bits_left() >= 6 {
            r.read_3bd().ok()
        } else {
            None
        };
        (tp, ap, ep, 0.0)
    } else {
        return Ok(StandardMepParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ));
    };

    validate_aec_pt3(text_pos)?;
    let joined = item_texts.join(" ");
    let mut out = Vec::new();
    let z = text_pos[2];

    if let (Some(ap), Some(ep)) = (attach_pt, elbow_pt) {
        validate_aec_pt3(ap)?;
        validate_aec_pt3(ep)?;
        if (ep[0] - ap[0]).hypot(ep[1] - ap[1]) > 1.0e-4 {
            out.push(make_line(common, [ap[0], ap[1]], [ep[0], ep[1]], z));
        }
        if (text_pos[0] - ep[0]).hypot(text_pos[1] - ep[1]) > 1.0e-4 {
            out.push(make_line(
                common,
                [ep[0], ep[1]],
                [text_pos[0], text_pos[1]],
                z,
            ));
        }
    }

    if !joined.trim().is_empty() {
        let h = if text_h_mm.is_finite() && text_h_mm > 0.1 {
            0.85 * text_h_mm * s
        } else {
            2.5 * s
        };
        let wf = if width_factor.is_finite() && width_factor > 0.1 {
            width_factor
        } else {
            0.7
        };
        out.push(CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Text {
                ins_pt: text_pos,
                align_pt: [text_pos[0], text_pos[1]],
                height: h.max(1.0e-3),
                rotation_rad: upright_angle(if rot_rad.is_finite() { rot_rad } else { 0.0 }),
                width_factor: wf,
                oblique_rad: 0.0,
                horiz_align: 0,
                vert_align: 0,
                style: resolve_style_name(doc, style_id),
                raw_text: joined,
            },
        });
    }

    if out.is_empty() {
        Ok(StandardMepParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ))
    } else {
        Ok(StandardMepParsed::Outcome(StandardDecodeOutcome::Handled(
            out,
        )))
    }
}
