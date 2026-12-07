//! Original `.pat` hatch pattern parser, case-insensitive CAD predefined alias library,
//! 1D spatial-bucketed rotated scanline clipper, and per-layout deterministic `80k / 800k`
//! solid-fallback state machine.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use xcad_dwg_sandbox::CadHatchDefLine;

const SHARED_HATCH_CAP_BATCH: u64 = 4_096;

const XCAD_PAT_SRC: &str = include_str!("../../../assets/patterns-open/xcad.pat");
const XCAD_ISO_PAT_SRC: &str = include_str!("../../../assets/patterns-open/xcad-iso.pat");

/// Case-insensitive CAD predefined pattern alias table mapping standard drawing names
/// to original `xCAD` pattern definitions in `assets/patterns-open/{xcad.pat,xcad-iso.pat}`.
const PREDEFINED_ALIASES: &[(&str, &str)] = &[
    ("ANSI31", "XCAD_DIAG45"),
    ("ANSI32", "XCAD_DIAG_PAIR45"),
    ("ANSI33", "XCAD_ALT_DASH45"),
    ("ANSI34", "XCAD_GROUP4_45"),
    ("ANSI35", "XCAD_BAND_DASH45"),
    ("ANSI36", "XCAD_MARBLE_45"),
    ("ANSI37", "XCAD_CROSS45"),
    ("ANSI38", "XCAD_ALUM_45"),
    ("NET", "XCAD_GRID_ORTHO"),
    ("NET3", "XCAD_GRID_TRI60"),
    ("DOTS", "XCAD_DOT_MATRIX"),
    ("DASH", "XCAD_DASH_STAGGER"),
    ("LINE", "XCAD_PARALLEL_HORIZ"),
    ("CROSS", "XCAD_CROSS_PLUS"),
    ("SLASH", "XCAD_DIAG45"),
    ("BSLASH", "XCAD_DIAG_BSLASH"),
    ("HONEY", "XCAD_HEX_HONEYCOMB"),
    ("TRIANG", "XCAD_TRIANGLE_MESH"),
    ("SQUARE", "XCAD_SQUARE_TILE"),
    ("ZIGZAG", "XCAD_ZIGZAG_WAVE"),
    ("AR-BRSTD", "XCAD_BRICK_STD"),
    ("AR-B816", "XCAD_BLOCK_8X16"),
    ("AR-CONC", "XCAD_CONCRETE_AGG"),
    ("AR-RSHKE", "XCAD_SHINGLE_SHAKE"),
    ("AR-SAND", "XCAD_SAND_STIPPLE"),
    ("EARTH", "XCAD_EARTH_SOIL"),
    ("GRAVEL", "XCAD_GRAVEL_STONES"),
    ("GRASS", "XCAD_GRASS_TUFTS"),
    ("INSUL", "XCAD_INSULATION_BAT"),
    ("STEEL", "XCAD_DIAG45"),
    ("PLAST", "XCAD_PLAST_BAND"),
    ("CLAY", "XCAD_CLAY_MASONRY"),
    ("CORK", "XCAD_CORK_GRAIN"),
    ("ACAD_ISO02W100", "XCAD_ISO_DASH"),
    ("ACAD_ISO03W100", "XCAD_ISO_DASH_SPACE"),
    ("ACAD_ISO04W100", "XCAD_ISO_LONG_DASH_DOT"),
    ("ACAD_ISO05W100", "XCAD_ISO_LONG_DASH_2DOT"),
    ("ACAD_ISO06W100", "XCAD_ISO_LONG_DASH_3DOT"),
    ("ACAD_ISO07W100", "XCAD_ISO_DOT"),
    ("ACAD_ISO08W100", "XCAD_ISO_LONG_DASH_SHORT_DASH"),
    ("ACAD_ISO09W100", "XCAD_ISO_LONG_DASH_2SHORT_DASH"),
    ("ACAD_ISO10W100", "XCAD_ISO_DASH_DOT"),
    ("ACAD_ISO11W100", "XCAD_ISO_2DASH_DOT"),
    ("ACAD_ISO12W100", "XCAD_ISO_DASH_2DOT"),
    ("ACAD_ISO13W100", "XCAD_ISO_2DASH_2DOT"),
    ("ACAD_ISO14W100", "XCAD_ISO_DASH_3DOT"),
    ("ACAD_ISO15W100", "XCAD_ISO_2DASH_3DOT"),
    ("JIS_LC_20", "XCAD_JIS_LC_20"),
    ("JIS_STN_1E", "XCAD_JIS_STN_1E"),
    ("JIS_WOOD", "XCAD_JIS_WOOD"),
];

/// Parsed line family entry from a `.pat` file (unscaled, in pattern design units).
#[derive(Clone, Debug, PartialEq)]
pub struct PatLineDef {
    pub angle_deg: f64,
    pub origin: [f64; 2],
    pub delta: [f64; 2],
    pub dashes: Vec<f64>,
}

/// Parsed `.pat` pattern definition (`*NAME, description` + one or more line families).
#[derive(Clone, Debug, PartialEq)]
pub struct PatDefinition {
    pub name: String,
    pub description: String,
    pub lines: Vec<PatLineDef>,
}

/// Resolution result for a CAD predefined hatch pattern name.
#[derive(Clone, Debug, PartialEq)]
pub enum ResolvedPattern {
    Solid,
    DefLines(Vec<CadHatchDefLine>),
}

