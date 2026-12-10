//! Unified CAD intermediate representation (IR) shared by the DWG WASI sandbox and DXF parser.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Structured error returned by container sniffing, DXF parsing, DWG sandbox, or SHX VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxError {
    UnsupportedFormat(String),
    MalformedInput(String),
    WasmNotFound(String),
    WasmRuntime(String),
    Timeout(String),
    MemoryLimitExceeded(String),
    Io(String),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat(m) => write!(f, "unsupported CAD format: {m}"),
            Self::MalformedInput(m) => write!(f, "malformed CAD input: {m}"),
            Self::WasmNotFound(m) => write!(f, "DWG WASI module not found: {m}"),
            Self::WasmRuntime(m) => write!(f, "DWG WASI runtime error: {m}"),
            Self::Timeout(m) => write!(f, "DWG WASI timeout: {m}"),
            Self::MemoryLimitExceeded(m) => write!(f, "DWG WASI memory limit exceeded: {m}"),
            Self::Io(m) => write!(f, "I/O error: {m}"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// Normalized CAD color representation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CadColor {
    #[default]
    ByLayer,
    ByBlock,
    Aci(u8),
    TrueColor([u8; 3]),
}

impl CadColor {
    /// Normalizes ACI index (`256` = ByLayer, `0` = ByBlock, `<0` = off layer color) and optional 24-bit RGB.
    #[must_use]
    pub fn from_cad_values(aci: i16, true_color_rgb: Option<u32>) -> Self {
        if let Some(rgb) = true_color_rgb {
            return Self::TrueColor([
                ((rgb >> 16) & 0xFF) as u8,
                ((rgb >> 8) & 0xFF) as u8,
                (rgb & 0xFF) as u8,
            ]);
        }
        let abs_aci = aci.unsigned_abs();
        match abs_aci {
            0 => Self::ByBlock,
            256 => Self::ByLayer,
            1..=255 => Self::Aci(abs_aci as u8),
            _ => Self::ByLayer,
        }
    }
}

/// Normalized CAD lineweight (`-1` ByLayer, `-2` ByBlock, `-3` Default, `>= 0` in 0.01mm).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CadLineweight {
    #[default]
    ByLayer,
    ByBlock,
    Default,
    /// Lineweight in units of `0.01 mm` (e.g., `25` = `0.25 mm`).
    Mm100(u8),
}

impl CadLineweight {
    /// Converts a DXF group 370 / DWG lineweight value (in 0.01 mm, or negative special values).
    #[must_use]
    pub fn from_dxf_370(v: i16) -> Self {
        match v {
            -1 => Self::ByLayer,
            -2 => Self::ByBlock,
            -3 => Self::Default,
            n if n >= 0 => Self::Mm100((n.min(255)) as u8),
            _ => Self::Default,
        }
    }

    /// Converts a bridge `linewt_01mm` value (where positive values are in 0.01 mm already or 0.1 mm).
    #[must_use]
    pub fn from_hundredths_mm(v: i16) -> Self {
        Self::from_dxf_370(v)
    }
}

/// Drawing-level header variables normalized from DWG or DXF `HEADER`.
#[derive(Clone, Debug, PartialEq)]
pub struct CadHeader {
    pub version: String,
    pub codepage: String,
    pub ltscale: f64,
    pub psltscale: bool,
    pub ins_units: u16,
    pub measurement: u8,
    pub extmin: [f64; 3],
    pub extmax: [f64; 3],
    /// `$MIRRTEXT` system variable (`0` = preserve readability on mirror, `1` = mirror text).
    pub mirrtext: u8,
    /// `$XCLIPFRAME` system variable (`0` = hidden, `1` = display & plot, `2` = display only).
    pub xclipframe: u8,
    /// `$ATTMODE` system variable (`0` = hide all, `1` = normal, `2` = show all).
    pub attmode: u8,
    /// `$TILEMODE` system variable (`1` = Model Space active, `0` = Paper Space active).
    pub tilemode: u8,
    /// `$UCSICON` system variable (bit 0 = visibility, bit 1 = origin; default `3` = ON at origin).
    pub ucsicon: u8,
    /// Paper-space minimum extents (`$PEXTMIN`), when finite and valid.
    pub pextmin: Option<[f64; 3]>,
    /// Paper-space maximum extents (`$PEXTMAX`), when finite and valid.
    pub pextmax: Option<[f64; 3]>,
}

impl Default for CadHeader {
    fn default() -> Self {
        Self {
            version: "AC1015".to_string(),
            codepage: "ANSI_1252".to_string(),
            ltscale: 1.0,
            psltscale: true,
            ins_units: 4,
            measurement: 1,
            extmin: [0.0; 3],
            extmax: [0.0; 3],
            mirrtext: 0,
            xclipframe: 0,
            attmode: 1,
            tilemode: 1,
            ucsicon: 3,
            pextmin: None,
            pextmax: None,
        }
    }
}

/// Normalized layer table record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CadLayer {
    pub name: String,
    pub visible: bool,
    pub frozen: bool,
    pub locked: bool,
    pub plottable: bool,
    pub color: CadColor,
    pub lineweight: CadLineweight,
    pub linetype: String,
}

impl Default for CadLayer {
    fn default() -> Self {
        Self {
            name: "0".to_string(),
            visible: true,
            frozen: false,
            locked: false,
            plottable: true,
            color: CadColor::Aci(7),
            lineweight: CadLineweight::Default,
            linetype: "CONTINUOUS".to_string(),
        }
    }
}

/// Single dash/gap/dot element inside an `LTYPE` definition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CadLinetypeElement {
    /// Positive = dash, negative = gap, `0.0` = dot.
    pub length: f64,
    /// Complex element flags (`74` in DXF, non-zero indicates embedded shape or text).
    pub complex_flag: u16,
}

/// Normalized `LTYPE` table entry.
#[derive(Clone, Debug, PartialEq)]
pub struct CadLinetype {
    pub name: String,
    /// Declared total pattern period (`40` in DXF / `pattern_len` in DWG).
    pub pattern_length: f64,
    pub elements: Vec<CadLinetypeElement>,
}

/// Normalized `STYLE` table entry.
#[derive(Clone, Debug, PartialEq)]
pub struct CadTextStyle {
    pub name: String,
    pub font_file: String,
    pub bigfont_file: String,
    pub width_factor: f64,
    /// Oblique angle in radians.
    pub oblique_rad: f64,
}

impl Default for CadTextStyle {
    fn default() -> Self {
        Self {
            name: "Standard".to_string(),
            font_file: "xcad-simplex.shx".to_string(),
            bigfont_file: String::new(),
            width_factor: 1.0,
            oblique_rad: 0.0,
        }
    }
}

