//! G1 Standalone standard non-obfuscated ODA architectural entity decoders (9 classes):
//! `BlockInsert`, `DrawingIndex`, `RectStair`, `CutLine`, `IndexPointer`, `LineStair`,
//! `SectionMark`, `PromptSymbol`, `NorthThumb`.

#![forbid(unsafe_code)]

use crate::aec::arch::{validate_aec_dim, validate_aec_entities, validate_aec_pt3};
use crate::aec::bitstream::AecError;
use crate::aec::standard_oda::base::{
    StandardComposeStairBase, StandardDecodeOutcome, StandardEntityBase, StandardOdaReader,
    StandardStairBase, StandardSymbBase,
};
use crate::ir::{
    CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchLoop, CadPolylineVertex,
};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

const MAX_STAIR_STEPS: usize = 256;
const MAX_INDEX_CIRCLES: usize = 64;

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

#[allow(clippy::too_many_arguments)]
fn make_text(
    common: &CadEntityCommon,
    pos: [f64; 3],
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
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
            oblique_rad: 0.0,
            horiz_align,
            vert_align,
            style,
            raw_text,
        },
    }
}

/// 21. `StandardAecClassKind::BlockInsert`
pub fn parse_std_block_insert(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let _eb = StandardEntityBase::read(r, false)?;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _flags = r.read_bl()?;
    let block_2d_h = r.read_h();
    let block_3d_h = r.read_h();
    let pos = r.read_3bd()?;
    let scale_3d = r.read_3bd()?;
    let rot = r.read_bd()?;
    let normal = r.read_3bd()?;

    validate_aec_pt3(pos)?;
    let active_h = if block_3d_h != 0 {
        block_3d_h
    } else {
        block_2d_h
    };
    if active_h == 0 {
        return Ok(StandardDecodeOutcome::EmptyBySpec);
    }
    let Some(block_name) = doc.block_handle_names.get(&active_h) else {
        return Ok(StandardDecodeOutcome::EmptyBySpec);
    };

    let clean_scale = |v: f64| -> f64 {
        if v.is_finite() && v.abs() > 1.0e-6 && v.abs() < 1.0e7 {
            v
        } else {
            1.0
        }
    };
    let mut c = common.clone();
    if normal.iter().all(|v| v.is_finite())
        && (normal[0].abs() > 1.0e-9 || normal[1].abs() > 1.0e-9 || normal[2].abs() > 1.0e-9)
    {
        c.extrusion = normal;
    }
    Ok(StandardDecodeOutcome::Handled(vec![CadEntity {
        common: c,
        kind: CadEntityKind::Insert {
            block_name: block_name.clone(),
            ins_pt: pos,
            // Use `scale_3d` directly — never multiply by `EntityBase.scale`.
            scale: [
                clean_scale(scale_3d[0]),
                clean_scale(scale_3d[1]),
                clean_scale(scale_3d[2]),
            ],
            rotation_rad: if rot.is_finite() { rot } else { 0.0 },
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    }]))
}

/// 22. `StandardAecClassKind::DrawingIndex`
pub fn parse_std_drawing_index(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let sb = StandardSymbBase::read(r)?;
    let v = r.read_rc()?;
    if v > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let center = r.read_3bd()?;
    let radius_mm = r.read_bd()?;
    let _ring_w_mm = r.read_bd()?;
    let upper_text = r.read_t()?;
    let lower_text = r.read_t()?;
    let _style_mode = r.read_rc()?;
    let show_note = r.read_b()?;
    let note_text = r.read_t()?;
    let note_off_x = r.read_bd()?;
    let note_off_y = r.read_bd()?;
    let note_style_id = r.read_h();
    let _index_type = r.read_rc()?;
    let has_divider = if v > 0 { r.read_b()? } else { true };
    let note_pos_opt = if v > 1 { Some(r.read_3bd()?) } else { None };

    validate_aec_pt3(center)?;
    validate_aec_dim(radius_mm)?;
    let s = sb.effective_scale();
    let rad = if radius_mm.is_finite() && radius_mm > 0.1 {
        radius_mm * s
    } else {
        5.0 * s
    };
    let z = center[2];
    let mut out = vec![make_circle(common, center, rad)];
    if has_divider {
        out.push(make_line(
            common,
            [center[0] - rad, center[1]],
            [center[0] + rad, center[1]],
            z,
        ));
    }

    let style = resolve_style_name(doc, sb.style_id1);
    let th = (rad * 0.55).max(1.0);
    if !upper_text.trim().is_empty() {
        out.push(make_text(
            common,
            [center[0], center[1] + 0.45 * rad, z],
            th,
            0.0,
            0.7,
            1,
            2,
            style.clone(),
            upper_text.trim().to_string(),
        ));
    }
    if !lower_text.trim().is_empty() {
        out.push(make_text(
            common,
            [center[0], center[1] - 0.45 * rad, z],
            th,
            0.0,
            0.7,
            1,
            2,
            style.clone(),
            lower_text.trim().to_string(),
        ));
    }
    if show_note && !note_text.trim().is_empty() {
        let np = note_pos_opt.unwrap_or([center[0] + rad + note_off_x, center[1] + note_off_y, z]);
        validate_aec_pt3(np)?;
        let note_style = resolve_style_name(
            doc,
            if note_style_id != 0 {
                note_style_id
            } else {
                sb.style_id1
            },
        );
        out.push(make_text(
            common,
            np,
            (2.8 * s).max(1.0),
            0.0,
            0.7,
            0,
            2,
            note_style,
            note_text.trim().to_string(),
        ));
    }

    Ok(StandardDecodeOutcome::Handled(out))
}

/// 23. `StandardAecClassKind::RectStair`
pub fn parse_std_rect_stair(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let cb = StandardComposeStairBase::read(r)?;
    let r_ver = r.read_rc()?;
    if r_ver > 2 {
        return Err(AecError::UnsupportedVersion(u16::from(r_ver)));
    }
    let flight1_w = r.read_bd()?;
    let landing_depth = r.read_bd()?;
    let (steps1, steps2) = if r_ver >= 1 {
        (usize::from(r.read_bs()?), usize::from(r.read_bs()?))
    } else {
        (usize::from(r.read_rc()?), usize::from(r.read_rc()?))
    };
    let total_w = r.read_bd()?;
    let mirror_flag = r.read_rc()?;
    let _layout_mode = r.read_rc()?;
    for _ in 0..6 {
        let _ = r.read_bd()?;
    }

    validate_aec_pt3(cb.pos)?;
    let s = cb.entity.scale;
    let tread_w = if cb.dims[1].is_finite() && cb.dims[1] > 10.0 {
        cb.dims[1]
    } else {
        260.0
    };
    let f1_w = if flight1_w.is_finite() && flight1_w > 50.0 {
        flight1_w
    } else {
        1200.0
    };
    let tot_w = if total_w.is_finite() && total_w >= f1_w + 50.0 {
        total_w
    } else {
        f1_w * 2.0 + 160.0
    };
    let l_depth = if landing_depth.is_finite() && landing_depth > 50.0 {
        landing_depth
    } else {
        f1_w
    };
    let n1 = steps1.clamp(2, MAX_STAIR_STEPS);
    let n2 = steps2.clamp(2, MAX_STAIR_STEPS);
    let run1 = (n1 as f64) * tread_w;
    let run2 = (n2 as f64) * tread_w;
    let max_run = run1.max(run2);
    let f2_w = (tot_w - f1_w - 100.0).max(f1_w * 0.6).min(tot_w - f1_w);
    let f2_y0 = tot_w - f2_w;
    let handrail_off = (0.06 * f1_w).clamp(40.0, 120.0);

    let rot = if cb.rotation.is_finite() {
        cb.rotation
    } else {
        0.0
    };
    let (sr, cr) = rot.sin_cos();
    let sy = if mirror_flag != 0 { -1.0 } else { 1.0 };
    let z = cb.pos[2];
    let to_wcs = |lx: f64, ly: f64| -> [f64; 2] {
        let my = ly * sy;
        [cb.pos[0] + cr * lx - sr * my, cb.pos[1] + sr * lx + cr * my]
    };

    let mut out = Vec::new();
    let cut_y_at = |ly: f64| -> f64 {
        let base_cut = 0.55 * run1;
        let slope = if cb.cut_angle.is_finite() && cb.cut_angle.abs() > 1.0e-3 {
            cb.cut_angle.tan().clamp(-1.0, 1.0)
        } else {
            0.35
        };
        (base_cut + slope * (ly - 0.5 * f1_w)).clamp(tread_w, run1 - tread_w)
    };

    if cb.floor_pos == 0 {
        // Bottom floor: flight 1 clipped along diagonal break line + up arrow.
        let x_bot = cut_y_at(0.0);
        let x_top = cut_y_at(f1_w);
        out.push(make_line(common, to_wcs(0.0, 0.0), to_wcs(x_bot, 0.0), z));
        out.push(make_line(common, to_wcs(0.0, f1_w), to_wcs(x_top, f1_w), z));
        out.push(make_line(common, to_wcs(0.0, 0.0), to_wcs(0.0, f1_w), z));
        // Double diagonal break line
        let gap = 1.2 * s;
        out.push(make_line(
            common,
            to_wcs(x_bot, 0.0),
            to_wcs(x_top, f1_w),
            z,
        ));
        out.push(make_line(
            common,
            to_wcs(x_bot + gap, 0.0),
            to_wcs(x_top + gap, f1_w),
            z,
        ));
        for i in 1..n1 {
            let x = (i as f64) * tread_w;
            let x_max = x_bot.max(x_top);
            if x >= x_max {
                break;
            }
            let x_min = x_bot.min(x_top);
            let (y0, y1) = if x <= x_min {
                (0.0, f1_w)
            } else {
                let denom = x_top - x_bot;
                let t = if denom.abs() > 1.0e-3 {
                    (x - x_bot) / denom
                } else {
                    0.5
                };
                let y_cut = (t * f1_w).clamp(0.0, f1_w);
                if denom > 0.0 {
                    (y_cut, f1_w)
                } else {
                    (0.0, y_cut)
                }
            };
            if (y1 - y0).abs() > 1.0 {
                out.push(make_line(common, to_wcs(x, y0), to_wcs(x, y1), z));
            }
        }
        // Up arrow along flight 1 centerline
        let mid_y = 0.5 * f1_w;
        let x_end = 0.5 * (x_bot + x_top);
        out.push(make_line(
            common,
            to_wcs(0.0, mid_y),
            to_wcs(x_end, mid_y),
            z,
        ));
    } else {
        // Standard / top floor: twin flights, stairwell, landing, double handrails, and arrows.
        let total_len = max_run + l_depth;
        // Outer perimeter
        out.push(make_line(
            common,
            to_wcs(0.0, 0.0),
            to_wcs(total_len, 0.0),
            z,
        ));
        out.push(make_line(
            common,
            to_wcs(total_len, 0.0),
            to_wcs(total_len, tot_w),
            z,
        ));
        out.push(make_line(
            common,
            to_wcs(total_len, tot_w),
            to_wcs(0.0, tot_w),
            z,
        ));
        out.push(make_line(common, to_wcs(0.0, 0.0), to_wcs(0.0, f1_w), z));
        out.push(make_line(common, to_wcs(0.0, f2_y0), to_wcs(0.0, tot_w), z));
        // Flight 1 & Flight 2 inner stringers + stairwell boundary
        out.push(make_line(common, to_wcs(0.0, f1_w), to_wcs(run1, f1_w), z));
        out.push(make_line(
            common,
            to_wcs(0.0, f2_y0),
            to_wcs(run2, f2_y0),
            z,
        ));
        out.push(make_line(
            common,
            to_wcs(max_run, f1_w),
            to_wcs(max_run, f2_y0),
            z,
        ));
        // Double handrails along inner stairwell edge
        out.push(make_line(
            common,
            to_wcs(0.0, f1_w - handrail_off),
            to_wcs(run1, f1_w - handrail_off),
            z,
        ));
        out.push(make_line(
            common,
            to_wcs(0.0, f2_y0 + handrail_off),
            to_wcs(run2, f2_y0 + handrail_off),
            z,
        ));
        // Treads on flight 1 and flight 2
        for i in 1..=n1 {
            let x = (i as f64) * tread_w;
            out.push(make_line(common, to_wcs(x, 0.0), to_wcs(x, f1_w), z));
        }
        for i in 1..=n2 {
            let x = (i as f64) * tread_w;
            out.push(make_line(common, to_wcs(x, f2_y0), to_wcs(x, tot_w), z));
        }
        // Centerline walk arrows on both flights + landing turn
        let y1_mid = 0.5 * f1_w;
        let y2_mid = f2_y0 + 0.5 * f2_w;
        let x_land = max_run + 0.5 * l_depth;
        out.push(make_line(
            common,
            to_wcs(0.0, y1_mid),
            to_wcs(x_land, y1_mid),
            z,
        ));
        out.push(make_line(
            common,
            to_wcs(x_land, y1_mid),
            to_wcs(x_land, y2_mid),
            z,
        ));
        out.push(make_line(
            common,
            to_wcs(x_land, y2_mid),
            to_wcs(0.0, y2_mid),
            z,
        ));
    }

    // Gate up/down labels strictly by `(display_flags & 0x400) != 0`.
    if (cb.display_flags & 0x400) != 0 {
        let th = if cb.text_h_mm.is_finite() && cb.text_h_mm > 0.1 {
            cb.text_h_mm * s
        } else {
            3.0 * s
        };
        let style = resolve_style_name(doc, cb.text_style_id);
        let text_rot = upright_angle(rot);
        if !cb.up_label.trim().is_empty() {
            let p = to_wcs(0.25 * run1, 0.5 * f1_w);
            out.push(make_text(
                common,
                [p[0], p[1], z],
                th,
                text_rot,
                0.7,
                1,
                2,
                style.clone(),
                cb.up_label.trim().to_string(),
            ));
        }
        if cb.floor_pos != 0 && !cb.down_label.trim().is_empty() {
            let p = to_wcs(0.25 * run2, f2_y0 + 0.5 * f2_w);
            out.push(make_text(
                common,
                [p[0], p[1], z],
                th,
                text_rot,
                0.7,
                1,
                2,
                style,
                cb.down_label.trim().to_string(),
            ));
        }
    }

    Ok(StandardDecodeOutcome::Handled(out))
}

/// 24. `StandardAecClassKind::CutLine`
pub fn parse_std_cut_line(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardDecodeOutcome, AecError> {
    let eb = StandardEntityBase::read(r, false)?;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let curve = r.read_curve2d()?;
    let _style_flags = r.read_rc()?;
    let flip = r.read_b()?;
    let n_seg_types = usize::from(r.read_rc()?);
    let mut seg_types = Vec::with_capacity(n_seg_types);
    for _ in 0..n_seg_types {
        seg_types.push(r.read_rc()?);
    }
    let (zigzag_count, zigzag_scale) = if v > 0 {
        let _extra_bool = r.read_b()?;
        let zc = r.read_src()?;
        let zs = r.read_bd()?;
        (zc, zs)
    } else {
        (1, 1.0)
    };

    if curve.pts.len() < 2 {
        return Ok(StandardDecodeOutcome::EmptyBySpec);
    }

    let s = eb.scale;
    let zs = if zigzag_scale.is_finite() && zigzag_scale > 0.05 {
        zigzag_scale
    } else {
        1.0
    };
    let zc = usize::try_from(zigzag_count).unwrap_or(1).clamp(1, 16);
    let flip_sign = if flip { -1.0 } else { 1.0 };
    let amp = 0.5 * 2.1 * s * zs * flip_sign;
    let half_span = 0.5 * 1.125 * s * zs;

    let mut out = Vec::new();
    let seg_count = if curve.is_closed {
        curve.pts.len()
    } else {
        curve.pts.len() - 1
    };
    for i in 0..seg_count {
        let a = curve.pts[i].pt;
        let b = curve.pts[(i + 1) % curve.pts.len()].pt;
        validate_aec_pt3(a)?;
        validate_aec_pt3(b)?;
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy);
        if len <= 1.0e-6 {
            continue;
        }
        let z = 0.5 * (a[2] + b[2]);
        let has_zigzag = seg_types.get(i).copied().unwrap_or(1) == 1;
        let total_zig_span = (zc as f64) * 2.0 * half_span;
        if !has_zigzag || len <= total_zig_span * 1.1 {
            out.push(make_line(common, [a[0], a[1]], [b[0], b[1]], z));
            continue;
        }

        let ux = dx / len;
        let uy = dy / len;
        let nx = -uy;
        let ny = ux;
        let start_s = 0.5 * (len - total_zig_span);
        let mut cursor = [a[0], a[1]];
        let first_pt = [a[0] + ux * start_s, a[1] + uy * start_s];
        out.push(make_line(common, cursor, first_pt, z));
        cursor = first_pt;

        for k in 0..zc {
            let base_s = start_s + (k as f64) * 2.0 * half_span;
            let p_peak = [
                a[0] + ux * (base_s + 0.5 * half_span) + nx * amp,
                a[1] + uy * (base_s + 0.5 * half_span) + ny * amp,
            ];
            let p_valley = [
                a[0] + ux * (base_s + 1.5 * half_span) - nx * amp,
                a[1] + uy * (base_s + 1.5 * half_span) - ny * amp,
            ];
            let p_end = [
                a[0] + ux * (base_s + 2.0 * half_span),
                a[1] + uy * (base_s + 2.0 * half_span),
            ];
            out.push(make_line(common, cursor, p_peak, z));
            out.push(make_line(common, p_peak, p_valley, z));
            out.push(make_line(common, p_valley, p_end, z));
            cursor = p_end;
        }
        out.push(make_line(common, cursor, [b[0], b[1]], z));
    }

    if out.is_empty() {
        Ok(StandardDecodeOutcome::EmptyBySpec)
    } else {
        Ok(StandardDecodeOutcome::Handled(out))
    }
}

/// 25. `StandardAecClassKind::IndexPointer`
pub fn parse_std_index_pointer(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let sb = StandardSymbBase::read(r)?;
    let v = r.read_rc()?;
    if v > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let _ptr_type = r.read_rc()?;
    let tip_pt = r.read_3bd()?;
    let elbow_pt = r.read_3bd()?;
    let circle_r_mm = r.read_bd()?;
    let signed_arm_mm = r.read_bd()?;
    let _extra_len_mm = r.read_bd()?;
    let top_text = r.read_t()?;
    let bot_text = r.read_t()?;
    let _ring_w_mm = r.read_bd()?;
    let text_style_id = r.read_h();
    let _circle_style = r.read_rc()?;
    let n_circles = usize::from(r.read_rc()?);
    if n_circles > MAX_INDEX_CIRCLES {
        return Err(AecError::InvalidCount(n_circles));
    }
    let mut circles = Vec::with_capacity(n_circles);
    for _ in 0..n_circles {
        let up = r.read_t()?;
        let lo = r.read_t()?;
        circles.push((up, lo));
    }

    validate_aec_pt3(tip_pt)?;
    validate_aec_pt3(elbow_pt)?;
    let s = sb.effective_scale();
    let rad = if circle_r_mm.is_finite() && circle_r_mm > 0.1 {
        circle_r_mm * s
    } else {
        4.5 * s
    };
    let arm_len = if signed_arm_mm.is_finite() && signed_arm_mm.abs() > 0.1 {
        signed_arm_mm * s
    } else {
        12.0 * s
    };
    let z = elbow_pt[2];
    let dir_x = if arm_len >= 0.0 { 1.0 } else { -1.0 };
    let shelf_end = [elbow_pt[0] + arm_len, elbow_pt[1]];

    let mut out = vec![
        make_line(
            common,
            [tip_pt[0], tip_pt[1]],
            [elbow_pt[0], elbow_pt[1]],
            z,
        ),
        make_circle(common, tip_pt, (0.2 * rad).max(1.0)),
        make_line(common, [elbow_pt[0], elbow_pt[1]], shelf_end, z),
    ];

    let style = resolve_style_name(
        doc,
        if text_style_id != 0 {
            text_style_id
        } else {
            sb.style_id1
        },
    );
    let th = (rad * 0.55).max(1.0);
    for (idx, (up, lo)) in circles.into_iter().enumerate() {
        let cx = shelf_end[0] + dir_x * (rad + (idx as f64) * 2.0 * rad);
        let c = [cx, shelf_end[1], z];
        out.push(make_circle(common, c, rad));
        out.push(make_line(common, [cx - rad, c[1]], [cx + rad, c[1]], z));
        if !up.trim().is_empty() {
            out.push(make_text(
                common,
                [cx, c[1] + 0.45 * rad, z],
                th,
                0.0,
                0.7,
                1,
                2,
                style.clone(),
                up.trim().to_string(),
            ));
        }
        if !lo.trim().is_empty() {
            out.push(make_text(
                common,
                [cx, c[1] - 0.45 * rad, z],
                th,
                0.0,
                0.7,
                1,
                2,
                style.clone(),
                lo.trim().to_string(),
            ));
        }
    }

    let mid_x = 0.5 * (elbow_pt[0] + shelf_end[0]);
    if !top_text.trim().is_empty() {
        out.push(make_text(
            common,
            [mid_x, elbow_pt[1] + 0.35 * th, z],
            th,
            0.0,
            0.7,
            1,
            1,
            style.clone(),
            top_text.trim().to_string(),
        ));
    }
    if !bot_text.trim().is_empty() {
        out.push(make_text(
            common,
            [mid_x, elbow_pt[1] - 0.35 * th, z],
            th,
            0.0,
            0.7,
            1,
            3,
            style,
            bot_text.trim().to_string(),
        ));
    }

    Ok(StandardDecodeOutcome::Handled(out))
}

/// 26. `StandardAecClassKind::LineStair`
pub fn parse_std_line_stair(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
) -> Result<StandardDecodeOutcome, AecError> {
    let sb = StandardStairBase::read(r)?;
    let l_ver = r.read_rc()?;
    if l_ver > 0 {
        return Err(AecError::UnsupportedVersion(u16::from(l_ver)));
    }
    let tread_w = r.read_bd()?;
    let stair_w = r.read_bd()?;
    let origin_pt = r.read_3bd()?;
    let rotation = r.read_bd()?;
    let skew_angle = r.read_bd()?;

    validate_aec_pt3(origin_pt)?;
    validate_aec_dim(tread_w)?;
    validate_aec_dim(stair_w)?;
    let steps = usize::from(sb.step_count).clamp(1, MAX_STAIR_STEPS);
    let tw = if tread_w.is_finite() && tread_w > 10.0 {
        tread_w
    } else {
        260.0
    };
    let sw = if stair_w.is_finite() && stair_w > 50.0 {
        stair_w
    } else {
        1200.0
    };
    let total_len = (steps as f64) * tw;
    let rot = if rotation.is_finite() { rotation } else { 0.0 };
    let skew = if skew_angle.is_finite() {
        skew_angle.tan().clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let (sr, cr) = rot.sin_cos();
    let z = origin_pt[2];
    let to_wcs = |lx: f64, ly: f64| -> [f64; 2] {
        let sx = lx + skew * ly;
        [
            origin_pt[0] + cr * sx - sr * ly,
            origin_pt[1] + sr * sx + cr * ly,
        ]
    };

    let mut out = vec![
        make_line(common, to_wcs(0.0, 0.0), to_wcs(total_len, 0.0), z),
        make_line(common, to_wcs(0.0, sw), to_wcs(total_len, sw), z),
    ];
    for i in 0..=steps {
        let x = (i as f64) * tw;
        out.push(make_line(common, to_wcs(x, 0.0), to_wcs(x, sw), z));
    }
    if (sb.stair_flags & 0x02) != 0 {
        let r1 = if sb.cut_ratio1.is_finite() && sb.cut_ratio1 > 0.05 && sb.cut_ratio1 < 0.95 {
            sb.cut_ratio1
        } else {
            0.4
        };
        let r2 = if sb.cut_ratio2.is_finite() && sb.cut_ratio2 > 0.05 && sb.cut_ratio2 < 0.95 {
            sb.cut_ratio2
        } else {
            0.6
        };
        let gap = 1.2 * sb.entity.scale;
        out.push(make_line(
            common,
            to_wcs(r1 * total_len, 0.0),
            to_wcs(r2 * total_len, sw),
            z,
        ));
        out.push(make_line(
            common,
            to_wcs(r1 * total_len + gap, 0.0),
            to_wcs(r2 * total_len + gap, sw),
            z,
        ));
    }

    Ok(StandardDecodeOutcome::Handled(out))
}

/// 27. `StandardAecClassKind::SectionMark`
pub fn parse_std_section_mark(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let sb = StandardSymbBase::read(r)?;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let view_angle = r.read_bd()?;
    let show_both_ends = r.read_b()?;
    let label = r.read_t()?;
    let label_pos1 = r.read_3bd()?;
    let label_pos2 = r.read_3bd()?;
    let curve = r.read_curve2d()?;
    let (show_connect_line, extra_style_id) = if v > 0 {
        let _extra_text = r.read_t()?;
        let _extra_text_h = r.read_bd()?;
        let conn = r.read_b()?;
        let _section_type = r.read_rc()?;
        let _ep1 = r.read_3bd()?;
        let _ep2 = r.read_3bd()?;
        let es = r.read_h();
        (conn, es)
    } else {
        (false, 0)
    };

    if curve.pts.len() < 2 {
        return Ok(StandardDecodeOutcome::EmptyBySpec);
    }

    let p0 = curve.pts[0].pt;
    let p1 = curve.pts[curve.pts.len() - 1].pt;
    validate_aec_pt3(p0)?;
    validate_aec_pt3(p1)?;
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy);
    if len <= 1.0e-6 {
        return Ok(StandardDecodeOutcome::EmptyBySpec);
    }
    let ux = dx / len;
    let uy = dy / len;
    let va = if view_angle.is_finite() {
        view_angle
    } else {
        uy.atan2(ux) + FRAC_PI_2
    };
    let (vs, vc) = va.sin_cos();
    let s = sb.effective_scale();
    let bar_len = 10.0 * s;
    let tick_len = 6.0 * s;
    let z = p0[2];

    let mut out = vec![
        // Start section bar + view-direction tick
        make_line(
            common,
            [p0[0], p0[1]],
            [p0[0] + ux * bar_len, p0[1] + uy * bar_len],
            z,
        ),
        make_line(
            common,
            [p0[0], p0[1]],
            [p0[0] + vc * tick_len, p0[1] + vs * tick_len],
            z,
        ),
        // End section bar + view-direction tick
        make_line(
            common,
            [p1[0], p1[1]],
            [p1[0] - ux * bar_len, p1[1] - uy * bar_len],
            z,
        ),
        make_line(
            common,
            [p1[0], p1[1]],
            [p1[0] + vc * tick_len, p1[1] + vs * tick_len],
            z,
        ),
    ];

    if show_connect_line {
        for pair in curve.pts.windows(2) {
            out.push(make_line(
                common,
                [pair[0].pt[0], pair[0].pt[1]],
                [pair[1].pt[0], pair[1].pt[1]],
                z,
            ));
        }
    }

    let style = resolve_style_name(
        doc,
        if extra_style_id != 0 {
            extra_style_id
        } else {
            sb.style_id1
        },
    );
    let th = 4.0 * s;
    if !label.trim().is_empty() {
        validate_aec_pt3(label_pos1)?;
        out.push(make_text(
            common,
            label_pos1,
            th,
            0.0,
            0.7,
            1,
            2,
            style.clone(),
            label.trim().to_string(),
        ));
        if show_both_ends {
            validate_aec_pt3(label_pos2)?;
            out.push(make_text(
                common,
                label_pos2,
                th,
                0.0,
                0.7,
                1,
                2,
                style,
                label.trim().to_string(),
            ));
        }
    }

    Ok(StandardDecodeOutcome::Handled(out))
}

/// 28. `StandardAecClassKind::PromptSymbol`
pub fn parse_std_prompt_symbol(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let sb = StandardSymbBase::read(r)?;
    let v = r.read_rc()?;
    if v > 1 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let width_mm = r.read_bd()?;
    let height_mm = r.read_bd()?;
    let rotation = r.read_bd()?;
    let text = r.read_t()?;
    let _sym_type = r.read_rc()?;
    let center = r.read_3bd()?;
    if v > 0 {
        let _count = r.read_bl()?;
    }

    validate_aec_pt3(center)?;
    let s = sb.effective_scale();
    let hw = 0.5
        * if width_mm.is_finite() && width_mm > 0.1 {
            width_mm * s
        } else {
            6.0 * s
        };
    let hh = 0.5
        * if height_mm.is_finite() && height_mm > 0.1 {
            height_mm * s
        } else {
            6.0 * s
        };
    let rot = if rotation.is_finite() { rotation } else { 0.0 };
    let (sr, cr) = rot.sin_cos();
    let z = center[2];
    let to_wcs = |lx: f64, ly: f64| -> [f64; 2] {
        [center[0] + cr * lx - sr * ly, center[1] + sr * lx + cr * ly]
    };

    let c0 = to_wcs(-hw, -hh);
    let c1 = to_wcs(hw, -hh);
    let c2 = to_wcs(hw, hh);
    let c3 = to_wcs(-hw, hh);
    let mut out = vec![
        make_line(common, c0, c1, z),
        make_line(common, c1, c2, z),
        make_line(common, c2, c3, z),
        make_line(common, c3, c0, z),
        // Diagonal X cross
        make_line(common, c0, c2, z),
        make_line(common, c1, c3, z),
    ];

    if !text.trim().is_empty() {
        let tp = to_wcs(hw + 1.5 * s, 0.0);
        out.push(make_text(
            common,
            [tp[0], tp[1], z],
            (2.8 * s).max(1.0),
            upright_angle(rot),
            0.7,
            0,
            2,
            resolve_style_name(doc, sb.style_id1),
            text.trim().to_string(),
        ));
    }

    Ok(StandardDecodeOutcome::Handled(out))
}

/// 29. `StandardAecClassKind::NorthThumb`
pub fn parse_std_north_thumb(
    r: &mut StandardOdaReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<StandardDecodeOutcome, AecError> {
    let sb = StandardSymbBase::read(r)?;
    let v = r.read_rc()?;
    if v > 2 {
        return Err(AecError::UnsupportedVersion(u16::from(v)));
    }
    let center = r.read_3bd()?;
    let radius_mm = r.read_bd()?;
    let angle = r.read_bd()?;
    let text_spec = if v == 0 {
        let pt = r.read_3bd()?;
        (Some(pt), 0.0, 0.0)
    } else {
        let dist_mm = r.read_bd()?;
        let t_ang = r.read_bd()?;
        (None, dist_mm, t_ang)
    };
    let label = r.read_t()?;

    validate_aec_pt3(center)?;
    let s = sb.effective_scale();
    let rad = if radius_mm.is_finite() && radius_mm > 0.1 {
        radius_mm * s
    } else {
        12.0 * s
    };
    let ang = if angle.is_finite() { angle } else { FRAC_PI_2 };
    let (sa, ca) = ang.sin_cos();
    let nx = -sa;
    let ny = ca;
    let z = center[2];

    let apex = [center[0] + ca * rad, center[1] + sa * rad];
    let base_mid = [center[0] - ca * rad, center[1] - sa * rad];
    let half_base = 0.25 * rad;
    let base_l = [base_mid[0] + nx * half_base, base_mid[1] + ny * half_base];
    let base_r = [base_mid[0] - nx * half_base, base_mid[1] - ny * half_base];

    let mut out = vec![
        make_circle(common, center, rad),
        make_line(common, apex, base_l, z),
        make_line(common, apex, base_r, z),
        make_line(common, base_l, base_r, z),
        CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Hatch {
                is_solid: true,
                hatch_style: 0,
                elevation: z,
                pattern_name: "SOLID".to_string(),
                loops: vec![CadHatchLoop {
                    closed: true,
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
                }],
                def_lines: Vec::new(),
            },
        },
    ];

    let lbl = if label.trim().is_empty() {
        "N"
    } else {
        label.trim()
    };
    let text_pos = if let Some(pt) = text_spec.0 {
        validate_aec_pt3(pt)?;
        pt
    } else {
        let dist = if text_spec.1.is_finite() && text_spec.1 > 0.1 {
            text_spec.1 * s
        } else {
            1.35 * rad
        };
        let ta = if text_spec.2.is_finite() {
            text_spec.2
        } else {
            ang
        };
        let (ts, tc) = ta.sin_cos();
        [center[0] + tc * dist, center[1] + ts * dist, z]
    };
    out.push(make_text(
        common,
        text_pos,
        (0.45 * rad).max(1.0),
        0.0,
        0.7,
        1,
        2,
        resolve_style_name(doc, sb.style_id1),
        lbl.to_string(),
    ));

    validate_aec_entities(&out)?;
    Ok(StandardDecodeOutcome::Handled(out))
}
