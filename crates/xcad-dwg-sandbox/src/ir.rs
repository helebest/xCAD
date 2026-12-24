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
    /// When `true`, emit `XCF1` Bit-7 `LITERAL_COLOR` (`0x80`) and bypass theme ACI-7/contrast transforms.
    pub literal_color: bool,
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
            literal_color: false,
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

fn chain_perimeter_and_gap(chain: &[CadPolylineVertex]) -> (f64, f64) {
    if chain.len() < 2 {
        return (0.0, f64::INFINITY);
    }
    let mut perimeter = 0.0f64;
    for w in chain.windows(2) {
        let len = (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
        if len.is_finite() {
            perimeter += len;
        }
    }
    let first = chain[0];
    let last = chain[chain.len() - 1];
    let gap = (first.x - last.x).hypot(first.y - last.y);
    (perimeter, gap)
}

fn chain_signed_area_abs(chain: &[CadPolylineVertex]) -> f64 {
    if chain.len() < 3 {
        return 0.0;
    }
    let base = chain[0];
    let mut s = 0.0f64;
    for i in 0..chain.len() {
        let a = chain[i];
        let b = chain[(i + 1) % chain.len()];
        let x0 = a.x - base.x;
        let y0 = a.y - base.y;
        let x1 = b.x - base.x;
        let y1 = b.y - base.y;
        s += x0 * y1 - x1 * y0;
    }
    0.5 * s.abs()
}

fn chain_has_non_collinear_2d_span(chain: &[CadPolylineVertex]) -> bool {
    if chain.len() < 4 {
        return false;
    }
    let a = chain[0];
    let mut best_b = a;
    let mut best_d2 = 0.0f64;
    for &v in &chain[1..] {
        let d2 = (v.x - a.x).powi(2) + (v.y - a.y).powi(2);
        if d2.is_finite() && d2 > best_d2 {
            best_d2 = d2;
            best_b = v;
        }
    }
    if best_d2 <= 1.0e-12 {
        return false;
    }
    let base_len = best_d2.sqrt();
    let dx = best_b.x - a.x;
    let dy = best_b.y - a.y;
    let mut max_cross = 0.0f64;
    for &v in &chain[1..] {
        let cross = ((v.x - a.x) * dy - (v.y - a.y) * dx).abs();
        if cross.is_finite() && cross > max_cross {
            max_cross = cross;
        }
    }
    max_cross > 1.0e-9 && (max_cross / base_len) > 1.0e-6
}

fn is_valid_closed_hatch_cycle(chain: &[CadPolylineVertex], has_bulge: bool) -> bool {
    let min_verts = if has_bulge { 2 } else { 3 };
    if chain.len() < min_verts {
        return false;
    }
    let (perimeter, gap) = chain_perimeter_and_gap(chain);
    if !perimeter.is_finite() || !gap.is_finite() || perimeter <= 1.0e-9 {
        return false;
    }
    let gap_limit = (1.0e-3 * perimeter).max(0.05);
    if gap > gap_limit {
        return false;
    }
    if has_bulge {
        true
    } else {
        let area = chain_signed_area_abs(chain);
        (area.is_finite() && area > 1.0e-9) || chain_has_non_collinear_2d_span(chain)
    }
}

/// Multi-cycle topology chaining, planar cross-edge face extraction, and open-gap rejection for
/// non-polyline `HATCH` boundary paths (including derived `flag & 0x20 != 0` / `flag = 33` paths).
///
/// Extracts **all** area-significant closed cycles (supporting multiple disjoint islands packed
/// inside a single boundary path) and rejects dangling open edge chains whose closing or step gap
/// exceeds `max(0.05, 1.0e-3 * perimeter)` rather than force-closing them into giant triangles.
#[must_use]
pub fn chain_hatch_loop_multi_cycles(
    edges: Vec<Vec<CadPolylineVertex>>,
    loop_flags: i32,
) -> Vec<Vec<CadPolylineVertex>> {
    const JOIN_EPS_SQ: f64 = 1.0e-12;
    const MAX_GREEDY_EDGES: usize = 2048;
    const MAX_STAGE4_SEGS: usize = 256;
    const MAX_STAGE4_SPLITS: usize = 1024;

    let non_empty: Vec<Vec<CadPolylineVertex>> =
        edges.into_iter().filter(|e| !e.is_empty()).collect();
    if non_empty.is_empty() {
        return Vec::new();
    }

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

    if non_empty.len() == 1 {
        let single = non_empty.into_iter().next().unwrap_or_default();
        let is_derived_multi = (loop_flags & 0x20) != 0;
        if !is_derived_multi && (single.len() >= 3 || has_bulge) {
            return vec![single];
        }
        return if is_valid_closed_hatch_cycle(&single, has_bulge) {
            vec![single]
        } else {
            Vec::new()
        };
    }

    let n = non_empty.len();
    let total_verts: usize = non_empty.iter().map(Vec::len).sum();
    let diag = if min_x.is_finite() && max_x.is_finite() {
        (max_x - min_x).hypot(max_y - min_y).max(1.0)
    } else {
        1.0
    };
    let head_tail_tol = (1.0e-4 * diag).max(1.0e-4);
    let head_tail_tol_sq = head_tail_tol * head_tail_tol;

    // Stage 2: O(N) fast path when already ordered head-to-tail and cleanly closed.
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

    if already_ordered && ordered_closed {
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
        return if is_valid_closed_hatch_cycle(&out, has_bulge) {
            vec![out]
        } else {
            Vec::new()
        };
    }

    if n > MAX_GREEDY_EDGES {
        // O(N) contiguous head-to-tail island splitting so large multi-island paths never bridge
        // unrelated islands into one giant loop.
        let mut runs: Vec<Vec<CadPolylineVertex>> = Vec::new();
        let mut cur: Vec<CadPolylineVertex> = Vec::new();
        let flush_run = |run: &mut Vec<CadPolylineVertex>,
                         out: &mut Vec<Vec<CadPolylineVertex>>| {
            let finished = core::mem::take(run);
            if is_valid_closed_hatch_cycle(&finished, has_bulge) {
                out.push(finished);
            }
        };
        for edge in non_empty {
            let mut should_split = false;
            let mut skip_first = false;
            if let (Some(tail), Some(head)) = (cur.last(), edge.first()) {
                let d2 = (head.x - tail.x).powi(2) + (head.y - tail.y).powi(2);
                let cur_already_closed = cur.len() >= 3
                    && cur.first().is_some_and(|first| {
                        (first.x - tail.x).powi(2) + (first.y - tail.y).powi(2) <= JOIN_EPS_SQ
                    });
                if cur_already_closed || d2 > head_tail_tol_sq {
                    should_split = true;
                } else if d2 <= JOIN_EPS_SQ {
                    skip_first = true;
                }
            }
            if should_split {
                flush_run(&mut cur, &mut runs);
            }
            cur.extend(edge.into_iter().skip(usize::from(skip_first)));
        }
        flush_run(&mut cur, &mut runs);
        return runs;
    }

    // Stage 3: Connected-component endpoint chaining (extracts every disjoint closed island
    // without bridging across unrelated islands).
    let join_tol = (1.0e-4 * diag).max(1.0e-3);
    let join_tol_sq = join_tol * join_tol;
    let mut closed_cycles: Vec<Vec<CadPolylineVertex>> = Vec::new();
    let mut leftover_edges: Vec<Vec<CadPolylineVertex>> = Vec::new();

    let extract_components =
        |src_edges: &[Vec<CadPolylineVertex>],
         step_tol_sq: f64,
         out_closed: &mut Vec<Vec<CadPolylineVertex>>,
         out_leftover: &mut Vec<Vec<CadPolylineVertex>>| {
            let m = src_edges.len();
            let mut used = vec![false; m];
            for seed in 0..m {
                if used[seed] {
                    continue;
                }
                used[seed] = true;
                let mut comp_indices = vec![seed];
                let mut chain = src_edges[seed].clone();
                let mut max_step_gap_sq = 0.0f64;

                let is_closed_tight = |c: &[CadPolylineVertex]| -> bool {
                    let min_v = if has_bulge { 2 } else { 3 };
                    if c.len() < min_v {
                        return false;
                    }
                    let f = c[0];
                    let l = c[c.len() - 1];
                    (f.x - l.x).powi(2) + (f.y - l.y).powi(2) <= step_tol_sq
                };

                // Extend from tail.
                while !is_closed_tight(&chain) {
                    let Some(&tail) = chain.last() else {
                        break;
                    };
                    let mut best: Option<(usize, bool, f64)> = None;
                    for (i, edge) in src_edges.iter().enumerate() {
                        if used[i] {
                            continue;
                        }
                        let (Some(&start), Some(&end)) = (edge.first(), edge.last()) else {
                            continue;
                        };
                        let d_s = (start.x - tail.x).powi(2) + (start.y - tail.y).powi(2);
                        if d_s <= step_tol_sq && best.map(|(_, _, bd)| d_s < bd).unwrap_or(true) {
                            best = Some((i, false, d_s));
                        }
                        let d_e = (end.x - tail.x).powi(2) + (end.y - tail.y).powi(2);
                        if d_e <= step_tol_sq && best.map(|(_, _, bd)| d_e < bd).unwrap_or(true) {
                            best = Some((i, true, d_e));
                        }
                    }
                    let Some((idx, rev, dist_sq)) = best else {
                        break;
                    };
                    used[idx] = true;
                    comp_indices.push(idx);
                    max_step_gap_sq = max_step_gap_sq.max(dist_sq);
                    let edge = &src_edges[idx];
                    let skip = usize::from(dist_sq <= JOIN_EPS_SQ);
                    if rev {
                        chain.extend(edge.iter().rev().skip(skip).copied());
                    } else {
                        chain.extend(edge.iter().skip(skip).copied());
                    }
                }

                // Extend from head if not yet closed.
                while !is_closed_tight(&chain) {
                    let Some(&head) = chain.first() else {
                        break;
                    };
                    let mut best: Option<(usize, bool, f64)> = None;
                    for (i, edge) in src_edges.iter().enumerate() {
                        if used[i] {
                            continue;
                        }
                        let (Some(&start), Some(&end)) = (edge.first(), edge.last()) else {
                            continue;
                        };
                        // Prepending edge forward requires edge.last() near head.
                        let d_e = (end.x - head.x).powi(2) + (end.y - head.y).powi(2);
                        if d_e <= step_tol_sq && best.map(|(_, _, bd)| d_e < bd).unwrap_or(true) {
                            best = Some((i, false, d_e));
                        }
                        // Prepending edge reversed requires edge.first() near head.
                        let d_s = (start.x - head.x).powi(2) + (start.y - head.y).powi(2);
                        if d_s <= step_tol_sq && best.map(|(_, _, bd)| d_s < bd).unwrap_or(true) {
                            best = Some((i, true, d_s));
                        }
                    }
                    let Some((idx, rev, dist_sq)) = best else {
                        break;
                    };
                    used[idx] = true;
                    comp_indices.push(idx);
                    max_step_gap_sq = max_step_gap_sq.max(dist_sq);
                    let edge = &src_edges[idx];
                    let skip = usize::from(dist_sq <= JOIN_EPS_SQ);
                    let mut prefix: Vec<CadPolylineVertex> =
                        Vec::with_capacity(edge.len() + chain.len());
                    if rev {
                        prefix.extend(edge.iter().rev().copied());
                    } else {
                        prefix.extend(edge.iter().copied());
                    }
                    prefix.extend(chain.into_iter().skip(skip));
                    chain = prefix;
                }

                let (perim, _) = chain_perimeter_and_gap(&chain);
                let gap_limit = (1.0e-3 * perim).max(0.05);
                if max_step_gap_sq <= gap_limit * gap_limit
                    && is_valid_closed_hatch_cycle(&chain, has_bulge)
                {
                    out_closed.push(chain);
                } else {
                    for idx in comp_indices {
                        out_leftover.push(src_edges[idx].clone());
                    }
                }
            }
        };

    extract_components(
        &non_empty,
        join_tol_sq,
        &mut closed_cycles,
        &mut leftover_edges,
    );

    // Stage 4: Planar cross-edge intersection splitting + degree-1 tail pruning + ALL positive-area
    // interior simple faces on leftover edges (handles overshooting derived islands while preserving
    // untouched sibling slightly-gapped islands for Stage 4b recovery).
    if !leftover_edges.is_empty() && !has_bulge {
        let (planar_cycles, used_leftover) = try_planar_trim_hatch_loops_tracked(
            &leftover_edges,
            diag,
            MAX_STAGE4_SEGS,
            MAX_STAGE4_SPLITS,
        );
        if !planar_cycles.is_empty() {
            closed_cycles.extend(planar_cycles);
            let remaining: Vec<Vec<CadPolylineVertex>> = leftover_edges
                .into_iter()
                .enumerate()
                .filter_map(|(idx, e)| {
                    (!used_leftover.get(idx).copied().unwrap_or(false)).then_some(e)
                })
                .collect();
            leftover_edges = remaining;
        }
    }

    // Stage 4b: Sub-tolerance slightly-gapped loop recovery (strictly bounded by open-gap limit;
    // NO Stage 5 forced closure of open dangling chains for derived/multi-boundary paths
    // `flag & 0x24 != 0`, e.g. `flag = 33`).
    if !leftover_edges.is_empty() {
        let relaxed_tol = (1.0e-3 * diag).max(0.05);
        let mut rejected = Vec::new();
        extract_components(
            &leftover_edges,
            relaxed_tol * relaxed_tol,
            &mut closed_cycles,
            &mut rejected,
        );
        if closed_cycles.is_empty() && (loop_flags & 0x24) == 0 && !rejected.is_empty() {
            let fallback = chain_hatch_loop_edges(rejected);
            if fallback.len() >= 3 {
                closed_cycles.push(fallback);
            }
        }
    }

    closed_cycles
}

fn try_planar_trim_hatch_loop(
    chains: &[Vec<CadPolylineVertex>],
    diag: f64,
    max_segs: usize,
    max_splits: usize,
) -> Option<Vec<CadPolylineVertex>> {
    let (mut cycles, _) = try_planar_trim_hatch_loops_tracked(chains, diag, max_segs, max_splits);
    if cycles.is_empty() {
        return None;
    }
    cycles.sort_by(|a, b| chain_signed_area_abs(b).total_cmp(&chain_signed_area_abs(a)));
    cycles.into_iter().next()
}

fn try_planar_trim_hatch_loops_tracked(
    chains: &[Vec<CadPolylineVertex>],
    diag: f64,
    max_segs: usize,
    max_splits: usize,
) -> (Vec<Vec<CadPolylineVertex>>, Vec<bool>) {
    use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

    let empty_used = vec![false; chains.len()];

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
                return (Vec::new(), empty_used);
            }
        }
    }
    if segs.len() < 3 {
        return (Vec::new(), empty_used);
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
                    return (Vec::new(), empty_used);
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
    let mut edge_owners: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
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
                edge_owners.entry((u, v)).or_default().push(seg.edge_idx);
                prev_node = cur_node;
            }
        }
    }

    if unique_edges.len() < 3 {
        return (Vec::new(), empty_used);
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
        return (Vec::new(), empty_used);
    }

    // 4. Directed half-edge tightest right-turn simple face walk.
    // Bounded interior faces trace CCW with strictly positive rebased signed area (`> 1e-9`),
    // while unbounded outer component boundaries trace CW with negative signed area.
    let tau_full = core::f64::consts::TAU;
    let max_walk_steps = half_edges.len().saturating_mul(2);
    let mut visited_he: HashSet<(usize, usize)> = HashSet::with_capacity(half_edges.len());
    let mut seen_cycles: HashSet<Vec<usize>> = HashSet::new();
    let mut inner_faces: Vec<Vec<usize>> = Vec::new();

    let shoelace_signed = |cycle: &[usize]| -> f64 {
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
        0.5 * s
    };

    let canonical_cycle_key = |cycle: &[usize]| -> Vec<usize> {
        let min_pos = cycle
            .iter()
            .enumerate()
            .min_by_key(|(_, &v)| v)
            .map(|(i, _)| i)
            .unwrap_or(0);
        let mut key = Vec::with_capacity(cycle.len());
        key.extend_from_slice(&cycle[min_pos..]);
        key.extend_from_slice(&cycle[..min_pos]);
        key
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
                    let area = shoelace_signed(&path);
                    if area.is_finite() && area > 1.0e-9 {
                        let key = canonical_cycle_key(&path);
                        if seen_cycles.insert(key) {
                            inner_faces.push(path);
                        }
                    }
                }
                break;
            }
            if let Some(&revisit_pos) = pos_in_path.get(&curr) {
                // Extract clean simple sub-cycle rather than forming a figure-8.
                let sub = path[revisit_pos..].to_vec();
                if sub.len() >= 3 {
                    let area = shoelace_signed(&sub);
                    if area.is_finite() && area > 1.0e-9 {
                        let key = canonical_cycle_key(&sub);
                        if seen_cycles.insert(key) {
                            inner_faces.push(sub);
                        }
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

    let mut used_chains = empty_used;
    for cycle in &inner_faces {
        for i in 0..cycle.len() {
            let a = cycle[i];
            let b = cycle[(i + 1) % cycle.len()];
            let key = if a < b { (a, b) } else { (b, a) };
            if let Some(owners) = edge_owners.get(&key) {
                for &edge_idx in owners {
                    if let Some(slot) = used_chains.get_mut(edge_idx) {
                        *slot = true;
                    }
                }
            }
        }
    }

    let out_cycles = inner_faces
        .into_iter()
        .map(|cycle| {
            cycle
                .into_iter()
                .map(|nid| CadPolylineVertex {
                    x: nodes[nid][0],
                    y: nodes[nid][1],
                    bulge: 0.0,
                })
                .collect()
        })
        .collect();
    (out_cycles, used_chains)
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

/// Embedded raster image extracted from an `OLE2FRAME` compound container or metafile record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CadEmbeddedRaster {
    pub synthetic_imagedef_handle: u64,
    pub virtual_name: String,
    pub raw_bytes: Vec<u8>,
}

/// Searchable TrueType text run extracted from an `OLE2FRAME` metafile (`EXTTEXTOUTW`/`EXTTEXTOUTA`/`META_TEXTOUT`).
#[derive(Clone, Debug, PartialEq)]
pub struct CadOleText {
    pub ins_pt: [f64; 3],
    pub height: f64,
    pub rotation_rad: f64,
    pub width_factor: f64,
    pub horiz_align: u16,
    pub vert_align: u16,
    pub text: String,
    pub font_family: String,
    pub bold: bool,
    pub italic: bool,
    pub rgba: [u8; 4],
}

/// Decoded `OLE2FRAME` vector, text, and embedded raster payload mapped into CAD world space.
#[derive(Clone, Debug, PartialEq)]
pub struct CadOle2Frame {
    /// Four WCS frame corners `[UL, UR, LR, LL]`.
    pub corners: [[f64; 3]; 4],
    /// Whether vector fills, strokes, or text were decoded (triggers `#FFFFFF` paper backing quad).
    pub has_vector_content: bool,
    /// Decoded vector fills and strokes (all carrying `literal_color = true`).
    pub vector_entities: Vec<CadEntity>,
    /// Decoded TrueType text runs (all rendered with `TEXT_FLAG_LITERAL_COLOR` + `SRH0`/`CHR0`).
    pub texts: Vec<CadOleText>,
    /// Decoded embedded raster placements mapped to sub-quads or the full OLE frame.
    pub raster_images: Vec<CadRasterImage>,
    /// `true` when decoding produced at least one vector primitive, text run, or embedded raster.
    pub decoded_ok: bool,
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
    Ole2Frame(CadOle2Frame),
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

/// Unwraps a keyhole-encoded inverted `SPATIAL_FILTER` boundary polygon.
///
/// Some CAD writers encode an inverted polygonal clip region by bridging an outer infinity box
/// (`|u| >= 1e8 || |v| >= 1e8`, `>= 4` vertices) to a finite interior hole contour (`>= 3`
/// distinct vertices) via a zero-width slit (`points.len() >= 7`). When detected, this extracts
/// the finite interior hole polygon (stripping slit-bridge duplicate vertices) and toggles
/// `inverted`.
#[must_use]
pub fn unwrap_keyhole_spatial_filter(points: &[[f64; 2]], inverted: bool) -> (Vec<[f64; 2]>, bool) {
    const INF_COORD_THRESHOLD: f64 = 1.0e8;
    const BRIDGE_DUP_EPS: f64 = 1.0e-6;

    if points.len() < 7 {
        return (points.to_vec(), inverted);
    }

    let mut inf_pts: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    let mut inner_pts: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    for &pt in points {
        if !pt[0].is_finite() || !pt[1].is_finite() {
            continue;
        }
        if pt[0].abs() >= INF_COORD_THRESHOLD || pt[1].abs() >= INF_COORD_THRESHOLD {
            inf_pts.push(pt);
        } else {
            // Strip consecutive duplicate slit-bridge vertices.
            if let Some(&prev) = inner_pts.last() {
                if (pt[0] - prev[0]).hypot(pt[1] - prev[1]) < BRIDGE_DUP_EPS {
                    continue;
                }
            }
            inner_pts.push(pt);
        }
    }

    // Strip duplicate closing bridge vertex when the slit closes back on vertex 0.
    while inner_pts.len() >= 4 {
        let first = inner_pts[0];
        let last = inner_pts[inner_pts.len() - 1];
        if (first[0] - last[0]).hypot(first[1] - last[1]) < BRIDGE_DUP_EPS {
            inner_pts.pop();
        } else {
            break;
        }
    }

    if inf_pts.len() < 4 || inner_pts.len() < 3 {
        return (points.to_vec(), inverted);
    }

    // Require genuine outer infinity-box separation & strict 4-sided enclosure around `inner_pts`
    // so ordinary finite geodetic/survey polygons straddling `1e8` are NEVER misclassified.
    let mut in_min_x = f64::INFINITY;
    let mut in_min_y = f64::INFINITY;
    let mut in_max_x = f64::NEG_INFINITY;
    let mut in_max_y = f64::NEG_INFINITY;
    for &[x, y] in &inner_pts {
        in_min_x = in_min_x.min(x);
        in_min_y = in_min_y.min(y);
        in_max_x = in_max_x.max(x);
        in_max_y = in_max_y.max(y);
    }
    let in_span = (in_max_x - in_min_x).hypot(in_max_y - in_min_y).max(1.0);

    let mut out_min_x = f64::INFINITY;
    let mut out_min_y = f64::INFINITY;
    let mut out_max_x = f64::NEG_INFINITY;
    let mut out_max_y = f64::NEG_INFINITY;
    for &[x, y] in &inf_pts {
        out_min_x = out_min_x.min(x);
        out_min_y = out_min_y.min(y);
        out_max_x = out_max_x.max(x);
        out_max_y = out_max_y.max(y);
    }
    let out_span_x = out_max_x - out_min_x;
    let out_span_y = out_max_y - out_min_y;
    let min_margin = (in_min_x - out_min_x)
        .min(out_max_x - in_max_x)
        .min(in_min_y - out_min_y)
        .min(out_max_y - in_max_y);

    let is_enclosing_inf_box = out_span_x >= INF_COORD_THRESHOLD
        && out_span_y >= INF_COORD_THRESHOLD
        && out_span_x >= 100.0 * in_span
        && out_span_y >= 100.0 * in_span
        && min_margin >= 1.0e7
        && min_margin >= 10.0 * in_span;

    if is_enclosing_inf_box {
        (inner_pts, !inverted)
    } else {
        (points.to_vec(), inverted)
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

/// Minimum positive local text height floor guarding against division by zero while
/// preserving scale homogeneity across high-magnification blocks (`10^8+`).
pub const MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT: f64 = 1.0e-12;

/// Default CAD fallback text height when neither entity group `40` nor `STYLE.fixed_height` is positive.
pub const DEFAULT_FALLBACK_TEXT_HEIGHT: f64 = 2.5;

/// Resolves effective local text height according to the C1 -> C2 -> C3 truth table:
/// - C1: positive finite `raw_height` wins (floored at [`MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT`]).
/// - C2: otherwise positive finite `style_fixed_height` wins (floored at [`MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT`]).
/// - C3: otherwise positive finite `fallback` (or [`DEFAULT_FALLBACK_TEXT_HEIGHT`]).
#[must_use]
pub fn resolve_effective_local_text_height(
    raw_height: f64,
    style_fixed_height: Option<f64>,
    fallback: f64,
) -> f64 {
    if raw_height.is_finite() && raw_height > 0.0 {
        return raw_height.max(MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT);
    }
    if let Some(fh) = style_fixed_height {
        if fh.is_finite() && fh > 0.0 {
            return fh.max(MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT);
        }
    }
    if fallback.is_finite() && fallback > 0.0 {
        fallback.max(MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT)
    } else {
        DEFAULT_FALLBACK_TEXT_HEIGHT
    }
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

impl CadMTextLineSpacing {
    /// Builds an exact (`style = 2`) line-spacing descriptor whose row-to-row pitch equals
    /// `height + line_gap` under the standard `5/3 * H * factor` cadence.
    #[must_use]
    pub fn exact_from_gap(height: f64, line_gap: f64) -> Self {
        let h = if height.is_finite() && height >= MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT {
            height
        } else {
            DEFAULT_FALLBACK_TEXT_HEIGHT
        };
        let gap = if line_gap.is_finite() && line_gap > 0.0 {
            line_gap
        } else {
            0.0
        };
        let factor = ((h + gap) / ((5.0 / 3.0) * h)).clamp(0.25, 50.0);
        Self { style: 2, factor }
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
    /// Embedded raster images extracted from `OLE2FRAME` payloads, ready for `VolumeKind::RASTER` persistence.
    pub embedded_rasters: Vec<CadEmbeddedRaster>,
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
            embedded_rasters: Vec::new(),
        }
    }

    /// Returns positive finite `STYLE.fixed_height` (group `40`) for `style_name`, if defined.
    #[must_use]
    pub fn style_fixed_height(&self, style_name: &str) -> Option<f64> {
        let key = style_name.trim().to_ascii_uppercase();
        if key.is_empty() {
            return None;
        }
        self.style_meta
            .get(&key)
            .map(|m| m.fixed_height)
            .filter(|&fh| fh.is_finite() && fh > 0.0)
    }

    /// Post-pass resolving any `Text` or `MText` entity (across layouts, blocks, and `Insert.attribs`)
    /// whose raw local `height` is non-positive or non-finite using `STYLE.fixed_height` and the
    /// `2.5` CAD default fallback.
    pub fn resolve_zero_text_heights(&mut self) {
        fn resolve_entity_slice(
            entities: &mut [CadEntity],
            style_meta: &BTreeMap<String, CadTextStyleMeta>,
        ) {
            for ent in entities {
                match &mut ent.kind {
                    CadEntityKind::Text { height, style, .. }
                    | CadEntityKind::MText { height, style, .. } => {
                        let fh = style_meta
                            .get(&style.trim().to_ascii_uppercase())
                            .map(|m| m.fixed_height)
                            .filter(|&v| v.is_finite() && v > 0.0);
                        *height = resolve_effective_local_text_height(
                            *height,
                            fh,
                            DEFAULT_FALLBACK_TEXT_HEIGHT,
                        );
                    }
                    CadEntityKind::Insert { attribs, .. } => {
                        resolve_entity_slice(attribs, style_meta);
                    }
                    CadEntityKind::Ole2Frame(frame) => {
                        resolve_entity_slice(&mut frame.vector_entities, style_meta);
                    }
                    _ => {}
                }
            }
        }

        let style_meta = &self.style_meta;
        for layout in &mut self.layouts {
            resolve_entity_slice(&mut layout.entities, style_meta);
        }
        for blk in self.blocks.values_mut() {
            resolve_entity_slice(&mut blk.entities, style_meta);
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

    #[test]
    fn r25_unwrap_keyhole_spatial_filter_extracts_finite_hole_and_toggles_inverted() {
        // 1. Standard ±1e10 outer frame bridged to a finite inner rectangle [10..20, 10..20] with closing bridge duplicate.
        let keyhole = [
            [-1.0e10, -1.0e10],
            [1.0e10, -1.0e10],
            [1.0e10, 1.0e10],
            [-1.0e10, 1.0e10],
            [-1.0e10, -1.0e10],
            [10.0, 10.0],
            [20.0, 10.0],
            [20.0, 20.0],
            [10.0, 20.0],
            [10.0, 10.0],
        ];
        let (pts, inv) = unwrap_keyhole_spatial_filter(&keyhole, false);
        assert!(inv, "keyhole outer infinity box must toggle inverted=true");
        assert_eq!(
            pts,
            vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]],
            "closing bridge duplicate must be stripped"
        );

        // 2. Cyclic rotation where the slit bridge splits inner vertices with consecutive duplicates.
        let rotated_keyhole = [
            [10.0, 10.0],
            [-1.0e10, -1.0e10],
            [1.0e10, -1.0e10],
            [1.0e10, 1.0e10],
            [-1.0e10, 1.0e10],
            [10.0, 10.0],
            [20.0, 10.0],
            [20.0, 20.0],
            [10.0, 20.0],
        ];
        let (pts2, inv2) = unwrap_keyhole_spatial_filter(&rotated_keyhole, true);
        assert!(!inv2, "toggling already-inverted keyhole yields false");
        assert_eq!(
            pts2,
            vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]]
        );

        // 3. Normal finite clip polygon (<4 infinity vertices) or <7 vertices remains untouched.
        let normal = [[0.0, 0.0], [100.0, 0.0], [100.0, 50.0], [0.0, 50.0]];
        let (pts3, inv3) = unwrap_keyhole_spatial_filter(&normal, false);
        assert!(!inv3);
        assert_eq!(pts3, normal.to_vec());

        // 4. Geodetic survey clip polygon straddling X = 1e8 (4 verts >= 1e8, 3 verts < 1e8)
        //    is a finite local boundary, NOT an enclosing infinity box -> MUST stay untouched!
        let geodetic_straddle = [
            [9.999e7, 3.560e7],
            [1.0001e8, 3.560e7],
            [1.0001e8, 3.561e7],
            [1.00005e8, 3.561e7],
            [1.00002e8, 3.5605e7],
            [9.9995e7, 3.561e7],
            [9.999e7, 3.5605e7],
        ];
        let (pts4, inv4) = unwrap_keyhole_spatial_filter(&geodetic_straddle, false);
        assert!(
            !inv4,
            "geodetic survey clip straddling 1e8 must NOT flip inverted"
        );
        assert_eq!(
            pts4,
            geodetic_straddle.to_vec(),
            "geodetic survey clip straddling 1e8 must keep all 7 vertices"
        );
    }

    #[test]
    fn r25_chain_hatch_loop_multi_cycles_extracts_islands_and_rejects_open_gaps() {
        // 1. flag = 33 path containing TWO disjoint closed islands + ONE dangling open L-chain:
        //    Island A: [0..100, 0..50] (area = 5000)
        //    Island B: [300..360, 0..40] (area = 2400, overshooting derived edges)
        //    Dangling L: (600,0)->(700,0)->(700,100) (gap = 141.42 > max(0.05, 0.2))
        let edges = vec![
            // Island A (unordered + reversed)
            vec![pt(0.0, 0.0), pt(100.0, 0.0)],
            vec![pt(100.0, 50.0), pt(0.0, 50.0)],
            vec![pt(100.0, 0.0), pt(100.0, 50.0)],
            vec![pt(0.0, 50.0), pt(0.0, 0.0)],
            // Island B (overshooting derived walls)
            vec![pt(298.0, 0.0), pt(362.0, 0.0)],
            vec![pt(360.0, -2.0), pt(360.0, 42.0)],
            vec![pt(362.0, 40.0), pt(298.0, 40.0)],
            vec![pt(300.0, 42.0), pt(300.0, -2.0)],
            // Open dangling wall segments (must be rejected, zero fake closing triangle!)
            vec![pt(600.0, 0.0), pt(700.0, 0.0)],
            vec![pt(700.0, 0.0), pt(700.0, 100.0)],
        ];
        let cycles = chain_hatch_loop_multi_cycles(edges, 33);
        assert_eq!(
            cycles.len(),
            2,
            "expected exactly 2 closed islands and 0 dangling open chains, got {}",
            cycles.len()
        );
        let mut areas: Vec<f64> = cycles.iter().map(|c| poly_area(c)).collect();
        areas.sort_by(f64::total_cmp);
        assert!(
            (areas[0] - 2400.0).abs() < 1e-4,
            "island B area must be 2400.0, got {}",
            areas[0]
        );
        assert!(
            (areas[1] - 5000.0).abs() < 1e-4,
            "island A area must be 5000.0, got {}",
            areas[1]
        );

        // 2. Pure open dangling wall chain (gap = 50.0 > max(0.05, 1e-3 * 200)) -> 0 cycles!
        let dangling_only = vec![
            vec![pt(0.0, 0.0), pt(100.0, 0.0)],
            vec![pt(100.0, 0.0), pt(100.0, 50.0)],
            vec![pt(100.0, 50.0), pt(50.0, 50.0)],
        ];
        let rejected = chain_hatch_loop_multi_cycles(dangling_only, 33);
        assert!(
            rejected.is_empty(),
            "open dangling chain with large gap must yield 0 loops, got {}",
            rejected.len()
        );

        // 3. Slightly-gapped valid closed rectangle (gap = 0.02 <= max(0.05, 1e-3 * 400)) -> 1 cycle!
        let tiny_gap = vec![
            vec![pt(0.0, 0.0), pt(100.0, 0.0)],
            vec![pt(100.0, 0.0), pt(100.0, 100.0)],
            vec![pt(100.0, 100.0), pt(0.0, 100.0)],
            vec![pt(0.0, 100.0), pt(0.0, 0.02)],
        ];
        let accepted = chain_hatch_loop_multi_cycles(tiny_gap, 33);
        assert_eq!(accepted.len(), 1, "sub-tolerance gap must remain accepted");
        assert!((poly_area(&accepted[0]) - 10_000.0).abs() < 2.0);

        // 4. Symmetric closed figure-8 / bowtie (signed area == 0, non-zero even-odd area) must NOT be dropped!
        let figure8 = vec![
            vec![pt(0.0, 0.0), pt(10.0, 10.0)],
            vec![pt(10.0, 10.0), pt(10.0, 0.0)],
            vec![pt(10.0, 0.0), pt(0.0, 10.0)],
            vec![pt(0.0, 10.0), pt(0.0, 0.0)],
        ];
        let fig8_cycles = chain_hatch_loop_multi_cycles(figure8, 1);
        assert!(
            !fig8_cycles.is_empty(),
            "closed symmetric figure-8 with signed_area==0 must be preserved for even-odd triangulation"
        );

        // 5. > MAX_GREEDY_EDGES (2200 edges) across TWO disjoint ordered circular islands must split into 2 loops!
        let mut big_two_islands = Vec::with_capacity(2200);
        for cx in [0.0f64, 500.0f64] {
            let n = 1100usize;
            for i in 0..n {
                let a0 = (i as f64) * core::f64::consts::TAU / (n as f64);
                let a1 = (((i + 1) % n) as f64) * core::f64::consts::TAU / (n as f64);
                big_two_islands.push(vec![
                    pt(cx + 50.0 * a0.cos(), 50.0 * a0.sin()),
                    pt(cx + 50.0 * a1.cos(), 50.0 * a1.sin()),
                ]);
            }
        }
        let big_cycles = chain_hatch_loop_multi_cycles(big_two_islands, 33);
        assert_eq!(
            big_cycles.len(),
            2,
            ">2048-edge path with 2 ordered islands must split in O(N) into 2 closed cycles, got {}",
            big_cycles.len()
        );

        // 6. Stage 4 overshooting island + sibling slightly-gapped island (gap 0.03 > join_tol) in same path:
        //    Stage 4 must NOT wipe the sibling island before Stage 4b recovers it!
        let mixed_stage4_4b = vec![
            // Overshooting Island 1: [0..20, 0..10]
            vec![pt(-1.0, 0.0), pt(21.0, 0.0)],
            vec![pt(20.0, -1.0), pt(20.0, 11.0)],
            vec![pt(21.0, 10.0), pt(-1.0, 10.0)],
            vec![pt(0.0, 11.0), pt(0.0, -1.0)],
            // Slightly-gapped Island 2: [50..70, 0..10] with 0.03 step gap at corner (70, 0)
            vec![pt(50.0, 0.0), pt(70.0, 0.0)],
            vec![pt(70.0, 0.03), pt(70.0, 10.0)],
            vec![pt(70.0, 10.0), pt(50.0, 10.0)],
            vec![pt(50.0, 10.0), pt(50.0, 0.0)],
        ];
        let mixed_cycles = chain_hatch_loop_multi_cycles(mixed_stage4_4b, 33);
        assert_eq!(
            mixed_cycles.len(),
            2,
            "Stage 4 must preserve sibling slightly-gapped island for Stage 4b recovery, got {}",
            mixed_cycles.len()
        );
    }
}