/// Common metadata for every CAD entity.
#[derive(Clone, Debug, PartialEq)]
pub struct CadEntityCommon {
    pub handle: u64,
    pub layer: String,
    pub linetype: String,
    pub color: CadColor,
    pub alpha: u8,
    pub alpha_by_block: bool,
    pub lineweight: CadLineweight,
    pub ltscale: f64,
    pub invisible: bool,
    pub extrusion: [f64; 3],
    /// `true` when the entity lives in paper space (DXF group `67 == 1` or paper layout block).
    pub in_paper_space: bool,
    /// Optional explicit layout/block owner name (e.g. `*Model_Space`, `*Paper_Space`).
    pub owner_block: String,
    /// Optional owner block handle (DXF group `330`).
    pub owner_handle: Option<u64>,
    /// Optional explicit layout tab name (DXF group `410`).
    pub layout_name: String,
    /// Optional `(pattern_scale, pattern_angle_rad)` carried for non-solid `HATCH` entities
    /// that lack inline `DefLine`s and require predefined `.pat` library resolution.
    pub hatch_pattern_transform: Option<(f64, f64)>,
}

impl Default for CadEntityCommon {
    fn default() -> Self {
        Self {
            handle: 0,
            layer: "0".to_string(),
            linetype: "BYLAYER".to_string(),
            color: CadColor::ByLayer,
            alpha: 255,
            alpha_by_block: false,
            lineweight: CadLineweight::ByLayer,
            ltscale: 1.0,
            invisible: false,
            extrusion: [0.0, 0.0, 1.0],
            in_paper_space: false,
            owner_block: "*Model_Space".to_string(),
            owner_handle: None,
            layout_name: String::new(),
            hatch_pattern_transform: None,
        }
    }
}

/// 2D polyline vertex with optional bulge factor (`tan(theta / 4)`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CadPolylineVertex {
    pub x: f64,
    pub y: f64,
    pub bulge: f64,
}

/// A single closed/open boundary loop inside a `HATCH` entity.
#[derive(Clone, Debug, PartialEq)]
pub struct CadHatchLoop {
    pub closed: bool,
    pub vertices: Vec<CadPolylineVertex>,
}

/// A single embedded pattern definition line inside a non-solid `HATCH` entity.
///
/// Per DXF (`78/53/43/44/45/46/79/49`) and DWG (`Dwg_HATCH_DefLine`) specifications,
/// `base_pt`, `offset`, and `dashes` are already scaled and rotated in the `HATCH` entity's OCS,
/// and `angle_rad` is in radians.
#[derive(Clone, Debug, PartialEq)]
pub struct CadHatchDefLine {
    pub angle_rad: f64,
    pub base_pt: [f64; 2],
    pub offset: [f64; 2],
    /// Dash/gap/dot cycle in OCS units: `> 0.0` = pen-down dash, `< 0.0` = pen-up gap, `== 0.0` = dot.
    pub dashes: Vec<f64>,
}