/// Parses `.pat` text (`; comments`, blank lines, `*NAME, desc`, and comma-separated line families).
#[must_use]
pub fn parse_pat_str(src: &str) -> Vec<PatDefinition> {
    let mut defs: Vec<PatDefinition> = Vec::new();
    let mut current: Option<PatDefinition> = None;

    for raw_line in src.lines() {
        let stripped = match raw_line.split_once(';') {
            Some((before, _)) => before.trim(),
            None => raw_line.trim(),
        };
        if stripped.is_empty() {
            continue;
        }
        if let Some(header) = stripped.strip_prefix('*') {
            if let Some(prev) = current.take() {
                if !prev.name.is_empty() && !prev.lines.is_empty() {
                    defs.push(prev);
                }
            }
            let (name, desc) = match header.split_once(',') {
                Some((n, d)) => (n.trim(), d.trim()),
                None => (header.trim(), ""),
            };
            if !name.is_empty() {
                current = Some(PatDefinition {
                    name: name.to_string(),
                    description: desc.to_string(),
                    lines: Vec::new(),
                });
            }
            continue;
        }

        let Some(ref mut def) = current else {
            continue;
        };

        let mut vals: Vec<f64> = Vec::with_capacity(8);
        let mut valid = true;
        for part in stripped.split(',') {
            let tok = part.trim();
            if tok.is_empty() {
                continue;
            }
            match tok.parse::<f64>() {
                Ok(v) if v.is_finite() => vals.push(v),
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if valid && vals.len() >= 5 {
            def.lines.push(PatLineDef {
                angle_deg: vals[0],
                origin: [vals[1], vals[2]],
                delta: [vals[3], vals[4]],
                dashes: vals[5..].to_vec(),
            });
        }
    }

    if let Some(prev) = current {
        if !prev.name.is_empty() && !prev.lines.is_empty() {
            defs.push(prev);
        }
    }
    defs
}

/// In-memory library of original xCAD `.pat` definitions with case-insensitive CAD alias lookup.
#[derive(Clone, Debug, Default)]
pub struct PatLibrary {
    patterns: HashMap<String, PatDefinition>,
}

impl PatLibrary {
    /// Builds the default library from embedded `assets/patterns-open/{xcad.pat,xcad-iso.pat}`
    /// and binds all standard CAD predefined aliases case-insensitively.
    #[must_use]
    pub fn with_defaults() -> Self {
        let mut lib = Self::default();
        lib.extend_from_pat_str(XCAD_PAT_SRC);
        lib.extend_from_pat_str(XCAD_ISO_PAT_SRC);
        lib
    }

    /// Parses and inserts pattern definitions from `.pat` text into the library.
    pub fn extend_from_pat_str(&mut self, src: &str) {
        for def in parse_pat_str(src) {
            self.patterns.insert(def.name.to_ascii_uppercase(), def);
        }
    }

    /// Looks up a pattern definition by canonical name or case-insensitive CAD predefined alias.
    #[must_use]
    pub fn get(&self, pattern_name: &str) -> Option<&PatDefinition> {
        let key = pattern_name.trim().to_ascii_uppercase();
        if key.is_empty() {
            return None;
        }
        if let Some(def) = self.patterns.get(&key) {
            return Some(def);
        }
        for &(alias, canonical) in PREDEFINED_ALIASES {
            if alias == key {
                return self.patterns.get(canonical);
            }
        }
        None
    }

    /// Resolves a CAD predefined pattern name into OCS `CadHatchDefLine`s (or `Solid`),
    /// composing entity `pattern_scale` and `pattern_angle_rad`.
    #[must_use]
    pub fn resolve_deflines(
        &self,
        pattern_name: &str,
        pattern_scale: f64,
        pattern_angle_rad: f64,
    ) -> Option<ResolvedPattern> {
        let key = pattern_name.trim().to_ascii_uppercase();
        if key == "SOLID" {
            return Some(ResolvedPattern::Solid);
        }
        let def = self.get(&key)?;
        let scale = if pattern_scale.is_finite() && pattern_scale > 0.0 {
            pattern_scale
        } else {
            1.0
        };
        let entity_angle = if pattern_angle_rad.is_finite() {
            pattern_angle_rad
        } else {
            0.0
        };
        let (sin_e, cos_e) = entity_angle.sin_cos();

        let mut out = Vec::with_capacity(def.lines.len());
        for line in &def.lines {
            let total_angle = line.angle_deg.to_radians() + entity_angle;
            let (sin_a, cos_a) = total_angle.sin_cos();

            let ox = line.origin[0] * scale;
            let oy = line.origin[1] * scale;
            let base_pt = [ox * cos_e - oy * sin_e, ox * sin_e + oy * cos_e];

            // In `.pat`, `delta[0]` is shift along the line direction and `delta[1]` is
            // perpendicular spacing between parallel lines.
            let dx = line.delta[0] * scale;
            let dy = line.delta[1] * scale;
            let offset = [dx * cos_a - dy * sin_a, dx * sin_a + dy * cos_a];

            let dashes = line.dashes.iter().map(|&d| d * scale).collect();
            out.push(CadHatchDefLine {
                angle_rad: total_angle,
                base_pt,
                offset,
                dashes,
            });
        }
        Some(ResolvedPattern::DefLines(out))
    }
}

/// Maximum per-family scanline count at default / large scale (`E <= 100` or `E >= 10_000`).
pub const HATCH_FAMILY_DENSITY_BASE: u64 = 80_000;
/// Per-layout cumulative hatch segment circuit breaker.
pub const HATCH_LAYOUT_SEGMENT_LIMIT: u64 = 800_000;
/// Uniform dot-thinning cap for pure-dot stipple hatches that pass Guard 1.
pub const MAX_PURE_DOT_HATCH_PRIMS: usize = 16_384;

/// A clipped hatch stroke or dot in pre-viewport OCS coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HatchSegment {
    pub p0: [f64; 2],
    pub p1: [f64; 2],
    pub is_dot: bool,
}

/// Outcome of the deterministic `80k / 800k` hatch scanline clipper.
#[derive(Clone, Debug, PartialEq)]
pub enum HatchClipOutcome {
    Segments(Vec<HatchSegment>),
    FallbackSolid,
}

/// Crate-internal outcome extending [`HatchClipOutcome`] with early deferral when concurrent
/// wave-wide hatch scratch exceeds `HATCH_LAYOUT_SEGMENT_LIMIT`, keeping the public
/// [`HatchClipOutcome`] enum exhaustive and backward-compatible.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TrackedHatchClipOutcome {
    Outcome(HatchClipOutcome),
    DeferredSequentialReplay,
}

struct SharedHatchTracker<'a> {
    shared: Option<&'a AtomicU64>,
    pending: u64,
    charged: u64,
    committed: bool,
}

impl<'a> SharedHatchTracker<'a> {
    #[inline]
    fn new(shared: Option<&'a AtomicU64>) -> Self {
        Self {
            shared,
            pending: 0,
            charged: 0,
            committed: false,
        }
    }

    #[inline]
    fn charge(&mut self, delta: u64) -> bool {
        let Some(shared) = self.shared else {
            return false;
        };
        self.pending = self.pending.saturating_add(delta);
        if self.pending >= SHARED_HATCH_CAP_BATCH {
            let d = std::mem::take(&mut self.pending);
            self.charged = self.charged.saturating_add(d);
            if shared.fetch_add(d, Ordering::Relaxed).saturating_add(d) > HATCH_LAYOUT_SEGMENT_LIMIT
            {
                return true;
            }
        }
        false
    }

    #[inline]
    fn flush(&mut self) -> bool {
        let Some(shared) = self.shared else {
            return false;
        };
        if self.pending > 0 {
            let d = std::mem::take(&mut self.pending);
            self.charged = self.charged.saturating_add(d);
            if shared.fetch_add(d, Ordering::Relaxed).saturating_add(d) > HATCH_LAYOUT_SEGMENT_LIMIT
            {
                return true;
            }
        }
        false
    }

    #[inline]
    fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for SharedHatchTracker<'_> {
    fn drop(&mut self) {
        if !self.committed && self.charged > 0 {
            if let Some(shared) = self.shared {
                shared.fetch_sub(self.charged, Ordering::Relaxed);
            }
        }
    }
}

/// Computes Guard 1's effective per-family scanline density limit `D_eff` from pre-viewport OCS span `E`.
#[must_use]
pub fn compute_effective_family_density_limit(ocs_max_span: f64) -> u64 {
    if ocs_max_span.is_finite() && ocs_max_span > 100.0 && ocs_max_span < 10_000.0 {
        ((ocs_max_span / 10_000.0) * (HATCH_FAMILY_DENSITY_BASE as f64) + 0.5).floor() as u64
    } else {
        HATCH_FAMILY_DENSITY_BASE
    }
}

#[derive(Clone, Copy)]
struct RotatedEdge {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

/// Scalar-only plan for one hatch line family (allocated with zero per-family edge/bucket heap
/// until after all families pass Guard 1).
struct FamilyPlan<'a> {
    dl: &'a CadHatchDefLine,
    sin_a: f64,
    cos_a: f64,
    bx: f64,
    by: f64,
    step_x: f64,
    step_y: f64,
    k_min: i64,
    k_max: i64,
    x_min: f64,
    x_max: f64,
    period: f64,
    active_in_period: usize,
    has_positive_dash: bool,
}

impl FamilyPlan<'_> {
    #[inline]
    fn inv_scan(&self, ox: f64, oy: f64, xp: f64, yp: f64) -> [f64; 2] {
        [
            ox + self.sin_a * xp + self.cos_a * yp,
            oy - self.cos_a * xp + self.sin_a * yp,
        ]
    }
}

