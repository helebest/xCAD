//! Single-pass per-block and per-layout spatial topology solver:
//! 1. Architectural wall-opening, corner-window, and column boolean clipping with cycle guards.
//! 2. `rstar` 2D R-Tree `O(N log N)` MEP crossing solver (`|dZ| > 1e-3` break / `ACI 9 HIDDEN` dashed).

use crate::aec::arch::{
    emit_column_geometry, emit_corner_window_geometry, emit_opening_geometry, emit_wall_geometry,
    ColumnDescriptor, CornerWindowDescriptor, OpeningDescriptor, WallDescriptor,
};
use crate::aec::mep::{emit_mep_segment_geometry, MepSegmentDescriptor};
use crate::ir::CadEntity;
use rstar::{RTree, RTreeObject, AABB};
use std::collections::{HashMap, HashSet};

/// Hard upper bound on MEP segments indexed in the 2D R-Tree.
pub const MAX_MEP_RTREE_SEGMENTS: usize = 100_000;
/// Hard per-segment cap on R-Tree candidate checks (prevents quadratic blowup on stacked runs).
pub const MAX_MEP_CANDIDATES_PER_SEG: usize = 256;
/// Hard cumulative cap on R-Tree pair checks across a single container.
pub const MAX_MEP_TOTAL_PAIR_CHECKS: usize = 250_000;
/// Hard per-segment cap on merged occlusion intervals retained during crossing resolution.
pub const MAX_OCCLUDED_INTERVALS_PER_SEG: usize = 256;
/// Elevation difference threshold (`|dZ| > 1e-3`) distinguishing an over/under crossing
/// from a same-elevation tee/cross connection.
pub const MEP_ELEVATION_DIFF_EPS: f64 = 1.0e-3;

/// Result of running single-pass architectural + MEP topology resolution on one container
/// (`CadBlock` or `CadLayout`).
#[derive(Clone, Debug, Default)]
pub struct TopologyOutput {
    pub entities: Vec<CadEntity>,
    pub needs_hidden_linetype: bool,
}

/// Per-descriptor indexed output from [`solve_arch_topology_indexed`] so callers can splice
/// each entity's geometry back at its exact original draw-order position.
#[derive(Clone, Debug, Default)]
pub struct IndexedArchTopologyOutput {
    pub wall_entities: Vec<Vec<CadEntity>>,
    pub opening_entities: Vec<Vec<CadEntity>>,
    pub corner_window_entities: Vec<Vec<CadEntity>>,
    pub column_entities: Vec<Vec<CadEntity>>,
}

/// Per-segment indexed output from [`solve_mep_topology_indexed`] preserving original draw order.
#[derive(Clone, Debug, Default)]
pub struct IndexedMepTopologyOutput {
    pub segment_entities: Vec<Vec<CadEntity>>,
    pub needs_hidden_linetype: bool,
}

