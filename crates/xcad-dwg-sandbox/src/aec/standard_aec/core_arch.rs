//! Core 13 standard non-obfuscated DWG architectural entity decoders and 2D parametric
//! geometry generators (`Arrow`, `Wall`, `Opening`, `Column`, `AxisLabel`, `SymbElevation`,
//! `Text`, `MText`, `MultiLeader`, `Dimension`, `Sheet`, `Space`, `DrawingName`).

#![forbid(unsafe_code)]

use crate::aec::arch::{
    subtract_intervals, validate_aec_dim, validate_aec_entities, validate_aec_pt3,
};
use crate::aec::bitstream::AecError;
use crate::aec::standard_aec::base::{
    StandardAecReader, StandardColumnBase, StandardCurve2d, StandardDecodeOutcome,
    StandardEntityBase, StandardOpeningBase, StandardSymbBase, StandardWallBase, MAX_ID_ARRAY,
};
use crate::aec::standard_aec::ext_g2_derived::StandardCircleWallDescriptor;
use crate::ir::{
    CadColor, CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchLoop,
    CadMTextLineSpacing, CadPolylineVertex,
};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

const MAX_SHEET_COLS: usize = 256;
const MAX_SHEET_ROWS: usize = 2_048;
const MAX_SHEET_CELLS: usize = 32_768;
const MAX_SHEET_MERGES: usize = 4_096;
const MAX_COL_HOLES: usize = 256;
const MAX_SPACE_EXTRA_LOOPS: usize = 256;
const MAX_AXIS_ITEMS: usize = 512;
const MAX_LEADER_TIPS: usize = 128;
const MAX_DIM_SPANS: usize = 2_048;

/// 1D opening cutout descriptor registered by `StandardAecClassKind::Opening` so hosted walls
/// clip door/window spans cleanly in both parametric and hybrid proxy modes.
#[derive(Clone, Debug)]
pub struct StandardOpeningCutout {
    pub host_wall_id: u64,
    pub center_pt: [f64; 3],
    pub width: f64,
    pub angle: f64,
    pub wall_w: f64,
}

/// Decoded architectural wall retained for per-container 1D opening cutout subtraction.
#[derive(Clone, Debug)]
pub struct StandardWallDescriptor {
    pub handle: u64,
    pub common: CadEntityCommon,
    pub start_pt: [f64; 3],
    pub end_pt: [f64; 3],
    pub bulge: f64,
    pub left_w: f64,
    pub right_w: f64,
    pub wall_type: u32,
    pub is_concrete: bool,
}

/// Structured output for a single Core/Derived Arch standard AEC entity.
#[derive(Clone, Debug)]
pub enum StandardArchParsed {
    Outcome(StandardDecodeOutcome),
    Wall(Box<StandardWallDescriptor>),
    CircleWall(Box<StandardCircleWallDescriptor>),
    PolyWall(Vec<StandardWallDescriptor>),
    Opening {
        entities: Vec<CadEntity>,
        cutout: StandardOpeningCutout,
    },
    MText {
        entities: Vec<CadEntity>,
        line_spacing: Option<CadMTextLineSpacing>,
    },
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

#[allow(clippy::too_many_arguments)]
fn make_text(
    common: &CadEntityCommon,
    pos: [f64; 3],
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    horiz_align: u16,
    vert_align: u16,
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
            width_factor: if width_factor.is_finite() && width_factor > 1.0e-3 {
                width_factor
            } else {
                0.7
            },
            oblique_rad: if oblique_rad.is_finite() {
                oblique_rad
            } else {
                0.0
            },
            horiz_align,
            vert_align,
            style,
            raw_text,
        },
    }
}

fn curve2d_to_lwpolyline(
    common: &CadEntityCommon,
    curve: &StandardCurve2d,
    const_width: f64,
) -> Option<CadEntity> {
    if curve.pts.len() < 2 {
        return None;
    }
    let z = curve.pts[0].pt[2];
    let vertices: Vec<CadPolylineVertex> = curve
        .pts
        .iter()
        .map(|v| CadPolylineVertex {
            x: v.pt[0],
            y: v.pt[1],
            bulge: v.bulge,
        })
        .collect();
    Some(CadEntity {
        common: common.clone(),
        kind: CadEntityKind::LwPolyline {
            closed: curve.is_closed,
            plinegen: false,
            elevation: z,
            const_width,
            vertices,
        },
    })
}

fn curve2d_to_hatch_loop(curve: &StandardCurve2d) -> Option<CadHatchLoop> {
    if curve.pts.len() < 3 {
        return None;
    }
    let vertices: Vec<CadPolylineVertex> = curve
        .pts
        .iter()
        .map(|v| CadPolylineVertex {
            x: v.pt[0],
            y: v.pt[1],
            bulge: v.bulge,
        })
        .collect();
    Some(CadHatchLoop {
        closed: true,
        vertices,
    })
}

fn shoelace_area_2d(curve: &StandardCurve2d) -> f64 {
    let n = curve.pts.len();
    if n < 3 {
        return 0.0;
    }
    // Center-shift coordinates to preserve double precision on large WCS coordinates.
    let ox = curve.pts[0].pt[0];
    let oy = curve.pts[0].pt[1];
    let mut sum = 0.0;
    for i in 0..n {
        let a = curve.pts[i].pt;
        let b = curve.pts[(i + 1) % n].pt;
        let ax = a[0] - ox;
        let ay = a[1] - oy;
        let bx = b[0] - ox;
        let by = b[1] - oy;
        sum += ax * by - bx * ay;
    }
    0.5 * sum.abs()
}

fn upright_angle(mut ang: f64) -> f64 {
    ang = ang.rem_euclid(TAU);
    if ang > FRAC_PI_2 + 1.0e-4 && ang <= 3.0 * FRAC_PI_2 + 1.0e-4 {
        ang = (ang + PI).rem_euclid(TAU);
    }
    ang
}

fn is_concrete_material(name: &str) -> bool {
    let u = name.to_ascii_uppercase();
    u.contains("CONCRETE") || u.contains("RC") || name.contains("混凝土") || name.contains("砼")
}