/// Chains un-ordered/reversely-oriented non-polyline `HATCH` boundary edge chains into a
/// contiguous closed loop by greedily selecting the remaining edge with the nearest endpoint
/// Five-stage topology chaining and planar intersection trimming for `HATCH` boundary edge loops:
///
/// 1. **Stage 1 (`n == 1`)**: returns single-edge loop verbatim.
/// 2. **Stage 2 (`O(N)` fast path)**: when consecutive edges already connect head-to-tail within
///    `JOIN_EPS_SQ` and the closing gap is within `head_tail_tol` (or `n > MAX_GREEDY_EDGES`),
///    concatenates directly with zero perturbation.
/// 3. **Stage 3 (Greedy endpoint chaining, `n <= 2048`)**: connects unordered/reversed edge chains
///    by nearest endpoint; returns immediately when every step gap and the closing gap are within
///    `head_tail_tol`.
/// 4. **Stage 4 (Planar cross-edge intersection splitting + tail pruning + tightest right-turn
///    simple face walk, `3 <= segs <= 256`, `total_splits <= 1024`)**: resolves overshooting
///    derived (`flag = 33`) boundary edges into the largest-area simple Jordan loop (`|A| > 1e-9`)
///    without bowtie self-crossing.
/// 5. **Stage 5 (Graceful fallback)**: falls back to the Stage 3 sequence if degenerate or over
///    complexity caps.
#[must_use]
pub fn chain_hatch_loop_edges(edges: Vec<Vec<CadPolylineVertex>>) -> Vec<CadPolylineVertex> {
    const JOIN_EPS_SQ: f64 = 1.0e-12;
    const MAX_GREEDY_EDGES: usize = 2048;
    const MAX_STAGE4_SEGS: usize = 256;
    const MAX_STAGE4_SPLITS: usize = 1024;

    let non_empty: Vec<Vec<CadPolylineVertex>> =
        edges.into_iter().filter(|e| !e.is_empty()).collect();
    if non_empty.is_empty() {
        return Vec::new();
    }
    if non_empty.len() == 1 {
        return non_empty.into_iter().next().unwrap_or_default();
    }

    let n = non_empty.len();
    let total_verts: usize = non_empty.iter().map(Vec::len).sum();

    // Scale-adaptive tolerances from edge-chain bounding box diagonal.
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut has_bulge = false;
    for edge in &non_empty {
        for v in edge {
            if v.x.is_finite() && v.y.is_finite() {
                min_x = min_x.min(v.x);
                min_y = min_y.min(v.y);
                max_x = max_x.max(v.x);
                max_y = max_y.max(v.y);
            }
            if v.bulge.abs() > 1.0e-12 {
                has_bulge = true;
            }
        }
    }
    let diag = if min_x.is_finite() && max_x.is_finite() {
        (max_x - min_x).hypot(max_y - min_y).max(1.0)
    } else {
        1.0
    };
    let head_tail_tol = (1.0e-4 * diag).max(1.0e-4);
    let head_tail_tol_sq = head_tail_tol * head_tail_tol;

    // Stage 2: O(N) fast path when consecutive edges already connect head-to-tail within
    // JOIN_EPS_SQ and close cleanly (or when edge count exceeds MAX_GREEDY_EDGES).
    let already_ordered = non_empty.windows(2).all(|pair| {
        if let (Some(prev_end), Some(next_start)) = (pair[0].last(), pair[1].first()) {
            let dx = next_start.x - prev_end.x;
            let dy = next_start.y - prev_end.y;
            dx * dx + dy * dy <= JOIN_EPS_SQ
        } else {
            false
        }
    });
    let ordered_closed = match (
        non_empty.last().and_then(|e| e.last()),
        non_empty.first().and_then(|e| e.first()),
    ) {
        (Some(tail), Some(head)) => {
            let dx = head.x - tail.x;
            let dy = head.y - tail.y;
            dx * dx + dy * dy <= head_tail_tol_sq
        }
        _ => false,
    };

    if (already_ordered && ordered_closed) || n > MAX_GREEDY_EDGES {
        let mut out: Vec<CadPolylineVertex> = Vec::with_capacity(total_verts);
        for edge in non_empty {
            let skip_first = match (out.last(), edge.first()) {
                (Some(tail), Some(head)) => {
                    let dx = head.x - tail.x;
                    let dy = head.y - tail.y;
                    dx * dx + dy * dy <= JOIN_EPS_SQ
                }
                _ => false,
            };
            out.extend(edge.into_iter().skip(usize::from(skip_first)));
        }
        return out;
    }

    // Stage 3: Greedy nearest-endpoint chaining (allowing chain reversal).
    let mut used = vec![false; n];
    let mut out = Vec::with_capacity(total_verts);
    out.extend_from_slice(&non_empty[0]);
    used[0] = true;
    let mut max_step_gap_sq = 0.0f64;

    for _ in 1..n {
        let Some(&tail) = out.last() else {
            break;
        };
        let mut best_idx = None;
        let mut best_rev = false;
        let mut best_dist_sq = f64::INFINITY;

        for (i, edge) in non_empty.iter().enumerate() {
            if used[i] {
                continue;
            }
            let (Some(&start), Some(&end)) = (edge.first(), edge.last()) else {
                continue;
            };
            let d_start = (start.x - tail.x).powi(2) + (start.y - tail.y).powi(2);
            let d_end = (end.x - tail.x).powi(2) + (end.y - tail.y).powi(2);
            if d_start < best_dist_sq {
                best_dist_sq = d_start;
                best_idx = Some(i);
                best_rev = false;
            }
            if d_end < best_dist_sq {
                best_dist_sq = d_end;
                best_idx = Some(i);
                best_rev = true;
            }
        }

        let Some(idx) = best_idx else {
            break;
        };
        used[idx] = true;
        if best_dist_sq > max_step_gap_sq {
            max_step_gap_sq = best_dist_sq;
        }
        let edge = &non_empty[idx];
        let skip = usize::from(best_dist_sq <= JOIN_EPS_SQ);
        if best_rev {
            for &v in edge.iter().rev().skip(skip) {
                out.push(v);
            }
        } else {
            for &v in edge.iter().skip(skip) {
                out.push(v);
            }
        }
    }

    let closing_gap_sq = match (out.last(), out.first()) {
        (Some(tail), Some(head)) => (head.x - tail.x).powi(2) + (head.y - tail.y).powi(2),
        _ => f64::INFINITY,
    };

    if max_step_gap_sq <= head_tail_tol_sq && closing_gap_sq <= head_tail_tol_sq {
        return out;
    }

    // Stage 4: Planar cross-edge intersection splitting + degree-1 tail pruning +
    // tightest right-turn simple face walk (bounded by segment & split caps).
    if !has_bulge {
        if let Some(trimmed) =
            try_planar_trim_hatch_loop(&non_empty, diag, MAX_STAGE4_SEGS, MAX_STAGE4_SPLITS)
        {
            return trimmed;
        }
    }

    // Stage 5: Graceful fallback to Stage 3 sequence.
    out
}

