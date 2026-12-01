//! Analytic geometry extraction helpers for `ARC0`, `SEG0`, and `RNG0`/`RNL0`/`RNV0`.

use std::f64::consts::{PI, TAU};
use xcad_dwg_sandbox::CadPolylineVertex;

/// Result of testing a local 2D circular arc under an affine/projected transform `map_fn`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ConformalArc {
    pub center_out: [f64; 2],
    pub radius_out: f64,
    pub start_angle_rad: f64,
    pub sweep_angle_rad: f64,
    pub is_full_circle: bool,
}

/// Evaluates the $2\times 2$ linear Jacobian of `map_fn` at `center` along orthonormal local basis
/// `(e1, e2)`. Returns `Some(ConformalArc)` iff the transform preserves exact circularity
/// (including mirrored blocks with $\det \mathbf{J} < 0$, where sweep sign flips by $\sigma = \operatorname{sign}(\det \mathbf{J})$).
#[allow(clippy::too_many_arguments)]
pub(crate) fn extract_conformal_arc<F>(
    center: [f64; 2],
    e1: [f64; 2],
    e2: [f64; 2],
    radius: f64,
    start_angle_rad: f64,
    sweep_angle_rad: f64,
    is_full_circle: bool,
    map_fn: &F,
) -> Option<ConformalArc>
where
    F: Fn([f64; 2]) -> [f64; 2],
{
    if !radius.is_finite()
        || radius <= 1.0e-9
        || !start_angle_rad.is_finite()
        || !sweep_angle_rad.is_finite()
        || sweep_angle_rad.abs() <= 1.0e-12
    {
        return None;
    }

    let c_out = map_fn(center);
    let p1 = map_fn([center[0] + e1[0], center[1] + e1[1]]);
    let p2 = map_fn([center[0] + e2[0], center[1] + e2[1]]);
    if !c_out[0].is_finite()
        || !c_out[1].is_finite()
        || !p1[0].is_finite()
        || !p1[1].is_finite()
        || !p2[0].is_finite()
        || !p2[1].is_finite()
    {
        return None;
    }

    let j1 = [p1[0] - c_out[0], p1[1] - c_out[1]];
    let j2 = [p2[0] - c_out[0], p2[1] - c_out[1]];
    let l1 = j1[0].hypot(j1[1]);
    let l2 = j2[0].hypot(j2[1]);
    if l1 <= 1.0e-9 || l2 <= 1.0e-9 {
        return None;
    }
    if (l1 - l2).abs() > 1.0e-6 * l1.max(l2) {
        return None;
    }
    let dot = j1[0] * j2[0] + j1[1] * j2[1];
    if dot.abs() > 1.0e-6 * l1 * l2 {
        return None;
    }

    let radius_out = 0.5 * (l1 + l2) * radius;
    if !radius_out.is_finite() || radius_out <= 1.0e-9 {
        return None;
    }

    let (sin0, cos0) = start_angle_rad.sin_cos();
    let d0 = [cos0 * j1[0] + sin0 * j2[0], cos0 * j1[1] + sin0 * j2[1]];
    let mut start_out = d0[1].atan2(d0[0]).rem_euclid(TAU);
    if start_out >= TAU || start_out < 0.0 || !start_out.is_finite() {
        start_out = 0.0;
    }

    let det = j1[0] * j2[1] - j1[1] * j2[0];
    let sigma = if det < 0.0 { -1.0 } else { 1.0 };
    let sweep_clamped = if is_full_circle {
        TAU
    } else {
        sweep_angle_rad.clamp(-TAU, TAU)
    };
    let sweep_out = sigma * sweep_clamped;
    if !sweep_out.is_finite() || sweep_out == 0.0 || sweep_out.abs() > TAU + 1.0e-12 {
        return None;
    }

    Some(ConformalArc {
        center_out: c_out,
        radius_out,
        start_angle_rad: start_out,
        sweep_angle_rad: sweep_out,
        is_full_circle,
    })
}