/// Converts `^U...^U` superscript and `^D...^D` subscript markers into readable CAD text
/// (matching xCAD's text code conventions without leaking raw control pairs).
fn normalize_arch_script_text(raw: &str) -> String {
    if !raw.contains("^U") && !raw.contains("^D") {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'^' && (bytes[i + 1] == b'U' || bytes[i + 1] == b'D')
        {
            let tag = bytes[i + 1];
            i += 2;
            let start = i;
            while i < bytes.len() {
                if i + 1 < bytes.len() && bytes[i] == b'^' && bytes[i + 1] == tag {
                    break;
                }
                i += 1;
            }
            let inner = &raw[start..i];
            if tag == b'U' {
                out.push('^');
                out.push_str(inner);
            } else {
                out.push('_');
                out.push_str(inner);
            }
            if i + 1 < bytes.len() && bytes[i] == b'^' && bytes[i + 1] == tag {
                i += 2;
            }
        } else {
            let ch = raw[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// 1. `StandardAecClassKind::Wall`
pub fn parse_std_wall(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardArchParsed, AecError> {
    let wb = StandardWallBase::read(r)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let start_pt = r.read_3bd()?;
    let end_pt = r.read_3bd()?;
    let bulge = r.read_bd()?;

    validate_aec_pt3(start_pt)?;
    validate_aec_pt3(end_pt)?;
    validate_aec_dim(wb.left_w)?;
    validate_aec_dim(wb.right_w)?;

    let left_w = wb.left_w.abs().max(1.0);
    let right_w = wb.right_w.abs().max(1.0);
    let is_concrete = wb.wall_mat == 1
        || is_concrete_material(&wb.col.mat_name1)
        || is_concrete_material(&wb.col.mat_name2);

    Ok(StandardArchParsed::Wall(Box::new(StandardWallDescriptor {
        handle: common.handle,
        common: common.clone(),
        start_pt,
        end_pt,
        bulge: if bulge.is_finite() { bulge } else { 0.0 },
        left_w,
        right_w,
        wall_type: wb.wall_type,
        is_concrete,
    })))
}

/// Materializes a [`StandardWallDescriptor`] with 1D opening cutout subtraction and jamb caps.
#[must_use]
pub fn emit_std_wall_geometry(
    w: &StandardWallDescriptor,
    cutouts: &[&StandardOpeningCutout],
) -> Vec<CadEntity> {
    let mut out = Vec::new();
    let dx = w.end_pt[0] - w.start_pt[0];
    let dy = w.end_pt[1] - w.start_pt[1];
    let len = dx.hypot(dy);
    if len <= 1.0e-6 {
        return out;
    }
    let z = 0.5 * (w.start_pt[2] + w.end_pt[2]);

    if w.bulge.abs() > 1.0e-6 {
        // Curved arc wall: concentric inner/outer arcs with angular Opening cutout subtraction
        // and radial jamb/end caps for every remaining span.
        let half_chord = 0.5 * len;
        let theta = 4.0 * w.bulge.atan();
        let sin_half = (0.5 * theta).sin();
        if sin_half.abs() > 1.0e-6 {
            let r_signed = half_chord / sin_half;
            let r_abs = r_signed.abs();
            let sweep_abs = theta.abs();
            let sagitta = w.bulge * half_chord;
            let mid = [
                0.5 * (w.start_pt[0] + w.end_pt[0]),
                0.5 * (w.start_pt[1] + w.end_pt[1]),
            ];
            let nx = -dy / len;
            let ny = dx / len;
            let dist_to_center = r_signed - sagitta;
            let center = [mid[0] + nx * dist_to_center, mid[1] + ny * dist_to_center];
            let a0 = (w.start_pt[1] - center[1]).atan2(w.start_pt[0] - center[0]);
            let r_outer = r_abs + w.left_w;
            let r_inner = (r_abs - w.right_w).max(1.0);
            let max_perp = w.left_w.max(w.right_w) + 250.0;

            let mut ang_holes: Vec<(f64, f64)> = Vec::new();
            for op in cutouts {
                if op.width <= 1.0e-3 || r_abs <= 1.0e-3 {
                    continue;
                }
                let matches_host =
                    w.handle != 0 && op.host_wall_id != 0 && op.host_wall_id == w.handle;
                if !matches_host && op.host_wall_id != 0 && w.handle != 0 {
                    continue;
                }
                let ox = op.center_pt[0] - center[0];
                let oy = op.center_pt[1] - center[1];
                let rad_dist = ox.hypot(oy);
                if (rad_dist - r_abs).abs() > max_perp {
                    continue;
                }
                let a_op = oy.atan2(ox);
                let delta = if w.bulge > 0.0 {
                    (a_op - a0).rem_euclid(TAU)
                } else {
                    (a0 - a_op).rem_euclid(TAU)
                };
                let half_ang = (0.5 * op.width / r_abs).min(PI);
                if delta <= sweep_abs + half_ang {
                    let t0 = (delta - half_ang).clamp(0.0, sweep_abs);
                    let t1 = (delta + half_ang).clamp(0.0, sweep_abs);
                    if t1 - t0 > 1.0e-5 {
                        ang_holes.push((t0, t1));
                    }
                } else if TAU - delta <= half_ang {
                    let t1 = (half_ang - (TAU - delta)).clamp(0.0, sweep_abs);
                    if t1 > 1.0e-5 {
                        ang_holes.push((0.0, t1));
                    }
                }
            }

            let ang_spans = subtract_intervals(0.0, sweep_abs, &ang_holes);
            for (t0, t1) in ang_spans {
                if t1 - t0 <= 1.0e-5 {
                    continue;
                }
                let (sa, ea) = if w.bulge > 0.0 {
                    ((a0 + t0).rem_euclid(TAU), (a0 + t1).rem_euclid(TAU))
                } else {
                    ((a0 - t1).rem_euclid(TAU), (a0 - t0).rem_euclid(TAU))
                };
                out.push(make_arc(
                    &w.common,
                    [center[0], center[1], z],
                    r_outer,
                    sa,
                    ea,
                ));
                out.push(make_arc(
                    &w.common,
                    [center[0], center[1], z],
                    r_inner,
                    sa,
                    ea,
                ));
                for ang in [sa, ea] {
                    let (s, c) = ang.sin_cos();
                    out.push(make_line(
                        &w.common,
                        [center[0] + c * r_inner, center[1] + s * r_inner],
                        [center[0] + c * r_outer, center[1] + s * r_outer],
                        z,
                    ));
                }
            }
            return out;
        }
    }

    let tx = dx / len;
    let ty = dy / len;
    let nx = -ty;
    let ny = tx;

    // Project matching opening cutouts onto the 1D wall axis [0, len].
    let mut holes: Vec<(f64, f64)> = Vec::new();
    let max_perp = w.left_w.max(w.right_w) + 250.0;
    for op in cutouts {
        if op.width <= 1.0e-3 {
            continue;
        }
        let matches_host = w.handle != 0 && op.host_wall_id != 0 && op.host_wall_id == w.handle;
        if !matches_host && op.host_wall_id != 0 && w.handle != 0 {
            continue;
        }
        let rx = op.center_pt[0] - w.start_pt[0];
        let ry = op.center_pt[1] - w.start_pt[1];
        let along = rx * tx + ry * ty;
        let perp = (rx * nx + ry * ny).abs();
        if perp > max_perp || along < -op.width * 0.5 || along > len + op.width * 0.5 {
            continue;
        }
        let hw = op.width * 0.5;
        let s0 = (along - hw).clamp(0.0, len);
        let s1 = (along + hw).clamp(0.0, len);
        if s1 - s0 > 1.0e-3 {
            holes.push((s0, s1));
        }
    }

    let spans = subtract_intervals(0.0, len, &holes);
    let is_curtain = w.wall_type == 2 || w.wall_type == 3;
    let total_w = w.left_w + w.right_w;

    for (s0, s1) in spans {
        if s1 - s0 <= 1.0e-4 {
            continue;
        }
        let p0 = [w.start_pt[0] + tx * s0, w.start_pt[1] + ty * s0];
        let p1 = [w.start_pt[0] + tx * s1, w.start_pt[1] + ty * s1];

        let l0 = [p0[0] + nx * w.left_w, p0[1] + ny * w.left_w];
        let l1 = [p1[0] + nx * w.left_w, p1[1] + ny * w.left_w];
        let r0 = [p0[0] - nx * w.right_w, p0[1] - ny * w.right_w];
        let r1 = [p1[0] - nx * w.right_w, p1[1] - ny * w.right_w];

        // Double-skin outer faces + end/jamb caps.
        out.push(make_line(&w.common, l0, l1, z));
        out.push(make_line(&w.common, r0, r1, z));
        out.push(make_line(&w.common, l0, r0, z));
        out.push(make_line(&w.common, l1, r1, z));

        if is_curtain {
            let third = total_w / 3.0;
            for off in [w.left_w - third, -w.right_w + third] {
                out.push(make_line(
                    &w.common,
                    [p0[0] + nx * off, p0[1] + ny * off],
                    [p1[0] + nx * off, p1[1] + ny * off],
                    z,
                ));
            }
        }

        if w.is_concrete {
            let loop_poly = CadHatchLoop {
                closed: true,
                vertices: vec![
                    CadPolylineVertex {
                        x: l0[0],
                        y: l0[1],
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: l1[0],
                        y: l1[1],
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: r1[0],
                        y: r1[1],
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: r0[0],
                        y: r0[1],
                        bulge: 0.0,
                    },
                ],
            };
            out.push(CadEntity {
                common: w.common.clone(),
                kind: CadEntityKind::Hatch {
                    is_solid: true,
                    hatch_style: 0,
                    elevation: z,
                    pattern_name: "SOLID".to_string(),
                    loops: vec![loop_poly],
                    def_lines: Vec::new(),
                },
            });
        }
    }

    out
}

/// 2. `StandardAecClassKind::Opening`
pub fn parse_std_opening(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let ob = StandardOpeningBase::read(r)?;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let sub_type = r.read_bl()?;
    let host_wall_id = r.read_h();
    let _align_flag = r.read_src()?;
    let center_pt = r.read_3bd()?;
    let width = r.read_bd()?;
    let angle = r.read_bd()?;
    let flip_flags = r.read_rc()?;
    let _h1 = r.read_h();
    let _h2 = r.read_h();
    let _d1 = r.read_bd()?;
    let _d2 = r.read_bd()?;
    let _d3 = r.read_bd()?;
    let _b_extra = r.read_src()?;
    let _d4 = r.read_bd()?;
    if v > 0 {
        let _ = r.read_rc()?;
    }

    validate_aec_pt3(center_pt)?;
    validate_aec_dim(width)?;
    let w = width.abs().max(100.0);
    let wall_w = if ob.ds[4].is_finite() && ob.ds[4].abs() > 1.0 {
        ob.ds[4].abs()
    } else {
        200.0
    };
    let s = ob.entity.scale;
    let z = center_pt[2];
    let (sa, ca) = angle.sin_cos();
    let tx = ca;
    let ty = sa;
    let nx = -sa;
    let ny = ca;
    let hw = 0.5 * w;
    let hww = 0.5 * wall_w;

    let mut out = Vec::new();
    // Jamb end caps on both sides of the opening.
    for sign in [-1.0, 1.0] {
        let jx = center_pt[0] + sign * hw * tx;
        let jy = center_pt[1] + sign * hw * ty;
        out.push(make_line(
            common,
            [jx - hww * nx, jy - hww * ny],
            [jx + hww * nx, jy + hww * ny],
            z,
        ));
    }

    let is_door =
        sub_type == 0 || (sub_type & 1) == 0 && !ob.label.to_ascii_uppercase().starts_with('C');
    if is_door {
        // Swing door: hinge at one jamb, 90-degree leaf + quarter swing arc.
        let flip_x = if (flip_flags & 1) != 0 { 1.0 } else { -1.0 };
        let flip_y = if (flip_flags & 2) != 0 { -1.0 } else { 1.0 };
        let hinge = [
            center_pt[0] + flip_x * hw * tx,
            center_pt[1] + flip_x * hw * ty,
        ];
        let leaf_tip = [hinge[0] + flip_y * w * nx, hinge[1] + flip_y * w * ny];
        out.push(make_line(common, hinge, leaf_tip, z));

        let closed_pt = [
            center_pt[0] - flip_x * hw * tx,
            center_pt[1] - flip_x * hw * ty,
        ];
        let a_closed = (closed_pt[1] - hinge[1]).atan2(closed_pt[0] - hinge[0]);
        let a_open = (leaf_tip[1] - hinge[1]).atan2(leaf_tip[0] - hinge[0]);
        let mut sweep = (a_open - a_closed).rem_euclid(TAU);
        let (arc_s, arc_e) = if sweep <= PI {
            (a_closed, a_open)
        } else {
            sweep = TAU - sweep;
            let _ = sweep;
            (a_open, a_closed)
        };
        out.push(make_arc(common, [hinge[0], hinge[1], z], w, arc_s, arc_e));
    } else {
        // Window: 4 parallel frame/glazing lines spanning the opening width.
        for frac in [-1.0, -0.33, 0.33, 1.0] {
            let off = frac * hww;
            out.push(make_line(
                common,
                [
                    center_pt[0] - hw * tx + off * nx,
                    center_pt[1] - hw * ty + off * ny,
                ],
                [
                    center_pt[0] + hw * tx + off * nx,
                    center_pt[1] + hw * ty + off * ny,
                ],
                z,
            ));
        }
    }

    if !ob.label.trim().is_empty() {
        let th = if ob.ds[0].is_finite() && ob.ds[0] > 0.1 {
            ob.ds[0] * s
        } else {
            2.5 * s
        };
        let label_pt =
            if ob.label_pos[0].hypot(ob.label_pos[1]) > 1.0e-3 || ob.label_pos == center_pt {
                ob.label_pos
            } else {
                [
                    center_pt[0] + nx * (hww + th * 0.8),
                    center_pt[1] + ny * (hww + th * 0.8),
                    z,
                ]
            };
        let mut txt_common = common.clone();
        if (1..=255).contains(&ob.label_color) {
            txt_common.color = CadColor::Aci(ob.label_color as u8);
        }
        out.push(make_text(
            &txt_common,
            label_pt,
            th,
            upright_angle(angle),
            0.7,
            0.0,
            1,
            2,
            resolve_style_name(doc, ob.text_style_id),
            ob.label.trim().to_string(),
        ));
    }

    let cutout = StandardOpeningCutout {
        host_wall_id,
        center_pt,
        width: w,
        angle,
        wall_w,
    };

    Ok(StandardArchParsed::Opening {
        entities: out,
        cutout,
    })
}

/// Lightweight cutout extractor used when a `StandardAecClassKind::Opening` takes the
/// `ProxyGraphicsDecoder` fast-path so parametrically decoded host walls still subtract openings.
#[must_use]
pub fn try_extract_std_opening_cutout(
    custom: &crate::ir::CadCustomEntity,
    codepage: &str,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Option<StandardOpeningCutout> {
    if custom.entity_bits.is_empty() {
        return None;
    }
    let mut r = StandardAecReader::from_custom_entity(custom, codepage);
    if let Ok(StandardArchParsed::Opening { cutout, .. }) = parse_std_opening(&mut r, common, doc) {
        Some(cutout)
    } else {
        None
    }
}

/// 3. `StandardAecClassKind::Column`
pub fn parse_std_column(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardArchParsed, AecError> {
    let cb = StandardColumnBase::read(r)?;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _col_type = r.read_src()?;
    let outer_loop = r.read_curve2d()?;
    let n_holes_i = r.read_sbl()?;
    if n_holes_i < 0 {
        return Err(AecError::InvalidCount(n_holes_i as usize));
    }
    let n_holes = n_holes_i as usize;
    if n_holes > MAX_COL_HOLES {
        return Err(AecError::InvalidCount(n_holes));
    }
    let mut holes = Vec::with_capacity(n_holes.min(16));
    for _ in 0..n_holes {
        holes.push(r.read_curve2d()?);
    }
    let fill_flag = r.read_rc()?;
    if v > 0 {
        let _center_pt = r.read_3bd()?;
    }

    let mut out = Vec::new();
    let mut hatch_loops = Vec::new();
    if let Some(mut pl) = curve2d_to_lwpolyline(common, &outer_loop, 0.0) {
        if let CadEntityKind::LwPolyline { ref mut closed, .. } = pl.kind {
            *closed = true;
        }
        out.push(pl);
    }
    if let Some(lp) = curve2d_to_hatch_loop(&outer_loop) {
        hatch_loops.push(lp);
    }
    for h in &holes {
        if let Some(mut pl) = curve2d_to_lwpolyline(common, h, 0.0) {
            if let CadEntityKind::LwPolyline { ref mut closed, .. } = pl.kind {
                *closed = true;
            }
            out.push(pl);
        }
        if let Some(lp) = curve2d_to_hatch_loop(h) {
            hatch_loops.push(lp);
        }
    }

    let want_fill = fill_flag == 0
        || is_concrete_material(&cb.mat_name1)
        || is_concrete_material(&cb.mat_name2);
    if want_fill && !hatch_loops.is_empty() {
        let z = outer_loop.pts.first().map_or(0.0, |v| v.pt[2]);
        out.push(CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Hatch {
                is_solid: true,
                hatch_style: 0,
                elevation: z,
                pattern_name: "SOLID".to_string(),
                loops: hatch_loops,
                def_lines: Vec::new(),
            },
        });
    }

    validate_aec_entities(&out)?;
    if out.is_empty() {
        Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ))
    } else {
        Ok(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
            out,
        )))
    }
}

/// 4. `StandardAecClassKind::Space` (polymorphic `EntityBase`)
pub fn parse_std_space(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let eb = StandardEntityBase::read(r, true)?;
    let v = r.read_rc()?;
    if v > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let label_pt = r.read_3bd()?;
    let room_no = r.read_t()?;
    let room_name = r.read_t()?;
    let outer_curve = r.read_curve2d()?;
    let _inner_curve = r.read_curve2d()?;
    let display_flags = r.read_bl()?;
    let style_id = r.read_h();
    let text_h_mm = r.read_bd()?;
    let text_rot = r.read_bd()?;
    let space_scale = r.read_bd()?;
    let _ids1 = r.read_id_array(MAX_ID_ARRAY)?;
    let _ids2 = r.read_id_array(MAX_ID_ARRAY)?;
    let _b1 = r.read_src()?;
    let _s1 = r.read_t()?;
    let _bs1 = r.read_bs()?;
    let _h1 = r.read_h();
    let _d1 = r.read_bd()?;
    let _d2 = r.read_bd()?;
    let _b2 = r.read_rc()?;
    let _s2 = r.read_t()?;
    let _bs2 = r.read_bs()?;
    if v > 0 {
        let _h2 = r.read_h();
        let _ids3 = r.read_id_array(MAX_ID_ARRAY)?;
    }
    if v > 1 {
        let _c3 = r.read_curve2d()?;
    }
    if v > 2 {
        let n_extra = r.read_bl()? as usize;
        if n_extra > MAX_SPACE_EXTRA_LOOPS {
            return Err(AecError::InvalidCount(n_extra));
        }
        for _ in 0..n_extra {
            let _ = r.read_curve2d()?;
        }
    }

    validate_aec_pt3(label_pt)?;
    let s = if space_scale.is_finite() && space_scale > 0.0 {
        space_scale
    } else {
        eb.scale
    };
    let th = if text_h_mm.is_finite() && text_h_mm > 0.1 {
        text_h_mm * s
    } else {
        3.5 * s
    };
    let style = resolve_style_name(doc, style_id);
    let rot = upright_angle(if text_rot.is_finite() { text_rot } else { 0.0 });
    let (sr, cr) = rot.sin_cos();
    let down_x = sr;
    let down_y = -cr;

    let mut lines: Vec<String> = Vec::new();
    let name_trim = room_name.trim();
    let no_trim = room_no.trim();
    if !name_trim.is_empty() {
        lines.push(name_trim.to_string());
    } else if !no_trim.is_empty() {
        lines.push(no_trim.to_string());
    }
    let area_m2 = shoelace_area_2d(&outer_curve) * 1.0e-6;
    let show_area = (display_flags & 0x02) != 0 || (display_flags == 0 && area_m2 > 1.0e-3);
    if show_area && area_m2 > 1.0e-4 {
        lines.push(format!("{area_m2:.2}m²"));
    }

    let mut out = Vec::new();
    let step = th * 1.4;
    for (idx, line) in lines.into_iter().enumerate() {
        let off = (idx as f64) * step;
        out.push(make_text(
            common,
            [
                label_pt[0] + down_x * off,
                label_pt[1] + down_y * off,
                label_pt[2],
            ],
            th,
            rot,
            0.7,
            0.0,
            1,
            2,
            style.clone(),
            line,
        ));
    }

    if out.is_empty() {
        Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ))
    } else {
        Ok(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
            out,
        )))
    }
}