/// Reusable 1D spatial bucket workspace shared across all families of a hatch entity (one family
/// at a time) so multi-family hatches never allocate `N_families * M_edges` simultaneously.
struct ScanWorkspace {
    edges: Vec<RotatedEdge>,
    buckets: Vec<Vec<usize>>,
    x_min: f64,
    bucket_width: f64,
}

impl ScanWorkspace {
    fn new(m_edges: usize, n_buckets: usize) -> Self {
        Self {
            edges: Vec::with_capacity(m_edges),
            buckets: vec![Vec::new(); n_buckets.max(1)],
            x_min: 0.0,
            bucket_width: 0.0,
        }
    }

    fn populate_for_family(
        &mut self,
        rings: &[Vec<[f64; 2]>],
        ox: f64,
        oy: f64,
        fam: &FamilyPlan<'_>,
    ) {
        self.edges.clear();
        for b in &mut self.buckets {
            b.clear();
        }
        self.x_min = fam.x_min;
        let n_buckets = self.buckets.len();
        let span_x = fam.x_max - fam.x_min;
        self.bucket_width = if span_x > 0.0 {
            span_x / (n_buckets as f64)
        } else {
            0.0
        };

        for ring in rings {
            if ring.len() < 3 {
                continue;
            }
            let rot = |p: [f64; 2]| -> [f64; 2] {
                let rx = p[0] - ox;
                let ry = p[1] - oy;
                [
                    fam.sin_a * rx - fam.cos_a * ry,
                    fam.cos_a * rx + fam.sin_a * ry,
                ]
            };
            let mut prev = rot(ring[ring.len() - 1]);
            for &curr_raw in ring {
                let curr = rot(curr_raw);
                if prev[0].is_finite()
                    && prev[1].is_finite()
                    && curr[0].is_finite()
                    && curr[1].is_finite()
                    && (prev[0] - curr[0]).abs() > 1.0e-18
                {
                    let idx = self.edges.len();
                    self.edges.push(RotatedEdge {
                        x0: prev[0],
                        y0: prev[1],
                        x1: curr[0],
                        y1: curr[1],
                    });
                    if n_buckets == 1 || self.bucket_width <= 0.0 {
                        self.buckets[0].push(idx);
                    } else {
                        let lo = prev[0].min(curr[0]);
                        let hi = prev[0].max(curr[0]);
                        let b0 = (((lo - self.x_min) / self.bucket_width).floor() as isize)
                            .clamp(0, (n_buckets - 1) as isize)
                            as usize;
                        let b1 = (((hi - self.x_min) / self.bucket_width).floor() as isize)
                            .clamp(0, (n_buckets - 1) as isize)
                            as usize;
                        for bucket in &mut self.buckets[b0..=b1] {
                            bucket.push(idx);
                        }
                    }
                }
                prev = curr;
            }
        }
    }

    #[inline]
    fn bucket_for_x(&self, xp: f64) -> usize {
        if self.buckets.len() <= 1 || self.bucket_width <= 0.0 {
            return 0;
        }
        let idx = ((xp - self.x_min) / self.bucket_width).floor() as isize;
        idx.clamp(0, (self.buckets.len() - 1) as isize) as usize
    }

    fn collect_hits(&self, xk: f64, hits: &mut Vec<f64>) {
        hits.clear();
        let b = self.bucket_for_x(xk);
        for &e_idx in &self.buckets[b] {
            let e = self.edges[e_idx];
            // Strict half-open interval rule prevents double-counting shared vertices.
            if (e.x0 <= xk && xk < e.x1) || (e.x1 <= xk && xk < e.x0) {
                let denom = e.x1 - e.x0;
                if denom.abs() > 1.0e-18 {
                    let frac = (xk - e.x0) / denom;
                    let y_hit = e.y0 + frac * (e.y1 - e.y0);
                    if y_hit.is_finite() {
                        hits.push(y_hit);
                    }
                }
            }
        }
        if hits.len() >= 2 {
            hits.sort_by(f64::total_cmp);
        }
    }
}

/// Clips non-solid hatch `def_lines` against cleaned OCS boundary rings using 1D spatial bucketing
/// and the per-layout deterministic `80k / 800k` solid-fallback state machine.
#[must_use]
pub fn clip_hatch_pattern_ocs(
    rings: &[Vec<[f64; 2]>],
    def_lines: &[CadHatchDefLine],
    cumulative_layout_segments: &mut u64,
) -> HatchClipOutcome {
    clip_hatch_pattern_ocs_filtered(rings, def_lines, cumulative_layout_segments, |_, _| true)
}

/// Clips non-solid hatch `def_lines` against cleaned OCS boundary rings with an optional span
/// visibility predicate (e.g. Paper Space viewport AABB culling). Guard 1 (`D_eff`) is always
/// evaluated on the full pre-viewport OCS rings, while spans failing `span_visible(p0_ocs, p1_ocs)`
/// are skipped prior to dash expansion, dot thinning, and `C_layout` accounting.
#[must_use]
pub fn clip_hatch_pattern_ocs_filtered<F>(
    rings: &[Vec<[f64; 2]>],
    def_lines: &[CadHatchDefLine],
    cumulative_layout_segments: &mut u64,
    span_visible: F,
) -> HatchClipOutcome
where
    F: FnMut([f64; 2], [f64; 2]) -> bool,
{
    let mut unused_peak_probe = 0u64;
    clip_hatch_pattern_ocs_filtered_tracked(
        rings,
        def_lines,
        cumulative_layout_segments,
        &mut unused_peak_probe,
        span_visible,
    )
}

/// Identical to [`clip_hatch_pattern_ocs_filtered`], additionally recording into `hatch_peak_probe`
/// the maximum Guard-2 (`HATCH_LAYOUT_SEGMENT_LIMIT`) probe sum `local_cum + candidate` evaluated
/// for any non-exempt (`candidate > 2 * M_edges`) hatch check in this shard.
///
/// If a parallel shard started from `local_cum = 0` and later merges after prefix `global_cum_before`:
/// whenever `global_cum_before == 0`, or `*hatch_peak_probe == 0`, or
/// `global_cum_before.saturating_add(*hatch_peak_probe) <= HATCH_LAYOUT_SEGMENT_LIMIT`,
/// every Guard-2 branch taken during the shard is mathematically identical to sequential execution.
#[must_use]
pub fn clip_hatch_pattern_ocs_filtered_tracked<F>(
    rings: &[Vec<[f64; 2]>],
    def_lines: &[CadHatchDefLine],
    cumulative_layout_segments: &mut u64,
    hatch_peak_probe: &mut u64,
    span_visible: F,
) -> HatchClipOutcome
where
    F: FnMut([f64; 2], [f64; 2]) -> bool,
{
    match clip_hatch_pattern_ocs_filtered_tracked_with_shared_cap(
        rings,
        def_lines,
        cumulative_layout_segments,
        hatch_peak_probe,
        None,
        span_visible,
    ) {
        TrackedHatchClipOutcome::Outcome(out) => out,
        TrackedHatchClipOutcome::DeferredSequentialReplay => HatchClipOutcome::FallbackSolid,
    }
}