/// Solves architectural wall-opening/corner-window/column boolean clipping in a single pass
/// using explicit `HashSet<u64>` visited-handle cycle guards, returning per-descriptor slices.
#[must_use]
pub fn solve_arch_topology_indexed(
    walls: &[WallDescriptor],
    openings: &[OpeningDescriptor],
    corner_windows: &[CornerWindowDescriptor],
    columns: &[ColumnDescriptor],
) -> IndexedArchTopologyOutput {
    let mut wall_entities = Vec::with_capacity(walls.len());
    let mut opening_entities = Vec::with_capacity(openings.len());
    let mut corner_window_entities = Vec::with_capacity(corner_windows.len());
    let mut column_entities = Vec::with_capacity(columns.len());

    let mut wall_by_handle: HashMap<u64, usize> = HashMap::with_capacity(walls.len());
    for (idx, w) in walls.iter().enumerate() {
        if w.handle != 0 {
            wall_by_handle.insert(w.handle, idx);
        }
    }

    let mut opening_by_handle: HashMap<u64, usize> = HashMap::with_capacity(openings.len());
    let mut openings_by_wall: HashMap<u64, Vec<usize>> = HashMap::new();
    for (idx, op) in openings.iter().enumerate() {
        if op.handle != 0 {
            opening_by_handle.insert(op.handle, idx);
        }
        if op.host_wall_id != 0 {
            openings_by_wall
                .entry(op.host_wall_id)
                .or_default()
                .push(idx);
        }
    }

    let mut cws_by_wall: HashMap<u64, Vec<(usize, bool)>> = HashMap::new();
    for (idx, cw) in corner_windows.iter().enumerate() {
        if cw.wall1_id != 0 {
            cws_by_wall
                .entry(cw.wall1_id)
                .or_default()
                .push((idx, true));
        }
        if cw.wall2_id != 0 && cw.wall2_id != cw.wall1_id {
            cws_by_wall
                .entry(cw.wall2_id)
                .or_default()
                .push((idx, false));
        }
    }

    let mut cols_by_wall: HashMap<u64, Vec<usize>> = HashMap::new();
    for (idx, col) in columns.iter().enumerate() {
        let mut seen_walls: HashSet<u64> = HashSet::new();
        for &wh in &col.wall_ids {
            if wh != 0 && wh != col.handle && seen_walls.insert(wh) {
                cols_by_wall.entry(wh).or_default().push(idx);
            }
        }
    }

    // 1. Emit each wall clipped against all hosted openings, corner windows, and linked columns.
    for w in walls {
        let dx = w.end_pt[0] - w.start_pt[0];
        let dy = w.end_pt[1] - w.start_pt[1];
        let len = dx.hypot(dy);
        if len <= 1.0e-6 {
            wall_entities.push(emit_wall_geometry(w, &[]));
            continue;
        }
        let tx = dx / len;
        let ty = dy / len;
        let nx = -ty;
        let ny = tx;

        let mut cuts: Vec<(f64, f64)> = Vec::new();
        // Explicit HashSet<u64> cycle guard blocking self-references and mutual handle cycles.
        let mut visited: HashSet<u64> = HashSet::new();
        if w.handle != 0 {
            visited.insert(w.handle);
        }

        // 1a. Forward links from `wall.opening_ids`
        for &oh in &w.opening_ids {
            if oh == 0 || !visited.insert(oh) {
                continue;
            }
            if let Some(&op_idx) = opening_by_handle.get(&oh) {
                let op = &openings[op_idx];
                let s =
                    (op.center_pt[0] - w.start_pt[0]) * tx + (op.center_pt[1] - w.start_pt[1]) * ty;
                let hw = op.width * 0.5;
                cuts.push((s - hw, s + hw));
            }
        }

        // 1b. Reverse links from `opening.host_wall_id == w.handle`
        if w.handle != 0 {
            if let Some(op_indices) = openings_by_wall.get(&w.handle) {
                for &op_idx in op_indices {
                    let op = &openings[op_idx];
                    if op.handle != 0 && !visited.insert(op.handle) {
                        continue;
                    }
                    let s = (op.center_pt[0] - w.start_pt[0]) * tx
                        + (op.center_pt[1] - w.start_pt[1]) * ty;
                    let hw = op.width * 0.5;
                    cuts.push((s - hw, s + hw));
                }
            }
        }

        // 1c. Corner windows referencing this wall
        if w.handle != 0 {
            if let Some(cw_list) = cws_by_wall.get(&w.handle) {
                for &(cw_idx, is_wall1) in cw_list {
                    let cw = &corner_windows[cw_idx];
                    if cw.handle != 0 && !visited.insert(cw.handle) {
                        continue;
                    }
                    let s_corner = (cw.corner_pt[0] - w.start_pt[0]) * tx
                        + (cw.corner_pt[1] - w.start_pt[1]) * ty;
                    let cw_len = if is_wall1 { cw.len1 } else { cw.len2 };
                    if s_corner <= len * 0.5 {
                        cuts.push((s_corner, s_corner + cw_len));
                    } else {
                        cuts.push((s_corner - cw_len, s_corner));
                    }
                }
            }
        }

        // 1d. Columns linked to this wall
        if w.handle != 0 {
            if let Some(col_indices) = cols_by_wall.get(&w.handle) {
                for &col_idx in col_indices {
                    let col = &columns[col_idx];
                    if col.handle != 0 && !visited.insert(col.handle) {
                        continue;
                    }
                    if let Some((min_s, max_s)) = project_column_cut_on_wall(
                        col,
                        w.start_pt,
                        [tx, ty],
                        [nx, ny],
                        w.left_w,
                        w.right_w,
                    ) {
                        cuts.push((min_s, max_s));
                    }
                }
            }
        }

        wall_entities.push(emit_wall_geometry(w, &cuts));
    }

    // 2. Emit each opening using its host wall's resolved thickness and direction.
    for op in openings {
        let (wall_thick, wall_dir) = if let Some(&w_idx) = wall_by_handle.get(&op.host_wall_id) {
            let w = &walls[w_idx];
            (
                w.left_w + w.right_w,
                Some([w.end_pt[0] - w.start_pt[0], w.end_pt[1] - w.start_pt[1]]),
            )
        } else {
            (200.0, None)
        };
        opening_entities.push(emit_opening_geometry(op, wall_thick, wall_dir));
    }

    // 3. Emit each corner window with resolved wall directions & thicknesses.
    for cw in corner_windows {
        let dir1 = wall_by_handle
            .get(&cw.wall1_id)
            .map(|&idx| wall_direction_from_corner(&walls[idx], cw.corner_pt));
        let dir2 = wall_by_handle
            .get(&cw.wall2_id)
            .map(|&idx| wall_direction_from_corner(&walls[idx], cw.corner_pt));
        corner_window_entities.push(emit_corner_window_geometry(cw, dir1, dir2));
    }

    // 4. Emit each column.
    for col in columns {
        column_entities.push(emit_column_geometry(col));
    }

    IndexedArchTopologyOutput {
        wall_entities,
        opening_entities,
        corner_window_entities,
        column_entities,
    }
}

