//! Compact Hilbert R-Tree spatial snap pack builder and sub-50us 7-level OSnap + primitive picker.
//!
//! Zero external geometry dependencies — designed to run identically natively and inside
//! `wasm32-unknown-unknown` (`< 256 KiB` total WASM budget).

use crate::xcf::{
    unpack_order_flags, XcfArcRecord, XcfClipVertex, XcfLineRecord, XcfRingLoop, XcfRingRecord,
    XcfRingVertex, XcfSnapSegRecord, XcfViewportRecord, ARC_FLAG_FULL_CIRCLE,
    LINE_FLAG_ARC_TESSELLATION, LINE_FLAG_DOT_POINT, LINE_FLAG_GLYPH_STROKE,
    LINE_FLAG_HATCH_PATTERN, LINE_FLAG_LINETYPE_DASH, LINE_FLAG_WIPEOUT_FRAME, RING_FLAG_IS_HATCH,
};
use bytemuck::{Pod, Zeroable};
use core::f64::consts::{FRAC_PI_2, PI, TAU};
use core::mem::size_of;

pub const SNAP_ENDPOINT: u32 = 1 << 0;
pub const SNAP_MIDPOINT: u32 = 1 << 1;
pub const SNAP_CENTER: u32 = 1 << 2;
pub const SNAP_QUADRANT: u32 = 1 << 3;
pub const SNAP_INTERSECTION: u32 = 1 << 4;
pub const SNAP_PERPENDICULAR: u32 = 1 << 5;
pub const SNAP_NEAREST: u32 = 1 << 6;
pub const SNAP_ALL: u32 = 0x7F;

pub const SNAP_CHUNK_LIN0: u8 = 0;
pub const SNAP_CHUNK_SEG0: u8 = 1;
pub const SNAP_CHUNK_ARC0: u8 = 2;
pub const SNAP_CHUNK_RNG0: u8 = 3;
pub const SNAP_CHUNK_RNL0: u8 = 4;
pub const SNAP_CHUNK_RNV0: u8 = 5;

const LIN0_SKIP_MASK: u8 = LINE_FLAG_GLYPH_STROKE
    | LINE_FLAG_WIPEOUT_FRAME
    | LINE_FLAG_ARC_TESSELLATION
    | LINE_FLAG_LINETYPE_DASH
    | LINE_FLAG_DOT_POINT
    | LINE_FLAG_HATCH_PATTERN;

const SNAP_PACK_MAGIC: [u8; 4] = *b"XSP1";
const SNAP_PACK_VERSION: u32 = 1;
const RTREE_FANOUT: usize = 16;
const MAX_INTERSECTION_CANDIDATES: usize = 512;

