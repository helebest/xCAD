//! Polygon ring cleaning (deduplication & degenerate ring removal) and ear-clipping triangulation
//! for `WIPEOUT` masks, solid `HATCH` entities, and `SOLID` quads.
//!
//! Coordinates are rebased relative to `ring[0]` during signed-area calculation and ear-clipping
//! so small polygons at large geodetic coordinates (e.g. `(3.95e7, 4.2e6)`) retain full `f64` precision.

const VERTEX_EPS_SQ: f64 = 1.0e-14;
const AREA_EPS: f64 = 1.0e-10;

/// Deduplicates consecutive near-identical vertices, drops non-finite points,
/// removes closing duplicate vertex, and returns `None` if the ring is degenerate.
#[must_use]
pub fn clean_polygon_ring(raw: &[[f64; 2]]) -> Option<Vec<[f64; 2]>> {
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
        let last = *cleaned.last().unwrap();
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

/// Triangulates a single cleaned polygon ring (no holes) into triangles `[[f64; 2]; 3]`.
#[must_use]
pub fn triangulate_single_ring(raw: &[[f64; 2]]) -> Vec<[[f64; 2]; 3]> {
    let Some(ring) = clean_polygon_ring(raw) else {
        return Vec::new();
    };
    triangulate_outer_with_holes(&ring, &[])
}

struct RingNesting {
    indexed: Vec<(usize, f64)>,
    parent_of: Vec<Option<usize>>,
    depth: Vec<usize>,
}

/// Computes nesting `(parent, depth)` for a slice of cleaned polygon rings sorted by area descending.
fn compute_ring_nesting(rings: &[Vec<[f64; 2]>]) -> RingNesting {
    let mut indexed: Vec<(usize, f64)> = rings
        .iter()
        .enumerate()
        .map(|(i, r)| (i, signed_area(r).abs()))
        .collect();
    indexed.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut parent_of: Vec<Option<usize>> = vec![None; rings.len()];
    let mut depth: Vec<usize> = vec![0; rings.len()];

    for pos in 0..indexed.len() {
        let child_idx = indexed[pos].0;
        let sample = rings[child_idx][0];
        let mut enclosing = None;
        let mut d = 0usize;
        for &(cand_idx, _) in &indexed[..pos] {
            if point_in_ring(sample, &rings[cand_idx]) {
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

/// Triangulates a collection of CAD `HATCH` boundary loops (outer rings and nested holes)
/// after deduplicating vertices and stripping degenerate rings, honoring `hatch_style` (`75`).
#[must_use]
pub fn triangulate_hatch_loops_styled(
    raw_loops: &[Vec<[f64; 2]>],
    hatch_style: u8,
) -> Vec<[[f64; 2]; 3]> {
    let cleaned: Vec<Vec<[f64; 2]>> = raw_loops
        .iter()
        .filter_map(|r| clean_polygon_ring(r))
        .collect();
    let rings = filter_hatch_rings_by_style(cleaned, hatch_style);
    if rings.is_empty() {
        return Vec::new();
    }
    if rings.len() == 1 {
        return triangulate_outer_with_holes(&rings[0], &[]);
    }

    let nesting = compute_ring_nesting(&rings);

    let mut tris = Vec::new();
    for &(ring_idx, _) in &nesting.indexed {
        if nesting.depth[ring_idx].is_multiple_of(2) {
            let holes: Vec<&[[f64; 2]]> = nesting
                .indexed
                .iter()
                .filter_map(|&(h_idx, _)| {
                    if nesting.depth[h_idx] == nesting.depth[ring_idx] + 1
                        && nesting.parent_of[h_idx] == Some(ring_idx)
                    {
                        Some(rings[h_idx].as_slice())
                    } else {
                        None
                    }
                })
                .collect();
            tris.extend(triangulate_outer_with_holes(&rings[ring_idx], &holes));
        }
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
}