/// Solves architectural wall-opening/corner-window/column boolean clipping in a single pass
/// using explicit `HashSet<u64>` visited-handle cycle guards.
#[must_use]
pub fn solve_arch_topology(
    walls: &[WallDescriptor],
    openings: &[OpeningDescriptor],
    corner_windows: &[CornerWindowDescriptor],
    columns: &[ColumnDescriptor],
) -> Vec<CadEntity> {
    let indexed = solve_arch_topology_indexed(walls, openings, corner_windows, columns);
    let mut out = Vec::new();
    for mut v in indexed.wall_entities {
        out.append(&mut v);
    }
    for mut v in indexed.opening_entities {
        out.append(&mut v);
    }
    for mut v in indexed.corner_window_entities {
        out.append(&mut v);
    }
    for mut v in indexed.column_entities {
        out.append(&mut v);
    }
    out
}

fn wall_direction_from_corner(w: &WallDescriptor, corner: [f64; 3]) -> ([f64; 2], f64) {
    let dx = w.end_pt[0] - w.start_pt[0];
    let dy = w.end_pt[1] - w.start_pt[1];
    let len = dx.hypot(dy);
    let thick = w.left_w + w.right_w;
    if len <= 1.0e-6 {
        return ([1.0, 0.0], thick);
    }
    let tx = dx / len;
    let ty = dy / len;
    let s_corner = (corner[0] - w.start_pt[0]) * tx + (corner[1] - w.start_pt[1]) * ty;
    if s_corner <= len * 0.5 {
        ([tx, ty], thick)
    } else {
        ([-tx, -ty], thick)
    }
}