const LEAF_KIND_SEG: u32 = 0;
const LEAF_KIND_ARC: u32 = 1;
const LEAF_KIND_RING: u32 = 2;
const LEAF_KIND_SHIFT: u32 = 30;
const LEAF_IDX_MASK: u32 = (1 << LEAF_KIND_SHIFT) - 1;
const NODE_LEAF_BIT: u32 = 1 << 31;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct SnapPackHeader {
    magic: [u8; 4],
    version: u32,
    root_node: u32,
    node_count: u32,
    leaf_ref_count: u32,
    seg_count: u32,
    arc_count: u32,
    ring_count: u32,
    rnl_count: u32,
    rnv_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct BvhNode {
    bbox: [f32; 4],
    start: u32,
    count_and_leaf: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum SnapKind {
    Endpoint = 1,
    Midpoint = 2,
    Center = 3,
    Quadrant = 4,
    Intersection = 5,
    Perpendicular = 6,
    Nearest = 7,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapHit {
    pub pos_rte: [f64; 2],
    pub kind: SnapKind,
    pub slot_id: u16,
    pub entity_idx: u32,
    pub layer_id: u16,
    pub viewport_id: u8,
    pub dist_rte: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct SnapQuery<'a> {
    pub cursor_rte: [f64; 2],
    pub radius_rte: f64,
    pub mask: u32,
    pub base_point_rte: Option<[f64; 2]>,
    pub layer_visible_bitset: &'a [u32],
    pub locked_viewport_id: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SnapPickKind {
    Segment = 1,
    Arc = 2,
    Ring = 3,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapPickResult {
    pub kind: SnapPickKind,
    pub slot_id: u16,
    pub entity_idx: u32,
    pub layer_id: u16,
    pub viewport_id: u8,
    pub dist_rte: f64,
    pub p0_rte: [f64; 2],
    pub p1_rte: [f64; 2],
    pub center_rel_f64: [f64; 2],
    pub radius_f64: f64,
    pub start_angle_rad: f64,
    pub sweep_angle_rad: f64,
    pub area_f64: f64,
    pub perimeter_f64: f64,
    pub centroid_rte: [f64; 2],
    pub bbox_rte: [f32; 4],
    pub flags: u8,
}

/// Arbitrated `M-03 Mode A` closed `RNG0` ring pick result including `RNL0`/`RNV0` contour loops.
#[derive(Clone, Debug, PartialEq)]
pub struct RingPickResult {
    pub pick: SnapPickResult,
    pub loops_rte: Vec<Vec<[f64; 2]>>,
}

/// Compact $O(n \log n)$ in-place heapsort avoiding Rust std's large drift-sort WASM codegen.
pub(crate) fn compact_sort_by<T, F: FnMut(&T, &T) -> core::cmp::Ordering>(
    slice: &mut [T],
    mut cmp: F,
) {
    let n = slice.len();
    if n <= 1 {
        return;
    }
    let mut sift_down = |arr: &mut [T], mut root: usize, end: usize| loop {
        let child = root * 2 + 1;
        if child >= end {
            break;
        }
        let mut swap_idx = root;
        if cmp(&arr[swap_idx], &arr[child]) == core::cmp::Ordering::Less {
            swap_idx = child;
        }
        if child + 1 < end && cmp(&arr[swap_idx], &arr[child + 1]) == core::cmp::Ordering::Less {
            swap_idx = child + 1;
        }
        if swap_idx == root {
            return;
        }
        arr.swap(root, swap_idx);
        root = swap_idx;
    };
    for start in (0..=(n - 2) / 2).rev() {
        sift_down(slice, start, n);
    }
    for end in (1..n).rev() {
        slice.swap(0, end);
        sift_down(slice, 0, end);
    }
}

fn xy_to_hilbert_u16(x: u32, y: u32) -> u32 {
    let n = 65_536u32;
    let mut rx_x = x.min(n - 1);
    let mut ry_y = y.min(n - 1);
    let mut d = 0u32;
    let mut s = n / 2;
    while s > 0 {
        let rx = u32::from((rx_x & s) > 0);
        let ry = u32::from((ry_y & s) > 0);
        d += s * s * ((3 * rx) ^ ry);
        if ry == 0 {
            if rx == 1 {
                rx_x = (n - 1).wrapping_sub(rx_x);
                ry_y = (n - 1).wrapping_sub(ry_y);
            }
            core::mem::swap(&mut rx_x, &mut ry_y);
        }
        s /= 2;
    }
    d
}

fn merge_bbox(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn bbox_intersects(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

fn arc_bbox_rte(arc: &XcfArcRecord) -> [f32; 4] {
    let cx = arc.center_rel_f64[0];
    let cy = arc.center_rel_f64[1];
    let r = arc.radius_f64.abs();
    [
        (cx - r) as f32,
        (cy - r) as f32,
        (cx + r) as f32,
        (cy + r) as f32,
    ]
}

/// Streaming builder ingesting `LIN0`/`SEG0`/`ARC0`/`RNG0`/`RNL0`/`RNV0` in bounded slices
/// (e.g. `256 KiB`) and emitting a flat packed Hilbert R-Tree byte buffer (`XSP1`).
pub struct SnapPackBuilder {
    active_chunk: u8,
    rec_size: usize,
    rec_buf: [u8; 64],
    rec_filled: usize,
    segs: Vec<XcfSnapSegRecord>,
    arcs: Vec<XcfArcRecord>,
    rings: Vec<XcfRingRecord>,
    ring_loops: Vec<XcfRingLoop>,
    ring_verts: Vec<XcfRingVertex>,
}

impl Default for SnapPackBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl SnapPackBuilder {
    #[must_use]
    pub fn new() -> Self {
        Self {
            active_chunk: SNAP_CHUNK_LIN0,
            rec_size: size_of::<XcfLineRecord>(),
            rec_buf: [0; 64],
            rec_filled: 0,
            segs: Vec::new(),
            arcs: Vec::new(),
            rings: Vec::new(),
            ring_loops: Vec::new(),
            ring_verts: Vec::new(),
        }
    }

    pub fn begin_chunk(&mut self, chunk_kind: u8) {
        self.active_chunk = chunk_kind;
        self.rec_filled = 0;
        self.rec_size = match chunk_kind {
            SNAP_CHUNK_LIN0 => size_of::<XcfLineRecord>(),
            SNAP_CHUNK_SEG0 => size_of::<XcfSnapSegRecord>(),
            SNAP_CHUNK_ARC0 => size_of::<XcfArcRecord>(),
            SNAP_CHUNK_RNG0 => size_of::<XcfRingRecord>(),
            SNAP_CHUNK_RNL0 => size_of::<XcfRingLoop>(),
            SNAP_CHUNK_RNV0 => size_of::<XcfRingVertex>(),
            _ => 0,
        };
    }

    pub fn begin_lin0(&mut self) {
        self.begin_chunk(SNAP_CHUNK_LIN0);
    }
    pub fn begin_seg0(&mut self) {
        self.begin_chunk(SNAP_CHUNK_SEG0);
    }
    pub fn begin_arc0(&mut self) {
        self.begin_chunk(SNAP_CHUNK_ARC0);
    }
    pub fn begin_rng0(&mut self) {
        self.begin_chunk(SNAP_CHUNK_RNG0);
    }
    pub fn begin_rnl0(&mut self) {
        self.begin_chunk(SNAP_CHUNK_RNL0);
    }
    pub fn begin_rnv0(&mut self) {
        self.begin_chunk(SNAP_CHUNK_RNV0);
    }

    pub fn push_bytes(&mut self, mut slice: &[u8]) {
        let rec_sz = self.rec_size;
        if rec_sz == 0 {
            return;
        }
        while !slice.is_empty() {
            if self.rec_filled == 0 && slice.len() >= rec_sz {
                self.ingest_record(&slice[..rec_sz]);
                slice = &slice[rec_sz..];
            } else {
                let need = rec_sz - self.rec_filled;
                let take = need.min(slice.len());
                self.rec_buf[self.rec_filled..self.rec_filled + take]
                    .copy_from_slice(&slice[..take]);
                self.rec_filled += take;
                slice = &slice[take..];
                if self.rec_filled == rec_sz {
                    let mut tmp = [0u8; 64];
                    tmp[..rec_sz].copy_from_slice(&self.rec_buf[..rec_sz]);
                    self.rec_filled = 0;
                    self.ingest_record(&tmp[..rec_sz]);
                }
            }
        }
    }

    fn ingest_record(&mut self, rec: &[u8]) {
        match self.active_chunk {
            SNAP_CHUNK_LIN0 => {
                let line: XcfLineRecord = bytemuck::pod_read_unaligned(rec);
                let flags = unpack_order_flags(line.order_and_flags);
                if (flags & LIN0_SKIP_MASK) != 0 {
                    return;
                }
                if !line.p0[0].is_finite()
                    || !line.p0[1].is_finite()
                    || !line.p1[0].is_finite()
                    || !line.p1[1].is_finite()
                {
                    return;
                }
                self.segs.push(XcfSnapSegRecord {
                    p0_rte: line.p0,
                    p1_rte: line.p1,
                    entity_idx: line.entity_idx,
                    layer_id: line.layer_id,
                    viewport_id: line.viewport_id,
                    flags: 0,
                });
            }
            SNAP_CHUNK_SEG0 => {
                let seg: XcfSnapSegRecord = bytemuck::pod_read_unaligned(rec);
                if seg.p0_rte[0].is_finite()
                    && seg.p0_rte[1].is_finite()
                    && seg.p1_rte[0].is_finite()
                    && seg.p1_rte[1].is_finite()
                {
                    self.segs.push(seg);
                }
            }
            SNAP_CHUNK_ARC0 => {
                let arc: XcfArcRecord = bytemuck::pod_read_unaligned(rec);
                if arc.center_rel_f64[0].is_finite()
                    && arc.center_rel_f64[1].is_finite()
                    && arc.radius_f64.is_finite()
                    && arc.radius_f64 > 0.0
                {
                    self.arcs.push(arc);
                }
            }
            SNAP_CHUNK_RNG0 => {
                let ring: XcfRingRecord = bytemuck::pod_read_unaligned(rec);
                if ring.bbox_rte.iter().all(|v| v.is_finite()) {
                    self.rings.push(ring);
                }
            }
            SNAP_CHUNK_RNL0 => {
                let rnl: XcfRingLoop = bytemuck::pod_read_unaligned(rec);
                self.ring_loops.push(rnl);
            }
            SNAP_CHUNK_RNV0 => {
                let rnv: XcfRingVertex = bytemuck::pod_read_unaligned(rec);
                self.ring_verts.push(rnv);
            }
            _ => {}
        }
    }

    /// Packs all ingested snap primitives into a flat Hilbert R-Tree byte buffer (`XSP1`).
    #[must_use]
    pub fn finish(self) -> Vec<u8> {
        let total_items = self.segs.len() + self.arcs.len() + self.rings.len();
        let mut items: Vec<(u32, u32, [f32; 4])> = Vec::with_capacity(total_items);

        let mut g_min_x = f32::INFINITY;
        let mut g_min_y = f32::INFINITY;
        let mut g_max_x = f32::NEG_INFINITY;
        let mut g_max_y = f32::NEG_INFINITY;

        let mut push_item = |kind: u32, idx: usize, bbox: [f32; 4]| {
            if idx as u32 > LEAF_IDX_MASK {
                return;
            }
            g_min_x = g_min_x.min(bbox[0]);
            g_min_y = g_min_y.min(bbox[1]);
            g_max_x = g_max_x.max(bbox[2]);
            g_max_y = g_max_y.max(bbox[3]);
            items.push((0, (kind << LEAF_KIND_SHIFT) | (idx as u32), bbox));
        };

        for (i, s) in self.segs.iter().enumerate() {
            let bbox = [
                s.p0_rte[0].min(s.p1_rte[0]),
                s.p0_rte[1].min(s.p1_rte[1]),
                s.p0_rte[0].max(s.p1_rte[0]),
                s.p0_rte[1].max(s.p1_rte[1]),
            ];
            push_item(LEAF_KIND_SEG, i, bbox);
        }
        for (i, a) in self.arcs.iter().enumerate() {
            push_item(LEAF_KIND_ARC, i, arc_bbox_rte(a));
        }
        for (i, r) in self.rings.iter().enumerate() {
            push_item(LEAF_KIND_RING, i, r.bbox_rte);
        }

        let span_x = if g_min_x.is_finite() {
            f64::from(g_max_x - g_min_x).max(1.0e-9)
        } else {
            1.0
        };
        let span_y = if g_min_y.is_finite() {
            f64::from(g_max_y - g_min_y).max(1.0e-9)
        } else {
            1.0
        };
        for item in &mut items {
            let cx = 0.5 * (f64::from(item.2[0]) + f64::from(item.2[2]));
            let cy = 0.5 * (f64::from(item.2[1]) + f64::from(item.2[3]));
            let u = ((cx - f64::from(g_min_x)) / span_x).clamp(0.0, 1.0);
            let v = ((cy - f64::from(g_min_y)) / span_y).clamp(0.0, 1.0);
            let hx = (u * 65_535.0) as u32;
            let hy = (v * 65_535.0) as u32;
            item.0 = xy_to_hilbert_u16(hx, hy);
        }
        compact_sort_by(&mut items, |a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        let leaf_refs: Vec<u32> = items.iter().map(|it| it.1).collect();
        let mut nodes: Vec<BvhNode> = Vec::new();
        let mut root_node = u32::MAX;

        if !items.is_empty() {
            // Level 0: leaf nodes
            let mut level_start = 0usize;
            for chunk_start in (0..items.len()).step_by(RTREE_FANOUT) {
                let chunk_end = (chunk_start + RTREE_FANOUT).min(items.len());
                let mut bbox = items[chunk_start].2;
                for it in &items[chunk_start + 1..chunk_end] {
                    bbox = merge_bbox(bbox, it.2);
                }
                nodes.push(BvhNode {
                    bbox,
                    start: chunk_start as u32,
                    count_and_leaf: NODE_LEAF_BIT | ((chunk_end - chunk_start) as u32),
                });
            }
            let mut level_end = nodes.len();

            // Upper internal levels until 1 root remains
            while level_end - level_start > 1 {
                let next_start = nodes.len();
                for group_start in (level_start..level_end).step_by(RTREE_FANOUT) {
                    let group_end = (group_start + RTREE_FANOUT).min(level_end);
                    let mut bbox = nodes[group_start].bbox;
                    for n in &nodes[group_start + 1..group_end] {
                        bbox = merge_bbox(bbox, n.bbox);
                    }
                    nodes.push(BvhNode {
                        bbox,
                        start: group_start as u32,
                        count_and_leaf: (group_end - group_start) as u32,
                    });
                }
                level_start = next_start;
                level_end = nodes.len();
            }
            root_node = level_start as u32;
        }

        let header = SnapPackHeader {
            magic: SNAP_PACK_MAGIC,
            version: SNAP_PACK_VERSION,
            root_node,
            node_count: nodes.len() as u32,
            leaf_ref_count: leaf_refs.len() as u32,
            seg_count: self.segs.len() as u32,
            arc_count: self.arcs.len() as u32,
            ring_count: self.rings.len() as u32,
            rnl_count: self.ring_loops.len() as u32,
            rnv_count: self.ring_verts.len() as u32,
        };

        let total_bytes = size_of::<SnapPackHeader>()
            + nodes.len() * size_of::<BvhNode>()
            + leaf_refs.len() * size_of::<u32>()
            + self.segs.len() * size_of::<XcfSnapSegRecord>()
            + self.arcs.len() * size_of::<XcfArcRecord>()
            + self.rings.len() * size_of::<XcfRingRecord>()
            + self.ring_loops.len() * size_of::<XcfRingLoop>()
            + self.ring_verts.len() * size_of::<XcfRingVertex>();
        let mut out = Vec::with_capacity(total_bytes);
        out.extend_from_slice(bytemuck::bytes_of(&header));
        out.extend_from_slice(bytemuck::cast_slice(&nodes));
        out.extend_from_slice(bytemuck::cast_slice(&leaf_refs));
        out.extend_from_slice(bytemuck::cast_slice(&self.segs));
        out.extend_from_slice(bytemuck::cast_slice(&self.arcs));
        out.extend_from_slice(bytemuck::cast_slice(&self.rings));
        out.extend_from_slice(bytemuck::cast_slice(&self.ring_loops));
        out.extend_from_slice(bytemuck::cast_slice(&self.ring_verts));
        out
    }
}

struct MountedSnapSlot {
    slot_id: u16,
    root_node: u32,
    nodes: Vec<BvhNode>,
    leaf_refs: Vec<u32>,
    segs: Vec<XcfSnapSegRecord>,
    arcs: Vec<XcfArcRecord>,
    rings: Vec<XcfRingRecord>,
    ring_loops: Vec<XcfRingLoop>,
    ring_verts: Vec<XcfRingVertex>,
}

fn read_vec_from_slice<T: Pod>(
    bytes: &[u8],
    cursor: &mut usize,
    count: usize,
) -> Result<Vec<T>, &'static str> {
    let byte_len = count
        .checked_mul(size_of::<T>())
        .ok_or("snap pack length overflow")?;
    let end = cursor
        .checked_add(byte_len)
        .ok_or("snap pack cursor overflow")?;
    let slice = bytes.get(*cursor..end).ok_or("truncated snap pack")?;
    *cursor = end;
    if slice.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = vec![T::zeroed(); count];
    bytemuck::cast_slice_mut::<T, u8>(&mut out).copy_from_slice(slice);
    Ok(out)
}

/// Checks whether a point `pt_rte` lies inside a paper-space viewport's clip boundary:
/// - `clip_vert_count >= 3`: even-odd ray-casting test over `VPC0[start..start+count]`
/// - `clip_vert_count == 0`: axis-aligned rectangle `paper_center_rte ± 0.5 * paper_size`
#[must_use]
pub fn point_in_viewport_clip(
    pt_rte: [f64; 2],
    vp: &XcfViewportRecord,
    clip_verts: &[XcfClipVertex],
) -> bool {
    if vp.clip_vert_count >= 3 {
        let start = vp.clip_vert_start as usize;
        let end = start.saturating_add(vp.clip_vert_count as usize);
        if let Some(poly) = clip_verts.get(start..end) {
            return point_in_poly_evenodd_f32(pt_rte, poly);
        }
        return false;
    }
    let hx = 0.5 * f64::from(vp.paper_size[0]).abs();
    let hy = 0.5 * f64::from(vp.paper_size[1]).abs();
    let dx = (pt_rte[0] - f64::from(vp.paper_center_rte[0])).abs();
    let dy = (pt_rte[1] - f64::from(vp.paper_center_rte[1])).abs();
    dx <= hx + 1.0e-6 && dy <= hy + 1.0e-6
}

fn point_in_poly_evenodd_f32(pt: [f64; 2], poly: &[[f32; 2]]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let xi = f64::from(poly[i][0]);
        let yi = f64::from(poly[i][1]);
        let xj = f64::from(poly[j][0]);
        let yj = f64::from(poly[j][1]);
        let crosses = (yi > pt[1]) != (yj > pt[1]);
        if crosses {
            let x_int = (xj - xi) * (pt[1] - yi) / (yj - yi) + xi;
            if pt[0] < x_int {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

fn point_in_ring_evenodd(
    pt: [f64; 2],
    ring: &XcfRingRecord,
    loops: &[XcfRingLoop],
    verts: &[XcfRingVertex],
) -> bool {
    if pt[0] < f64::from(ring.bbox_rte[0]) - 1e-6
        || pt[0] > f64::from(ring.bbox_rte[2]) + 1e-6
        || pt[1] < f64::from(ring.bbox_rte[1]) - 1e-6
        || pt[1] > f64::from(ring.bbox_rte[3]) + 1e-6
    {
        return false;
    }
    let l_start = ring.loop_start as usize;
    let l_end = l_start.saturating_add(ring.loop_count as usize);
    let Some(ring_loops) = loops.get(l_start..l_end) else {
        return false;
    };
    let mut inside = false;
    for lp in ring_loops {
        let v_start = lp.vert_start as usize;
        let v_end = v_start.saturating_add(lp.vert_count as usize);
        let Some(vs) = verts.get(v_start..v_end) else {
            continue;
        };
        let n = vs.len();
        if n < 3 {
            continue;
        }
        let mut j = n - 1;
        for i in 0..n {
            let xi = f64::from(vs[i].pos_rte[0]);
            let yi = f64::from(vs[i].pos_rte[1]);
            let xj = f64::from(vs[j].pos_rte[0]);
            let yj = f64::from(vs[j].pos_rte[1]);
            if ((yi > pt[1]) != (yj > pt[1])) && (pt[0] < (xj - xi) * (pt[1] - yi) / (yj - yi) + xi)
            {
                inside = !inside;
            }
            j = i;
        }
    }
    inside
}

#[inline]
fn is_layer_visible(layer_id: u16, bitset: &[u32]) -> bool {
    if bitset.is_empty() {
        return true;
    }
    let word = (layer_id as usize) >> 5;
    let bit = (layer_id as u32) & 31;
    bitset.get(word).is_some_and(|w| (*w & (1u32 << bit)) != 0)
}

#[inline]
fn wrap_tau_snap(a: f64) -> f64 {
    if !a.is_finite() || a.abs() > 1.0e15 {
        return 0.0;
    }
    let r = a - (a / TAU).floor() * TAU;
    if !(0.0..TAU).contains(&r) {
        0.0
    } else {
        r
    }
}

#[inline]
fn angle_in_arc(theta: f64, arc: &XcfArcRecord) -> bool {
    if (arc.flags & ARC_FLAG_FULL_CIRCLE) != 0 || arc.sweep_angle_rad.abs() >= TAU - 1.0e-9 {
        return true;
    }
    let s = arc.sweep_angle_rad;
    if s > 0.0 {
        let delta = wrap_tau_snap(theta - arc.start_angle_rad);
        delta <= s + 1.0e-9 || (TAU - delta) <= 1.0e-9
    } else {
        let delta = wrap_tau_snap(arc.start_angle_rad - theta);
        delta <= (-s) + 1.0e-9 || (TAU - delta) <= 1.0e-9
    }
}

#[inline]
fn arc_point(arc: &XcfArcRecord, angle: f64) -> [f64; 2] {
    let (s, c) = angle.sin_cos();
    [
        arc.center_rel_f64[0] + arc.radius_f64 * c,
        arc.center_rel_f64[1] + arc.radius_f64 * s,
    ]
}

fn closest_pt_on_seg(q: [f64; 2], a: [f64; 2], b: [f64; 2]) -> ([f64; 2], f64) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 1.0e-18 {
        (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let px = a[0] + t * dx;
    let py = a[1] + t * dy;
    let ex = q[0] - px;
    let ey = q[1] - py;
    ([px, py], ex * ex + ey * ey)
}

fn closest_pt_on_arc(q: [f64; 2], arc: &XcfArcRecord) -> ([f64; 2], f64) {
    let dx = q[0] - arc.center_rel_f64[0];
    let dy = q[1] - arc.center_rel_f64[1];
    let theta = if dx * dx + dy * dy > 1.0e-18 {
        dy.atan2(dx)
    } else {
        arc.start_angle_rad
    };
    if angle_in_arc(theta, arc) {
        let p = arc_point(arc, theta);
        let ex = q[0] - p[0];
        let ey = q[1] - p[1];
        return (p, ex * ex + ey * ey);
    }
    let p0 = arc_point(arc, arc.start_angle_rad);
    let p1 = arc_point(arc, arc.start_angle_rad + arc.sweep_angle_rad);
    let d0 = (q[0] - p0[0]).powi(2) + (q[1] - p0[1]).powi(2);
    let d1 = (q[0] - p1[0]).powi(2) + (q[1] - p1[1]).powi(2);
    if d0 <= d1 {
        (p0, d0)
    } else {
        (p1, d1)
    }
}

#[derive(Clone, Copy)]
enum CandPrim {
    Seg(XcfSnapSegRecord),
    Arc(XcfArcRecord),
}

#[derive(Clone, Copy)]
struct QueryCandidate {
    dist_sq: f64,
    slot_id: u16,
    entity_idx: u32,
    layer_id: u16,
    viewport_id: u8,
    prim: CandPrim,
}

fn line_line_intersect(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> Option<[f64; 2]> {
    let dax = a1[0] - a0[0];
    let day = a1[1] - a0[1];
    let dbx = b1[0] - b0[0];
    let dby = b1[1] - b0[1];
    let cross = dax * dby - day * dbx;
    let scale = (dax * dax + day * day).sqrt() * (dbx * dbx + dby * dby).sqrt();
    if scale <= 1.0e-18 || cross.abs() <= 1.0e-12 * scale {
        return None;
    }
    let rx = b0[0] - a0[0];
    let ry = b0[1] - a0[1];
    let t = (rx * dby - ry * dbx) / cross;
    let u = (rx * day - ry * dax) / cross;
    if (-1.0e-9..=1.0 + 1.0e-9).contains(&t) && (-1.0e-9..=1.0 + 1.0e-9).contains(&u) {
        Some([a0[0] + t * dax, a0[1] + t * day])
    } else {
        None
    }
}

fn prim_endpoints(prim: &CandPrim) -> ([[f64; 2]; 2], usize) {
    match *prim {
        CandPrim::Seg(s) => (
            [
                [f64::from(s.p0_rte[0]), f64::from(s.p0_rte[1])],
                [f64::from(s.p1_rte[0]), f64::from(s.p1_rte[1])],
            ],
            2,
        ),
        CandPrim::Arc(a) => {
            if (a.flags & ARC_FLAG_FULL_CIRCLE) != 0 || a.sweep_angle_rad.abs() >= TAU - 1.0e-9 {
                ([[0.0; 2]; 2], 0)
            } else {
                (
                    [
                        arc_point(&a, a.start_angle_rad),
                        arc_point(&a, a.start_angle_rad + a.sweep_angle_rad),
                    ],
                    2,
                )
            }
        }
    }
}

#[inline(never)]
fn is_shared_entity_endpoint(pt: [f64; 2], a: &CandPrim, b: &CandPrim) -> bool {
    const EPS_SQ: f64 = 1.0e-8;
    let (ea, na) = prim_endpoints(a);
    let (eb, nb) = prim_endpoints(b);
    let near = |arr: &[[f64; 2]; 2], n: usize| {
        for p in &arr[..n] {
            let dx = pt[0] - p[0];
            let dy = pt[1] - p[1];
            if dx * dx + dy * dy <= EPS_SQ {
                return true;
            }
        }
        false
    };
    na > 0 && nb > 0 && near(&ea, na) && near(&eb, nb)
}

#[inline(never)]
fn make_pick_base(
    kind: SnapPickKind,
    slot_id: u16,
    entity_idx: u32,
    layer_id: u16,
    viewport_id: u8,
    dist_rte: f64,
    flags: u8,
) -> SnapPickResult {
    SnapPickResult {
        kind,
        slot_id,
        entity_idx,
        layer_id,
        viewport_id,
        dist_rte,
        p0_rte: [0.0; 2],
        p1_rte: [0.0; 2],
        center_rel_f64: [0.0; 2],
        radius_f64: 0.0,
        start_angle_rad: 0.0,
        sweep_angle_rad: 0.0,
        area_f64: 0.0,
        perimeter_f64: 0.0,
        centroid_rte: [0.0; 2],
        bbox_rte: [0.0; 4],
        flags,
    }
}

#[inline(never)]
fn update_best_pick(slot: &mut Option<SnapPickResult>, pick: SnapPickResult) {
    if slot.is_none_or(|cur| pick.dist_rte < cur.dist_rte) {
        *slot = Some(pick);
    }
}

fn prim_bbox_f32(prim: &CandPrim) -> [f32; 4] {
    match *prim {
        CandPrim::Seg(s) => [
            s.p0_rte[0].min(s.p1_rte[0]),
            s.p0_rte[1].min(s.p1_rte[1]),
            s.p0_rte[0].max(s.p1_rte[0]),
            s.p0_rte[1].max(s.p1_rte[1]),
        ],
        CandPrim::Arc(a) => arc_bbox_rte(&a),
    }
}

/// Returns `true` when segment `[p0, p1]` is a discrete chord of `arc` itself: both endpoints lie
/// on the arc's circle within `max(2e-3, r * 1e-4)`. Such a chord can only touch its own arc at
/// its endpoints, so `Line x Arc` must skip it to avoid phantom self-intersections.
fn is_arc_self_chord(p0: [f64; 2], p1: [f64; 2], arc: &XcfArcRecord) -> bool {
    let r = arc.radius_f64;
    let tol = (r * 1.0e-4).max(2.0e-3);
    let on_circle = |p: [f64; 2]| {
        let d = (p[0] - arc.center_rel_f64[0]).hypot(p[1] - arc.center_rel_f64[1]);
        (d - r).abs() <= tol
    };
    on_circle(p0) && on_circle(p1)
}

fn line_arc_intersect(p0: [f64; 2], p1: [f64; 2], arc: &XcfArcRecord, out: &mut Vec<[f64; 2]>) {
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let a = dx * dx + dy * dy;
    if a <= 1.0e-18 {
        return;
    }
    // Use perpendicular foot in circle-local coordinates to prevent catastrophic
    // `b*b - a*c` cancellation on very long (1e8-span) segments.
    let ux = p0[0] - arc.center_rel_f64[0];
    let uy = p0[1] - arc.center_rel_f64[1];
    let t_foot = -(ux * dx + uy * dy) / a;
    let fx = ux + t_foot * dx;
    let fy = uy + t_foot * dy;
    let perp_sq = fx * fx + fy * fy;
    let r_sq = arc.radius_f64 * arc.radius_f64;
    let rem = r_sq - perp_sq;
    if rem < -1.0e-10 * r_sq {
        return;
    }
    let dt = (rem.max(0.0) / a).sqrt();
    let ts = [t_foot - dt, t_foot + dt];
    let count = if dt <= 1.0e-12 { 1 } else { 2 };
    for &t in &ts[..count] {
        if (-1.0e-9..=1.0 + 1.0e-9).contains(&t) {
            let pt = [p0[0] + t * dx, p0[1] + t * dy];
            let theta = (pt[1] - arc.center_rel_f64[1]).atan2(pt[0] - arc.center_rel_f64[0]);
            if angle_in_arc(theta, arc) {
                out.push(pt);
            }
        }
    }
}

fn arc_arc_intersect(a: &XcfArcRecord, b: &XcfArcRecord, out: &mut Vec<[f64; 2]>) {
    let dx = b.center_rel_f64[0] - a.center_rel_f64[0];
    let dy = b.center_rel_f64[1] - a.center_rel_f64[1];
    let d = (dx * dx + dy * dy).sqrt();
    if d <= 1.0e-12
        || d > a.radius_f64 + b.radius_f64 + 1.0e-9
        || d < (a.radius_f64 - b.radius_f64).abs() - 1.0e-9
    {
        return;
    }
    let x = (a.radius_f64 * a.radius_f64 - b.radius_f64 * b.radius_f64 + d * d) / (2.0 * d);
    let h_sq = (a.radius_f64 * a.radius_f64 - x * x).max(0.0);
    let h = h_sq.sqrt();
    let mx = a.center_rel_f64[0] + (x / d) * dx;
    let my = a.center_rel_f64[1] + (x / d) * dy;
    let nx = -dy / d;
    let ny = dx / d;
    let pts = [[mx + h * nx, my + h * ny], [mx - h * nx, my - h * ny]];
    let count = if h <= 1.0e-12 { 1 } else { 2 };
    for &pt in &pts[..count] {
        let ta = (pt[1] - a.center_rel_f64[1]).atan2(pt[0] - a.center_rel_f64[0]);
        let tb = (pt[1] - b.center_rel_f64[1]).atan2(pt[0] - b.center_rel_f64[0]);
        if angle_in_arc(ta, a) && angle_in_arc(tb, b) {
            out.push(pt);
        }
    }
}

/// Multi-slot main-thread spatial snap engine combining `LOD0` (`slot_id = 0`) and
/// mounted `ProgressiveTile` slots (`slot_id = tile_id + 1`).
pub struct SnapScene {
    slots: Vec<MountedSnapSlot>,
    viewports: Vec<XcfViewportRecord>,
    clip_verts: Vec<XcfClipVertex>,
}

impl Default for SnapScene {
    fn default() -> Self {
        Self::new()
    }
}

impl SnapScene {
    #[must_use]
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            viewports: Vec::new(),
            clip_verts: Vec::new(),
        }
    }

    pub fn set_viewports(&mut self, viewports: &[XcfViewportRecord], clip_verts: &[XcfClipVertex]) {
        self.viewports.clear();
        self.viewports.extend_from_slice(viewports);
        self.clip_verts.clear();
        self.clip_verts.extend_from_slice(clip_verts);
    }

    pub fn set_viewports_bytes(
        &mut self,
        vpt0_bytes: &[u8],
        vpc0_bytes: &[u8],
    ) -> Result<(), &'static str> {
        let vpt_sz = size_of::<XcfViewportRecord>();
        let vpc_sz = size_of::<XcfClipVertex>();
        if !vpt0_bytes.len().is_multiple_of(vpt_sz) || !vpc0_bytes.len().is_multiple_of(vpc_sz) {
            return Err("invalid VPT0 or VPC0 byte length");
        }
        let mut c0 = 0usize;
        let mut c1 = 0usize;
        self.viewports = read_vec_from_slice(vpt0_bytes, &mut c0, vpt0_bytes.len() / vpt_sz)?;
        self.clip_verts = read_vec_from_slice(vpc0_bytes, &mut c1, vpc0_bytes.len() / vpc_sz)?;
        Ok(())
    }

    pub fn mount_slot(&mut self, slot_id: u16, pack_bytes: &[u8]) -> Result<(), &'static str> {
        let hdr_sz = size_of::<SnapPackHeader>();
        if pack_bytes.len() < hdr_sz {
            return Err("truncated snap pack header");
        }
        let hdr: SnapPackHeader = bytemuck::pod_read_unaligned(&pack_bytes[..hdr_sz]);
        if hdr.magic != SNAP_PACK_MAGIC || hdr.version != SNAP_PACK_VERSION {
            return Err("invalid snap pack magic or version");
        }
        let mut cursor = hdr_sz;
        let nodes =
            read_vec_from_slice::<BvhNode>(pack_bytes, &mut cursor, hdr.node_count as usize)?;
        let leaf_refs =
            read_vec_from_slice::<u32>(pack_bytes, &mut cursor, hdr.leaf_ref_count as usize)?;
        let segs = read_vec_from_slice::<XcfSnapSegRecord>(
            pack_bytes,
            &mut cursor,
            hdr.seg_count as usize,
        )?;
        let arcs =
            read_vec_from_slice::<XcfArcRecord>(pack_bytes, &mut cursor, hdr.arc_count as usize)?;
        let rings =
            read_vec_from_slice::<XcfRingRecord>(pack_bytes, &mut cursor, hdr.ring_count as usize)?;
        let ring_loops =
            read_vec_from_slice::<XcfRingLoop>(pack_bytes, &mut cursor, hdr.rnl_count as usize)?;
        let ring_verts =
            read_vec_from_slice::<XcfRingVertex>(pack_bytes, &mut cursor, hdr.rnv_count as usize)?;

        let slot = MountedSnapSlot {
            slot_id,
            root_node: hdr.root_node,
            nodes,
            leaf_refs,
            segs,
            arcs,
            rings,
            ring_loops,
            ring_verts,
        };
        if let Some(pos) = self.slots.iter().position(|s| s.slot_id == slot_id) {
            self.slots[pos] = slot;
        } else {
            let insert_at = self
                .slots
                .iter()
                .position(|s| s.slot_id > slot_id)
                .unwrap_or(self.slots.len());
            self.slots.insert(insert_at, slot);
        }
        Ok(())
    }

    pub fn unmount_slot(&mut self, slot_id: u16) {
        self.slots.retain(|s| s.slot_id != slot_id);
    }

    pub fn clear(&mut self) {
        self.slots.clear();
        self.viewports.clear();
        self.clip_verts.clear();
    }

    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    #[must_use]
    pub fn viewports(&self) -> &[XcfViewportRecord] {
        &self.viewports
    }

    #[must_use]
    pub fn clip_verts(&self) -> &[XcfClipVertex] {
        &self.clip_verts
    }

    #[must_use]
    pub fn point_passes_viewport(&self, pt_rte: [f64; 2], viewport_id: u8) -> bool {
        if viewport_id == 0 {
            return true;
        }
        let Some(vp) = self.viewports.iter().find(|v| v.viewport_id == viewport_id) else {
            return true;
        };
        point_in_viewport_clip(pt_rte, vp, &self.clip_verts)
    }

    #[inline(never)]
    fn closest_visible_pt_on_seg(
        &self,
        q: [f64; 2],
        a: [f64; 2],
        b: [f64; 2],
        viewport_id: u8,
    ) -> Option<([f64; 2], f64)> {
        let (pt, d_sq) = closest_pt_on_seg(q, a, b);
        if viewport_id == 0 || self.point_passes_viewport(pt, viewport_id) {
            return Some((pt, d_sq));
        }
        let Some(vp) = self.viewports.iter().find(|v| v.viewport_id == viewport_id) else {
            return Some((pt, d_sq));
        };

        // Because `||p(t) - q||^2` is strictly convex along `[a, b]` and its unconstrained
        // minimum `pt` lies outside the viewport clip, the closest visible point on
        // `[a, b] ∩ clip` must be either a visible endpoint (`a` or `b`) or a boundary crossing.
        let mut best: Option<([f64; 2], f64)> = None;
        let mut consider_pt = |cand: [f64; 2]| {
            let ex = q[0] - cand[0];
            let ey = q[1] - cand[1];
            let cand_d_sq = ex * ex + ey * ey;
            if best.is_none_or(|(_, b_sq)| cand_d_sq < b_sq) {
                best = Some((cand, cand_d_sq));
            }
        };
        if point_in_viewport_clip(a, vp, &self.clip_verts) {
            consider_pt(a);
        }
        if point_in_viewport_clip(b, vp, &self.clip_verts) {
            consider_pt(b);
        }

        let cx = vp.paper_center_rte[0];
        let cy = vp.paper_center_rte[1];
        let hx = 0.5 * vp.paper_size[0].abs();
        let hy = 0.5 * vp.paper_size[1].abs();
        let rect_verts: [[f32; 2]; 4] = [
            [cx - hx, cy - hy],
            [cx + hx, cy - hy],
            [cx + hx, cy + hy],
            [cx - hx, cy + hy],
        ];
        let poly: &[[f32; 2]] = if vp.clip_vert_count >= 3 {
            let start = vp.clip_vert_start as usize;
            let end = start.saturating_add(vp.clip_vert_count as usize);
            self.clip_verts.get(start..end).unwrap_or(&[])
        } else {
            &rect_verts
        };

        let on_clip_edge = |p: [f64; 2]| -> bool {
            let pn = poly.len();
            for i in 0..pn {
                let e0 = [f64::from(poly[i][0]), f64::from(poly[i][1])];
                let e1 = [
                    f64::from(poly[(i + 1) % pn][0]),
                    f64::from(poly[(i + 1) % pn][1]),
                ];
                let (_, edge_d_sq) = closest_pt_on_seg(p, e0, e1);
                if edge_d_sq <= 1.0e-12 {
                    return true;
                }
            }
            false
        };
        if on_clip_edge(pt) {
            return Some((pt, d_sq));
        }

        let n = poly.len();
        for i in 0..n {
            let e0 = [f64::from(poly[i][0]), f64::from(poly[i][1])];
            let e1 = [
                f64::from(poly[(i + 1) % n][0]),
                f64::from(poly[(i + 1) % n][1]),
            ];
            if let Some(ip) = line_line_intersect(a, b, e0, e1) {
                consider_pt(ip);
            }
        }
        if on_clip_edge(a) {
            consider_pt(a);
        }
        if on_clip_edge(b) {
            consider_pt(b);
        }
        best
    }

    /// Computes distance from `pt` to the viewport-clipped visible boundary of `ring`,
    /// pruning edges whose unconstrained distance exceeds `limit_sq`.
    fn dist_to_visible_ring_boundary(
        &self,
        pt: [f64; 2],
        ring: &XcfRingRecord,
        loops: &[XcfRingLoop],
        verts: &[XcfRingVertex],
        limit_sq: f64,
    ) -> f64 {
        let l_start = ring.loop_start as usize;
        let l_end = l_start.saturating_add(ring.loop_count as usize);
        let Some(ring_loops) = loops.get(l_start..l_end) else {
            return f64::INFINITY;
        };
        let mut best_sq = f64::INFINITY;
        let mut cutoff_sq = limit_sq;
        for lp in ring_loops {
            let v_start = lp.vert_start as usize;
            let v_end = v_start.saturating_add(lp.vert_count as usize);
            let Some(vs) = verts.get(v_start..v_end) else {
                continue;
            };
            let n = vs.len();
            if n < 2 {
                continue;
            }
            for i in 0..n {
                let a = [f64::from(vs[i].pos_rte[0]), f64::from(vs[i].pos_rte[1])];
                let b = [
                    f64::from(vs[(i + 1) % n].pos_rte[0]),
                    f64::from(vs[(i + 1) % n].pos_rte[1]),
                ];
                let (_, raw_d_sq) = closest_pt_on_seg(pt, a, b);
                if raw_d_sq > cutoff_sq {
                    continue;
                }
                if let Some((_, d_sq)) = self.closest_visible_pt_on_seg(pt, a, b, ring.viewport_id)
                {
                    if d_sq < best_sq {
                        best_sq = d_sq;
                        if d_sq < cutoff_sq {
                            cutoff_sq = d_sq;
                        }
                    }
                }
            }
        }
        best_sq.sqrt()
    }

    #[inline(never)]
    fn collect_slot_leaves(
        slot: &MountedSnapSlot,
        query_bbox: [f32; 4],
        stack: &mut Vec<u32>,
        leaves: &mut Vec<u32>,
    ) {
        leaves.clear();
        if slot.nodes.is_empty() || (slot.root_node as usize) >= slot.nodes.len() {
            return;
        }
        stack.clear();
        stack.push(slot.root_node);
        while let Some(idx_u32) = stack.pop() {
            let Some(node) = slot.nodes.get(idx_u32 as usize) else {
                continue;
            };
            if !bbox_intersects(node.bbox, query_bbox) {
                continue;
            }
            let is_leaf = (node.count_and_leaf & NODE_LEAF_BIT) != 0;
            let count = (node.count_and_leaf & !NODE_LEAF_BIT) as usize;
            let start = node.start as usize;
            if is_leaf {
                if let Some(slice) = slot.leaf_refs.get(start..start + count) {
                    leaves.extend_from_slice(slice);
                }
            } else {
                for child_idx in start..(start + count) {
                    stack.push(child_idx as u32);
                }
            }
        }
    }

    /// Executes 7-level OSnap across `LOD0` and all mounted `ProgressiveTile` slots.
    #[must_use]
    pub fn query_snap(&self, query: &SnapQuery<'_>) -> Option<SnapHit> {
        if query.mask == 0 || !query.radius_rte.is_finite() || query.radius_rte <= 0.0 {
            return None;
        }
        let q = query.cursor_rte;
        let r = query.radius_rte;
        let r_sq = r * r;
        let q_bbox = [
            (q[0] - r) as f32,
            (q[1] - r) as f32,
            (q[0] + r) as f32,
            (q[1] + r) as f32,
        ];

        let mut candidates: Vec<QueryCandidate> = Vec::with_capacity(64);
        let mut rtree_stack: Vec<u32> = Vec::new();
        let mut rtree_leaves: Vec<u32> = Vec::new();
        let check_center = (query.mask & SNAP_CENTER) != 0;

        for slot in &self.slots {
            Self::collect_slot_leaves(slot, q_bbox, &mut rtree_stack, &mut rtree_leaves);
            for &leaf_ref in &rtree_leaves {
                let kind = leaf_ref >> LEAF_KIND_SHIFT;
                let idx = (leaf_ref & LEAF_IDX_MASK) as usize;
                match kind {
                    LEAF_KIND_SEG => {
                        let Some(&seg) = slot.segs.get(idx) else {
                            continue;
                        };
                        if let Some(locked) = query.locked_viewport_id {
                            if seg.viewport_id != locked {
                                continue;
                            }
                        }
                        if !is_layer_visible(seg.layer_id, query.layer_visible_bitset) {
                            continue;
                        }
                        let a = [f64::from(seg.p0_rte[0]), f64::from(seg.p0_rte[1])];
                        let b = [f64::from(seg.p1_rte[0]), f64::from(seg.p1_rte[1])];
                        let (_, d_sq) = closest_pt_on_seg(q, a, b);
                        if d_sq <= r_sq {
                            candidates.push(QueryCandidate {
                                dist_sq: d_sq,
                                slot_id: slot.slot_id,
                                entity_idx: seg.entity_idx,
                                layer_id: seg.layer_id,
                                viewport_id: seg.viewport_id,
                                prim: CandPrim::Seg(seg),
                            });
                        }
                    }
                    LEAF_KIND_ARC => {
                        let Some(&arc) = slot.arcs.get(idx) else {
                            continue;
                        };
                        if let Some(locked) = query.locked_viewport_id {
                            if arc.viewport_id != locked {
                                continue;
                            }
                        }
                        if !is_layer_visible(arc.layer_id, query.layer_visible_bitset) {
                            continue;
                        }
                        let (_, arc_d_sq) = closest_pt_on_arc(q, &arc);
                        let ctr_d_sq = if check_center {
                            (q[0] - arc.center_rel_f64[0]).powi(2)
                                + (q[1] - arc.center_rel_f64[1]).powi(2)
                        } else {
                            f64::INFINITY
                        };
                        let min_d_sq = arc_d_sq.min(ctr_d_sq);
                        if min_d_sq <= r_sq {
                            candidates.push(QueryCandidate {
                                dist_sq: min_d_sq,
                                slot_id: slot.slot_id,
                                entity_idx: arc.entity_idx,
                                layer_id: arc.layer_id,
                                viewport_id: arc.viewport_id,
                                prim: CandPrim::Arc(arc),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }

        if candidates.is_empty() {
            return None;
        }

        // Sort cross-slot candidates by ascending distance to cursor (deterministic tie-break).
        compact_sort_by(&mut candidates, |a, b| {
            a.dist_sq
                .total_cmp(&b.dist_sq)
                .then_with(|| a.slot_id.cmp(&b.slot_id))
                .then_with(|| a.entity_idx.cmp(&b.entity_idx))
        });

        let mut best_feature: Option<SnapHit> = None;
        let mut best_boundary_center: Option<SnapHit> = None;
        let mut best_nearest: Option<SnapHit> = None;

        let mut consider =
            |hit_pt: [f64; 2], kind: SnapKind, cand: &QueryCandidate, effective_dist_sq: f64| {
                if effective_dist_sq > r_sq {
                    return;
                }
                if !self.point_passes_viewport(hit_pt, cand.viewport_id) {
                    return;
                }
                let hit = SnapHit {
                    pos_rte: hit_pt,
                    kind,
                    slot_id: cand.slot_id,
                    entity_idx: cand.entity_idx,
                    layer_id: cand.layer_id,
                    viewport_id: cand.viewport_id,
                    dist_rte: effective_dist_sq.sqrt(),
                };
                if kind == SnapKind::Nearest {
                    if best_nearest.is_none_or(|cur| hit.dist_rte < cur.dist_rte - 1e-12) {
                        best_nearest = Some(hit);
                    }
                } else if best_feature.is_none_or(|cur| {
                    if (hit.dist_rte - cur.dist_rte).abs() <= 1e-9 {
                        hit.kind < cur.kind
                    } else {
                        hit.dist_rte < cur.dist_rte
                    }
                }) {
                    best_feature = Some(hit);
                }
            };

        let m = query.mask;
        for cand in &candidates {
            match cand.prim {
                CandPrim::Seg(seg) => {
                    let a = [f64::from(seg.p0_rte[0]), f64::from(seg.p0_rte[1])];
                    let b = [f64::from(seg.p1_rte[0]), f64::from(seg.p1_rte[1])];
                    if (m & SNAP_ENDPOINT) != 0 {
                        let d0 = (q[0] - a[0]).powi(2) + (q[1] - a[1]).powi(2);
                        consider(a, SnapKind::Endpoint, cand, d0);
                        let d1 = (q[0] - b[0]).powi(2) + (q[1] - b[1]).powi(2);
                        consider(b, SnapKind::Endpoint, cand, d1);
                    }
                    if (m & SNAP_MIDPOINT) != 0 {
                        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                        let dm = (q[0] - mid[0]).powi(2) + (q[1] - mid[1]).powi(2);
                        consider(mid, SnapKind::Midpoint, cand, dm);
                    }
                    if (m & SNAP_PERPENDICULAR) != 0 {
                        if let Some(bp) = query.base_point_rte {
                            let dx = b[0] - a[0];
                            let dy = b[1] - a[1];
                            let len2 = dx * dx + dy * dy;
                            if len2 > 1.0e-18 {
                                let t = ((bp[0] - a[0]) * dx + (bp[1] - a[1]) * dy) / len2;
                                if (-1.0e-9..=1.0 + 1.0e-9).contains(&t) {
                                    let tc = t.clamp(0.0, 1.0);
                                    let foot = [a[0] + tc * dx, a[1] + tc * dy];
                                    let dp = (q[0] - foot[0]).powi(2) + (q[1] - foot[1]).powi(2);
                                    consider(foot, SnapKind::Perpendicular, cand, dp);
                                }
                            }
                        }
                    }
                    if (m & SNAP_NEAREST) != 0 {
                        if let Some((np, dn)) =
                            self.closest_visible_pt_on_seg(q, a, b, cand.viewport_id)
                        {
                            consider(np, SnapKind::Nearest, cand, dn);
                        }
                    }
                }
                CandPrim::Arc(arc) => {
                    let is_full = (arc.flags & ARC_FLAG_FULL_CIRCLE) != 0
                        || arc.sweep_angle_rad.abs() >= TAU - 1.0e-9;
                    if !is_full {
                        if (m & SNAP_ENDPOINT) != 0 {
                            let p0 = arc_point(&arc, arc.start_angle_rad);
                            let p1 = arc_point(&arc, arc.start_angle_rad + arc.sweep_angle_rad);
                            let d0 = (q[0] - p0[0]).powi(2) + (q[1] - p0[1]).powi(2);
                            let d1 = (q[0] - p1[0]).powi(2) + (q[1] - p1[1]).powi(2);
                            consider(p0, SnapKind::Endpoint, cand, d0);
                            consider(p1, SnapKind::Endpoint, cand, d1);
                        }
                        if (m & SNAP_MIDPOINT) != 0 {
                            let pm =
                                arc_point(&arc, arc.start_angle_rad + 0.5 * arc.sweep_angle_rad);
                            let dm = (q[0] - pm[0]).powi(2) + (q[1] - pm[1]).powi(2);
                            consider(pm, SnapKind::Midpoint, cand, dm);
                        }
                    }
                    if (m & SNAP_CENTER) != 0 {
                        let ctr = arc.center_rel_f64;
                        let ctr_d_sq = (q[0] - ctr[0]).powi(2) + (q[1] - ctr[1]).powi(2);
                        if ctr_d_sq <= r_sq {
                            consider(ctr, SnapKind::Center, cand, ctr_d_sq);
                        } else {
                            let (arc_pt, arc_d_sq) = closest_pt_on_arc(q, &arc);
                            // Trigger center snap when hovering the visible arc boundary,
                            // placed below direct discrete features (endpoint/midpoint/quadrant)
                            // so rim hover never steals an endpoint or quadrant inside the aperture.
                            if arc_d_sq <= r_sq
                                && self.point_passes_viewport(arc_pt, cand.viewport_id)
                                && self.point_passes_viewport(ctr, cand.viewport_id)
                            {
                                let dist_rte = arc_d_sq.sqrt();
                                if best_boundary_center
                                    .is_none_or(|cur| dist_rte < cur.dist_rte - 1e-12)
                                {
                                    best_boundary_center = Some(SnapHit {
                                        pos_rte: ctr,
                                        kind: SnapKind::Center,
                                        slot_id: cand.slot_id,
                                        entity_idx: cand.entity_idx,
                                        layer_id: cand.layer_id,
                                        viewport_id: cand.viewport_id,
                                        dist_rte,
                                    });
                                }
                            }
                        }
                    }
                    if (m & SNAP_QUADRANT) != 0 {
                        for qa in [0.0, FRAC_PI_2, PI, 3.0 * FRAC_PI_2] {
                            if angle_in_arc(qa, &arc) {
                                let qp = arc_point(&arc, qa);
                                let dq = (q[0] - qp[0]).powi(2) + (q[1] - qp[1]).powi(2);
                                consider(qp, SnapKind::Quadrant, cand, dq);
                            }
                        }
                    }
                    if (m & SNAP_PERPENDICULAR) != 0 {
                        if let Some(bp) = query.base_point_rte {
                            let dx = bp[0] - arc.center_rel_f64[0];
                            let dy = bp[1] - arc.center_rel_f64[1];
                            if dx * dx + dy * dy > 1.0e-18 {
                                let base_ang = dy.atan2(dx);
                                for ang in [base_ang, base_ang + PI] {
                                    if angle_in_arc(ang, &arc) {
                                        let fp = arc_point(&arc, ang);
                                        let dp = (q[0] - fp[0]).powi(2) + (q[1] - fp[1]).powi(2);
                                        consider(fp, SnapKind::Perpendicular, cand, dp);
                                    }
                                }
                            }
                        }
                    }
                    if (m & SNAP_NEAREST) != 0 {
                        let (np, dn) = closest_pt_on_arc(q, &arc);
                        consider(np, SnapKind::Nearest, cand, dn);
                    }
                }
            }
        }

        // Level 5: Intersection over up to 512 aperture-overlapping candidates with bbox pre-filter.
        if (m & SNAP_INTERSECTION) != 0 {
            let k = candidates.len().min(MAX_INTERSECTION_CANDIDATES);
            let mut ix_pts: Vec<[f64; 2]> = Vec::with_capacity(4);
            for i in 0..k {
                let ci = &candidates[i];
                let bi = prim_bbox_f32(&ci.prim);
                for cj in &candidates[(i + 1)..k] {
                    if ci.viewport_id != cj.viewport_id
                        || !bbox_intersects(bi, prim_bbox_f32(&cj.prim))
                    {
                        continue;
                    }
                    let same_entity = ci.slot_id == cj.slot_id && ci.entity_idx == cj.entity_idx;
                    ix_pts.clear();
                    match (ci.prim, cj.prim) {
                        (CandPrim::Seg(sa), CandPrim::Seg(sb)) => {
                            let a0 = [f64::from(sa.p0_rte[0]), f64::from(sa.p0_rte[1])];
                            let a1 = [f64::from(sa.p1_rte[0]), f64::from(sa.p1_rte[1])];
                            let b0 = [f64::from(sb.p0_rte[0]), f64::from(sb.p0_rte[1])];
                            let b1 = [f64::from(sb.p1_rte[0]), f64::from(sb.p1_rte[1])];
                            if let Some(pt) = line_line_intersect(a0, a1, b0, b1) {
                                ix_pts.push(pt);
                            }
                        }
                        (CandPrim::Seg(sa), CandPrim::Arc(ab)) => {
                            let a0 = [f64::from(sa.p0_rte[0]), f64::from(sa.p0_rte[1])];
                            let a1 = [f64::from(sa.p1_rte[0]), f64::from(sa.p1_rte[1])];
                            if !(same_entity && is_arc_self_chord(a0, a1, &ab)) {
                                line_arc_intersect(a0, a1, &ab, &mut ix_pts);
                            }
                        }
                        (CandPrim::Arc(aa), CandPrim::Seg(sb)) => {
                            let b0 = [f64::from(sb.p0_rte[0]), f64::from(sb.p0_rte[1])];
                            let b1 = [f64::from(sb.p1_rte[0]), f64::from(sb.p1_rte[1])];
                            if !(same_entity && is_arc_self_chord(b0, b1, &aa)) {
                                line_arc_intersect(b0, b1, &aa, &mut ix_pts);
                            }
                        }
                        (CandPrim::Arc(aa), CandPrim::Arc(ab)) => {
                            arc_arc_intersect(&aa, &ab, &mut ix_pts);
                        }
                    }
                    for &pt in &ix_pts {
                        if same_entity && is_shared_entity_endpoint(pt, &ci.prim, &cj.prim) {
                            continue;
                        }
                        let d_sq = (q[0] - pt[0]).powi(2) + (q[1] - pt[1]).powi(2);
                        consider(pt, SnapKind::Intersection, ci, d_sq);
                    }
                }
            }
        }

        best_feature.or(best_boundary_center).or(best_nearest)
    }

    /// Independent primitive picker (unaffected by `F3` / OSnap mask) for angle, arc-length,
    /// and one-click closed-region area picking (`M-03`, `M-04`, `M-06`).
    #[must_use]
    pub fn query_pick_primitive(
        &self,
        cursor_rte: [f64; 2],
        radius_rte: f64,
        layer_visible_bitset: &[u32],
        locked_viewport_id: Option<u8>,
    ) -> Option<SnapPickResult> {
        if !radius_rte.is_finite() || radius_rte <= 0.0 {
            return None;
        }
        let r_sq = radius_rte * radius_rte;
        let q_bbox = [
            (cursor_rte[0] - radius_rte) as f32,
            (cursor_rte[1] - radius_rte) as f32,
            (cursor_rte[0] + radius_rte) as f32,
            (cursor_rte[1] + radius_rte) as f32,
        ];

        let mut best_stroke_paper: Option<SnapPickResult> = None;
        let mut best_stroke_vp: Option<SnapPickResult> = None;
        let mut rtree_stack: Vec<u32> = Vec::new();
        let mut rtree_leaves: Vec<u32> = Vec::new();
        let mut occluded_by_paper_hatch = false;

        for slot in &self.slots {
            Self::collect_slot_leaves(slot, q_bbox, &mut rtree_stack, &mut rtree_leaves);
            for &leaf_ref in &rtree_leaves {
                let kind = leaf_ref >> LEAF_KIND_SHIFT;
                let idx = (leaf_ref & LEAF_IDX_MASK) as usize;
                match kind {
                    LEAF_KIND_SEG => {
                        let Some(&seg) = slot.segs.get(idx) else {
                            continue;
                        };
                        if let Some(locked) = locked_viewport_id {
                            if seg.viewport_id != locked {
                                continue;
                            }
                        }
                        if !is_layer_visible(seg.layer_id, layer_visible_bitset) {
                            continue;
                        }
                        let a = [f64::from(seg.p0_rte[0]), f64::from(seg.p0_rte[1])];
                        let b = [f64::from(seg.p1_rte[0]), f64::from(seg.p1_rte[1])];
                        if let Some((_, d_sq)) =
                            self.closest_visible_pt_on_seg(cursor_rte, a, b, seg.viewport_id)
                        {
                            if d_sq <= r_sq {
                                let target = if seg.viewport_id == 0 {
                                    &mut best_stroke_paper
                                } else {
                                    &mut best_stroke_vp
                                };
                                let mut pick = make_pick_base(
                                    SnapPickKind::Segment,
                                    slot.slot_id,
                                    seg.entity_idx,
                                    seg.layer_id,
                                    seg.viewport_id,
                                    d_sq.sqrt(),
                                    seg.flags,
                                );
                                pick.p0_rte = a;
                                pick.p1_rte = b;
                                update_best_pick(target, pick);
                            }
                        }
                    }
                    LEAF_KIND_ARC => {
                        let Some(&arc) = slot.arcs.get(idx) else {
                            continue;
                        };
                        if let Some(locked) = locked_viewport_id {
                            if arc.viewport_id != locked {
                                continue;
                            }
                        }
                        if !is_layer_visible(arc.layer_id, layer_visible_bitset) {
                            continue;
                        }
                        let (pt, d_sq) = closest_pt_on_arc(cursor_rte, &arc);
                        if d_sq <= r_sq && self.point_passes_viewport(pt, arc.viewport_id) {
                            let target = if arc.viewport_id == 0 {
                                &mut best_stroke_paper
                            } else {
                                &mut best_stroke_vp
                            };
                            let mut pick = make_pick_base(
                                SnapPickKind::Arc,
                                slot.slot_id,
                                arc.entity_idx,
                                arc.layer_id,
                                arc.viewport_id,
                                d_sq.sqrt(),
                                arc.flags,
                            );
                            pick.center_rel_f64 = arc.center_rel_f64;
                            pick.radius_f64 = arc.radius_f64;
                            pick.start_angle_rad = arc.start_angle_rad;
                            pick.sweep_angle_rad = arc.sweep_angle_rad;
                            pick.bbox_rte = arc_bbox_rte(&arc);
                            update_best_pick(target, pick);
                        }
                    }
                    LEAF_KIND_RING => {
                        let Some(&ring) = slot.rings.get(idx) else {
                            continue;
                        };
                        if ring.viewport_id != 0 || (ring.flags & RING_FLAG_IS_HATCH) == 0 {
                            continue;
                        }
                        if let Some(locked) = locked_viewport_id {
                            if ring.viewport_id != locked {
                                continue;
                            }
                        }
                        if !is_layer_visible(ring.layer_id, layer_visible_bitset) {
                            continue;
                        }
                        if point_in_ring_evenodd(
                            cursor_rte,
                            &ring,
                            &slot.ring_loops,
                            &slot.ring_verts,
                        ) {
                            occluded_by_paper_hatch = true;
                        }
                    }
                    _ => {}
                }
            }
        }

        let best_stroke = if occluded_by_paper_hatch {
            best_stroke_paper
        } else {
            match (best_stroke_paper, best_stroke_vp) {
                (Some(p), Some(v)) => {
                    if p.dist_rte <= v.dist_rte {
                        Some(p)
                    } else {
                        Some(v)
                    }
                }
                (Some(p), None) => Some(p),
                (None, Some(v)) => Some(v),
                (None, None) => None,
            }
        };
        if let Some(stroke) = best_stroke {
            return Some(stroke);
        }
        self.find_best_ring(
            cursor_rte,
            radius_rte,
            layer_visible_bitset,
            locked_viewport_id,
        )
        .map(|(slot_pos, ring_idx, dist)| self.build_ring_pick(slot_pos, ring_idx, dist))
    }

    fn build_ring_pick(&self, slot_pos: usize, ring_idx: usize, dist_rte: f64) -> SnapPickResult {
        let slot = &self.slots[slot_pos];
        let ring = slot.rings[ring_idx];
        let mut pick = make_pick_base(
            SnapPickKind::Ring,
            slot.slot_id,
            ring.entity_idx,
            ring.layer_id,
            ring.viewport_id,
            dist_rte,
            ring.flags,
        );
        pick.area_f64 = ring.area_f64;
        pick.perimeter_f64 = ring.perimeter_f64;
        pick.centroid_rte = [
            f64::from(ring.centroid_rte[0]),
            f64::from(ring.centroid_rte[1]),
        ];
        pick.bbox_rte = ring.bbox_rte;
        pick
    }

    fn find_best_ring(
        &self,
        cursor_rte: [f64; 2],
        radius_rte: f64,
        layer_visible_bitset: &[u32],
        locked_viewport_id: Option<u8>,
    ) -> Option<(usize, usize, f64)> {
        if !radius_rte.is_finite() || radius_rte <= 0.0 {
            return None;
        }
        let q_bbox = [
            (cursor_rte[0] - radius_rte) as f32,
            (cursor_rte[1] - radius_rte) as f32,
            (cursor_rte[0] + radius_rte) as f32,
            (cursor_rte[1] + radius_rte) as f32,
        ];

        // (slot_pos, ring_idx, dist_rte, viewport_id, flags, area_f64)
        let mut best_boundary_paper: Option<(usize, usize, f64, u8, u8, f64)> = None;
        let mut best_boundary_vp: Option<(usize, usize, f64, u8, u8, f64)> = None;
        let mut best_interior_any: Option<(usize, usize, u8, u8, f64, u16, u32)> = None;
        let mut best_interior_paper: Option<(usize, usize, u8, u8, f64, u16, u32)> = None;
        let mut occluded_by_paper_hatch = false;
        let mut rtree_stack: Vec<u32> = Vec::new();
        let mut rtree_leaves: Vec<u32> = Vec::new();

        let interior_beats = |cand: (usize, usize, u8, u8, f64, u16, u32),
                              cur: (usize, usize, u8, u8, f64, u16, u32)|
         -> bool {
            let a_pos = cand.4 > 0.0;
            let b_pos = cur.4 > 0.0;
            if a_pos != b_pos {
                return a_pos;
            }
            let max_a = cand.4.max(cur.4).max(1.0e-12);
            if (cand.4 - cur.4).abs() <= 1.0e-4 * max_a {
                let a_hatch = (cand.3 & RING_FLAG_IS_HATCH) != 0;
                let b_hatch = (cur.3 & RING_FLAG_IS_HATCH) != 0;
                if a_hatch != b_hatch {
                    !a_hatch
                } else {
                    (cand.5, cand.6) < (cur.5, cur.6)
                }
            } else {
                cand.4 < cur.4
            }
        };

        for (slot_pos, slot) in self.slots.iter().enumerate() {
            Self::collect_slot_leaves(slot, q_bbox, &mut rtree_stack, &mut rtree_leaves);
            for &leaf_ref in &rtree_leaves {
                let kind = leaf_ref >> LEAF_KIND_SHIFT;
                let idx = (leaf_ref & LEAF_IDX_MASK) as usize;
                if kind != LEAF_KIND_RING {
                    continue;
                }
                let Some(&ring) = slot.rings.get(idx) else {
                    continue;
                };
                if let Some(locked) = locked_viewport_id {
                    if ring.viewport_id != locked {
                        continue;
                    }
                }
                if !is_layer_visible(ring.layer_id, layer_visible_bitset) {
                    continue;
                }
                if !self.point_passes_viewport(cursor_rte, ring.viewport_id) {
                    continue;
                }
                let cur_best_d = if ring.viewport_id == 0 {
                    best_boundary_paper.map_or(radius_rte, |b| b.2 + 1.0e-5)
                } else {
                    best_boundary_vp.map_or(radius_rte, |b| b.2 + 1.0e-5)
                };
                let limit_sq = cur_best_d.min(radius_rte).powi(2);
                let b_dist = self.dist_to_visible_ring_boundary(
                    cursor_rte,
                    &ring,
                    &slot.ring_loops,
                    &slot.ring_verts,
                    limit_sq,
                );
                let inside =
                    point_in_ring_evenodd(cursor_rte, &ring, &slot.ring_loops, &slot.ring_verts);
                if !inside && b_dist > radius_rte {
                    continue;
                }
                if b_dist <= radius_rte {
                    let target = if ring.viewport_id == 0 {
                        &mut best_boundary_paper
                    } else {
                        &mut best_boundary_vp
                    };
                    let beats = match *target {
                        None => true,
                        Some((_, _, cur_d, _, cur_fl, cur_a)) => {
                            if (b_dist - cur_d).abs() <= 1.0e-6 {
                                let a_h = (ring.flags & RING_FLAG_IS_HATCH) != 0;
                                let b_h = (cur_fl & RING_FLAG_IS_HATCH) != 0;
                                if a_h != b_h {
                                    !a_h
                                } else {
                                    ring.area_f64 < cur_a
                                }
                            } else {
                                b_dist < cur_d
                            }
                        }
                    };
                    if beats {
                        *target = Some((
                            slot_pos,
                            idx,
                            b_dist,
                            ring.viewport_id,
                            ring.flags,
                            ring.area_f64,
                        ));
                    }
                }
                if inside {
                    let cand = (
                        slot_pos,
                        idx,
                        ring.viewport_id,
                        ring.flags,
                        ring.area_f64,
                        slot.slot_id,
                        ring.entity_idx,
                    );
                    if ring.viewport_id == 0 {
                        if (ring.flags & RING_FLAG_IS_HATCH) != 0 {
                            occluded_by_paper_hatch = true;
                        }
                        if best_interior_paper.is_none_or(|cur| interior_beats(cand, cur)) {
                            best_interior_paper = Some(cand);
                        }
                    }
                    if best_interior_any.is_none_or(|cur| interior_beats(cand, cur)) {
                        best_interior_any = Some(cand);
                    }
                }
            }
        }

        let best_boundary = if occluded_by_paper_hatch {
            best_boundary_paper
        } else {
            best_boundary_paper.or(best_boundary_vp)
        };
        if let Some((sp, ri, d, _, _, _)) = best_boundary {
            return Some((sp, ri, d));
        }
        let chosen = if occluded_by_paper_hatch {
            best_interior_paper
        } else {
            best_interior_any
        };
        chosen.map(|(sp, ri, _, _, _, _, _)| (sp, ri, 0.0))
    }

    /// Flat WASM-friendly ring pick encoder (avoids intermediate `Vec<Vec<[f64; 2]>>`).
    #[must_use]
    pub(crate) fn query_pick_ring_flat(
        &self,
        cursor_rte: [f64; 2],
        radius_rte: f64,
        layer_visible_bitset: &[u32],
        locked_viewport_id: Option<u8>,
    ) -> Vec<f64> {
        let Some((slot_pos, ring_idx, dist)) = self.find_best_ring(
            cursor_rte,
            radius_rte,
            layer_visible_bitset,
            locked_viewport_id,
        ) else {
            return Vec::new();
        };
        let slot = &self.slots[slot_pos];
        let ring = slot.rings[ring_idx];
        let l_start = ring.loop_start as usize;
        let l_end = l_start.saturating_add(ring.loop_count as usize);
        let rls = slot.ring_loops.get(l_start..l_end).unwrap_or(&[]);
        let mut out = Vec::with_capacity(15 + rls.len() * 9);
        out.push(f64::from(slot.slot_id));
        out.push(f64::from(ring.entity_idx));
        out.push(f64::from(ring.layer_id));
        out.push(f64::from(ring.viewport_id));
        out.push(dist);
        out.push(ring.area_f64);
        out.push(ring.perimeter_f64);
        out.push(f64::from(ring.centroid_rte[0]));
        out.push(f64::from(ring.centroid_rte[1]));
        out.push(f64::from(ring.bbox_rte[0]));
        out.push(f64::from(ring.bbox_rte[1]));
        out.push(f64::from(ring.bbox_rte[2]));
        out.push(f64::from(ring.bbox_rte[3]));
        out.push(f64::from(ring.flags));
        out.push(rls.len() as f64);
        for lp in rls {
            let v_start = lp.vert_start as usize;
            let v_end = v_start.saturating_add(lp.vert_count as usize);
            let vs = slot.ring_verts.get(v_start..v_end).unwrap_or(&[]);
            out.push(vs.len() as f64);
            for v in vs {
                out.push(f64::from(v.pos_rte[0]));
                out.push(f64::from(v.pos_rte[1]));
            }
        }
        out
    }

    /// Dedicated `M-03 Mode A` 1-click closed `RNG0` ring picker with full paper/viewport
    /// arbitration and `RNL0`/`RNV0` contour extraction for `evenodd` highlighting.
    #[must_use]
    pub fn query_pick_ring(
        &self,
        cursor_rte: [f64; 2],
        radius_rte: f64,
        layer_visible_bitset: &[u32],
        locked_viewport_id: Option<u8>,
    ) -> Option<RingPickResult> {
        let (slot_pos, ring_idx, dist) = self.find_best_ring(
            cursor_rte,
            radius_rte,
            layer_visible_bitset,
            locked_viewport_id,
        )?;
        let pick = self.build_ring_pick(slot_pos, ring_idx, dist);
        let slot = &self.slots[slot_pos];
        let ring = slot.rings[ring_idx];
        let mut loops_rte = Vec::new();
        let l_start = ring.loop_start as usize;
        let l_end = l_start.saturating_add(ring.loop_count as usize);
        if let Some(rls) = slot.ring_loops.get(l_start..l_end) {
            loops_rte.reserve(rls.len());
            for lp in rls {
                let v_start = lp.vert_start as usize;
                let v_end = v_start.saturating_add(lp.vert_count as usize);
                if let Some(vs) = slot.ring_verts.get(v_start..v_end) {
                    let pts = vs
                        .iter()
                        .map(|v| [f64::from(v.pos_rte[0]), f64::from(v.pos_rte[1])])
                        .collect();
                    loops_rte.push(pts);
                }
            }
        }
        Some(RingPickResult { pick, loops_rte })
    }
}

#[cfg(test)]
mod r20_self_chord_tests {
    use super::*;

    fn seg(p0: [f32; 2], p1: [f32; 2], entity_idx: u32) -> XcfSnapSegRecord {
        XcfSnapSegRecord {
            p0_rte: p0,
            p1_rte: p1,
            entity_idx,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        }
    }

    fn mount(segs: &[XcfSnapSegRecord], arcs: &[XcfArcRecord]) -> SnapScene {
        let mut b = SnapPackBuilder::new();
        if !segs.is_empty() {
            b.begin_seg0();
            b.push_bytes(bytemuck::cast_slice(segs));
        }
        if !arcs.is_empty() {
            b.begin_arc0();
            b.push_bytes(bytemuck::cast_slice(arcs));
        }
        let mut scene = SnapScene::new();
        scene.mount_slot(0, &b.finish()).unwrap();
        scene
    }

    fn ix_query(scene: &SnapScene, cursor: [f64; 2]) -> Option<SnapHit> {
        scene.query_snap(&SnapQuery {
            cursor_rte: cursor,
            radius_rte: 1.5,
            mask: SNAP_INTERSECTION,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
    }

    #[test]
    fn r20_line_arc_intersection_skips_same_entity_self_chords_but_keeps_real_diameter() {
        let circle = XcfArcRecord {
            center_rel_f64: [0.0, 0.0],
            radius_f64: 10.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: TAU,
            entity_idx: 3,
            layer_id: 0,
            viewport_id: 0,
            flags: ARC_FLAG_FULL_CIRCLE,
        };
        // Untagged discrete chords of the SAME circle entity (e.g. legacy caches without
        // `LINE_FLAG_ARC_TESSELLATION`): both endpoints lie on the circle.
        let self_chords = [
            seg([10.0, 0.0], [0.0, 10.0], 3),
            seg([0.0, 10.0], [-10.0, 0.0], 3),
        ];
        let scene = mount(&self_chords, &[circle]);
        assert!(
            ix_query(&scene, [10.2, 0.1]).is_none(),
            "same-entity self chord x own ARC0 must never yield a phantom Intersection"
        );

        // A real diameter LINE of a DIFFERENT entity (same INSERT block) keeps its true hit.
        let mut with_diameter = self_chords.to_vec();
        with_diameter.push(seg([-10.0, 0.0], [10.0, 0.0], 4));
        let scene = mount(&with_diameter, &[circle]);
        let hit = ix_query(&scene, [10.2, 0.1]).expect("diameter x circle intersection");
        assert_eq!(hit.kind, SnapKind::Intersection);
        assert!((hit.pos_rte[0] - 10.0).abs() < 1e-6 && hit.pos_rte[1].abs() < 1e-6);

        // A same-entity secant whose endpoints are NOT on the circle still intersects.
        let scene = mount(&[seg([-20.0, 5.0], [20.0, 5.0], 3)], &[circle]);
        let hit = ix_query(&scene, [8.6, 5.0]).expect("same-entity true secant intersection");
        assert!((hit.pos_rte[0] - 75.0f64.sqrt()).abs() < 1e-6);
    }
}
