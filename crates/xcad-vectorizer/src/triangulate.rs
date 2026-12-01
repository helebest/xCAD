//! Polygon ring cleaning (deduplication & degenerate ring removal), conditional `i_overlay`
//! Even-Odd self-intersection/touching normalization, and ear-clipping triangulation
//! for `WIPEOUT` masks, solid `HATCH` entities, and `SOLID` quads.
//!
//! Coordinates are rebased relative to `ring[0]` during signed-area calculation, `i_overlay`
//! integer-grid normalization, and ear-clipping so small polygons at large geodetic coordinates
//! (e.g. `(3.95e7, 4.2e6)`) retain full `f64` precision.

use i_overlay::core::fill_rule::FillRule;
use i_overlay::float::simplify::SimplifyShape;

const VERTEX_EPS_SQ: f64 = 1.0e-14;
const AREA_EPS: f64 = 1.0e-10;
const TOUCH_EPS: f64 = 1.0e-9;

/// Deduplicates consecutive near-identical vertices, drops non-finite points,
/// and removes closing duplicate vertices without discarding zero-net-area self-crossing rings.
fn dedup_polygon_ring(raw: &[[f64; 2]]) -> Option<Vec<[f64; 2]>> {
    let mut cleaned: Vec<[f64; 2]> = Vec::with_capacity(raw.len());
    for &pt in raw {
        if !pt[0].is_finite() || !pt[1].is_finite() {
            continue;
        }
        if let Some(&prev) = cleaned.last() {
            let dx = pt[0] - prev[0];
            let dy = pt[1] - prev[1];
            if dx * dx + dy * dy <= VERTEX_EPS_SQ {
                continue;
            }
        }
        cleaned.push(pt);
    }

    while cleaned.len() >= 2 {
        let first = cleaned[0];
        let Some(&last) = cleaned.last() else {
            break;
        };
        let dx = last[0] - first[0];
        let dy = last[1] - first[1];
        if dx * dx + dy * dy <= VERTEX_EPS_SQ {
            cleaned.pop();
        } else {
            break;
        }
    }

    if cleaned.len() < 3 {
        return None;
    }
    Some(cleaned)
}

/// Deduplicates consecutive near-identical vertices, drops non-finite points,
/// removes closing duplicate vertex, and returns `None` if the ring is degenerate.
#[must_use]
pub fn clean_polygon_ring(raw: &[[f64; 2]]) -> Option<Vec<[f64; 2]>> {
    let cleaned = dedup_polygon_ring(raw)?;
    if signed_area(&cleaned).abs() <= AREA_EPS {
        return None;
    }
    Some(cleaned)
}

