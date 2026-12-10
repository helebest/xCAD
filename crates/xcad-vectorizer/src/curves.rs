//! World-scale adaptive curve tessellation helpers.
//!
//! - `$INSUNITS` (`0..=24`) drawing-unit to physical millimeter scaling.
//! - Sagitta-driven `CIRCLE` / `ARC` / `ELLIPSE` step counts (`0.05 mm`) with exact quadrant
//!   alignment (closed curves snap to multiples of `4`, open arcs to even counts).
//! - NURBS finite-chord convex-hull profiles, the physical-mm `SPLINE` decision table, exact
//!   left-limit end sampling, and collinear relay-point coalescing.

use core::f64::consts::PI;

/// Physical millimeter sagitta tolerance for circles, arcs, and ellipses.
pub(crate) const ARC_SAGITTA_MM: f64 = 0.05;

/// Resolves DXF/DWG `$INSUNITS` to millimeters per drawing unit (`0` / `4` / unknown -> `1.0`).
#[must_use]
pub(crate) fn resolve_insunits_to_mm(ins_units: u16) -> f64 {
    let v = xcad_core::insunits_to_mm(ins_units, 1, None);
    if v.is_finite() && v > 0.0 {
        v
    } else {
        1.0
    }
}

/// Aligns a raw step count: closed curves `>= 8` round up to multiples of `4` (exact quadrant
/// vertices); every other odd count rounds up to the next even number.
fn align_arc_steps(n: usize, closed: bool) -> usize {
    if closed && n >= 8 {
        n.div_ceil(4) * 4
    } else if n % 2 == 1 {
        n + 1
    } else {
        n
    }
}

/// Largest aligned step count not exceeding `max_segs` (never below `n_min`).
fn cap_aligned_steps(max_segs: usize, closed: bool, n_min: usize) -> usize {
    let capped = if closed && max_segs >= 8 {
        max_segs / 4 * 4
    } else {
        max_segs & !1
    };
    capped.max(n_min)
}

/// Computes the sagitta-driven step count for a circular (or ellipse max-axis) arc of output
/// radius `r_out` sweeping `sweep` radians, where `unit_to_mm` converts output units to mm.
///
/// `n = max(n_min, ceil(|sweep| / (2 * acos(1 - min(0.5, max(0.05 / R_mm, rel_floor))))))`,
/// `n_min = 6` (closed) or `2` (open) raised to `min_floor`, then quadrant/even alignment and an
/// aligned `max_segs` safety cap. `rel_floor` is the legacy relative sagitta floor (`sagitta >=
/// rel_floor * R`; `5e-4` Model / `4e-3` Paper viewport) so large radii never exceed the legacy
/// step count, and `min_floor` keeps tiny curves smooth when zoomed.
#[must_use]
pub(crate) fn adaptive_arc_segments(
    r_out: f64,
    sweep: f64,
    closed: bool,
    unit_to_mm: f64,
    max_segs: usize,
    min_floor: usize,
    rel_floor: f64,
) -> usize {
    let n_min = (if closed { 6 } else { 2 }).max(min_floor);
    let r_mm = (r_out.abs() * unit_to_mm).max(1.0e-6);
    let ratio = (ARC_SAGITTA_MM / r_mm).max(rel_floor).min(0.5);
    let d_theta = 2.0 * (1.0 - ratio).acos();
    let sw = sweep.abs();
    let raw = if d_theta.is_finite() && d_theta > 1.0e-12 && sw.is_finite() {
        (sw / d_theta).ceil().min(1.0e6)
    } else {
        n_min as f64
    };
    let n = align_arc_steps((raw as usize).max(n_min), closed);
    if n > max_segs {
        cap_aligned_steps(max_segs, closed, n_min)
    } else {
        n
    }
}

