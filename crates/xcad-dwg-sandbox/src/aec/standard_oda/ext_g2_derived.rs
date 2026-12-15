//! G2 Shared-Kernel Derived standard non-obfuscated ODA decoders (8 Arch + 4 MEP = 12 classes):
//! - Arch: `CircleWall`, `PolyWall`, `SectWall`, `SectSlab`, `SectBeam`, `ArcStair`, `CurveStair`,
//!   `LockedInsert`.
//! - MEP: `MepPipeFlange`, `HvacFlange`, `PlumbingPipeFlange`, `HvacValve`.

#![forbid(unsafe_code)]

use crate::aec::arch::{
    subtract_intervals, validate_aec_dim, validate_aec_entities, validate_aec_pt3,
};
use crate::aec::bitstream::AecError;
use crate::aec::standard_oda::base::{
    StandardDecodeOutcome, StandardEntityBase, StandardOdaReader, StandardPipeFlangeBase,
    StandardPipeNodeBase, StandardStairBase, StandardWallBase,
};
use crate::aec::standard_oda::core_arch::{
    parse_std_column, parse_std_wall, StandardArchParsed, StandardOpeningCutout,
    StandardWallDescriptor,
};
use crate::aec::standard_oda::ext_g1_mep::{
    emit_bowtie_valve, make_insert, resolve_drawable_block_by_handle,
};
use crate::ir::{CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadPolylineVertex};
use std::f64::consts::{PI, TAU};

const MAX_STAIR_STEPS: usize = 256;

/// Decoded full circular wall retained for per-container polar `Opening` cutout subtraction.
#[derive(Clone, Debug)]
pub struct StandardCircleWallDescriptor {
    pub handle: u64,
    pub common: CadEntityCommon,
    pub center: [f64; 3],
    pub radius: f64,
    pub left_w: f64,
    pub right_w: f64,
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

/// 36. `StandardAecClassKind::CircleWall`
pub fn parse_std_circle_wall(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardArchParsed, AecError> {
    let wb = StandardWallBase::read(r)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let center = r.read_3bd()?;
    let radius = r.read_bd()?;
    validate_aec_pt3(center)?;
    validate_aec_dim(radius)?;
    validate_aec_dim(wb.left_w)?;
    validate_aec_dim(wb.right_w)?;
    let rad = radius.abs();
    if rad <= 1.0e-3 {
        return Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ));
    }
    Ok(StandardArchParsed::CircleWall(Box::new(
        StandardCircleWallDescriptor {
            handle: common.handle,
            common: common.clone(),
            center,
            radius: rad,
            left_w: wb.left_w.abs().max(1.0),
            right_w: wb.right_w.abs().max(1.0),
        },
    )))
}