/// Identical to [`clip_hatch_pattern_ocs_filtered_tracked`], additionally bounding concurrent
/// wave-wide non-exempt hatch scratch across parallel workers via `shared_hatch_cap`.
///
/// Every `4_096` non-exempt segments/work steps are charged to `shared_hatch_cap` (and released on
/// fallback or deferral). If the shared counter exceeds `HATCH_LAYOUT_SEGMENT_LIMIT` while the
/// shard's local probe is still within the limit, returns
/// [`TrackedHatchClipOutcome::DeferredSequentialReplay`] immediately so the worker frees its
/// partial `Vec<HatchSegment>` and defers exact Guard-2 adjudication to sequential reduction.
#[must_use]
pub(crate) fn clip_hatch_pattern_ocs_filtered_tracked_with_shared_cap<F>(
    rings: &[Vec<[f64; 2]>],
    def_lines: &[CadHatchDefLine],
    cumulative_layout_segments: &mut u64,
    hatch_peak_probe: &mut u64,
    shared_hatch_cap: Option<&AtomicU64>,
    mut span_visible: F,
) -> TrackedHatchClipOutcome
where
    F: FnMut([f64; 2], [f64; 2]) -> bool,
{
    if rings.is_empty() || def_lines.is_empty() {
        return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::Segments(Vec::new()));
    }

    // Compute pre-viewport OCS AABB span `E` and total boundary edge count `M`.
    let mut ocs_min_x = f64::INFINITY;
    let mut ocs_min_y = f64::INFINITY;
    let mut ocs_max_x = f64::NEG_INFINITY;
    let mut ocs_max_y = f64::NEG_INFINITY;
    let mut m_edges: usize = 0;
    let mut origin_pt: Option<[f64; 2]> = None;

    for ring in rings {
        if ring.len() < 3 {
            continue;
        }
        m_edges = m_edges.saturating_add(ring.len());
        for &pt in ring {
            if !pt[0].is_finite() || !pt[1].is_finite() {
                continue;
            }
            if origin_pt.is_none() {
                origin_pt = Some(pt);
            }
            ocs_min_x = ocs_min_x.min(pt[0]);
            ocs_min_y = ocs_min_y.min(pt[1]);
            ocs_max_x = ocs_max_x.max(pt[0]);
            ocs_max_y = ocs_max_y.max(pt[1]);
        }
    }

    let Some([ox, oy]) = origin_pt else {
        return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::Segments(Vec::new()));
    };
    if !ocs_min_x.is_finite() || m_edges == 0 {
        return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::Segments(Vec::new()));
    }

    let e_ocs = (ocs_max_x - ocs_min_x).max(ocs_max_y - ocs_min_y);
    let d_eff = compute_effective_family_density_limit(e_ocs);
    let n_buckets = (m_edges / 50).clamp(1, 100);
    let small_exempt_limit = (m_edges as u64).saturating_mul(2);

    // Pass 1: Scalar-only Guard 1 pre-check over ALL families (zero edge/bucket allocations!).
    let mut plans: Vec<FamilyPlan<'_>> = Vec::with_capacity(def_lines.len());
    for dl in def_lines {
        if !dl.angle_rad.is_finite()
            || !dl.base_pt[0].is_finite()
            || !dl.base_pt[1].is_finite()
            || !dl.offset[0].is_finite()
            || !dl.offset[1].is_finite()
        {
            continue;
        }
        let period: f64 = dl
            .dashes
            .iter()
            .filter(|v| v.is_finite())
            .map(|v| v.abs())
            .sum();
        let active_in_period = dl
            .dashes
            .iter()
            .filter(|v| v.is_finite() && **v >= 0.0)
            .count();
        let has_positive_dash = dl.dashes.iter().any(|v| v.is_finite() && *v > 0.0);

        // Skip all-negative-gap deflines cleanly (zero pen-down dashes or dots).
        if !dl.dashes.is_empty() && active_in_period == 0 {
            continue;
        }

        let (sin_a, cos_a) = dl.angle_rad.sin_cos();
        let raw_dx = sin_a * dl.offset[0] - cos_a * dl.offset[1];
        let raw_dy = cos_a * dl.offset[0] + sin_a * dl.offset[1];
        if !raw_dx.is_finite() || !raw_dy.is_finite() || raw_dx.abs() <= 1.0e-9 {
            return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::FallbackSolid);
        }
        let (step_x, step_y) = if raw_dx < 0.0 {
            (-raw_dx, -raw_dy)
        } else {
            (raw_dx, raw_dy)
        };

        // Scalar projection of ring vertices onto X' to evaluate Guard 1 without allocating edges.
        let mut x_min = f64::INFINITY;
        let mut x_max = f64::NEG_INFINITY;
        for ring in rings {
            if ring.len() < 3 {
                continue;
            }
            for &p in ring {
                if p[0].is_finite() && p[1].is_finite() {
                    let xp = sin_a * (p[0] - ox) - cos_a * (p[1] - oy);
                    if xp.is_finite() {
                        x_min = x_min.min(xp);
                        x_max = x_max.max(xp);
                    }
                }
            }
        }
        if !x_min.is_finite() || !x_max.is_finite() || x_max <= x_min {
            continue;
        }

        // Guard 1: per-family scanline count pre-check (zero intersection or heap work on trigger).
        let row_est = ((x_max - x_min) / step_x).ceil();
        if !row_est.is_finite() || row_est > (d_eff as f64) {
            return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::FallbackSolid);
        }

        let bx_raw = sin_a * (dl.base_pt[0] - ox) - cos_a * (dl.base_pt[1] - oy);
        let by_raw = cos_a * (dl.base_pt[0] - ox) + sin_a * (dl.base_pt[1] - oy);
        let (bx, by) =
            if bx_raw.is_finite() && by_raw.is_finite() && (bx_raw / step_x).abs() <= 1.0e12 {
                (bx_raw, by_raw)
            } else {
                (0.0, 0.0)
            };

        let k_f_min = (x_min - bx) / step_x;
        let k_f_max = (x_max - bx) / step_x;
        if !k_f_min.is_finite()
            || !k_f_max.is_finite()
            || k_f_min.abs() > 1.0e14
            || k_f_max.abs() > 1.0e14
        {
            return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::FallbackSolid);
        }
        let k_min = (k_f_min - 1.0e-9).ceil() as i64;
        let k_max = (k_f_max + 1.0e-9).floor() as i64;
        if k_max < k_min {
            continue;
        }
        if (k_max - k_min) as u64 > d_eff + 1 {
            return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::FallbackSolid);
        }

        plans.push(FamilyPlan {
            dl,
            sin_a,
            cos_a,
            bx,
            by,
            step_x,
            step_y,
            k_min,
            k_max,
            x_min,
            x_max,
            period,
            active_in_period,
            has_positive_dash,
        });
    }

    if plans.is_empty() {
        return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::Segments(Vec::new()));
    }

    // Allocate a SINGLE reusable 1D bucket workspace shared across families one at a time.
    let mut workspace = ScanWorkspace::new(m_edges, n_buckets);

    // Pure-dot stipple hatches (`dashes` non-empty and all finite dashes <= 0.0) that passed
    // Guard 1 apply uniform dot thinning (`<= 16_384`) followed by Guard 2 layout budget check.
    let is_pure_dot_hatch = plans
        .iter()
        .all(|p| !p.dl.dashes.is_empty() && !p.has_positive_dash);
    if is_pure_dot_hatch {
        return clip_pure_dot_families(
            rings,
            &plans,
            ox,
            oy,
            small_exempt_limit,
            &mut workspace,
            cumulative_layout_segments,
            hatch_peak_probe,
            shared_hatch_cap,
            &mut span_visible,
        );
    }

    // Guard 2: per-layout 800,000 circuit breaker with small-hatch exemption (`seg_count <= 2 * M_edges`)
    // AND cumulative dash-cycle step budget so sub-1e-9 non-emitting dashes cannot spin CPU.
    let mut segs: Vec<HatchSegment> = Vec::new();
    let mut seg_count: u64 = 0;
    let mut work_steps: u64 = 0;
    let mut hits: Vec<f64> = Vec::with_capacity(64);
    let mut shared_tracker = SharedHatchTracker::new(shared_hatch_cap);

    for fam in &plans {
        workspace.populate_for_family(rings, ox, oy, fam);
        if workspace.edges.is_empty() {
            continue;
        }
        let use_dashes = !fam.dl.dashes.is_empty() && fam.period > 1.0e-9;
        for k in fam.k_min..=fam.k_max {
            let kf = k as f64;
            let xk = fam.bx + kf * fam.step_x;
            workspace.collect_hits(xk, &mut hits);
            if hits.len() < 2 {
                continue;
            }
            let y_phase = fam.by + kf * fam.step_y;

            for &[y0, y1] in hits.as_chunks::<2>().0 {
                let span = y1 - y0;
                if !span.is_finite() || span <= 1.0e-9 {
                    continue;
                }
                let p0_span = fam.inv_scan(ox, oy, xk, y0);
                let p1_span = fam.inv_scan(ox, oy, xk, y1);
                if !span_visible(p0_span, p1_span) {
                    continue;
                }

                if !use_dashes {
                    seg_count = seg_count.saturating_add(1);
                    work_steps = work_steps.saturating_add(1);
                    if seg_count > small_exempt_limit {
                        let probe = cumulative_layout_segments.saturating_add(seg_count);
                        *hatch_peak_probe = (*hatch_peak_probe).max(probe);
                        if probe > HATCH_LAYOUT_SEGMENT_LIMIT {
                            return TrackedHatchClipOutcome::Outcome(
                                HatchClipOutcome::FallbackSolid,
                            );
                        }
                        if shared_tracker.charge(1) {
                            return TrackedHatchClipOutcome::DeferredSequentialReplay;
                        }
                    }
                    segs.push(HatchSegment {
                        p0: p0_span,
                        p1: p1_span,
                        is_dot: false,
                    });
                    continue;
                }

                // O(1) lower-bound pre-check on guaranteed complete dash cycles within this span
                // (guards both `seg_count` and non-emitting sub-1e-9 dash `work_steps`).
                let full_cycles_f = (span / fam.period).floor();
                if !full_cycles_f.is_finite() {
                    return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::FallbackSolid);
                }
                let full_cycles = if full_cycles_f > (u64::MAX as f64) {
                    u64::MAX
                } else {
                    (full_cycles_f as u64).saturating_sub(1)
                };
                let min_span_steps = full_cycles.saturating_mul(fam.active_in_period as u64);
                let projected_steps = work_steps.saturating_add(min_span_steps);
                if projected_steps > small_exempt_limit {
                    let probe = cumulative_layout_segments.saturating_add(projected_steps);
                    *hatch_peak_probe = (*hatch_peak_probe).max(probe);
                    if probe > HATCH_LAYOUT_SEGMENT_LIMIT {
                        return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::FallbackSolid);
                    }
                    if let Some(shared) = shared_hatch_cap {
                        if shared
                            .load(Ordering::Relaxed)
                            .saturating_add(min_span_steps)
                            > HATCH_LAYOUT_SEGMENT_LIMIT
                        {
                            return TrackedHatchClipOutcome::DeferredSequentialReplay;
                        }
                    }
                }
                if projected_steps > HATCH_LAYOUT_SEGMENT_LIMIT {
                    return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::FallbackSolid);
                }

                let t0 = y0 - y_phase;
                let phase = if (t0 / fam.period).abs() <= 1.0e12 {
                    t0.rem_euclid(fam.period)
                } else {
                    0.0
                };
                let mut rel = -phase;
                while rel <= span + 1.0e-9 {
                    let prev_rel = rel;
                    let step_w = fam.active_in_period.max(1) as u64;
                    work_steps = work_steps.saturating_add(step_w);
                    if work_steps > small_exempt_limit {
                        let probe = cumulative_layout_segments.saturating_add(work_steps);
                        *hatch_peak_probe = (*hatch_peak_probe).max(probe);
                        if probe > HATCH_LAYOUT_SEGMENT_LIMIT {
                            return TrackedHatchClipOutcome::Outcome(
                                HatchClipOutcome::FallbackSolid,
                            );
                        }
                        if shared_tracker.charge(step_w) {
                            return TrackedHatchClipOutcome::DeferredSequentialReplay;
                        }
                    }
                    if work_steps > HATCH_LAYOUT_SEGMENT_LIMIT {
                        return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::FallbackSolid);
                    }
                    for &dash in &fam.dl.dashes {
                        if !dash.is_finite() {
                            continue;
                        }
                        if dash == 0.0 {
                            if rel >= -1.0e-9 && rel <= span + 1.0e-9 {
                                seg_count = seg_count.saturating_add(1);
                                if seg_count > small_exempt_limit {
                                    let probe =
                                        cumulative_layout_segments.saturating_add(seg_count);
                                    *hatch_peak_probe = (*hatch_peak_probe).max(probe);
                                    if probe > HATCH_LAYOUT_SEGMENT_LIMIT {
                                        return TrackedHatchClipOutcome::Outcome(
                                            HatchClipOutcome::FallbackSolid,
                                        );
                                    }
                                }
                                let pt = fam.inv_scan(ox, oy, xk, y0 + rel.clamp(0.0, span));
                                segs.push(HatchSegment {
                                    p0: pt,
                                    p1: pt,
                                    is_dot: true,
                                });
                            }
                        } else if dash > 0.0 {
                            let r0 = rel.max(0.0);
                            let r1 = (rel + dash).min(span);
                            if r1 - r0 > 1.0e-9 {
                                seg_count = seg_count.saturating_add(1);
                                if seg_count > small_exempt_limit {
                                    let probe =
                                        cumulative_layout_segments.saturating_add(seg_count);
                                    *hatch_peak_probe = (*hatch_peak_probe).max(probe);
                                    if probe > HATCH_LAYOUT_SEGMENT_LIMIT {
                                        return TrackedHatchClipOutcome::Outcome(
                                            HatchClipOutcome::FallbackSolid,
                                        );
                                    }
                                }
                                segs.push(HatchSegment {
                                    p0: fam.inv_scan(ox, oy, xk, y0 + r0),
                                    p1: fam.inv_scan(ox, oy, xk, y0 + r1),
                                    is_dot: false,
                                });
                            }
                            rel += dash;
                        } else {
                            rel += -dash;
                        }
                    }
                    // Monotonic ULP guard prevents infinite loop on extreme span/period ratios.
                    if !rel.is_finite() || rel <= prev_rel {
                        break;
                    }
                }
            }
        }
    }

    if seg_count > small_exempt_limit && shared_tracker.flush() {
        return TrackedHatchClipOutcome::DeferredSequentialReplay;
    }

    shared_tracker.commit();
    *cumulative_layout_segments = cumulative_layout_segments.saturating_add(seg_count);
    TrackedHatchClipOutcome::Outcome(HatchClipOutcome::Segments(segs))
}