/// Lifts the step count of a partially `XCLIP`-clipped curve (whose analytic `ARC0` record is
/// suppressed) to `min(72, ceil(|sweep| / 5 deg))` so narrow clip caps stay faithful.
#[must_use]
pub(crate) fn lift_partial_clip_steps(n: usize, sweep: f64) -> usize {
    let lifted = (sweep.abs() / (PI / 36.0)).ceil();
    let lifted = if lifted.is_finite() {
        (lifted as usize).min(72)
    } else {
        0
    };
    n.max(lifted)
}

/// Uniform circular arc tessellation with an exact segment count.
#[must_use]
pub(crate) fn tessellate_arc_n(
    center: [f64; 2],
    radius: f64,
    start_angle: f64,
    sweep: f64,
    segs: usize,
) -> Vec<[f64; 2]> {
    let r = radius.abs();
    if r <= 1.0e-12 || !sweep.is_finite() || sweep.abs() <= 1.0e-12 || segs == 0 {
        return Vec::new();
    }
    let mut pts = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let a = start_angle + sweep * (i as f64) / (segs as f64);
        pts.push([center[0] + r * a.cos(), center[1] + r * a.sin()]);
    }
    pts
}

/// Uniform parametric ellipse tessellation with an exact segment count.
#[must_use]
pub(crate) fn tessellate_ellipse_n(
    center: [f64; 2],
    major: [f64; 2],
    ratio: f64,
    start_param: f64,
    sweep: f64,
    segs: usize,
) -> Vec<[f64; 2]> {
    let a = major[0].hypot(major[1]);
    if a <= 1.0e-12 || segs == 0 || !sweep.is_finite() {
        return Vec::new();
    }
    let b = (a * ratio.abs()).max(1.0e-12);
    let rot = major[1].atan2(major[0]);
    let (sin_r, cos_r) = rot.sin_cos();
    let mut pts = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let t = start_param + sweep * (i as f64) / (segs as f64);
        let lx = a * t.cos();
        let ly = b * t.sin();
        pts.push([
            center[0] + lx * cos_r - ly * sin_r,
            center[1] + lx * sin_r + ly * cos_r,
        ]);
    }
    pts
}

/// Maximum effective NURBS degree evaluated (bounds the fixed De Boor work array).
const MAX_SPLINE_DEGREE: usize = 15;

/// Read-only block-local NURBS profile used for world-scale adaptive spline tessellation.
///
/// `max_dev` is the finite-chord convex-hull sagitta bound: the maximum Euclidean distance from
/// the control points to the closed segment `[p0, p_last]` (immune to hairpin folds and closed
/// loops), which by Jensen's inequality bounds every curve point's deviation from that chord.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SplineLocalProfile {
    /// Effective degree `clamp(degree or 3, 1, n - 1)`.
    pub p: usize,
    /// Effective knot vector (input, or a constructed clamped uniform vector).
    pub knots: Vec<f64>,
    pub clamped: bool,
    /// Exact domain start `C(u_min)` (equals `P_0` when clamped).
    pub p0: [f64; 2],
    /// Exact domain end `C(u_max)` (equals `P_{n-1}` when clamped).
    pub p_last: [f64; 2],
    /// Control point farthest from `p0`.
    pub p_far: [f64; 2],
    pub poly_len: f64,
    pub chord_len: f64,
    pub max_dev: f64,
    pub closed: bool,
}

/// Spline emission plan selected by the physical-mm decision table.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SplinePlan {
    /// `L_w < 1e-4 mm` numerical dust.
    Skip,
    /// Degree-1 spline: the control polyline is the exact curve.
    ControlPolyline,
    /// Flat / micro spline: one exact chord.
    Single([f64; 2], [f64; 2]),
    /// Curved spline: `N` uniform parameter steps with exact left-limit end closure.
    Sampled(usize),
}

fn clamped_uniform_knots(n: usize, p: usize) -> Vec<f64> {
    let mut kv = Vec::with_capacity(n + p + 1);
    kv.extend(std::iter::repeat_n(0.0, p + 1));
    let spans = n - p;
    for i in 1..spans {
        kv.push(i as f64 / spans as f64);
    }
    kv.extend(std::iter::repeat_n(1.0, p + 1));
    kv
}