/// Computes local OCS arc parameters `(center, radius, start_angle_rad, sweep_angle_rad)`
/// for a bulged `LWPOLYLINE` edge `(a -> b)`. Returns `None` for straight or degenerate edges.
pub(crate) fn bulge_arc_params(
    a: CadPolylineVertex,
    b: CadPolylineVertex,
) -> Option<([f64; 2], f64, f64, f64)> {
    if !a.bulge.is_finite() || a.bulge.abs() <= 1.0e-5 {
        return None;
    }
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let chord = dx.hypot(dy);
    if chord <= 1.0e-9 {
        return None;
    }
    let theta = 4.0 * a.bulge.atan();
    let half_sin = (theta * 0.5).sin();
    if half_sin.abs() <= 1.0e-9 {
        return None;
    }
    let radius = (chord * 0.5 / half_sin).abs();
    let mid_x = 0.5 * (a.x + b.x);
    let mid_y = 0.5 * (a.y + b.y);
    let sag = chord * 0.5 / (theta * 0.5).tan();
    let cx = mid_x + (-dy / chord) * sag;
    let cy = mid_y + (dx / chord) * sag;
    let start_a = (a.y - cy).atan2(a.x - cx);
    if !cx.is_finite() || !cy.is_finite() || !radius.is_finite() || !start_a.is_finite() {
        return None;
    }
    Some(([cx, cy], radius, start_a, theta))
}

/// 8-point Gauss-Legendre quadrature nodes and weights on `[-1, 1]`.
const GL8_NODES: [f64; 8] = [
    -0.960_289_856_497_536_3,
    -0.796_666_477_413_626_7,
    -0.525_532_409_916_329,
    -0.183_434_642_495_649_8,
    0.183_434_642_495_649_8,
    0.525_532_409_916_329,
    0.796_666_477_413_626_7,
    0.960_289_856_497_536_3,
];
const GL8_WEIGHTS: [f64; 8] = [
    0.101_228_536_290_376_26,
    0.222_381_034_453_374_48,
    0.313_706_645_877_887_3,
    0.362_683_783_378_362,
    0.362_683_783_378_362,
    0.313_706_645_877_887_3,
    0.222_381_034_453_374_48,
    0.101_228_536_290_376_26,
];

fn ellipse_speed(u: [f64; 2], v: [f64; 2], t: f64) -> f64 {
    let (s, c) = t.sin_cos();
    let dx = -u[0] * s + v[0] * c;
    let dy = -u[1] * s + v[1] * c;
    dx.hypot(dy)
}

fn gl8_integrate_ellipse(u: [f64; 2], v: [f64; 2], a: f64, b: f64) -> f64 {
    let mid = 0.5 * (a + b);
    let half = 0.5 * (b - a);
    let mut sum = 0.0;
    for i in 0..8 {
        let t = mid + half * GL8_NODES[i];
        sum += GL8_WEIGHTS[i] * ellipse_speed(u, v, t);
    }
    half * sum
}

fn adaptive_ellipse_arc_len(
    u: [f64; 2],
    v: [f64; 2],
    a: f64,
    b: f64,
    whole: f64,
    depth: u8,
) -> f64 {
    let mid = 0.5 * (a + b);
    let left = gl8_integrate_ellipse(u, v, a, mid);
    let right = gl8_integrate_ellipse(u, v, mid, b);
    let refined = left + right;
    if depth == 0 || (refined - whole).abs() <= 1.0e-11 * refined.abs().max(1.0) {
        refined
    } else {
        adaptive_ellipse_arc_len(u, v, a, mid, left, depth - 1)
            + adaptive_ellipse_arc_len(u, v, mid, b, right, depth - 1)
    }
}

/// Computes exact `(area, perimeter)` of an ellipse parameterized by `c + u cos(t) + v sin(t)`.
pub(crate) fn ellipse_area_and_perimeter(u: [f64; 2], v: [f64; 2]) -> (f64, f64) {
    let area = PI * (u[0] * v[1] - u[1] * v[0]).abs();
    let half_whole = gl8_integrate_ellipse(u, v, 0.0, PI);
    let half_perim = adaptive_ellipse_arc_len(u, v, 0.0, PI, half_whole, 8);
    (area, 2.0 * half_perim)
}