/// Materializes a [`StandardCircleWallDescriptor`] subtracting polar `Opening` cutouts along
/// `[0, TAU)` and emitting radial jamb caps on every surviving arc span.
#[must_use]
pub fn emit_std_circle_wall_geometry(
    cw: &StandardCircleWallDescriptor,
    cutouts: &[&StandardOpeningCutout],
) -> Vec<CadEntity> {
    let r_outer = cw.radius + cw.left_w;
    let r_inner = (cw.radius - cw.right_w).max(1.0e-3);
    let max_perp = cw.left_w.max(cw.right_w) + 250.0;
    let z = cw.center[2];

    let mut ang_holes: Vec<(f64, f64)> = Vec::new();
    for op in cutouts {
        if op.width <= 1.0e-3 || cw.radius <= 1.0e-3 {
            continue;
        }
        let matches_host = cw.handle != 0 && op.host_wall_id != 0 && op.host_wall_id == cw.handle;
        if !matches_host && op.host_wall_id != 0 && cw.handle != 0 {
            continue;
        }
        let ox = op.center_pt[0] - cw.center[0];
        let oy = op.center_pt[1] - cw.center[1];
        let rad_dist = ox.hypot(oy);
        if (rad_dist - cw.radius).abs() > max_perp {
            continue;
        }
        let ang = oy.atan2(ox).rem_euclid(TAU);
        let half_ang = (0.5 * op.width / cw.radius).min(PI - 1.0e-4);
        let a0 = ang - half_ang;
        let a1 = ang + half_ang;
        if a0 < 0.0 {
            ang_holes.push((0.0, a1.min(TAU)));
            ang_holes.push(((a0 + TAU).max(0.0), TAU));
        } else if a1 > TAU {
            ang_holes.push((a0.max(0.0), TAU));
            ang_holes.push((0.0, (a1 - TAU).min(TAU)));
        } else {
            ang_holes.push((a0, a1));
        }
    }

    if ang_holes.is_empty() {
        return vec![
            make_circle(&cw.common, cw.center, r_outer),
            make_circle(&cw.common, cw.center, r_inner),
        ];
    }

    let mut spans = subtract_intervals(0.0, TAU, &ang_holes);
    // Merge wraparound spans straddling angle 0 / TAU so no artificial radial seam jambs are
    // emitted across the unbroken +X wall when no opening covers 0 rad.
    if spans.len() >= 2 && spans[0].0 <= 1.0e-5 && spans.last().is_some_and(|s| s.1 >= TAU - 1.0e-5)
    {
        let first = spans.remove(0);
        if let Some(last) = spans.last_mut() {
            last.1 = first.1 + TAU;
        }
    }
    let mut out = Vec::new();
    for (sa, ea) in spans {
        if ea - sa <= 1.0e-5 {
            continue;
        }
        out.push(make_arc(&cw.common, cw.center, r_outer, sa, ea));
        out.push(make_arc(&cw.common, cw.center, r_inner, sa, ea));
        for ang in [sa, ea] {
            let (s, c) = ang.sin_cos();
            out.push(make_line(
                &cw.common,
                [cw.center[0] + c * r_inner, cw.center[1] + s * r_inner],
                [cw.center[0] + c * r_outer, cw.center[1] + s * r_outer],
                z,
            ));
        }
    }
    out
}

/// 37. `StandardAecClassKind::PolyWall`
pub fn parse_std_poly_wall(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardArchParsed, AecError> {
    let wb = StandardWallBase::read(r)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let curve = r.read_curve2d()?;
    if curve.pts.len() < 2 {
        return Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ));
    }

    validate_aec_dim(wb.left_w)?;
    validate_aec_dim(wb.right_w)?;
    let left_w = wb.left_w.abs().max(1.0);
    let right_w = wb.right_w.abs().max(1.0);
    let is_concrete = wb.wall_mat == 1
        || wb.col.mat_name1.to_ascii_uppercase().contains("CONCRETE")
        || wb.col.mat_name1.contains("混凝土");
    let seg_count = if curve.is_closed {
        curve.pts.len()
    } else {
        curve.pts.len() - 1
    };
    let mut segs = Vec::with_capacity(seg_count);
    for i in 0..seg_count {
        let a = curve.pts[i];
        let b = curve.pts[(i + 1) % curve.pts.len()];
        validate_aec_pt3(a.pt)?;
        validate_aec_pt3(b.pt)?;
        if (b.pt[0] - a.pt[0]).hypot(b.pt[1] - a.pt[1]) <= 1.0e-6 {
            continue;
        }
        segs.push(StandardWallDescriptor {
            handle: common.handle,
            common: common.clone(),
            start_pt: a.pt,
            end_pt: b.pt,
            bulge: if a.bulge.is_finite() { a.bulge } else { 0.0 },
            left_w,
            right_w,
            wall_type: wb.wall_type,
            is_concrete,
        });
    }
    if segs.is_empty() {
        Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ))
    } else {
        Ok(StandardArchParsed::PolyWall(segs))
    }
}

/// 38 & 39. `StandardAecClassKind::SectWall` / `StandardAecClassKind::SectSlab`
pub fn parse_std_sect_wall_or_slab(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardArchParsed, AecError> {
    let wall = parse_std_wall(r, common)?;
    let s_ver = r.read_rc()?;
    if s_ver > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(s_ver)));
    }
    Ok(wall)
}