/// 5. `StandardAecClassKind::Arrow`
pub fn parse_std_arrow(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let sb = StandardSymbBase::read(r)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let top_str = r.read_t()?;
    let top_pos = r.read_3bd()?;
    let bot_str = r.read_t()?;
    let bot_pos = r.read_3bd()?;
    let arrow_len_mm = r.read_bd()?;
    let curve = r.read_curve2d()?;
    let _arrow_type = r.read_rc()?;
    let _text_mode = r.read_rc()?;
    let width_ratio = r.read_bd()?;

    // Zero-vertex shell guard: never synthesize fake geometry at (0, 0).
    if curve.pts.is_empty() {
        return Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ));
    }

    let s = sb.effective_scale();
    let mut out = Vec::new();
    if let Some(pl) = curve2d_to_lwpolyline(common, &curve, 0.0) {
        out.push(pl);
    }

    // End arrowhead along the final segment direction.
    if curve.pts.len() >= 2 {
        let p_prev = curve.pts[curve.pts.len() - 2].pt;
        let p_tip = curve.pts[curve.pts.len() - 1].pt;
        let dx = p_tip[0] - p_prev[0];
        let dy = p_tip[1] - p_prev[1];
        let seg_len = dx.hypot(dy);
        if seg_len > 1.0e-6 {
            let ux = dx / seg_len;
            let uy = dy / seg_len;
            let nx = -uy;
            let ny = ux;
            let alen = if arrow_len_mm.is_finite() && arrow_len_mm > 0.1 {
                arrow_len_mm * s
            } else {
                3.0 * s
            };
            let half_w = alen
                * if width_ratio.is_finite() && width_ratio > 0.05 {
                    width_ratio.min(1.0) * 0.5
                } else {
                    0.22
                };
            let base = [p_tip[0] - ux * alen, p_tip[1] - uy * alen];
            let wing1 = [base[0] + nx * half_w, base[1] + ny * half_w];
            let wing2 = [base[0] - nx * half_w, base[1] - ny * half_w];
            out.push(make_line(common, [p_tip[0], p_tip[1]], wing1, p_tip[2]));
            out.push(make_line(common, [p_tip[0], p_tip[1]], wing2, p_tip[2]));
            out.push(make_line(common, wing1, wing2, p_tip[2]));
        }
    }

    let style = resolve_style_name(doc, sb.style_id1);
    let th = 3.0 * s;
    let dir_ang = if curve.pts.len() >= 2 {
        let a = curve.pts[0].pt;
        let b = curve.pts[curve.pts.len() - 1].pt;
        upright_angle((b[1] - a[1]).atan2(b[0] - a[0]))
    } else {
        0.0
    };
    if !top_str.trim().is_empty() {
        out.push(make_text(
            common,
            top_pos,
            th,
            dir_ang,
            0.7,
            0.0,
            1,
            1,
            style.clone(),
            top_str.trim().to_string(),
        ));
    }
    if !bot_str.trim().is_empty() {
        out.push(make_text(
            common,
            bot_pos,
            th,
            dir_ang,
            0.7,
            0.0,
            1,
            3,
            style,
            bot_str.trim().to_string(),
        ));
    }

    validate_aec_entities(&out)?;
    if out.is_empty() {
        Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ))
    } else {
        Ok(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
            out,
        )))
    }
}