#[allow(clippy::too_many_arguments)]
fn clip_pure_dot_families<F>(
    rings: &[Vec<[f64; 2]>],
    plans: &[FamilyPlan<'_>],
    ox: f64,
    oy: f64,
    small_exempt_limit: u64,
    workspace: &mut ScanWorkspace,
    cumulative_layout_segments: &mut u64,
    hatch_peak_probe: &mut u64,
    shared_hatch_cap: Option<&AtomicU64>,
    span_visible: &mut F,
) -> TrackedHatchClipOutcome
where
    F: FnMut([f64; 2], [f64; 2]) -> bool,
{
    const MAX_DOT_SPANS: usize = 65_536;
    const MAX_CYCLES_PER_SPAN: usize = 32_768;

    struct DotSpan {
        fam_idx: usize,
        xk: f64,
        y_phase: f64,
        y0: f64,
        y1: f64,
        est_dots: f64,
    }

    let mut spans: Vec<DotSpan> = Vec::new();
    let mut total_est_dots = 0.0f64;
    let mut hits: Vec<f64> = Vec::with_capacity(64);

    for (fam_idx, fam) in plans.iter().enumerate() {
        if spans.len() >= MAX_DOT_SPANS {
            break;
        }
        workspace.populate_for_family(rings, ox, oy, fam);
        if workspace.edges.is_empty() {
            continue;
        }
        let num_rows = (fam.k_max - fam.k_min + 1).max(1);
        let row_stride = if num_rows > MAX_PURE_DOT_HATCH_PRIMS as i64 {
            (num_rows + MAX_PURE_DOT_HATCH_PRIMS as i64 - 1) / (MAX_PURE_DOT_HATCH_PRIMS as i64)
        } else {
            1
        };
        let mut k = fam.k_min;
        while k <= fam.k_max && spans.len() < MAX_DOT_SPANS {
            let kf = k as f64;
            let xk = fam.bx + kf * fam.step_x;
            workspace.collect_hits(xk, &mut hits);
            if hits.len() >= 2 {
                let y_phase = fam.by + kf * fam.step_y;
                for &[y0, y1] in hits.as_chunks::<2>().0 {
                    let span = y1 - y0;
                    if !span.is_finite() || span <= 1.0e-9 {
                        continue;
                    }
                    let p0_span = fam.inv_scan(ox, oy, xk, y0);
                    let p1_span = fam.inv_scan(ox, oy, xk, y1);
                    if !span_visible(p0_span, p1_span) {
                        continue;
                    }
                    let est = if fam.period <= 1.0e-9 {
                        1.0
                    } else {
                        (span / fam.period).ceil().max(1.0) * (fam.active_in_period as f64)
                    };
                    total_est_dots += est;
                    spans.push(DotSpan {
                        fam_idx,
                        xk,
                        y_phase,
                        y0,
                        y1,
                        est_dots: est,
                    });
                    if spans.len() >= MAX_DOT_SPANS {
                        break;
                    }
                }
            }
            k = k.saturating_add(row_stride);
        }
    }

    if spans.is_empty() {
        return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::Segments(Vec::new()));
    }

    let global_factor = if total_est_dots > MAX_PURE_DOT_HATCH_PRIMS as f64 {
        (total_est_dots / MAX_PURE_DOT_HATCH_PRIMS as f64).ceil()
    } else {
        1.0
    };
    let avg_per_span = total_est_dots / (spans.len() as f64);
    let (span_stride, dash_stride) = if global_factor <= 1.0 {
        (1usize, 1usize)
    } else if avg_per_span <= 2.0 {
        ((global_factor as usize).max(1), 1usize)
    } else {
        let s = (global_factor.sqrt().ceil() as usize).clamp(1, (spans.len() / 4).max(1));
        let d = ((global_factor / (s as f64)).ceil() as usize).max(1);
        (s, d)
    };

    let mut segs: Vec<HatchSegment> = Vec::new();
    for (idx, sp) in spans.iter().enumerate() {
        if idx % span_stride != 0 {
            continue;
        }
        if segs.len() >= MAX_PURE_DOT_HATCH_PRIMS {
            break;
        }
        let fam = &plans[sp.fam_idx];
        let span = sp.y1 - sp.y0;
        if fam.period <= 1.0e-9 {
            let pt = fam.inv_scan(ox, oy, sp.xk, sp.y0);
            segs.push(HatchSegment {
                p0: pt,
                p1: pt,
                is_dot: true,
            });
            continue;
        }

        let local_dash_stride = if sp.est_dots > MAX_PURE_DOT_HATCH_PRIMS as f64 {
            dash_stride.max((sp.est_dots / (MAX_PURE_DOT_HATCH_PRIMS as f64)).ceil() as usize)
        } else {
            dash_stride
        };
        let cycle_step = fam.period * (local_dash_stride as f64);
        if !cycle_step.is_finite() || cycle_step <= 1.0e-12 {
            continue;
        }
        let t0 = sp.y0 - sp.y_phase;
        let phase = if (t0 / cycle_step).abs() <= 1.0e12 {
            t0.rem_euclid(cycle_step)
        } else {
            0.0
        };
        let mut rel = -phase;
        let mut guard = 0usize;
        while rel <= span + 1.0e-9
            && segs.len() < MAX_PURE_DOT_HATCH_PRIMS
            && guard < MAX_CYCLES_PER_SPAN
        {
            let prev_rel = rel;
            guard += 1;
            for &dash in &fam.dl.dashes {
                if !dash.is_finite() || segs.len() >= MAX_PURE_DOT_HATCH_PRIMS {
                    continue;
                }
                if dash == 0.0 {
                    if rel >= -1.0e-9 && rel <= span + 1.0e-9 {
                        let pt = fam.inv_scan(ox, oy, sp.xk, sp.y0 + rel.clamp(0.0, span));
                        segs.push(HatchSegment {
                            p0: pt,
                            p1: pt,
                            is_dot: true,
                        });
                    }
                } else if dash < 0.0 {
                    rel += -dash;
                }
            }
            if local_dash_stride > 1 {
                rel += fam.period * ((local_dash_stride - 1) as f64);
            }
            if !rel.is_finite() || rel <= prev_rel {
                break;
            }
        }
    }

    let dot_len = segs.len() as u64;
    if dot_len > small_exempt_limit {
        let probe = cumulative_layout_segments.saturating_add(dot_len);
        *hatch_peak_probe = (*hatch_peak_probe).max(probe);
        if probe > HATCH_LAYOUT_SEGMENT_LIMIT {
            return TrackedHatchClipOutcome::Outcome(HatchClipOutcome::FallbackSolid);
        }
        if let Some(shared) = shared_hatch_cap {
            if shared
                .fetch_add(dot_len, Ordering::Relaxed)
                .saturating_add(dot_len)
                > HATCH_LAYOUT_SEGMENT_LIMIT
            {
                shared.fetch_sub(dot_len, Ordering::Relaxed);
                return TrackedHatchClipOutcome::DeferredSequentialReplay;
            }
        }
    }

    *cumulative_layout_segments = cumulative_layout_segments.saturating_add(dot_len);
    TrackedHatchClipOutcome::Outcome(HatchClipOutcome::Segments(segs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pat_comments_blank_lines_and_resolves_all_cad_aliases_with_scale_and_angle() {
        let sample = "\
; leading comment
   ; indented comment

*CUSTOM_DASH, Demo dashed hatch
45, 1.0, 2.0, 0.5, 1.5, 2.0, -1.0, 0.0, -0.5 ; trailing comment
";
        let defs = parse_pat_str(sample);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].name, "CUSTOM_DASH");
        assert_eq!(defs[0].description, "Demo dashed hatch");
        assert_eq!(defs[0].lines.len(), 1);
        assert!((defs[0].lines[0].angle_deg - 45.0).abs() < 1e-12);
        assert_eq!(defs[0].lines[0].origin, [1.0, 2.0]);
        assert_eq!(defs[0].lines[0].delta, [0.5, 1.5]);
        assert_eq!(defs[0].lines[0].dashes, vec![2.0, -1.0, 0.0, -0.5]);

        let lib = PatLibrary::with_defaults();
        assert_eq!(
            lib.resolve_deflines("solid", 1.0, 0.0),
            Some(ResolvedPattern::Solid)
        );
        assert_eq!(
            lib.resolve_deflines("SOLID", 5.0, 0.5),
            Some(ResolvedPattern::Solid)
        );

        let required_aliases = [
            "ANSI31",
            "ansi32",
            "ANSI33",
            "ANSI34",
            "ANSI35",
            "ANSI36",
            "ANSI37",
            "ANSI38",
            "NET",
            "NET3",
            "DOTS",
            "DASH",
            "LINE",
            "CROSS",
            "SLASH",
            "BSLASH",
            "HONEY",
            "TRIANG",
            "SQUARE",
            "ZIGZAG",
            "AR-BRSTD",
            "ar-b816",
            "AR-CONC",
            "AR-RSHKE",
            "AR-SAND",
            "EARTH",
            "GRAVEL",
            "GRASS",
            "INSUL",
            "STEEL",
            "PLAST",
            "CLAY",
            "CORK",
            "ACAD_ISO02W100",
            "ACAD_ISO03W100",
            "ACAD_ISO04W100",
            "ACAD_ISO05W100",
            "ACAD_ISO06W100",
            "ACAD_ISO07W100",
            "ACAD_ISO08W100",
            "ACAD_ISO09W100",
            "ACAD_ISO10W100",
            "ACAD_ISO11W100",
            "ACAD_ISO12W100",
            "ACAD_ISO13W100",
            "ACAD_ISO14W100",
            "ACAD_ISO15W100",
            "JIS_LC_20",
            "JIS_STN_1E",
            "JIS_WOOD",
        ];
        for alias in required_aliases {
            let resolved = lib
                .resolve_deflines(alias, 2.0, 0.0)
                .unwrap_or_else(|| panic!("missing predefined alias {alias}"));
            match resolved {
                ResolvedPattern::DefLines(lines) => {
                    assert!(
                        !lines.is_empty(),
                        "alias {alias} must produce at least 1 defline"
                    );
                }
                ResolvedPattern::Solid => panic!("alias {alias} must not resolve to Solid"),
            }
        }

        // Verify scale + entity angle composition on ANSI31 (45° base, 0.125 spacing):
        // With scale=4.0 and entity angle=+45° (PI/4), total angle = 90° and spacing = 0.5.
        let Some(ResolvedPattern::DefLines(ansi31)) =
            lib.resolve_deflines("ansi31", 4.0, core::f64::consts::FRAC_PI_4)
        else {
            panic!("ANSI31 must resolve to DefLines");
        };
        assert_eq!(ansi31.len(), 1);
        assert!((ansi31[0].angle_rad - core::f64::consts::FRAC_PI_2).abs() < 1e-9);
        assert!((ansi31[0].offset[0] - (-0.5)).abs() < 1e-9);
        assert!(ansi31[0].offset[1].abs() < 1e-9);
    }

    fn rect_ring(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    #[test]
    fn rotated_scanline_clipper_clips_45deg_staggered_dashes_and_dots_with_hole() {
        let outer = rect_ring(0.0, 0.0, 20.0, 20.0);
        let hole = rect_ring(6.0, 6.0, 14.0, 14.0);
        let lib = PatLibrary::with_defaults();
        let Some(ResolvedPattern::DefLines(lines)) = lib.resolve_deflines("ANSI31", 8.0, 0.0)
        else {
            panic!("ANSI31 must resolve");
        };
        let mut c_layout = 0u64;
        let HatchClipOutcome::Segments(segs) =
            clip_hatch_pattern_ocs(&[outer, hole], &lines, &mut c_layout)
        else {
            panic!("expected pattern segments, not solid fallback");
        };
        assert!(!segs.is_empty());
        assert_eq!(c_layout, segs.len() as u64);
        for seg in &segs {
            assert!(!seg.is_dot);
            let mid = [0.5 * (seg.p0[0] + seg.p1[0]), 0.5 * (seg.p0[1] + seg.p1[1])];
            let inside_hole = mid[0] > 6.01 && mid[0] < 13.99 && mid[1] > 6.01 && mid[1] < 13.99;
            assert!(!inside_hole, "segment midpoint {mid:?} leaked into hole");
        }
    }

    #[test]
    fn guard1_density_threshold_and_degenerate_spacing_trigger_solid_fallback() {
        assert_eq!(compute_effective_family_density_limit(50.0), 80_000);
        assert_eq!(compute_effective_family_density_limit(100.0), 80_000);
        assert_eq!(compute_effective_family_density_limit(1_000.0), 8_000);
        assert_eq!(compute_effective_family_density_limit(5_000.0), 40_000);
        assert_eq!(compute_effective_family_density_limit(10_000.0), 80_000);
        assert_eq!(compute_effective_family_density_limit(50_000.0), 80_000);

        // E = 1000 -> D_eff = 8000; spacing 0.1 -> 10_000 rows > 8000 -> immediate FallbackSolid.
        let rings = vec![rect_ring(0.0, 0.0, 1_000.0, 1_000.0)];
        let dense_dl = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 0.0],
            offset: [0.0, 0.1],
            dashes: Vec::new(),
        }];
        let mut c_layout = 123u64;
        assert_eq!(
            clip_hatch_pattern_ocs(&rings, &dense_dl, &mut c_layout),
            HatchClipOutcome::FallbackSolid
        );
        assert_eq!(c_layout, 123, "FallbackSolid must not mutate C_layout");

        // Degenerate spacing |d_X'| <= 1e-9 must degrade immediately to FallbackSolid.
        let zero_spacing = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 0.0],
            offset: [5.0, 0.0], // parallel to angle=0 -> d_X' == 0
            dashes: Vec::new(),
        }];
        assert_eq!(
            clip_hatch_pattern_ocs(&rings, &zero_spacing, &mut c_layout),
            HatchClipOutcome::FallbackSolid
        );
    }

    #[test]
    fn guard2_800k_circuit_breaker_discards_partial_segments_and_exempts_small_hatches() {
        let rings = vec![rect_ring(0.0, 0.0, 20.0, 20.0)]; // M_edges = 4 -> exemption <= 8 segs
        let dl_small = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 2.5],
            offset: [0.0, 5.0], // 4 scanlines -> 4 segments <= 2 * 4 = 8
            dashes: Vec::new(),
        }];
        let dl_medium = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 0.5],
            offset: [0.0, 1.0], // 20 scanlines -> 20 segments > 2 * 4 = 8
            dashes: Vec::new(),
        }];

        // Pre-seed C_layout near 800_000.
        let mut c_layout = 799_990u64;
        // Medium hatch (20 segs): 799_990 + 20 > 800_000 AND 20 > 8 -> FallbackSolid, C_layout untouched!
        assert_eq!(
            clip_hatch_pattern_ocs(&rings, &dl_medium, &mut c_layout),
            HatchClipOutcome::FallbackSolid
        );
        assert_eq!(
            c_layout, 799_990,
            "aborted hatch must NOT add partial segments to C_layout"
        );

        // Even when C_layout > 800_000, small hatch (4 segs <= 2 * 4) is exempted and adds to C_layout!
        c_layout = 800_100;
        let HatchClipOutcome::Segments(small_segs) =
            clip_hatch_pattern_ocs(&rings, &dl_small, &mut c_layout)
        else {
            panic!("small hatch (seg_count <= 2 * M_edges) must be exempted from 800k breaker");
        };
        assert_eq!(small_segs.len(), 4);
        assert_eq!(c_layout, 800_104);
    }

    #[test]
    fn sub_1e9_positive_dash_halts_via_guard2_step_budget_and_pure_dot_honors_800k() {
        // 1. Sub-1e-9 positive dash (`[5e-10, -6e-10]`, period = 1.1e-9 > 1e-9):
        //    r1 - r0 <= 1e-9 emits 0 segments per cycle, so without step accounting it would spin.
        let rings = vec![rect_ring(0.0, 0.0, 5.0e-4, 1.0)];
        let tiny_dash_dl = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 0.0],
            offset: [0.0, 1.0 / 5000.0], // 5000 rows <= 80_000; 5000 * 454_545 = 2.27e9 cycles!
            dashes: vec![5.0e-10, -6.0e-10],
        }];
        let mut c_layout = 0u64;
        assert_eq!(
            clip_hatch_pattern_ocs(&rings, &tiny_dash_dl, &mut c_layout),
            HatchClipOutcome::FallbackSolid,
            "sub-1e-9 non-emitting dashes must trigger Guard 2 step cap immediately"
        );
        assert_eq!(c_layout, 0);

        // 2. Pure-dot hatch when C_layout + thinned dots > 800_000 and dots > 2 * M_edges -> FallbackSolid.
        let dot_rings = vec![rect_ring(0.0, 0.0, 100.0, 100.0)];
        let dot_dl = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 0.0],
            offset: [0.0, 0.5],
            dashes: vec![0.0, -0.5],
        }];
        let mut c_dot = 795_000u64;
        assert_eq!(
            clip_hatch_pattern_ocs(&dot_rings, &dot_dl, &mut c_dot),
            HatchClipOutcome::FallbackSolid,
            "pure-dot hatch pushing C_layout over 800k must fall back to solid"
        );
        assert_eq!(c_dot, 795_000);

        // 3. ANSI36 (*XCAD_MARBLE_45): perpendicular offset between family 0 and family 1 must be half-pitch (0.0625).
        let lib = PatLibrary::with_defaults();
        let Some(ResolvedPattern::DefLines(ansi36)) = lib.resolve_deflines("ANSI36", 1.0, 0.0)
        else {
            panic!("ANSI36 must resolve");
        };
        assert_eq!(ansi36.len(), 2);
        let (sa, ca) = ansi36[0].angle_rad.sin_cos();
        let perp_dist = (-(ansi36[1].base_pt[0] - ansi36[0].base_pt[0]) * sa
            + (ansi36[1].base_pt[1] - ansi36[0].base_pt[1]) * ca)
            .abs();
        assert!(
            (perp_dist - 0.0625).abs() < 1e-6,
            "ANSI36 dashed row must sit midway (0.0625) between 0.125 continuous rows, got {perp_dist}"
        );
    }

    #[test]
    fn tracked_hatch_probe_records_exact_peaks_for_solid_dashed_dot_and_exempt() {
        // 1. Small exempt hatch (`seg_count <= 2 * M_edges = 8`): probe stays 0 while `cum` advances.
        let rings = vec![rect_ring(0.0, 0.0, 10.0, 10.0)];
        let small_dl = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 1.0],
            offset: [0.0, 2.5], // 4 scanlines <= 8
            dashes: Vec::new(),
        }];
        let mut cum = 0u64;
        let mut peak = 0u64;
        let out = clip_hatch_pattern_ocs_filtered_tracked(
            &rings,
            &small_dl,
            &mut cum,
            &mut peak,
            |_, _| true,
        );
        assert!(matches!(out, HatchClipOutcome::Segments(ref s) if s.len() == 4));
        assert_eq!(cum, 4);
        assert_eq!(
            peak, 0,
            "exempt hatch (<= 2*M_edges) must leave hatch_peak_probe at 0"
        );

        // 2. Non-exempt solid-line hatch (`20` lines > 8): peak records `cum_before + 20`.
        let med_dl = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 0.25],
            offset: [0.0, 0.5], // 20 lines
            dashes: Vec::new(),
        }];
        let out2 = clip_hatch_pattern_ocs_filtered_tracked(
            &rings,
            &med_dl,
            &mut cum,
            &mut peak,
            |_, _| true,
        );
        let HatchClipOutcome::Segments(s2) = out2 else {
            panic!("expected segments");
        };
        assert_eq!(s2.len(), 20);
        assert_eq!(cum, 24);
        assert_eq!(peak, 24);

        // 3. Dashed hatch where `work_steps` >= `seg_count` records >= `cum_before + work_steps`.
        let dash_dl = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 0.5],
            offset: [0.0, 1.0], // 10 rows
            dashes: vec![1.0, -1.0],
        }];
        let mut cum_d = 0u64;
        let mut peak_d = 0u64;
        let out_d = clip_hatch_pattern_ocs_filtered_tracked(
            &rings,
            &dash_dl,
            &mut cum_d,
            &mut peak_d,
            |_, _| true,
        );
        let HatchClipOutcome::Segments(sd) = out_d else {
            panic!("expected dashed segments");
        };
        assert!(sd.len() > 8);
        assert!(
            peak_d >= cum_d,
            "dashed hatch peak probe ({peak_d}) must cover emitted seg_count ({cum_d})"
        );

        // 4. Pure-dot hatch records `cum_before + dot_len` when `dot_len > 2 * M_edges`.
        let dot_rings = vec![rect_ring(0.0, 0.0, 20.0, 20.0)];
        let dot_dl = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 0.5],
            offset: [0.0, 1.0],
            dashes: vec![0.0, -1.0],
        }];
        let mut cum_p = 10u64;
        let mut peak_p = 0u64;
        let out_p = clip_hatch_pattern_ocs_filtered_tracked(
            &dot_rings,
            &dot_dl,
            &mut cum_p,
            &mut peak_p,
            |_, _| true,
        );
        let HatchClipOutcome::Segments(sp) = out_p else {
            panic!("expected pure dots");
        };
        assert!(sp.len() > 8);
        assert_eq!(cum_p, 10 + sp.len() as u64);
        assert_eq!(peak_p, cum_p);
    }

    #[test]
    fn shared_hatch_cap_defers_excess_concurrent_worker_scratch() {
        let rings = vec![rect_ring(0.0, 0.0, 10_000.0, 100.0)];
        let dl = vec![CadHatchDefLine {
            angle_rad: 0.0,
            base_pt: [0.0, 0.005],
            offset: [0.0, 0.01], // 10,000 non-exempt scanlines
            dashes: Vec::new(),
        }];
        let shared_cap = AtomicU64::new(HATCH_LAYOUT_SEGMENT_LIMIT - 2_000);
        let mut local_cum = 0u64;
        let mut peak = 0u64;
        let out = clip_hatch_pattern_ocs_filtered_tracked_with_shared_cap(
            &rings,
            &dl,
            &mut local_cum,
            &mut peak,
            Some(&shared_cap),
            |_, _| true,
        );
        assert_eq!(out, TrackedHatchClipOutcome::DeferredSequentialReplay);
        assert_eq!(local_cum, 0);
        assert_eq!(
            shared_cap.load(Ordering::Relaxed),
            HATCH_LAYOUT_SEGMENT_LIMIT - 2_000,
            "deferred hatch must release its temporary shared charge via RAII Drop"
        );
    }
}