fn seg_dist_sq(q: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let vx = b[0] - a[0];
    let vy = b[1] - a[1];
    let len2 = vx * vx + vy * vy;
    let t = if len2 > 1.0e-18 {
        (((q[0] - a[0]) * vx + (q[1] - a[1]) * vy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = q[0] - (a[0] + t * vx);
    let dy = q[1] - (a[1] + t * vy);
    dx * dx + dy * dy
}

/// Rational De Boor evaluation at parameter `u`. Interior samples use the half-open span
/// `u in [u_k, u_{k+1})`; `at_end` selects the left-limit span (`u_k < u_max`) so the final
/// sample lands exactly on the domain end without a `1e-11` parameter gap.
/// Rational De Boor evaluation at parameter `u` given a known knot span index `k` (`p <= k < n`).
fn eval_nurbs_at_span(
    p: usize,
    knots: &[f64],
    ctrl: &[[f64; 4]],
    k: usize,
    u: f64,
) -> Option<[f64; 2]> {
    let mut d = [[0.0f64; 3]; MAX_SPLINE_DEGREE + 1];
    for (j, slot) in d.iter_mut().enumerate().take(p + 1) {
        let c = ctrl[k - p + j];
        let w = if c[3].is_finite() && c[3] > 1.0e-9 {
            c[3]
        } else {
            1.0
        };
        *slot = [c[0] * w, c[1] * w, w];
    }
    for r in 1..=p {
        for j in (r..=p).rev() {
            let i = k - p + j;
            let denom = knots[i + p + 1 - r] - knots[i];
            let alpha = if denom.abs() > 1.0e-12 {
                (u - knots[i]) / denom
            } else {
                0.0
            };
            for c in 0..3 {
                d[j][c] = (1.0 - alpha) * d[j - 1][c] + alpha * d[j][c];
            }
        }
    }
    let w = d[p][2];
    if !w.is_finite() || w.abs() <= 1.0e-12 {
        return None;
    }
    let pt = [d[p][0] / w, d[p][1] / w];
    (pt[0].is_finite() && pt[1].is_finite()).then_some(pt)
}

/// Rational De Boor evaluation at parameter `u`. Interior samples use the half-open span
/// `u in [u_k, u_{k+1})`; `at_end` selects the left-limit span (`u_k < u_max`) so the final
/// sample lands exactly on the domain end without a `1e-11` parameter gap.
pub(crate) fn eval_nurbs_at(
    p: usize,
    knots: &[f64],
    ctrl: &[[f64; 4]],
    u: f64,
    at_end: bool,
) -> Option<[f64; 2]> {
    let n = ctrl.len();
    if p == 0 || p > MAX_SPLINE_DEGREE || n <= p || knots.len() < n + p + 1 {
        return None;
    }
    let k = if at_end {
        let mut k = n - 1;
        while k > p && knots[k] >= u {
            k -= 1;
        }
        k
    } else {
        let mut k = p;
        while k < n - 1 && u >= knots[k + 1] {
            k += 1;
        }
        k
    };
    eval_nurbs_at_span(p, knots, ctrl, k, u)
}

/// Builds the block-local [`SplineLocalProfile`] (`None` for degenerate input or an empty
/// parameter domain, in which case callers fall back to the fit/control polyline).
#[must_use]
pub(crate) fn compute_spline_profile(
    degree: u16,
    closed: bool,
    knots: &[f64],
    ctrl: &[[f64; 4]],
) -> Option<SplineLocalProfile> {
    let n = ctrl.len();
    if n < 2 || ctrl.iter().any(|c| !c[0].is_finite() || !c[1].is_finite()) {
        return None;
    }
    let deg = if degree == 0 { 3 } else { usize::from(degree) };
    let p = deg.clamp(1, (n - 1).min(MAX_SPLINE_DEGREE));
    let need = n + p + 1;
    let kv = if knots.len() >= need
        && knots[..need].iter().all(|k| k.is_finite())
        && knots[..need].windows(2).all(|w| w[1] >= w[0])
    {
        knots[..need].to_vec()
    } else {
        clamped_uniform_knots(n, p)
    };
    let (u_min, u_max) = (kv[p], kv[n]);
    if u_max <= u_min || !(u_max - u_min).is_finite() {
        return None;
    }
    let clamped = (kv[0] - kv[p]).abs() <= 1.0e-12 && (kv[n] - kv[n + p]).abs() <= 1.0e-12;
    let pt = |i: usize| [ctrl[i][0], ctrl[i][1]];
    let (a, b) = if clamped {
        (pt(0), pt(n - 1))
    } else {
        (
            eval_nurbs_at(p, &kv, ctrl, u_min, false)?,
            eval_nurbs_at(p, &kv, ctrl, u_max, true)?,
        )
    };
    let mut poly_len = 0.0f64;
    for i in 1..n {
        let (q0, q1) = (pt(i - 1), pt(i));
        poly_len += (q1[0] - q0[0]).hypot(q1[1] - q0[1]);
    }
    let chord_len = (b[0] - a[0]).hypot(b[1] - a[1]);
    let dev_range = if clamped { 1..n - 1 } else { 0..n };
    let mut max_dev_sq = 0.0f64;
    for i in dev_range {
        let d2 = if chord_len <= 1.0e-9 {
            let q = pt(i);
            (q[0] - a[0]).powi(2) + (q[1] - a[1]).powi(2)
        } else {
            seg_dist_sq(pt(i), a, b)
        };
        max_dev_sq = max_dev_sq.max(d2);
    }
    let mut p_far = a;
    let mut far_d2 = -1.0f64;
    for i in 0..n {
        let q = pt(i);
        let d2 = (q[0] - a[0]).powi(2) + (q[1] - a[1]).powi(2);
        if d2 > far_d2 {
            far_d2 = d2;
            p_far = q;
        }
    }
    Some(SplineLocalProfile {
        p,
        knots: kv,
        clamped,
        p0: a,
        p_last: b,
        p_far,
        poly_len,
        chord_len,
        max_dev: max_dev_sq.sqrt(),
        closed: closed || chord_len <= 1.0e-9,
    })
}

/// Physical-mm decision table (`sigma_mm` = max linear output scale x `$INSUNITS` mm factor):
/// dust skip, degree-1 control polyline, flat/micro single chord, or sagitta-adaptive sampling
/// (`0.02 mm` sagitta, `0.25 mm` step floor, `[4..=128]` open / `>= 6` closed).
#[must_use]
pub(crate) fn plan_spline(prof: &SplineLocalProfile, n_ctrl: usize, sigma_mm: f64) -> SplinePlan {
    let l_w = prof.poly_len * sigma_mm;
    let d_w = prof.max_dev * sigma_mm;
    if !l_w.is_finite() || !d_w.is_finite() || l_w < 1.0e-4 {
        return SplinePlan::Skip;
    }
    if prof.p == 1 && n_ctrl > 2 && d_w > 1.0e-3 && l_w > 0.05 {
        return SplinePlan::ControlPolyline;
    }
    if prof.p == 1 || d_w <= 1.0e-3 || l_w <= 0.05 {
        if prof.chord_len * sigma_mm > 1.0e-6 {
            return SplinePlan::Single(prof.p0, prof.p_last);
        }
        if d_w > 1.0e-4 {
            return SplinePlan::Single(prof.p0, prof.p_far);
        }
        return SplinePlan::Skip;
    }
    let n = n_ctrl as f64;
    let n_cap = (6.0 * n).clamp(16.0, 128.0);
    let n_len = (l_w / 0.25).ceil().max(2.0);
    let n_sag = ((d_w / 0.02).sqrt() * (0.5 * n.sqrt()).max(1.5))
        .ceil()
        .max(2.0);
    let n_raw = n_cap.min(n_len).min(n_sag.max(4.0));
    let steps = if prof.closed { n_raw.max(6.0) } else { n_raw };
    SplinePlan::Sampled(steps as usize)
}

/// Samples `steps` parameter intervals distributed across all non-degenerate knot spans in `O(M)`
/// time (passing each span's known knot index directly to De Boor evaluation): every
/// non-degenerate span receives at least one interior sample (`>= 2` sub-intervals up to `4,096`
/// spans, else `>= 1`), with remaining budget allocated proportionally to span width and exact
/// left-limit end closure.
#[must_use]
pub(crate) fn sample_spline(
    prof: &SplineLocalProfile,
    ctrl: &[[f64; 4]],
    steps: usize,
) -> Vec<[f64; 2]> {
    let n = ctrl.len();
    if prof.p == 0 || prof.p > MAX_SPLINE_DEGREE || n <= prof.p || prof.knots.len() < n + prof.p + 1
    {
        return Vec::new();
    }
    let (u_min, u_max) = (prof.knots[prof.p], prof.knots[n]);
    let domain = u_max - u_min;
    if !domain.is_finite() || domain <= 1.0e-12 {
        return Vec::new();
    }
    let mut spans: Vec<(usize, f64, f64)> = Vec::new();
    for i in prof.p..n {
        let a = prof.knots[i];
        let b = prof.knots[i + 1];
        if b > a + 1.0e-12 {
            spans.push((i, a, b));
        }
    }
    if spans.is_empty() {
        return Vec::new();
    }
    let m = spans.len();
    let base = if m <= 4_096 { 2usize } else { 1usize };
    let total_steps = steps.max(m * base);
    let mut sub = vec![base; m];
    let mut extra = total_steps.saturating_sub(m * base);
    if extra > 0 {
        let mut remainders: Vec<(f64, usize)> = Vec::with_capacity(m);
        let mut used = 0usize;
        for (idx, &(_, a, b)) in spans.iter().enumerate() {
            let exact = (extra as f64) * ((b - a) / domain);
            let add = (exact.floor() as usize).min(extra - used);
            sub[idx] += add;
            used += add;
            remainders.push((exact - (add as f64), idx));
        }
        extra -= used;
        if extra > 0 {
            remainders.sort_by(|x, y| y.0.total_cmp(&x.0).then_with(|| x.1.cmp(&y.1)));
            for &(_, idx) in remainders.iter().take(extra) {
                sub[idx] += 1;
            }
        }
    }
    let mut out = Vec::with_capacity(total_steps + 1);
    if let Some(q) = eval_nurbs_at_span(prof.p, &prof.knots, ctrl, spans[0].0, u_min) {
        out.push(q);
    }
    for (s_idx, &(span_k, a, b)) in spans.iter().enumerate() {
        let k = sub[s_idx];
        for j in 1..=k {
            let u = if j == k {
                b
            } else {
                a + (b - a) * (j as f64) / (k as f64)
            };
            if let Some(q) = eval_nurbs_at_span(prof.p, &prof.knots, ctrl, span_k, u) {
                out.push(q);
            }
        }
    }
    out
}

/// Returns `(kept_points, seg_max_err)` where `seg_max_err[i]` is the maximum finite-segment
/// deviation of all original points between `kept_points[i]` and `kept_points[i + 1]`.
fn rdp_simplify_window(pts: &[[f64; 2]], tol_sq: f64) -> (Vec<[f64; 2]>, Vec<f64>) {
    let len = pts.len();
    if len <= 2 {
        return (pts.to_vec(), vec![0.0; len.saturating_sub(1)]);
    }
    let last = len - 1;
    let mut keep = vec![false; len];
    keep[0] = true;
    keep[last] = true;
    let mut stack = vec![(0usize, last)];
    while let Some((s, e)) = stack.pop() {
        if e <= s + 1 {
            continue;
        }
        let mut best = (s, -1.0f64);
        for (i, &q) in pts.iter().enumerate().take(e).skip(s + 1) {
            let d2 = seg_dist_sq(q, pts[s], pts[e]);
            if d2 > best.1 {
                best = (i, d2);
            }
        }
        if best.1 >= tol_sq {
            keep[best.0] = true;
            stack.push((s, best.0));
            stack.push((best.0, e));
        }
    }
    let mut kept_idx = Vec::new();
    for (i, &k) in keep.iter().enumerate() {
        if k {
            kept_idx.push(i);
        }
    }
    let mut out = Vec::with_capacity(kept_idx.len());
    for &i in &kept_idx {
        out.push(pts[i]);
    }
    let mut seg_errs = Vec::with_capacity(kept_idx.len().saturating_sub(1));
    for w in kept_idx.windows(2) {
        let (s, e) = (w[0], w[1]);
        let mut max_d2 = 0.0f64;
        for &q in &pts[(s + 1)..e] {
            max_d2 = max_d2.max(seg_dist_sq(q, pts[s], pts[e]));
        }
        seg_errs.push(max_d2.sqrt());
    }
    (out, seg_errs)
}

/// Removes collinear relay points within `tol`: explicit-stack Ramer-Douglas-Peucker with
/// finite-segment distances for `<= 256` points, and contiguous overlapping `256`-point windowed
/// RDP (`O(M)` worst-case time) with exact triangle-inequality seam merging above that so smooth
/// `> 256`-point arcs never flatten via drift while long straight runs still collapse completely.
#[must_use]
pub(crate) fn coalesce_collinear_points(pts: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    const WINDOW: usize = 256;
    let len = pts.len();
    if len <= 2 {
        return pts.to_vec();
    }
    let tol_sq = tol * tol;
    if len <= WINDOW {
        return rdp_simplify_window(pts, tol_sq).0;
    }
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(len);
    let mut errs: Vec<f64> = Vec::with_capacity(len);
    let mut start = 0usize;
    while start + 1 < len {
        let end = (start + WINDOW).min(len);
        let (simplified, seg_errs) = rdp_simplify_window(&pts[start..end], tol_sq);
        if out.is_empty() {
            out.extend_from_slice(&simplified);
            errs.extend_from_slice(&seg_errs);
        } else {
            // Merge redundant window seam when the convex-segment triangle-inequality upper bound
            // `max(err_left, err_right) + dist(seam, prev..next)` stays strictly within `tol`.
            let seam = *out.last().unwrap();
            let prev = out[out.len() - 2];
            let next = simplified[1];
            let err_left = *errs.last().unwrap();
            let err_right = seg_errs[0];
            let combined_err = err_left.max(err_right) + seg_dist_sq(seam, prev, next).sqrt();
            if combined_err < tol {
                out.pop();
                errs.pop();
                out.push(next);
                errs.push(combined_err);
                out.extend_from_slice(&simplified[2..]);
                errs.extend_from_slice(&seg_errs[1..]);
            } else {
                out.extend_from_slice(&simplified[1..]);
                errs.extend_from_slice(&seg_errs);
            }
        }
        if end == len {
            break;
        }
        start = end - 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::f64::consts::TAU;

    #[test]
    fn r20_spline_profile_finite_chord_bound_unclamped_endpoints_and_coalesce() {
        let w = |p: [f64; 2]| [p[0], p[1], 0.0, 1.0];
        // Hairpin fold: infinite-line distance would be 0, finite-chord bound is 99.99.
        let hairpin = [
            w([0.0, 0.0]),
            w([100.0, 0.0]),
            w([100.0, 0.0]),
            w([0.01, 0.0]),
        ];
        let prof = compute_spline_profile(3, false, &[], &hairpin).unwrap();
        assert!(prof.clamped);
        assert!((prof.max_dev - 99.99).abs() < 1e-9);
        assert!(matches!(plan_spline(&prof, 4, 1.0), SplinePlan::Sampled(_)));

        // Unclamped quadratic: exact domain endpoints C(u_min) = 5, C(u_max) = 15.
        let line3 = [w([0.0, 0.0]), w([10.0, 0.0]), w([20.0, 0.0])];
        let prof =
            compute_spline_profile(2, false, &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0], &line3).unwrap();
        assert!(!prof.clamped);
        assert!((prof.p0[0] - 5.0).abs() < 1e-12 && (prof.p_last[0] - 15.0).abs() < 1e-12);
        // Unclamped hull bound spans ALL control points: P0 / P2 sit 5 units beyond [A, B].
        assert!((prof.max_dev - 5.0).abs() < 1e-12);
        let s = sample_spline(&prof, &line3, 4);
        assert!((s[0][0] - 5.0).abs() < 1e-12 && (s[4][0] - 15.0).abs() < 1e-12);

        // Closed loop: degenerate chord -> distance to A; plan picks P0 -> P_farthest chord.
        let loop4 = [
            w([0.0, 0.0]),
            w([0.01, 0.005]),
            w([0.0, 0.015]),
            w([0.0, 0.0]),
        ];
        let prof = compute_spline_profile(3, true, &[], &loop4).unwrap();
        assert!(prof.closed && prof.chord_len <= 1e-12);
        match plan_spline(&prof, 4, 1.0) {
            SplinePlan::Single(a, b) => {
                assert_eq!(a, [0.0, 0.0]);
                assert_eq!(b, [0.0, 0.015]);
            }
            other => panic!("expected single chord, got {other:?}"),
        }

        // Left-limit endpoint closure: last sample equals P_{n-1} exactly for clamped knots.
        let curved = [
            w([0.0, 0.0]),
            w([5.0, 12.0]),
            w([15.0, -8.0]),
            w([25.0, 9.0]),
            w([30.0, 0.0]),
        ];
        let prof = compute_spline_profile(
            3,
            false,
            &[0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0],
            &curved,
        )
        .unwrap();
        let s = sample_spline(&prof, &curved, 17);
        assert_eq!(s.len(), 18);
        assert_eq!(s[17], [30.0, 0.0]);
        assert_eq!(s[0], [0.0, 0.0]);

        // Collinear coalescing: RDP (<= 256) and sequential O(M) (> 256) both keep endpoints.
        let pts: Vec<[f64; 2]> = (0..=10).map(|i| [f64::from(i), 0.0]).collect();
        assert_eq!(
            coalesce_collinear_points(&pts, 1e-4),
            vec![[0.0, 0.0], [10.0, 0.0]]
        );
        let long: Vec<[f64; 2]> = (0..=400).map(|i| [f64::from(i), 0.0]).collect();
        assert_eq!(
            coalesce_collinear_points(&long, 1e-4),
            vec![[0.0, 0.0], [400.0, 0.0]]
        );
        let fold = vec![
            [0.0, 0.0],
            [50.0, 0.0],
            [100.0, 0.0],
            [50.0, 0.0],
            [0.01, 0.0],
        ];
        assert_eq!(coalesce_collinear_points(&fold, 1e-4).len(), 3);
    }

    #[test]
    fn r20_adaptive_arc_segments_follow_mm_sagitta_alignment_and_caps() {
        assert_eq!(adaptive_arc_segments(0.05, TAU, true, 1.0, 256, 0, 0.0), 6);
        assert_eq!(adaptive_arc_segments(0.04, 0.3, false, 1.0, 256, 0, 0.0), 2);
        assert_eq!(
            adaptive_arc_segments(100.0, TAU, true, 1.0, 256, 0, 5.0e-4),
            100
        );
        assert_eq!(
            adaptive_arc_segments(0.1, TAU, true, 1000.0, 256, 0, 5.0e-4),
            100
        );
        assert_eq!(
            adaptive_arc_segments(60.0, PI, false, 1.0, 256, 0, 5.0e-4) % 2,
            0
        );
        assert_eq!(
            adaptive_arc_segments(5000.0, TAU, true, 1.0, 64, 0, 0.0),
            64
        );
        assert_eq!(
            adaptive_arc_segments(5000.0, PI, false, 1.0, 63, 0, 0.0),
            62
        );
        // Legacy relative floor bounds large radii: <= 100 (Model) / 36 (Paper) per full circle.
        assert_eq!(
            adaptive_arc_segments(20_000.0, TAU, true, 1.0, 256, 16, 5.0e-4),
            100
        );
        assert_eq!(
            adaptive_arc_segments(20_000.0, PI, false, 1.0, 256, 4, 5.0e-4),
            50
        );
        assert_eq!(
            adaptive_arc_segments(5_000.0, TAU, true, 1.0, 64, 16, 4.0e-3),
            36
        );
        // Locked smoothness floor keeps tiny closed circles at >= 16 steps.
        assert_eq!(
            adaptive_arc_segments(0.15, TAU, true, 1.0, 256, 16, 5.0e-4),
            16
        );
        assert_eq!(
            adaptive_arc_segments(0.15, 0.5, false, 1.0, 256, 4, 5.0e-4),
            4
        );
        assert_eq!(resolve_insunits_to_mm(0), 1.0);
        assert_eq!(resolve_insunits_to_mm(4), 1.0);
        assert_eq!(resolve_insunits_to_mm(6), 1000.0);
        assert_eq!(resolve_insunits_to_mm(1), 25.4);
        assert_eq!(resolve_insunits_to_mm(999), 1.0);
        assert_eq!(lift_partial_clip_steps(6, TAU), 72);
        assert_eq!(lift_partial_clip_steps(100, TAU), 100);
    }

    #[test]
    fn r20_narrow_knot_span_spike_gets_interior_sample_and_survives_coalescing() {
        // Quadratic (p=2), 7 control points, narrow spike inside u in (0.24, 0.26).
        // Uniform 42-step sampling misses (0.24, 0.26) completely; span-aware sampling must hit it.
        let w = |x: f64, y: f64| [x, y, 0.0, 1.0];
        let ctrl = [
            w(0.0, 0.0),
            w(10.0, 0.0),
            w(20.0, 0.0),
            w(25.0, 100.0),
            w(30.0, 0.0),
            w(60.0, 0.0),
            w(100.0, 0.0),
        ];
        let knots = [0.0, 0.0, 0.0, 0.24, 0.245, 0.255, 0.26, 1.0, 1.0, 1.0];
        let prof = compute_spline_profile(2, false, &knots, &ctrl).unwrap();
        let steps = match plan_spline(&prof, ctrl.len(), 1.0) {
            SplinePlan::Sampled(s) => s,
            other => panic!("expected Sampled plan, got {other:?}"),
        };
        let pts = sample_spline(&prof, &ctrl, steps);
        let coalesced = coalesce_collinear_points(&pts, 0.015);
        let peak_y = coalesced
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            peak_y > 50.0,
            "narrow knot-span 100mm spike must survive sampling & coalescing, got peak_y={peak_y:.3} (steps={steps}, pts={})",
            pts.len()
        );

        // 200-span (> 128) quadratic spline with an interior spike in span 150 must keep its peak,
        // and windowed RDP on a 400-point smooth semicircle must preserve curvature without drift.
        let mut many_ctrl: Vec<[f64; 4]> = (0..202)
            .map(|i| {
                let y = if i == 151 { 80.0 } else { 0.0 };
                [f64::from(i), y, 0.0, 1.0]
            })
            .collect();
        let many_prof = compute_spline_profile(2, false, &[], &many_ctrl).unwrap();
        let many_pts = sample_spline(&many_prof, &many_ctrl, 64);
        assert!(many_pts.len() >= 401);
        let many_peak = many_pts
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            many_peak > 40.0,
            "200-span spline interior peak must survive, got {many_peak:.2}"
        );
        many_ctrl.clear();

        let arc400: Vec<[f64; 2]> = (0..=400)
            .map(|i| {
                let a = PI * (i as f64) / 400.0;
                [100.0 * a.cos(), 100.0 * a.sin()]
            })
            .collect();
        let simp_arc = coalesce_collinear_points(&arc400, 0.015);
        assert!(
            simp_arc.len() > 20,
            "windowed RDP on 400-pt semicircle must not flatten to a chord (len={})",
            simp_arc.len()
        );
        let apex = simp_arc
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(apex > 99.9, "semicircle apex lost: {apex:.3}");
    }
}