fn try_planar_trim_hatch_loop(
    chains: &[Vec<CadPolylineVertex>],
    diag: f64,
    max_segs: usize,
    max_splits: usize,
) -> Option<Vec<CadPolylineVertex>> {
    use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

    struct RawSeg {
        a: [f64; 2],
        b: [f64; 2],
        len: f64,
        edge_idx: usize,
    }

    let mut segs: Vec<RawSeg> = Vec::new();
    for (edge_idx, chain) in chains.iter().enumerate() {
        for pair in chain.windows(2) {
            let a = [pair[0].x, pair[0].y];
            let b = [pair[1].x, pair[1].y];
            if !a[0].is_finite() || !a[1].is_finite() || !b[0].is_finite() || !b[1].is_finite() {
                continue;
            }
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            if len <= 1.0e-12 {
                continue;
            }
            segs.push(RawSeg {
                a,
                b,
                len,
                edge_idx,
            });
            if segs.len() > max_segs {
                return None;
            }
        }
    }
    if segs.len() < 3 {
        return None;
    }

    let snap_tol = (1.0e-5 * diag).max(1.0e-5);
    let snap_tol_sq = snap_tol * snap_tol;

    // 1. Pairwise cross-edge (`edge_a != edge_b`) intersection splitting.
    let mut split_params: Vec<Vec<f64>> = vec![vec![0.0, 1.0]; segs.len()];
    let mut total_splits: usize = 0;

    for i in 0..segs.len() {
        let sa = &segs[i];
        let rx = sa.b[0] - sa.a[0];
        let ry = sa.b[1] - sa.a[1];
        let eps_t = snap_tol / sa.len;
        for j in (i + 1)..segs.len() {
            let sb = &segs[j];
            if sa.edge_idx == sb.edge_idx {
                continue;
            }
            let sx = sb.b[0] - sb.a[0];
            let sy = sb.b[1] - sb.a[1];
            let cross = rx * sy - ry * sx;
            if cross.abs() <= 1.0e-12 * sa.len * sb.len {
                continue;
            }
            let qpx = sb.a[0] - sa.a[0];
            let qpy = sb.a[1] - sa.a[1];
            let t = (qpx * sy - qpy * sx) / cross;
            let u = (qpx * ry - qpy * rx) / cross;
            let eps_u = snap_tol / sb.len;
            if t >= -eps_t && t <= 1.0 + eps_t && u >= -eps_u && u <= 1.0 + eps_u {
                let tc = t.clamp(0.0, 1.0);
                let uc = u.clamp(0.0, 1.0);
                split_params[i].push(tc);
                split_params[j].push(uc);
                total_splits = total_splits.saturating_add(2);
                if total_splits > max_splits {
                    return None;
                }
            }
        }
    }

    // 2. Spatial vertex quantization merging (3x3 cell neighborhood check within snap_tol).
    let origin = segs[0].a;
    let inv_cell = 1.0 / snap_tol;
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let mut nodes: Vec<[f64; 2]> = Vec::new();

    let mut get_node = |pt: [f64; 2]| -> usize {
        let gx = ((pt[0] - origin[0]) * inv_cell).floor() as i64;
        let gy = ((pt[1] - origin[1]) * inv_cell).floor() as i64;
        let mut best: Option<(usize, f64)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(bucket) = grid.get(&(gx + dx, gy + dy)) {
                    for &nid in bucket {
                        let np = nodes[nid];
                        let d2 = (np[0] - pt[0]).powi(2) + (np[1] - pt[1]).powi(2);
                        if d2 <= snap_tol_sq && best.map(|(_, bd)| d2 < bd).unwrap_or(true) {
                            best = Some((nid, d2));
                        }
                    }
                }
            }
        }
        if let Some((nid, _)) = best {
            return nid;
        }
        let nid = nodes.len();
        nodes.push(pt);
        grid.entry((gx, gy)).or_default().push(nid);
        nid
    };

    let mut unique_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (seg_idx, seg) in segs.iter().enumerate() {
        let params = &mut split_params[seg_idx];
        params.sort_by(f64::total_cmp);
        let min_dt = (snap_tol / seg.len).min(0.25);
        let mut dedup: Vec<f64> = Vec::with_capacity(params.len());
        for &p in params.iter() {
            if let Some(&prev) = dedup.last() {
                if (p - prev).abs() <= min_dt {
                    if p == 1.0 {
                        *dedup.last_mut().unwrap() = 1.0;
                    }
                    continue;
                }
            }
            dedup.push(p);
        }
        if dedup.len() < 2 {
            continue;
        }
        let mut prev_node = get_node([
            seg.a[0] + (seg.b[0] - seg.a[0]) * dedup[0],
            seg.a[1] + (seg.b[1] - seg.a[1]) * dedup[0],
        ]);
        for &p in &dedup[1..] {
            let cur_node = get_node([
                seg.a[0] + (seg.b[0] - seg.a[0]) * p,
                seg.a[1] + (seg.b[1] - seg.a[1]) * p,
            ]);
            if cur_node != prev_node {
                let (u, v) = if prev_node < cur_node {
                    (prev_node, cur_node)
                } else {
                    (cur_node, prev_node)
                };
                unique_edges.insert((u, v));
                prev_node = cur_node;
            }
        }
    }

    if unique_edges.len() < 3 {
        return None;
    }

    // 3. Iterative degree-1 dangling-tail pruning.
    let mut adj: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); nodes.len()];
    for &(u, v) in &unique_edges {
        adj[u].insert(v);
        adj[v].insert(u);
    }
    let mut queue: VecDeque<usize> = VecDeque::new();
    for (u, nbrs) in adj.iter().enumerate() {
        if nbrs.len() == 1 {
            queue.push_back(u);
        }
    }
    while let Some(u) = queue.pop_front() {
        if adj[u].len() != 1 {
            continue;
        }
        let Some(&v) = adj[u].iter().next() else {
            continue;
        };
        adj[u].remove(&v);
        adj[v].remove(&u);
        if adj[v].len() == 1 {
            queue.push_back(v);
        }
    }

    // Collect surviving directed half-edges in deterministic order.
    let mut half_edges: Vec<(usize, usize)> = Vec::new();
    for (u, nbrs) in adj.iter().enumerate() {
        for &v in nbrs {
            half_edges.push((u, v));
        }
    }
    if half_edges.len() < 6 {
        return None;
    }

    // 4. Directed half-edge tightest right-turn simple face walk.
    let tau_full = core::f64::consts::TAU;
    let max_walk_steps = half_edges.len().saturating_mul(2);
    let mut visited_he: HashSet<(usize, usize)> = HashSet::with_capacity(half_edges.len());
    let mut best_loop: Option<(f64, Vec<usize>)> = None;

    let shoelace_abs = |cycle: &[usize]| -> f64 {
        let base = nodes[cycle[0]];
        let mut s = 0.0f64;
        for i in 0..cycle.len() {
            let p0 = nodes[cycle[i]];
            let p1 = nodes[cycle[(i + 1) % cycle.len()]];
            let x0 = p0[0] - base[0];
            let y0 = p0[1] - base[1];
            let x1 = p1[0] - base[0];
            let y1 = p1[1] - base[1];
            s += x0 * y1 - x1 * y0;
        }
        0.5 * s.abs()
    };

    for &(start_u, start_v) in &half_edges {
        if visited_he.contains(&(start_u, start_v)) {
            continue;
        }
        let mut prev = start_u;
        let mut curr = start_v;
        let mut path: Vec<usize> = vec![start_u];
        let mut pos_in_path: HashMap<usize, usize> = HashMap::new();
        pos_in_path.insert(start_u, 0);

        for _ in 0..max_walk_steps {
            visited_he.insert((prev, curr));
            if curr == start_u {
                if path.len() >= 3 {
                    let area = shoelace_abs(&path);
                    if area.is_finite()
                        && area > 1.0e-9
                        && best_loop.as_ref().map(|(ba, _)| area > *ba).unwrap_or(true)
                    {
                        best_loop = Some((area, path));
                    }
                }
                break;
            }
            if let Some(&revisit_pos) = pos_in_path.get(&curr) {
                // Extract clean simple sub-cycle rather than forming a figure-8.
                let sub = path[revisit_pos..].to_vec();
                if sub.len() >= 3 {
                    let area = shoelace_abs(&sub);
                    if area.is_finite()
                        && area > 1.0e-9
                        && best_loop.as_ref().map(|(ba, _)| area > *ba).unwrap_or(true)
                    {
                        best_loop = Some((area, sub));
                    }
                }
                break;
            }
            pos_in_path.insert(curr, path.len());
            path.push(curr);

            // Pick outgoing neighbor minimizing clockwise turn angle from incoming back-vector
            // `alpha_back = atan2(y_prev - y_curr, x_prev - x_curr)`.
            let nbrs = &adj[curr];
            if nbrs.is_empty() {
                break;
            }
            let next_node = if nbrs.len() == 1 {
                *nbrs.iter().next().unwrap()
            } else {
                let pc = nodes[curr];
                let pp = nodes[prev];
                let alpha_back = (pp[1] - pc[1]).atan2(pp[0] - pc[0]);
                let mut chosen: Option<(f64, usize)> = None;
                for &cand in nbrs {
                    if cand == prev {
                        continue;
                    }
                    let pn = nodes[cand];
                    let alpha_out = (pn[1] - pc[1]).atan2(pn[0] - pc[0]);
                    let mut turn = (alpha_back - alpha_out).rem_euclid(tau_full);
                    if turn <= 1.0e-9 {
                        turn = tau_full;
                    }
                    if chosen.map(|(bt, _)| turn < bt).unwrap_or(true) {
                        chosen = Some((turn, cand));
                    }
                }
                match chosen {
                    Some((_, n)) => n,
                    None => break,
                }
            };

            if visited_he.contains(&(curr, next_node)) {
                break;
            }
            prev = curr;
            curr = next_node;
        }
    }

    let (_, cycle) = best_loop?;
    Some(
        cycle
            .into_iter()
            .map(|nid| CadPolylineVertex {
                x: nodes[nid][0],
                y: nodes[nid][1],
                bulge: 0.0,
            })
            .collect(),
    )
}