/// 6. `StandardAecClassKind::AxisLabel`
pub fn parse_std_axis_label(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let sb = StandardSymbBase::read(r)?;
    let v = r.read_rc()?;
    if v > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let base_axis = r.read_curve2d()?;
    let n_items = usize::from(r.read_bs()?);
    if n_items > MAX_AXIS_ITEMS {
        return Err(AecError::InvalidCount(n_items));
    }
    struct AxisItem {
        label: String,
        spacing: f64,
        off_start: f64,
        off_end: f64,
    }
    let mut items = Vec::with_capacity(n_items.min(64));
    for _ in 0..n_items {
        let label = r.read_t()?;
        let spacing = r.read_bd()?;
        let off_start = r.read_bd()?;
        let off_end = r.read_bd()?;
        let _item_flags = r.read_bs()?;
        items.push(AxisItem {
            label,
            spacing,
            off_start,
            off_end,
        });
    }
    let _axis_flags = r.read_bs()?;
    let extra_off = r.read_bd()?;
    let ext_start_mm = r.read_bd()?;
    let ext_end_mm = r.read_bd()?;
    let radius_mm = r.read_bd()?;
    let _b0 = r.read_b()?;
    if v > 0 {
        let _ = r.read_b()?;
        let _ = r.read_b()?;
    }
    let text_style_id = if v > 1 {
        let _ = r.read_b()?;
        r.read_h()
    } else {
        sb.style_id1
    };

    if base_axis.pts.len() < 2 {
        return Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ));
    }

    let p0 = base_axis.pts[0].pt;
    let p1 = base_axis.pts[base_axis.pts.len() - 1].pt;
    validate_aec_pt3(p0)?;
    validate_aec_pt3(p1)?;
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy);
    if len <= 1.0e-6 {
        return Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ));
    }
    let ux = dx / len;
    let uy = dy / len;
    // Right normal of axis direction.
    let rx = uy;
    let ry = -ux;
    let s = sb.effective_scale();
    let rad = if radius_mm.is_finite() && radius_mm > 0.1 {
        radius_mm * s
    } else {
        4.0 * s
    };
    let ext_s = if ext_start_mm.is_finite() {
        ext_start_mm * s
    } else {
        0.0
    };
    let ext_e = if ext_end_mm.is_finite() {
        ext_end_mm * s
    } else {
        0.0
    };
    let style = resolve_style_name(
        doc,
        if text_style_id != 0 {
            text_style_id
        } else {
            sb.style_id1
        },
    );
    let z = p0[2];

    let mut out = Vec::new();
    let mut cum_off = if extra_off.is_finite() {
        extra_off
    } else {
        0.0
    };
    for item in items {
        cum_off += if item.spacing.is_finite() {
            item.spacing
        } else {
            0.0
        };
        let a = [
            p0[0] + rx * cum_off - ux * (ext_s + item.off_start),
            p0[1] + ry * cum_off - uy * (ext_s + item.off_start),
        ];
        let b = [
            p1[0] + rx * cum_off + ux * (ext_e + item.off_end),
            p1[1] + ry * cum_off + uy * (ext_e + item.off_end),
        ];
        out.push(make_line(common, a, b, z));

        let c = [b[0] + ux * rad, b[1] + uy * rad, z];
        out.push(make_circle(common, c, rad));
        if !item.label.trim().is_empty() {
            out.push(make_text(
                common,
                c,
                rad * 0.9,
                0.0,
                0.7,
                0.0,
                1,
                2,
                style.clone(),
                item.label.trim().to_string(),
            ));
        }
    }

    validate_aec_entities(&out)?;
    if out.is_empty() {
        Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ))
    } else {
        Ok(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
            out,
        )))
    }
}

/// 7. `StandardAecClassKind::SymbElevation`
pub fn parse_std_symb_elevation(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let sb = StandardSymbBase::read(r)?;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _elev_style = r.read_rc()?;
    let tip_pt = r.read_3bd()?;
    let elev_text = r.read_t()?;
    let bar_len_mm = r.read_bd()?;
    let _d1 = r.read_bd()?;
    let _d2 = r.read_bd()?;
    let _d3 = r.read_bd()?;
    let text_off = r.read_3bd()?;
    let orient_flags = r.read_rc()?;
    let note_text = r.read_t()?;
    let _note_pos = r.read_3bd()?;
    if v > 0 {
        let _ = r.read_rc()?;
        let _ = r.read_id_array(MAX_ID_ARRAY)?;
        let _ = r.read_h();
        let _ = r.read_bd()?;
        let _ = r.read_bd()?;
        let _ = r.read_src()?;
        let _ = r.read_bd()?;
        let _ = r.read_rc()?;
        let _ = r.read_rc()?;
    }

    validate_aec_pt3(tip_pt)?;
    let s = sb.effective_scale();
    let tri_h = 3.0 * s;
    let bar_len = if bar_len_mm.is_finite() && bar_len_mm > 0.5 {
        bar_len_mm * s
    } else {
        10.0 * s
    };
    let dir_x = if (orient_flags & 1) != 0 { -1.0 } else { 1.0 };
    let dir_y = if (orient_flags & 2) != 0 { -1.0 } else { 1.0 };
    let z = tip_pt[2];

    let left_top = [tip_pt[0] - tri_h, tip_pt[1] + dir_y * tri_h];
    let right_top = [tip_pt[0] + tri_h, tip_pt[1] + dir_y * tri_h];
    let shelf_end = [
        tip_pt[0] + dir_x * (tri_h + bar_len),
        tip_pt[1] + dir_y * tri_h,
    ];

    let mut out = vec![
        make_line(common, [tip_pt[0], tip_pt[1]], left_top, z),
        make_line(common, [tip_pt[0], tip_pt[1]], right_top, z),
        make_line(
            common,
            if dir_x > 0.0 { left_top } else { right_top },
            shelf_end,
            z,
        ),
    ];

    let style = resolve_style_name(doc, sb.style_id1);
    let th = 2.5 * s;
    let h_align = if dir_x > 0.0 { 0 } else { 2 };
    let base_x = tip_pt[0] + dir_x * (tri_h + 0.5 * s) + text_off[0];
    let base_y = tip_pt[1] + dir_y * (tri_h + 0.4 * s) + text_off[1];

    let mut stacked: Vec<String> = elev_text
        .split('$')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.replace('&', " "))
        .collect();
    if !note_text.trim().is_empty() {
        stacked.push(note_text.trim().to_string());
    }
    for (idx, line) in stacked.into_iter().enumerate() {
        let y = base_y + dir_y * ((idx as f64) * th * 1.35);
        out.push(make_text(
            common,
            [base_x, y, z],
            th,
            0.0,
            0.7,
            0.0,
            h_align,
            1,
            style.clone(),
            line,
        ));
    }

    Ok(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
        out,
    )))
}