fn project_column_cut_on_wall(
    col: &ColumnDescriptor,
    wall_start: [f64; 3],
    t: [f64; 2],
    n: [f64; 2],
    left_w: f64,
    right_w: f64,
) -> Option<(f64, f64)> {
    if col.loop_2d.vertices.is_empty() {
        return None;
    }
    let mut min_s = f64::INFINITY;
    let mut max_s = f64::NEG_INFINITY;
    let mut min_n = f64::INFINITY;
    let mut max_n = f64::NEG_INFINITY;
    for v in &col.loop_2d.vertices {
        let rx = v.pt[0] - wall_start[0];
        let ry = v.pt[1] - wall_start[1];
        let s = rx * t[0] + ry * t[1];
        let d = rx * n[0] + ry * n[1];
        min_s = min_s.min(s);
        max_s = max_s.max(s);
        min_n = min_n.min(d);
        max_n = max_n.max(d);
    }
    // Only clip wall if column perpendicular projection overlaps the wall cross-section [-right_w, +left_w].
    if max_n < -right_w - 1.0 || min_n > left_w + 1.0 {
        return None;
    }
    if max_s > min_s + 1.0e-4 {
        Some((min_s, max_s))
    } else {
        None
    }
}

/// 2D R-Tree entry indexing one MEP linear segment by its XY expanded bounding box.
#[derive(Clone, Debug)]
struct MepRTreeEntry {
    idx: usize,
    envelope: AABB<[f64; 2]>,
}

impl RTreeObject for MepRTreeEntry {
    type Envelope = AABB<[f64; 2]>;

    fn envelope(&self) -> Self::Envelope {
        self.envelope
    }
}