/// Normalized paper-space viewport entity.
#[derive(Clone, Debug, PartialEq)]
pub struct CadViewport {
    /// Viewport ID (`69` in DXF; `1` is the overall paper viewport which MUST be skipped during baking).
    pub id: i16,
    /// Active status (`on_off > 0` in DWG / group `68 > 0` in DXF).
    pub active: bool,
    pub status_flags: u32,
    pub paper_center: [f64; 2],
    pub paper_size: [f64; 2],
    pub model_target: [f64; 3],
    pub view_dir: [f64; 3],
    /// View center in DCS coordinates (`12/22` in DXF, `VIEWCTR` in DWG).
    pub view_center_dcs: [f64; 2],
    /// View height in DCS units (`45` in DXF, `VIEWSIZE` in DWG).
    pub view_height_dcs: f64,
    /// View twist angle normalized to **radians** (DXF group `51` degrees converted to radians).
    pub view_twist_rad: f64,
    /// Per-viewport frozen layer names (`331` / `341` in DXF, `frozen_layers` in DWG).
    pub frozen_layers: Vec<String>,
    /// Optional non-rectangular clip boundary vertices in paper space.
    pub clip_polygon: Vec<[f64; 2]>,
}

impl Default for CadViewport {
    fn default() -> Self {
        Self {
            id: 2,
            active: true,
            status_flags: 0,
            paper_center: [0.0, 0.0],
            paper_size: [100.0, 100.0],
            model_target: [0.0, 0.0, 0.0],
            view_dir: [0.0, 0.0, 1.0],
            view_center_dcs: [0.0, 0.0],
            view_height_dcs: 100.0,
            view_twist_rad: 0.0,
            frozen_layers: Vec::new(),
            clip_polygon: Vec::new(),
        }
    }
}

/// Custom/proxy CAD entity payload captured from DWG (`PROXY_ENTITY` / `UNKNOWN_ENT`)
/// or DXF (`ACAD_PROXY_ENTITY`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CadCustomEntity {
    pub dxf_class_name: String,
    pub dwg_version_code: u16,
    /// `0` = DWG bitstream payload, `1` = DXF payload.
    pub original_data_format: u8,
    pub proxy_graphics: Vec<u8>,
    pub entity_bits: Vec<u8>,
    pub num_entity_bits: u32,
    pub has_string_stream: bool,
    pub str_start_bit: u32,
    pub str_end_bit: u32,
    /// Ordered custom handle slots resolved to 64-bit absolute handles (preserving `0` slots).
    pub linked_handles: Vec<u64>,
}

/// Normalized raster image entity (`IMAGE`) referencing an `IMAGEDEF` handle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CadRasterImage {
    pub ins_pt: [f64; 3],
    pub u_vec: [f64; 3],
    pub v_vec: [f64; 3],
    /// Image pixel dimensions `[width_px, height_px]`.
    pub image_size: [f64; 2],
    pub imagedef_handle: u64,
    /// Display flags (`0x04` = use clipping, `0x08` = transparency on).
    pub display_flags: u16,
    pub clipping_enabled: bool,
    /// `1` = rectangular (2 pts), `2` = polygonal (`N` pts).
    pub clip_boundary_type: u8,
    pub clip_inverted: bool,
    /// Fade percentage (`0..=100`).
    pub fade: u8,
    /// Raw pixel-space clip boundary vertices.
    pub clip_verts: Vec<[f64; 2]>,
}

/// Normalized geometry variants across DWG and DXF.
#[derive(Clone, Debug, PartialEq)]
pub enum CadEntityKind {
    Line {
        start: [f64; 3],
        end: [f64; 3],
    },
    LwPolyline {
        /// Normalized closed flag (DWG `flag & 0x200` and DXF `flag & 0x01` both map here).
        closed: bool,
        /// `PLINEGEN` flag (`flag & 0x80`): continuous linetype generation across vertices.
        plinegen: bool,
        elevation: f64,
        const_width: f64,
        vertices: Vec<CadPolylineVertex>,
    },
    Circle {
        center: [f64; 3],
        radius: f64,
    },
    Arc {
        center: [f64; 3],
        radius: f64,
        /// Start angle in radians.
        start_angle_rad: f64,
        /// End angle in radians.
        end_angle_rad: f64,
    },
    Ellipse {
        center: [f64; 3],
        major_axis: [f64; 3],
        axis_ratio: f64,
        start_param: f64,
        end_param: f64,
    },
    Spline {
        degree: u16,
        closed: bool,
        knots: Vec<f64>,
        control_points: Vec<[f64; 4]>,
        fit_points: Vec<[f64; 3]>,
    },
    Text {
        ins_pt: [f64; 3],
        align_pt: [f64; 2],
        height: f64,
        rotation_rad: f64,
        width_factor: f64,
        oblique_rad: f64,
        horiz_align: u16,
        vert_align: u16,
        style: String,
        raw_text: String,
    },
    MText {
        ins_pt: [f64; 3],
        x_axis_dir: [f64; 3],
        height: f64,
        rect_width: f64,
        attachment: u16,
        style: String,
        raw_text: String,
    },
    Insert {
        block_name: String,
        ins_pt: [f64; 3],
        scale: [f64; 3],
        rotation_rad: f64,
        num_cols: u16,
        num_rows: u16,
        col_spacing: f64,
        row_spacing: f64,
        attribs: Vec<CadEntity>,
    },
    Solid {
        elevation: f64,
        corners: [[f64; 2]; 4],
    },
    Hatch {
        is_solid: bool,
        /// Hatch island detection style (`0` = Normal, `1` = Outer only, `2` = Ignore islands).
        hatch_style: u8,
        elevation: f64,
        pattern_name: String,
        loops: Vec<CadHatchLoop>,
        def_lines: Vec<CadHatchDefLine>,
    },
    Wipeout {
        /// World/paper polygon boundary vertices.
        boundary: Vec<[f64; 2]>,
        elevation: f64,
    },
    Viewport(CadViewport),
    Point {
        pos: [f64; 3],
    },
    CustomProxy(CadCustomEntity),
    RasterImage(CadRasterImage),
}