/// 40. `StandardAecClassKind::SectBeam`
pub fn parse_std_sect_beam(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardArchParsed, AecError> {
    let col = parse_std_column(r, common)?;
    let s_ver = r.read_rc()?;
    if s_ver > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(s_ver)));
    }
    Ok(col)
}

/// 41. `StandardAecClassKind::ArcStair`
pub fn parse_std_arc_stair(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardDecodeOutcome, AecError> {
    let sb = StandardStairBase::read(r)?;
    let a_ver = r.read_rc()?;
    if a_ver > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(a_ver)));
    }
    let center = r.read_3bd()?;
    let inner_r = r.read_bd()?;
    let outer_r = r.read_bd()?;
    let start_ang = r.read_bd()?;
    let sweep_ang = r.read_bd()?;

    validate_aec_pt3(center)?;
    validate_aec_dim(inner_r)?;
    validate_aec_dim(outer_r)?;
    let r_in = inner_r.abs().min(outer_r.abs()).max(10.0);
    let r_out = inner_r.abs().max(outer_r.abs()).max(r_in + 50.0);
    let sweep = if sweep_ang.is_finite() && sweep_ang.abs() > 1.0e-4 {
        sweep_ang.clamp(-TAU, TAU)
    } else {
        PI * 0.5
    };
    let s0 = if start_ang.is_finite() {
        start_ang
    } else {
        0.0
    };
    let (arc_s, arc_e) = if sweep >= 0.0 {
        (s0.rem_euclid(TAU), (s0 + sweep).rem_euclid(TAU))
    } else {
        ((s0 + sweep).rem_euclid(TAU), s0.rem_euclid(TAU))
    };
    let steps = usize::from(sb.step_count).clamp(2, MAX_STAIR_STEPS);
    let z = center[2];

    let mut out = vec![
        make_arc(common, center, r_in, arc_s, arc_e),
        make_arc(common, center, r_out, arc_s, arc_e),
    ];
    for i in 0..=steps {
        let ang = s0 + sweep * (i as f64 / steps as f64);
        let (sa, ca) = ang.sin_cos();
        out.push(make_line(
            common,
            [center[0] + ca * r_in, center[1] + sa * r_in],
            [center[0] + ca * r_out, center[1] + sa * r_out],
            z,
        ));
    }

    Ok(StandardDecodeOutcome::Handled(out))
}

fn sample_bulge_rail(p0: [f64; 2], p1: [f64; 2], bulge: f64, t: f64) -> [f64; 2] {
    if bulge.abs() <= 1.0e-6 {
        return [p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t];
    }
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy);
    if len <= 1.0e-6 {
        return p0;
    }
    let theta = 4.0 * bulge.atan();
    let sin_half = (0.5 * theta).sin();
    if sin_half.abs() <= 1.0e-6 {
        return [p0[0] + dx * t, p0[1] + dy * t];
    }
    let half_chord = 0.5 * len;
    let r_signed = half_chord / sin_half;
    let sagitta = bulge * half_chord;
    let mid = [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])];
    let nx = -dy / len;
    let ny = dx / len;
    let center = [
        mid[0] + nx * (r_signed - sagitta),
        mid[1] + ny * (r_signed - sagitta),
    ];
    let a0 = (p0[1] - center[1]).atan2(p0[0] - center[0]);
    let ang = a0 + theta * t;
    let r_abs = r_signed.abs();
    let (sa, ca) = ang.sin_cos();
    [center[0] + ca * r_abs, center[1] + sa * r_abs]
}