/// Solves MEP over/under crossings in `O(N log N)` using an `rstar` 2D R-Tree (capped at
/// `100,000` segments, `256` candidate checks per segment, and `250,000` total pair checks),
/// returning per-segment geometry vectors so callers preserve exact original draw order.
///
/// Rules:
/// - Evaluates interpolated `z_i(t)` vs `z_j(t)` at the exact 2D crossing point.
/// - When `|dZ| <= 1e-3`: same-elevation tee/cross -> do NOT break centerlines.
/// - When `|dZ| > 1e-3`: the lower segment receives an occluded interval under the upper segment:
///   - Lower single-line pipes split with a crossing gap.
///   - Lower double-line ducts / double-line pipes / cable trays emit exposed solid spans and
///     occluded `ACI 9` `HIDDEN` dashed spans (setting `needs_hidden_linetype = true`).
#[must_use]
pub fn solve_mep_topology_indexed(segments: &[MepSegmentDescriptor]) -> IndexedMepTopologyOutput {
    if segments.is_empty() {
        return IndexedMepTopologyOutput::default();
    }

    let indexed_count = segments.len().min(MAX_MEP_RTREE_SEGMENTS);
    let mut entries = Vec::with_capacity(indexed_count);
    for (idx, seg) in segments[..indexed_count].iter().enumerate() {
        let hw = seg.half_width();
        let mut min_x = seg.start_pt[0].min(seg.end_pt[0]);
        let mut max_x = seg.start_pt[0].max(seg.end_pt[0]);
        let mut min_y = seg.start_pt[1].min(seg.end_pt[1]);
        let mut max_y = seg.start_pt[1].max(seg.end_pt[1]);
        if let Some(mid) = seg.mid_pt {
            min_x = min_x.min(mid[0]);
            max_x = max_x.max(mid[0]);
            min_y = min_y.min(mid[1]);
            max_y = max_y.max(mid[1]);
        }
        min_x -= hw;
        max_x += hw;
        min_y -= hw;
        max_y += hw;
        if min_x.is_finite() && max_x.is_finite() && min_y.is_finite() && max_y.is_finite() {
            entries.push(MepRTreeEntry {
                idx,
                envelope: AABB::from_corners([min_x, min_y], [max_x, max_y]),
            });
        }
    }

    let tree = RTree::bulk_load(entries);
    let mut occluded_per_seg: Vec<Vec<(f64, f64)>> = vec![Vec::new(); segments.len()];
    let mut total_pair_checks = 0usize;

    for (i, seg_i) in segments[..indexed_count].iter().enumerate() {
        if total_pair_checks >= MAX_MEP_TOTAL_PAIR_CHECKS {
            break;
        }
        let hw_i = seg_i.half_width();
        let query = AABB::from_corners(
            [
                seg_i.start_pt[0].min(seg_i.end_pt[0]) - hw_i,
                seg_i.start_pt[1].min(seg_i.end_pt[1]) - hw_i,
            ],
            [
                seg_i.start_pt[0].max(seg_i.end_pt[0]) + hw_i,
                seg_i.start_pt[1].max(seg_i.end_pt[1]) + hw_i,
            ],
        );

        let mut cand_checks = 0usize;
        for candidate in tree.locate_in_envelope_intersecting(&query) {
            if cand_checks >= MAX_MEP_CANDIDATES_PER_SEG
                || total_pair_checks >= MAX_MEP_TOTAL_PAIR_CHECKS
            {
                break;
            }
            let j = candidate.idx;
            if j == i {
                continue;
            }
            cand_checks += 1;
            total_pair_checks += 1;

            let seg_j = &segments[j];
            // Quick Z-range rejection when neither endpoint of seg_j can exceed seg_i + eps.
            let max_z_j = seg_j.start_pt[2].max(seg_j.end_pt[2]);
            let min_z_i = seg_i.start_pt[2].min(seg_i.end_pt[2]);
            if max_z_j - min_z_i <= MEP_ELEVATION_DIFF_EPS {
                continue;
            }

            if let Some(interval) = compute_under_crossing_interval(seg_i, seg_j) {
                let occ = &mut occluded_per_seg[i];
                occ.push(interval);
                if occ.len() >= MAX_OCCLUDED_INTERVALS_PER_SEG {
                    merge_intervals_in_place(occ);
                    if occ.len() >= MAX_OCCLUDED_INTERVALS_PER_SEG {
                        break;
                    }
                }
            }
        }
    }

    let mut out = IndexedMepTopologyOutput {
        segment_entities: Vec::with_capacity(segments.len()),
        needs_hidden_linetype: false,
    };
    for (seg, occ) in segments.iter().zip(occluded_per_seg.iter()) {
        let (ents, needs_hidden) = emit_mep_segment_geometry(seg, occ);
        out.segment_entities.push(ents);
        out.needs_hidden_linetype |= needs_hidden;
    }
    out
}

/// Flattened wrapper around [`solve_mep_topology_indexed`].
#[must_use]
pub fn solve_mep_topology(segments: &[MepSegmentDescriptor]) -> TopologyOutput {
    let indexed = solve_mep_topology_indexed(segments);
    let mut entities = Vec::new();
    for mut v in indexed.segment_entities {
        entities.append(&mut v);
    }
    TopologyOutput {
        entities,
        needs_hidden_linetype: indexed.needs_hidden_linetype,
    }
}