/// Applies AutoCAD user-defined `HATCH` synthesis & `double_flag` perpendicular line expansion
/// (`pattern_type == 0`):
/// - If `def_lines` is empty and `scale_spacing > 0`, synthesizes the primary parallel line family.
/// - If `double_flag` is set and `def_lines.len() == 1`, appends the perpendicular (`+90°`) family.
pub(crate) fn finalize_user_defined_hatch_deflines(
    is_solid: bool,
    pattern_type: u8,
    double_flag: bool,
    pattern_angle_rad: f64,
    scale_spacing: f64,
    def_lines: &mut Vec<CadHatchDefLine>,
) {
    if is_solid || pattern_type != 0 {
        return;
    }
    if def_lines.is_empty() && scale_spacing.is_finite() && scale_spacing > 1.0e-9 {
        let ang = if pattern_angle_rad.is_finite() {
            pattern_angle_rad
        } else {
            0.0
        };
        let (sa, ca) = ang.sin_cos();
        def_lines.push(CadHatchDefLine {
            angle_rad: ang,
            base_pt: [0.0, 0.0],
            offset: [-sa * scale_spacing, ca * scale_spacing],
            dashes: Vec::new(),
        });
    }
    if double_flag && def_lines.len() == 1 {
        let first = def_lines[0].clone();
        def_lines.push(CadHatchDefLine {
            angle_rad: first.angle_rad + core::f64::consts::FRAC_PI_2,
            base_pt: first.base_pt,
            offset: [-first.offset[1], first.offset[0]],
            dashes: first.dashes,
        });
    }
}

/// Complete normalized CAD entity.
#[derive(Clone, Debug, PartialEq)]
pub struct CadEntity {
    pub common: CadEntityCommon,
    pub kind: CadEntityKind,
}

/// Reusable CAD block definition (`BLOCKS` section / `BLOCK_HEADER`).
#[derive(Clone, Debug, PartialEq)]
pub struct CadBlock {
    pub name: String,
    pub base_pt: [f64; 3],
    pub entities: Vec<CadEntity>,
}

/// Normalized layout (Model space or a named Paper space layout).
#[derive(Clone, Debug, PartialEq)]
pub struct CadLayout {
    pub name: String,
    pub block_name: String,
    pub is_paper: bool,
    pub tab_order: i16,
    pub entities: Vec<CadEntity>,
}

/// Spatial clipping filter (`SPATIAL_FILTER` / `XCLIP`) associated with an `INSERT` entity.
#[derive(Clone, Debug, PartialEq)]
pub struct CadSpatialFilter {
    pub boundary: Vec<[f64; 2]>,
    pub clip_enabled: bool,
    pub inverted: bool,
    pub inv_orig_blk_row12: [f64; 12],
    pub to_clip_row12: [f64; 12],
}

impl Default for CadSpatialFilter {
    fn default() -> Self {
        const IDENTITY_ROW12: [f64; 12] = [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0,
        ];
        Self {
            boundary: Vec::new(),
            clip_enabled: false,
            inverted: false,
            inv_orig_blk_row12: IDENTITY_ROW12,
            to_clip_row12: IDENTITY_ROW12,
        }
    }
}

/// Extended layout geometry and plot-settings metadata (`LAYOUT` / `PLOTSETTINGS`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CadLayoutMeta {
    /// Physical paper sheet width and height (`44`/`45` in DXF, `paper_width`/`paper_height` in DWG).
    pub paper_size: Option<[f64; 2]>,
    /// Plot paper units (`0` = inches, `1` = millimeters, `2` = pixels).
    pub plot_paper_units: Option<u8>,
    /// Layout limits minimum (`10`/`20` in `AcDbLayout`).
    pub lim_min: Option<[f64; 2]>,
    /// Layout limits maximum (`11`/`21` in `AcDbLayout`).
    pub lim_max: Option<[f64; 2]>,
    /// Layout extents minimum (`14`/`24` in `AcDbLayout`).
    pub ext_min: Option<[f64; 2]>,
    /// Layout extents maximum (`15`/`25` in `AcDbLayout`).
    pub ext_max: Option<[f64; 2]>,
    /// Per-layout `$UCSICON` visibility override (`Some(true)` = hidden, `Some(false)` = visible).
    pub ucsicon_off: Option<bool>,
}

/// Extended metadata for a `STYLE` table entry (fixed height and TrueType family name).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CadTextStyleMeta {
    pub fixed_height: f64,
    pub ttf_family: String,
}

/// Optional TrueType bold/italic flags parsed from `STYLE` `"ACAD"` XData group `1071`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CadTextStyleFontFlags {
    pub bold: bool,
    pub italic: bool,
}

/// `MTEXT` line-spacing parameters (`73`: `1=AtLeast`, `2=Exact`; `44`: factor `0.25..=4.0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CadMTextLineSpacing {
    /// `1` = AtLeast (default), `2` = Exact.
    pub style: u16,
    /// Line spacing factor (default `1.0`, clamped to `0.25..=4.0`).
    pub factor: f64,
}

impl Default for CadMTextLineSpacing {
    fn default() -> Self {
        Self {
            style: 1,
            factor: 1.0,
        }
    }
}

/// Complex embedded shape or text element inside an `LTYPE` pattern definition.
#[derive(Clone, Debug, PartialEq)]
pub struct CadComplexLinetypeElement {
    pub shape_number: u16,
    pub style_name: String,
    pub scale: f64,
    pub rotation_rad: f64,
    pub offset_x: f64,
    pub offset_y: f64,
    pub text: String,
}

impl Default for CadComplexLinetypeElement {
    fn default() -> Self {
        Self {
            shape_number: 0,
            style_name: String::new(),
            scale: 1.0,
            rotation_rad: 0.0,
            offset_x: 0.0,
            offset_y: 0.0,
            text: String::new(),
        }
    }
}