struct ParsedStdTextFields {
    scale: f64,
    text: String,
    height_mm: f64,
    width_factor: f64,
    oblique: f64,
    rotation: f64,
    align: u8,
    pos1: [f64; 3],
    pos2: [f64; 3],
    style_id: u64,
}

fn read_std_text_fields(r: &mut StandardAecReader<'_>) -> Result<ParsedStdTextFields, AecError> {
    let eb = StandardEntityBase::read(r, false)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let text = r.read_t()?;
    let height_mm = r.read_bd()?;
    let width_factor = r.read_bd()?;
    let oblique = r.read_bd()?;
    let rotation = r.read_bd()?;
    let align = r.read_rc()?;
    let pos1 = r.read_3bd()?;
    let pos2 = r.read_3bd()?;
    let style_id = r.read_h();
    validate_aec_pt3(pos1)?;
    validate_aec_pt3(pos2)?;
    Ok(ParsedStdTextFields {
        scale: eb.scale,
        text,
        height_mm,
        width_factor,
        oblique,
        rotation,
        align,
        pos1,
        pos2,
        style_id,
    })
}

fn map_std_text_align(align: u8) -> (u16, u16) {
    match align {
        0 => (0, 0),
        1 => (0, 3),
        2 => (1, 3),
        3 => (2, 3),
        4 => (0, 2),
        5 => (1, 2),
        6 => (2, 2),
        7 => (0, 1),
        8 => (1, 1),
        9 => (2, 1),
        10 => (0, 0),
        11 => (1, 0),
        12 => (2, 0),
        _ => (0, 0),
    }
}

/// 8. `StandardAecClassKind::Text`
pub fn parse_std_text(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let tf = read_std_text_fields(r)?;
    if tf.text.trim().is_empty() {
        return Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ));
    }
    let h = if tf.height_mm.is_finite() && tf.height_mm > 0.01 {
        tf.height_mm * tf.scale
    } else {
        3.5 * tf.scale
    };
    let (h_align, v_align) = map_std_text_align(tf.align);
    let pos = if (h_align != 0 || v_align != 0)
        && (tf.pos2[0] != 0.0 || tf.pos2[1] != 0.0 || tf.pos2[2] != 0.0)
    {
        tf.pos2
    } else {
        tf.pos1
    };
    let ent = make_text(
        common,
        pos,
        h,
        if tf.rotation.is_finite() {
            tf.rotation
        } else {
            0.0
        },
        tf.width_factor,
        tf.oblique,
        h_align,
        v_align,
        resolve_style_name(doc, tf.style_id),
        normalize_arch_script_text(&tf.text),
    );
    Ok(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
        vec![ent],
    )))
}

/// 9. `StandardAecClassKind::MText`
pub fn parse_std_mtext(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let tf = read_std_text_fields(r)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let box_width_mm = r.read_bd()?;
    let line_gap_mm = r.read_bd()?;
    let _flags = r.read_rc()?;
    let _extra = r.read_t()?;

    if tf.text.trim().is_empty() {
        return Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ));
    }
    let h_mm = if tf.height_mm.is_finite() && tf.height_mm > 0.01 {
        tf.height_mm
    } else {
        3.5
    };
    let h = h_mm * tf.scale;
    let width = if box_width_mm.is_finite() && box_width_mm > 0.0 {
        box_width_mm * tf.scale
    } else {
        0.0
    };
    let line_spacing = if line_gap_mm.is_finite() && line_gap_mm > 0.0 {
        Some(CadMTextLineSpacing::exact_from_gap(
            h,
            line_gap_mm * tf.scale,
        ))
    } else {
        None
    };

    let (attachment, anchor) = match tf.align {
        1 => (1, tf.pos1),
        2 => (2, tf.pos1),
        3 => (3, tf.pos1),
        4 => (4, tf.pos1),
        5 => (5, tf.pos1),
        6 => (6, tf.pos1),
        7 => (7, tf.pos1),
        8 => (8, tf.pos1),
        9 => (9, tf.pos1),
        10..=12 => {
            let rot = if tf.rotation.is_finite() {
                tf.rotation
            } else {
                0.0
            };
            let (sr, cr) = rot.sin_cos();
            let shifted = [tf.pos1[0] - sr * h, tf.pos1[1] + cr * h, tf.pos1[2]];
            let att = match tf.align {
                10 => 1,
                11 => 2,
                _ => 3,
            };
            (att, shifted)
        }
        _ => (1, tf.pos1),
    };

    let rot = if tf.rotation.is_finite() {
        tf.rotation
    } else {
        0.0
    };
    let (sr, cr) = rot.sin_cos();
    let ent = CadEntity {
        common: common.clone(),
        kind: CadEntityKind::MText {
            ins_pt: anchor,
            x_axis_dir: [cr, sr, 0.0],
            height: h.max(1.0e-3),
            rect_width: width,
            attachment,
            style: resolve_style_name(doc, tf.style_id),
            raw_text: normalize_arch_script_text(&tf.text),
        },
    };
    Ok(StandardArchParsed::MText {
        entities: vec![ent],
        line_spacing,
    })
}

/// 10. `StandardAecClassKind::MultiLeader`
pub fn parse_std_multi_leader(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let sb = StandardSymbBase::read(r)?;
    let v = r.read_rc()?;
    if v > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let elbow_pt = r.read_3bd()?;
    let signed_shelf_mm = r.read_bd()?;
    let arrow_len_mm = r.read_bd()?;
    let n_pts = r.read_bl()? as usize;
    if n_pts > MAX_LEADER_TIPS {
        return Err(AecError::InvalidCount(n_pts));
    }
    let mut tip_pts = Vec::with_capacity(n_pts.min(16));
    for _ in 0..n_pts {
        tip_pts.push(r.read_3bd()?);
    }
    let top_str = r.read_t()?;
    let bot_str = r.read_t()?;
    let arrow_type = r.read_rc()?;
    let _gap_ratio = r.read_bd()?;
    let _text_align = r.read_rc()?;
    let has_frame = r.read_b()?;
    let mut shelf_angle = 0.0;
    if v > 0 {
        let _ = r.read_b()?;
        shelf_angle = r.read_bd()?;
        let _ = r.read_bd()?;
    }
    if v > 1 {
        let _ = r.read_b()?;
    }
    if v > 2 {
        let _ = r.read_rc()?;
        let _ = r.read_3bd()?;
    }

    validate_aec_pt3(elbow_pt)?;
    let s = sb.effective_scale();
    let z = elbow_pt[2];
    let mut out = Vec::new();
    let alen = if arrow_len_mm.is_finite() && arrow_len_mm > 0.1 {
        arrow_len_mm * s
    } else {
        2.5 * s
    };

    for tip in &tip_pts {
        validate_aec_pt3(*tip)?;
        out.push(make_line(
            common,
            [tip[0], tip[1]],
            [elbow_pt[0], elbow_pt[1]],
            z,
        ));
        let dx = elbow_pt[0] - tip[0];
        let dy = elbow_pt[1] - tip[1];
        let d = dx.hypot(dy);
        if d > 1.0e-6 {
            if arrow_type == 1 {
                out.push(make_circle(common, *tip, 0.35 * alen));
            } else {
                let ux = dx / d;
                let uy = dy / d;
                let nx = -uy;
                let ny = ux;
                let base = [tip[0] + ux * alen, tip[1] + uy * alen];
                let hw = 0.25 * alen;
                out.push(make_line(
                    common,
                    [tip[0], tip[1]],
                    [base[0] + nx * hw, base[1] + ny * hw],
                    z,
                ));
                out.push(make_line(
                    common,
                    [tip[0], tip[1]],
                    [base[0] - nx * hw, base[1] - ny * hw],
                    z,
                ));
            }
        }
    }

    let shelf_len = if signed_shelf_mm.is_finite() && signed_shelf_mm.abs() > 0.1 {
        signed_shelf_mm * s
    } else {
        12.0 * s
    };
    let ang = if shelf_angle.is_finite() {
        shelf_angle
    } else {
        0.0
    };
    let (sa, ca) = ang.sin_cos();
    let shelf_end = [elbow_pt[0] + ca * shelf_len, elbow_pt[1] + sa * shelf_len];
    out.push(make_line(common, [elbow_pt[0], elbow_pt[1]], shelf_end, z));

    let style = resolve_style_name(doc, sb.style_id1);
    let th = 3.0 * s;
    let mid_x = 0.5 * (elbow_pt[0] + shelf_end[0]);
    let mid_y = 0.5 * (elbow_pt[1] + shelf_end[1]);
    let nx = -sa;
    let ny = ca;
    if !top_str.trim().is_empty() {
        out.push(make_text(
            common,
            [mid_x + nx * (0.3 * th), mid_y + ny * (0.3 * th), z],
            th,
            upright_angle(ang),
            0.7,
            0.0,
            1,
            1,
            style.clone(),
            top_str.trim().to_string(),
        ));
    }
    if !bot_str.trim().is_empty() {
        out.push(make_text(
            common,
            [mid_x - nx * (0.3 * th), mid_y - ny * (0.3 * th), z],
            th,
            upright_angle(ang),
            0.7,
            0.0,
            1,
            3,
            style,
            bot_str.trim().to_string(),
        ));
    }

    if has_frame {
        let fh = th * 1.4;
        let a = [elbow_pt[0] + nx * fh, elbow_pt[1] + ny * fh];
        let b = [shelf_end[0] + nx * fh, shelf_end[1] + ny * fh];
        out.push(make_line(common, [elbow_pt[0], elbow_pt[1]], a, z));
        out.push(make_line(common, a, b, z));
        out.push(make_line(common, b, shelf_end, z));
    }

    Ok(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
        out,
    )))
}