/// Strips a duplicate closing vertex (if identical to vertex 0) and consecutive near-duplicate vertices.
pub(crate) fn clean_closed_loop(pts: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for &p in pts {
        if !p[0].is_finite() || !p[1].is_finite() {
            continue;
        }
        if let Some(&prev) = out.last() {
            if (p[0] - prev[0]).abs() <= 1.0e-9 && (p[1] - prev[1]).abs() <= 1.0e-9 {
                continue;
            }
        }
        out.push(p);
    }
    while out.len() >= 2 {
        let first = out[0];
        let last = out[out.len() - 1];
        if (last[0] - first[0]).abs() <= 1.0e-9 && (last[1] - first[1]).abs() <= 1.0e-9 {
            out.pop();
        } else {
            break;
        }
    }
    out
}

/// Computes `(signed_area, perimeter, centroid, bbox)` for a single closed polygon ring
/// using origin-shifted double-precision shoelace arithmetic for geodetic stability.
pub(crate) fn loop_metrics(pts: &[[f64; 2]]) -> (f64, f64, [f64; 2], [f64; 4]) {
    let n = pts.len();
    if n < 3 {
        return (0.0, 0.0, [0.0, 0.0], [0.0; 4]);
    }
    let ref_p = pts[0];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut area2 = 0.0f64;
    let mut cx_acc = 0.0f64;
    let mut cy_acc = 0.0f64;
    let mut perim = 0.0f64;

    for i in 0..n {
        let p0 = pts[i];
        let p1 = pts[(i + 1) % n];
        min_x = min_x.min(p0[0]);
        min_y = min_y.min(p0[1]);
        max_x = max_x.max(p0[0]);
        max_y = max_y.max(p0[1]);

        let x0 = p0[0] - ref_p[0];
        let y0 = p0[1] - ref_p[1];
        let x1 = p1[0] - ref_p[0];
        let y1 = p1[1] - ref_p[1];
        let cross = x0 * y1 - x1 * y0;
        area2 += cross;
        cx_acc += (x0 + x1) * cross;
        cy_acc += (y0 + y1) * cross;
        perim += (x1 - x0).hypot(y1 - y0);
    }

    let signed_area = 0.5 * area2;
    let centroid = if area2.abs() > 1.0e-12 {
        [
            ref_p[0] + cx_acc / (3.0 * area2),
            ref_p[1] + cy_acc / (3.0 * area2),
        ]
    } else {
        [0.5 * (min_x + max_x), 0.5 * (min_y + max_y)]
    };
    (signed_area, perim, centroid, [min_x, min_y, max_x, max_y])
}