/// 42. `StandardAecClassKind::CurveStair`
pub fn parse_std_curve_stair(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardDecodeOutcome, AecError> {
    let sb = StandardStairBase::read(r)?;
    let c_ver = r.read_rc()?;
    if c_ver > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(c_ver)));
    }
    let pt1 = r.read_3bd()?;
    let pt2 = r.read_3bd()?;
    let bulge1 = r.read_bd()?;
    let pt3 = r.read_3bd()?;
    let pt4 = r.read_3bd()?;
    let bulge2 = r.read_bd()?;
    if c_ver > 0 {
        let _extra_param = r.read_bd()?;
    }

    validate_aec_pt3(pt1)?;
    validate_aec_pt3(pt2)?;
    validate_aec_pt3(pt3)?;
    validate_aec_pt3(pt4)?;
    let b1 = if bulge1.is_finite() { bulge1 } else { 0.0 };
    let b2 = if bulge2.is_finite() { bulge2 } else { 0.0 };
    let z = pt1[2];
    let steps = usize::from(sb.step_count).clamp(2, MAX_STAIR_STEPS);

    let make_rail = |a: [f64; 3], b: [f64; 3], bulge: f64| CadEntity {
        common: common.clone(),
        kind: CadEntityKind::LwPolyline {
            closed: false,
            plinegen: false,
            elevation: z,
            const_width: 0.0,
            vertices: vec![
                CadPolylineVertex {
                    x: a[0],
                    y: a[1],
                    bulge,
                },
                CadPolylineVertex {
                    x: b[0],
                    y: b[1],
                    bulge: 0.0,
                },
            ],
        },
    };

    let mut out = vec![make_rail(pt1, pt2, b1), make_rail(pt3, pt4, b2)];
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let a = sample_bulge_rail([pt1[0], pt1[1]], [pt2[0], pt2[1]], b1, t);
        let b = sample_bulge_rail([pt3[0], pt3[1]], [pt4[0], pt4[1]], b2, t);
        out.push(make_line(common, a, b, z));
    }

    Ok(StandardDecodeOutcome::Handled(out))
}

/// 43. `StandardAecClassKind::LockedInsert`
pub fn parse_std_locked_insert(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let _eb = StandardEntityBase::read(r, false)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _lock_mode = r.read_sbl()?;
    let block_name = r.read_t()?;
    let _lock_key = r.read_t()?;

    let trimmed = block_name.trim();
    if trimmed.is_empty() {
        return Ok(StandardDecodeOutcome::EmptyBySpec);
    }
    let matched = doc
        .blocks
        .iter()
        .find(|(k, blk)| {
            k.eq_ignore_ascii_case(trimmed)
                && blk
                    .entities
                    .iter()
                    .any(crate::aec::entity_is_drawable_block_content)
        })
        .map(|(k, _)| k.clone());
    let Some(resolved_name) = matched else {
        return Ok(StandardDecodeOutcome::EmptyBySpec);
    };

    let out = vec![make_insert(
        common,
        resolved_name,
        [0.0, 0.0, 0.0],
        [1.0, 1.0, 1.0],
        0.0,
    )];
    validate_aec_entities(&out)?;
    Ok(StandardDecodeOutcome::Handled(out))
}

fn emit_pipe_flange_geometry(
    common: &CadEntityCommon,
    fb: &StandardPipeFlangeBase,
    pipe_dn_hint: f64,
    thick_hint: f64,
) -> Result<StandardDecodeOutcome, AecError> {
    validate_aec_pt3(fb.pt)?;
    let w = if fb.flange_w.is_finite() && fb.flange_w.abs() > 1.0 {
        fb.flange_w.abs()
    } else if pipe_dn_hint.is_finite() && pipe_dn_hint.abs() > 1.0 {
        pipe_dn_hint.abs() + 40.0
    } else {
        160.0
    };
    let gap = if thick_hint.is_finite() && thick_hint.abs() > 1.0 {
        0.5 * thick_hint.abs()
    } else if fb.flange_h.is_finite() && fb.flange_h.abs() > 1.0 && fb.flange_h.abs() < 120.0 {
        0.5 * fb.flange_h.abs()
    } else {
        15.0
    };

    let d_len = (fb.dir[0] * fb.dir[0] + fb.dir[1] * fb.dir[1] + fb.dir[2] * fb.dir[2]).sqrt();
    let is_vertical = d_len > 1.0e-6 && (fb.dir[2] / d_len).abs() > 0.7;
    let z = fb.pt[2];

    if is_vertical {
        let r_outer = 0.5 * w;
        let r_inner = (r_outer - gap.max(10.0)).max(r_outer * 0.65);
        let out = vec![
            make_circle(common, fb.pt, r_inner),
            make_circle(common, fb.pt, r_outer),
        ];
        validate_aec_entities(&out)?;
        return Ok(StandardDecodeOutcome::Handled(out));
    }

    let xy = fb.dir[0].hypot(fb.dir[1]);
    let (ux, uy) = if xy > 1.0e-6 {
        (fb.dir[0] / xy, fb.dir[1] / xy)
    } else {
        (1.0, 0.0)
    };
    let nx = -uy;
    let ny = ux;
    let half_w = 0.5 * w;

    let out = vec![
        make_line(
            common,
            [
                fb.pt[0] - ux * gap - nx * half_w,
                fb.pt[1] - uy * gap - ny * half_w,
            ],
            [
                fb.pt[0] - ux * gap + nx * half_w,
                fb.pt[1] - uy * gap + ny * half_w,
            ],
            z,
        ),
        make_line(
            common,
            [
                fb.pt[0] + ux * gap - nx * half_w,
                fb.pt[1] + uy * gap - ny * half_w,
            ],
            [
                fb.pt[0] + ux * gap + nx * half_w,
                fb.pt[1] + uy * gap + ny * half_w,
            ],
            z,
        ),
    ];
    validate_aec_entities(&out)?;
    Ok(StandardDecodeOutcome::Handled(out))
}