/// 11. `StandardAecClassKind::Dimension`
pub fn parse_std_dimension(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let eb = StandardEntityBase::read(r, false)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let origin_pt = r.read_3bd()?;
    let dir_angle = r.read_bd()?;
    let ext_off_mm = r.read_bd()?;
    let _shift1 = r.read_bd()?;
    let _shift2 = r.read_bd()?;
    let dim_style_id = r.read_h();
    let _flags = r.read_bs()?;
    let _extra_d = r.read_bd()?;

    let n_offs_i = r.read_sbl()?;
    if n_offs_i < 0 || (n_offs_i as usize) > MAX_DIM_SPANS {
        return Err(AecError::InvalidCount(n_offs_i as usize));
    }
    let mut offs = Vec::with_capacity((n_offs_i as usize).min(64));
    for _ in 0..(n_offs_i as usize) {
        offs.push(r.read_bd()?);
    }

    let n_pts_i = r.read_sbl()?;
    if n_pts_i < 0 || (n_pts_i as usize) > MAX_DIM_SPANS {
        return Err(AecError::InvalidCount(n_pts_i as usize));
    }
    let mut pt_overrides: std::collections::BTreeMap<u16, [f64; 3]> =
        std::collections::BTreeMap::new();
    for _ in 0..(n_pts_i as usize) {
        let idx = r.read_bs()?;
        let pt = r.read_3bd()?;
        pt_overrides.insert(idx, pt);
    }

    let n_txts_i = r.read_sbl()?;
    if n_txts_i < 0 || (n_txts_i as usize) > MAX_DIM_SPANS {
        return Err(AecError::InvalidCount(n_txts_i as usize));
    }
    let mut txt_overrides: std::collections::BTreeMap<u16, String> =
        std::collections::BTreeMap::new();
    for _ in 0..(n_txts_i as usize) {
        let idx = r.read_bs()?;
        let txt = r.read_t()?;
        txt_overrides.insert(idx, txt);
    }

    validate_aec_pt3(origin_pt)?;
    if offs.len() < 2 {
        return Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ));
    }

    let s = eb.scale;
    let ang = if dir_angle.is_finite() {
        dir_angle
    } else {
        0.0
    };
    let (sa, ca) = ang.sin_cos();
    let nx = -sa;
    let ny = ca;
    let ext_off = if ext_off_mm.is_finite() {
        ext_off_mm * s
    } else {
        0.0
    };
    let tick_half = 1.25 * s;
    let z = origin_pt[2];
    let style = resolve_style_name(doc, dim_style_id);

    let mut cum = 0.0;
    let mut stations: Vec<f64> = Vec::with_capacity(offs.len());
    for (idx, d) in offs.iter().enumerate() {
        if idx == 0 {
            cum = *d;
        } else {
            cum += *d;
        }
        stations.push(cum);
    }

    let mut out = Vec::new();
    let s_first = stations[0];
    let s_last = *stations.last().unwrap_or(&s_first);
    let dim_p0 = [
        origin_pt[0] + ca * (s_first - 1.5 * s) + nx * ext_off,
        origin_pt[1] + sa * (s_first - 1.5 * s) + ny * ext_off,
    ];
    let dim_p1 = [
        origin_pt[0] + ca * (s_last + 1.5 * s) + nx * ext_off,
        origin_pt[1] + sa * (s_last + 1.5 * s) + ny * ext_off,
    ];
    out.push(make_line(common, dim_p0, dim_p1, z));

    // Extension lines + 45-degree architectural ticks at each station.
    let tick_ang = ang + std::f64::consts::FRAC_PI_4;
    let (ts, tc) = tick_ang.sin_cos();
    for (idx, &st) in stations.iter().enumerate() {
        let on_line = [
            origin_pt[0] + ca * st + nx * ext_off,
            origin_pt[1] + sa * st + ny * ext_off,
        ];
        let ext_base = pt_overrides.get(&(idx as u16)).map_or(
            [
                origin_pt[0] + ca * st + nx * (ext_off - 3.0 * s),
                origin_pt[1] + sa * st + ny * (ext_off - 3.0 * s),
            ],
            |p| [p[0], p[1]],
        );
        let ext_top = [on_line[0] + nx * (1.25 * s), on_line[1] + ny * (1.25 * s)];
        out.push(make_line(common, ext_base, ext_top, z));
        out.push(make_line(
            common,
            [on_line[0] - tc * tick_half, on_line[1] - ts * tick_half],
            [on_line[0] + tc * tick_half, on_line[1] + ts * tick_half],
            z,
        ));
    }

    let th = 2.8 * s;
    for i in 0..(stations.len() - 1) {
        let span = (stations[i + 1] - stations[i]).abs();
        let mid_s = 0.5 * (stations[i] + stations[i + 1]);
        let label = txt_overrides
            .get(&(i as u16))
            .filter(|t| !t.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("{}", span.round() as i64));
        let pos = [
            origin_pt[0] + ca * mid_s + nx * (ext_off + 0.6 * th),
            origin_pt[1] + sa * mid_s + ny * (ext_off + 0.6 * th),
            z,
        ];
        out.push(make_text(
            common,
            pos,
            th,
            upright_angle(ang),
            0.7,
            0.0,
            1,
            1,
            style.clone(),
            label,
        ));
    }

    Ok(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
        out,
    )))
}

// --- 12. `StandardAecClassKind::Sheet` (non-obfuscated schedule table) ---

#[derive(Clone, Debug, Default)]
struct StdSheetCellAttr {
    style_id: Option<u64>,
    text_color: Option<u16>,
    align_code: Option<u8>,
    margin_ratio: Option<f64>,
    text_h: Option<f64>,
}

#[derive(Clone, Debug, Default)]
struct StdSheetLineStyle {
    mode: u8,
    color: Option<u16>,
    pline_w: f64,
}

#[derive(Clone, Debug)]
struct StdSheetCol {
    attr: StdSheetCellAttr,
    _line_style: StdSheetLineStyle,
    col_width: f64,
}

#[derive(Clone, Debug)]
struct StdSheetRow {
    _line_style: StdSheetLineStyle,
    row_h: f64,
}

#[derive(Clone, Debug, Default)]
struct StdSheetCell {
    merge_idx_1based: u16,
    attr: StdSheetCellAttr,
    text: String,
}

#[derive(Clone, Debug)]
struct StdSheetMerge {
    cell: StdSheetCell,
    r0: i16,
    c0: i16,
    r1: i16,
    c1: i16,
}

fn read_std_cell_attr(r: &mut StandardAecReader<'_>) -> Result<StdSheetCellAttr, AecError> {
    let ver = r.read_rc()?;
    if ver > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let mask = r.read_rc()?;
    if (mask & 0x01) != 0 {
        let _ = r.read_rc()?;
    }
    if (mask & 0x02) != 0 {
        let _ = r.read_rc()?;
    }
    let style_id = if (mask & 0x04) != 0 {
        Some(r.read_h())
    } else {
        None
    };
    let text_color = if (mask & 0x08) != 0 {
        Some(r.read_bs()?)
    } else {
        None
    };
    let align_code = if (mask & 0x10) != 0 {
        Some(r.read_rc()?)
    } else {
        None
    };
    let margin_ratio = if (mask & 0x20) != 0 {
        Some(r.read_bd()?)
    } else {
        None
    };
    let text_h = if (mask & 0x40) != 0 {
        Some(r.read_bd()?)
    } else {
        None
    };
    if ver > 1 {
        let _ = r.read_rc()?;
    }
    Ok(StdSheetCellAttr {
        style_id,
        text_color,
        align_code,
        margin_ratio,
        text_h,
    })
}