/// Computes exact `(area_f64, perimeter_f64, centroid_out, bbox_out)` for a closed `LWPOLYLINE`,
/// applying conformal circular-segment area & arc-length corrections when `map_ocs` is conformal.
pub(crate) fn closed_lwpolyline_metrics<F>(
    vertices: &[CadPolylineVertex],
    tess_loop: &[[f64; 2]],
    map_ocs: &F,
) -> Option<(f64, f64, [f64; 2], [f64; 4])>
where
    F: Fn([f64; 2]) -> [f64; 2],
{
    if vertices.len() < 2 || tess_loop.len() < 3 {
        return None;
    }
    let (tess_area, tess_perim, centroid, bbox) = loop_metrics(tess_loop);

    // Check if `map_ocs` is conformal using the 2x2 Jacobian at vertex 0.
    let v0 = [vertices[0].x, vertices[0].y];
    let c0 = map_ocs(v0);
    let p1 = map_ocs([v0[0] + 1.0, v0[1]]);
    let p2 = map_ocs([v0[0], v0[1] + 1.0]);
    let j1 = [p1[0] - c0[0], p1[1] - c0[1]];
    let j2 = [p2[0] - c0[0], p2[1] - c0[1]];
    let l1 = j1[0].hypot(j1[1]);
    let l2 = j2[0].hypot(j2[1]);
    let is_conformal = l1 > 1.0e-9
        && l2 > 1.0e-9
        && (l1 - l2).abs() <= 1.0e-6 * l1.max(l2)
        && (j1[0] * j2[0] + j1[1] * j2[1]).abs() <= 1.0e-6 * l1 * l2;

    if !is_conformal {
        let a = tess_area.abs();
        return if a > 1.0e-12 {
            Some((a, tess_perim, centroid, bbox))
        } else {
            None
        };
    }

    let scale = 0.5 * (l1 + l2);
    let det = j1[0] * j2[1] - j1[1] * j2[0];
    let n = vertices.len();
    let out_verts: Vec<[f64; 2]> = vertices.iter().map(|v| map_ocs([v.x, v.y])).collect();
    let ref_p = out_verts[0];
    let mut chord_area2 = 0.0f64;
    let mut bulge_area = 0.0f64;
    let mut total_perim = 0.0f64;

    for i in 0..n {
        let a = vertices[i];
        let b = vertices[(i + 1) % n];
        let oa = out_verts[i];
        let ob = out_verts[(i + 1) % n];
        let x0 = oa[0] - ref_p[0];
        let y0 = oa[1] - ref_p[1];
        let x1 = ob[0] - ref_p[0];
        let y1 = ob[1] - ref_p[1];
        chord_area2 += x0 * y1 - x1 * y0;

        if let Some((_, r_ocs, _, theta)) = bulge_arc_params(a, b) {
            total_perim += scale * r_ocs * theta.abs();
            bulge_area += 0.5 * det * r_ocs * r_ocs * (theta - theta.sin());
        } else {
            total_perim += (x1 - x0).hypot(y1 - y0);
        }
    }

    let exact_area = (0.5 * chord_area2 + bulge_area).abs();
    if exact_area > 1.0e-12 && exact_area.is_finite() && total_perim.is_finite() {
        Some((exact_area, total_perim, centroid, bbox))
    } else {
        None
    }
}

pub(crate) type HatchShapesMetrics = (f64, f64, [f64; 2], [f64; 4], Vec<Vec<[f64; 2]>>, bool);

/// Computes exact net area, perimeter, centroid, bbox, flat loop list, and `has_holes` flag
/// from `normalize_hatch_shapes_styled` output (already filtered for `hatch_style` `0/1/2`).
pub(crate) fn hatch_shapes_metrics(shapes: &[Vec<Vec<[f64; 2]>>]) -> Option<HatchShapesMetrics> {
    let mut net_area = 0.0f64;
    let mut total_perim = 0.0f64;
    let mut cx_num = 0.0f64;
    let mut cy_num = 0.0f64;
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut all_loops: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut has_holes = false;

    for shape in shapes {
        if shape.is_empty() {
            continue;
        }
        if shape.len() > 1 {
            has_holes = true;
        }
        for (idx, raw_lp) in shape.iter().enumerate() {
            let lp = clean_closed_loop(raw_lp);
            if lp.len() < 3 {
                continue;
            }
            let (signed_a, perim, centroid, bbox) = loop_metrics(&lp);
            let abs_a = signed_a.abs();
            let sign = if idx == 0 { 1.0 } else { -1.0 };
            net_area += sign * abs_a;
            total_perim += perim;
            cx_num += sign * abs_a * centroid[0];
            cy_num += sign * abs_a * centroid[1];
            min_x = min_x.min(bbox[0]);
            min_y = min_y.min(bbox[1]);
            max_x = max_x.max(bbox[2]);
            max_y = max_y.max(bbox[3]);
            all_loops.push(lp);
        }
    }

    if all_loops.is_empty() || !min_x.is_finite() {
        return None;
    }
    let final_area = net_area.max(0.0);
    let centroid = if final_area > 1.0e-12 {
        [cx_num / final_area, cy_num / final_area]
    } else {
        [0.5 * (min_x + max_x), 0.5 * (min_y + max_y)]
    };
    Some((
        final_area,
        total_perim,
        centroid,
        [min_x, min_y, max_x, max_y],
        all_loops,
        has_holes,
    ))
}