/// Computes the signed shoelace area of a 2D polygon ring, rebasing coordinates relative to
/// `ring[0]` to preserve double precision at geodetic coordinates (`10^7..10^8`).
#[must_use]
pub fn signed_area(ring: &[[f64; 2]]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let ox = ring[0][0];
    let oy = ring[0][1];
    let mut sum = 0.0f64;
    for i in 0..ring.len() {
        let a = [ring[i][0] - ox, ring[i][1] - oy];
        let b = [
            ring[(i + 1) % ring.len()][0] - ox,
            ring[(i + 1) % ring.len()][1] - oy,
        ];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

fn point_in_ring(pt: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = ring.len();
    let mut j = n - 1;
    for i in 0..n {
        let a = ring[i];
        let b = ring[j];
        let intersects = ((a[1] > pt[1]) != (b[1] > pt[1]))
            && (pt[0] < (b[0] - a[0]) * (pt[1] - a[1]) / (b[1] - a[1] + 1.0e-30) + a[0]);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Returns a point strictly inside a simple polygon ring (centroid of its first non-degenerate
/// earcut triangle), falling back to `ring[0]` if triangulation fails. This avoids boundary-vertex
/// ambiguity when two rings share a corner or edge.
fn ring_interior_sample(ring: &[[f64; 2]]) -> [f64; 2] {
    let tris = triangulate_outer_with_holes(ring, &[]);
    if let Some(&[a, b, c]) = tris.first() {
        return [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0];
    }
    ring.first().copied().unwrap_or([0.0, 0.0])
}

#[derive(Clone, Copy)]
struct CheckEdge {
    ring_idx: usize,
    edge_idx: usize,
    ring_len: usize,
    a: [f64; 2],
    b: [f64; 2],
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

fn point_to_seg_dist_sq(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1.0e-24 {
        let px = p[0] - a[0];
        let py = p[1] - a[1];
        return px * px + py * py;
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len_sq).clamp(0.0, 1.0);
    let qx = a[0] + t * dx - p[0];
    let qy = a[1] + t * dy - p[1];
    qx * qx + qy * qy
}

fn segments_intersect_or_touch(a1: [f64; 2], b1: [f64; 2], a2: [f64; 2], b2: [f64; 2]) -> bool {
    let eps_sq = TOUCH_EPS * TOUCH_EPS;
    if point_to_seg_dist_sq(a1, a2, b2) <= eps_sq
        || point_to_seg_dist_sq(b1, a2, b2) <= eps_sq
        || point_to_seg_dist_sq(a2, a1, b1) <= eps_sq
        || point_to_seg_dist_sq(b2, a1, b1) <= eps_sq
    {
        return true;
    }
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| -> f64 {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let o1 = orient(a1, b1, a2);
    let o2 = orient(a1, b1, b2);
    let o3 = orient(a2, b2, a1);
    let o4 = orient(a2, b2, b1);
    (o1 > 0.0) != (o2 > 0.0) && (o3 > 0.0) != (o4 > 0.0)
}

/// Detects whether any ring is self-intersecting / zero-net-area, or whether any two rings
/// intersect or touch at a vertex or edge (using a sweep-line `min_x` filter).
fn rings_need_overlay_normalization(rings: &[Vec<[f64; 2]>]) -> bool {
    let Some(origin) = rings.first().and_then(|r| r.first()).copied() else {
        return false;
    };
    let mut total_edges = 0usize;
    for r in rings {
        if r.len() < 3 || signed_area(r).abs() <= AREA_EPS {
            return true;
        }
        total_edges = total_edges.saturating_add(r.len());
    }

    let mut edges: Vec<CheckEdge> = Vec::with_capacity(total_edges);
    for (ring_idx, r) in rings.iter().enumerate() {
        let n = r.len();
        for i in 0..n {
            let pa = [r[i][0] - origin[0], r[i][1] - origin[1]];
            let pb = [r[(i + 1) % n][0] - origin[0], r[(i + 1) % n][1] - origin[1]];
            edges.push(CheckEdge {
                ring_idx,
                edge_idx: i,
                ring_len: n,
                a: pa,
                b: pb,
                min_x: pa[0].min(pb[0]),
                max_x: pa[0].max(pb[0]),
                min_y: pa[1].min(pb[1]),
                max_y: pa[1].max(pb[1]),
            });
        }
    }

    edges.sort_by(|e1, e2| e1.min_x.total_cmp(&e2.min_x));

    // Cap candidate-pair checks so collinear vertical edge stacks fall back to O(N log N) i_overlay
    // instead of degrading to O(N^2) pairwise checks.
    const MAX_PAIR_CHECKS: usize = 250_000;
    let mut pair_checks = 0usize;

    for i in 0..edges.len() {
        let e1 = edges[i];
        for e2 in &edges[i + 1..] {
            if e2.min_x > e1.max_x + TOUCH_EPS {
                break;
            }
            pair_checks += 1;
            if pair_checks > MAX_PAIR_CHECKS {
                return true;
            }
            if e2.max_y < e1.min_y - TOUCH_EPS || e2.min_y > e1.max_y + TOUCH_EPS {
                continue;
            }
            if e1.ring_idx == e2.ring_idx {
                let adj = (e1.edge_idx + 1) % e1.ring_len == e2.edge_idx
                    || (e2.edge_idx + 1) % e2.ring_len == e1.edge_idx;
                if adj {
                    // Check collinear foldback overlap on adjacent edges.
                    let (shared_other1, shared_other2) =
                        if (e1.edge_idx + 1) % e1.ring_len == e2.edge_idx {
                            (e1.a, e2.b)
                        } else {
                            (e1.b, e2.a)
                        };
                    let eps_sq = TOUCH_EPS * TOUCH_EPS;
                    if point_to_seg_dist_sq(shared_other1, e2.a, e2.b) <= eps_sq
                        || point_to_seg_dist_sq(shared_other2, e1.a, e1.b) <= eps_sq
                    {
                        return true;
                    }
                    continue;
                }
            }
            if segments_intersect_or_touch(e1.a, e1.b, e2.a, e2.b) {
                return true;
            }
        }
    }
    false
}

/// Normalizes a slice of rings via `i_overlay` (`i64` integer grid) after rebasing to `rings[0][0]`.
fn overlay_simplify_rings(rings: &[Vec<[f64; 2]>], fill_rule: FillRule) -> Vec<Vec<Vec<[f64; 2]>>> {
    let Some(origin) = rings.first().and_then(|r| r.first()).copied() else {
        return Vec::new();
    };
    let rebased: Vec<Vec<[f64; 2]>> = rings
        .iter()
        .map(|r| {
            r.iter()
                .map(|&p| [p[0] - origin[0], p[1] - origin[1]])
                .collect()
        })
        .collect();
    let shapes = rebased.simplify_shape_as::<i64>(fill_rule);
    shapes
        .into_iter()
        .map(|shape| {
            shape
                .into_iter()
                .map(|contour| {
                    contour
                        .into_iter()
                        .map(|p| [p[0] + origin[0], p[1] + origin[1]])
                        .collect()
                })
                .collect()
        })
        .collect()
}

/// Triangulates a single polygon ring (no holes) into triangles `[[f64; 2]; 3]`,
/// automatically falling back to `i_overlay` Even-Odd normalization if the ring self-intersects.
#[must_use]
pub fn triangulate_single_ring(raw: &[[f64; 2]]) -> Vec<[[f64; 2]; 3]> {
    let Some(ring) = dedup_polygon_ring(raw) else {
        return Vec::new();
    };
    let single = [ring];
    if !rings_need_overlay_normalization(&single) {
        return triangulate_outer_with_holes(&single[0], &[]);
    }
    triangulate_hatch_loops_styled(&single, 0)
}

struct RingNesting {
    indexed: Vec<(usize, f64)>,
    parent_of: Vec<Option<usize>>,
    depth: Vec<usize>,
}

fn ring_aabb(ring: &[[f64; 2]]) -> [f64; 4] {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &p in ring {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    [min_x, min_y, max_x, max_y]
}

fn point_on_ring_boundary(pt: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let eps_sq = TOUCH_EPS * TOUCH_EPS;
    let n = ring.len();
    for i in 0..n {
        if point_to_seg_dist_sq(pt, ring[i], ring[(i + 1) % n]) <= eps_sq {
            return true;
        }
    }
    false
}

fn segments_properly_cross(a1: [f64; 2], b1: [f64; 2], a2: [f64; 2], b2: [f64; 2]) -> bool {
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| -> f64 {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let o1 = orient(a1, b1, a2);
    let o2 = orient(a1, b1, b2);
    let o3 = orient(a2, b2, a1);
    let o4 = orient(a2, b2, b1);
    let eps = 1.0e-12;
    ((o1 > eps && o2 < -eps) || (o1 < -eps && o2 > eps))
        && ((o3 > eps && o4 < -eps) || (o3 < -eps && o4 > eps))
}

fn rings_properly_cross(a: &[[f64; 2]], b: &[[f64; 2]]) -> bool {
    let na = a.len();
    let nb = b.len();
    for i in 0..na {
        let a0 = a[i];
        let a1 = a[(i + 1) % na];
        let a_min_x = a0[0].min(a1[0]);
        let a_max_x = a0[0].max(a1[0]);
        let a_min_y = a0[1].min(a1[1]);
        let a_max_y = a0[1].max(a1[1]);
        for j in 0..nb {
            let b0 = b[j];
            let b1 = b[(j + 1) % nb];
            if b0[0].max(b1[0]) < a_min_x - TOUCH_EPS
                || b0[0].min(b1[0]) > a_max_x + TOUCH_EPS
                || b0[1].max(b1[1]) < a_min_y - TOUCH_EPS
                || b0[1].min(b1[1]) > a_max_y + TOUCH_EPS
            {
                continue;
            }
            if segments_properly_cross(a0, a1, b0, b1) {
                return true;
            }
        }
    }
    false
}

/// Returns `true` iff `child` is strictly nested inside `cand` (interior sample inside `cand`,
/// every vertex inside or touching `cand` within `TOUCH_EPS`, and zero proper edge crossings).
fn ring_nested_inside(
    child: &[[f64; 2]],
    child_aabb: [f64; 4],
    child_sample: [f64; 2],
    cand: &[[f64; 2]],
    cand_aabb: [f64; 4],
) -> bool {
    if child_aabb[0] < cand_aabb[0] - TOUCH_EPS
        || child_aabb[1] < cand_aabb[1] - TOUCH_EPS
        || child_aabb[2] > cand_aabb[2] + TOUCH_EPS
        || child_aabb[3] > cand_aabb[3] + TOUCH_EPS
    {
        return false;
    }
    if !point_in_ring(child_sample, cand) {
        return false;
    }
    for &v in child {
        if !point_in_ring(v, cand) && !point_on_ring_boundary(v, cand) {
            return false;
        }
    }
    !rings_properly_cross(child, cand)
}

/// Computes nesting `(parent, depth)` for a slice of cleaned polygon rings sorted by area descending.
fn compute_ring_nesting(rings: &[Vec<[f64; 2]>]) -> RingNesting {
    let mut indexed: Vec<(usize, f64)> = rings
        .iter()
        .enumerate()
        .map(|(i, r)| (i, signed_area(r).abs()))
        .collect();
    indexed.sort_by(|a, b| b.1.total_cmp(&a.1));

    let aabbs: Vec<[f64; 4]> = rings.iter().map(|r| ring_aabb(r)).collect();
    let mut parent_of: Vec<Option<usize>> = vec![None; rings.len()];
    let mut depth: Vec<usize> = vec![0; rings.len()];

    for pos in 0..indexed.len() {
        let child_idx = indexed[pos].0;
        let sample = ring_interior_sample(&rings[child_idx]);
        let mut enclosing = None;
        let mut d = 0usize;
        for &(cand_idx, _) in &indexed[..pos] {
            if ring_nested_inside(
                &rings[child_idx],
                aabbs[child_idx],
                sample,
                &rings[cand_idx],
                aabbs[cand_idx],
            ) {
                enclosing = Some(cand_idx);
                d += 1;
            }
        }
        parent_of[child_idx] = enclosing;
        depth[child_idx] = d;
    }

    RingNesting {
        indexed,
        parent_of,
        depth,
    }
}

/// Filters cleaned `HATCH` boundary rings according to CAD `hatch_style` (`75`):
/// - `0` (Normal): keeps all nesting depths (standard even-odd parity)
/// - `1` (Outer): keeps only outermost contours and their immediate holes (`depth <= 1`)
/// - `2` (Ignore): keeps only outermost contours (`depth == 0`)
#[must_use]
pub fn filter_hatch_rings_by_style(
    rings: Vec<Vec<[f64; 2]>>,
    hatch_style: u8,
) -> Vec<Vec<[f64; 2]>> {
    if rings.len() <= 1 || hatch_style == 0 {
        return rings;
    }
    let nesting = compute_ring_nesting(&rings);
    let max_depth = match hatch_style {
        1 => 1,
        2 => 0,
        _ => usize::MAX,
    };
    rings
        .into_iter()
        .enumerate()
        .filter_map(|(i, r)| {
            if nesting.depth[i] <= max_depth {
                Some(r)
            } else {
                None
            }
        })
        .collect()
}

/// Normalizes raw `HATCH` loops into `(outer, holes...)` shape groups honoring `hatch_style` (`75`),
/// using a fast path for clean disjoint rings and conditional `i_overlay` normalization otherwise.
pub(crate) fn normalize_hatch_shapes_styled(
    raw_loops: &[Vec<[f64; 2]>],
    hatch_style: u8,
) -> Vec<Vec<Vec<[f64; 2]>>> {
    let deduped: Vec<Vec<[f64; 2]>> = raw_loops
        .iter()
        .filter_map(|r| dedup_polygon_ring(r))
        .collect();
    if deduped.is_empty() {
        return Vec::new();
    }

    // Fast path: clean, non-self-intersecting, non-touching rings skip `i_overlay`.
    if !rings_need_overlay_normalization(&deduped) {
        let rings = filter_hatch_rings_by_style(deduped, hatch_style);
        return group_clean_nested_rings(&rings);
    }

    // Normalization path:
    // Step 1: Split any individual self-intersecting ring into clean Even-Odd simple contours.
    let mut simple_rings: Vec<Vec<[f64; 2]>> = Vec::with_capacity(deduped.len());
    for ring in deduped {
        let single = [ring];
        if rings_need_overlay_normalization(&single) {
            for shape in overlay_simplify_rings(&single, FillRule::EvenOdd) {
                for contour in shape {
                    if let Some(c) = clean_polygon_ring(&contour) {
                        simple_rings.push(c);
                    }
                }
            }
        } else if let Some(c) = clean_polygon_ring(&single[0]) {
            simple_rings.push(c);
        }
    }
    if simple_rings.is_empty() {
        return Vec::new();
    }

    // Step 2: Filter nested input islands using strict non-crossing containment.
    let styled_rings = filter_hatch_rings_by_style(simple_rings, hatch_style);
    if styled_rings.is_empty() {
        return Vec::new();
    }

    // Step 3: If surviving rings are clean and disjoint, group directly; otherwise normalize with i_overlay.
    if !rings_need_overlay_normalization(&styled_rings) {
        return group_clean_nested_rings(&styled_rings);
    }

    if hatch_style == 2 {
        // Ignore nested input islands (`depth >= 1` already dropped in Step 2), union outermost
        // contours via NonZero CCW, and preserve any exterior courtyard holes in `shape[1..]`.
        let ccw_rings: Vec<Vec<[f64; 2]>> = styled_rings
            .into_iter()
            .map(|mut r| {
                if signed_area(&r) < 0.0 {
                    r.reverse();
                }
                r
            })
            .collect();
        return overlay_simplify_rings(&ccw_rings, FillRule::NonZero);
    }

    let shapes = overlay_simplify_rings(&styled_rings, FillRule::EvenOdd);
    if hatch_style == 1 && shapes.len() > 1 {
        // Outer style: drop any post-overlay inner island shape whose outer contour is nested
        // inside another shape's outer contour (depth >= 2).
        let outers: Vec<Vec<[f64; 2]>> = shapes.iter().filter_map(|s| s.first().cloned()).collect();
        let nesting = compute_ring_nesting(&outers);
        return shapes
            .into_iter()
            .enumerate()
            .filter_map(|(i, s)| if nesting.depth[i] == 0 { Some(s) } else { None })
            .collect();
    }
    shapes
}

fn group_clean_nested_rings(rings: &[Vec<[f64; 2]>]) -> Vec<Vec<Vec<[f64; 2]>>> {
    if rings.is_empty() {
        return Vec::new();
    }
    if rings.len() == 1 {
        return vec![vec![rings[0].clone()]];
    }
    let nesting = compute_ring_nesting(rings);
    let mut shapes = Vec::new();
    for &(ring_idx, _) in &nesting.indexed {
        if nesting.depth[ring_idx].is_multiple_of(2) {
            let mut shape = Vec::new();
            shape.push(rings[ring_idx].clone());
            for &(h_idx, _) in &nesting.indexed {
                if nesting.depth[h_idx] == nesting.depth[ring_idx] + 1
                    && nesting.parent_of[h_idx] == Some(ring_idx)
                {
                    shape.push(rings[h_idx].clone());
                }
            }
            shapes.push(shape);
        }
    }
    shapes
}

/// Normalizes raw `HATCH` boundary loops into clean non-self-intersecting contours ready for
/// non-solid pattern scanline clipping, preserving symmetric figure-8 loops and `hatch_style`.
#[must_use]
pub fn normalize_hatch_rings_for_pattern(
    raw_loops: &[Vec<[f64; 2]>],
    hatch_style: u8,
) -> Vec<Vec<[f64; 2]>> {
    normalize_hatch_shapes_styled(raw_loops, hatch_style)
        .into_iter()
        .flatten()
        .collect()
}

/// Triangulates a collection of CAD `HATCH` boundary loops (outer rings and nested holes)
/// after deduplicating vertices, conditionally normalizing self-intersecting or touching rings
/// via `i_overlay` (`FillRule::EvenOdd`), and honoring `hatch_style` (`75`).
#[must_use]
pub fn triangulate_hatch_loops_styled(
    raw_loops: &[Vec<[f64; 2]>],
    hatch_style: u8,
) -> Vec<[[f64; 2]; 3]> {
    let shapes = normalize_hatch_shapes_styled(raw_loops, hatch_style);
    let mut tris = Vec::new();
    for shape in &shapes {
        let Some(outer) = shape.first() else {
            continue;
        };
        let holes: Vec<&[[f64; 2]]> = shape[1..].iter().map(Vec::as_slice).collect();
        tris.extend(triangulate_outer_with_holes(outer, &holes));
    }
    tris
}

/// Triangulates a collection of CAD `HATCH` boundary loops using Normal (`style = 0`) parity.
#[must_use]
pub fn triangulate_hatch_loops(raw_loops: &[Vec<[f64; 2]>]) -> Vec<[[f64; 2]; 3]> {
    triangulate_hatch_loops_styled(raw_loops, 0)
}

fn triangulate_outer_with_holes(outer: &[[f64; 2]], holes: &[&[[f64; 2]]]) -> Vec<[[f64; 2]; 3]> {
    if outer.len() < 3 {
        return Vec::new();
    }
    // Rebase all earcutr input coordinates relative to `outer[0]` for geodetic precision.
    let ox = outer[0][0];
    let oy = outer[0][1];

    let mut flat: Vec<f64> = Vec::with_capacity(outer.len() * 2);
    let mut all_pts: Vec<[f64; 2]> = Vec::with_capacity(outer.len());

    // Ensure CCW winding for outer contour.
    if signed_area(outer) < 0.0 {
        for &p in outer.iter().rev() {
            flat.push(p[0] - ox);
            flat.push(p[1] - oy);
            all_pts.push(p);
        }
    } else {
        for &p in outer {
            flat.push(p[0] - ox);
            flat.push(p[1] - oy);
            all_pts.push(p);
        }
    }

    let mut hole_indices: Vec<usize> = Vec::with_capacity(holes.len());
    for hole in holes {
        hole_indices.push(all_pts.len());
        // Ensure CW winding for holes.
        if signed_area(hole) > 0.0 {
            for &p in hole.iter().rev() {
                flat.push(p[0] - ox);
                flat.push(p[1] - oy);
                all_pts.push(p);
            }
        } else {
            for &p in *hole {
                flat.push(p[0] - ox);
                flat.push(p[1] - oy);
                all_pts.push(p);
            }
        }
    }

    let Ok(indices) = earcutr::earcut(&flat, &hole_indices, 2) else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(indices.len() / 3);
    for tri in indices.as_chunks::<3>().0 {
        let (a, b, c) = (all_pts[tri[0]], all_pts[tri[1]], all_pts[tri[2]]);
        let area = 0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
        if area > AREA_EPS {
            out.push([a, b, c]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pat::{clip_hatch_pattern_ocs, HatchClipOutcome};
    use proptest::prelude::*;
    use xcad_dwg_sandbox::CadHatchDefLine;

    #[test]
    fn cleans_duplicates_and_triangulates_square_with_hole() {
        let outer = vec![
            [0.0, 0.0],
            [0.0, 0.0], // duplicate
            [100.0, 0.0],
            [100.0, 100.0],
            [0.0, 100.0],
            [0.0, 0.0], // closing duplicate
        ];
        let hole = vec![[30.0, 30.0], [70.0, 30.0], [70.0, 70.0], [30.0, 70.0]];
        let degenerate = vec![[1.0, 1.0], [2.0, 2.0], [3.0, 3.0]];

        let tris = triangulate_hatch_loops(&[outer, hole, degenerate]);
        assert!(!tris.is_empty());
        let total_area: f64 = tris
            .iter()
            .map(|[a, b, c]| {
                0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs()
            })
            .sum();
        assert!(
            (total_area - 8400.0).abs() < 1e-4,
            "total_area={total_area}"
        );
    }

    #[test]
    fn preserves_tiny_polygon_at_geodetic_coordinates() {
        let gx = 39_500_000.0;
        let gy = 4_200_000.0;
        let tiny_square = vec![
            [gx, gy],
            [gx + 0.1, gy],
            [gx + 0.1, gy + 0.1],
            [gx, gy + 0.1],
        ];
        let tris = triangulate_single_ring(&tiny_square);
        assert_eq!(
            tris.len(),
            2,
            "0.1x0.1 polygon at geodetic coords must triangulate cleanly"
        );
        let area: f64 = tris
            .iter()
            .map(|[a, b, c]| {
                0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs()
            })
            .sum();
        assert!((area - 0.01).abs() < 1e-6, "area={area}");
    }

    fn triangles_area(tris: &[[[f64; 2]; 3]]) -> f64 {
        tris.iter()
            .map(|[a, b, c]| {
                0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs()
            })
            .sum()
    }

    #[test]
    fn normalizes_symmetric_figure8_touching_holes_and_3level_islands_by_style() {
        // 1. Symmetric figure-8 bowtie: raw shoelace area is 0, Even-Odd area = 50.0.
        let bowtie = vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]];
        let bowtie_tris = triangulate_hatch_loops_styled(&[bowtie], 0);
        let bowtie_area = triangles_area(&bowtie_tris);
        assert!(
            (bowtie_area - 50.0).abs() < 1e-9,
            "symmetric figure-8 Even-Odd area must be 50.0, got {bowtie_area}"
        );

        // 2. Outer square [0..10]^2 with a hole [5..10, 0..5] touching two outer edges & corner:
        //    net Even-Odd area = 100 - 25 = 75.0.
        let outer = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let touching_hole = vec![[5.0, 0.0], [10.0, 0.0], [10.0, 5.0], [5.0, 5.0]];
        let touching_tris = triangulate_hatch_loops_styled(&[outer, touching_hole], 0);
        let touching_area = triangles_area(&touching_tris);
        assert!(
            (touching_area - 75.0).abs() < 1e-9,
            "touching-hole net area must be 75.0, got {touching_area}"
        );

        // 3. Concentric 3-level islands: 30x30 (900), 20x20 (400), 10x10 (100)
        //    plus a self-crossing outer perturbation to exercise the overlay path.
        let r0 = vec![[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]];
        let r1 = vec![[5.0, 5.0], [25.0, 5.0], [25.0, 25.0], [5.0, 25.0]];
        let r2 = vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]];
        // Touch r1 at (5,5) with a shared vertex corner ring to trigger overlay normalization:
        let r1_touch = vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]];
        let r2_inner = vec![[5.0, 5.0], [15.0, 5.0], [15.0, 15.0], [5.0, 15.0]];
        // Style 0 (Normal): 900 - 400 + 100 = 600
        let a0 = triangles_area(&triangulate_hatch_loops_styled(
            &[r0.clone(), r1.clone(), r2.clone()],
            0,
        ));
        assert!((a0 - 600.0).abs() < 1e-9, "style=0 area={a0}");
        // Style 1 (Outer): 900 - 400 = 500
        let a1 = triangles_area(&triangulate_hatch_loops_styled(
            &[r0.clone(), r1.clone(), r2.clone()],
            1,
        ));
        assert!((a1 - 500.0).abs() < 1e-9, "style=1 area={a1}");
        // Style 2 (Ignore): 900
        let a2 = triangles_area(&triangulate_hatch_loops_styled(&[r0.clone(), r1, r2], 2));
        assert!((a2 - 900.0).abs() < 1e-9, "style=2 area={a2}");

        // Touching 3-level under overlay path: r0 (900), r1_touch (400), r2_inner (100)
        let at0 = triangles_area(&triangulate_hatch_loops_styled(
            &[r0.clone(), r1_touch.clone(), r2_inner.clone()],
            0,
        ));
        assert!((at0 - 600.0).abs() < 1e-9, "touching style=0 area={at0}");
        let at1 = triangles_area(&triangulate_hatch_loops_styled(
            &[r0.clone(), r1_touch.clone(), r2_inner.clone()],
            1,
        ));
        assert!((at1 - 500.0).abs() < 1e-9, "touching style=1 area={at1}");
        let at2 = triangles_area(&triangulate_hatch_loops_styled(
            &[r0, r1_touch, r2_inner],
            2,
        ));
        assert!((at2 - 900.0).abs() < 1e-9, "touching style=2 area={at2}");
    }

    #[test]
    fn style2_preserves_overlapping_protrusion_and_exterior_courtyard_and_normalizes_figure8_for_pattern(
    ) {
        // 1. Overlapping outer rectangle `[8..10.5, 2..8]` crossing `[0..10]^2` under style=2 (Ignore):
        //    protrusion [10..10.5, 2..8] (area 3.0) must NOT be misclassified as nested depth=1!
        let a = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let b = vec![[8.0, 2.0], [10.5, 2.0], [10.5, 8.0], [8.0, 8.0]];
        let overlap_area = triangles_area(&triangulate_hatch_loops_styled(&[a, b], 2));
        assert!(
            (overlap_area - 103.0).abs() < 1e-6,
            "overlapping protrusion under style=2 must yield union area 103.0, got {overlap_area}"
        );

        // 2. Four edge-touching outer rectangles forming a hollow frame around courtyard [2..8]^2:
        //    style=2 (Ignore) must preserve the exterior courtyard hole (area = 100 - 36 = 64.0).
        let bottom = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 2.0], [0.0, 2.0]];
        let top = vec![[0.0, 8.0], [10.0, 8.0], [10.0, 10.0], [0.0, 10.0]];
        let left = vec![[0.0, 2.0], [2.0, 2.0], [2.0, 8.0], [0.0, 8.0]];
        let right = vec![[8.0, 2.0], [10.0, 2.0], [10.0, 8.0], [8.0, 8.0]];
        let frame_area = triangles_area(&triangulate_hatch_loops_styled(
            &[bottom, top, left, right],
            2,
        ));
        assert!(
            (frame_area - 64.0).abs() < 1e-6,
            "hollow frame exterior courtyard under style=2 must yield area 64.0, got {frame_area}"
        );

        // 3. Symmetric figure-8 bowtie normalized for non-solid pattern clipping must yield clean rings (area 50.0).
        let bowtie = vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]];
        let pat_rings = normalize_hatch_rings_for_pattern(&[bowtie], 0);
        let pat_area: f64 = pat_rings.iter().map(|r| signed_area(r).abs()).sum();
        assert!(
            (pat_area - 50.0).abs() < 1e-6,
            "figure-8 normalized for pattern clipping must have area 50.0, got {pat_area}"
        );
    }

    // P-07: Arbitrary multi-ring polygons (figure-8 self-intersections, 3-level concentric islands,
    // touching holes) triangulated area matches Even-Odd regularized net area within < 1e-9 relative
    // error, and the 80k/800k hatch state machine halts deterministically on extreme scales / zero periods.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p07_even_odd_normalization_area_conservation_and_hatch_guards(
            w in 10.0f64..200.0f64,
            h in 10.0f64..200.0f64,
            hole_ratio in 0.25f64..0.75f64,
            island_ratio in 0.2f64..0.7f64,
            variant in 0u8..3u8,
            spacing in prop_oneof![
                Just(0.0f64),
                Just(1.0e-12f64),
                Just(1.0e-5f64),
                0.01f64..50.0f64,
            ],
            period_zero in any::<bool>(),
            angle_rad in -core::f64::consts::TAU..core::f64::consts::TAU,
        ) {
            let (loops, expected_area) = match variant {
                // Variant 0: Figure-8 self-intersecting bowtie with exact Even-Odd area = 0.5 * w * h.
                0 => (
                    vec![vec![[0.0, 0.0], [w, h], [w, 0.0], [0.0, h]]],
                    0.5 * w * h,
                ),
                // Variant 1: Outer rectangle with corner-touching hole.
                1 => {
                    let hw = w * hole_ratio;
                    let hh = h * hole_ratio;
                    (
                        vec![
                            vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
                            vec![[0.0, 0.0], [hw, 0.0], [hw, hh], [0.0, hh]],
                        ],
                        w * h - hw * hh,
                    )
                }
                // Variant 2: 3-level concentric islands (Normal even-odd = outer - mid + inner).
                _ => {
                    let mx0 = w * (1.0 - hole_ratio) * 0.5;
                    let my0 = h * (1.0 - hole_ratio) * 0.5;
                    let mw = w * hole_ratio;
                    let mh = h * hole_ratio;
                    let iw = mw * island_ratio;
                    let ih = mh * island_ratio;
                    let ix0 = mx0 + (mw - iw) * 0.5;
                    let iy0 = my0 + (mh - ih) * 0.5;
                    (
                        vec![
                            vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
                            vec![[mx0, my0], [mx0 + mw, my0], [mx0 + mw, my0 + mh], [mx0, my0 + mh]],
                            vec![[ix0, iy0], [ix0 + iw, iy0], [ix0 + iw, iy0 + ih], [ix0, iy0 + ih]],
                        ],
                        w * h - mw * mh + iw * ih,
                    )
                }
            };

            let tris = triangulate_hatch_loops_styled(&loops, 0);
            let tri_area = triangles_area(&tris);
            let rel_err = (tri_area - expected_area).abs() / expected_area.max(1.0);
            prop_assert!(
                rel_err < 1.0e-9,
                "variant={variant} tri_area={tri_area} expected={expected_area} rel_err={rel_err}"
            );

            // Deterministic finite halting of 80k/800k state machine on arbitrary extreme scales / zero periods.
            let (sa, ca) = angle_rad.sin_cos();
            let dashes = if period_zero {
                vec![0.0, 0.0]
            } else {
                vec![spacing.max(1.0e-6), -spacing.max(1.0e-6)]
            };
            let dl = vec![CadHatchDefLine {
                angle_rad,
                base_pt: [0.0, 0.0],
                offset: [-sa * spacing, ca * spacing],
                dashes,
            }];
            let clean_rect = vec![vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]];
            let mut c1 = 0u64;
            let mut c2 = 0u64;
            let out1 = clip_hatch_pattern_ocs(&clean_rect, &dl, &mut c1);
            let out2 = clip_hatch_pattern_ocs(&clean_rect, &dl, &mut c2);
            prop_assert_eq!(c1, c2);
            prop_assert_eq!(&out1, &out2);
            if spacing <= 1.0e-9 {
                prop_assert_eq!(out1, HatchClipOutcome::FallbackSolid);
            }
        }
    }
}