/// Unified CAD document produced by either the DXF parser or DWG WASI sandbox.
#[derive(Clone, Debug, PartialEq)]
pub struct CadDocument {
    pub source_format: String,
    pub header: CadHeader,
    pub layers: Vec<CadLayer>,
    pub linetypes: Vec<CadLinetype>,
    pub styles: Vec<CadTextStyle>,
    pub blocks: BTreeMap<String, CadBlock>,
    pub layouts: Vec<CadLayout>,
    /// 0-based symbol table order (`LAYER_CONTROL.entries`), preserving `"0"` placeholders for null/erased slots.
    pub layer_table_order: Vec<String>,
    /// 0-based symbol table order (`["BYBLOCK", "BYLAYER"]` + `LTYPE_CONTROL.entries`), preserving `"BYLAYER"` placeholders.
    pub linetype_table_order: Vec<String>,
    /// 64-bit `BLOCK_HEADER` handle -> canonical block name.
    pub block_handle_names: BTreeMap<u64, String>,
    /// 64-bit `STYLE` handle -> text style name.
    pub style_handle_names: BTreeMap<u64, String>,
    /// 64-bit `LAYER` handle -> layer name.
    pub layer_handle_names: BTreeMap<u64, String>,
    /// 64-bit `IMAGEDEF` handle -> image file path.
    pub image_defs: BTreeMap<u64, String>,
    /// `INSERT` entity handle -> associated `SPATIAL_FILTER` clipping data.
    pub insert_spatial_filters: BTreeMap<u64, CadSpatialFilter>,
    /// Uppercase `STYLE` name -> extended metadata (`fixed_height`, `ttf_family`).
    pub style_meta: BTreeMap<String, CadTextStyleMeta>,
    /// Uppercase `LTYPE` name -> parallel vector of optional complex element descriptors.
    pub linetype_complex_elements: BTreeMap<String, Vec<Option<CadComplexLinetypeElement>>>,
    /// `LwPolyline` / 2D `Polyline` entity handle -> per-vertex `[start_width, end_width]` pairs.
    pub polyline_vertex_widths: BTreeMap<u64, Vec<[f64; 2]>>,
    /// Uppercase layout block name (or layout name) -> plot/limits/extents metadata.
    pub layout_meta: BTreeMap<String, CadLayoutMeta>,
    /// Uppercase `STYLE` name -> TrueType bold/italic flags from `"ACAD"` XData `1071`.
    pub style_font_flags: BTreeMap<String, CadTextStyleFontFlags>,
    /// `MTEXT` entity handle -> explicit line spacing style (`73`) & factor (`44`).
    pub mtext_line_spacing: BTreeMap<u64, CadMTextLineSpacing>,
    /// Handles of custom AEC single-line text entities whose height is defined in `1.0 em`
    /// rather than TrueType Cap-Height (`upm / capHeight`).
    pub em_height_text_handles: BTreeSet<u64>,
}

impl CadDocument {
    #[must_use]
    pub fn new(source_format: impl Into<String>) -> Self {
        Self {
            source_format: source_format.into(),
            header: CadHeader::default(),
            layers: vec![CadLayer::default()],
            linetypes: Vec::new(),
            styles: vec![CadTextStyle::default()],
            blocks: BTreeMap::new(),
            layouts: Vec::new(),
            layer_table_order: Vec::new(),
            linetype_table_order: Vec::new(),
            block_handle_names: BTreeMap::new(),
            style_handle_names: BTreeMap::new(),
            layer_handle_names: BTreeMap::new(),
            image_defs: BTreeMap::new(),
            insert_spatial_filters: BTreeMap::new(),
            style_meta: BTreeMap::new(),
            linetype_complex_elements: BTreeMap::new(),
            polyline_vertex_widths: BTreeMap::new(),
            layout_meta: BTreeMap::new(),
            style_font_flags: BTreeMap::new(),
            mtext_line_spacing: BTreeMap::new(),
            em_height_text_handles: BTreeSet::new(),
        }
    }

    /// Maps an AutoCAD `$ACADVER` tag (e.g. `"AC1027"`) to the numeric DWG version code (`21..=33`).
    #[must_use]
    pub fn acad_version_to_dwg_code(ver: &str) -> u16 {
        let v = ver.trim().to_ascii_uppercase();
        if let Some(num_str) = v.strip_prefix("AC") {
            if let Ok(num) = num_str.parse::<u32>() {
                return match num {
                    ..=1014 => 21,
                    1015..=1017 => 23,
                    1018..=1020 => 25,
                    1021..=1023 => 27,
                    1024..=1026 => 29,
                    1027..=1031 => 31,
                    _ => 33,
                };
            }
        }
        23
    }

    /// Normalizes DWG `LWPOLYLINE` flag (`0x200` = closed, `0x100` = plinegen).
    #[must_use]
    pub const fn decode_dwg_lwpolyline_flags(flag: u16) -> (bool, bool) {
        ((flag & 0x0200) != 0, (flag & 0x0100) != 0)
    }