/// 44. `StandardAecClassKind::MepPipeFlange`
pub fn parse_std_mep_pipe_flange(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardDecodeOutcome, AecError> {
    let fb = StandardPipeFlangeBase::read(r)?;
    emit_pipe_flange_geometry(common, &fb, 0.0, 0.0)
}

/// 45. `StandardAecClassKind::HvacFlange`
pub fn parse_std_hvac_flange(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardDecodeOutcome, AecError> {
    let fb = StandardPipeFlangeBase::read(r)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _flange_style = r.read_sbl()?;
    let pipe_dn = r.read_bd()?;
    let flange_thick = r.read_bd()?;
    let _spec_str = r.read_t()?;
    emit_pipe_flange_geometry(common, &fb, pipe_dn, flange_thick)
}

/// 46. `StandardAecClassKind::PlumbingPipeFlange`
pub fn parse_std_plumbing_pipe_flange(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardDecodeOutcome, AecError> {
    let fb = StandardPipeFlangeBase::read(r)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let pipe_dn = r.read_bd()?;
    let _flange_style = r.read_src()?;
    let _host_pipe_h = r.read_h();
    emit_pipe_flange_geometry(common, &fb, pipe_dn, 0.0)
}

/// 47. `StandardAecClassKind::HvacValve`
pub fn parse_std_hvac_valve(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let nb = StandardPipeNodeBase::read(r)?;
    let s = nb.equip.pipe_ent.sys.entity.scale;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let h_block = r.read_h();
    let _h_block_3d = r.read_h();
    let _h_block_aux = r.read_h();
    let valve_len = r.read_bd()?;
    let _valve_type = r.read_sbl()?;
    let _sys_name = r.read_t()?;
    let _spec_str = r.read_t()?;
    let size_scale = r.read_bd()?;
    let _b0 = r.read_b()?;
    let _d1 = r.read_bd()?;
    let _d2 = r.read_bd()?;
    let rot_rad = r.read_bd()?;
    if v > 0 {
        let _b1 = r.read_b()?;
    }

    let center = nb.equip.center;
    validate_aec_pt3(center)?;
    let rot = if rot_rad.is_finite() { rot_rad } else { 0.0 };

    if let Some(bname) = resolve_drawable_block_by_handle(doc, h_block) {
        let sf = if size_scale.is_finite() && size_scale > 1.0e-3 {
            size_scale
        } else {
            1.0
        };
        let sc = ((s / 100.0) * sf).clamp(0.01, 1000.0);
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

    let half_len = if valve_len.is_finite() && valve_len.abs() > 1.0 {
        0.5 * valve_len.abs()
    } else {
        (1.8 * s).clamp(80.0, 400.0)
    };
    let out = emit_bowtie_valve(common, center, rot, half_len, half_len * 0.6);
    validate_aec_entities(&out)?;
    Ok(StandardDecodeOutcome::Handled(out))
}