fn merge_intervals_in_place(intervals: &mut Vec<(f64, f64)>) {
    if intervals.len() <= 1 {
        return;
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let mut write = 0usize;
    for read in 1..intervals.len() {
        let (lo, hi) = intervals[read];
        if lo <= intervals[write].1 + 1.0e-6 {
            intervals[write].1 = intervals[write].1.max(hi);
        } else {
            write += 1;
            intervals[write] = (lo, hi);
        }
    }
    intervals.truncate(write + 1);
}

/// Clips lower segment `seg_i`'s centerline against upper segment `seg_j`'s 2D oriented bounding box,
/// verifying interpolated `z_j(t_j) - z_i(t_i) > MEP_ELEVATION_DIFF_EPS` at the 2D crossing point,
/// and returning the occluded arc-length interval `(s0, s1)` along `seg_i` (`[0, len_i]`).
fn compute_under_crossing_interval(
    seg_i: &MepSegmentDescriptor,
    seg_j: &MepSegmentDescriptor,
) -> Option<(f64, f64)> {
    let dx_i = seg_i.end_pt[0] - seg_i.start_pt[0];
    let dy_i = seg_i.end_pt[1] - seg_i.start_pt[1];
    let len_i = dx_i.hypot(dy_i);
    if len_i <= 1.0e-6 {
        return None;
    }

    let dx_j = seg_j.end_pt[0] - seg_j.start_pt[0];
    let dy_j = seg_j.end_pt[1] - seg_j.start_pt[1];
    let len_j = dx_j.hypot(dy_j);
    if len_j <= 1.0e-6 {
        return None;
    }

    let tx_j = dx_j / len_j;
    let ty_j = dy_j / len_j;
    let nx_j = -ty_j;
    let ny_j = tx_j;

    // Transform seg_i endpoints into seg_j's local (u in [0, len_j], v in [-hw_j, +hw_j]) frame.
    let gap_margin = if seg_i.is_double_line { 0.0 } else { 25.0 };
    let hw_j = seg_j.half_width() + gap_margin;

    let rx0 = seg_i.start_pt[0] - seg_j.start_pt[0];
    let ry0 = seg_i.start_pt[1] - seg_j.start_pt[1];
    let u0 = rx0 * tx_j + ry0 * ty_j;
    let v0 = rx0 * nx_j + ry0 * ny_j;

    let rx1 = seg_i.end_pt[0] - seg_j.start_pt[0];
    let ry1 = seg_i.end_pt[1] - seg_j.start_pt[1];
    let u1 = rx1 * tx_j + ry1 * ty_j;
    let v1 = rx1 * nx_j + ry1 * ny_j;

    // Liang-Barsky clip of segment (u0, v0) -> (u1, v1) against box [0, len_j] x [-hw_j, +hw_j].
    let (t_min, t_max) = clip_segment_to_aabb(u0, v0, u1 - u0, v1 - v0, 0.0, len_j, -hw_j, hw_j)?;
    if t_max <= t_min + 1.0e-6 {
        return None;
    }

    // Interpolate Z along both segments at the 2D crossing midpoint to handle sloped pipes accurately.
    let t_mid_i = 0.5 * (t_min + t_max);
    let u_mid = u0 + t_mid_i * (u1 - u0);
    let t_mid_j = (u_mid / len_j).clamp(0.0, 1.0);
    let z_i_cross = seg_i.start_pt[2] + t_mid_i * (seg_i.end_pt[2] - seg_i.start_pt[2]);
    let z_j_cross = seg_j.start_pt[2] + t_mid_j * (seg_j.end_pt[2] - seg_j.start_pt[2]);
    let dz = z_j_cross - z_i_cross;
    if dz <= MEP_ELEVATION_DIFF_EPS {
        return None;
    }

    Some((t_min * len_i, t_max * len_i))
}

#[allow(clippy::too_many_arguments)]
fn clip_segment_to_aabb(
    x0: f64,
    y0: f64,
    dx: f64,
    dy: f64,
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
) -> Option<(f64, f64)> {
    let mut t0 = 0.0f64;
    let mut t1 = 1.0f64;

    let edges = [
        (-dx, x0 - min_x),
        (dx, max_x - x0),
        (-dy, y0 - min_y),
        (dy, max_y - y0),
    ];

    for (p, q) in edges {
        if p.abs() <= 1.0e-12 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }

    if t1 > t0 {
        Some((t0, t1))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aec::bitstream::{AecCurveLoop2d, AecCurveVertex2d};
    use crate::aec::mep::MepSystemKind;
    use crate::ir::{CadColor, CadEntityCommon, CadEntityKind};

    fn make_wall(
        handle: u64,
        start: [f64; 3],
        end: [f64; 3],
        opening_ids: Vec<u64>,
    ) -> WallDescriptor {
        WallDescriptor {
            handle,
            common: CadEntityCommon {
                handle,
                ..CadEntityCommon::default()
            },
            start_pt: start,
            end_pt: end,
            bulge: 0.0,
            left_w: 100.0,
            right_w: 100.0,
            mat_code: 60,
            insul_thick: 0.0,
            custom_loop: None,
            opening_ids,
            curtain: None,
        }
    }

    #[test]
    fn wall_opening_and_column_boolean_clipping_cuts_wall_and_guards_handle_cycles() {
        // Wall from x=0 to x=6000, hosting an opening at x=2000 (width=1000 -> cut [1500, 2500])
        // AND a self-cycle + duplicate opening handle + a column cutting [4800, 5200].
        let wall = make_wall(
            0x10,
            [0.0, 0.0, 0.0],
            [6000.0, 0.0, 0.0],
            vec![0x10, 0x20, 0x20],
        );
        let opening = OpeningDescriptor {
            handle: 0x20,
            common: CadEntityCommon {
                handle: 0x20,
                ..CadEntityCommon::default()
            },
            center_pt: [2000.0, 0.0, 0.0],
            width: 1000.0,
            rot_or_frame: 0.0,
            dir_vec: [1.0, 0.0, 0.0],
            swing_mask: 0,
            open_type: 0,
            leaf_ratio: 0.5,
            label: "M1021".to_string(),
            block2d_name: None,
            label_h_paper: None,
            explicit_label_rot: None,
            show_label: true,
            has_ext: false,
            host_wall_id: 0x10,
            unit_scale: 100.0,
        };
        let column = ColumnDescriptor {
            handle: 0x30,
            common: CadEntityCommon {
                handle: 0x30,
                ..CadEntityCommon::default()
            },
            ins_pt: [5000.0, 0.0, 0.0],
            loop_2d: AecCurveLoop2d {
                is_closed: true,
                vertices: vec![
                    AecCurveVertex2d {
                        pt: [4800.0, -200.0],
                        bulge: 0.0,
                    },
                    AecCurveVertex2d {
                        pt: [5200.0, -200.0],
                        bulge: 0.0,
                    },
                    AecCurveVertex2d {
                        pt: [5200.0, 200.0],
                        bulge: 0.0,
                    },
                    AecCurveVertex2d {
                        pt: [4800.0, 200.0],
                        bulge: 0.0,
                    },
                ],
            },
            wall_ids: vec![0x10, 0x30], // includes self-handle cycle
            mat_code: 60,
        };

        let ents = solve_arch_topology(&[wall], &[opening], &[], &[column]);
        // Wall should be split into 3 surviving concrete segments: [0, 1500], [2500, 4800], [5200, 6000]
        // plus 1 solid hatch from the column = 4 solid hatches total.
        let wall_hatches: Vec<_> = ents
            .iter()
            .filter(|e| {
                e.common.handle == 0x10
                    && matches!(e.kind, CadEntityKind::Hatch { is_solid: true, .. })
            })
            .collect();
        assert_eq!(
            wall_hatches.len(),
            3,
            "wall must split into 3 concrete hatch segments around opening & column"
        );
        // Verify no wall line spans across the opening gap x=2000.
        for e in &ents {
            if e.common.handle == 0x10 {
                if let CadEntityKind::Line { start, end } = e.kind {
                    let lo = start[0].min(end[0]);
                    let hi = start[0].max(end[0]);
                    assert!(
                        !(lo < 1990.0 && hi > 2010.0),
                        "wall sideline must not cross through opening gap: {start:?} -> {end:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn rstar_mep_crossing_splits_lower_pipe_and_dashes_lower_duct_but_preserves_same_z_tee() {
        let make_seg = |handle: u64,
                        kind: MepSystemKind,
                        sp: [f64; 3],
                        ep: [f64; 3],
                        width: f64,
                        is_double: bool| MepSegmentDescriptor {
            handle,
            common: CadEntityCommon {
                handle,
                ..CadEntityCommon::default()
            },
            system_kind: kind,
            start_pt: sp,
            end_pt: ep,
            mid_pt: None,
            width,
            is_double_line: is_double,
            show_centerline: true,
            show_rungs: false,
            rung_spacing: 0.0,
            edge_line_width: 0.0,
            label_top: String::new(),
            label_bottom: String::new(),
            unit_scale: 100.0,
        };

        // 1. Upper HVAC duct at Z=3500 running along Y: x=2000, y=0..4000, width=600
        let upper_duct = make_seg(
            1,
            MepSystemKind::HvacDuct,
            [2000.0, 0.0, 3500.0],
            [2000.0, 4000.0, 3500.0],
            600.0,
            true,
        );
        // 2. Lower single-line pipe at Z=2800 (|dZ|=700 > 1e-3) running along X: x=0..4000, y=1000
        let lower_pipe = make_seg(
            2,
            MepSystemKind::SinglePipe,
            [0.0, 1000.0, 2800.0],
            [4000.0, 1000.0, 2800.0],
            100.0,
            false,
        );
        // 3. Lower cable tray at Z=2500 (|dZ|=1000 > 1e-3) running along X: x=0..4000, y=2500, width=300
        let lower_tray = make_seg(
            3,
            MepSystemKind::CableTray,
            [0.0, 2500.0, 2500.0],
            [4000.0, 2500.0, 2500.0],
            300.0,
            true,
        );
        // 4. Same-elevation tee pipe at Z=2800 (|dZ|=0 <= 1e-3) crossing lower_pipe at x=3200, y=500..1500
        let same_z_tee = make_seg(
            4,
            MepSystemKind::SinglePipe,
            [3200.0, 500.0, 2800.0],
            [3200.0, 1500.0, 2800.0],
            100.0,
            false,
        );

        let res = solve_mep_topology(&[upper_duct, lower_pipe, lower_tray, same_z_tee]);
        assert!(
            res.needs_hidden_linetype,
            "lower cable tray must trigger HIDDEN linetype registration"
        );

        // Lower single-line pipe (handle=2): split into exactly 2 line segments around x=2000, NOT split at x=3200 (same-Z tee)!
        let pipe2_lines: Vec<_> = res
            .entities
            .iter()
            .filter(|e| e.common.handle == 2 && matches!(e.kind, CadEntityKind::Line { .. }))
            .collect();
        assert_eq!(
            pipe2_lines.len(),
            2,
            "lower single-line pipe must split at Z-crossing (x=2000) and NOT at same-Z tee (x=3200)"
        );

        // Same-Z tee pipe (handle=4): must remain 1 unbroken line segment!
        let pipe4_lines: Vec<_> = res
            .entities
            .iter()
            .filter(|e| e.common.handle == 4 && matches!(e.kind, CadEntityKind::Line { .. }))
            .collect();
        assert_eq!(
            pipe4_lines.len(),
            1,
            "same-elevation tee must remain unbroken"
        );

        // Lower cable tray (handle=3): must emit ACI 9 HIDDEN dashed segments under x=2000!
        let hidden_tray_lines: Vec<_> = res
            .entities
            .iter()
            .filter(|e| {
                e.common.handle == 3
                    && e.common.color == CadColor::Aci(9)
                    && e.common.linetype == "HIDDEN"
            })
            .collect();
        assert!(
            hidden_tray_lines.len() >= 2,
            "lower cable tray rails under upper duct must switch to ACI 9 HIDDEN"
        );
    }
}