    /// Normalizes DXF `LWPOLYLINE` group 70 flag (`0x01` = closed, `0x80` = plinegen).
    #[must_use]
    pub const fn decode_dxf_lwpolyline_flags(flag: u16) -> (bool, bool) {
        ((flag & 0x0001) != 0, (flag & 0x0080) != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f64, y: f64) -> CadPolylineVertex {
        CadPolylineVertex { x, y, bulge: 0.0 }
    }

    fn poly_area(verts: &[CadPolylineVertex]) -> f64 {
        if verts.is_empty() {
            return 0.0;
        }
        let base = verts[0];
        let mut s = 0.0;
        for i in 0..verts.len() {
            let a = verts[i];
            let b = verts[(i + 1) % verts.len()];
            s += (a.x - base.x) * (b.y - base.y) - (b.x - base.x) * (a.y - base.y);
        }
        0.5 * s.abs()
    }

    #[test]
    fn r19_chain_hatch_loop_edges_trims_symmetric_and_asymmetric_overshoots() {
        // 1. Symmetric 0.5-unit overshoots on all 4 edges (derived flag=33 bar [-90..-1, 144..148]).
        let sym_edges = vec![
            vec![pt(-90.5, 144.0), pt(-0.5, 144.0)],
            vec![pt(-1.0, 143.5), pt(-1.0, 148.5)],
            vec![pt(-0.5, 148.0), pt(-90.5, 148.0)],
            vec![pt(-90.0, 148.5), pt(-90.0, 143.5)],
        ];
        let sym_loop = chain_hatch_loop_edges(sym_edges);
        assert_eq!(
            sym_loop.len(),
            4,
            "symmetric overshoots must prune to exact 4 corners"
        );
        assert!(
            (poly_area(&sym_loop) - 356.0).abs() < 1e-6,
            "expected area 89 * 4 = 356.0, got {:.6}",
            poly_area(&sym_loop)
        );
        for v in &sym_loop {
            assert!(
                (-90.001..=-0.999).contains(&v.x) && (143.999..=148.001).contains(&v.y),
                "trimmed corner out of true rectangle bounds: {v:?}"
            );
        }

        // 2. Asymmetric (+1.0 vs +6.0) overshoots and reversed/unordered edges (zero bowtie hollowing).
        let asym_edges = vec![
            vec![pt(106.0, 20.0), pt(-1.0, 20.0)], // top reversed, +6.0 right, +1.0 left
            vec![pt(0.0, -1.0), pt(0.0, 26.0)],    // left, +1.0 bottom, +6.0 top
            vec![pt(-1.0, 0.0), pt(106.0, 0.0)],   // bottom
            vec![pt(100.0, 26.0), pt(100.0, -1.0)], // right reversed
        ];
        let asym_loop = chain_hatch_loop_edges(asym_edges);
        assert_eq!(
            asym_loop.len(),
            4,
            "asymmetric overshoots must prune to exact 4 corners"
        );
        assert!(
            (poly_area(&asym_loop) - 2000.0).abs() < 1e-6,
            "expected exact 100 x 20 = 2000.0 area, got {:.6}",
            poly_area(&asym_loop)
        );
        for v in &asym_loop {
            assert!(
                (-1e-6..=100.0 + 1e-6).contains(&v.x) && (-1e-6..=20.0 + 1e-6).contains(&v.y),
                "asymmetric trimmed corner leaked overshoot: {v:?}"
            );
        }

        // 3. Concave L-shape with overshooting arms trims cleanly to 6 vertices with exact area 300.
        let l_edges = vec![
            vec![pt(-2.0, 0.0), pt(22.0, 0.0)],
            vec![pt(20.0, -2.0), pt(20.0, 12.0)],
            vec![pt(22.0, 10.0), pt(8.0, 10.0)],
            vec![pt(10.0, 8.0), pt(10.0, 22.0)],
            vec![pt(12.0, 20.0), pt(-2.0, 20.0)],
            vec![pt(0.0, 22.0), pt(0.0, -2.0)],
        ];
        let l_loop = chain_hatch_loop_edges(l_edges);
        assert_eq!(l_loop.len(), 6, "L-shape must prune to exact 6 corners");
        assert!(
            (poly_area(&l_loop) - 300.0).abs() < 1e-6,
            "L-shape area must equal 20*10 + 10*10 = 300.0, got {:.6}",
            poly_area(&l_loop)
        );
    }

    #[test]
    fn r19_chain_hatch_loop_edges_respects_complexity_caps_without_panic() {
        // >256 segments with residual gap must gracefully fall back to Stage 3 sequence.
        let many_segs: Vec<Vec<CadPolylineVertex>> = (0..270)
            .map(|i| {
                vec![
                    pt(f64::from(i) * 10.0, 0.0),
                    pt(f64::from(i) * 10.0 + 5.0, 0.0),
                ]
            })
            .collect();
        let fallback = chain_hatch_loop_edges(many_segs);
        assert_eq!(fallback.len(), 540);
    }

    #[test]
    fn r19_chain_hatch_loop_edges_handles_high_survey_coordinates_and_2048_greedy_cap() {
        // 1. High survey coordinates (1e8, 1e8): asymmetric +1.0/+6.0 overshoots and small 0.5x0.5
        //    hatch must trim cleanly without f64 shoelace catastrophic cancellation.
        let ox = 100_000_000.0;
        let oy = 100_000_000.0;
        let asym_edges = vec![
            vec![pt(ox + 106.0, oy + 20.0), pt(ox - 1.0, oy + 20.0)],
            vec![pt(ox + 0.0, oy - 1.0), pt(ox + 0.0, oy + 26.0)],
            vec![pt(ox - 1.0, oy + 0.0), pt(ox + 106.0, oy + 0.0)],
            vec![pt(ox + 100.0, oy + 26.0), pt(ox + 100.0, oy - 1.0)],
        ];
        let asym_loop = chain_hatch_loop_edges(asym_edges);
        assert_eq!(asym_loop.len(), 4);
        assert!(
            (poly_area(&asym_loop) - 2000.0).abs() < 1e-4,
            "expected area 2000.0 at (1e8, 1e8), got {:.6}",
            poly_area(&asym_loop)
        );
        for v in &asym_loop {
            assert!(
                (ox - 1e-4..=ox + 100.0 + 1e-4).contains(&v.x)
                    && (oy - 1e-4..=oy + 20.0 + 1e-4).contains(&v.y),
                "trimmed corner out of bounds at (1e8, 1e8): {v:?}"
            );
        }

        // Small 0.5 x 0.5 rectangle at (1e8, 1e8): absolute x*y has ULP = 2.0, so un-rebased
        // shoelace collapses area to 0.0 and rejects the valid face.
        let tiny_edges = vec![
            vec![pt(ox + 0.7, oy + 0.5), pt(ox - 0.2, oy + 0.5)],
            vec![pt(ox, oy - 0.2), pt(ox, oy + 0.7)],
            vec![pt(ox - 0.2, oy), pt(ox + 0.7, oy)],
            vec![pt(ox + 0.5, oy + 0.7), pt(ox + 0.5, oy - 0.2)],
        ];
        let tiny_loop = chain_hatch_loop_edges(tiny_edges);
        assert_eq!(
            tiny_loop.len(),
            4,
            "small hatch at (1e8, 1e8) must prune to exact 4 corners"
        );
        assert!(
            (poly_area(&tiny_loop) - 0.25).abs() < 1e-5,
            "expected area 0.25 at (1e8, 1e8), got {:.6}",
            poly_area(&tiny_loop)
        );

        // 2. Unordered/reversed clean loop of 1,100 edges (within MAX_GREEDY_EDGES = 2048) must
        //    chain via Stage 3 rather than skipping to raw Stage 2 concatenation.
        let count = 1100usize;
        let mut ring_edges: Vec<Vec<CadPolylineVertex>> = (0..count)
            .map(|i| {
                let a0 = (i as f64) * core::f64::consts::TAU / (count as f64);
                let a1 = (((i + 1) % count) as f64) * core::f64::consts::TAU / (count as f64);
                let v0 = pt(100.0 * a0.cos(), 100.0 * a0.sin());
                let v1 = pt(100.0 * a1.cos(), 100.0 * a1.sin());
                if i % 2 == 1 {
                    vec![v1, v0]
                } else {
                    vec![v0, v1]
                }
            })
            .collect();
        ring_edges.swap(1, 500);
        let chained = chain_hatch_loop_edges(ring_edges);
        assert_eq!(
            chained.len(),
            count + 1,
            "1100-edge unordered/reversed clean ring must deduplicate shared endpoints via Stage 3"
        );
    }
}