fn read_std_line_style(r: &mut StandardAecReader<'_>) -> Result<StdSheetLineStyle, AecError> {
    let ver = r.read_rc()?;
    if ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let mode = r.read_rc()?;
    if mode == 1 {
        let color = r.read_bs()?;
        let _ltype_id = r.read_h();
        let pline_w = r.read_bd()?;
        Ok(StdSheetLineStyle {
            mode,
            color: Some(color),
            pline_w,
        })
    } else {
        Ok(StdSheetLineStyle {
            mode,
            color: None,
            pline_w: 0.0,
        })
    }
}

fn read_std_col(r: &mut StandardAecReader<'_>) -> Result<StdSheetCol, AecError> {
    let ver = r.read_rc()?;
    if ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let attr = read_std_cell_attr(r)?;
    let line_style = read_std_line_style(r)?;
    let _col_flags = r.read_rc()?;
    let col_width = r.read_bd()?;
    Ok(StdSheetCol {
        attr,
        _line_style: line_style,
        col_width,
    })
}

fn read_std_row(r: &mut StandardAecReader<'_>) -> Result<StdSheetRow, AecError> {
    let ver = r.read_rc()?;
    if ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let line_style = read_std_line_style(r)?;
    let _row_type = r.read_rc()?;
    let row_h = r.read_bd()?;
    let _extra = r.read_rc()?;
    Ok(StdSheetRow {
        _line_style: line_style,
        row_h,
    })
}

fn read_std_cell(
    r: &mut StandardAecReader<'_>,
    is_top_grid: bool,
) -> Result<StdSheetCell, AecError> {
    let ver = r.read_rc()?;
    if ver > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let merge_idx_1based = r.read_bs()?;
    let (attr, text) = if is_top_grid && merge_idx_1based != 0 {
        (StdSheetCellAttr::default(), String::new())
    } else {
        let a = read_std_cell_attr(r)?;
        let t = r.read_t()?;
        (a, t)
    };
    if ver > 1 {
        let _ = r.read_h();
    }
    Ok(StdSheetCell {
        merge_idx_1based,
        attr,
        text,
    })
}

fn read_std_merge(r: &mut StandardAecReader<'_>) -> Result<StdSheetMerge, AecError> {
    let cell = read_std_cell(r, false)?;
    let ver = r.read_rc()?;
    if ver > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let (r0, c0, r1, c1) = if ver < 2 {
        (
            i16::from(r.read_rc()?),
            i16::from(r.read_rc()?),
            i16::from(r.read_rc()?),
            i16::from(r.read_rc()?),
        )
    } else {
        (r.read_sbs()?, r.read_sbs()?, r.read_sbs()?, r.read_sbs()?)
    };
    Ok(StdSheetMerge {
        cell,
        r0,
        c0,
        r1,
        c1,
    })
}

/// 12. `StandardAecClassKind::Sheet`
pub fn parse_std_sheet(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let eb = StandardEntityBase::read(r, false)?;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let default_attr = read_std_cell_attr(r)?;
    let outer_ls = read_std_line_style(r)?;
    let inner_ls = read_std_line_style(r)?;
    let _header_ls = read_std_line_style(r)?;
    let title_row = read_std_row(r)?;
    let title_cell = read_std_cell(r, false)?;
    let title_ver = r.read_rc()?;
    if title_ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(title_ver)));
    }
    let show_title = r.read_rc()?;

    let def_row_h = r.read_bd()?;
    let corner_mode = r.read_rc()?;
    let insert_pt = r.read_3bd()?;
    let rot_angle = r.read_bd()?;
    let _auto_mode = r.read_rc()?;

    let n_cols = usize::from(r.read_bs()?);
    if n_cols == 0 || n_cols > MAX_SHEET_COLS {
        return Err(AecError::InvalidCount(n_cols));
    }
    let mut cols = Vec::with_capacity(n_cols);
    for _ in 0..n_cols {
        cols.push(read_std_col(r)?);
    }

    let n_rows = usize::from(r.read_bs()?);
    if n_rows == 0 || n_rows > MAX_SHEET_ROWS {
        return Err(AecError::InvalidCount(n_rows));
    }
    let mut rows = Vec::with_capacity(n_rows);
    for _ in 0..n_rows {
        rows.push(read_std_row(r)?);
    }

    let n_merged = usize::from(r.read_bs()?);
    if n_merged > MAX_SHEET_MERGES {
        return Err(AecError::InvalidCount(n_merged));
    }
    let mut merges = Vec::with_capacity(n_merged);
    for _ in 0..n_merged {
        merges.push(read_std_merge(r)?);
    }

    let total_cells = n_rows
        .checked_mul(n_cols)
        .ok_or(AecError::InvalidCount(usize::MAX))?;
    if total_cells > MAX_SHEET_CELLS {
        return Err(AecError::InvalidCount(total_cells));
    }
    let mut cells = Vec::with_capacity(total_cells);
    for _ in 0..total_cells {
        cells.push(read_std_cell(r, true)?);
    }

    let extra_u32 = if v > 0 { r.read_bl()? } else { 0 };
    // grow_dir = extra_u32 & 1: 0 = top-down, 1 = bottom-up
    let grow_bottom_up = (extra_u32 & 1) != 0;

    validate_aec_pt3(insert_pt)?;
    let s = eb.scale;
    let mut x_edges = Vec::with_capacity(n_cols + 1);
    x_edges.push(0.0f64);
    for c in &cols {
        let w = if c.col_width.is_finite() && c.col_width > 0.1 {
            c.col_width * s
        } else {
            20.0 * s
        };
        x_edges.push(*x_edges.last().unwrap_or(&0.0) + w);
    }
    let total_w = *x_edges.last().unwrap_or(&0.0);

    let fallback_rh = if def_row_h.is_finite() && def_row_h > 0.1 {
        def_row_h * s
    } else {
        8.0 * s
    };
    let mut row_heights = Vec::with_capacity(n_rows);
    for row in &rows {
        let h = if row.row_h.is_finite() && row.row_h > 0.1 {
            row.row_h * s
        } else {
            fallback_rh
        };
        row_heights.push(h);
    }
    let title_h = if show_title != 0 && !title_cell.text.trim().is_empty() {
        if title_row.row_h.is_finite() && title_row.row_h > 0.1 {
            title_row.row_h * s
        } else {
            fallback_rh * 1.2
        }
    } else {
        0.0
    };
    let grid_h: f64 = row_heights.iter().sum();
    let total_h = grid_h + title_h;

    // Corner anchor offset in table-local coordinates (local X right, local Y up from bottom=0..total_h).
    let (ox, oy) = match corner_mode {
        0 => (0.0, -total_h),                  // TL
        1 => (-total_w, -total_h),             // TR
        2 => (0.0, 0.0),                       // BL
        3 => (-total_w, 0.0),                  // BR
        4 => (-0.5 * total_w, -0.5 * total_h), // Center
        _ => (0.0, -total_h),
    };

    let rot = if rot_angle.is_finite() {
        rot_angle
    } else {
        0.0
    };
    let (sr, cr) = rot.sin_cos();
    let to_wcs = |lx: f64, ly: f64| -> [f64; 2] {
        let sx = lx + ox;
        let sy = ly + oy;
        [
            insert_pt[0] + cr * sx - sr * sy,
            insert_pt[1] + sr * sx + cr * sy,
        ]
    };

    // Map logical row `r_idx` (0..n_rows) to [y_bot, y_top].
    let mut row_y: Vec<(f64, f64)> = vec![(0.0, 0.0); n_rows];
    if grow_bottom_up {
        let mut y = 0.0;
        for (idx, &h) in row_heights.iter().enumerate() {
            row_y[idx] = (y, y + h);
            y += h;
        }
    } else {
        let mut y = grid_h;
        for (idx, &h) in row_heights.iter().enumerate() {
            row_y[idx] = (y - h, y);
            y -= h;
        }
    }

    // Build merge lookup grid (1-based merge index, 0 = unmerged).
    let mut merge_map = vec![0u16; total_cells];
    for (m_idx, m) in merges.iter().enumerate() {
        let r0 = (m.r0.min(m.r1).max(0) as usize).min(n_rows.saturating_sub(1));
        let r1 = (m.r0.max(m.r1).max(0) as usize).min(n_rows.saturating_sub(1));
        let c0 = (m.c0.min(m.c1).max(0) as usize).min(n_cols.saturating_sub(1));
        let c1 = (m.c0.max(m.c1).max(0) as usize).min(n_cols.saturating_sub(1));
        for rr in r0..=r1 {
            for cc in c0..=c1 {
                merge_map[rr * n_cols + cc] = (m_idx + 1) as u16;
            }
        }
    }

    let z = insert_pt[2];
    let mut out = Vec::new();
    let outer_common = {
        let mut c = common.clone();
        if let Some(aci) = outer_ls.color.filter(|&a| (1..=255).contains(&a)) {
            c.color = CadColor::Aci(aci as u8);
        }
        c
    };
    let inner_common = {
        let mut c = common.clone();
        if let Some(aci) = inner_ls.color.filter(|&a| (1..=255).contains(&a)) {
            c.color = CadColor::Aci(aci as u8);
        }
        c
    };

    // Outer table frame.
    let _ = outer_ls.pline_w;
    let p_bl = to_wcs(0.0, 0.0);
    let p_br = to_wcs(total_w, 0.0);
    let p_tr = to_wcs(total_w, grid_h);
    let p_tl = to_wcs(0.0, grid_h);
    out.push(make_line(&outer_common, p_bl, p_br, z));
    out.push(make_line(&outer_common, p_br, p_tr, z));
    out.push(make_line(&outer_common, p_tr, p_tl, z));
    out.push(make_line(&outer_common, p_tl, p_bl, z));

    // Inner horizontal grid lines (broken across vertical merges).
    if inner_ls.mode < 2 {
        for r_idx in 0..n_rows.saturating_sub(1) {
            let y = if grow_bottom_up {
                row_y[r_idx].1
            } else {
                row_y[r_idx].0
            };
            for c_idx in 0..n_cols {
                let m_a = merge_map[r_idx * n_cols + c_idx];
                let m_b = merge_map[(r_idx + 1) * n_cols + c_idx];
                if m_a != 0 && m_a == m_b {
                    continue;
                }
                out.push(make_line(
                    &inner_common,
                    to_wcs(x_edges[c_idx], y),
                    to_wcs(x_edges[c_idx + 1], y),
                    z,
                ));
            }
        }
        // Inner vertical grid lines (broken across horizontal merges).
        for c_idx in 0..n_cols.saturating_sub(1) {
            let x = x_edges[c_idx + 1];
            for r_idx in 0..n_rows {
                let m_a = merge_map[r_idx * n_cols + c_idx];
                let m_b = merge_map[r_idx * n_cols + c_idx + 1];
                if m_a != 0 && m_a == m_b {
                    continue;
                }
                let (yb, yt) = row_y[r_idx];
                out.push(make_line(&inner_common, to_wcs(x, yb), to_wcs(x, yt), z));
            }
        }
    }

    let emit_cell_label = |out: &mut Vec<CadEntity>,
                           cell: &StdSheetCell,
                           col_attr: Option<&StdSheetCellAttr>,
                           x0: f64,
                           x1: f64,
                           y0: f64,
                           y1: f64| {
        let txt = cell.text.trim();
        if txt.is_empty() {
            return;
        }
        let style_id = cell
            .attr
            .style_id
            .or_else(|| col_attr.and_then(|a| a.style_id))
            .or(default_attr.style_id)
            .unwrap_or(0);
        let text_h_mm = cell
            .attr
            .text_h
            .or_else(|| col_attr.and_then(|a| a.text_h))
            .or(default_attr.text_h)
            .unwrap_or(3.5);
        let margin = cell
            .attr
            .margin_ratio
            .or_else(|| col_attr.and_then(|a| a.margin_ratio))
            .or(default_attr.margin_ratio)
            .unwrap_or(0.15)
            .clamp(0.0, 0.4);
        let align_code = cell
            .attr
            .align_code
            .or_else(|| col_attr.and_then(|a| a.align_code))
            .or(default_attr.align_code)
            .unwrap_or(5);
        let text_color = cell
            .attr
            .text_color
            .or_else(|| col_attr.and_then(|a| a.text_color))
            .or(default_attr.text_color);

        let cw = (x1 - x0).abs();
        let ch = (y1 - y0).abs();
        let h = (text_h_mm * s).min(ch * (1.0 - 2.0 * margin).max(0.4));
        // Auto-fit horizontal width factor so text stays inside the cell width.
        let est_chars = txt
            .chars()
            .map(|ch| if ch.is_ascii() { 0.65 } else { 1.0 })
            .sum::<f64>()
            .max(1.0);
        let avail_w = (cw * (1.0 - 2.0 * margin)).max(h * 0.5);
        let wf = (avail_w / (est_chars * h)).clamp(0.35, 0.85);
        let h_align = match align_code % 3 {
            1 => 0,
            0 => 2,
            _ => 1,
        };
        let lx = match h_align {
            0 => x0 + cw * margin,
            2 => x1 - cw * margin,
            _ => 0.5 * (x0 + x1),
        };
        let ly = 0.5 * (y0 + y1);
        let p = to_wcs(lx, ly);
        let mut c = common.clone();
        if let Some(aci) = text_color.filter(|&a| (1..=255).contains(&a)) {
            c.color = CadColor::Aci(aci as u8);
        }
        out.push(make_text(
            &c,
            [p[0], p[1], z],
            h,
            upright_angle(rot),
            wf,
            0.0,
            h_align,
            2,
            resolve_style_name(doc, style_id),
            txt.to_string(),
        ));
    };

    if title_h > 0.0 {
        emit_cell_label(
            &mut out,
            &title_cell,
            None,
            0.0,
            total_w,
            grid_h,
            grid_h + title_h,
        );
    }

    for (r_idx, &(yb, yt)) in row_y.iter().enumerate() {
        for c_idx in 0..n_cols {
            let idx = r_idx * n_cols + c_idx;
            if merge_map[idx] != 0 || cells[idx].merge_idx_1based != 0 {
                continue;
            }
            emit_cell_label(
                &mut out,
                &cells[idx],
                Some(&cols[c_idx].attr),
                x_edges[c_idx],
                x_edges[c_idx + 1],
                yb,
                yt,
            );
        }
    }

    for m in &merges {
        let r0 = (m.r0.min(m.r1).max(0) as usize).min(n_rows.saturating_sub(1));
        let r1 = (m.r0.max(m.r1).max(0) as usize).min(n_rows.saturating_sub(1));
        let c0 = (m.c0.min(m.c1).max(0) as usize).min(n_cols.saturating_sub(1));
        let c1 = (m.c0.max(m.c1).max(0) as usize).min(n_cols.saturating_sub(1));
        let yb = row_y[r0].0.min(row_y[r1].0);
        let yt = row_y[r0].1.max(row_y[r1].1);
        emit_cell_label(
            &mut out,
            &m.cell,
            Some(&cols[c0].attr),
            x_edges[c0],
            x_edges[c1 + 1],
            yb,
            yt,
        );
    }

    Ok(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
        out,
    )))
}

/// 13. `StandardAecClassKind::DrawingName`
pub fn parse_std_drawing_name(
    r: &mut StandardAecReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardArchParsed, AecError> {
    let sb = StandardSymbBase::read(r)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let pos = r.read_3bd()?;
    let title_str = r.read_t()?;
    let scale_str = r.read_t()?;
    let scale_h_mm = r.read_bd()?;
    let title_wf = r.read_bd()?;
    let scale_wf = r.read_bd()?;
    let show_underline = r.read_b()?;
    let align = r.read_rc()?;
    let style_id = r.read_h();

    validate_aec_pt3(pos)?;
    if title_str.trim().is_empty() && scale_str.trim().is_empty() {
        return Ok(StandardArchParsed::Outcome(
            StandardDecodeOutcome::EmptyBySpec,
        ));
    }

    let s = sb.effective_scale();
    let title_h = 7.0 * s;
    let scale_h = if scale_h_mm.is_finite() && scale_h_mm > 0.1 {
        scale_h_mm * s
    } else {
        4.0 * s
    };
    let h_align = match align {
        1 => 1,
        2 => 2,
        _ => 0,
    };
    let style = resolve_style_name(
        doc,
        if style_id != 0 {
            style_id
        } else {
            sb.style_id1
        },
    );
    let z = pos[2];
    let mut out = Vec::new();

    if !title_str.trim().is_empty() {
        out.push(make_text(
            common,
            [pos[0], pos[1] + 0.6 * s, z],
            title_h,
            0.0,
            title_wf,
            0.0,
            h_align,
            1,
            style.clone(),
            title_str.trim().to_string(),
        ));
    }

    let est_w = (title_str.chars().count().max(4) as f64)
        * title_h
        * if title_wf.is_finite() && title_wf > 0.1 {
            title_wf
        } else {
            0.7
        };
    let (x0, x1) = match h_align {
        1 => (pos[0] - 0.5 * est_w, pos[0] + 0.5 * est_w),
        2 => (pos[0] - est_w, pos[0]),
        _ => (pos[0], pos[0] + est_w),
    };

    if show_underline {
        out.push(make_line(common, [x0, pos[1]], [x1, pos[1]], z));
        out.push(make_line(
            common,
            [x0, pos[1] - 1.0 * s],
            [x1, pos[1] - 1.0 * s],
            z,
        ));
    }

    if !scale_str.trim().is_empty() {
        out.push(make_text(
            common,
            [x1 + 1.5 * s, pos[1] + 0.3 * s, z],
            scale_h,
            0.0,
            scale_wf,
            0.0,
            0,
            1,
            style,
            scale_str.trim().to_string(),
        ));
    }

    Ok(StandardArchParsed::Outcome(StandardDecodeOutcome::Handled(
        out,
    )))
}
