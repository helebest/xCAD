//! xCAD vectorization pipeline: block expansion with safety budgets, OCS (`extrusion`)
//! transforms, scale-aware adaptive curve tessellation, linetype expansion, `WIPEOUT`/`HATCH`
//! ear-clipping triangulation, paper-space viewport double-precision baking, compact
//! layer/pass batch ordering, and `LIN0 ⊕ TXT0` text routing.

pub mod analytic;
pub mod cjk_metrics_table;
mod curves;
pub mod linetype;
mod parallel;
pub mod pat;
pub mod progressive;
pub mod standalone;
pub mod text_layout;
pub mod triangulate;
pub mod xclip;

use crate::analytic::{
    bulge_arc_params, clean_closed_loop, closed_lwpolyline_metrics, ellipse_area_and_perimeter,
    extract_conformal_arc, hatch_shapes_metrics,
};

use crate::linetype::{
    compute_effective_ltscale, expand_linetype_path_spans, expand_linetype_path_spans_with_budget,
    expand_linetype_polyline_with_complex, expand_linetype_polyline_with_complex_budget,
    is_patterned_linetype_with_complex, path_exceeds_dash_period_cap, truncate_ltype_text,
    ComplexTextPlacement, LinetypeTable, LinetypeTextBudget, StyledSegment, StyledSpan,
    MAX_LTYPE_SINGLE_TEXT_BYTES,
};
use crate::pat::{
    clip_hatch_pattern_ocs_filtered_tracked_with_shared_cap, HatchClipOutcome, PatLibrary,
    ResolvedPattern, TrackedHatchClipOutcome, HATCH_LAYOUT_SEGMENT_LIMIT,
};
use crate::progressive::{
    build_search_index_scene, encode_progressive_tile_buckets, partition_progressive_buckets,
    sort_lines_and_tris_with_threads, PartitionInput, ResolvedTextItem,
};
pub use crate::progressive::{
    normalize_raster_basename, xy_to_hilbert, HILBERT_CELL_SUBCHUNK_TRIGGER_PRIMS,
    HILBERT_SUBCHUNK_TARGET_PRIMS, LOD0_BACKBONE_BUDGET_PRIMS, LOD0_TIER0_HARD_CAP_PRIMS,
    MAX_PROGRESSIVE_TILES, TILE_GRID_8X8_THRESHOLD_PRIMS,
};
pub use crate::standalone::{
    canonical_layout_global_name, collect_embedded_inline_rasters, compute_inline_raster_hash64,
    geometry_chunk_hashes, mux_bundle_to_standalone_xcf, resolve_layout_handle,
    sniff_inline_raster_mime_kind, vectorize_standalone_layout_xcf, StandaloneXcfArtifact,
    StandaloneXcfOptions, GEOMETRY_PARITY_TAGS, STANDALONE_DEFAULT_ENCODER_VERSION,
};
use crate::text_layout::{
    is_truetype_cjk_style, measure_single_line_text_width,
    route_literal_single_line_text_with_profile_search, route_mtext_with_profile_search,
    route_single_line_text_for_style_with_ttf_search, route_single_line_text_with_profile_search,
    FontHeightMode, RoutedCharBox, TextFontResources, TextStyleInput,
};
use crate::triangulate::{
    normalize_hatch_rings_for_pattern, normalize_hatch_shapes_styled,
    triangulate_hatch_loops_styled, triangulate_single_ring,
};
use crate::xclip::{
    clip_polygon_wcs_on_plane, clip_segment_params_wcs3, clip_segment_wcs_on_plane,
    clip_simple_rings_no_earcut_on_plane, clip_text_quad_bounds_wcs_on_plane,
    clip_triangle_wcs_on_plane, intersect_polygon_2d, is_wcs_aabb_culled_on_plane,
    is_wcs_aabb_strictly_inside_clip_on_plane, polygon_strictly_contains_polygon,
    subtract_polygon_2d, ClipVolume, Mat4d,
};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::f64::consts::TAU;
use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use xcad_core::{
    aci_to_rgba, arbitrary_axis_basis, compute_rte_origin, pack_order_and_flags, wcs_to_rte, Mat3d,
    ViewportProjection, XcfAnalyticChunks, XcfArcRecord, XcfCompression, XcfEntityRecord,
    XcfImageRecord, XcfLayerRecord, XcfLayoutEntry, XcfLineRecord, XcfMode, XcfRingLoop,
    XcfRingRecord, XcfRingVertex, XcfScene, XcfSceneHead, XcfSnapSegRecord, XcfStringPool,
    XcfTextRecord, XcfTriRecord, XcfViewportRecord, ARC_FLAG_FULL_CIRCLE, IMG_FLAG_ACI7,
    IMG_FLAG_CLIP_INVERTED, IMG_FLAG_TRANSPARENT, LAYER_FLAG_ACI7, LAYER_FLAG_FROZEN,
    LAYER_FLAG_LOCKED, LAYER_FLAG_PLOTTABLE, LAYER_FLAG_VISIBLE, LAYOUT_FLAG_UCSICON_OFF,
    LINE_FLAG_ACI7, LINE_FLAG_ARC_TESSELLATION, LINE_FLAG_DOT_POINT, LINE_FLAG_GLYPH_STROKE,
    LINE_FLAG_HATCH_PATTERN, LINE_FLAG_LINETYPE_DASH, LINE_FLAG_LITERAL_COLOR,
    LINE_FLAG_WIPEOUT_FRAME, MAX_DRAW_ORDER, RING_FLAG_HAS_HOLES, RING_FLAG_IS_HATCH,
    TEXT_FLAG_ACI7, TEXT_FLAG_LITERAL_COLOR, TRI_FLAG_ACI7, TRI_FLAG_LITERAL_COLOR,
    TRI_FLAG_TRANSLUCENT, TRI_FLAG_WIPEOUT_MASK, XCF_PROTOCOL_VERSION,
};
use xcad_dwg_sandbox::{
    encoding_from_dwgcodepage, is_engineering_rebar_font, CadColor, CadDocument, CadEntity,
    CadEntityKind, CadHatchDefLine, CadLayer, CadLayout, CadLineweight, CadPolylineVertex,
    CadViewport, ProxyGraphicsDecoder,
};

#[cfg(test)]
use xcad_core::unpack_order_flags;

/// Threshold above which drawings switch from single-stream compact mode
/// to progressive LOD0 + Hilbert spatial tile streaming.
pub const COMPACT_PRIMITIVE_THRESHOLD: usize = 300_000;

/// Returns the `XCF v1` protocol version targeted by the vectorizer.
#[must_use]
pub const fn target_xcf_version() -> u16 {
    XCF_PROTOCOL_VERSION
}

/// Adaptive `XCF v1` stream packaging mode selected by primitive count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputMode {
    Compact,
    ProgressiveLod,
}

/// Selects the optimal `XCF v1` output mode for a layout given its primitive count.
#[must_use]
pub const fn select_output_mode(primitive_count: usize) -> OutputMode {
    if primitive_count <= COMPACT_PRIMITIVE_THRESHOLD {
        OutputMode::Compact
    } else {
        OutputMode::ProgressiveLod
    }
}

/// Maximum nested `INSERT` / `MINSERT` block expansion depth.
pub const MAX_BLOCK_DEPTH: usize = 32;
/// Hard safety budget on total emitted primitives per layout (guards against MINSERT bombs while
/// accommodating dense multi-discipline prefab drawings).
pub const MAX_LAYOUT_PRIMITIVES: usize = 16_000_000;
/// Hard safety budget on total expanded block instances per layout.
pub const MAX_EXPANDED_BLOCKS: usize = 100_000;
/// Hard safety budget on total `CHR0` character boxes per layout (guards against MINSERT text bombs).
pub const MAX_SEARCH_CHAR_BOXES: usize = 2_000_000;
/// Maximum safe absolute WCS coordinate (`|x|, |y| <= 1e12`); extreme corrupt outliers are
/// discarded before layout extents computation so `HEAD.wcs_extents` and `f32` RTE streams are never poisoned.
pub const MAX_SANE_WCS_COORD: f64 = 1.0e12;

pub(crate) fn swept_arc_bbox_f64(
    center: [f64; 2],
    radius: f64,
    start_angle_rad: f64,
    sweep_angle_rad: f64,
    is_full_circle: bool,
) -> [f64; 4] {
    if is_full_circle || sweep_angle_rad.abs() >= TAU - 1.0e-9 {
        return [
            center[0] - radius,
            center[1] - radius,
            center[0] + radius,
            center[1] + radius,
        ];
    }
    let end_angle = start_angle_rad + sweep_angle_rad;
    let p0 = [
        center[0] + radius * start_angle_rad.cos(),
        center[1] + radius * start_angle_rad.sin(),
    ];
    let p1 = [
        center[0] + radius * end_angle.cos(),
        center[1] + radius * end_angle.sin(),
    ];
    let mut min_x = p0[0].min(p1[0]);
    let mut min_y = p0[1].min(p1[1]);
    let mut max_x = p0[0].max(p1[0]);
    let mut max_y = p0[1].max(p1[1]);

    let angle_in = |theta: f64| -> bool {
        if sweep_angle_rad > 0.0 {
            let d = (theta - start_angle_rad).rem_euclid(TAU);
            d <= sweep_angle_rad + 1.0e-9 || (TAU - d) <= 1.0e-9
        } else {
            let d = (start_angle_rad - theta).rem_euclid(TAU);
            d <= (-sweep_angle_rad) + 1.0e-9 || (TAU - d) <= 1.0e-9
        }
    };
    for &qa in &[
        0.0,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    ] {
        if angle_in(qa) {
            let px = center[0] + radius * qa.cos();
            let py = center[1] + radius * qa.sin();
            min_x = min_x.min(px);
            min_y = min_y.min(py);
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
    }
    [min_x, min_y, max_x, max_y]
}

#[inline]
fn is_sane_wcs_pt(p: [f64; 2]) -> bool {
    p[0].is_finite()
        && p[1].is_finite()
        && p[0].abs() <= MAX_SANE_WCS_COORD
        && p[1].abs() <= MAX_SANE_WCS_COORD
}

#[inline]
fn rte_pt_finite(p: [f32; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

/// Returns a viewport's polygonal clip boundary when it has `>= 3` vertices and every vertex
/// is within safe WCS bounds; otherwise returns an empty slice so Paper Space extents,
/// culling, border emission, and `VPC0` all treat it consistently as rectangular.
#[inline]
fn valid_viewport_clip_polygon(clip_polygon: &[[f64; 2]]) -> &[[f64; 2]] {
    if clip_polygon.len() >= 3 && clip_polygon.iter().all(|&pt| is_sane_wcs_pt(pt)) {
        clip_polygon
    } else {
        &[]
    }
}
/// Default CAD lineweight (`0.25 mm` = `25` in 0.01 mm units).
const DEFAULT_LWT_01MM: u8 = 25;
/// Base target chord-height tolerance in output units for adaptive curve tessellation.
const DEFAULT_CHORD_TOL: f64 = 0.05;

/// Structured error returned by `vectorize_document`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VectorizeError {
    /// Input exceeded host safety budgets (e.g. MINSERT expansion or primitive bomb).
    BudgetExceeded(String),
    /// Internal XCF encoding failure.
    Encode(String),
}

impl fmt::Display for VectorizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BudgetExceeded(m) => write!(f, "vectorization safety budget exceeded: {m}"),
            Self::Encode(m) => write!(f, "vectorization encode error: {m}"),
        }
    }
}

impl std::error::Error for VectorizeError {}

/// Options controlling progressive LOD0 + Hilbert tile partitioning and raster image hash binding.
#[derive(Clone, Debug)]
pub struct VectorizeOptions {
    pub progressive_threshold_prims: usize,
    pub raster_hashes: HashMap<String, u64>,
}

impl Default for VectorizeOptions {
    fn default() -> Self {
        Self {
            progressive_threshold_prims: COMPACT_PRIMITIVE_THRESHOLD,
            raster_hashes: HashMap::new(),
        }
    }
}

/// A single self-contained Hilbert spatial tile (`XcfMode::ProgressiveTile`) produced by
/// progressive entity-granularity partitioning.
#[derive(Clone, Debug)]
pub struct VectorizedTile {
    pub tile_id: u16,
    pub grid_x: u8,
    pub grid_y: u8,
    pub grid_order: u8,
    pub hilbert_code: u32,
    pub bbox_rte: [f32; 4],
    pub prim_count: u32,
    pub entity_count: u32,
    pub etag_xxh3: u64,
    pub scene: XcfScene,
    pub xcf_raw_bytes: Vec<u8>,
}

/// Complete M2c vectorized bundle for a single CAD layout:
/// - `primary_scene` (`XcfMode::Compact` or `XcfMode::ProgressiveLod0`)
/// - `tiles` (empty in `Compact`; `K` Hilbert-sorted `ProgressiveTile` frames in `Progressive`)
/// - `search_scene` (always emitted as `XcfMode::SearchIndex`: `HEAD + STR0 + SRH0 + CHR0`)
/// - `referenced_rasters` (sorted, deduplicated normalized basenames referenced by `RasterImage`)
#[derive(Clone, Debug)]
pub struct VectorizedLayoutBundle {
    pub name: String,
    pub is_paper: bool,
    pub primary_mode: XcfMode,
    pub primary_scene: XcfScene,
    pub primary_xcf_raw_bytes: Vec<u8>,
    pub prim_count: u32,
    pub tiles: Vec<VectorizedTile>,
    pub search_scene: XcfScene,
    pub search_xcf_raw_bytes: Vec<u8>,
    pub referenced_rasters: Vec<String>,
}

/// Output of vectorizing a single CAD layout into an `XCF v1` `Raw(0)` frame.
#[derive(Clone, Debug)]
pub struct VectorizedLayout {
    pub name: String,
    pub is_paper: bool,
    pub scene: XcfScene,
    pub xcf_raw_bytes: Vec<u8>,
    pub prim_count: u32,
}

/// Microsecond stage breakdown for a single layout vectorization pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VectorizeStageTimings {
    pub resource_prep_us: u64,
    pub expand_map_us: u64,
    pub reduce_extents_us: u64,
    pub rte_project_us: u64,
    pub partition_us: u64,
    pub sort_encode_us: u64,
    pub search_encode_us: u64,
    pub total_us: u64,
    pub effective_threads: usize,
    pub shard_count: usize,
    pub hatch_replayed_shards: usize,
}

struct StageTimer {
    #[cfg(not(target_arch = "wasm32"))]
    start: std::time::Instant,
}

impl StageTimer {
    #[inline]
    fn start() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            start: std::time::Instant::now(),
        }
    }

    #[inline]
    fn elapsed_us(&self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            u64::try_from(self.start.elapsed().as_micros()).unwrap_or(u64::MAX)
        }
        #[cfg(target_arch = "wasm32")]
        {
            0
        }
    }
}

struct StaticVectorizerAssets {
    fonts: TextFontResources,
    pat_lib: PatLibrary,
    base_ltypes: LinetypeTable,
}

fn static_vectorizer_assets() -> &'static StaticVectorizerAssets {
    static ASSETS: OnceLock<StaticVectorizerAssets> = OnceLock::new();
    ASSETS.get_or_init(|| StaticVectorizerAssets {
        fonts: TextFontResources::load_open_assets(),
        pat_lib: PatLibrary::with_defaults(),
        base_ltypes: LinetypeTable::with_defaults(),
    })
}

fn resolve_doc_linetypes(doc: &CadDocument) -> Cow<'static, LinetypeTable> {
    let assets = static_vectorizer_assets();
    if doc.linetypes.is_empty() {
        Cow::Borrowed(&assets.base_ltypes)
    } else {
        let mut owned = assets.base_ltypes.clone();
        owned.extend_from_doc(&doc.linetypes);
        Cow::Owned(owned)
    }
}

#[derive(Clone, Debug)]
struct InheritedProps {
    layer: String,
    color: CadColor,
    alpha: u8,
    lineweight: CadLineweight,
    linetype: String,
}

#[derive(Clone, Copy, Debug)]
struct ResolvedStyle {
    rgba: [u8; 4],
    is_aci7: bool,
    literal_color: bool,
    lwt_01mm: u8,
    layer_id: u16,
    layer_frozen: bool,
    layer_visible: bool,
    layer_plottable: bool,
}

impl ResolvedStyle {
    #[inline]
    const fn line_color_flag(self) -> u8 {
        if self.literal_color {
            LINE_FLAG_LITERAL_COLOR
        } else if self.is_aci7 {
            LINE_FLAG_ACI7
        } else {
            0
        }
    }

    #[inline]
    const fn tri_color_flag(self) -> u8 {
        if self.literal_color {
            TRI_FLAG_LITERAL_COLOR
        } else if self.is_aci7 {
            TRI_FLAG_ACI7
        } else {
            0
        }
    }
}

#[derive(Clone, Debug)]
struct RawLinePrim {
    p0: [f64; 2],
    p1: [f64; 2],
    rgba: [u8; 4],
    layer_id: u16,
    viewport_id: u8,
    lwt_01mm: u8,
    raw_order: u64,
    flags: u8,
    entity_idx: u32,
}

/// Candidate 1-px hairline centerline recorded alongside opaque wide-polyline `TRI0` ribbons.
/// Promoted to `LIN0` after layout extents are finalized iff `eff_width < layout_span / 250.0`,
/// preventing sub-pixel MSAA dimming when ribbons shrink below 1 px at extents or moderate zoom.
#[derive(Clone, Debug)]
struct RawWideCenterline {
    line: RawLinePrim,
    eff_width: f64,
}

#[derive(Clone, Debug)]
struct RawTriPrim {
    v0: [f64; 2],
    v1: [f64; 2],
    v2: [f64; 2],
    rgba: [u8; 4],
    layer_id: u16,
    viewport_id: u8,
    raw_order: u64,
    flags: u8,
    entity_idx: u32,
}

#[derive(Clone, Debug)]
struct RawTextPrim {
    anchor: [f64; 2],
    basis_u: [f64; 2],
    basis_v: [f64; 2],
    advance_units: f64,
    rgba: [u8; 4],
    is_aci7: bool,
    literal_color: bool,
    layer_id: u16,
    viewport_id: u8,
    decor_flags: u8,
    raw_order: u64,
    text: String,
    font: String,
    entity_idx: u32,
}

#[derive(Clone, Debug)]
struct RawImagePrim {
    origin: [f64; 2],
    u_extent: [f64; 2],
    v_extent: [f64; 2],
    asset_hash64: u64,
    clip_polygon: Vec<[f64; 2]>,
    raw_order: u64,
    flags: u8,
    entity_idx: u32,
    name: String,
    pixel_width: u16,
    pixel_height: u16,
    layer_id: u16,
    viewport_id: u8,
    alpha: u8,
}

#[derive(Clone, Debug)]
pub(crate) struct RawSearchRun {
    pub text: String,
    pub char_boxes: Vec<RoutedCharBox>,
    pub layer_id: u16,
    pub viewport_id: u8,
    pub entity_idx: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct RawEntityMeta {
    pub handle: u64,
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
    pub has_bounds: bool,
    pub geom_hash32: u32,
    pub layer_id: u16,
    pub entity_kind: u8,
    pub viewport_id: u8,
    pub max_text_height: f64,
}

impl RawEntityMeta {
    fn include_pt(&mut self, p: [f64; 2]) {
        if !is_sane_wcs_pt(p) {
            return;
        }
        if !self.has_bounds {
            self.min_x = p[0];
            self.max_x = p[0];
            self.min_y = p[1];
            self.max_y = p[1];
            self.has_bounds = true;
        } else {
            self.min_x = self.min_x.min(p[0]);
            self.max_x = self.max_x.max(p[0]);
            self.min_y = self.min_y.min(p[1]);
            self.max_y = self.max_y.max(p[1]);
        }
    }

    fn mix_f64(&mut self, v: f64) {
        // Quantize to 1e-4 to keep hash deterministic across minor FP rounding.
        let q = (v * 10_000.0).round() as i64 as u64;
        self.mix_u64(q);
    }

    fn mix_u64(&mut self, v: u64) {
        for b in v.to_le_bytes() {
            self.geom_hash32 ^= u32::from(b);
            self.geom_hash32 = self.geom_hash32.wrapping_mul(16_777_619);
        }
    }

    fn mix_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.geom_hash32 ^= u32::from(b);
            self.geom_hash32 = self.geom_hash32.wrapping_mul(16_777_619);
        }
    }
}

#[derive(Clone, Debug)]
struct RawArcPrim {
    center_out: [f64; 2],
    radius_out: f64,
    start_angle_rad: f64,
    sweep_angle_rad: f64,
    entity_idx: u32,
    layer_id: u16,
    viewport_id: u8,
    flags: u8,
}

#[derive(Clone, Debug)]
struct RawSnapSegPrim {
    p0: [f64; 2],
    p1: [f64; 2],
    entity_idx: u32,
    layer_id: u16,
    viewport_id: u8,
}

#[derive(Clone, Debug)]
struct RawRingPrim {
    bbox_out: [f64; 4],
    area_f64: f64,
    perimeter_f64: f64,
    centroid_out: [f64; 2],
    loops: Vec<Vec<[f64; 2]>>,
    entity_idx: u32,
    layer_id: u16,
    viewport_id: u8,
    flags: u8,
}

#[derive(Clone, Copy, Debug)]
struct TopLevelModelEntity {
    bbox: [f64; 4],
    prim_count: usize,
}

/// Commutative, associative, cross-architecture (`x86_64` / `aarch64` / `wasm32`) signed-zero
/// `min`: orders `-0.0 < +0.0` regardless of operand order (unlike x86 SSE2 `MINSD`).
#[inline]
fn min_f64_signed(a: f64, b: f64) -> f64 {
    if a < b || (a == b && a.is_sign_negative()) {
        a
    } else {
        b
    }
}

/// Commutative, associative, cross-architecture (`x86_64` / `aarch64` / `wasm32`) signed-zero
/// `max`: orders `-0.0 < +0.0` regardless of operand order (unlike x86 SSE2 `MAXSD`).
#[inline]
fn max_f64_signed(a: f64, b: f64) -> f64 {
    if a > b || (a == b && a.is_sign_positive()) {
        a
    } else {
        b
    }
}

const ABORT_HINT_PRIM_BATCH: usize = 1_024;
const ABORT_HINT_BLOCK_BATCH: usize = 256;

/// Relaxed cross-shard budget abort hint so parallel workers exit early on MINSERT/primitive bombs.
/// Exact deterministic error reporting is always adjudicated sequentially during shard reduction.
struct SharedBudgetAbortHint {
    aborted: AtomicBool,
    prims: AtomicUsize,
    transient_chords: AtomicUsize,
    analytic: AtomicUsize,
    blocks: AtomicUsize,
    chr_boxes: AtomicUsize,
    hatch_segs: AtomicU64,
    max_primitives: usize,
    max_blocks: usize,
}

impl SharedBudgetAbortHint {
    #[allow(clippy::too_many_arguments)]
    fn with_prefix(
        prefix_prims: usize,
        prefix_analytic: usize,
        prefix_blocks: usize,
        prefix_chr_boxes: usize,
        prefix_hatch: u64,
        max_primitives: usize,
        max_blocks: usize,
    ) -> Self {
        Self {
            aborted: AtomicBool::new(false),
            prims: AtomicUsize::new(prefix_prims),
            transient_chords: AtomicUsize::new(0),
            analytic: AtomicUsize::new(prefix_analytic),
            blocks: AtomicUsize::new(prefix_blocks),
            chr_boxes: AtomicUsize::new(prefix_chr_boxes),
            hatch_segs: AtomicU64::new(prefix_hatch),
            max_primitives,
            max_blocks,
        }
    }

    #[inline]
    fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::Relaxed)
    }

    #[inline]
    fn trigger_abort(&self) {
        self.aborted.store(true, Ordering::Relaxed);
    }

    #[inline]
    fn charge_prims(&self, delta: usize) -> bool {
        if delta > 0
            && self
                .prims
                .fetch_add(delta, Ordering::Relaxed)
                .saturating_add(delta)
                .saturating_add(self.transient_chords.load(Ordering::Relaxed))
                > self.max_primitives
        {
            self.trigger_abort();
            return true;
        }
        false
    }

    #[inline]
    fn charge_transient_chords(&self, delta: usize) -> bool {
        if delta == 0 {
            return self.is_aborted();
        }
        let new_transient = self
            .transient_chords
            .fetch_add(delta, Ordering::Relaxed)
            .saturating_add(delta);
        if self
            .prims
            .load(Ordering::Relaxed)
            .saturating_add(new_transient)
            > self.max_primitives
        {
            self.trigger_abort();
            return true;
        }
        false
    }

    #[inline]
    fn release_transient_chords(&self, delta: usize) {
        if delta > 0 {
            self.transient_chords.fetch_sub(delta, Ordering::Relaxed);
        }
    }

    #[inline]
    fn charge_analytic(&self, delta: usize) -> bool {
        if delta > 0
            && self
                .analytic
                .fetch_add(delta, Ordering::Relaxed)
                .saturating_add(delta)
                > self.max_primitives
        {
            self.trigger_abort();
            return true;
        }
        false
    }

    #[inline]
    fn charge_blocks(&self, delta: usize) -> bool {
        if delta > 0
            && self
                .blocks
                .fetch_add(delta, Ordering::Relaxed)
                .saturating_add(delta)
                > self.max_blocks
        {
            self.trigger_abort();
            return true;
        }
        false
    }

    #[inline]
    fn charge_chr_boxes(&self, delta: usize) -> bool {
        if delta > 0
            && self
                .chr_boxes
                .fetch_add(delta, Ordering::Relaxed)
                .saturating_add(delta)
                > MAX_SEARCH_CHAR_BOXES
        {
            self.trigger_abort();
            return true;
        }
        false
    }
}

/// RAII guard charging live transient `VarWidthChord` buffers across concurrent parallel workers
/// in `ABORT_HINT_PRIM_BATCH` steps and releasing the charge as soon as the buffer drops.
struct TransientChordTracker {
    hint: Option<Arc<SharedBudgetAbortHint>>,
    charged: usize,
    pending: usize,
}

impl TransientChordTracker {
    #[inline]
    fn new(hint: Option<Arc<SharedBudgetAbortHint>>) -> Self {
        Self {
            hint,
            charged: 0,
            pending: 0,
        }
    }

    #[inline]
    fn record_chord(&mut self) -> Result<(), VectorizeError> {
        let Some(hint) = &self.hint else {
            return Ok(());
        };
        self.pending = self.pending.saturating_add(1);
        if self.pending >= ABORT_HINT_PRIM_BATCH {
            if hint.is_aborted() {
                return Err(VectorizeError::BudgetExceeded(
                    "parallel shard aborted by shared budget hint".to_string(),
                ));
            }
            let d = std::mem::take(&mut self.pending);
            self.charged = self.charged.saturating_add(d);
            if hint.charge_transient_chords(d) {
                return Err(VectorizeError::BudgetExceeded(
                    "parallel shard aborted by shared budget hint".to_string(),
                ));
            }
        }
        Ok(())
    }
}

impl Drop for TransientChordTracker {
    fn drop(&mut self) {
        if self.charged > 0 {
            if let Some(hint) = &self.hint {
                hint.release_transient_chords(self.charged);
            }
        }
    }
}

/// Layout-scoped shared negative cache for empty proxy stubs across parallel shards.
type SharedEmptyProxyStubs = Arc<RwLock<HashSet<(usize, usize)>>>;

/// Global cap on block-local cached spline sample points per collector pass.
const MAX_CACHED_SPLINE_SAMPLE_PTS: usize = 500_000;
/// Maximum cached sample-count slots per block spline.
const MAX_SPLINE_SAMPLE_SLOTS: usize = 2;

/// Block-local (`depth > 0`) spline profile and sampled-point cache entry. Cached values are
/// pure functions of the immutable block definition, so hits are bit-identical to recomputation
/// and output stays deterministic across any shard/thread partition.
struct SplineCacheEntry {
    profile: Option<curves::SplineLocalProfile>,
    samples: Vec<(usize, Vec<[f64; 2]>)>,
}

struct LayoutCollector {
    lines: Vec<RawLinePrim>,
    wide_centerlines: Vec<RawWideCenterline>,
    tris: Vec<RawTriPrim>,
    texts: Vec<RawTextPrim>,
    images: Vec<RawImagePrim>,
    arcs: Vec<RawArcPrim>,
    snap_segs: Vec<RawSnapSegPrim>,
    rings: Vec<RawRingPrim>,
    total_ring_verts: usize,
    search_runs: Vec<RawSearchRun>,
    referenced_rasters: BTreeSet<String>,
    entities: Vec<RawEntityMeta>,
    /// Per-top-level Model Space entity aggregate WCS bbox & primitive count, used for
    /// entity-level outlier-resistant extents so a single stray `INSERT` expanding into
    /// hundreds of thousands of child primitives counts as one top-level entity.
    top_level_model_entities: Vec<TopLevelModelEntity>,
    active_top_level_bbox: Option<[f64; 4]>,
    next_order: u64,
    expanded_blocks: usize,
    max_primitives: usize,
    max_blocks: usize,
    /// Prefix offset for sequential single-unit budget replay (`0` on normal runs).
    prim_budget_offset: usize,
    /// Prefix offset for sequential single-unit analytic budget replay (`0` on normal runs).
    analytic_budget_offset: usize,
    /// Peak transient primitive demand (`total_prims + transient_chords`) observed within a shard,
    /// ensuring clipped/culled variable-width polylines still trigger exact budget replay when
    /// `cum_prims + peak_prim_demand > max_primitives`.
    peak_prim_demand: usize,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    has_extents: bool,
    /// Optional paper-space viewport clip AABB `[min_x, min_y, max_x, max_y]` used to cull
    /// strictly off-viewport primitives before consuming memory/primitive budget.
    active_cull_aabb: Option<[f64; 4]>,
    /// Per-layout cumulative hatch segment counter for Guard 2 (`800,000` circuit breaker).
    /// Strictly scoped to a single layout pass for 100% deterministic XCF output.
    cumulative_hatch_segments: u64,
    /// Peak Guard-2 non-exempt probe observed within a parallel shard (`0` if never probed).
    hatch_peak_probe: u64,
    /// Set when a parallel worker deferred a patterned hatch via wave-wide shared hatch cap.
    needs_hatch_replay: bool,
    /// Cache of `(proxy_graphics.as_ptr() as usize, len)` stubs that decoded to 0 entities,
    /// preventing repeated decoding of unrenderable proxy stubs on every `INSERT`.
    empty_proxy_stubs: HashSet<(usize, usize)>,
    /// Layout-scoped shared negative cache for empty proxy stubs across parallel shards.
    shared_empty_proxy_stubs: Option<SharedEmptyProxyStubs>,
    /// Cumulative `CHR0` character box counter enforcing `MAX_SEARCH_CHAR_BOXES`.
    total_search_char_boxes: usize,
    /// Active nested `XCLIP` (`SPATIAL_FILTER`) clip stack in Model WCS coordinates.
    clip_stack: Vec<ClipVolume>,
    /// Active entity plane `z(wx, wy) = a * wx + b * wy + c` in Model WCS for 3D-aware XCLIP.
    active_z_plane: [f64; 3],
    /// Deferred Paper-Space viewport projection applied AFTER Model-WCS `XCLIP` clipping.
    /// Stores `(proj, [a, b, c])` where `z(wx, wy) = a * wx + b * wy + c`.
    deferred_proj: Option<(ViewportProjection, [f64; 3])>,
    /// Optional relaxed cross-shard abort hint active only during parallel Stage 1 workers.
    abort_hint: Option<Arc<SharedBudgetAbortHint>>,
    /// Per-shard uncharged primitive count pending batched flush to `abort_hint`.
    uncharged_prims: usize,
    /// Per-shard uncharged analytic record count pending batched flush to `abort_hint`.
    uncharged_analytic: usize,
    /// Per-shard uncharged expanded block count pending batched flush to `abort_hint`.
    uncharged_blocks: usize,
    /// Per-shard uncharged `CHR0` box count pending batched flush to `abort_hint`.
    uncharged_chr_boxes: usize,
    /// Block-local spline cache keyed by the block entity's control-point buffer address.
    spline_cache: HashMap<usize, SplineCacheEntry>,
    /// Total cached spline sample points (bounded by `MAX_CACHED_SPLINE_SAMPLE_PTS`).
    spline_cached_pts: usize,
    /// When `false`, skips Stage 1 text search-run / character-box accumulation (`SRH0`/`CHR0`).
    collect_search: bool,
}

impl LayoutCollector {
    fn new(max_primitives: usize, max_blocks: usize, collect_search: bool) -> Self {
        Self {
            lines: Vec::new(),
            wide_centerlines: Vec::new(),
            tris: Vec::new(),
            texts: Vec::new(),
            images: Vec::new(),
            arcs: Vec::new(),
            snap_segs: Vec::new(),
            rings: Vec::new(),
            total_ring_verts: 0,
            search_runs: Vec::new(),
            referenced_rasters: BTreeSet::new(),
            entities: Vec::new(),
            top_level_model_entities: Vec::new(),
            active_top_level_bbox: None,
            next_order: 1,
            expanded_blocks: 0,
            max_primitives,
            max_blocks,
            prim_budget_offset: 0,
            analytic_budget_offset: 0,
            peak_prim_demand: 0,
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.0,
            max_y: 0.0,
            has_extents: false,
            active_cull_aabb: None,
            cumulative_hatch_segments: 0,
            hatch_peak_probe: 0,
            needs_hatch_replay: false,
            empty_proxy_stubs: HashSet::new(),
            shared_empty_proxy_stubs: None,
            total_search_char_boxes: 0,
            clip_stack: Vec::new(),
            active_z_plane: [0.0, 0.0, 0.0],
            deferred_proj: None,
            abort_hint: None,
            uncharged_prims: 0,
            uncharged_analytic: 0,
            uncharged_blocks: 0,
            uncharged_chr_boxes: 0,
            spline_cache: HashMap::new(),
            spline_cached_pts: 0,
            collect_search,
        }
    }

    fn new_shard(
        max_primitives: usize,
        max_blocks: usize,
        collect_search: bool,
        cumulative_hatch_segments: u64,
        abort_hint: Option<Arc<SharedBudgetAbortHint>>,
        shared_empty_proxy_stubs: Option<SharedEmptyProxyStubs>,
    ) -> Self {
        let mut c = Self::new(max_primitives, max_blocks, collect_search);
        c.next_order = 0;
        c.cumulative_hatch_segments = cumulative_hatch_segments;
        c.abort_hint = abort_hint;
        c.shared_empty_proxy_stubs = shared_empty_proxy_stubs;
        c
    }

    #[allow(clippy::too_many_arguments)]
    fn new_replay_shard(
        max_primitives: usize,
        max_blocks: usize,
        collect_search: bool,
        prim_offset: usize,
        analytic_offset: usize,
        expanded_blocks: usize,
        total_search_char_boxes: usize,
        cumulative_hatch_segments: u64,
        shared_empty_proxy_stubs: Option<SharedEmptyProxyStubs>,
    ) -> Self {
        let mut c = Self::new(max_primitives, max_blocks, collect_search);
        c.next_order = 0;
        c.prim_budget_offset = prim_offset;
        c.analytic_budget_offset = analytic_offset;
        c.expanded_blocks = expanded_blocks;
        c.total_search_char_boxes = total_search_char_boxes;
        c.cumulative_hatch_segments = cumulative_hatch_segments;
        c.shared_empty_proxy_stubs = shared_empty_proxy_stubs;
        c
    }

    #[inline]
    fn is_empty_proxy_stub(&mut self, key: (usize, usize)) -> bool {
        if self.empty_proxy_stubs.contains(&key) {
            return true;
        }
        if let Some(shared) = &self.shared_empty_proxy_stubs {
            let hit = shared
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains(&key);
            if hit {
                self.empty_proxy_stubs.insert(key);
                return true;
            }
        }
        false
    }

    #[inline]
    fn mark_empty_proxy_stub(&mut self, key: (usize, usize)) {
        self.empty_proxy_stubs.insert(key);
        if let Some(shared) = &self.shared_empty_proxy_stubs {
            shared
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(key);
        }
    }

    #[inline]
    fn flush_abort_hint_remainders(&mut self) {
        if let Some(hint) = &self.abort_hint {
            if self.uncharged_prims > 0 {
                let d = std::mem::take(&mut self.uncharged_prims);
                hint.charge_prims(d);
            }
            if self.uncharged_analytic > 0 {
                let d = std::mem::take(&mut self.uncharged_analytic);
                hint.charge_analytic(d);
            }
            if self.uncharged_blocks > 0 {
                let d = std::mem::take(&mut self.uncharged_blocks);
                hint.charge_blocks(d);
            }
            if self.uncharged_chr_boxes > 0 {
                let d = std::mem::take(&mut self.uncharged_chr_boxes);
                hint.charge_chr_boxes(d);
            }
        }
    }

    #[inline]
    fn project_deferred(&self, p: [f64; 2]) -> [f64; 2] {
        if let Some((proj, zp)) = self.deferred_proj {
            let z = zp[0] * p[0] + zp[1] * p[1] + zp[2];
            proj.wcs_to_layout([p[0], p[1], z])
        } else {
            p
        }
    }

    #[inline]
    fn culled_by_viewport(&self, min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> bool {
        if let Some([cx0, cy0, cx1, cy1]) = self.active_cull_aabb {
            max_x < cx0 || min_x > cx1 || max_y < cy0 || min_y > cy1
        } else {
            false
        }
    }

    fn total_prims(&self) -> usize {
        self.lines.len() + self.tris.len() + self.texts.len() + self.images.len()
    }

    #[inline]
    fn remaining_prim_budget(&self) -> usize {
        self.max_primitives
            .saturating_sub(self.prim_budget_offset.saturating_add(self.total_prims()))
    }

    #[inline]
    fn record_prim_demand(&mut self, extra_demand: usize) {
        let demand = self.total_prims().saturating_add(extra_demand);
        if demand > self.peak_prim_demand {
            self.peak_prim_demand = demand;
        }
    }

    fn check_prim_budget(&mut self, extra: usize) -> Result<(), VectorizeError> {
        if self
            .prim_budget_offset
            .saturating_add(self.total_prims())
            .saturating_add(extra)
            > self.max_primitives
        {
            return Err(VectorizeError::BudgetExceeded(format!(
                "layout primitive count exceeded safety cap ({})",
                self.max_primitives
            )));
        }
        if let Some(hint) = &self.abort_hint {
            if hint.is_aborted() {
                return Err(VectorizeError::BudgetExceeded(
                    "parallel shard aborted by shared budget hint".to_string(),
                ));
            }
            self.uncharged_prims = self.uncharged_prims.saturating_add(extra);
            if self.uncharged_prims >= ABORT_HINT_PRIM_BATCH {
                let d = std::mem::take(&mut self.uncharged_prims);
                if hint.charge_prims(d) {
                    return Err(VectorizeError::BudgetExceeded(
                        "parallel shard aborted by shared budget hint".to_string(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn total_analytic_records(&self) -> usize {
        self.arcs.len() + self.snap_segs.len() + self.rings.len() + self.total_ring_verts
    }

    fn check_analytic_budget(&mut self, extra: usize) -> Result<(), VectorizeError> {
        if self
            .analytic_budget_offset
            .saturating_add(self.total_analytic_records())
            .saturating_add(extra)
            > self.max_primitives
        {
            return Err(VectorizeError::BudgetExceeded(format!(
                "layout analytic geometry record count exceeded safety cap ({})",
                self.max_primitives
            )));
        }
        if let Some(hint) = &self.abort_hint {
            if hint.is_aborted() {
                return Err(VectorizeError::BudgetExceeded(
                    "parallel shard aborted by shared budget hint".to_string(),
                ));
            }
            self.uncharged_analytic = self.uncharged_analytic.saturating_add(extra);
            if self.uncharged_analytic >= ABORT_HINT_PRIM_BATCH {
                let d = std::mem::take(&mut self.uncharged_analytic);
                if hint.charge_analytic(d) {
                    return Err(VectorizeError::BudgetExceeded(
                        "parallel shard aborted by shared budget hint".to_string(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn reserve_search_char_boxes(&mut self, extra: usize) -> Result<(), VectorizeError> {
        let next_chr = self.total_search_char_boxes.saturating_add(extra);
        if next_chr > MAX_SEARCH_CHAR_BOXES {
            return Err(VectorizeError::BudgetExceeded(format!(
                "layout search CHR0 char box count exceeded safety cap ({MAX_SEARCH_CHAR_BOXES})"
            )));
        }
        if let Some(hint) = &self.abort_hint {
            if hint.is_aborted() {
                return Err(VectorizeError::BudgetExceeded(
                    "parallel shard aborted by shared budget hint".to_string(),
                ));
            }
            self.uncharged_chr_boxes = self.uncharged_chr_boxes.saturating_add(extra);
            if self.uncharged_chr_boxes >= ABORT_HINT_PRIM_BATCH {
                let d = std::mem::take(&mut self.uncharged_chr_boxes);
                if hint.charge_chr_boxes(d) {
                    return Err(VectorizeError::BudgetExceeded(
                        "parallel shard aborted by shared budget hint".to_string(),
                    ));
                }
            }
        }
        self.total_search_char_boxes = next_chr;
        Ok(())
    }

    fn push_arc(&mut self, mut prim: RawArcPrim) -> Result<bool, VectorizeError> {
        if !is_sane_wcs_pt(prim.center_out)
            || !prim.radius_out.is_finite()
            || prim.radius_out <= 1.0e-9
            || prim.radius_out > MAX_SANE_WCS_COORD
        {
            return Ok(false);
        }
        let is_full = (prim.flags & ARC_FLAG_FULL_CIRCLE) != 0;
        let mut bbox = swept_arc_bbox_f64(
            prim.center_out,
            prim.radius_out,
            prim.start_angle_rad,
            prim.sweep_angle_rad,
            is_full,
        );
        if !self.clip_stack.is_empty() {
            // Retain exact analytic ARC0 only when the entire arc is strictly inside all active
            // XCLIP volumes; partially-clipped arcs return `false` so callers fall back to clipped SEG0.
            if !is_wcs_aabb_strictly_inside_clip_on_plane(
                bbox,
                self.active_z_plane,
                &self.clip_stack,
            ) {
                return Ok(false);
            }
            if self.deferred_proj.is_some() {
                let Some(proj_arc) = extract_conformal_arc(
                    prim.center_out,
                    [1.0, 0.0],
                    [0.0, 1.0],
                    prim.radius_out,
                    prim.start_angle_rad,
                    prim.sweep_angle_rad,
                    is_full,
                    &|p| self.project_deferred(p),
                ) else {
                    return Ok(false);
                };
                prim.center_out = proj_arc.center_out;
                prim.radius_out = proj_arc.radius_out;
                prim.start_angle_rad = proj_arc.start_angle_rad;
                prim.sweep_angle_rad = proj_arc.sweep_angle_rad;
                if !is_sane_wcs_pt(prim.center_out)
                    || !prim.radius_out.is_finite()
                    || prim.radius_out <= 1.0e-9
                    || prim.radius_out > MAX_SANE_WCS_COORD
                {
                    return Ok(false);
                }
                bbox = swept_arc_bbox_f64(
                    prim.center_out,
                    prim.radius_out,
                    prim.start_angle_rad,
                    prim.sweep_angle_rad,
                    is_full,
                );
            }
        }
        let [ax0, ay0, ax1, ay1] = bbox;
        if self.culled_by_viewport(ax0, ay0, ax1, ay1) {
            return Ok(true);
        }
        self.check_analytic_budget(1)?;
        if let Some(ent) = self.entities.get_mut(prim.entity_idx as usize) {
            ent.include_pt([ax0, ay0]);
            ent.include_pt([ax1, ay1]);
        }
        self.arcs.push(prim);
        Ok(true)
    }

    fn push_snap_seg(&mut self, prim: RawSnapSegPrim) -> Result<(), VectorizeError> {
        if !is_sane_wcs_pt(prim.p0) || !is_sane_wcs_pt(prim.p1) {
            return Ok(());
        }
        if !self.clip_stack.is_empty() {
            let clipped =
                clip_segment_wcs_on_plane(prim.p0, prim.p1, self.active_z_plane, &self.clip_stack);
            for (p0, p1) in clipped {
                let q0 = self.project_deferred(p0);
                let q1 = self.project_deferred(p1);
                self.push_snap_seg_unclipped(RawSnapSegPrim {
                    p0: q0,
                    p1: q1,
                    ..prim
                })?;
            }
            return Ok(());
        }
        let q0 = self.project_deferred(prim.p0);
        let q1 = self.project_deferred(prim.p1);
        self.push_snap_seg_unclipped(RawSnapSegPrim {
            p0: q0,
            p1: q1,
            ..prim
        })
    }

    fn push_snap_seg_unclipped(&mut self, prim: RawSnapSegPrim) -> Result<(), VectorizeError> {
        if !is_sane_wcs_pt(prim.p0) || !is_sane_wcs_pt(prim.p1) {
            return Ok(());
        }
        if self.culled_by_viewport(
            prim.p0[0].min(prim.p1[0]),
            prim.p0[1].min(prim.p1[1]),
            prim.p0[0].max(prim.p1[0]),
            prim.p0[1].max(prim.p1[1]),
        ) {
            return Ok(());
        }
        self.check_analytic_budget(1)?;
        if let Some(ent) = self.entities.get_mut(prim.entity_idx as usize) {
            ent.include_pt(prim.p0);
            ent.include_pt(prim.p1);
        }
        self.snap_segs.push(prim);
        Ok(())
    }

    fn push_ring_unclipped(&mut self, prim: RawRingPrim) -> Result<(), VectorizeError> {
        if prim.loops.is_empty()
            || !prim.area_f64.is_finite()
            || prim.area_f64 < 0.0
            || !prim.perimeter_f64.is_finite()
            || prim.perimeter_f64 < 0.0
            || !is_sane_wcs_pt([prim.bbox_out[0], prim.bbox_out[1]])
            || !is_sane_wcs_pt([prim.bbox_out[2], prim.bbox_out[3]])
            || !is_sane_wcs_pt(prim.centroid_out)
        {
            return Ok(());
        }
        if self.culled_by_viewport(
            prim.bbox_out[0],
            prim.bbox_out[1],
            prim.bbox_out[2],
            prim.bbox_out[3],
        ) {
            return Ok(());
        }
        let vert_count: usize = prim.loops.iter().map(Vec::len).sum();
        self.check_analytic_budget(1 + vert_count)?;
        self.total_ring_verts = self.total_ring_verts.saturating_add(vert_count);
        if let Some(ent) = self.entities.get_mut(prim.entity_idx as usize) {
            ent.include_pt([prim.bbox_out[0], prim.bbox_out[1]]);
            ent.include_pt([prim.bbox_out[2], prim.bbox_out[3]]);
        }
        self.rings.push(prim);
        Ok(())
    }

    fn push_ring(&mut self, mut prim: RawRingPrim) -> Result<(), VectorizeError> {
        if prim.loops.is_empty()
            || !prim.area_f64.is_finite()
            || prim.area_f64 < 0.0
            || !prim.perimeter_f64.is_finite()
            || prim.perimeter_f64 < 0.0
            || !is_sane_wcs_pt([prim.bbox_out[0], prim.bbox_out[1]])
            || !is_sane_wcs_pt([prim.bbox_out[2], prim.bbox_out[3]])
            || !is_sane_wcs_pt(prim.centroid_out)
        {
            return Ok(());
        }
        if !self.clip_stack.is_empty() {
            let strictly_inside_by_aabb = is_wcs_aabb_strictly_inside_clip_on_plane(
                prim.bbox_out,
                self.active_z_plane,
                &self.clip_stack,
            );
            // When an inverted clip hole overlaps the ring's AABB (e.g. inside a concave notch or
            // between disjoint hatch islands) without touching ANY contour loop, every loop is
            // strictly disjoint from every inverted hole and the ring remains completely unchanged.
            let mut remaining_pair_ops = MAX_DISJOINT_PAIR_OPS;
            let unchanged_by_disjoint_inverted_clips = !strictly_inside_by_aabb
                && self.clip_stack.iter().all(ClipVolume::is_inverted)
                && self.clip_stack.iter().all(|vol| {
                    let hole_wcs = vol.boundary_wcs_on_plane(self.active_z_plane);
                    all_loops_strictly_disjoint(&prim.loops, &hole_wcs, &mut remaining_pair_ops)
                });
            if strictly_inside_by_aabb || unchanged_by_disjoint_inverted_clips {
                if self.deferred_proj.is_some() {
                    let o = self.project_deferred([0.0, 0.0]);
                    let ux = self.project_deferred([1.0, 0.0]);
                    let vy = self.project_deferred([0.0, 1.0]);
                    let du = [ux[0] - o[0], ux[1] - o[1]];
                    let dv = [vy[0] - o[0], vy[1] - o[1]];
                    let jac_det = (du[0] * dv[1] - du[1] * dv[0]).abs();
                    if !jac_det.is_finite() || jac_det <= 1.0e-18 {
                        return Ok(());
                    }
                    let lu = du[0].hypot(du[1]);
                    let lv = dv[0].hypot(dv[1]);
                    let dot_uv = du[0] * dv[0] + du[1] * dv[1];
                    let is_similarity = (lu - lv).abs() <= 1.0e-6 * lu.max(lv).max(1.0)
                        && dot_uv.abs() <= 1.0e-6 * lu * lv;
                    let mut proj_loops = Vec::with_capacity(prim.loops.len());
                    let mut min_x = f64::INFINITY;
                    let mut min_y = f64::INFINITY;
                    let mut max_x = f64::NEG_INFINITY;
                    let mut max_y = f64::NEG_INFINITY;
                    let mut perim = 0.0_f64;
                    for lp in &prim.loops {
                        let mapped: Vec<[f64; 2]> =
                            lp.iter().map(|&p| self.project_deferred(p)).collect();
                        if mapped.len() < 3 || !mapped.iter().all(|&p| is_sane_wcs_pt(p)) {
                            continue;
                        }
                        for i in 0..mapped.len() {
                            let a = mapped[i];
                            let b = mapped[(i + 1) % mapped.len()];
                            min_x = min_x.min(a[0]);
                            min_y = min_y.min(a[1]);
                            max_x = max_x.max(a[0]);
                            max_y = max_y.max(a[1]);
                            perim += (b[0] - a[0]).hypot(b[1] - a[1]);
                        }
                        proj_loops.push(mapped);
                    }
                    if proj_loops.is_empty() || !min_x.is_finite() {
                        return Ok(());
                    }
                    prim.loops = proj_loops;
                    prim.bbox_out = [min_x, min_y, max_x, max_y];
                    prim.area_f64 *= jac_det;
                    prim.perimeter_f64 = if is_similarity {
                        prim.perimeter_f64 * 0.5 * (lu + lv)
                    } else {
                        perim
                    };
                    prim.centroid_out = self.project_deferred(prim.centroid_out);
                }
                return self.push_ring_unclipped(prim);
            }
            // Partially clipped single-loop ring:
            // - For inverted clips: NEVER emit earcut triangle shards as separate RNG0 rooms.
            //   When a single convex inverted hole lies strictly inside the outer ring, emit ONE
            //   multi-loop holed `RawRingPrim`; otherwise suppress `RNG0`.
            // - For non-inverted clips: clip cleanly without earcutting holes into shards.
            if prim.loops.len() == 1 {
                if self.clip_stack.iter().any(ClipVolume::is_inverted) {
                    if self.clip_stack.len() == 1
                        && self.clip_stack[0].is_inverted()
                        && self.clip_stack[0].is_convex()
                    {
                        let hole_wcs =
                            self.clip_stack[0].boundary_wcs_on_plane(self.active_z_plane);
                        let contain_ops = prim.loops[0].len().saturating_mul(hole_wcs.len());
                        if contain_ops <= remaining_pair_ops
                            && polygon_strictly_contains_polygon(&prim.loops[0], &hole_wcs)
                        {
                            let outer_mapped: Vec<[f64; 2]> = prim.loops[0]
                                .iter()
                                .map(|&p| self.project_deferred(p))
                                .collect();
                            let hole_mapped: Vec<[f64; 2]> = hole_wcs
                                .into_iter()
                                .map(|p| self.project_deferred(p))
                                .collect();
                            let outer_loop = clean_closed_loop(&outer_mapped);
                            let hole_loop = clean_closed_loop(&hole_mapped);
                            if outer_loop.len() >= 3 && hole_loop.len() >= 3 {
                                // Preserve analytic outer metrics (exact pi*r^2 / 2*pi*r for
                                // circles/arcs in Model Space and similarity viewports) instead
                                // of degrading to inscribed-polygon loop_metrics.
                                let (_, tess_p_o, _, tess_bbox_o) =
                                    crate::analytic::loop_metrics(&outer_loop);
                                let (a_o, p_o, c_o, bbox_o) = if self.deferred_proj.is_some() {
                                    let o = self.project_deferred([0.0, 0.0]);
                                    let ux = self.project_deferred([1.0, 0.0]);
                                    let vy = self.project_deferred([0.0, 1.0]);
                                    let du = [ux[0] - o[0], ux[1] - o[1]];
                                    let dv = [vy[0] - o[0], vy[1] - o[1]];
                                    let jac_det = (du[0] * dv[1] - du[1] * dv[0]).abs();
                                    if !jac_det.is_finite() || jac_det <= 1.0e-18 {
                                        return Ok(());
                                    }
                                    let lu = du[0].hypot(du[1]);
                                    let lv = dv[0].hypot(dv[1]);
                                    let dot_uv = du[0] * dv[0] + du[1] * dv[1];
                                    let is_similarity = (lu - lv).abs()
                                        <= 1.0e-6 * lu.max(lv).max(1.0)
                                        && dot_uv.abs() <= 1.0e-6 * lu * lv;
                                    let p_outer = if is_similarity {
                                        prim.perimeter_f64 * 0.5 * (lu + lv)
                                    } else {
                                        tess_p_o
                                    };
                                    (
                                        prim.area_f64 * jac_det,
                                        p_outer,
                                        self.project_deferred(prim.centroid_out),
                                        tess_bbox_o,
                                    )
                                } else {
                                    (
                                        prim.area_f64,
                                        prim.perimeter_f64,
                                        prim.centroid_out,
                                        prim.bbox_out,
                                    )
                                };
                                let (signed_a_h, p_h, c_h, _) =
                                    crate::analytic::loop_metrics(&hole_loop);
                                let a_h = signed_a_h.abs();
                                let net_area = a_o - a_h;
                                if net_area > 1.0e-12
                                    && c_o[0].is_finite()
                                    && c_o[1].is_finite()
                                    && c_h[0].is_finite()
                                    && c_h[1].is_finite()
                                {
                                    let centroid = [
                                        (a_o * c_o[0] - a_h * c_h[0]) / net_area,
                                        (a_o * c_o[1] - a_h * c_h[1]) / net_area,
                                    ];
                                    self.push_ring_unclipped(RawRingPrim {
                                        bbox_out: bbox_o,
                                        area_f64: net_area,
                                        perimeter_f64: p_o + p_h,
                                        centroid_out: centroid,
                                        loops: vec![outer_loop, hole_loop],
                                        entity_idx: prim.entity_idx,
                                        layer_id: prim.layer_id,
                                        viewport_id: prim.viewport_id,
                                        flags: prim.flags | RING_FLAG_HAS_HOLES,
                                    })?;
                                }
                            }
                        }
                    }
                    return Ok(());
                }

                let pieces = clip_simple_rings_no_earcut_on_plane(
                    &prim.loops[0],
                    self.active_z_plane,
                    &self.clip_stack,
                );
                for piece_wcs in pieces {
                    let mapped: Vec<[f64; 2]> = piece_wcs
                        .into_iter()
                        .map(|p| self.project_deferred(p))
                        .collect();
                    let ring_loop = clean_closed_loop(&mapped);
                    if ring_loop.len() < 3 {
                        continue;
                    }
                    let (signed_area, perimeter_f64, centroid_out, bbox_out) =
                        crate::analytic::loop_metrics(&ring_loop);
                    let area_f64 = signed_area.abs();
                    if area_f64 > 1.0e-12 {
                        self.push_ring_unclipped(RawRingPrim {
                            bbox_out,
                            area_f64,
                            perimeter_f64,
                            centroid_out,
                            loops: vec![ring_loop],
                            entity_idx: prim.entity_idx,
                            layer_id: prim.layer_id,
                            viewport_id: prim.viewport_id,
                            flags: prim.flags & !RING_FLAG_HAS_HOLES,
                        })?;
                    }
                }
            }
            return Ok(());
        }
        self.push_ring_unclipped(prim)
    }

    fn record_block_instance(&mut self) -> Result<(), VectorizeError> {
        self.expanded_blocks = self.expanded_blocks.saturating_add(1);
        if self.expanded_blocks > self.max_blocks {
            return Err(VectorizeError::BudgetExceeded(format!(
                "block expansion instance count exceeded safety cap ({})",
                self.max_blocks
            )));
        }
        if let Some(hint) = &self.abort_hint {
            if hint.is_aborted() {
                return Err(VectorizeError::BudgetExceeded(
                    "parallel shard aborted by shared budget hint".to_string(),
                ));
            }
            self.uncharged_blocks = self.uncharged_blocks.saturating_add(1);
            if self.uncharged_blocks >= ABORT_HINT_BLOCK_BATCH {
                let d = std::mem::take(&mut self.uncharged_blocks);
                if hint.charge_blocks(d) {
                    return Err(VectorizeError::BudgetExceeded(
                        "parallel shard aborted by shared budget hint".to_string(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn alloc_order(&mut self) -> u64 {
        let cur = self.next_order;
        self.next_order = self.next_order.saturating_add(1);
        cur
    }

    fn include_layout_pt(&mut self, p: [f64; 2]) {
        if !is_sane_wcs_pt(p) {
            return;
        }
        if !self.has_extents {
            self.min_x = p[0];
            self.max_x = p[0];
            self.min_y = p[1];
            self.max_y = p[1];
            self.has_extents = true;
        } else {
            self.min_x = min_f64_signed(self.min_x, p[0]);
            self.max_x = max_f64_signed(self.max_x, p[0]);
            self.min_y = min_f64_signed(self.min_y, p[1]);
            self.max_y = max_f64_signed(self.max_y, p[1]);
        }
        match &mut self.active_top_level_bbox {
            Some(b) => {
                b[0] = min_f64_signed(b[0], p[0]);
                b[1] = min_f64_signed(b[1], p[1]);
                b[2] = max_f64_signed(b[2], p[0]);
                b[3] = max_f64_signed(b[3], p[1]);
            }
            None => {
                self.active_top_level_bbox = Some([p[0], p[1], p[0], p[1]]);
            }
        }
    }

    fn begin_entity(
        &mut self,
        handle: u64,
        layer_id: u16,
        entity_kind: u8,
        viewport_id: u8,
    ) -> u32 {
        let idx = self.entities.len() as u32;
        // FNV-1a 32-bit seed combined deterministically with entity kind & layer (NOT traversal idx!).
        let mut h: u32 = 2_166_136_261;
        for b in [
            entity_kind,
            viewport_id,
            (layer_id & 0xFF) as u8,
            (layer_id >> 8) as u8,
        ] {
            h ^= u32::from(b);
            h = h.wrapping_mul(16_777_619);
        }
        self.entities.push(RawEntityMeta {
            handle,
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.0,
            max_y: 0.0,
            has_bounds: false,
            geom_hash32: h,
            layer_id,
            entity_kind,
            viewport_id,
            max_text_height: 0.0,
        });
        idx
    }

    fn prune_empty_entity(&mut self, expected_idx: usize) {
        if self.entities.len() == expected_idx + 1 && !self.entities[expected_idx].has_bounds {
            self.entities.pop();
            let pruned = expected_idx as u32;
            for run in self.search_runs.iter_mut().rev() {
                if run.entity_idx == pruned {
                    run.entity_idx = u32::MAX;
                } else {
                    break;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_wide_ribbon_centerline(
        &mut self,
        p0: [f64; 2],
        p1: [f64; 2],
        edge_left: [f64; 2],
        edge_right: [f64; 2],
        style: ResolvedStyle,
        viewport_id: u8,
        raw_order: u64,
        entity_idx: u32,
    ) {
        // Only opaque ribbons need a hairline backup; translucent ribbons would double-blend.
        if style.rgba[3] < 255 || self.wide_centerlines.len() >= self.max_primitives {
            return;
        }
        if !is_sane_wcs_pt(p0)
            || !is_sane_wcs_pt(p1)
            || !is_sane_wcs_pt(edge_left)
            || !is_sane_wcs_pt(edge_right)
        {
            return;
        }
        let el = self.project_deferred(edge_left);
        let er = self.project_deferred(edge_right);
        let eff_width = (el[0] - er[0]).hypot(el[1] - er[1]);
        if !eff_width.is_finite() || eff_width <= 1.0e-9 {
            return;
        }
        // Carry `LINE_FLAG_LINETYPE_DASH` so `xcad-core::snap` (`LIN0_SKIP_MASK`) skips this
        // visual hairline backup and relies exclusively on the logical `SEG0` / `ARC0` emitted
        // by the wide polyline (zero double-counting in snap/length measurement).
        let flags = LINE_FLAG_LINETYPE_DASH | style.line_color_flag();
        let template = RawLinePrim {
            p0,
            p1,
            rgba: style.rgba,
            layer_id: style.layer_id,
            viewport_id,
            lwt_01mm: 0,
            raw_order,
            flags,
            entity_idx,
        };
        if !self.clip_stack.is_empty() {
            let clipped = clip_segment_wcs_on_plane(p0, p1, self.active_z_plane, &self.clip_stack);
            for (cp0, cp1) in clipped {
                let q0 = self.project_deferred(cp0);
                let q1 = self.project_deferred(cp1);
                self.push_wide_ribbon_centerline_unclipped(
                    RawLinePrim {
                        p0: q0,
                        p1: q1,
                        ..template
                    },
                    eff_width,
                );
            }
        } else {
            let q0 = self.project_deferred(p0);
            let q1 = self.project_deferred(p1);
            self.push_wide_ribbon_centerline_unclipped(
                RawLinePrim {
                    p0: q0,
                    p1: q1,
                    ..template
                },
                eff_width,
            );
        }
    }

    fn push_wide_ribbon_centerline_unclipped(&mut self, line: RawLinePrim, eff_width: f64) {
        if self.wide_centerlines.len() >= self.max_primitives
            || !is_sane_wcs_pt(line.p0)
            || !is_sane_wcs_pt(line.p1)
        {
            return;
        }
        if self.culled_by_viewport(
            line.p0[0].min(line.p1[0]),
            line.p0[1].min(line.p1[1]),
            line.p0[0].max(line.p1[0]),
            line.p0[1].max(line.p1[1]),
        ) {
            return;
        }
        self.wide_centerlines
            .push(RawWideCenterline { line, eff_width });
    }

    fn push_line(&mut self, prim: RawLinePrim) -> Result<(), VectorizeError> {
        if !is_sane_wcs_pt(prim.p0) || !is_sane_wcs_pt(prim.p1) {
            return Ok(());
        }
        if !self.clip_stack.is_empty() {
            let clipped =
                clip_segment_wcs_on_plane(prim.p0, prim.p1, self.active_z_plane, &self.clip_stack);
            for (p0, p1) in clipped {
                let q0 = self.project_deferred(p0);
                let q1 = self.project_deferred(p1);
                self.push_line_unclipped(RawLinePrim {
                    p0: q0,
                    p1: q1,
                    ..prim
                })?;
            }
            return Ok(());
        }
        let q0 = self.project_deferred(prim.p0);
        let q1 = self.project_deferred(prim.p1);
        self.push_line_unclipped(RawLinePrim {
            p0: q0,
            p1: q1,
            ..prim
        })
    }

    fn push_line_unclipped(&mut self, prim: RawLinePrim) -> Result<(), VectorizeError> {
        if !is_sane_wcs_pt(prim.p0) || !is_sane_wcs_pt(prim.p1) {
            return Ok(());
        }
        if self.culled_by_viewport(
            prim.p0[0].min(prim.p1[0]),
            prim.p0[1].min(prim.p1[1]),
            prim.p0[0].max(prim.p1[0]),
            prim.p0[1].max(prim.p1[1]),
        ) {
            return Ok(());
        }
        self.check_prim_budget(1)?;
        // Off-viewport baked model points (`viewport_id > 0`) must NOT expand paper layout extents.
        if prim.viewport_id == 0 {
            self.include_layout_pt(prim.p0);
            self.include_layout_pt(prim.p1);
        }
        if let Some(ent) = self.entities.get_mut(prim.entity_idx as usize) {
            ent.include_pt(prim.p0);
            ent.include_pt(prim.p1);
            // Tessellated curves (3=Circle, 4=Arc, 5=Ellipse, 6=Spline) hash their analytic
            // definition up-front so chord-count changes never perturb `geom_hash32`.
            if !matches!(ent.entity_kind, 3..=6) {
                ent.mix_f64(prim.p0[0]);
                ent.mix_f64(prim.p0[1]);
                ent.mix_f64(prim.p1[0]);
                ent.mix_f64(prim.p1[1]);
            }
        }
        self.lines.push(prim);
        Ok(())
    }

    fn push_tri(&mut self, prim: RawTriPrim) -> Result<(), VectorizeError> {
        if !is_sane_wcs_pt(prim.v0) || !is_sane_wcs_pt(prim.v1) || !is_sane_wcs_pt(prim.v2) {
            return Ok(());
        }
        if !self.clip_stack.is_empty() {
            let clipped = clip_triangle_wcs_on_plane(
                [prim.v0, prim.v1, prim.v2],
                self.active_z_plane,
                &self.clip_stack,
            );
            for [v0, v1, v2] in clipped {
                let q0 = self.project_deferred(v0);
                let q1 = self.project_deferred(v1);
                let q2 = self.project_deferred(v2);
                self.push_tri_unclipped(RawTriPrim {
                    v0: q0,
                    v1: q1,
                    v2: q2,
                    ..prim
                })?;
            }
            return Ok(());
        }
        let q0 = self.project_deferred(prim.v0);
        let q1 = self.project_deferred(prim.v1);
        let q2 = self.project_deferred(prim.v2);
        self.push_tri_unclipped(RawTriPrim {
            v0: q0,
            v1: q1,
            v2: q2,
            ..prim
        })
    }

    fn push_tri_unclipped(&mut self, prim: RawTriPrim) -> Result<(), VectorizeError> {
        if !is_sane_wcs_pt(prim.v0) || !is_sane_wcs_pt(prim.v1) || !is_sane_wcs_pt(prim.v2) {
            return Ok(());
        }
        if self.culled_by_viewport(
            prim.v0[0].min(prim.v1[0]).min(prim.v2[0]),
            prim.v0[1].min(prim.v1[1]).min(prim.v2[1]),
            prim.v0[0].max(prim.v1[0]).max(prim.v2[0]),
            prim.v0[1].max(prim.v1[1]).max(prim.v2[1]),
        ) {
            return Ok(());
        }
        self.check_prim_budget(1)?;
        if prim.viewport_id == 0 {
            self.include_layout_pt(prim.v0);
            self.include_layout_pt(prim.v1);
            self.include_layout_pt(prim.v2);
        }
        if let Some(ent) = self.entities.get_mut(prim.entity_idx as usize) {
            ent.include_pt(prim.v0);
            ent.include_pt(prim.v1);
            ent.include_pt(prim.v2);
            ent.mix_f64(prim.v0[0]);
            ent.mix_f64(prim.v0[1]);
            ent.mix_f64(prim.v1[0]);
            ent.mix_f64(prim.v1[1]);
            ent.mix_f64(prim.v2[0]);
            ent.mix_f64(prim.v2[1]);
        }
        self.tris.push(prim);
        Ok(())
    }

    fn push_text(&mut self, mut prim: RawTextPrim) -> Result<(), VectorizeError> {
        if !is_sane_wcs_pt(prim.anchor)
            || !is_sane_wcs_pt(prim.basis_u)
            || !is_sane_wcs_pt(prim.basis_v)
            || !prim.advance_units.is_finite()
        {
            return Ok(());
        }
        // Compute accurate bounding box from all 4 transformed corners of the text run, and use
        // conservative descender/ascender padding (`-0.5..+1.25 * v_vec`) for viewport culling.
        let adv = prim.advance_units.max(0.1);
        let u_vec = [prim.basis_u[0] * adv, prim.basis_u[1] * adv];
        let v_vec = prim.basis_v;
        let corners = [
            prim.anchor,
            [prim.anchor[0] + u_vec[0], prim.anchor[1] + u_vec[1]],
            [prim.anchor[0] + v_vec[0], prim.anchor[1] + v_vec[1]],
            [
                prim.anchor[0] + u_vec[0] + v_vec[0],
                prim.anchor[1] + u_vec[1] + v_vec[1],
            ],
        ];
        if !corners.iter().all(|&c| is_sane_wcs_pt(c)) {
            return Ok(());
        }
        let clipped_bounds = if !self.clip_stack.is_empty() {
            let Some(b) =
                clip_text_quad_bounds_wcs_on_plane(corners, self.active_z_plane, &self.clip_stack)
            else {
                return Ok(());
            };
            Some(b)
        } else {
            None
        };

        // Project anchor/basis into Paper Space if deferred viewport projection is active.
        if self.deferred_proj.is_some() {
            let a_out = self.project_deferred(prim.anchor);
            let u_out = self.project_deferred([
                prim.anchor[0] + prim.basis_u[0],
                prim.anchor[1] + prim.basis_u[1],
            ]);
            let v_out = self.project_deferred([
                prim.anchor[0] + prim.basis_v[0],
                prim.anchor[1] + prim.basis_v[1],
            ]);
            prim.anchor = a_out;
            prim.basis_u = [u_out[0] - a_out[0], u_out[1] - a_out[1]];
            prim.basis_v = [v_out[0] - a_out[0], v_out[1] - a_out[1]];
            if !is_sane_wcs_pt(prim.anchor)
                || !is_sane_wcs_pt(prim.basis_u)
                || !is_sane_wcs_pt(prim.basis_v)
            {
                return Ok(());
            }
        }

        let bound_pts: [[f64; 2]; 4] = if let Some([bx0, by0, bx1, by1]) = clipped_bounds {
            [
                self.project_deferred([bx0, by0]),
                self.project_deferred([bx1, by0]),
                self.project_deferred([bx0, by1]),
                self.project_deferred([bx1, by1]),
            ]
        } else {
            let u_out = [prim.basis_u[0] * adv, prim.basis_u[1] * adv];
            let v_out = prim.basis_v;
            [
                prim.anchor,
                [prim.anchor[0] + u_out[0], prim.anchor[1] + u_out[1]],
                [prim.anchor[0] + v_out[0], prim.anchor[1] + v_out[1]],
                [
                    prim.anchor[0] + u_out[0] + v_out[0],
                    prim.anchor[1] + u_out[1] + v_out[1],
                ],
            ]
        };
        if !bound_pts.iter().all(|&c| is_sane_wcs_pt(c)) {
            return Ok(());
        }

        let u_out = [prim.basis_u[0] * adv, prim.basis_u[1] * adv];
        let v_out = prim.basis_v;
        let cull_corners = [
            [
                prim.anchor[0] - 0.5 * v_out[0],
                prim.anchor[1] - 0.5 * v_out[1],
            ],
            [
                prim.anchor[0] + u_out[0] - 0.5 * v_out[0],
                prim.anchor[1] + u_out[1] - 0.5 * v_out[1],
            ],
            [
                prim.anchor[0] + 1.25 * v_out[0],
                prim.anchor[1] + 1.25 * v_out[1],
            ],
            [
                prim.anchor[0] + u_out[0] + 1.25 * v_out[0],
                prim.anchor[1] + u_out[1] + 1.25 * v_out[1],
            ],
        ];
        if self.culled_by_viewport(
            cull_corners[0][0]
                .min(cull_corners[1][0])
                .min(cull_corners[2][0])
                .min(cull_corners[3][0]),
            cull_corners[0][1]
                .min(cull_corners[1][1])
                .min(cull_corners[2][1])
                .min(cull_corners[3][1]),
            cull_corners[0][0]
                .max(cull_corners[1][0])
                .max(cull_corners[2][0])
                .max(cull_corners[3][0]),
            cull_corners[0][1]
                .max(cull_corners[1][1])
                .max(cull_corners[2][1])
                .max(cull_corners[3][1]),
        ) {
            return Ok(());
        }
        self.check_prim_budget(1)?;
        if prim.viewport_id == 0 {
            for c in bound_pts {
                self.include_layout_pt(c);
            }
        }
        if let Some(ent) = self.entities.get_mut(prim.entity_idx as usize) {
            for c in bound_pts {
                ent.include_pt(c);
            }
            ent.mix_f64(prim.anchor[0]);
            ent.mix_f64(prim.anchor[1]);
            ent.mix_bytes(prim.text.as_bytes());
        }
        self.texts.push(prim);
        Ok(())
    }

    fn push_image(&mut self, prim: RawImagePrim) -> Result<(), VectorizeError> {
        if !is_sane_wcs_pt(prim.origin)
            || !is_sane_wcs_pt(prim.u_extent)
            || !is_sane_wcs_pt(prim.v_extent)
        {
            return Ok(());
        }
        if prim.clip_polygon.len() >= 3 && !prim.clip_polygon.iter().all(|&pt| is_sane_wcs_pt(pt)) {
            return Ok(());
        }
        let corners = [
            prim.origin,
            [
                prim.origin[0] + prim.u_extent[0],
                prim.origin[1] + prim.u_extent[1],
            ],
            [
                prim.origin[0] + prim.v_extent[0],
                prim.origin[1] + prim.v_extent[1],
            ],
            [
                prim.origin[0] + prim.u_extent[0] + prim.v_extent[0],
                prim.origin[1] + prim.u_extent[1] + prim.v_extent[1],
            ],
        ];
        if !corners.iter().all(|&c| is_sane_wcs_pt(c)) {
            return Ok(());
        }

        if !self.clip_stack.is_empty() {
            // Intersect/subtract the image boundary (and any entity-level clip polygon) against the
            // active XCLIP stack so raster images clip cleanly without leaking unclipped bounds.
            let img_rect = [corners[0], corners[1], corners[3], corners[2]];
            let base_polys: Vec<Vec<[f64; 2]>> = if prim.clip_polygon.len() >= 3 {
                if (prim.flags & IMG_FLAG_CLIP_INVERTED) != 0 {
                    subtract_polygon_2d(&img_rect, &prim.clip_polygon)
                } else {
                    intersect_polygon_2d(&img_rect, &prim.clip_polygon)
                }
            } else {
                vec![img_rect.to_vec()]
            };

            let mut clipped_rings: Vec<Vec<[f64; 2]>> = Vec::new();
            for poly in &base_polys {
                clipped_rings.extend(clip_polygon_wcs_on_plane(
                    poly,
                    self.active_z_plane,
                    &self.clip_stack,
                ));
            }
            if clipped_rings.is_empty() {
                return Ok(());
            }

            let origin_out = self.project_deferred(prim.origin);
            let pu_out = self.project_deferred([
                prim.origin[0] + prim.u_extent[0],
                prim.origin[1] + prim.u_extent[1],
            ]);
            let pv_out = self.project_deferred([
                prim.origin[0] + prim.v_extent[0],
                prim.origin[1] + prim.v_extent[1],
            ]);
            let u_extent_out = [pu_out[0] - origin_out[0], pu_out[1] - origin_out[1]];
            let v_extent_out = [pv_out[0] - origin_out[0], pv_out[1] - origin_out[1]];
            if !is_sane_wcs_pt(origin_out)
                || !is_sane_wcs_pt(u_extent_out)
                || !is_sane_wcs_pt(v_extent_out)
            {
                return Ok(());
            }

            let piece_flags = prim.flags & !IMG_FLAG_CLIP_INVERTED;
            for ring_wcs in clipped_rings {
                let ring_out: Vec<[f64; 2]> = ring_wcs
                    .into_iter()
                    .map(|p| self.project_deferred(p))
                    .collect();
                if ring_out.len() < 3 || !ring_out.iter().all(|&p| is_sane_wcs_pt(p)) {
                    continue;
                }
                let rmin_x = ring_out.iter().map(|c| c[0]).fold(f64::INFINITY, f64::min);
                let rmin_y = ring_out.iter().map(|c| c[1]).fold(f64::INFINITY, f64::min);
                let rmax_x = ring_out
                    .iter()
                    .map(|c| c[0])
                    .fold(f64::NEG_INFINITY, f64::max);
                let rmax_y = ring_out
                    .iter()
                    .map(|c| c[1])
                    .fold(f64::NEG_INFINITY, f64::max);
                if self.culled_by_viewport(rmin_x, rmin_y, rmax_x, rmax_y) {
                    continue;
                }
                self.check_prim_budget(1)?;
                if prim.viewport_id == 0 {
                    for &pt in &ring_out {
                        self.include_layout_pt(pt);
                    }
                }
                if let Some(ent) = self.entities.get_mut(prim.entity_idx as usize) {
                    for &pt in &ring_out {
                        ent.include_pt(pt);
                    }
                    ent.mix_f64(origin_out[0]);
                    ent.mix_f64(origin_out[1]);
                    ent.mix_f64(u_extent_out[0]);
                    ent.mix_f64(u_extent_out[1]);
                    ent.mix_f64(v_extent_out[0]);
                    ent.mix_f64(v_extent_out[1]);
                    ent.mix_bytes(prim.name.as_bytes());
                }
                if !prim.name.is_empty() {
                    self.referenced_rasters.insert(prim.name.clone());
                }
                self.images.push(RawImagePrim {
                    origin: origin_out,
                    u_extent: u_extent_out,
                    v_extent: v_extent_out,
                    asset_hash64: prim.asset_hash64,
                    clip_polygon: ring_out,
                    raw_order: prim.raw_order,
                    flags: piece_flags,
                    entity_idx: prim.entity_idx,
                    name: prim.name.clone(),
                    pixel_width: prim.pixel_width,
                    pixel_height: prim.pixel_height,
                    layer_id: prim.layer_id,
                    viewport_id: prim.viewport_id,
                    alpha: prim.alpha,
                });
            }
            return Ok(());
        }

        let min_x = corners.iter().map(|c| c[0]).fold(f64::INFINITY, f64::min);
        let min_y = corners.iter().map(|c| c[1]).fold(f64::INFINITY, f64::min);
        let max_x = corners
            .iter()
            .map(|c| c[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let max_y = corners
            .iter()
            .map(|c| c[1])
            .fold(f64::NEG_INFINITY, f64::max);
        if self.culled_by_viewport(min_x, min_y, max_x, max_y) {
            return Ok(());
        }
        self.check_prim_budget(1)?;
        if prim.viewport_id == 0 {
            for c in corners {
                self.include_layout_pt(c);
            }
        }
        if let Some(ent) = self.entities.get_mut(prim.entity_idx as usize) {
            for c in corners {
                ent.include_pt(c);
            }
            ent.mix_f64(prim.origin[0]);
            ent.mix_f64(prim.origin[1]);
            ent.mix_f64(prim.u_extent[0]);
            ent.mix_f64(prim.u_extent[1]);
            ent.mix_f64(prim.v_extent[0]);
            ent.mix_f64(prim.v_extent[1]);
            ent.mix_bytes(prim.name.as_bytes());
        }
        if !prim.name.is_empty() {
            self.referenced_rasters.insert(prim.name.clone());
        }
        self.images.push(prim);
        Ok(())
    }
}

/// Rank-compresses raw 64-bit draw orders into `0..=MAX_DRAW_ORDER` whenever any value exceeds
/// `MAX_DRAW_ORDER = (1 << 22) - 1`, preserving strict relative ordering.
#[must_use]
pub fn compress_draw_orders(raw_orders: &[u64]) -> Vec<u32> {
    let max_seen = raw_orders.iter().copied().max().unwrap_or(0);
    if max_seen <= u64::from(MAX_DRAW_ORDER) {
        return raw_orders.iter().map(|&v| v as u32).collect();
    }

    let mut unique: Vec<u64> = raw_orders.to_vec();
    unique.sort_unstable();
    unique.dedup();

    let denom = (unique.len().saturating_sub(1)).max(1) as u128;
    let max_u128 = u128::from(MAX_DRAW_ORDER);
    raw_orders
        .iter()
        .map(|v| {
            let rank = unique.binary_search(v).unwrap_or(0) as u128;
            if unique.len() <= (MAX_DRAW_ORDER as usize) + 1 {
                rank as u32
            } else {
                ((rank * max_u128) / denom) as u32
            }
        })
        .collect()
}

/// Transforms an Object Coordinate System (OCS) point `[ox, oy, elev]` into WCS `[wx, wy, wz]`
/// using the AutoCAD Arbitrary Axis Algorithm (`extrusion`).
#[must_use]
pub fn ocs_to_wcs(pt_ocs: [f64; 3], extrusion: [f64; 3]) -> [f64; 3] {
    if (extrusion[0]).abs() < 1.0e-9
        && (extrusion[1]).abs() < 1.0e-9
        && (extrusion[2] - 1.0).abs() < 1.0e-9
    {
        return pt_ocs;
    }
    let (ax, ay, az) = arbitrary_axis_basis(extrusion);
    [
        pt_ocs[0] * ax[0] + pt_ocs[1] * ay[0] + pt_ocs[2] * az[0],
        pt_ocs[0] * ax[1] + pt_ocs[1] * ay[1] + pt_ocs[2] * az[1],
        pt_ocs[0] * ax[2] + pt_ocs[1] * ay[2] + pt_ocs[2] * az[2],
    ]
}

fn mat3_max_scale(m: Mat3d) -> f64 {
    let sx = (m.rows[0][0] * m.rows[0][0] + m.rows[1][0] * m.rows[1][0]).sqrt();
    let sy = (m.rows[0][1] * m.rows[0][1] + m.rows[1][1] * m.rows[1][1]).sqrt();
    sx.max(sy).max(1.0e-6)
}

/// Computes scale-aware local chord-height tolerance so small-radius circles in meter plans
/// tessellate smoothly rather than collapsing into 4-sided polygons. Model Space preserves
/// full-detail accuracy (`r * 5e-4` floor); Paper Space viewports use a coarser floor (`r * 4e-3`)
/// to keep multi-viewport primitive counts tight.
fn effective_chord_tol(radius: f64, total_scale: f64, in_paper_viewport: bool) -> f64 {
    let scaled_tol = DEFAULT_CHORD_TOL / total_scale.max(1.0e-6);
    let floor_ratio = if in_paper_viewport { 0.004 } else { 5.0e-4 };
    scaled_tol
        .min(radius.abs() * 0.02)
        .max(radius.abs() * floor_ratio)
}

/// Collects all unique normalized raster image basenames referenced by `RasterImage` entities
/// across all layouts and block definitions in a `CadDocument`, sorted deterministically.
#[must_use]
pub fn collect_referenced_rasters(doc: &CadDocument) -> Vec<String> {
    let mut set = BTreeSet::new();
    let mut visit = |ent: &CadEntity| match &ent.kind {
        CadEntityKind::RasterImage(img) => {
            if let Some(raw_path) = doc.image_defs.get(&img.imagedef_handle) {
                let norm = normalize_raster_basename(raw_path);
                if !norm.is_empty() {
                    set.insert(norm);
                }
            }
        }
        CadEntityKind::Ole2Frame(ole) => {
            for img in &ole.raster_images {
                if let Some(raw_path) = doc.image_defs.get(&img.imagedef_handle) {
                    let norm = normalize_raster_basename(raw_path);
                    if !norm.is_empty() {
                        set.insert(norm);
                    }
                }
            }
        }
        _ => {}
    };
    for layout in &doc.layouts {
        for ent in &layout.entities {
            visit(ent);
        }
    }
    for block in doc.blocks.values() {
        for ent in &block.entities {
            visit(ent);
        }
    }
    set.into_iter().collect()
}

/// Vectorizes all layouts of a normalized `CadDocument` into `XCF v1` `Raw(0)` streams.
pub fn vectorize_document(doc: &CadDocument) -> Result<Vec<VectorizedLayout>, VectorizeError> {
    vectorize_document_with_budgets(doc, MAX_LAYOUT_PRIMITIVES, MAX_EXPANDED_BLOCKS)
}

/// Vectorizes all layouts of a `CadDocument` with explicit host safety budgets (for testing & tuning).
pub fn vectorize_document_with_budgets(
    doc: &CadDocument,
    max_primitives: usize,
    max_blocks: usize,
) -> Result<Vec<VectorizedLayout>, VectorizeError> {
    let opts = VectorizeOptions {
        progressive_threshold_prims: usize::MAX,
        raster_hashes: HashMap::new(),
    };
    let bundles = vectorize_document_bundles_with_budgets(doc, &opts, max_primitives, max_blocks)?;
    Ok(bundles
        .into_iter()
        .map(|b| VectorizedLayout {
            name: b.name,
            is_paper: b.is_paper,
            scene: b.primary_scene,
            xcf_raw_bytes: b.primary_xcf_raw_bytes,
            prim_count: b.prim_count,
        })
        .collect())
}

/// Vectorizes all layouts of a `CadDocument` into full M2c bundles (`Compact` or `ProgressiveLod0`
/// + Hilbert `ProgressiveTile` frames + standalone `SearchIndex` + referenced rasters).
pub fn vectorize_document_bundles(
    doc: &CadDocument,
    opts: &VectorizeOptions,
) -> Result<Vec<VectorizedLayoutBundle>, VectorizeError> {
    vectorize_document_bundles_with_budgets(doc, opts, MAX_LAYOUT_PRIMITIVES, MAX_EXPANDED_BLOCKS)
}

/// Vectorizes a single layout (by index in `doc.layouts`) into a `VectorizedLayoutBundle`.
pub fn vectorize_single_layout_bundle(
    doc: &CadDocument,
    layout_idx: usize,
    opts: &VectorizeOptions,
) -> Result<VectorizedLayoutBundle, VectorizeError> {
    let (bundle, _timings) =
        vectorize_single_layout_bundle_profiled_inner(doc, layout_idx, opts, None, None, true, 0)?;
    Ok(bundle)
}

/// Vectorizes a single layout (by index in `doc.layouts`) into a `VectorizedLayoutBundle`,
/// optionally skipping `SRH0`/`CHR0` search-run collection and `SearchIndex` encoding when
/// `include_search` is `false`.
pub fn vectorize_single_layout_bundle_with_search(
    doc: &CadDocument,
    layout_idx: usize,
    opts: &VectorizeOptions,
    include_search: bool,
) -> Result<VectorizedLayoutBundle, VectorizeError> {
    let (bundle, _timings) = vectorize_single_layout_bundle_profiled_inner(
        doc,
        layout_idx,
        opts,
        None,
        None,
        include_search,
        0,
    )?;
    Ok(bundle)
}

/// Vectorizes a single layout (by index in `doc.layouts`) and atomically stamps `encoder_version`
/// into `XcfSceneHead.reserved[0..2]` on the primary and tile `XCF1` frames.
pub fn vectorize_single_layout_bundle_with_encoder_version(
    doc: &CadDocument,
    layout_idx: usize,
    opts: &VectorizeOptions,
    encoder_version: u16,
) -> Result<VectorizedLayoutBundle, VectorizeError> {
    let (bundle, _timings) = vectorize_single_layout_bundle_profiled_inner(
        doc,
        layout_idx,
        opts,
        None,
        None,
        true,
        encoder_version,
    )?;
    Ok(bundle)
}

/// Vectorizes a single layout (by index in `doc.layouts`) using an explicit worker thread count.
pub fn vectorize_single_layout_bundle_with_threads(
    doc: &CadDocument,
    layout_idx: usize,
    opts: &VectorizeOptions,
    threads: usize,
) -> Result<VectorizedLayoutBundle, VectorizeError> {
    let (bundle, _timings) = vectorize_single_layout_bundle_profiled_inner(
        doc,
        layout_idx,
        opts,
        Some(threads),
        None,
        true,
        0,
    )?;
    Ok(bundle)
}

/// Vectorizes a single layout (by index in `doc.layouts`) and returns both the `VectorizedLayoutBundle`
/// and a 7-stage microsecond timing breakdown (`VectorizeStageTimings`).
pub fn vectorize_single_layout_bundle_profiled(
    doc: &CadDocument,
    layout_idx: usize,
    opts: &VectorizeOptions,
) -> Result<(VectorizedLayoutBundle, VectorizeStageTimings), VectorizeError> {
    vectorize_single_layout_bundle_profiled_inner(doc, layout_idx, opts, None, None, true, 0)
}

/// Vectorizes a single layout (by index in `doc.layouts`) using an explicit worker thread count
/// and returns both the `VectorizedLayoutBundle` and `VectorizeStageTimings`.
pub fn vectorize_single_layout_bundle_profiled_with_threads(
    doc: &CadDocument,
    layout_idx: usize,
    opts: &VectorizeOptions,
    threads: usize,
) -> Result<(VectorizedLayoutBundle, VectorizeStageTimings), VectorizeError> {
    vectorize_single_layout_bundle_profiled_inner(
        doc,
        layout_idx,
        opts,
        Some(threads),
        None,
        true,
        0,
    )
}

/// Test-only hook allowing randomized micro-batch size fuzzing against the single-thread oracle.
#[doc(hidden)]
pub fn vectorize_single_layout_bundle_with_batch_size_for_test(
    doc: &CadDocument,
    layout_idx: usize,
    opts: &VectorizeOptions,
    threads: usize,
    micro_batch_size: usize,
) -> Result<(VectorizedLayoutBundle, VectorizeStageTimings), VectorizeError> {
    vectorize_single_layout_bundle_profiled_inner(
        doc,
        layout_idx,
        opts,
        Some(threads),
        Some(micro_batch_size.max(1)),
        true,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
fn vectorize_single_layout_bundle_profiled_inner(
    doc: &CadDocument,
    layout_idx: usize,
    opts: &VectorizeOptions,
    explicit_threads: Option<usize>,
    force_parallel_batch_size: Option<usize>,
    include_search: bool,
    encoder_version: u16,
) -> Result<(VectorizedLayoutBundle, VectorizeStageTimings), VectorizeError> {
    let total_timer = StageTimer::start();
    let prep_timer = StageTimer::start();
    let assets = static_vectorizer_assets();
    let ltypes = resolve_doc_linetypes(doc);
    let (ordered_layers, layer_index, xclip_noplot_layer_id) = build_layer_table(doc);
    let style_map: HashMap<String, &xcad_dwg_sandbox::CadTextStyle> = doc
        .styles
        .iter()
        .map(|s| (s.name.to_ascii_uppercase(), s))
        .collect();
    let model_entities: &[CadEntity] = doc
        .layouts
        .iter()
        .find(|l| !l.is_paper)
        .map(|l| l.entities.as_slice())
        .unwrap_or(&[]);
    let empty_fallback = CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: Vec::new(),
    };
    let layout = if let Some(l) = doc.layouts.get(layout_idx) {
        l
    } else if doc.layouts.is_empty() && layout_idx == 0 {
        &empty_fallback
    } else {
        return Err(VectorizeError::Encode(format!(
            "layout index {layout_idx} out of bounds (document has {} layouts)",
            doc.layouts.len()
        )));
    };
    let resource_prep_us = prep_timer.elapsed_us();
    let (bundle, mut timings) =
        parallel::with_vectorizer_pool(explicit_threads, |effective_threads| {
            let mut timings = VectorizeStageTimings {
                resource_prep_us,
                effective_threads,
                shard_count: 1,
                ..VectorizeStageTimings::default()
            };
            let bundle = vectorize_single_layout_bundle_inner(
                doc,
                layout,
                layout_idx as u16,
                model_entities,
                &ordered_layers,
                &layer_index,
                xclip_noplot_layer_id,
                &ltypes,
                &assets.pat_lib,
                &style_map,
                &assets.fonts,
                opts,
                MAX_LAYOUT_PRIMITIVES,
                MAX_EXPANDED_BLOCKS,
                effective_threads,
                force_parallel_batch_size,
                include_search,
                encoder_version,
                Some(&mut timings),
            )?;
            Ok::<_, VectorizeError>((bundle, timings))
        })?;
    timings.total_us = total_timer.elapsed_us();
    Ok((bundle, timings))
}

type LayerTableMap = HashMap<String, (u16, CadLayer)>;

fn build_layer_table(doc: &CadDocument) -> (Vec<CadLayer>, LayerTableMap, Option<u16>) {
    let mut layer_index: HashMap<String, (u16, CadLayer)> = HashMap::new();
    let mut ordered_layers: Vec<CadLayer> = Vec::new();
    for lyr in &doc.layers {
        let key = lyr.name.to_ascii_uppercase();
        if !layer_index.contains_key(&key) && ordered_layers.len() < u16::MAX as usize {
            let id = ordered_layers.len() as u16;
            layer_index.insert(key, (id, lyr.clone()));
            ordered_layers.push(lyr.clone());
        }
    }
    if ordered_layers.is_empty() {
        let def = CadLayer::default();
        layer_index.insert("0".to_string(), (0, def.clone()));
        ordered_layers.push(def);
    }

    // `$XCLIPFRAME == 2` (AutoCAD 2010+ & `ir.rs`): clip frames are visible on screen but NOT plotted.
    // Reuse an existing visible non-frozen non-plottable `Defpoints` layer if present,
    // or lazily allocate a visible non-plottable layer when spatial filters exist.
    let xclip_noplot_layer_id =
        if doc.header.xclipframe == 2 && !doc.insert_spatial_filters.is_empty() {
            if let Some(&(id, ref lyr)) = layer_index.get("DEFPOINTS") {
                if lyr.visible && !lyr.frozen && !lyr.plottable {
                    Some(id)
                } else if ordered_layers.len() < u16::MAX as usize {
                    let new_id = ordered_layers.len() as u16;
                    let noplot = CadLayer {
                        name: "$XCLIPFRAME_NOPLOT".to_string(),
                        visible: true,
                        frozen: false,
                        locked: false,
                        plottable: false,
                        color: CadColor::Aci(7),
                        lineweight: CadLineweight::Default,
                        linetype: "CONTINUOUS".to_string(),
                    };
                    layer_index.insert("$XCLIPFRAME_NOPLOT".to_string(), (new_id, noplot.clone()));
                    ordered_layers.push(noplot);
                    Some(new_id)
                } else {
                    None
                }
            } else if ordered_layers.len() < u16::MAX as usize {
                let new_id = ordered_layers.len() as u16;
                let noplot = CadLayer {
                    name: "Defpoints".to_string(),
                    visible: true,
                    frozen: false,
                    locked: false,
                    plottable: false,
                    color: CadColor::Aci(7),
                    lineweight: CadLineweight::Default,
                    linetype: "CONTINUOUS".to_string(),
                };
                layer_index.insert("DEFPOINTS".to_string(), (new_id, noplot.clone()));
                ordered_layers.push(noplot);
                Some(new_id)
            } else {
                None
            }
        } else {
            None
        };

    (ordered_layers, layer_index, xclip_noplot_layer_id)
}

/// Vectorizes all layouts of a `CadDocument` into `VectorizedLayoutBundle`s using an explicit
/// worker thread count.
pub fn vectorize_document_bundles_with_threads(
    doc: &CadDocument,
    opts: &VectorizeOptions,
    threads: usize,
) -> Result<Vec<VectorizedLayoutBundle>, VectorizeError> {
    vectorize_document_bundles_with_budgets_and_threads(
        doc,
        opts,
        MAX_LAYOUT_PRIMITIVES,
        MAX_EXPANDED_BLOCKS,
        threads,
    )
}

/// Vectorizes all layouts of a `CadDocument` into `VectorizedLayoutBundle`s with explicit safety budgets.
pub fn vectorize_document_bundles_with_budgets(
    doc: &CadDocument,
    opts: &VectorizeOptions,
    max_primitives: usize,
    max_blocks: usize,
) -> Result<Vec<VectorizedLayoutBundle>, VectorizeError> {
    vectorize_document_bundles_with_budgets_inner(doc, opts, max_primitives, max_blocks, None)
}

/// Vectorizes all layouts of a `CadDocument` into `VectorizedLayoutBundle`s with explicit safety
/// budgets and worker thread count.
pub fn vectorize_document_bundles_with_budgets_and_threads(
    doc: &CadDocument,
    opts: &VectorizeOptions,
    max_primitives: usize,
    max_blocks: usize,
    threads: usize,
) -> Result<Vec<VectorizedLayoutBundle>, VectorizeError> {
    vectorize_document_bundles_with_budgets_inner(
        doc,
        opts,
        max_primitives,
        max_blocks,
        Some(threads),
    )
}

fn vectorize_document_bundles_with_budgets_inner(
    doc: &CadDocument,
    opts: &VectorizeOptions,
    max_primitives: usize,
    max_blocks: usize,
    explicit_threads: Option<usize>,
) -> Result<Vec<VectorizedLayoutBundle>, VectorizeError> {
    let assets = static_vectorizer_assets();
    let ltypes = resolve_doc_linetypes(doc);

    let (ordered_layers, layer_index, xclip_noplot_layer_id) = build_layer_table(doc);

    let style_map: HashMap<String, &xcad_dwg_sandbox::CadTextStyle> = doc
        .styles
        .iter()
        .map(|s| (s.name.to_ascii_uppercase(), s))
        .collect();

    let model_entities: &[CadEntity] = doc
        .layouts
        .iter()
        .find(|l| !l.is_paper)
        .map(|l| l.entities.as_slice())
        .unwrap_or(&[]);

    let layouts_to_build: Vec<&CadLayout> = doc.layouts.iter().collect();

    parallel::with_vectorizer_pool(explicit_threads, |effective_threads| {
        let mut results = Vec::new();
        for (layout_idx, layout) in layouts_to_build.iter().enumerate() {
            let bundle = vectorize_single_layout_bundle_inner(
                doc,
                layout,
                layout_idx as u16,
                model_entities,
                &ordered_layers,
                &layer_index,
                xclip_noplot_layer_id,
                &ltypes,
                &assets.pat_lib,
                &style_map,
                &assets.fonts,
                opts,
                max_primitives,
                max_blocks,
                effective_threads,
                None,
                true,
                0,
                None,
            )?;
            results.push(bundle);
        }

        if results.is_empty() {
            let empty = CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: Vec::new(),
            };
            results.push(vectorize_single_layout_bundle_inner(
                doc,
                &empty,
                0,
                &[],
                &ordered_layers,
                &layer_index,
                xclip_noplot_layer_id,
                &ltypes,
                &assets.pat_lib,
                &style_map,
                &assets.fonts,
                opts,
                max_primitives,
                max_blocks,
                effective_threads,
                None,
                true,
                0,
                None,
            )?);
        }

        Ok(results)
    })
}

const DEFAULT_MICRO_BATCH_SIZE: usize = 32;

#[derive(Clone, Debug)]
enum WorkUnit {
    Model(Range<usize>),
    PaperViewport {
        vp_idx: usize,
        entity_range: Range<usize>,
    },
    PaperDirect(Range<usize>),
}

struct PaperViewportPrep {
    vp_id: u8,
    proj: ViewportProjection,
    cull_aabb: Option<[f64; 4]>,
    frozen_layers: HashSet<String>,
}

enum ShardOutcome {
    Ready(Box<LayoutCollector>),
    NeedsHatchReplay,
    NeedsReplay,
}

#[inline]
fn is_heavy_entity(ent: &CadEntity, doc: &CadDocument) -> bool {
    match &ent.kind {
        CadEntityKind::Insert {
            block_name,
            num_rows,
            num_cols,
            ..
        } => {
            if (*num_rows).max(1).saturating_mul((*num_cols).max(1)) > 1 {
                return true;
            }
            match doc.blocks.get(block_name) {
                Some(block) => {
                    block.entities.len() > 16
                        || block.entities.iter().any(|child| {
                            matches!(
                                child.kind,
                                CadEntityKind::Insert { .. }
                                    | CadEntityKind::Hatch { .. }
                                    | CadEntityKind::CustomProxy(_)
                            )
                        })
                }
                None => true,
            }
        }
        CadEntityKind::MText { raw_text, .. } => raw_text.len() > 128,
        CadEntityKind::Spline {
            control_points,
            fit_points,
            ..
        } => control_points.len().saturating_add(fit_points.len()) > 32,
        CadEntityKind::CustomProxy(proxy) => !proxy.proxy_graphics.is_empty(),
        CadEntityKind::Hatch {
            is_solid, loops, ..
        } => !*is_solid || loops.iter().map(|l| l.vertices.len()).sum::<usize>() > 128,
        CadEntityKind::LwPolyline { vertices, .. } => vertices.len() > 128,
        CadEntityKind::Wipeout { boundary, .. } => boundary.len() > 128,
        _ => false,
    }
}

fn build_slice_ranges(
    doc: &CadDocument,
    entities: &[CadEntity],
    batch_size: usize,
) -> Vec<Range<usize>> {
    let step = batch_size.max(1);
    let mut ranges = Vec::new();
    let mut batch_start = 0usize;
    for (idx, ent) in entities.iter().enumerate() {
        if is_heavy_entity(ent, doc) {
            if batch_start < idx {
                ranges.push(batch_start..idx);
            }
            ranges.push(idx..(idx + 1));
            batch_start = idx + 1;
        } else if idx - batch_start >= step {
            ranges.push(batch_start..idx);
            batch_start = idx;
        }
    }
    if batch_start < entities.len() {
        ranges.push(batch_start..entities.len());
    }
    ranges
}

/// Compact lazy work-unit schedule avoiding eager `vp_count * model_ranges` materialization.
struct WorkUnitSchedule {
    is_paper: bool,
    vp_count: usize,
    model_ranges: Vec<Range<usize>>,
    direct_ranges: Vec<Range<usize>>,
}

impl WorkUnitSchedule {
    fn build(
        doc: &CadDocument,
        is_paper: bool,
        vp_count: usize,
        model_entities: &[CadEntity],
        layout_entities: &[CadEntity],
        batch_size: usize,
    ) -> Self {
        if is_paper {
            let model_ranges = if vp_count > 0 {
                build_slice_ranges(doc, model_entities, batch_size)
            } else {
                Vec::new()
            };
            let direct_ranges = build_slice_ranges(doc, layout_entities, batch_size);
            Self {
                is_paper: true,
                vp_count,
                model_ranges,
                direct_ranges,
            }
        } else {
            let direct_ranges = build_slice_ranges(doc, layout_entities, batch_size);
            Self {
                is_paper: false,
                vp_count: 0,
                model_ranges: Vec::new(),
                direct_ranges,
            }
        }
    }

    #[inline]
    fn len(&self) -> usize {
        if self.is_paper {
            self.vp_count
                .saturating_mul(self.model_ranges.len())
                .saturating_add(self.direct_ranges.len())
        } else {
            self.direct_ranges.len()
        }
    }

    #[inline]
    fn unit_at(&self, idx: usize) -> WorkUnit {
        if self.is_paper {
            let model_len = self.model_ranges.len();
            let vp_total = self.vp_count.saturating_mul(model_len);
            if idx < vp_total {
                let vp_idx = idx / model_len;
                let r_idx = idx % model_len;
                WorkUnit::PaperViewport {
                    vp_idx,
                    entity_range: self.model_ranges[r_idx].clone(),
                }
            } else {
                WorkUnit::PaperDirect(self.direct_ranges[idx - vp_total].clone())
            }
        } else {
            WorkUnit::Model(self.direct_ranges[idx].clone())
        }
    }
}

#[derive(Default)]
struct ReduceProgress {
    cum_prims: usize,
    cum_analytic: usize,
    cum_blocks: usize,
    cum_chr: usize,
    cum_hatch: u64,
    hatch_replayed_shards: usize,
}

#[allow(clippy::too_many_arguments)]
fn execute_work_unit(
    unit: &WorkUnit,
    doc: &CadDocument,
    layout: &CadLayout,
    model_entities: &[CadEntity],
    vp_preps: &[PaperViewportPrep],
    layer_index: &HashMap<String, (u16, CadLayer)>,
    xclip_noplot_layer_id: Option<u16>,
    ltypes: &LinetypeTable,
    pat_lib: &PatLibrary,
    style_map: &HashMap<String, &xcad_dwg_sandbox::CadTextStyle>,
    fonts: &TextFontResources,
    opts: &VectorizeOptions,
    no_frozen: &HashSet<String>,
    collector: &mut LayoutCollector,
) -> Result<(), VectorizeError> {
    let inherited = InheritedProps {
        layer: "0".to_string(),
        color: CadColor::Aci(7),
        alpha: 255,
        lineweight: CadLineweight::Default,
        linetype: "CONTINUOUS".to_string(),
    };
    match unit {
        WorkUnit::Model(range) => {
            let ctx = EmitContext {
                doc,
                layer_index,
                xclip_noplot_layer_id,
                ltypes,
                pat_lib,
                style_map,
                fonts,
                raster_hashes: &opts.raster_hashes,
                is_paper_layout: false,
                viewport_id: 0,
                projection: None,
                frozen_layers: no_frozen,
                proxy_style_overlay: None,
            };
            for ent in &layout.entities[range.clone()] {
                if collector
                    .abort_hint
                    .as_ref()
                    .is_some_and(|h| h.is_aborted())
                {
                    return Err(VectorizeError::BudgetExceeded(
                        "parallel shard aborted by shared budget hint".to_string(),
                    ));
                }
                collector.active_top_level_bbox = None;
                let start_prims = collector.total_prims();
                emit_entity(
                    &ctx,
                    ent,
                    Mat3d::identity(),
                    (1.0, 0.0),
                    &inherited,
                    0,
                    collector,
                )?;
                let prim_count = collector.total_prims().saturating_sub(start_prims);
                if prim_count > 0 {
                    if let Some(bbox) = collector.active_top_level_bbox.take() {
                        collector
                            .top_level_model_entities
                            .push(TopLevelModelEntity { bbox, prim_count });
                    }
                }
            }
        }
        WorkUnit::PaperViewport {
            vp_idx,
            entity_range,
        } => {
            let vp = &vp_preps[*vp_idx];
            collector.active_cull_aabb = vp.cull_aabb;
            let ctx = EmitContext {
                doc,
                layer_index,
                xclip_noplot_layer_id,
                ltypes,
                pat_lib,
                style_map,
                fonts,
                raster_hashes: &opts.raster_hashes,
                is_paper_layout: true,
                viewport_id: vp.vp_id,
                projection: Some(vp.proj),
                frozen_layers: &vp.frozen_layers,
                proxy_style_overlay: None,
            };
            for ent in &model_entities[entity_range.clone()] {
                if collector
                    .abort_hint
                    .as_ref()
                    .is_some_and(|h| h.is_aborted())
                {
                    collector.active_cull_aabb = None;
                    return Err(VectorizeError::BudgetExceeded(
                        "parallel shard aborted by shared budget hint".to_string(),
                    ));
                }
                emit_entity(
                    &ctx,
                    ent,
                    Mat3d::identity(),
                    (1.0, 0.0),
                    &inherited,
                    0,
                    collector,
                )?;
            }
            collector.active_cull_aabb = None;
        }
        WorkUnit::PaperDirect(range) => {
            collector.active_cull_aabb = None;
            let ctx = EmitContext {
                doc,
                layer_index,
                xclip_noplot_layer_id,
                ltypes,
                pat_lib,
                style_map,
                fonts,
                raster_hashes: &opts.raster_hashes,
                is_paper_layout: true,
                viewport_id: 0,
                projection: None,
                frozen_layers: no_frozen,
                proxy_style_overlay: None,
            };
            for ent in &layout.entities[range.clone()] {
                if collector
                    .abort_hint
                    .as_ref()
                    .is_some_and(|h| h.is_aborted())
                {
                    return Err(VectorizeError::BudgetExceeded(
                        "parallel shard aborted by shared budget hint".to_string(),
                    ));
                }
                if let CadEntityKind::Viewport(vp) = &ent.kind {
                    if vp.id == 1
                        || !vp.active
                        || vp.paper_size[0] <= 1.0e-6
                        || vp.paper_size[1] <= 1.0e-6
                    {
                        continue;
                    }
                }
                emit_entity(
                    &ctx,
                    ent,
                    Mat3d::identity(),
                    (1.0, 0.0),
                    &inherited,
                    0,
                    collector,
                )?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn reduce_work_unit_wave(
    merged: &mut LayoutCollector,
    progress: &mut ReduceProgress,
    schedule: &WorkUnitSchedule,
    wave_start: usize,
    wave_prefix_hatch: u64,
    shard_outcomes: Vec<ShardOutcome>,
    shared_empty_proxy_stubs: &Arc<RwLock<HashSet<(usize, usize)>>>,
    doc: &CadDocument,
    layout: &CadLayout,
    model_entities: &[CadEntity],
    vp_preps: &[PaperViewportPrep],
    layer_index: &HashMap<String, (u16, CadLayer)>,
    xclip_noplot_layer_id: Option<u16>,
    ltypes: &LinetypeTable,
    pat_lib: &PatLibrary,
    style_map: &HashMap<String, &xcad_dwg_sandbox::CadTextStyle>,
    fonts: &TextFontResources,
    opts: &VectorizeOptions,
    no_frozen: &HashSet<String>,
    max_primitives: usize,
    max_blocks: usize,
) -> Result<(), VectorizeError> {
    let wave_len = shard_outcomes.len();
    let mut validated_shards: Vec<LayoutCollector> = Vec::with_capacity(wave_len);
    let mut outcomes_iter = shard_outcomes.into_iter().enumerate();
    let mut budget_replay_from: Option<usize> = None;

    for (offset, outcome) in outcomes_iter.by_ref() {
        let unit_idx = wave_start + offset;
        let mut need_hatch_replay = false;
        let ready_shard = match outcome {
            ShardOutcome::NeedsReplay => {
                budget_replay_from = Some(unit_idx);
                break;
            }
            ShardOutcome::NeedsHatchReplay => {
                need_hatch_replay = true;
                None
            }
            ShardOutcome::Ready(shard) => {
                let shard = *shard;
                let effective_prim_demand = shard.peak_prim_demand.max(shard.total_prims());
                let exceeds_budget = progress.cum_prims.saturating_add(effective_prim_demand)
                    > max_primitives
                    || progress
                        .cum_analytic
                        .saturating_add(shard.total_analytic_records())
                        > max_primitives
                    || progress.cum_blocks.saturating_add(shard.expanded_blocks) > max_blocks
                    || progress
                        .cum_chr
                        .saturating_add(shard.total_search_char_boxes)
                        > MAX_SEARCH_CHAR_BOXES;
                if exceeds_budget {
                    drop(shard);
                    budget_replay_from = Some(unit_idx);
                    break;
                }
                let wave_delta_so_far = progress.cum_hatch.saturating_sub(wave_prefix_hatch);
                if wave_prefix_hatch < HATCH_LAYOUT_SEGMENT_LIMIT
                    && wave_delta_so_far > 0
                    && shard.hatch_peak_probe > 0
                    && shard.hatch_peak_probe.saturating_add(wave_delta_so_far)
                        > HATCH_LAYOUT_SEGMENT_LIMIT
                {
                    need_hatch_replay = true;
                    None
                } else {
                    Some(shard)
                }
            }
        };

        let accepted = if let Some(shard) = ready_shard {
            let shard_hatch_delta = shard
                .cumulative_hatch_segments
                .saturating_sub(wave_prefix_hatch);
            progress.cum_prims = progress.cum_prims.saturating_add(shard.total_prims());
            progress.cum_analytic = progress
                .cum_analytic
                .saturating_add(shard.total_analytic_records());
            progress.cum_blocks = progress.cum_blocks.saturating_add(shard.expanded_blocks);
            progress.cum_chr = progress
                .cum_chr
                .saturating_add(shard.total_search_char_boxes);
            progress.cum_hatch = progress.cum_hatch.saturating_add(shard_hatch_delta);
            shard
        } else {
            debug_assert!(need_hatch_replay);
            progress.hatch_replayed_shards += 1;
            let unit = schedule.unit_at(unit_idx);
            let mut replay = LayoutCollector::new_replay_shard(
                max_primitives,
                max_blocks,
                merged.collect_search,
                progress.cum_prims,
                progress.cum_analytic,
                progress.cum_blocks,
                progress.cum_chr,
                progress.cum_hatch,
                Some(Arc::clone(shared_empty_proxy_stubs)),
            );
            execute_work_unit(
                &unit,
                doc,
                layout,
                model_entities,
                vp_preps,
                layer_index,
                xclip_noplot_layer_id,
                ltypes,
                pat_lib,
                style_map,
                fonts,
                opts,
                no_frozen,
                &mut replay,
            )?;
            progress.cum_prims = progress.cum_prims.saturating_add(replay.total_prims());
            progress.cum_analytic = progress
                .cum_analytic
                .saturating_add(replay.total_analytic_records());
            progress.cum_blocks = replay.expanded_blocks;
            progress.cum_chr = replay.total_search_char_boxes;
            progress.cum_hatch = replay.cumulative_hatch_segments;
            replay
        };

        validated_shards.push(accepted);
    }

    // Free any remaining speculative suffix shards BEFORE sequential budget replay allocates.
    drop(outcomes_iter);

    if let Some(start_replay_idx) = budget_replay_from {
        for unit_idx in start_replay_idx..(wave_start + wave_len) {
            let unit = schedule.unit_at(unit_idx);
            let mut replay = LayoutCollector::new_replay_shard(
                max_primitives,
                max_blocks,
                merged.collect_search,
                progress.cum_prims,
                progress.cum_analytic,
                progress.cum_blocks,
                progress.cum_chr,
                progress.cum_hatch,
                Some(Arc::clone(shared_empty_proxy_stubs)),
            );
            execute_work_unit(
                &unit,
                doc,
                layout,
                model_entities,
                vp_preps,
                layer_index,
                xclip_noplot_layer_id,
                ltypes,
                pat_lib,
                style_map,
                fonts,
                opts,
                no_frozen,
                &mut replay,
            )?;
            progress.cum_prims = progress.cum_prims.saturating_add(replay.total_prims());
            progress.cum_analytic = progress
                .cum_analytic
                .saturating_add(replay.total_analytic_records());
            progress.cum_blocks = replay.expanded_blocks;
            progress.cum_chr = replay.total_search_char_boxes;
            progress.cum_hatch = replay.cumulative_hatch_segments;
            validated_shards.push(replay);
        }
    }

    // Single-pass exact capacity pre-reservation for this wave.
    let mut cap_lines = 0usize;
    let mut cap_wide_cl = 0usize;
    let mut cap_tris = 0usize;
    let mut cap_texts = 0usize;
    let mut cap_images = 0usize;
    let mut cap_arcs = 0usize;
    let mut cap_snap_segs = 0usize;
    let mut cap_rings = 0usize;
    let mut cap_search_runs = 0usize;
    let mut cap_entities = 0usize;
    let mut cap_top_level = 0usize;
    for s in &validated_shards {
        cap_lines += s.lines.len();
        cap_wide_cl += s.wide_centerlines.len();
        cap_tris += s.tris.len();
        cap_texts += s.texts.len();
        cap_images += s.images.len();
        cap_arcs += s.arcs.len();
        cap_snap_segs += s.snap_segs.len();
        cap_rings += s.rings.len();
        cap_search_runs += s.search_runs.len();
        cap_entities += s.entities.len();
        cap_top_level += s.top_level_model_entities.len();
    }
    let wide_cl_room = merged
        .max_primitives
        .saturating_sub(merged.wide_centerlines.len());
    merged.lines.reserve(cap_lines);
    merged
        .wide_centerlines
        .reserve(cap_wide_cl.min(wide_cl_room));
    merged.tris.reserve(cap_tris);
    merged.texts.reserve(cap_texts);
    merged.images.reserve(cap_images);
    merged.arcs.reserve(cap_arcs);
    merged.snap_segs.reserve(cap_snap_segs);
    merged.rings.reserve(cap_rings);
    merged.search_runs.reserve(cap_search_runs);
    merged.entities.reserve(cap_entities);
    merged.top_level_model_entities.reserve(cap_top_level);

    let mut order_offset: u64 = merged.next_order;

    for shard in validated_shards {
        let ent_offset = merged.entities.len() as u32;

        // Exhaustive struct destructuring WITHOUT `..` wildcard: any future field added to
        // `LayoutCollector` causes a compile error here until explicitly merged.
        let LayoutCollector {
            lines,
            wide_centerlines,
            tris,
            texts,
            images,
            arcs,
            snap_segs,
            rings,
            total_ring_verts,
            search_runs,
            referenced_rasters,
            entities,
            top_level_model_entities,
            active_top_level_bbox: _,
            next_order: local_orders_used,
            expanded_blocks: _,
            max_primitives: _,
            max_blocks: _,
            prim_budget_offset: _,
            analytic_budget_offset: _,
            peak_prim_demand: _,
            min_x,
            min_y,
            max_x,
            max_y,
            has_extents,
            active_cull_aabb: _,
            cumulative_hatch_segments: _,
            hatch_peak_probe: _,
            needs_hatch_replay: _,
            empty_proxy_stubs: _,
            shared_empty_proxy_stubs: _,
            total_search_char_boxes: _,
            clip_stack: _,
            active_z_plane: _,
            deferred_proj: _,
            abort_hint: _,
            uncharged_prims: _,
            uncharged_analytic: _,
            uncharged_blocks: _,
            uncharged_chr_boxes: _,
            spline_cache: _,
            spline_cached_pts: _,
            collect_search: _,
        } = shard;

        for mut l in lines {
            l.entity_idx = l.entity_idx.saturating_add(ent_offset);
            l.raw_order = l.raw_order.saturating_add(order_offset);
            merged.lines.push(l);
        }
        for mut cl in wide_centerlines {
            if merged.wide_centerlines.len() >= merged.max_primitives {
                break;
            }
            cl.line.entity_idx = cl.line.entity_idx.saturating_add(ent_offset);
            cl.line.raw_order = cl.line.raw_order.saturating_add(order_offset);
            merged.wide_centerlines.push(cl);
        }
        for mut t in tris {
            t.entity_idx = t.entity_idx.saturating_add(ent_offset);
            t.raw_order = t.raw_order.saturating_add(order_offset);
            merged.tris.push(t);
        }
        for mut txt in texts {
            txt.entity_idx = txt.entity_idx.saturating_add(ent_offset);
            txt.raw_order = txt.raw_order.saturating_add(order_offset);
            merged.texts.push(txt);
        }
        for mut img in images {
            img.entity_idx = img.entity_idx.saturating_add(ent_offset);
            img.raw_order = img.raw_order.saturating_add(order_offset);
            merged.images.push(img);
        }
        for mut arc in arcs {
            arc.entity_idx = arc.entity_idx.saturating_add(ent_offset);
            merged.arcs.push(arc);
        }
        for mut seg in snap_segs {
            seg.entity_idx = seg.entity_idx.saturating_add(ent_offset);
            merged.snap_segs.push(seg);
        }
        for mut ring in rings {
            ring.entity_idx = ring.entity_idx.saturating_add(ent_offset);
            merged.rings.push(ring);
        }
        for mut run in search_runs {
            run.entity_idx = run.entity_idx.saturating_add(ent_offset);
            merged.search_runs.push(run);
        }
        merged.total_ring_verts = merged.total_ring_verts.saturating_add(total_ring_verts);
        merged.entities.extend(entities);
        merged
            .top_level_model_entities
            .extend(top_level_model_entities);
        merged.referenced_rasters.extend(referenced_rasters);

        if has_extents {
            if !merged.has_extents {
                merged.min_x = min_x;
                merged.min_y = min_y;
                merged.max_x = max_x;
                merged.max_y = max_y;
                merged.has_extents = true;
            } else {
                merged.min_x = min_f64_signed(merged.min_x, min_x);
                merged.min_y = min_f64_signed(merged.min_y, min_y);
                merged.max_x = max_f64_signed(merged.max_x, max_x);
                merged.max_y = max_f64_signed(merged.max_y, max_y);
            }
        }

        order_offset = order_offset.saturating_add(local_orders_used);
    }

    merged.next_order = order_offset;
    merged.expanded_blocks = progress.cum_blocks;
    merged.total_search_char_boxes = progress.cum_chr;
    merged.cumulative_hatch_segments = progress.cum_hatch;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn vectorize_single_layout_bundle_inner(
    doc: &CadDocument,
    layout: &CadLayout,
    layout_id: u16,
    model_entities: &[CadEntity],
    ordered_layers: &[CadLayer],
    layer_index: &HashMap<String, (u16, CadLayer)>,
    xclip_noplot_layer_id: Option<u16>,
    ltypes: &LinetypeTable,
    pat_lib: &PatLibrary,
    style_map: &HashMap<String, &xcad_dwg_sandbox::CadTextStyle>,
    fonts: &TextFontResources,
    opts: &VectorizeOptions,
    max_primitives: usize,
    max_blocks: usize,
    effective_threads: usize,
    force_parallel_batch_size: Option<usize>,
    include_search: bool,
    encoder_version: u16,
    mut timings: Option<&mut VectorizeStageTimings>,
) -> Result<VectorizedLayoutBundle, VectorizeError> {
    let expand_timer = StageTimer::start();
    let mut collector = LayoutCollector::new(max_primitives, max_blocks, include_search);
    let mut synth_vp_holder: Option<CadViewport> = None;
    let mut active_viewports: Vec<(u8, &CadViewport, ViewportProjection)> = Vec::new();
    let mut vp_preps: Vec<PaperViewportPrep> = Vec::new();
    let no_frozen: HashSet<String> = HashSet::new();

    if layout.is_paper {
        // 1. Collect active paper-space viewports, strictly skipping overall paper viewport (`id == 1`) and inactive/off viewports.
        let mut next_vp_id: u8 = 1;
        for ent in &layout.entities {
            if let CadEntityKind::Viewport(vp) = &ent.kind {
                if vp.id == 1
                    || !vp.active
                    || vp.paper_size[0] <= 1.0e-6
                    || vp.paper_size[1] <= 1.0e-6
                {
                    continue;
                }
                if next_vp_id == u8::MAX {
                    break;
                }
                let vh = if vp.view_height_dcs.is_finite() && vp.view_height_dcs > 1.0e-9 {
                    vp.view_height_dcs
                } else {
                    vp.paper_size[1].max(1.0)
                };
                let scale_f64 = vp.paper_size[1] / vh;
                let proj = ViewportProjection::new(
                    vp.model_target,
                    vp.view_dir,
                    vp.view_center_dcs,
                    vp.view_twist_rad,
                    scale_f64,
                    vp.paper_center,
                );
                // Expand paper layout extents strictly from the viewport's paper clip frame (NOT off-viewport model points!).
                let clip_poly = valid_viewport_clip_polygon(&vp.clip_polygon);
                if !clip_poly.is_empty() {
                    for &pt in clip_poly {
                        collector.include_layout_pt(pt);
                    }
                } else {
                    let hw = vp.paper_size[0] * 0.5;
                    let hh = vp.paper_size[1] * 0.5;
                    collector.include_layout_pt([vp.paper_center[0] - hw, vp.paper_center[1] - hh]);
                    collector.include_layout_pt([vp.paper_center[0] + hw, vp.paper_center[1] + hh]);
                }
                active_viewports.push((next_vp_id, vp, proj));
                next_vp_id = next_vp_id.saturating_add(1);
            }
        }

        // 2. Synthesize a centered default Model Space viewport on uninitialized 0-viewport
        //    Paper Space layouts (normalizing Imperial 12x9 in limits to 304.8x228.6 mm),
        //    while preserving intentionally blank TILEMODE==0 *PAPER_SPACE sheets and explicit $PEXT.
        if active_viewports.is_empty() {
            if let Some((sheet_bounds, synth_vp)) =
                synthesize_default_paper_viewport(doc, layout, model_entities, layer_index)
            {
                collector.include_layout_pt([sheet_bounds[0], sheet_bounds[1]]);
                collector.include_layout_pt([sheet_bounds[2], sheet_bounds[3]]);
                let vp_ref = synth_vp_holder.insert(synth_vp);
                let vh = if vp_ref.view_height_dcs.is_finite() && vp_ref.view_height_dcs > 1.0e-9 {
                    vp_ref.view_height_dcs
                } else {
                    vp_ref.paper_size[1].max(1.0)
                };
                let scale_f64 = vp_ref.paper_size[1] / vh;
                let proj = ViewportProjection::new(
                    vp_ref.model_target,
                    vp_ref.view_dir,
                    vp_ref.view_center_dcs,
                    vp_ref.view_twist_rad,
                    scale_f64,
                    vp_ref.paper_center,
                );
                let hw = vp_ref.paper_size[0] * 0.5;
                let hh = vp_ref.paper_size[1] * 0.5;
                collector
                    .include_layout_pt([vp_ref.paper_center[0] - hw, vp_ref.paper_center[1] - hh]);
                collector
                    .include_layout_pt([vp_ref.paper_center[0] + hw, vp_ref.paper_center[1] + hh]);
                active_viewports.push((1, vp_ref, proj));
            }
        }

        let enable_vp_cull = active_viewports.len() > 1 || model_entities.len() > 100;
        vp_preps.reserve(active_viewports.len());
        for (vp_id, vp, proj) in &active_viewports {
            let cull_aabb = if enable_vp_cull {
                let clip_poly = valid_viewport_clip_polygon(&vp.clip_polygon);
                let (mut vx0, mut vy0, mut vx1, mut vy1) = if !clip_poly.is_empty() {
                    let mut min_x = f64::INFINITY;
                    let mut min_y = f64::INFINITY;
                    let mut max_x = f64::NEG_INFINITY;
                    let mut max_y = f64::NEG_INFINITY;
                    for &pt in clip_poly {
                        min_x = min_x.min(pt[0]);
                        min_y = min_y.min(pt[1]);
                        max_x = max_x.max(pt[0]);
                        max_y = max_y.max(pt[1]);
                    }
                    (min_x, min_y, max_x, max_y)
                } else {
                    let hw = vp.paper_size[0] * 0.5;
                    let hh = vp.paper_size[1] * 0.5;
                    (
                        vp.paper_center[0] - hw,
                        vp.paper_center[1] - hh,
                        vp.paper_center[0] + hw,
                        vp.paper_center[1] + hh,
                    )
                };
                if vx0.is_finite() && vy0.is_finite() && vx1.is_finite() && vy1.is_finite() {
                    let margin = (vx1 - vx0).abs().max((vy1 - vy0).abs()) * 0.03 + 5.0;
                    vx0 -= margin;
                    vy0 -= margin;
                    vx1 += margin;
                    vy1 += margin;
                    Some([vx0, vy0, vx1, vy1])
                } else {
                    None
                }
            } else {
                None
            };
            let frozen_layers: HashSet<String> = vp
                .frozen_layers
                .iter()
                .map(|s| s.trim().to_ascii_uppercase())
                .collect();
            vp_preps.push(PaperViewportPrep {
                vp_id: *vp_id,
                proj: *proj,
                cull_aabb,
                frozen_layers,
            });
        }
    }

    let mut reduce_stage_us: u64 = 0;
    let use_parallel_stage1 = if effective_threads <= 1 {
        false
    } else if force_parallel_batch_size.is_some() {
        true
    } else {
        let top_entity_count = if layout.is_paper {
            vp_preps
                .len()
                .saturating_mul(model_entities.len())
                .saturating_add(layout.entities.len())
        } else {
            layout.entities.len()
        };
        if top_entity_count > DEFAULT_MICRO_BATCH_SIZE * 2 {
            true
        } else if layout.is_paper {
            vp_preps.len() > 1
                || (!vp_preps.is_empty() && model_entities.iter().any(|e| is_heavy_entity(e, doc)))
                || layout.entities.iter().any(|e| is_heavy_entity(e, doc))
        } else {
            layout.entities.iter().any(|e| is_heavy_entity(e, doc))
        }
    };

    let schedule = if use_parallel_stage1 {
        let batch_size = force_parallel_batch_size.unwrap_or(DEFAULT_MICRO_BATCH_SIZE);
        let sched = WorkUnitSchedule::build(
            doc,
            layout.is_paper,
            vp_preps.len(),
            model_entities,
            &layout.entities,
            batch_size,
        );
        if sched.len() > 1 {
            Some(sched)
        } else {
            None
        }
    } else {
        None
    };

    if let Some(schedule) = schedule {
        let shard_count = schedule.len();
        let wave_size = effective_threads.saturating_mul(256).clamp(512, 4_096);
        let shared_empty_proxy_stubs = Arc::new(RwLock::new(HashSet::new()));
        let mut progress = ReduceProgress::default();
        let mut map_stage_us: u64 = expand_timer.elapsed_us();

        let mut wave_start = 0usize;
        while wave_start < shard_count {
            let wave_end = (wave_start + wave_size).min(shard_count);
            let wave_prefix_hatch = progress.cum_hatch;
            let wave_timer = StageTimer::start();
            let abort_hint = Arc::new(SharedBudgetAbortHint::with_prefix(
                progress.cum_prims,
                progress.cum_analytic,
                progress.cum_blocks,
                progress.cum_chr,
                wave_prefix_hatch,
                max_primitives,
                max_blocks,
            ));
            let wave_indices: Vec<usize> = (wave_start..wave_end).collect();
            let shard_outcomes =
                parallel::par_map_indexed(effective_threads, wave_indices, |_, idx| {
                    if abort_hint.is_aborted() {
                        return ShardOutcome::NeedsReplay;
                    }
                    let unit = schedule.unit_at(idx);
                    let mut local = LayoutCollector::new_shard(
                        max_primitives,
                        max_blocks,
                        include_search,
                        wave_prefix_hatch,
                        Some(Arc::clone(&abort_hint)),
                        Some(Arc::clone(&shared_empty_proxy_stubs)),
                    );
                    let res = execute_work_unit(
                        &unit,
                        doc,
                        layout,
                        model_entities,
                        &vp_preps,
                        layer_index,
                        xclip_noplot_layer_id,
                        ltypes,
                        pat_lib,
                        style_map,
                        fonts,
                        opts,
                        &no_frozen,
                        &mut local,
                    );
                    match res {
                        Ok(()) => {
                            local.flush_abort_hint_remainders();
                            ShardOutcome::Ready(Box::new(local))
                        }
                        Err(_) if local.needs_hatch_replay => ShardOutcome::NeedsHatchReplay,
                        Err(_) => {
                            abort_hint.trigger_abort();
                            ShardOutcome::NeedsReplay
                        }
                    }
                });
            map_stage_us = map_stage_us.saturating_add(wave_timer.elapsed_us());

            let reduce_wave_timer = StageTimer::start();
            reduce_work_unit_wave(
                &mut collector,
                &mut progress,
                &schedule,
                wave_start,
                wave_prefix_hatch,
                shard_outcomes,
                &shared_empty_proxy_stubs,
                doc,
                layout,
                model_entities,
                &vp_preps,
                layer_index,
                xclip_noplot_layer_id,
                ltypes,
                pat_lib,
                style_map,
                fonts,
                opts,
                &no_frozen,
                max_primitives,
                max_blocks,
            )?;
            reduce_stage_us = reduce_stage_us.saturating_add(reduce_wave_timer.elapsed_us());
            wave_start = wave_end;
        }

        if let Some(t) = timings.as_deref_mut() {
            t.expand_map_us = map_stage_us;
            t.shard_count = shard_count;
            t.hatch_replayed_shards = progress.hatch_replayed_shards;
        }
    } else {
        // Sequential direct path: iterate layout/model slices directly without materializing WorkUnits.
        if layout.is_paper {
            for vp_idx in 0..vp_preps.len() {
                if !model_entities.is_empty() {
                    let unit = WorkUnit::PaperViewport {
                        vp_idx,
                        entity_range: 0..model_entities.len(),
                    };
                    execute_work_unit(
                        &unit,
                        doc,
                        layout,
                        model_entities,
                        &vp_preps,
                        layer_index,
                        xclip_noplot_layer_id,
                        ltypes,
                        pat_lib,
                        style_map,
                        fonts,
                        opts,
                        &no_frozen,
                        &mut collector,
                    )?;
                }
            }
            if !layout.entities.is_empty() {
                let unit = WorkUnit::PaperDirect(0..layout.entities.len());
                execute_work_unit(
                    &unit,
                    doc,
                    layout,
                    model_entities,
                    &vp_preps,
                    layer_index,
                    xclip_noplot_layer_id,
                    ltypes,
                    pat_lib,
                    style_map,
                    fonts,
                    opts,
                    &no_frozen,
                    &mut collector,
                )?;
            }
        } else if !layout.entities.is_empty() {
            let unit = WorkUnit::Model(0..layout.entities.len());
            execute_work_unit(
                &unit,
                doc,
                layout,
                model_entities,
                &vp_preps,
                layer_index,
                xclip_noplot_layer_id,
                ltypes,
                pat_lib,
                style_map,
                fonts,
                opts,
                &no_frozen,
                &mut collector,
            )?;
        }
        if let Some(t) = timings.as_deref_mut() {
            t.expand_map_us = expand_timer.elapsed_us();
            t.shard_count = 1;
        }
    }
    let reduce_extents_timer = StageTimer::start();

    let raw_extents = if collector.has_extents {
        [
            collector.min_x,
            collector.min_y,
            collector.max_x,
            collector.max_y,
        ]
    } else if layout.is_paper {
        match (doc.header.pextmin, doc.header.pextmax) {
            (Some(pmin), Some(pmax))
                if pmin[0].is_finite()
                    && pmin[1].is_finite()
                    && pmax[0].is_finite()
                    && pmax[1].is_finite()
                    && pmax[0] > pmin[0]
                    && pmax[1] > pmin[1] =>
            {
                [pmin[0], pmin[1], pmax[0], pmax[1]]
            }
            _ => [0.0, 0.0, 0.0, 0.0],
        }
    } else {
        [0.0, 0.0, 0.0, 0.0]
    };
    let extents = if !layout.is_paper && collector.has_extents {
        compute_outlier_resistant_model_extents(&collector, raw_extents)
    } else {
        raw_extents
    };
    let origin = compute_rte_origin(extents);

    // Promote opaque wide-ribbon hairline centerlines for ribbons narrow enough to suffer
    // sub-pixel MSAA dimming at extents or moderate zoom (`eff_width < layout_span / 250.0`),
    // while keeping broad decorative bands (`>= 0.4%` of layout extents) as pure `TRI0`.
    let layout_span = (extents[2] - extents[0]).max(extents[3] - extents[1]);
    if layout_span.is_finite() && layout_span > 1.0e-6 && !collector.wide_centerlines.is_empty() {
        let thin_ribbon_thresh = layout_span / 250.0;
        let wide_centerlines = std::mem::take(&mut collector.wide_centerlines);
        for cl in wide_centerlines {
            if cl.eff_width < thin_ribbon_thresh
                && collector.total_prims() < collector.max_primitives
            {
                collector.lines.push(cl.line);
            }
        }
    }

    let mut head = XcfSceneHead {
        wcs_extents: extents,
        origin_f64: origin,
        ltscale: doc.header.ltscale as f32,
        ins_units: doc.header.ins_units,
        measurement: doc.header.measurement,
        layout_kind: u8::from(layout.is_paper),
        psltscale: u8::from(doc.header.psltscale),
        bg_hint: 0,
        reserved: [0; 6],
    };
    if encoder_version != 0 {
        head.set_encoder_version(encoder_version);
    }

    if let Some(t) = timings.as_deref_mut() {
        t.reduce_extents_us = reduce_stage_us.saturating_add(reduce_extents_timer.elapsed_us());
    }
    let rte_timer = StageTimer::start();

    // Freeze global monotonic 22-bit `draw_order` across ALL primitives (`LIN0`, `TRI0`, `TXT0`, `IMG0`)
    // BEFORE any `LOD0` / tile partitioning so draw order matches `Compact` mode bit-for-bit.
    let n_lines = collector.lines.len();
    let n_tris = collector.tris.len();
    let n_texts = collector.texts.len();
    let n_images = collector.images.len();
    let total_prims = n_lines + n_tris + n_texts + n_images;

    let use_direct_order = collector.next_order.saturating_sub(1) <= u64::from(MAX_DRAW_ORDER);
    let compressed = if use_direct_order {
        Vec::new()
    } else {
        let mut all_orders = Vec::with_capacity(total_prims);
        all_orders.extend(collector.lines.iter().map(|p| p.raw_order));
        all_orders.extend(collector.tris.iter().map(|p| p.raw_order));
        all_orders.extend(collector.texts.iter().map(|p| p.raw_order));
        all_orders.extend(collector.images.iter().map(|p| p.raw_order));
        compress_draw_orders(&all_orders)
    };

    let mut pool = XcfStringPool::new();
    let (lay_name_off, lay_name_len) = pool
        .push(&layout.name)
        .map_err(|e| VectorizeError::Encode(e.to_string()))?;

    let mut layer_prim_counts = vec![0u32; ordered_layers.len()];

    // Stage 8: Post-`f32` RTE sliver elision. Non-dot lines whose quantized endpoints collapse
    // (`p0 == p1`) are dropped when their entity keeps another drawable primitive or a surviving
    // same-layer line touches the collapsed vertex; truly isolated micro entities keep exactly
    // one longest representative nudged by 1 f32 ULP so it never renders as a fake dot.
    let line_actions = classify_post_f32_line_actions(
        &collector.lines,
        &collector.tris,
        origin,
        collector.entities.len(),
    );

    let mut all_xcf_lines = Vec::with_capacity(n_lines);
    for (i, l) in collector.lines.into_iter().enumerate() {
        let action = line_actions[i];
        if action == LINE_ACTION_DROP {
            continue;
        }
        let p0 = wcs_to_rte(l.p0, origin);
        let mut p1 = wcs_to_rte(l.p1, origin);
        if !rte_pt_finite(p0) || !rte_pt_finite(p1) {
            continue;
        }
        if action == LINE_ACTION_NUDGE {
            let dx = l.p1[0] - l.p0[0];
            let dy = l.p1[1] - l.p0[1];
            if dx.abs() >= dy.abs() {
                p1[0] = nudge_f32_one_ulp(p1[0], dx >= 0.0);
            } else {
                p1[1] = nudge_f32_one_ulp(p1[1], dy >= 0.0);
            }
            // Keep ENT0 entity bounds inclusive of the 1-ULP nudged endpoint.
            if let Some(ent) = collector.entities.get_mut(l.entity_idx as usize) {
                ent.include_pt([origin[0] + f64::from(p1[0]), origin[1] + f64::from(p1[1])]);
            }
        }
        if let Some(c) = layer_prim_counts.get_mut(l.layer_id as usize) {
            *c = c.saturating_add(1);
        }
        let draw_order = if use_direct_order {
            l.raw_order as u32
        } else {
            compressed[i]
        };
        all_xcf_lines.push(XcfLineRecord {
            p0,
            p1,
            rgba: l.rgba,
            layer_id: l.layer_id,
            viewport_id: l.viewport_id,
            lwt_01mm: l.lwt_01mm,
            order_and_flags: pack_order_and_flags(draw_order, l.flags),
            entity_idx: l.entity_idx,
        });
    }

    let mut all_xcf_tris = Vec::with_capacity(n_tris);
    for (i, t) in collector.tris.into_iter().enumerate() {
        let v0 = wcs_to_rte(t.v0, origin);
        let v1 = wcs_to_rte(t.v1, origin);
        let v2 = wcs_to_rte(t.v2, origin);
        if !rte_pt_finite(v0) || !rte_pt_finite(v1) || !rte_pt_finite(v2) {
            continue;
        }
        if let Some(c) = layer_prim_counts.get_mut(t.layer_id as usize) {
            *c = c.saturating_add(1);
        }
        let draw_order = if use_direct_order {
            t.raw_order as u32
        } else {
            compressed[n_lines + i]
        };
        all_xcf_tris.push(XcfTriRecord {
            v0,
            v1,
            v2,
            rgba: t.rgba,
            layer_id: t.layer_id,
            viewport_id: t.viewport_id,
            reserved: 0,
            order_and_flags: pack_order_and_flags(draw_order, t.flags),
            entity_idx: t.entity_idx,
        });
    }

    let mut all_text_items = Vec::with_capacity(n_texts);
    for (i, txt) in collector.texts.into_iter().enumerate() {
        let anchor_rte = wcs_to_rte(txt.anchor, origin);
        let basis_u = [txt.basis_u[0] as f32, txt.basis_u[1] as f32];
        let basis_v = [txt.basis_v[0] as f32, txt.basis_v[1] as f32];
        let advance_units = txt.advance_units as f32;
        if !rte_pt_finite(anchor_rte)
            || !rte_pt_finite(basis_u)
            || !rte_pt_finite(basis_v)
            || !advance_units.is_finite()
        {
            continue;
        }
        if let Some(c) = layer_prim_counts.get_mut(txt.layer_id as usize) {
            *c = c.saturating_add(1);
        }
        let text_flags = if txt.literal_color {
            TEXT_FLAG_LITERAL_COLOR
        } else if txt.is_aci7 {
            TEXT_FLAG_ACI7
        } else {
            0
        };
        let draw_order = if use_direct_order {
            txt.raw_order as u32
        } else {
            compressed[n_lines + n_tris + i]
        };
        all_text_items.push(ResolvedTextItem {
            anchor_rte,
            basis_u,
            basis_v,
            advance_units,
            rgba: txt.rgba,
            layer_id: txt.layer_id,
            viewport_id: txt.viewport_id,
            decor_flags: txt.decor_flags,
            order_and_flags: pack_order_and_flags(draw_order, text_flags),
            text: txt.text,
            font: txt.font,
            entity_idx: txt.entity_idx,
        });
    }

    let mut xcf_viewports = Vec::with_capacity(active_viewports.len());
    let mut xcf_clip_verts: Vec<[f32; 2]> = Vec::new();
    for (vp_id, vp, proj) in &active_viewports {
        let clip_start = xcf_clip_verts.len() as u32;
        let clip_poly = valid_viewport_clip_polygon(&vp.clip_polygon);
        let clip_count = if !clip_poly.is_empty() {
            let mut all_valid = true;
            for &pt in clip_poly {
                let rte = wcs_to_rte(pt, origin);
                if rte_pt_finite(rte) {
                    xcf_clip_verts.push(rte);
                } else {
                    all_valid = false;
                    break;
                }
            }
            if all_valid {
                clip_poly.len() as u32
            } else {
                xcf_clip_verts.truncate(clip_start as usize);
                0
            }
        } else {
            0
        };
        let paper_center_rte = wcs_to_rte(vp.paper_center, origin);
        xcf_viewports.push(XcfViewportRecord {
            model_target_f64: vp.model_target,
            view_dir_f64: vp.view_dir,
            view_center_dcs: vp.view_center_dcs,
            view_twist_rad: vp.view_twist_rad,
            scale_f64: proj.scale_f64,
            paper_center_rte: if rte_pt_finite(paper_center_rte) {
                paper_center_rte
            } else {
                [0.0, 0.0]
            },
            paper_size: [vp.paper_size[0] as f32, vp.paper_size[1] as f32],
            clip_vert_start: if clip_count >= 3 { clip_start } else { 0 },
            clip_vert_count: clip_count,
            viewport_id: *vp_id,
            flags: if clip_count >= 3 { 1 } else { 0 },
            reserved: [0; 6],
        });
    }

    let mut all_xcf_images = Vec::with_capacity(n_images);
    for (i, img) in collector.images.into_iter().enumerate() {
        let origin_rte = wcs_to_rte(img.origin, origin);
        let u_extent = [img.u_extent[0] as f32, img.u_extent[1] as f32];
        let v_extent = [img.v_extent[0] as f32, img.v_extent[1] as f32];
        if !rte_pt_finite(origin_rte) || !rte_pt_finite(u_extent) || !rte_pt_finite(v_extent) {
            continue;
        }
        let (clip_vert_start, clip_vert_count) = if img.clip_polygon.len() >= 3 {
            let start = xcf_clip_verts.len() as u32;
            let mut all_valid = true;
            for &pt in &img.clip_polygon {
                let rte = wcs_to_rte(pt, origin);
                if rte_pt_finite(rte) {
                    xcf_clip_verts.push(rte);
                } else {
                    all_valid = false;
                    break;
                }
            }
            if all_valid {
                (start, img.clip_polygon.len() as u32)
            } else {
                xcf_clip_verts.truncate(start as usize);
                continue;
            }
        } else {
            (0, 0)
        };
        if let Some(c) = layer_prim_counts.get_mut(img.layer_id as usize) {
            *c = c.saturating_add(1);
        }
        let (name_off, name_len) = pool
            .push(&img.name)
            .map_err(|e| VectorizeError::Encode(e.to_string()))?;
        let draw_order = if use_direct_order {
            img.raw_order as u32
        } else {
            compressed[n_lines + n_tris + n_texts + i]
        };
        all_xcf_images.push(XcfImageRecord {
            origin_rte,
            u_extent,
            v_extent,
            asset_hash64: img.asset_hash64,
            clip_vert_start,
            clip_vert_count,
            order_and_flags: pack_order_and_flags(draw_order, img.flags),
            entity_idx: img.entity_idx,
            name_off,
            name_len,
            pixel_width: img.pixel_width,
            pixel_height: img.pixel_height,
            layer_id: img.layer_id,
            viewport_id: img.viewport_id,
            alpha: img.alpha,
        });
    }

    let mut xcf_layers = Vec::with_capacity(ordered_layers.len());
    let mut layer_names = Vec::with_capacity(ordered_layers.len());
    for (idx, lyr) in ordered_layers.iter().enumerate() {
        layer_names.push(lyr.name.clone());
        let (name_off, name_len) = pool
            .push(&lyr.name)
            .map_err(|e| VectorizeError::Encode(e.to_string()))?;
        let (rgba, aci_idx, is_aci7) = match lyr.color {
            CadColor::Aci(a) => (aci_to_rgba(a, 255), a, a == 7),
            CadColor::TrueColor([r, g, b]) => ([r, g, b, 255], 7, false),
            _ => ([255, 255, 255, 255], 7, true),
        };
        let mut flags = 0u16;
        if lyr.visible {
            flags |= LAYER_FLAG_VISIBLE;
        }
        if lyr.frozen {
            flags |= LAYER_FLAG_FROZEN;
        }
        if lyr.locked {
            flags |= LAYER_FLAG_LOCKED;
        }
        if lyr.plottable {
            flags |= LAYER_FLAG_PLOTTABLE;
        }
        if is_aci7 {
            flags |= LAYER_FLAG_ACI7;
        }
        let default_lwt_01mm = match lyr.lineweight {
            CadLineweight::Mm100(v) => v,
            _ => DEFAULT_LWT_01MM,
        };
        xcf_layers.push(XcfLayerRecord {
            name_off,
            name_len,
            prim_count: layer_prim_counts[idx],
            rgba,
            layer_id: idx as u16,
            flags,
            default_lwt_01mm,
            aci_index: aci_idx,
            reserved: [0; 2],
        });
    }

    let all_xcf_entities: Vec<XcfEntityRecord> = collector
        .entities
        .iter()
        .map(|e| {
            let bbox_rte = if e.has_bounds {
                let p0 = wcs_to_rte([e.min_x, e.min_y], origin);
                let p1 = wcs_to_rte([e.max_x, e.max_y], origin);
                if rte_pt_finite(p0) && rte_pt_finite(p1) {
                    [p0[0], p0[1], p1[0], p1[1]]
                } else {
                    [0.0; 4]
                }
            } else {
                [0.0; 4]
            };
            XcfEntityRecord {
                handle: e.handle,
                bbox_rte,
                geom_hash32: e.geom_hash32,
                layer_id: e.layer_id,
                entity_kind: e.entity_kind,
                viewport_id: e.viewport_id,
            }
        })
        .collect();

    let mut all_xcf_analytic = XcfAnalyticChunks::default();
    for arc in collector.arcs {
        let center_rel_f64 = [arc.center_out[0] - origin[0], arc.center_out[1] - origin[1]];
        if center_rel_f64[0].is_finite()
            && center_rel_f64[1].is_finite()
            && arc.radius_out.is_finite()
            && arc.radius_out > 0.0
            && arc.start_angle_rad.is_finite()
            && (0.0..=TAU).contains(&arc.start_angle_rad)
            && arc.sweep_angle_rad.is_finite()
            && arc.sweep_angle_rad != 0.0
            && arc.sweep_angle_rad.abs() <= TAU + 1.0e-12
        {
            all_xcf_analytic.arcs.push(XcfArcRecord {
                center_rel_f64,
                radius_f64: arc.radius_out,
                start_angle_rad: arc.start_angle_rad,
                sweep_angle_rad: arc.sweep_angle_rad,
                entity_idx: arc.entity_idx,
                layer_id: arc.layer_id,
                viewport_id: arc.viewport_id,
                flags: arc.flags,
            });
        }
    }
    for seg in collector.snap_segs {
        let p0_rte = wcs_to_rte(seg.p0, origin);
        let p1_rte = wcs_to_rte(seg.p1, origin);
        if rte_pt_finite(p0_rte) && rte_pt_finite(p1_rte) {
            all_xcf_analytic.segs.push(XcfSnapSegRecord {
                p0_rte,
                p1_rte,
                entity_idx: seg.entity_idx,
                layer_id: seg.layer_id,
                viewport_id: seg.viewport_id,
                flags: 0,
            });
        }
    }
    for ring in collector.rings {
        let b0 = wcs_to_rte([ring.bbox_out[0], ring.bbox_out[1]], origin);
        let b1 = wcs_to_rte([ring.bbox_out[2], ring.bbox_out[3]], origin);
        let c = wcs_to_rte(ring.centroid_out, origin);
        if !rte_pt_finite(b0) || !rte_pt_finite(b1) || !rte_pt_finite(c) {
            continue;
        }
        let bbox_rte = [
            b0[0].min(b1[0]),
            b0[1].min(b1[1]),
            b0[0].max(b1[0]),
            b0[1].max(b1[1]),
        ];
        let loop_start = all_xcf_analytic.ring_loops.len() as u32;
        let mut loop_count = 0u32;
        for lp in ring.loops {
            let v_start = all_xcf_analytic.ring_verts.len() as u32;
            let mut valid_verts = 0u32;
            let mut ok = true;
            for pt in lp {
                let rte = wcs_to_rte(pt, origin);
                if rte_pt_finite(rte) {
                    all_xcf_analytic
                        .ring_verts
                        .push(XcfRingVertex { pos_rte: rte });
                    valid_verts += 1;
                } else {
                    ok = false;
                    break;
                }
            }
            if ok && valid_verts >= 3 {
                all_xcf_analytic.ring_loops.push(XcfRingLoop {
                    vert_start: v_start,
                    vert_count: valid_verts,
                });
                loop_count += 1;
            } else {
                all_xcf_analytic.ring_verts.truncate(v_start as usize);
            }
        }
        if loop_count >= 1 {
            all_xcf_analytic.rings.push(XcfRingRecord {
                bbox_rte,
                area_f64: ring.area_f64,
                perimeter_f64: ring.perimeter_f64,
                centroid_rte: c,
                loop_start,
                loop_count,
                entity_idx: ring.entity_idx,
                layer_id: ring.layer_id,
                viewport_id: ring.viewport_id,
                flags: ring.flags,
            });
        }
    }

    let emitted_total_prims =
        all_xcf_lines.len() + all_xcf_tris.len() + all_text_items.len() + all_xcf_images.len();
    let prim_count = u32::try_from(emitted_total_prims).unwrap_or(u32::MAX);

    if let Some(t) = timings.as_deref_mut() {
        t.rte_project_us = rte_timer.elapsed_us();
    }
    let partition_timer = StageTimer::start();

    let (
        primary_mode,
        primary_scene,
        primary_xcf_raw_bytes,
        tiles,
        search_scene,
        search_xcf_raw_bytes,
        sort_encode_us,
        search_encode_us,
    ) = if emitted_total_prims <= opts.progressive_threshold_prims {
        if let Some(t) = timings.as_deref_mut() {
            t.partition_us = partition_timer.elapsed_us();
        }
        let search_runs_ref = &collector.search_runs;
        let layout_name_ref = layout.name.as_str();
        let is_paper = layout.is_paper;
        let layout_flags = if layout_ucsicon_off(doc, layout) {
            LAYOUT_FLAG_UCSICON_OFF
        } else {
            0
        };
        let entity_count = all_xcf_entities.len();

        let build_primary = move || -> Result<(XcfScene, Vec<u8>, u64), VectorizeError> {
            let st = StageTimer::start();
            sort_lines_and_tris_with_threads(
                &mut all_xcf_lines,
                &mut all_xcf_tris,
                effective_threads,
            );
            let mut primary_texts = Vec::with_capacity(all_text_items.len());
            for txt in all_text_items {
                let (text_off, text_len) = pool
                    .push(&txt.text)
                    .map_err(|e| VectorizeError::Encode(e.to_string()))?;
                let (font_off, font_len) = pool
                    .push(&txt.font)
                    .map_err(|e| VectorizeError::Encode(e.to_string()))?;
                primary_texts.push(XcfTextRecord {
                    anchor_rte: txt.anchor_rte,
                    basis_u: txt.basis_u,
                    basis_v: txt.basis_v,
                    rgba: txt.rgba,
                    layer_id: txt.layer_id,
                    viewport_id: txt.viewport_id,
                    decor_flags: txt.decor_flags,
                    order_and_flags: txt.order_and_flags,
                    text_off,
                    text_len,
                    font_off,
                    font_len,
                    entity_idx: txt.entity_idx,
                });
            }
            let primary_scene = XcfScene {
                head,
                strings: pool.into_bytes(),
                layouts: vec![XcfLayoutEntry {
                    extents_f64: extents,
                    name_off: lay_name_off,
                    name_len: lay_name_len,
                    prim_count,
                    layout_id,
                    is_paper: u8::from(is_paper),
                    flags: layout_flags,
                }],
                layers: xcf_layers,
                viewports: xcf_viewports,
                clip_verts: xcf_clip_verts,
                lines: all_xcf_lines,
                tris: all_xcf_tris,
                texts: primary_texts,
                entities: all_xcf_entities,
                images: all_xcf_images,
                tiles: Vec::new(),
                search_runs: Vec::new(),
                char_boxes: Vec::new(),
            };
            let primary_xcf_raw_bytes = primary_scene
                .encode_with_analytic(&all_xcf_analytic, XcfMode::Compact, XcfCompression::Raw)
                .map_err(|e| {
                    VectorizeError::Encode(format!(
                        "failed encoding XCF v1 layout '{layout_name_ref}': {e}"
                    ))
                })?;
            Ok((primary_scene, primary_xcf_raw_bytes, st.elapsed_us()))
        };

        let (primary_res, search_res) = if include_search {
            let remap: Vec<Option<(u8, u32)>> =
                (0..entity_count).map(|i| Some((0u8, i as u32))).collect();
            parallel::par_join(
                effective_threads,
                build_primary,
                || -> Result<(XcfScene, Vec<u8>, u64), VectorizeError> {
                    let st = StageTimer::start();
                    let (sc, bytes) =
                        build_search_index_scene(head, origin, search_runs_ref, &remap)?;
                    Ok((sc, bytes, st.elapsed_us()))
                },
            )
        } else {
            (
                build_primary(),
                Ok((XcfScene::empty_model(), Vec::new(), 0)),
            )
        };
        let (primary_scene, primary_xcf_raw_bytes, sort_encode_us) = primary_res?;
        let (search_scene, search_xcf_raw_bytes, search_encode_us) = search_res?;
        (
            XcfMode::Compact,
            primary_scene,
            primary_xcf_raw_bytes,
            Vec::new(),
            search_scene,
            search_xcf_raw_bytes,
            sort_encode_us,
            search_encode_us,
        )
    } else {
        let mut buckets = partition_progressive_buckets(
            PartitionInput {
                head,
                extents,
                layer_names: &layer_names,
                raw_entities: &collector.entities,
                xcf_entities: all_xcf_entities,
                lines: all_xcf_lines,
                tris: all_xcf_tris,
                texts: all_text_items,
                images: all_xcf_images,
                progressive_threshold_prims: opts.progressive_threshold_prims,
            },
            all_xcf_analytic,
        );
        if let Some(t) = timings.as_deref_mut() {
            t.partition_us = partition_timer.elapsed_us();
        }

        let tile_buckets = std::mem::take(&mut buckets.tile_buckets);
        let grid_order = buckets.grid_order;
        let lod0_text_items = std::mem::take(&mut buckets.lod0_texts);
        let mut lod0_lines = std::mem::take(&mut buckets.lod0_lines);
        let mut lod0_tris = std::mem::take(&mut buckets.lod0_tris);
        let entity_remap = buckets.entity_remap;
        let search_runs_ref = &collector.search_runs;

        struct Lod0Prepared {
            lines: Vec<XcfLineRecord>,
            tris: Vec<XcfTriRecord>,
            texts: Vec<XcfTextRecord>,
            strings: Vec<u8>,
        }

        let build_tiles_and_lod0 = move || {
            let st = StageTimer::start();
            let (tiles_res, lod0_prep_res) = parallel::par_join(
                effective_threads,
                move || {
                    encode_progressive_tile_buckets(
                        head,
                        grid_order,
                        tile_buckets,
                        effective_threads,
                    )
                },
                move || -> Result<Lod0Prepared, VectorizeError> {
                    sort_lines_and_tris_with_threads(
                        &mut lod0_lines,
                        &mut lod0_tris,
                        effective_threads,
                    );
                    let mut primary_texts = Vec::with_capacity(lod0_text_items.len());
                    for txt in lod0_text_items {
                        let (text_off, text_len) = pool
                            .push(&txt.text)
                            .map_err(|e| VectorizeError::Encode(e.to_string()))?;
                        let (font_off, font_len) = pool
                            .push(&txt.font)
                            .map_err(|e| VectorizeError::Encode(e.to_string()))?;
                        primary_texts.push(XcfTextRecord {
                            anchor_rte: txt.anchor_rte,
                            basis_u: txt.basis_u,
                            basis_v: txt.basis_v,
                            rgba: txt.rgba,
                            layer_id: txt.layer_id,
                            viewport_id: txt.viewport_id,
                            decor_flags: txt.decor_flags,
                            order_and_flags: txt.order_and_flags,
                            text_off,
                            text_len,
                            font_off,
                            font_len,
                            entity_idx: txt.entity_idx,
                        });
                    }
                    Ok(Lod0Prepared {
                        lines: lod0_lines,
                        tris: lod0_tris,
                        texts: primary_texts,
                        strings: pool.into_bytes(),
                    })
                },
            );
            (tiles_res, lod0_prep_res, st.elapsed_us())
        };

        let ((tiles_res, lod0_prep_res, tiles_lod0_us), search_res) = if include_search {
            parallel::par_join(
                effective_threads,
                build_tiles_and_lod0,
                || -> Result<(XcfScene, Vec<u8>, u64), VectorizeError> {
                    let st = StageTimer::start();
                    let (sc, bytes) =
                        build_search_index_scene(head, origin, search_runs_ref, &entity_remap)?;
                    Ok((sc, bytes, st.elapsed_us()))
                },
            )
        } else {
            (
                build_tiles_and_lod0(),
                Ok((XcfScene::empty_model(), Vec::new(), 0)),
            )
        };

        let (primary_tile_entries, tiles) = tiles_res?;
        let Lod0Prepared {
            lines: primary_lines,
            tris: primary_tris,
            texts: primary_texts,
            strings,
        } = lod0_prep_res?;
        let (search_scene, search_xcf_raw_bytes, search_encode_us) = search_res?;

        let lod0_final_timer = StageTimer::start();
        let primary_scene = XcfScene {
            head,
            strings,
            layouts: vec![XcfLayoutEntry {
                extents_f64: extents,
                name_off: lay_name_off,
                name_len: lay_name_len,
                prim_count,
                layout_id,
                is_paper: u8::from(layout.is_paper),
                flags: if layout_ucsicon_off(doc, layout) {
                    LAYOUT_FLAG_UCSICON_OFF
                } else {
                    0
                },
            }],
            layers: xcf_layers,
            viewports: xcf_viewports,
            clip_verts: xcf_clip_verts,
            lines: primary_lines,
            tris: primary_tris,
            texts: primary_texts,
            entities: buckets.lod0_entities,
            images: buckets.lod0_images,
            tiles: primary_tile_entries,
            search_runs: Vec::new(),
            char_boxes: Vec::new(),
        };

        let primary_xcf_raw_bytes = primary_scene
            .encode_with_analytic(
                &buckets.lod0_analytic,
                XcfMode::ProgressiveLod0,
                XcfCompression::Raw,
            )
            .map_err(|e| {
                VectorizeError::Encode(format!(
                    "failed encoding XCF v1 layout '{}': {e}",
                    layout.name
                ))
            })?;

        let sort_encode_us = tiles_lod0_us.saturating_add(lod0_final_timer.elapsed_us());
        (
            XcfMode::ProgressiveLod0,
            primary_scene,
            primary_xcf_raw_bytes,
            tiles,
            search_scene,
            search_xcf_raw_bytes,
            sort_encode_us,
            search_encode_us,
        )
    };

    if let Some(t) = timings {
        t.sort_encode_us = sort_encode_us;
        t.search_encode_us = search_encode_us;
    }

    Ok(VectorizedLayoutBundle {
        name: layout.name.clone(),
        is_paper: layout.is_paper,
        primary_mode,
        primary_scene,
        primary_xcf_raw_bytes,
        prim_count,
        tiles,
        search_scene,
        search_xcf_raw_bytes,
        referenced_rasters: collector.referenced_rasters.into_iter().collect(),
    })
}

/// Resolves whether the 2D `$UCSICON` HUD is hidden (`LAYOUT_FLAG_UCSICON_OFF`) for `layout`.
fn layout_ucsicon_off(doc: &CadDocument, layout: &CadLayout) -> bool {
    if let Some(off) = doc
        .layout_meta
        .get(&layout.block_name.to_ascii_uppercase())
        .and_then(|m| m.ucsicon_off)
    {
        return off;
    }
    if let Some(off) = doc
        .layout_meta
        .get(&layout.name.to_ascii_uppercase())
        .and_then(|m| m.ucsicon_off)
    {
        return off;
    }
    if layout.is_paper {
        if let Some(vp1) = layout.entities.iter().find_map(|e| match &e.kind {
            CadEntityKind::Viewport(vp) if vp.id == 1 && vp.status_flags != 0 => Some(vp),
            _ => None,
        }) {
            return (vp1.status_flags & 0x20) == 0;
        }
    }
    (doc.header.ucsicon & 1) == 0
}

struct ProxyStyleOverlay<'a> {
    styles: &'a [xcad_dwg_sandbox::CadTextStyle],
    style_meta: &'a std::collections::BTreeMap<String, xcad_dwg_sandbox::CadTextStyleMeta>,
    style_font_flags:
        &'a std::collections::BTreeMap<String, xcad_dwg_sandbox::CadTextStyleFontFlags>,
    parent: Option<&'a ProxyStyleOverlay<'a>>,
}

struct EmitContext<'a> {
    doc: &'a CadDocument,
    layer_index: &'a HashMap<String, (u16, CadLayer)>,
    xclip_noplot_layer_id: Option<u16>,
    ltypes: &'a LinetypeTable,
    pat_lib: &'a PatLibrary,
    style_map: &'a HashMap<String, &'a xcad_dwg_sandbox::CadTextStyle>,
    fonts: &'a TextFontResources,
    raster_hashes: &'a HashMap<String, u64>,
    is_paper_layout: bool,
    viewport_id: u8,
    projection: Option<ViewportProjection>,
    frozen_layers: &'a HashSet<String>,
    proxy_style_overlay: Option<&'a ProxyStyleOverlay<'a>>,
}

impl<'a> EmitContext<'a> {
    fn lookup_text_style(&self, style_upper: &str) -> Option<&'a xcad_dwg_sandbox::CadTextStyle> {
        let mut cur = self.proxy_style_overlay;
        while let Some(ov) = cur {
            if let Some(st) = ov
                .styles
                .iter()
                .rfind(|s| s.name.eq_ignore_ascii_case(style_upper))
            {
                return Some(st);
            }
            cur = ov.parent;
        }
        self.style_map.get(style_upper).copied()
    }

    fn lookup_style_meta(
        &self,
        style_upper: &str,
    ) -> Option<&'a xcad_dwg_sandbox::CadTextStyleMeta> {
        let mut cur = self.proxy_style_overlay;
        while let Some(ov) = cur {
            if let Some(meta) = ov.style_meta.get(style_upper) {
                return Some(meta);
            }
            cur = ov.parent;
        }
        self.doc.style_meta.get(style_upper)
    }

    fn lookup_style_font_flags(
        &self,
        style_upper: &str,
    ) -> xcad_dwg_sandbox::CadTextStyleFontFlags {
        let mut cur = self.proxy_style_overlay;
        while let Some(ov) = cur {
            if let Some(flags) = ov.style_font_flags.get(style_upper) {
                return *flags;
            }
            cur = ov.parent;
        }
        self.doc
            .style_font_flags
            .get(style_upper)
            .copied()
            .unwrap_or_default()
    }

    fn lookup_style_fixed_height(&self, style_name: &str) -> Option<f64> {
        let key = style_name.trim().to_ascii_uppercase();
        if key.is_empty() {
            return None;
        }
        self.lookup_style_meta(&key)
            .map(|m| m.fixed_height)
            .filter(|&fh| fh.is_finite() && fh > 0.0)
    }

    fn project_pt(&self, p2: [f64; 2], z: f64) -> [f64; 2] {
        if let Some(proj) = self.projection {
            proj.wcs_to_layout([p2[0], p2[1], z])
        } else {
            p2
        }
    }

    fn resolve_layer_and_style<'b>(
        &'b self,
        ent: &'b CadEntity,
        inherited: &'b InheritedProps,
    ) -> Option<(ResolvedStyle, &'b str)> {
        let eff_layer_name = if ent.common.layer.eq_ignore_ascii_case("0")
            && !inherited.layer.eq_ignore_ascii_case("0")
        {
            inherited.layer.as_str()
        } else {
            ent.common.layer.as_str()
        };
        let layer_trimmed = eff_layer_name.trim();
        let layer_key: Cow<'_, str> = if !layer_trimmed.bytes().any(|b| b.is_ascii_lowercase()) {
            Cow::Borrowed(layer_trimmed)
        } else {
            Cow::Owned(layer_trimmed.to_ascii_uppercase())
        };

        if self.frozen_layers.contains(layer_key.as_ref()) {
            return None;
        }

        let (layer_id, layer_rec) = self
            .layer_index
            .get(layer_key.as_ref())
            .or_else(|| self.layer_index.get("0"))
            .map(|(id, l)| (*id, l))?;

        if self.viewport_id > 0 && (layer_rec.frozen || !layer_rec.visible) {
            return None;
        }

        let alpha = if ent.common.alpha_by_block {
            inherited.alpha
        } else {
            ent.common.alpha
        };
        let resolved_color = match ent.common.color {
            CadColor::ByLayer => layer_rec.color,
            CadColor::ByBlock => inherited.color,
            other => other,
        };
        let (rgba, is_aci7) = if ent.common.literal_color {
            match resolved_color {
                CadColor::TrueColor([r, g, b]) => ([r, g, b, alpha], false),
                CadColor::Aci(a) => (aci_to_rgba(a, alpha), false),
                _ => ([255, 255, 255, alpha], false),
            }
        } else {
            match resolved_color {
                CadColor::Aci(a) => (aci_to_rgba(a, alpha), a == 7),
                CadColor::TrueColor([r, g, b]) => ([r, g, b, alpha], false),
                _ => ([255, 255, 255, alpha], true),
            }
        };

        let resolved_lw = match ent.common.lineweight {
            CadLineweight::ByLayer => layer_rec.lineweight,
            CadLineweight::ByBlock => inherited.lineweight,
            other => other,
        };
        let lwt_01mm = match resolved_lw {
            CadLineweight::Mm100(v) => v,
            _ => DEFAULT_LWT_01MM,
        };

        let lt_trimmed = ent.common.linetype.trim();
        let resolved_lt = if lt_trimmed.is_empty() || lt_trimmed.eq_ignore_ascii_case("BYLAYER") {
            layer_rec.linetype.as_str()
        } else if lt_trimmed.eq_ignore_ascii_case("BYBLOCK") {
            inherited.linetype.as_str()
        } else {
            ent.common.linetype.as_str()
        };

        Some((
            ResolvedStyle {
                rgba,
                is_aci7,
                literal_color: ent.common.literal_color,
                lwt_01mm,
                layer_id,
                layer_frozen: layer_rec.frozen,
                layer_visible: layer_rec.visible,
                layer_plottable: layer_rec.plottable,
            },
            resolved_lt,
        ))
    }
}

/// Computes an affine plane `z(x, y) = a * x + b * y + c` passing through 3 WCS points.
/// Falls back to constant `z = p0[2]` when the XY projection is degenerate.
fn affine_z_plane_from_3pts(p0: [f64; 3], p1: [f64; 3], p2: [f64; 3]) -> [f64; 3] {
    let dx1 = p1[0] - p0[0];
    let dy1 = p1[1] - p0[1];
    let dz1 = p1[2] - p0[2];
    let dx2 = p2[0] - p0[0];
    let dy2 = p2[1] - p0[1];
    let dz2 = p2[2] - p0[2];
    let det = dx1 * dy2 - dy1 * dx2;
    if det.is_finite() && det.abs() > 1.0e-18 {
        let a = (dz1 * dy2 - dy1 * dz2) / det;
        let b = (dx1 * dz2 - dz1 * dx2) / det;
        let c = p0[2] - a * p0[0] - b * p0[1];
        if a.is_finite() && b.is_finite() && c.is_finite() {
            return [a, b, c];
        }
    }
    [0.0, 0.0, if p0[2].is_finite() { p0[2] } else { 0.0 }]
}

/// Runs `f` with `out.active_z_plane` set to `z_plane` and `out.deferred_proj` set to
/// `proj.map(|p| (p, z_plane))`, restoring both unconditionally even on early error return.
fn with_entity_plane<F, R>(
    out: &mut LayoutCollector,
    z_plane: [f64; 3],
    proj: Option<ViewportProjection>,
    f: F,
) -> R
where
    F: FnOnce(&mut LayoutCollector) -> R,
{
    let prev_plane = out.active_z_plane;
    let prev_proj = out.deferred_proj;
    out.active_z_plane = z_plane;
    out.deferred_proj = proj.map(|p| (p, z_plane));
    let res = f(out);
    out.active_z_plane = prev_plane;
    out.deferred_proj = prev_proj;
    res
}

fn emit_entity(
    ctx: &EmitContext<'_>,
    ent: &CadEntity,
    xform: Mat3d,
    z_xform: (f64, f64),
    inherited: &InheritedProps,
    depth: usize,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError> {
    if ent.common.invisible || depth > MAX_BLOCK_DEPTH {
        return Ok(());
    }
    let Some((style, resolved_lt_name)) = ctx.resolve_layer_and_style(ent, inherited) else {
        return Ok(());
    };

    let vp_scale = ctx.projection.map(|p| p.scale_f64).unwrap_or(1.0);
    let in_paper_viewport = ctx.projection.is_some();
    let defer_vp = !out.clip_stack.is_empty() && ctx.projection.is_some();
    let total_scale = mat3_max_scale(xform) * vp_scale;
    // Output-space units -> physical mm for world-scale adaptive curve tessellation: Model Space
    // honors `$INSUNITS`; Paper layouts and viewport projections already emit paper millimeters.
    let unit_to_mm = if in_paper_viewport || ctx.is_paper_layout {
        1.0
    } else {
        curves::resolve_insunits_to_mm(ctx.doc.header.ins_units)
    };
    let max_curve_segs: usize = if in_paper_viewport { 64 } else { 256 };
    // Legacy smoothness floor (`16` closed / `4` open steps) stays locked so tiny circles never
    // degrade into visible polygons when zoomed; above it the `0.05 mm` sagitta rule governs.
    let (curve_floor_closed, curve_floor_open): (usize, usize) = (16, 4);
    // Legacy relative sagitta floor (`>= 5e-4 r` Model / `4e-3 r` Paper viewport) caps large radii
    // at the legacy step count so no drawing grows primitive counts versus the previous encoder.
    let curve_rel_floor: f64 = if in_paper_viewport { 4.0e-3 } else { 5.0e-4 };
    let eff_ltscale = compute_effective_ltscale(
        ctx.doc.header.ltscale,
        ent.common.ltscale,
        in_paper_viewport,
        ctx.doc.header.psltscale,
        vp_scale,
    );
    let out_ltscale = if defer_vp {
        eff_ltscale / vp_scale.max(1.0e-9)
    } else {
        eff_ltscale
    };
    let lt_def = ctx.ltypes.get(resolved_lt_name);
    let lt_complex = if ctx.doc.linetype_complex_elements.is_empty() {
        None
    } else {
        ctx.doc
            .linetype_complex_elements
            .get(&resolved_lt_name.trim().to_ascii_uppercase())
            .map(Vec::as_slice)
    };
    let extrusion = ent.common.extrusion;
    let start_ent_len = out.entities.len();

    let to_wcs3 = |pt_wcs: [f64; 3]| -> [f64; 3] {
        let w = xform.transform_point2([pt_wcs[0], pt_wcs[1]]);
        [w[0], w[1], z_xform.0 * pt_wcs[2] + z_xform.1]
    };
    let ocs_z_plane = |elev: f64| -> [f64; 3] {
        let p0 = to_wcs3(ocs_to_wcs([0.0, 0.0, elev], extrusion));
        let p1 = to_wcs3(ocs_to_wcs([1.0, 0.0, elev], extrusion));
        let p2 = to_wcs3(ocs_to_wcs([0.0, 1.0, elev], extrusion));
        affine_z_plane_from_3pts(p0, p1, p2)
    };
    let wcs_const_z_plane = |elev: f64| -> [f64; 3] { [0.0, 0.0, z_xform.0 * elev + z_xform.1] };
    let deferred_proj = if defer_vp { ctx.projection } else { None };

    // WCS 3D point -> Model WCS (if `defer_vp`) or projected output space.
    let to_out_wcs = |pt_wcs: [f64; 3]| -> [f64; 2] {
        let w = to_wcs3(pt_wcs);
        if defer_vp {
            [w[0], w[1]]
        } else {
            ctx.project_pt([w[0], w[1]], w[2])
        }
    };
    // OCS 2D+elev point -> AAA OCS->WCS -> Model WCS (if `defer_vp`) or projected output space.
    let to_out_ocs = |pt_ocs: [f64; 2], elev: f64| -> [f64; 2] {
        let wcs = ocs_to_wcs([pt_ocs[0], pt_ocs[1], elev], extrusion);
        to_out_wcs(wcs)
    };

    match &ent.kind {
        CadEntityKind::Insert {
            block_name,
            ins_pt,
            scale,
            rotation_rad,
            num_cols,
            num_rows,
            col_spacing,
            row_spacing,
            attribs,
        } => {
            if depth >= MAX_BLOCK_DEPTH {
                return Ok(());
            }
            // Skip expanding INSERT subtrees and owned ATTRIBs when INSERT's resolved layer is frozen or off/hidden.
            if style.layer_frozen || !style.layer_visible {
                return Ok(());
            }
            let next_inherited = InheritedProps {
                layer: if ent.common.layer.eq_ignore_ascii_case("0") {
                    inherited.layer.clone()
                } else {
                    ent.common.layer.clone()
                },
                color: match ent.common.color {
                    CadColor::ByBlock => inherited.color,
                    CadColor::ByLayer => {
                        if style.is_aci7 {
                            CadColor::Aci(7)
                        } else {
                            CadColor::TrueColor([style.rgba[0], style.rgba[1], style.rgba[2]])
                        }
                    }
                    c => c,
                },
                alpha: style.rgba[3],
                lineweight: CadLineweight::Mm100(style.lwt_01mm),
                linetype: resolved_lt_name.to_string(),
            };
            if let Some(block) = ctx.doc.blocks.get(block_name).or_else(|| {
                ctx.doc
                    .blocks
                    .values()
                    .find(|b| b.name.eq_ignore_ascii_case(block_name))
            }) {
                let cols = (*num_cols).clamp(1, 1000);
                let rows = (*num_rows).clamp(1, 1000);
                let sx = if scale[0].is_finite() && scale[0].abs() > 1e-9 {
                    scale[0]
                } else {
                    1.0
                };
                let sy = if scale[1].is_finite() && scale[1].abs() > 1e-9 {
                    scale[1]
                } else {
                    1.0
                };
                let sz = if scale[2].is_finite() && scale[2].abs() > 1e-9 {
                    scale[2]
                } else {
                    1.0
                };
                let (sin_r, cos_r) = rotation_rad.sin_cos();

                // Build OCS-to-WCS 2D linear matrix for mirrored/rotated extrusion (e.g. [0, 0, -1]).
                let (ax, ay, az) = arbitrary_axis_basis(extrusion);
                let ocs_m = Mat3d::from_rows([
                    [ax[0], ay[0], ins_pt[2] * az[0]],
                    [ax[1], ay[1], ins_pt[2] * az[1]],
                    [0.0, 0.0, 1.0],
                ]);
                let local_z_scale = sz * if az[2].abs() > 1.0e-9 { az[2] } else { 1.0 };
                let local_z_off = ins_pt[2] * az[2] - block.base_pt[2] * local_z_scale;
                let child_z_xform = (
                    z_xform.0 * local_z_scale,
                    z_xform.1 + z_xform.0 * local_z_off,
                );

                for r in 0..rows {
                    for c in 0..cols {
                        out.record_block_instance()?;
                        let gx = f64::from(c) * col_spacing;
                        let gy = f64::from(r) * row_spacing;
                        let tx = ins_pt[0] + gx * cos_r - gy * sin_r;
                        let ty = ins_pt[1] + gx * sin_r + gy * cos_r;
                        let local_m = ocs_m
                            * Mat3d::from_translation_2d(tx, ty)
                            * Mat3d::from_rotation_2d(*rotation_rad)
                            * Mat3d::from_scale_2d(sx, sy)
                            * Mat3d::from_translation_2d(-block.base_pt[0], -block.base_pt[1]);
                        let child_xform = xform * local_m;
                        let mut pushed_clip = false;
                        if let Some(sf) = ctx.doc.insert_spatial_filters.get(&ent.common.handle) {
                            if sf.clip_enabled {
                                let (eff_boundary, eff_inverted) =
                                    xcad_dwg_sandbox::ir::unwrap_keyhole_spatial_filter(
                                        &sf.boundary,
                                        sf.inverted,
                                    );
                                let world_ins_4x4 = Mat4d::from_mat3d_with_z(
                                    child_xform,
                                    child_z_xform.0,
                                    child_z_xform.1,
                                );
                                if let Some(vol) = ClipVolume::new(
                                    &eff_boundary,
                                    eff_inverted,
                                    &sf.inv_orig_blk_row12,
                                    &sf.to_clip_row12,
                                    world_ins_4x4,
                                ) {
                                    // Emit $XCLIPFRAME border polyline when frame visibility is enabled
                                    // (AutoCAD 2010+ & `ir.rs`):
                                    // 1 = display and plot (route to INSERT's resolved layer);
                                    // 2 = display but do NOT plot (route to visible non-plottable layer).
                                    if ctx.doc.header.xclipframe == 1
                                        || ctx.doc.header.xclipframe == 2
                                    {
                                        let clip_pts = vol.boundary_clip();
                                        let (mut c_min_x, mut c_min_y) =
                                            (f64::INFINITY, f64::INFINITY);
                                        let (mut c_max_x, mut c_max_y) =
                                            (f64::NEG_INFINITY, f64::NEG_INFINITY);
                                        let mut all_clip_finite = !clip_pts.is_empty();
                                        for p in clip_pts {
                                            if !p[0].is_finite()
                                                || !p[1].is_finite()
                                                || p[0].abs() >= 1.0e9
                                                || p[1].abs() >= 1.0e9
                                            {
                                                all_clip_finite = false;
                                                break;
                                            }
                                            c_min_x = c_min_x.min(p[0]);
                                            c_min_y = c_min_y.min(p[1]);
                                            c_max_x = c_max_x.max(p[0]);
                                            c_max_y = c_max_y.max(p[1]);
                                        }
                                        let clip_bounded = all_clip_finite
                                            && (c_max_x - c_min_x) < 1.0e8
                                            && (c_max_y - c_min_y) < 1.0e8;
                                        let frame_pts3 = if clip_bounded {
                                            vol.boundary_wcs3()
                                        } else {
                                            Vec::new()
                                        };
                                        if frame_pts3.len() >= 3
                                            && frame_pts3.iter().all(|p| {
                                                p[0].is_finite()
                                                    && p[1].is_finite()
                                                    && p[2].is_finite()
                                            })
                                        {
                                            let frame_layer_id = if ctx.doc.header.xclipframe == 2
                                                && style.layer_plottable
                                            {
                                                ctx.xclip_noplot_layer_id.unwrap_or(style.layer_id)
                                            } else {
                                                style.layer_id
                                            };
                                            let frame_ent_idx = out.begin_entity(
                                                ent.common.handle,
                                                frame_layer_id,
                                                1,
                                                ctx.viewport_id,
                                            );
                                            let frame_order = out.alloc_order();
                                            let frame_flags = style.line_color_flag();
                                            for i in 0..frame_pts3.len() {
                                                let a3 = frame_pts3[i];
                                                let b3 = frame_pts3[(i + 1) % frame_pts3.len()];
                                                for (t0, t1) in clip_segment_params_wcs3(
                                                    a3,
                                                    b3,
                                                    &out.clip_stack,
                                                ) {
                                                    let q0 = [
                                                        a3[0] + (b3[0] - a3[0]) * t0,
                                                        a3[1] + (b3[1] - a3[1]) * t0,
                                                        a3[2] + (b3[2] - a3[2]) * t0,
                                                    ];
                                                    let q1 = [
                                                        a3[0] + (b3[0] - a3[0]) * t1,
                                                        a3[1] + (b3[1] - a3[1]) * t1,
                                                        a3[2] + (b3[2] - a3[2]) * t1,
                                                    ];
                                                    out.push_line_unclipped(RawLinePrim {
                                                        p0: ctx.project_pt([q0[0], q0[1]], q0[2]),
                                                        p1: ctx.project_pt([q1[0], q1[1]], q1[2]),
                                                        rgba: style.rgba,
                                                        layer_id: frame_layer_id,
                                                        viewport_id: ctx.viewport_id,
                                                        lwt_01mm: style.lwt_01mm,
                                                        raw_order: frame_order,
                                                        flags: frame_flags,
                                                        entity_idx: frame_ent_idx,
                                                    })?;
                                                }
                                            }
                                        }
                                    }
                                    out.clip_stack.push(vol);
                                    pushed_clip = true;
                                }
                            }
                        }
                        let mut cell_res = Ok(());
                        for child in &block.entities {
                            if let Err(err) = emit_entity(
                                ctx,
                                child,
                                child_xform,
                                child_z_xform,
                                &next_inherited,
                                depth + 1,
                                out,
                            ) {
                                cell_res = Err(err);
                                break;
                            }
                        }
                        if pushed_clip {
                            out.clip_stack.pop();
                        }
                        cell_res?;
                    }
                }
            }
            // Owned ATTRIB entities are positioned in the INSERT's enclosing space (`xform`),
            // not the block definition's local space (`child_xform`), while inheriting ByBlock/layer-0 props.
            // Honor `$ATTMODE`: 0 = all off; 1/2 = honor per-entity `invisible` (parsers resolve
            // `ATTRIB` flag 70 bit 0 under mode 1 vs 2 while preserving explicit group 60 invisibility).
            if ctx.doc.header.attmode != 0 {
                for attr in attribs {
                    emit_entity(ctx, attr, xform, z_xform, &next_inherited, depth + 1, out)?;
                }
            }
        }
        CadEntityKind::Line { start, end } => {
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 1, ctx.viewport_id);
            let order = out.alloc_order();
            let w0 = to_wcs3(*start);
            let w1 = to_wcs3(*end);
            if !out.clip_stack.is_empty() && (w0[2] - w1[2]).abs() > 1.0e-9 {
                let p0_w = [w0[0], w0[1]];
                let p1_w = [w1[0], w1[1]];
                let dxy = [p1_w[0] - p0_w[0], p1_w[1] - p0_w[1]];
                let dxy_len_sq = dxy[0] * dxy[0] + dxy[1] * dxy[1];
                let patterned = is_patterned_linetype_with_complex(lt_def, lt_complex, out_ltscale);
                let base_flags = style.line_color_flag()
                    | if patterned {
                        LINE_FLAG_LINETYPE_DASH
                    } else {
                        0
                    };
                let project_3d = |q: [f64; 3]| -> [f64; 2] { ctx.project_pt([q[0], q[1]], q[2]) };

                if dxy_len_sq <= 1.0e-24 {
                    // Vertical 3D line: expand linetype along Z and clip full 3D segment
                    // `[w0[0], w0[1], sz0] -> [w0[0], w0[1], sz1]` without collapsing Z.
                    let expanded = expand_linetype_polyline_with_complex(
                        &[[0.0, w0[2]], [0.0, w1[2]]],
                        lt_def,
                        lt_complex,
                        out_ltscale,
                        false,
                    );
                    for seg in expanded.segments {
                        let flags = base_flags | if seg.is_dot { LINE_FLAG_DOT_POINT } else { 0 };
                        let a3 = [w0[0], w0[1], seg.p0[1]];
                        let b3 = [w0[0], w0[1], seg.p1[1]];
                        for (t0, t1) in clip_segment_params_wcs3(a3, b3, &out.clip_stack) {
                            let q0_w = [a3[0], a3[1], a3[2] + (b3[2] - a3[2]) * t0];
                            let q1_w = [a3[0], a3[1], a3[2] + (b3[2] - a3[2]) * t1];
                            out.push_line_unclipped(RawLinePrim {
                                p0: project_3d(q0_w),
                                p1: project_3d(q1_w),
                                rgba: style.rgba,
                                layer_id: style.layer_id,
                                viewport_id: ctx.viewport_id,
                                lwt_01mm: style.lwt_01mm,
                                raw_order: order,
                                flags,
                                entity_idx,
                            })?;
                        }
                    }
                    if !expanded.texts.is_empty() {
                        let visible_texts: Vec<ComplexTextPlacement> = expanded
                            .texts
                            .iter()
                            .filter(|pl| {
                                out.clip_stack
                                    .iter()
                                    .all(|v| v.keeps_wcs_pt3([w0[0], w0[1], pl.cursor_pos[1]]))
                            })
                            .cloned()
                            .collect();
                        if !visible_texts.is_empty() {
                            let p_z0 = project_3d([w0[0], w0[1], w0[2]]);
                            let p_z1 = project_3d([w0[0], w0[1], w0[2] + 1.0]);
                            let ez = [p_z1[0] - p_z0[0], p_z1[1] - p_z0[1]];
                            let ex = [ez[1], -ez[0]];
                            let map_vert = |p: [f64; 2]| -> [f64; 2] {
                                let base = project_3d([w0[0], w0[1], p[1]]);
                                [base[0] + p[0] * ex[0], base[1] + p[0] * ex[1]]
                            };
                            // Labels are already 3D-clipped against `out.clip_stack` above.
                            let saved_clip = std::mem::take(&mut out.clip_stack);
                            let txt_res = emit_complex_linetype_texts(
                                ctx,
                                &visible_texts,
                                lt_complex,
                                out_ltscale,
                                &map_vert,
                                style,
                                order,
                                entity_idx,
                                out,
                            );
                            out.clip_stack = saved_clip;
                            txt_res?;
                        }
                    }
                    if patterned {
                        for (t0, t1) in clip_segment_params_wcs3(w0, w1, &out.clip_stack) {
                            let q0_w = [w0[0], w0[1], w0[2] + (w1[2] - w0[2]) * t0];
                            let q1_w = [w0[0], w0[1], w0[2] + (w1[2] - w0[2]) * t1];
                            out.push_snap_seg_unclipped(RawSnapSegPrim {
                                p0: project_3d(q0_w),
                                p1: project_3d(q1_w),
                                entity_idx,
                                layer_id: style.layer_id,
                                viewport_id: ctx.viewport_id,
                            })?;
                        }
                    }
                } else {
                    // Sloping 3D line: exact affine plane z(x, y) follows the line's slope so both
                    // 3D segments and embedded complex linetype text labels keep per-point Z.
                    let dz = w1[2] - w0[2];
                    let pa = dxy[0] * dz / dxy_len_sq;
                    let pb = dxy[1] * dz / dxy_len_sq;
                    let pc = w0[2] - pa * p0_w[0] - pb * p0_w[1];
                    let slope_plane = [pa, pb, pc];
                    let z_at_xy = |p: [f64; 2]| -> f64 { pa * p[0] + pb * p[1] + pc };
                    let expanded = expand_linetype_polyline_with_complex(
                        &[p0_w, p1_w],
                        lt_def,
                        lt_complex,
                        out_ltscale,
                        false,
                    );
                    for seg in expanded.segments {
                        let flags = base_flags | if seg.is_dot { LINE_FLAG_DOT_POINT } else { 0 };
                        let a3 = [seg.p0[0], seg.p0[1], z_at_xy(seg.p0)];
                        let b3 = [seg.p1[0], seg.p1[1], z_at_xy(seg.p1)];
                        for (t0, t1) in clip_segment_params_wcs3(a3, b3, &out.clip_stack) {
                            let q0_w = [
                                a3[0] + (b3[0] - a3[0]) * t0,
                                a3[1] + (b3[1] - a3[1]) * t0,
                                a3[2] + (b3[2] - a3[2]) * t0,
                            ];
                            let q1_w = [
                                a3[0] + (b3[0] - a3[0]) * t1,
                                a3[1] + (b3[1] - a3[1]) * t1,
                                a3[2] + (b3[2] - a3[2]) * t1,
                            ];
                            out.push_line_unclipped(RawLinePrim {
                                p0: project_3d(q0_w),
                                p1: project_3d(q1_w),
                                rgba: style.rgba,
                                layer_id: style.layer_id,
                                viewport_id: ctx.viewport_id,
                                lwt_01mm: style.lwt_01mm,
                                raw_order: order,
                                flags,
                                entity_idx,
                            })?;
                        }
                    }
                    if !expanded.texts.is_empty() {
                        with_entity_plane(out, slope_plane, deferred_proj, |out| {
                            emit_complex_linetype_texts(
                                ctx,
                                &expanded.texts,
                                lt_complex,
                                out_ltscale,
                                &|p| p,
                                style,
                                order,
                                entity_idx,
                                out,
                            )
                        })?;
                    }
                    if patterned {
                        for (t0, t1) in clip_segment_params_wcs3(w0, w1, &out.clip_stack) {
                            let q0_w = [w0[0] + dxy[0] * t0, w0[1] + dxy[1] * t0, w0[2] + dz * t0];
                            let q1_w = [w0[0] + dxy[0] * t1, w0[1] + dxy[1] * t1, w0[2] + dz * t1];
                            out.push_snap_seg_unclipped(RawSnapSegPrim {
                                p0: project_3d(q0_w),
                                p1: project_3d(q1_w),
                                entity_idx,
                                layer_id: style.layer_id,
                                viewport_id: ctx.viewport_id,
                            })?;
                        }
                    }
                }
            } else {
                let p0 = to_out_wcs(*start);
                let p1 = to_out_wcs(*end);
                with_entity_plane(out, [0.0, 0.0, w0[2]], deferred_proj, |out| {
                    emit_styled_polyline(
                        ctx,
                        &[p0, p1],
                        lt_def,
                        lt_complex,
                        out_ltscale,
                        false,
                        style,
                        order,
                        entity_idx,
                        out,
                    )
                })?;
            }
        }
        CadEntityKind::LwPolyline {
            closed,
            plinegen,
            elevation,
            const_width,
            vertices,
        } => {
            if vertices.len() < 2 {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 2, ctx.viewport_id);
            let order = out.alloc_order();
            let edge_count = if *closed {
                vertices.len()
            } else {
                vertices.len().saturating_sub(1)
            };
            let map_ocs = |p: [f64; 2]| to_out_ocs(p, *elevation);
            let var_widths = ctx.doc.polyline_vertex_widths.get(&ent.common.handle);
            let has_var_width = var_widths.is_some_and(|vw| {
                vw.iter().take(edge_count).any(|w| {
                    (w[0].is_finite() && w[0] > 1.0e-6) || (w[1].is_finite() && w[1] > 1.0e-6)
                })
            });
            with_entity_plane(out, ocs_z_plane(*elevation), deferred_proj, |out| {
                if const_width.is_finite() && *const_width > 1.0e-6 {
                    let hw = *const_width * 0.5;
                    let mut tri_flags = style.tri_color_flag();
                    if style.rgba[3] < 255 {
                        tri_flags |= TRI_FLAG_TRANSLUCENT;
                    }
                    let ocs_ltscale = eff_ltscale / total_scale.max(1.0e-9);
                    if !is_patterned_linetype_with_complex(lt_def, lt_complex, ocs_ltscale) {
                        // Continuous wide polyline fast path: stream edge-by-edge in O(1) join state
                        // without materializing all tessellated chords or segment quads in memory.
                        let mut emitter = WideRibbonEmitter::new(
                            *closed,
                            hw,
                            style,
                            ctx.viewport_id,
                            order,
                            tri_flags,
                            entity_idx,
                        );
                        for i in 0..edge_count {
                            let edge_pts = tessellate_lwpolyline_edge(
                                vertices[i],
                                vertices[(i + 1) % vertices.len()],
                                total_scale,
                                in_paper_viewport,
                            );
                            for w in edge_pts.windows(2) {
                                emitter.push_segment(w[0], w[1], &map_ocs, out)?;
                            }
                        }
                        emitter.finish(&map_ocs, out)?;
                    } else if *plinegen {
                        let ocs_pts = tessellate_lwpolyline(
                            vertices,
                            *closed,
                            total_scale,
                            in_paper_viewport,
                        );
                        let expanded = expand_linetype_polyline_with_complex(
                            &ocs_pts,
                            lt_def,
                            lt_complex,
                            ocs_ltscale,
                            true,
                        );
                        emit_wide_styled_segments(
                            &expanded.segments,
                            hw,
                            &map_ocs,
                            style,
                            ctx.viewport_id,
                            order,
                            tri_flags,
                            entity_idx,
                            out,
                        )?;
                        if !expanded.texts.is_empty() {
                            emit_complex_linetype_texts(
                                ctx,
                                &expanded.texts,
                                lt_complex,
                                ocs_ltscale,
                                &map_ocs,
                                style,
                                order,
                                entity_idx,
                                out,
                            )?;
                        }
                    } else {
                        let total_ocs_len: f64 = (0..edge_count)
                            .map(|i| {
                                let a = vertices[i];
                                let b = vertices[(i + 1) % vertices.len()];
                                if let Some((_, r, _, theta)) = bulge_arc_params(a, b) {
                                    r * theta.abs()
                                } else {
                                    (b.x - a.x).hypot(b.y - a.y)
                                }
                            })
                            .filter(|d| d.is_finite())
                            .sum();
                        let edge_lt_def = if path_exceeds_dash_period_cap(
                            total_ocs_len,
                            lt_def,
                            lt_complex,
                            ocs_ltscale,
                        ) {
                            None
                        } else {
                            lt_def
                        };
                        let mut ltype_text_budget = LinetypeTextBudget::default();
                        for i in 0..edge_count {
                            let edge_pts = tessellate_lwpolyline_edge(
                                vertices[i],
                                vertices[(i + 1) % vertices.len()],
                                total_scale,
                                in_paper_viewport,
                            );
                            let is_curved_edge = edge_pts.len() > 2;
                            let expanded = expand_linetype_polyline_with_complex_budget(
                                &edge_pts,
                                edge_lt_def,
                                lt_complex,
                                ocs_ltscale,
                                is_curved_edge,
                                &mut ltype_text_budget,
                            );
                            emit_wide_styled_segments(
                                &expanded.segments,
                                hw,
                                &map_ocs,
                                style,
                                ctx.viewport_id,
                                order,
                                tri_flags,
                                entity_idx,
                                out,
                            )?;
                            if !expanded.texts.is_empty() {
                                emit_complex_linetype_texts(
                                    ctx,
                                    &expanded.texts,
                                    lt_complex,
                                    ocs_ltscale,
                                    &map_ocs,
                                    style,
                                    order,
                                    entity_idx,
                                    out,
                                )?;
                            }
                        }
                    }
                    // Emit logical centerline snap geometry into ARC0 / SEG0 while keeping LIN0 empty!
                    for i in 0..edge_count {
                        let a = vertices[i];
                        let b = vertices[(i + 1) % vertices.len()];
                        if let Some((c, r, start_a, theta)) = bulge_arc_params(a, b) {
                            if let Some(arc) = extract_conformal_arc(
                                c,
                                [1.0, 0.0],
                                [0.0, 1.0],
                                r,
                                start_a,
                                theta,
                                false,
                                &map_ocs,
                            ) {
                                if out.push_arc(RawArcPrim {
                                    center_out: arc.center_out,
                                    radius_out: arc.radius_out,
                                    start_angle_rad: arc.start_angle_rad,
                                    sweep_angle_rad: arc.sweep_angle_rad,
                                    entity_idx,
                                    layer_id: style.layer_id,
                                    viewport_id: ctx.viewport_id,
                                    flags: 0,
                                })? {
                                    continue;
                                }
                            }
                        }
                        let edge_pts =
                            tessellate_lwpolyline_edge(a, b, total_scale, in_paper_viewport);
                        for w in edge_pts.windows(2) {
                            out.push_snap_seg(RawSnapSegPrim {
                                p0: map_ocs(w[0]),
                                p1: map_ocs(w[1]),
                                entity_idx,
                                layer_id: style.layer_id,
                                viewport_id: ctx.viewport_id,
                            })?;
                        }
                    }
                } else if has_var_width {
                    let vw = var_widths.map(Vec::as_slice).unwrap_or(&[]);
                    let mut tri_flags = style.tri_color_flag();
                    if style.rgba[3] < 255 {
                        tri_flags |= TRI_FLAG_TRANSLUCENT;
                    }
                    let ocs_ltscale = eff_ltscale / total_scale.max(1.0e-9);
                    let patterned =
                        is_patterned_linetype_with_complex(lt_def, lt_complex, ocs_ltscale);
                    let edge_width_pair = |idx: usize| -> (f64, f64) {
                        let pair = vw.get(idx).copied().unwrap_or([0.0, 0.0]);
                        let w0 = if pair[0].is_finite() && pair[0] > 0.0 {
                            pair[0]
                        } else {
                            0.0
                        };
                        let w1 = if pair[1].is_finite() && pair[1] > 0.0 {
                            pair[1]
                        } else {
                            0.0
                        };
                        (w0, w1)
                    };
                    // Emit logical centerline snap geometry into ARC0 / SEG0 first so zero-width
                    // bulged chords receive exact `LINE_FLAG_ARC_TESSELLATION` when ARC0 was emitted.
                    let mut edge_extra_flags: Vec<u8> = vec![0u8; edge_count];
                    for (i, flag_slot) in edge_extra_flags.iter_mut().enumerate() {
                        let a = vertices[i];
                        let b = vertices[(i + 1) % vertices.len()];
                        if let Some((c, r, start_a, theta)) = bulge_arc_params(a, b) {
                            if let Some(arc) = extract_conformal_arc(
                                c,
                                [1.0, 0.0],
                                [0.0, 1.0],
                                r,
                                start_a,
                                theta,
                                false,
                                &map_ocs,
                            ) {
                                if out.push_arc(RawArcPrim {
                                    center_out: arc.center_out,
                                    radius_out: arc.radius_out,
                                    start_angle_rad: arc.start_angle_rad,
                                    sweep_angle_rad: arc.sweep_angle_rad,
                                    entity_idx,
                                    layer_id: style.layer_id,
                                    viewport_id: ctx.viewport_id,
                                    flags: 0,
                                })? {
                                    *flag_slot = LINE_FLAG_ARC_TESSELLATION;
                                    continue;
                                }
                            }
                        }
                        let edge_pts =
                            tessellate_lwpolyline_edge(a, b, total_scale, in_paper_viewport);
                        for w in edge_pts.windows(2) {
                            out.push_snap_seg(RawSnapSegPrim {
                                p0: map_ocs(w[0]),
                                p1: map_ocs(w[1]),
                                entity_idx,
                                layer_id: style.layer_id,
                                viewport_id: ctx.viewport_id,
                            })?;
                        }
                    }

                    let chord_budget = out.remaining_prim_budget();
                    if !patterned {
                        // Continuous variable-width polyline: collect across all edges bounded by
                        // remaining primitive budget so inner corners trim and outer corners receive
                        // bevel joins without unbounded pre-allocation.
                        let mut chord_tracker = TransientChordTracker::new(out.abort_hint.clone());
                        let mut chords: Vec<VarWidthChord> = Vec::new();
                        let mut s_cursor = 0.0f64;
                        for (i, &eflag) in edge_extra_flags.iter().enumerate() {
                            let edge_pts = tessellate_lwpolyline_edge(
                                vertices[i],
                                vertices[(i + 1) % vertices.len()],
                                total_scale,
                                in_paper_viewport,
                            );
                            let (w0, w1) = edge_width_pair(i);
                            s_cursor = push_edge_var_width_chords(
                                &edge_pts,
                                w0,
                                w1,
                                s_cursor,
                                eflag,
                                chord_budget,
                                &mut chords,
                                &mut chord_tracker,
                            )?;
                        }
                        out.record_prim_demand(chords.len());
                        if s_cursor > 1.0e-12 {
                            let single = [StyledSpan {
                                s0: 0.0,
                                s1: s_cursor,
                                is_dot: false,
                            }];
                            emit_var_width_chords_with_spans(
                                &chords,
                                &single,
                                false,
                                *closed,
                                &map_ocs,
                                style,
                                ctx.viewport_id,
                                order,
                                tri_flags,
                                entity_idx,
                                out,
                            )?;
                        }
                    } else if *plinegen {
                        let mut chord_tracker = TransientChordTracker::new(out.abort_hint.clone());
                        let mut full_pts: Vec<[f64; 2]> =
                            Vec::with_capacity(vertices.len().min(chord_budget.saturating_add(1)));
                        let mut chords: Vec<VarWidthChord> = Vec::new();
                        let mut s_cursor = 0.0f64;
                        for (i, &eflag) in edge_extra_flags.iter().enumerate() {
                            let edge_pts = tessellate_lwpolyline_edge(
                                vertices[i],
                                vertices[(i + 1) % vertices.len()],
                                total_scale,
                                in_paper_viewport,
                            );
                            let (w0, w1) = edge_width_pair(i);
                            s_cursor = push_edge_var_width_chords(
                                &edge_pts,
                                w0,
                                w1,
                                s_cursor,
                                eflag,
                                chord_budget,
                                &mut chords,
                                &mut chord_tracker,
                            )?;
                            let skip = usize::from(i > 0);
                            full_pts.extend_from_slice(&edge_pts[skip..]);
                        }
                        out.record_prim_demand(chords.len());
                        let expanded =
                            expand_linetype_path_spans(&full_pts, lt_def, lt_complex, ocs_ltscale);
                        emit_var_width_chords_with_spans(
                            &chords,
                            &expanded.spans,
                            true,
                            false,
                            &map_ocs,
                            style,
                            ctx.viewport_id,
                            order,
                            tri_flags,
                            entity_idx,
                            out,
                        )?;
                        if !expanded.texts.is_empty() {
                            emit_complex_linetype_texts(
                                ctx,
                                &expanded.texts,
                                lt_complex,
                                ocs_ltscale,
                                &map_ocs,
                                style,
                                order,
                                entity_idx,
                                out,
                            )?;
                        }
                    } else {
                        let total_ocs_len: f64 = (0..edge_extra_flags.len())
                            .map(|i| {
                                let a = vertices[i];
                                let b = vertices[(i + 1) % vertices.len()];
                                if let Some((_, r, _, theta)) = bulge_arc_params(a, b) {
                                    r * theta.abs()
                                } else {
                                    (b.x - a.x).hypot(b.y - a.y)
                                }
                            })
                            .filter(|d| d.is_finite())
                            .sum();
                        let edge_lt_def = if path_exceeds_dash_period_cap(
                            total_ocs_len,
                            lt_def,
                            lt_complex,
                            ocs_ltscale,
                        ) {
                            None
                        } else {
                            lt_def
                        };
                        let mut ltype_text_budget = LinetypeTextBudget::default();
                        for (i, &eflag) in edge_extra_flags.iter().enumerate() {
                            let edge_pts = tessellate_lwpolyline_edge(
                                vertices[i],
                                vertices[(i + 1) % vertices.len()],
                                total_scale,
                                in_paper_viewport,
                            );
                            let (w0, w1) = edge_width_pair(i);
                            let edge_budget = out.remaining_prim_budget();
                            let mut chord_tracker =
                                TransientChordTracker::new(out.abort_hint.clone());
                            let mut chords = Vec::with_capacity(
                                edge_pts.len().saturating_sub(1).min(edge_budget),
                            );
                            let total_len = push_edge_var_width_chords(
                                &edge_pts,
                                w0,
                                w1,
                                0.0,
                                eflag,
                                edge_budget,
                                &mut chords,
                                &mut chord_tracker,
                            )?;
                            out.record_prim_demand(chords.len());
                            if total_len <= 1.0e-12 {
                                continue;
                            }
                            let expanded = expand_linetype_path_spans_with_budget(
                                &edge_pts,
                                edge_lt_def,
                                lt_complex,
                                ocs_ltscale,
                                &mut ltype_text_budget,
                            );
                            emit_var_width_chords_with_spans(
                                &chords,
                                &expanded.spans,
                                true,
                                false,
                                &map_ocs,
                                style,
                                ctx.viewport_id,
                                order,
                                tri_flags,
                                entity_idx,
                                out,
                            )?;
                            if !expanded.texts.is_empty() {
                                emit_complex_linetype_texts(
                                    ctx,
                                    &expanded.texts,
                                    lt_complex,
                                    ocs_ltscale,
                                    &map_ocs,
                                    style,
                                    order,
                                    entity_idx,
                                    out,
                                )?;
                            }
                        }
                    }
                } else if *plinegen
                    && is_patterned_linetype_with_complex(lt_def, lt_complex, out_ltscale)
                {
                    let mut full_pts = Vec::with_capacity(vertices.len());
                    for i in 0..edge_count {
                        let a = vertices[i];
                        let b = vertices[(i + 1) % vertices.len()];
                        let edge_pts =
                            tessellate_lwpolyline_edge(a, b, total_scale, in_paper_viewport);
                        let start_idx = usize::from(i > 0);
                        for p in edge_pts.iter().skip(start_idx) {
                            full_pts.push(map_ocs(*p));
                        }
                        if let Some((c, r, start_a, theta)) = bulge_arc_params(a, b) {
                            if let Some(arc) = extract_conformal_arc(
                                c,
                                [1.0, 0.0],
                                [0.0, 1.0],
                                r,
                                start_a,
                                theta,
                                false,
                                &map_ocs,
                            ) {
                                if out.push_arc(RawArcPrim {
                                    center_out: arc.center_out,
                                    radius_out: arc.radius_out,
                                    start_angle_rad: arc.start_angle_rad,
                                    sweep_angle_rad: arc.sweep_angle_rad,
                                    entity_idx,
                                    layer_id: style.layer_id,
                                    viewport_id: ctx.viewport_id,
                                    flags: 0,
                                })? {
                                    continue;
                                }
                            }
                        }
                        for w in edge_pts.windows(2) {
                            out.push_snap_seg(RawSnapSegPrim {
                                p0: map_ocs(w[0]),
                                p1: map_ocs(w[1]),
                                entity_idx,
                                layer_id: style.layer_id,
                                viewport_id: ctx.viewport_id,
                            })?;
                        }
                    }
                    emit_styled_polyline_with_flags(
                        ctx,
                        &full_pts,
                        lt_def,
                        lt_complex,
                        out_ltscale,
                        true,
                        style,
                        order,
                        0,
                        false,
                        entity_idx,
                        out,
                    )?;
                } else {
                    // `PLINEGEN == 0` or continuous linetype: emit per CAD edge so conformal bulge chords
                    // receive `LINE_FLAG_ARC_TESSELLATION` while straight edges keep exact snap semantics.
                    // Enforce the whole-polyline `2000`-period dash cap before looping per edge.
                    let edge_lt_def = if lt_def.is_some() {
                        let total_out_len: f64 = (0..edge_count)
                            .map(|i| {
                                let a = vertices[i];
                                let b = vertices[(i + 1) % vertices.len()];
                                let p0 = map_ocs([a.x, a.y]);
                                let p1 = map_ocs([b.x, b.y]);
                                let approx_arc =
                                    |q0: [f64; 2], qm: [f64; 2], q1: [f64; 2]| -> f64 {
                                        let c = (q1[0] - q0[0]).hypot(q1[1] - q0[1]);
                                        let mx = 0.5 * (q0[0] + q1[0]);
                                        let my = 0.5 * (q0[1] + q1[1]);
                                        let s = (qm[0] - mx).hypot(qm[1] - my);
                                        (c * c + (16.0 / 3.0) * s * s).sqrt()
                                    };
                                if let Some((c, r, start_a, theta)) = bulge_arc_params(a, b) {
                                    let arc_pt = |ang: f64| {
                                        map_ocs([c[0] + r * ang.cos(), c[1] + r * ang.sin()])
                                    };
                                    let pm = arc_pt(start_a + 0.5 * theta);
                                    if theta.abs() > core::f64::consts::PI {
                                        let pq1 = arc_pt(start_a + 0.25 * theta);
                                        let pq3 = arc_pt(start_a + 0.75 * theta);
                                        approx_arc(p0, pq1, pm) + approx_arc(pm, pq3, p1)
                                    } else {
                                        approx_arc(p0, pm, p1)
                                    }
                                } else {
                                    (p1[0] - p0[0]).hypot(p1[1] - p0[1])
                                }
                            })
                            .filter(|d| d.is_finite())
                            .sum();
                        if path_exceeds_dash_period_cap(
                            total_out_len,
                            lt_def,
                            lt_complex,
                            out_ltscale,
                        ) {
                            None
                        } else {
                            lt_def
                        }
                    } else {
                        None
                    };
                    let mut ltype_text_budget = LinetypeTextBudget::default();
                    for i in 0..edge_count {
                        let a = vertices[i];
                        let b = vertices[(i + 1) % vertices.len()];
                        let mut extra_flags = 0u8;
                        let mut had_conformal_arc = false;
                        if let Some((c, r, start_a, theta)) = bulge_arc_params(a, b) {
                            if let Some(arc) = extract_conformal_arc(
                                c,
                                [1.0, 0.0],
                                [0.0, 1.0],
                                r,
                                start_a,
                                theta,
                                false,
                                &map_ocs,
                            ) {
                                had_conformal_arc = true;
                                if out.push_arc(RawArcPrim {
                                    center_out: arc.center_out,
                                    radius_out: arc.radius_out,
                                    start_angle_rad: arc.start_angle_rad,
                                    sweep_angle_rad: arc.sweep_angle_rad,
                                    entity_idx,
                                    layer_id: style.layer_id,
                                    viewport_id: ctx.viewport_id,
                                    flags: 0,
                                })? {
                                    extra_flags = LINE_FLAG_ARC_TESSELLATION;
                                }
                            }
                        }
                        let edge_pts: Vec<[f64; 2]> =
                            tessellate_lwpolyline_edge(a, b, total_scale, in_paper_viewport)
                                .into_iter()
                                .map(&map_ocs)
                                .collect();
                        let fallback_seg0 =
                            had_conformal_arc && extra_flags == 0 && !out.clip_stack.is_empty();
                        if fallback_seg0 {
                            for w in edge_pts.windows(2) {
                                out.push_snap_seg(RawSnapSegPrim {
                                    p0: w[0],
                                    p1: w[1],
                                    entity_idx,
                                    layer_id: style.layer_id,
                                    viewport_id: ctx.viewport_id,
                                })?;
                            }
                        }
                        let is_curved_edge = edge_pts.len() > 2;
                        emit_styled_polyline_with_flags_and_budget(
                            ctx,
                            &edge_pts,
                            edge_lt_def,
                            lt_complex,
                            out_ltscale,
                            is_curved_edge,
                            style,
                            order,
                            extra_flags,
                            extra_flags == 0 && !fallback_seg0,
                            entity_idx,
                            &mut ltype_text_budget,
                            out,
                        )?;
                    }
                }
                if *closed && vertices.len() >= 2 {
                    let tess_out: Vec<[f64; 2]> =
                        tessellate_lwpolyline(vertices, true, total_scale, in_paper_viewport)
                            .into_iter()
                            .map(&map_ocs)
                            .collect();
                    let ring_loop = clean_closed_loop(&tess_out);
                    if let Some((area_f64, perimeter_f64, centroid_out, bbox_out)) =
                        closed_lwpolyline_metrics(vertices, &ring_loop, &map_ocs)
                    {
                        out.push_ring(RawRingPrim {
                            bbox_out,
                            area_f64,
                            perimeter_f64,
                            centroid_out,
                            loops: vec![ring_loop],
                            entity_idx,
                            layer_id: style.layer_id,
                            viewport_id: ctx.viewport_id,
                            flags: 0,
                        })?;
                    }
                }
                Ok::<(), VectorizeError>(())
            })?;
        }
        CadEntityKind::Circle { center, radius } => {
            if *radius <= 1.0e-9 {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 3, ctx.viewport_id);
            let order = out.alloc_order();
            let map_ocs = |p: [f64; 2]| to_out_ocs(p, center[2]);
            with_entity_plane(out, ocs_z_plane(center[2]), deferred_proj, |out| {
                let hc = out.project_deferred(map_ocs([center[0], center[1]]));
                let hu = out.project_deferred(map_ocs([center[0] + *radius, center[1]]));
                let hv = out.project_deferred(map_ocs([center[0], center[1] + *radius]));
                if let Some(meta) = out.entities.get_mut(entity_idx as usize) {
                    meta.mix_bytes(b"CIR");
                    for v in [hc[0], hc[1], hu[0], hu[1], hv[0], hv[1]] {
                        meta.mix_f64(v);
                    }
                }
                let conformal = extract_conformal_arc(
                    [center[0], center[1]],
                    [1.0, 0.0],
                    [0.0, 1.0],
                    *radius,
                    0.0,
                    TAU,
                    true,
                    &map_ocs,
                );
                let extra_flags = if let Some(arc) = conformal {
                    if out.push_arc(RawArcPrim {
                        center_out: arc.center_out,
                        radius_out: arc.radius_out,
                        start_angle_rad: arc.start_angle_rad,
                        sweep_angle_rad: arc.sweep_angle_rad,
                        entity_idx,
                        layer_id: style.layer_id,
                        viewport_id: ctx.viewport_id,
                        flags: ARC_FLAG_FULL_CIRCLE,
                    })? {
                        LINE_FLAG_ARC_TESSELLATION
                    } else {
                        0
                    }
                } else {
                    0
                };
                let partial_clip =
                    conformal.is_some() && extra_flags == 0 && !out.clip_stack.is_empty();
                let mut segs = curves::adaptive_arc_segments(
                    *radius * total_scale,
                    TAU,
                    true,
                    unit_to_mm,
                    max_curve_segs,
                    curve_floor_closed,
                    curve_rel_floor,
                );
                if partial_clip {
                    segs = curves::lift_partial_clip_steps(segs, TAU);
                }
                let pts = curves::tessellate_arc_n([center[0], center[1]], *radius, 0.0, TAU, segs);
                let projected: Vec<[f64; 2]> = pts.into_iter().map(map_ocs).collect();
                let fallback_seg0 = partial_clip;
                if fallback_seg0 {
                    for w in projected.windows(2) {
                        out.push_snap_seg(RawSnapSegPrim {
                            p0: w[0],
                            p1: w[1],
                            entity_idx,
                            layer_id: style.layer_id,
                            viewport_id: ctx.viewport_id,
                        })?;
                    }
                }
                let ring_loop = clean_closed_loop(&projected);
                if ring_loop.len() >= 3 {
                    let c_out = map_ocs([center[0], center[1]]);
                    let (area_f64, perimeter_f64, bbox_out) = if let Some(arc) = conformal {
                        (
                            std::f64::consts::PI * arc.radius_out * arc.radius_out,
                            TAU * arc.radius_out,
                            [
                                arc.center_out[0] - arc.radius_out,
                                arc.center_out[1] - arc.radius_out,
                                arc.center_out[0] + arc.radius_out,
                                arc.center_out[1] + arc.radius_out,
                            ],
                        )
                    } else {
                        let p_u = map_ocs([center[0] + *radius, center[1]]);
                        let p_v = map_ocs([center[0], center[1] + *radius]);
                        let u = [p_u[0] - c_out[0], p_u[1] - c_out[1]];
                        let v = [p_v[0] - c_out[0], p_v[1] - c_out[1]];
                        let (a, p) = ellipse_area_and_perimeter(u, v);
                        let (_, _, _, b) = crate::analytic::loop_metrics(&ring_loop);
                        (a, p, b)
                    };
                    if area_f64 > 1.0e-12 {
                        out.push_ring(RawRingPrim {
                            bbox_out,
                            area_f64,
                            perimeter_f64,
                            centroid_out: c_out,
                            loops: vec![ring_loop],
                            entity_idx,
                            layer_id: style.layer_id,
                            viewport_id: ctx.viewport_id,
                            flags: 0,
                        })?;
                    }
                }
                emit_styled_polyline_with_flags(
                    ctx,
                    &projected,
                    lt_def,
                    lt_complex,
                    out_ltscale,
                    true,
                    style,
                    order,
                    extra_flags,
                    extra_flags == 0 && !fallback_seg0,
                    entity_idx,
                    out,
                )
            })?;
        }
        CadEntityKind::Arc {
            center,
            radius,
            start_angle_rad,
            end_angle_rad,
        } => {
            if *radius <= 1.0e-9 {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 4, ctx.viewport_id);
            let order = out.alloc_order();
            let mut sweep = end_angle_rad - start_angle_rad;
            if sweep <= 0.0 {
                sweep += TAU;
            }
            let map_ocs = |p: [f64; 2]| to_out_ocs(p, center[2]);
            with_entity_plane(out, ocs_z_plane(center[2]), deferred_proj, |out| {
                let hc = out.project_deferred(map_ocs([center[0], center[1]]));
                let hu = out.project_deferred(map_ocs([center[0] + *radius, center[1]]));
                let hv = out.project_deferred(map_ocs([center[0], center[1] + *radius]));
                if let Some(meta) = out.entities.get_mut(entity_idx as usize) {
                    meta.mix_bytes(b"ARC");
                    for v in [
                        hc[0],
                        hc[1],
                        hu[0],
                        hu[1],
                        hv[0],
                        hv[1],
                        *start_angle_rad,
                        sweep,
                    ] {
                        meta.mix_f64(v);
                    }
                }
                let conformal = extract_conformal_arc(
                    [center[0], center[1]],
                    [1.0, 0.0],
                    [0.0, 1.0],
                    *radius,
                    *start_angle_rad,
                    sweep,
                    false,
                    &map_ocs,
                );
                let extra_flags = if let Some(arc) = conformal {
                    if out.push_arc(RawArcPrim {
                        center_out: arc.center_out,
                        radius_out: arc.radius_out,
                        start_angle_rad: arc.start_angle_rad,
                        sweep_angle_rad: arc.sweep_angle_rad,
                        entity_idx,
                        layer_id: style.layer_id,
                        viewport_id: ctx.viewport_id,
                        flags: 0,
                    })? {
                        LINE_FLAG_ARC_TESSELLATION
                    } else {
                        0
                    }
                } else {
                    0
                };
                let partial_clip =
                    conformal.is_some() && extra_flags == 0 && !out.clip_stack.is_empty();
                let mut segs = curves::adaptive_arc_segments(
                    *radius * total_scale,
                    sweep,
                    false,
                    unit_to_mm,
                    max_curve_segs,
                    curve_floor_open,
                    curve_rel_floor,
                );
                if partial_clip {
                    segs = curves::lift_partial_clip_steps(segs, sweep);
                }
                let pts = curves::tessellate_arc_n(
                    [center[0], center[1]],
                    *radius,
                    *start_angle_rad,
                    sweep,
                    segs,
                );
                let projected: Vec<[f64; 2]> = pts.into_iter().map(map_ocs).collect();
                let fallback_seg0 = partial_clip;
                if fallback_seg0 {
                    for w in projected.windows(2) {
                        out.push_snap_seg(RawSnapSegPrim {
                            p0: w[0],
                            p1: w[1],
                            entity_idx,
                            layer_id: style.layer_id,
                            viewport_id: ctx.viewport_id,
                        })?;
                    }
                }
                emit_styled_polyline_with_flags(
                    ctx,
                    &projected,
                    lt_def,
                    lt_complex,
                    out_ltscale,
                    true,
                    style,
                    order,
                    extra_flags,
                    extra_flags == 0 && !fallback_seg0,
                    entity_idx,
                    out,
                )
            })?;
        }
        CadEntityKind::Ellipse {
            center,
            major_axis,
            axis_ratio,
            start_param,
            end_param,
        } => {
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 5, ctx.viewport_id);
            let order = out.alloc_order();
            let a = (major_axis[0] * major_axis[0] + major_axis[1] * major_axis[1]).sqrt();
            let mut sweep = end_param - start_param;
            if sweep <= 0.0 {
                sweep += TAU;
            }
            let is_full = sweep >= TAU - 1.0e-6;
            let map_wcs2 = |p: [f64; 2]| to_out_wcs([p[0], p[1], center[2]]);
            with_entity_plane(out, wcs_const_z_plane(center[2]), deferred_proj, |out| {
                let mut had_conformal_arc = false;
                let extra_flags = if a > 1.0e-9 && (axis_ratio.abs() - 1.0).abs() <= 1.0e-6 {
                    let e1 = [major_axis[0] / a, major_axis[1] / a];
                    let e2 = [-e1[1], e1[0]];
                    if let Some(arc) = extract_conformal_arc(
                        [center[0], center[1]],
                        e1,
                        e2,
                        a,
                        *start_param,
                        if is_full { TAU } else { sweep },
                        is_full,
                        &map_wcs2,
                    ) {
                        had_conformal_arc = true;
                        if out.push_arc(RawArcPrim {
                            center_out: arc.center_out,
                            radius_out: arc.radius_out,
                            start_angle_rad: arc.start_angle_rad,
                            sweep_angle_rad: arc.sweep_angle_rad,
                            entity_idx,
                            layer_id: style.layer_id,
                            viewport_id: ctx.viewport_id,
                            flags: if arc.is_full_circle {
                                ARC_FLAG_FULL_CIRCLE
                            } else {
                                0
                            },
                        })? {
                            LINE_FLAG_ARC_TESSELLATION
                        } else {
                            0
                        }
                    } else {
                        0
                    }
                } else {
                    0
                };
                let hc = out.project_deferred(map_wcs2([center[0], center[1]]));
                let hm = out.project_deferred(map_wcs2([
                    center[0] + major_axis[0],
                    center[1] + major_axis[1],
                ]));
                let ellipse_max_r = a.max(a * axis_ratio.abs());
                let ellipse_sweep = if is_full { TAU } else { sweep };
                if let Some(meta) = out.entities.get_mut(entity_idx as usize) {
                    meta.mix_bytes(b"ELL");
                    for v in [
                        hc[0],
                        hc[1],
                        hm[0],
                        hm[1],
                        *axis_ratio,
                        *start_param,
                        ellipse_sweep,
                    ] {
                        meta.mix_f64(v);
                    }
                }
                let mut segs = curves::adaptive_arc_segments(
                    ellipse_max_r * total_scale,
                    ellipse_sweep,
                    is_full,
                    unit_to_mm,
                    max_curve_segs,
                    if is_full {
                        curve_floor_closed
                    } else {
                        curve_floor_open
                    },
                    curve_rel_floor,
                );
                if !out.clip_stack.is_empty() && extra_flags == 0 {
                    segs = curves::lift_partial_clip_steps(segs, ellipse_sweep);
                }
                let pts = curves::tessellate_ellipse_n(
                    [center[0], center[1]],
                    [major_axis[0], major_axis[1]],
                    *axis_ratio,
                    *start_param,
                    ellipse_sweep,
                    segs,
                );
                let projected: Vec<[f64; 2]> = pts.into_iter().map(map_wcs2).collect();
                let fallback_seg0 =
                    had_conformal_arc && extra_flags == 0 && !out.clip_stack.is_empty();
                if fallback_seg0 {
                    for w in projected.windows(2) {
                        out.push_snap_seg(RawSnapSegPrim {
                            p0: w[0],
                            p1: w[1],
                            entity_idx,
                            layer_id: style.layer_id,
                            viewport_id: ctx.viewport_id,
                        })?;
                    }
                }
                if is_full && a > 1.0e-9 && axis_ratio.abs() > 1.0e-9 {
                    let ring_loop = clean_closed_loop(&projected);
                    if ring_loop.len() >= 3 {
                        let c_out = map_wcs2([center[0], center[1]]);
                        let p_u = map_wcs2([center[0] + major_axis[0], center[1] + major_axis[1]]);
                        let minor = [-major_axis[1] * *axis_ratio, major_axis[0] * *axis_ratio];
                        let p_v = map_wcs2([center[0] + minor[0], center[1] + minor[1]]);
                        let u = [p_u[0] - c_out[0], p_u[1] - c_out[1]];
                        let v = [p_v[0] - c_out[0], p_v[1] - c_out[1]];
                        let (area_f64, perimeter_f64) = ellipse_area_and_perimeter(u, v);
                        let (_, _, _, bbox_out) = crate::analytic::loop_metrics(&ring_loop);
                        if area_f64 > 1.0e-12 {
                            out.push_ring(RawRingPrim {
                                bbox_out,
                                area_f64,
                                perimeter_f64,
                                centroid_out: c_out,
                                loops: vec![ring_loop],
                                entity_idx,
                                layer_id: style.layer_id,
                                viewport_id: ctx.viewport_id,
                                flags: 0,
                            })?;
                        }
                    }
                }
                emit_styled_polyline_with_flags(
                    ctx,
                    &projected,
                    lt_def,
                    lt_complex,
                    out_ltscale,
                    true,
                    style,
                    order,
                    extra_flags,
                    extra_flags == 0 && !fallback_seg0,
                    entity_idx,
                    out,
                )
            })?;
        }
        CadEntityKind::Spline {
            degree,
            closed,
            knots,
            control_points,
            fit_points,
        } => {
            // World-scale adaptive spline tessellation with block-local profile/sample cache.
            let Some((local_pts, eps_mm)) = spline_local_points(
                out,
                depth > 0,
                *degree,
                *closed,
                knots,
                control_points,
                fit_points,
                total_scale * unit_to_mm,
            ) else {
                return Ok(());
            };
            if local_pts.len() < 2 {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 6, ctx.viewport_id);
            let order = out.alloc_order();
            let mut projected: Vec<[f64; 2]> = local_pts
                .into_iter()
                .map(|p| to_out_wcs([p[0], p[1], 0.0]))
                .collect();
            if eps_mm > 0.0 && projected.len() > 2 {
                // Physical mm per output unit (deferred viewport output stays in Model WCS).
                let out_mm = unit_to_mm * if defer_vp { vp_scale.max(1.0e-12) } else { 1.0 };
                projected = curves::coalesce_collinear_points(&projected, eps_mm / out_mm);
            }
            with_entity_plane(out, wcs_const_z_plane(0.0), deferred_proj, |out| {
                let mut h_pts: Vec<[f64; 2]> = Vec::new();
                if !control_points.is_empty() {
                    h_pts.extend(
                        control_points
                            .iter()
                            .map(|c| out.project_deferred(to_out_wcs([c[0], c[1], 0.0]))),
                    );
                } else {
                    h_pts.extend(
                        fit_points
                            .iter()
                            .map(|f| out.project_deferred(to_out_wcs([f[0], f[1], 0.0]))),
                    );
                }
                if let Some(meta) = out.entities.get_mut(entity_idx as usize) {
                    meta.mix_bytes(b"SPL");
                    meta.mix_u64(u64::from(*degree));
                    meta.mix_u64(u64::from(*closed));
                    for &k in knots {
                        meta.mix_f64(k);
                    }
                    for p in h_pts {
                        meta.mix_f64(p[0]);
                        meta.mix_f64(p[1]);
                    }
                    for c in control_points {
                        meta.mix_f64(c[3]);
                    }
                }
                emit_styled_polyline(
                    ctx,
                    &projected,
                    lt_def,
                    lt_complex,
                    out_ltscale,
                    true,
                    style,
                    order,
                    entity_idx,
                    out,
                )
            })?;
        }
        CadEntityKind::Solid { elevation, corners } => {
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 7, ctx.viewport_id);
            let order = out.alloc_order();
            let mut flags = style.tri_color_flag();
            if style.rgba[3] < 255 {
                flags |= TRI_FLAG_TRANSLUCENT;
            }
            let w3 = [
                to_wcs3(ocs_to_wcs(
                    [corners[0][0], corners[0][1], *elevation],
                    extrusion,
                )),
                to_wcs3(ocs_to_wcs(
                    [corners[1][0], corners[1][1], *elevation],
                    extrusion,
                )),
                to_wcs3(ocs_to_wcs(
                    [corners[3][0], corners[3][1], *elevation],
                    extrusion,
                )),
                to_wcs3(ocs_to_wcs(
                    [corners[2][0], corners[2][1], *elevation],
                    extrusion,
                )),
            ];
            let xy_area1 = ((w3[1][0] - w3[0][0]) * (w3[2][1] - w3[0][1])
                - (w3[2][0] - w3[0][0]) * (w3[1][1] - w3[0][1]))
                .abs();
            let xy_area2 = ((w3[2][0] - w3[0][0]) * (w3[3][1] - w3[0][1])
                - (w3[3][0] - w3[0][0]) * (w3[2][1] - w3[0][1]))
                .abs();
            if defer_vp && xy_area1 <= 1.0e-12 && xy_area2 <= 1.0e-12 {
                // Vertical / Model-XY-collinear 3D Solid inside a clipped Paper viewport:
                // evaluate visibility in 3D against `out.clip_stack` and project directly to
                // Paper Space so side-elevation walls do not collapse to zero area in Model XY.
                let any_vert_kept = w3
                    .iter()
                    .any(|&p| out.clip_stack.iter().all(|v| v.keeps_wcs_pt3(p)));
                let any_edge_kept = any_vert_kept
                    || (0..4).any(|i| {
                        !clip_segment_params_wcs3(w3[i], w3[(i + 1) % 4], &out.clip_stack)
                            .is_empty()
                    });
                if any_edge_kept {
                    let paper_ring = [
                        ctx.project_pt([w3[0][0], w3[0][1]], w3[0][2]),
                        ctx.project_pt([w3[1][0], w3[1][1]], w3[1][2]),
                        ctx.project_pt([w3[2][0], w3[2][1]], w3[2][2]),
                        ctx.project_pt([w3[3][0], w3[3][1]], w3[3][2]),
                    ];
                    for [v0, v1, v2] in triangulate_single_ring(&paper_ring) {
                        out.push_tri_unclipped(RawTriPrim {
                            v0,
                            v1,
                            v2,
                            rgba: style.rgba,
                            layer_id: style.layer_id,
                            viewport_id: ctx.viewport_id,
                            raw_order: order,
                            flags,
                            entity_idx,
                        })?;
                    }
                }
            } else {
                let ring = [
                    to_out_ocs(corners[0], *elevation),
                    to_out_ocs(corners[1], *elevation),
                    to_out_ocs(corners[3], *elevation),
                    to_out_ocs(corners[2], *elevation),
                ];
                let tris = triangulate_single_ring(&ring);
                with_entity_plane(out, ocs_z_plane(*elevation), deferred_proj, |out| {
                    for [v0, v1, v2] in tris {
                        out.push_tri(RawTriPrim {
                            v0,
                            v1,
                            v2,
                            rgba: style.rgba,
                            layer_id: style.layer_id,
                            viewport_id: ctx.viewport_id,
                            raw_order: order,
                            flags,
                            entity_idx,
                        })?;
                    }
                    Ok::<(), VectorizeError>(())
                })?;
            }
        }
        CadEntityKind::Hatch {
            is_solid,
            hatch_style,
            elevation,
            pattern_name,
            loops,
            def_lines,
        } => {
            if loops.is_empty() {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 8, ctx.viewport_id);
            let order = out.alloc_order();
            // Tessellate HATCH OCS boundary loops using viewport-independent pre-viewport scale
            // so curved hatches evaluate Guard 1 (`D_eff`) identically in Model and Paper Space.
            let hatch_ocs_scale = mat3_max_scale(xform);
            let mut ocs_loops: Vec<Vec<[f64; 2]>> = Vec::with_capacity(loops.len());
            for lp in loops {
                let tess = tessellate_lwpolyline(&lp.vertices, true, hatch_ocs_scale, false);
                if tess.len() >= 3 {
                    ocs_loops.push(tess);
                }
            }
            if ocs_loops.is_empty() {
                out.prune_empty_entity(start_ent_len);
                return Ok(());
            }

            let map_ocs = |p: [f64; 2]| to_out_ocs(p, *elevation);
            // Compute transformed hatch AABB first so off-clip hatches consume zero triangulation
            // or pattern generation budget.
            let mut b_min_x = f64::INFINITY;
            let mut b_min_y = f64::INFINITY;
            let mut b_max_x = f64::NEG_INFINITY;
            let mut b_max_y = f64::NEG_INFINITY;
            for lp in &ocs_loops {
                for &p in lp {
                    let out_p = map_ocs(p);
                    if out_p[0].is_finite() && out_p[1].is_finite() {
                        b_min_x = b_min_x.min(out_p[0]);
                        b_min_y = b_min_y.min(out_p[1]);
                        b_max_x = b_max_x.max(out_p[0]);
                        b_max_y = b_max_y.max(out_p[1]);
                    }
                }
            }
            let hatch_plane = ocs_z_plane(*elevation);
            if !b_min_x.is_finite()
                || (!out.clip_stack.is_empty()
                    && is_wcs_aabb_culled_on_plane(
                        [b_min_x, b_min_y, b_max_x, b_max_y],
                        hatch_plane,
                        &out.clip_stack,
                    ))
            {
                out.prune_empty_entity(start_ent_len);
                return Ok(());
            }
            with_entity_plane(out, hatch_plane, deferred_proj, |out| {
                {
                    let poly_loops_out: Vec<Vec<[f64; 2]>> = ocs_loops
                        .iter()
                        .map(|lp| lp.iter().map(|&p| map_ocs(p)).collect())
                        .collect();
                    let styled_shapes =
                        normalize_hatch_shapes_styled(&poly_loops_out, *hatch_style);
                    if let Some((
                        area_f64,
                        perimeter_f64,
                        centroid_out,
                        bbox_out,
                        loops_out,
                        has_holes,
                    )) = hatch_shapes_metrics(&styled_shapes)
                    {
                        let ring_flags =
                            RING_FLAG_IS_HATCH | if has_holes { RING_FLAG_HAS_HOLES } else { 0 };
                        out.push_ring(RawRingPrim {
                            bbox_out,
                            area_f64,
                            perimeter_f64,
                            centroid_out,
                            loops: loops_out,
                            entity_idx,
                            layer_id: style.layer_id,
                            viewport_id: ctx.viewport_id,
                            flags: ring_flags,
                        })?;
                    }
                }
                let emit_solid_fallback = |ocs_loops: &[Vec<[f64; 2]>],
                                           out: &mut LayoutCollector|
                 -> Result<(), VectorizeError> {
                    let poly_loops: Vec<Vec<[f64; 2]>> = ocs_loops
                        .iter()
                        .map(|lp| lp.iter().map(|&p| map_ocs(p)).collect())
                        .collect();
                    let tris = triangulate_hatch_loops_styled(&poly_loops, *hatch_style);
                    let mut flags = style.tri_color_flag();
                    if style.rgba[3] < 255 {
                        flags |= TRI_FLAG_TRANSLUCENT;
                    }
                    for [v0, v1, v2] in tris {
                        out.push_tri(RawTriPrim {
                            v0,
                            v1,
                            v2,
                            rgba: style.rgba,
                            layer_id: style.layer_id,
                            viewport_id: ctx.viewport_id,
                            raw_order: order,
                            flags,
                            entity_idx,
                        })?;
                    }
                    Ok(())
                };

                if *is_solid {
                    emit_solid_fallback(&ocs_loops, out)?;
                } else {
                    // Project hatch AABB corners into Paper Space if deferred viewport projection
                    // is active so viewport culling always tests Paper-Space coordinates.
                    let (vb_min_x, vb_min_y, vb_max_x, vb_max_y) = if out.deferred_proj.is_some() {
                        let cs = [
                            out.project_deferred([b_min_x, b_min_y]),
                            out.project_deferred([b_max_x, b_min_y]),
                            out.project_deferred([b_max_x, b_max_y]),
                            out.project_deferred([b_min_x, b_max_y]),
                        ];
                        (
                            cs[0][0].min(cs[1][0]).min(cs[2][0]).min(cs[3][0]),
                            cs[0][1].min(cs[1][1]).min(cs[2][1]).min(cs[3][1]),
                            cs[0][0].max(cs[1][0]).max(cs[2][0]).max(cs[3][0]),
                            cs[0][1].max(cs[1][1]).max(cs[2][1]).max(cs[3][1]),
                        )
                    } else {
                        (b_min_x, b_min_y, b_max_x, b_max_y)
                    };
                    let hatch_visible = vb_min_x.is_finite()
                        && !out.culled_by_viewport(vb_min_x, vb_min_y, vb_max_x, vb_max_y);
                    if hatch_visible {
                        if out.clip_stack.is_empty() {
                            if ctx.viewport_id == 0 {
                                out.include_layout_pt([b_min_x, b_min_y]);
                                out.include_layout_pt([b_max_x, b_max_y]);
                            }
                            if let Some(meta) = out.entities.get_mut(entity_idx as usize) {
                                meta.include_pt([b_min_x, b_min_y]);
                                meta.include_pt([b_max_x, b_max_y]);
                            }
                        }

                        let resolved_owned: Option<Vec<CadHatchDefLine>>;
                        let mut force_solid = false;
                        let active_def_lines: &[CadHatchDefLine] = if !def_lines.is_empty() {
                            def_lines.as_slice()
                        } else {
                            let (pat_scale, pat_angle_rad) =
                                ent.common.hatch_pattern_transform.unwrap_or((1.0, 0.0));
                            match ctx.pat_lib.resolve_deflines(
                                pattern_name,
                                pat_scale,
                                pat_angle_rad,
                            ) {
                                Some(ResolvedPattern::Solid) => {
                                    force_solid = true;
                                    &[]
                                }
                                Some(ResolvedPattern::DefLines(v)) => {
                                    resolved_owned = Some(v);
                                    resolved_owned.as_deref().unwrap_or(&[])
                                }
                                None => &[],
                            }
                        };

                        if force_solid {
                            emit_solid_fallback(&ocs_loops, out)?;
                        } else if !active_def_lines.is_empty() {
                            let rings = normalize_hatch_rings_for_pattern(&ocs_loops, *hatch_style);
                            let active_cull = out.active_cull_aabb;
                            let def_proj = out.deferred_proj;
                            let shared_hatch_cap = out.abort_hint.as_deref().map(|h| &h.hatch_segs);
                            match clip_hatch_pattern_ocs_filtered_tracked_with_shared_cap(
                                &rings,
                                active_def_lines,
                                &mut out.cumulative_hatch_segments,
                                &mut out.hatch_peak_probe,
                                shared_hatch_cap,
                                |p0_ocs, p1_ocs| {
                                    if let Some([cx0, cy0, cx1, cy1]) = active_cull {
                                        let mut q0 = map_ocs(p0_ocs);
                                        let mut q1 = map_ocs(p1_ocs);
                                        if let Some((proj, zp)) = def_proj {
                                            q0 = proj.wcs_to_layout([
                                                q0[0],
                                                q0[1],
                                                zp[0] * q0[0] + zp[1] * q0[1] + zp[2],
                                            ]);
                                            q1 = proj.wcs_to_layout([
                                                q1[0],
                                                q1[1],
                                                zp[0] * q1[0] + zp[1] * q1[1] + zp[2],
                                            ]);
                                        }
                                        !(q0[0].max(q1[0]) < cx0
                                            || q0[0].min(q1[0]) > cx1
                                            || q0[1].max(q1[1]) < cy0
                                            || q0[1].min(q1[1]) > cy1)
                                    } else {
                                        true
                                    }
                                },
                            ) {
                                TrackedHatchClipOutcome::Outcome(
                                    HatchClipOutcome::FallbackSolid,
                                ) => {
                                    emit_solid_fallback(&ocs_loops, out)?;
                                }
                                TrackedHatchClipOutcome::DeferredSequentialReplay => {
                                    out.needs_hatch_replay = true;
                                    return Err(VectorizeError::BudgetExceeded(
                                        "parallel shard deferred for sequential hatch replay"
                                            .to_string(),
                                    ));
                                }
                                TrackedHatchClipOutcome::Outcome(HatchClipOutcome::Segments(
                                    segs,
                                )) => {
                                    let base_flags =
                                        LINE_FLAG_HATCH_PATTERN | style.line_color_flag();
                                    for seg in segs {
                                        let p0 = map_ocs(seg.p0);
                                        let p1 = if seg.is_dot { p0 } else { map_ocs(seg.p1) };
                                        let flags = base_flags
                                            | if seg.is_dot { LINE_FLAG_DOT_POINT } else { 0 };
                                        out.push_line(RawLinePrim {
                                            p0,
                                            p1,
                                            rgba: style.rgba,
                                            layer_id: style.layer_id,
                                            viewport_id: ctx.viewport_id,
                                            lwt_01mm: style.lwt_01mm,
                                            raw_order: order,
                                            flags,
                                            entity_idx,
                                        })?;
                                    }
                                }
                            }
                        }
                    }
                }
                Ok::<(), VectorizeError>(())
            })?;
        }
        CadEntityKind::Wipeout {
            boundary,
            elevation,
        } => {
            if boundary.len() < 3 {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 9, ctx.viewport_id);
            let order = out.alloc_order();
            let proj: Vec<[f64; 2]> = boundary
                .iter()
                .map(|&p| to_out_wcs([p[0], p[1], *elevation]))
                .collect();
            let tris = triangulate_single_ring(&proj);
            with_entity_plane(out, wcs_const_z_plane(*elevation), deferred_proj, |out| {
                for [v0, v1, v2] in tris {
                    out.push_tri(RawTriPrim {
                        v0,
                        v1,
                        v2,
                        rgba: [0, 0, 0, 255],
                        layer_id: style.layer_id,
                        viewport_id: ctx.viewport_id,
                        raw_order: order,
                        flags: TRI_FLAG_WIPEOUT_MASK,
                        entity_idx,
                    })?;
                }
                let frame_order = out.alloc_order();
                for i in 0..proj.len() {
                    let p0 = proj[i];
                    let p1 = proj[(i + 1) % proj.len()];
                    out.push_line(RawLinePrim {
                        p0,
                        p1,
                        rgba: style.rgba,
                        layer_id: style.layer_id,
                        viewport_id: ctx.viewport_id,
                        lwt_01mm: style.lwt_01mm,
                        raw_order: frame_order,
                        flags: LINE_FLAG_WIPEOUT_FRAME | style.line_color_flag(),
                        entity_idx,
                    })?;
                }
                Ok::<(), VectorizeError>(())
            })?;
        }
        CadEntityKind::Text {
            ins_pt,
            align_pt,
            height,
            rotation_rad,
            width_factor,
            oblique_rad,
            horiz_align,
            vert_align,
            style: style_name,
            raw_text,
        } => {
            if raw_text.is_empty() {
                return Ok(());
            }
            let ent_handle = if xcad_dwg_sandbox::is_ephemeral_sheet_em_handle(ent.common.handle) {
                0
            } else {
                ent.common.handle
            };
            let entity_idx = out.begin_entity(ent_handle, style.layer_id, 10, ctx.viewport_id);
            let local_h = xcad_dwg_sandbox::resolve_effective_local_text_height(
                *height,
                ctx.lookup_style_fixed_height(style_name),
                xcad_dwg_sandbox::DEFAULT_FALLBACK_TEXT_HEIGHT,
            );
            if let Some(meta) = out.entities.get_mut(entity_idx as usize) {
                meta.max_text_height = meta.max_text_height.max(local_h * total_scale);
            }
            let order = out.alloc_order();
            let style_upper = style_name.to_ascii_uppercase();
            let ts = ctx.lookup_text_style(&style_upper);
            let font_file = ts.map(|s| s.font_file.as_str()).unwrap_or("");
            let bigfont_file = ts.map(|s| s.bigfont_file.as_str()).unwrap_or("");
            let style_font =
                if !bigfont_file.trim().is_empty() && is_engineering_rebar_font(bigfont_file) {
                    bigfont_file
                } else {
                    font_file
                };
            let ttf_family = ctx
                .lookup_style_meta(&style_upper)
                .map(|m| m.ttf_family.as_str())
                .unwrap_or("");
            let font_flags = ctx.lookup_style_font_flags(&style_upper);
            let height_mode = if ctx.doc.em_height_text_handles.contains(&ent.common.handle) {
                FontHeightMode::EmHeight
            } else {
                FontHeightMode::CapHeight
            };
            let codepage_enc = encoding_from_dwgcodepage(&ctx.doc.header.codepage);
            let style_input = TextStyleInput {
                font_file,
                bigfont_file,
                ttf_family,
                bold: font_flags.bold,
                italic: font_flags.italic,
                height_mode,
                codepage_enc: Some(codepage_enc),
            };
            // Per DXF/DWG spec, TEXT group 41 (`width_factor`) and 51 (`oblique_rad`) are final
            // entity-level overrides (never multiplied by or added to `STYLE` defaults).
            let routed = route_single_line_text_with_profile_search(
                ctx.fonts,
                raw_text,
                style_font,
                &style_input,
                codepage_enc,
                [ins_pt[0], ins_pt[1]],
                *align_pt,
                local_h,
                *rotation_rad,
                *width_factor,
                *oblique_rad,
                *horiz_align,
                *vert_align,
                out.collect_search,
            );
            let fit_eps = (local_h * 1.0e-9).max(1.0e-15);
            let eff_local_rot = if (*horiz_align == 3 || *horiz_align == 5)
                && ((align_pt[0] - ins_pt[0]).hypot(align_pt[1] - ins_pt[1]) > fit_eps)
            {
                (align_pt[1] - ins_pt[1]).atan2(align_pt[0] - ins_pt[0])
            } else if rotation_rad.is_finite() {
                *rotation_rad
            } else {
                0.0
            };
            with_entity_plane(out, ocs_z_plane(ins_pt[2]), deferred_proj, |out| {
                emit_routed_text(
                    ctx,
                    &routed,
                    ins_pt[2],
                    Some(extrusion),
                    xform,
                    z_xform,
                    eff_local_rot,
                    style,
                    order,
                    entity_idx,
                    out,
                )
            })?;
        }
        CadEntityKind::MText {
            ins_pt,
            x_axis_dir,
            height,
            rect_width,
            attachment,
            style: style_name,
            raw_text,
        } => {
            if raw_text.is_empty() {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 11, ctx.viewport_id);
            let local_h = xcad_dwg_sandbox::resolve_effective_local_text_height(
                *height,
                ctx.lookup_style_fixed_height(style_name),
                xcad_dwg_sandbox::DEFAULT_FALLBACK_TEXT_HEIGHT,
            );
            if let Some(meta) = out.entities.get_mut(entity_idx as usize) {
                meta.max_text_height = meta.max_text_height.max(local_h * total_scale);
            }
            let order = out.alloc_order();
            let style_upper = style_name.to_ascii_uppercase();
            let ts = ctx.lookup_text_style(&style_upper);
            let font_file = ts.map(|s| s.font_file.as_str()).unwrap_or("");
            let bigfont_file = ts.map(|s| s.bigfont_file.as_str()).unwrap_or("");
            let ttf_family = ctx
                .lookup_style_meta(&style_upper)
                .map(|m| m.ttf_family.as_str())
                .unwrap_or("");
            let font_flags = ctx.lookup_style_font_flags(&style_upper);
            let codepage_enc = encoding_from_dwgcodepage(&ctx.doc.header.codepage);
            let style_input = TextStyleInput {
                font_file,
                bigfont_file,
                ttf_family,
                bold: font_flags.bold,
                italic: font_flags.italic,
                height_mode: FontHeightMode::CapHeight,
                codepage_enc: Some(codepage_enc),
            };
            let line_spacing = ctx
                .doc
                .mtext_line_spacing
                .get(&ent.common.handle)
                .copied()
                .unwrap_or_default();
            let rot = x_axis_dir[1].atan2(x_axis_dir[0]);
            let routed = route_mtext_with_profile_search(
                ctx.fonts,
                raw_text,
                &style_input,
                line_spacing,
                [ins_pt[0], ins_pt[1]],
                local_h,
                *rect_width,
                rot,
                ts.map(|s| s.width_factor).unwrap_or(1.0),
                ts.map(|s| s.oblique_rad).unwrap_or(0.0),
                *attachment,
                out.collect_search,
            );
            with_entity_plane(out, wcs_const_z_plane(ins_pt[2]), deferred_proj, |out| {
                emit_routed_text(
                    ctx, &routed, ins_pt[2], None, xform, z_xform, rot, style, order, entity_idx,
                    out,
                )
            })?;
        }
        CadEntityKind::Point { pos } => {
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 12, ctx.viewport_id);
            let order = out.alloc_order();
            let p = to_out_wcs(*pos);
            with_entity_plane(out, wcs_const_z_plane(pos[2]), deferred_proj, |out| {
                out.push_line(RawLinePrim {
                    p0: p,
                    p1: p,
                    rgba: style.rgba,
                    layer_id: style.layer_id,
                    viewport_id: ctx.viewport_id,
                    lwt_01mm: style.lwt_01mm,
                    raw_order: order,
                    flags: LINE_FLAG_DOT_POINT | style.line_color_flag(),
                    entity_idx,
                })
            })?;
        }
        CadEntityKind::Viewport(vp) => {
            // Only emit paper-space border frames for top-level Paper Space VIEWPORT entities
            // (never inside Model Space or nested INSERT block expansions).
            if !ctx.is_paper_layout
                || depth != 0
                || ctx.viewport_id != 0
                || vp.id == 1
                || !vp.active
                || vp.paper_size[0] <= 1.0e-6
                || vp.paper_size[1] <= 1.0e-6
            {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 13, ctx.viewport_id);
            let order = out.alloc_order();
            let clip_poly = valid_viewport_clip_polygon(&vp.clip_polygon);
            let mut border_pts: Vec<[f64; 2]> = if !clip_poly.is_empty() {
                let mut pts = Vec::with_capacity(clip_poly.len() + 1);
                for &pt in clip_poly {
                    pts.push(to_out_wcs([pt[0], pt[1], 0.0]));
                }
                if let Some(&first) = pts.first() {
                    pts.push(first);
                }
                pts
            } else {
                let hw = vp.paper_size[0] * 0.5;
                let hh = vp.paper_size[1] * 0.5;
                let c0 = to_out_wcs([vp.paper_center[0] - hw, vp.paper_center[1] - hh, 0.0]);
                let c1 = to_out_wcs([vp.paper_center[0] + hw, vp.paper_center[1] - hh, 0.0]);
                let c2 = to_out_wcs([vp.paper_center[0] + hw, vp.paper_center[1] + hh, 0.0]);
                let c3 = to_out_wcs([vp.paper_center[0] - hw, vp.paper_center[1] + hh, 0.0]);
                vec![c0, c1, c2, c3, c0]
            };
            if border_pts.len() >= 2 {
                // Keep viewport border continuous unless an explicit non-continuous linetype is set.
                emit_styled_polyline(
                    ctx,
                    &border_pts,
                    lt_def,
                    lt_complex,
                    eff_ltscale,
                    true,
                    style,
                    order,
                    entity_idx,
                    out,
                )?;
                border_pts.clear();
            }
        }
        CadEntityKind::CustomProxy(proxy) => {
            if depth >= MAX_BLOCK_DEPTH || proxy.proxy_graphics.len() <= 8 {
                return Ok(());
            }
            let stub_key = (
                proxy.proxy_graphics.as_ptr() as usize,
                proxy.proxy_graphics.len(),
            );
            if out.is_empty_proxy_stub(stub_key) {
                return Ok(());
            }
            if !xcad_dwg_sandbox::has_drawable_proxy_graphics(&proxy.proxy_graphics) {
                out.mark_empty_proxy_stub(stub_key);
                return Ok(());
            }
            let decoded = ProxyGraphicsDecoder::decode(&proxy.proxy_graphics, &ent.common, ctx.doc);
            if decoded.entities.is_empty() {
                out.mark_empty_proxy_stub(stub_key);
                return Ok(());
            }
            let has_overlay = !decoded.synthetic_styles.is_empty()
                || !decoded.synthetic_style_meta.is_empty()
                || !decoded.synthetic_style_font_flags.is_empty();
            if has_overlay {
                let overlay = ProxyStyleOverlay {
                    styles: &decoded.synthetic_styles,
                    style_meta: &decoded.synthetic_style_meta,
                    style_font_flags: &decoded.synthetic_style_font_flags,
                    parent: ctx.proxy_style_overlay,
                };
                let child_ctx = EmitContext {
                    proxy_style_overlay: Some(&overlay),
                    ..*ctx
                };
                for child in &decoded.entities {
                    emit_entity(&child_ctx, child, xform, z_xform, inherited, depth + 1, out)?;
                }
            } else {
                for child in &decoded.entities {
                    emit_entity(ctx, child, xform, z_xform, inherited, depth + 1, out)?;
                }
            }
        }
        CadEntityKind::RasterImage(img) => {
            let w_px = img.image_size[0];
            let h_px = img.image_size[1];
            if !w_px.is_finite() || !h_px.is_finite() || w_px <= 1.0e-6 || h_px <= 1.0e-6 {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 14, ctx.viewport_id);
            let order = out.alloc_order();

            // Whole-image world extent vectors (`u_vec * width_px`, `v_vec * height_px`)
            // so server downsampling or >65535px originals preserve 100% world geometry.
            let u_end_wcs = [
                img.ins_pt[0] + img.u_vec[0] * w_px,
                img.ins_pt[1] + img.u_vec[1] * w_px,
                img.ins_pt[2] + img.u_vec[2] * w_px,
            ];
            let v_end_wcs = [
                img.ins_pt[0] + img.v_vec[0] * h_px,
                img.ins_pt[1] + img.v_vec[1] * h_px,
                img.ins_pt[2] + img.v_vec[2] * h_px,
            ];
            let p0 = to_out_wcs(img.ins_pt);
            let pu = to_out_wcs(u_end_wcs);
            let pv = to_out_wcs(v_end_wcs);
            let u_extent = [pu[0] - p0[0], pu[1] - p0[1]];
            let v_extent = [pv[0] - p0[0], pv[1] - p0[1]];

            let mut clip_polygon = Vec::new();
            let clip_active = img.clipping_enabled || (img.display_flags & 0x04) != 0;
            if clip_active && !img.clip_verts.is_empty() {
                let px_to_out = |cx: f64, cy: f64| -> [f64; 2] {
                    let u_px = cx + 0.5;
                    let v_px = h_px - 0.5 - cy;
                    to_out_wcs([
                        img.ins_pt[0] + img.u_vec[0] * u_px + img.v_vec[0] * v_px,
                        img.ins_pt[1] + img.u_vec[1] * u_px + img.v_vec[1] * v_px,
                        img.ins_pt[2] + img.u_vec[2] * u_px + img.v_vec[2] * v_px,
                    ])
                };
                if img.clip_boundary_type == 1 && img.clip_verts.len() >= 2 {
                    let c0 = img.clip_verts[0];
                    let c1 = img.clip_verts[1];
                    clip_polygon.push(px_to_out(c0[0], c0[1]));
                    clip_polygon.push(px_to_out(c1[0], c0[1]));
                    clip_polygon.push(px_to_out(c1[0], c1[1]));
                    clip_polygon.push(px_to_out(c0[0], c1[1]));
                } else if img.clip_verts.len() >= 3 {
                    for &pt in &img.clip_verts {
                        clip_polygon.push(px_to_out(pt[0], pt[1]));
                    }
                }
            }

            let raw_name = ctx
                .doc
                .image_defs
                .get(&img.imagedef_handle)
                .map(String::as_str)
                .unwrap_or("");
            let normalized_name = normalize_raster_basename(raw_name);
            let asset_hash64 = ctx
                .raster_hashes
                .get(&normalized_name)
                .copied()
                .unwrap_or(0);

            let fade_clamped = img.fade.min(100);
            let fade_alpha = ((100u16 - u16::from(fade_clamped)) * 255 / 100) as u8;
            let alpha = ((u16::from(style.rgba[3]) * u16::from(fade_alpha) + 127) / 255) as u8;

            let mut img_flags = 0u8;
            if style.is_aci7 {
                img_flags |= IMG_FLAG_ACI7;
            }
            if (img.display_flags & 0x08) != 0 || alpha < 255 {
                img_flags |= IMG_FLAG_TRANSPARENT;
            }
            if img.clip_inverted && clip_polygon.len() >= 3 {
                img_flags |= IMG_FLAG_CLIP_INVERTED;
            }

            let pixel_width = w_px.round().clamp(1.0, f64::from(u16::MAX)) as u16;
            let pixel_height = h_px.round().clamp(1.0, f64::from(u16::MAX)) as u16;

            let img_plane = affine_z_plane_from_3pts(
                to_wcs3(img.ins_pt),
                to_wcs3(u_end_wcs),
                to_wcs3(v_end_wcs),
            );
            with_entity_plane(out, img_plane, deferred_proj, |out| {
                out.push_image(RawImagePrim {
                    origin: p0,
                    u_extent,
                    v_extent,
                    asset_hash64,
                    clip_polygon,
                    raw_order: order,
                    flags: img_flags,
                    entity_idx,
                    name: normalized_name,
                    pixel_width,
                    pixel_height,
                    layer_id: style.layer_id,
                    viewport_id: ctx.viewport_id,
                    alpha,
                })
            })?;
        }
        CadEntityKind::Ole2Frame(ole) => {
            if !ole.decoded_ok {
                return Ok(());
            }
            // 1. White paper backing quad (`#FFFFFF`, Bit-7 LITERAL_COLOR) for vector/text OLE frames.
            if ole.has_vector_content {
                let bg_ent_idx =
                    out.begin_entity(ent.common.handle, style.layer_id, 15, ctx.viewport_id);
                let bg_order = out.alloc_order();
                let p_ul = to_out_wcs(ole.corners[0]);
                let p_ur = to_out_wcs(ole.corners[1]);
                let p_lr = to_out_wcs(ole.corners[2]);
                let p_ll = to_out_wcs(ole.corners[3]);
                let plane = affine_z_plane_from_3pts(
                    to_wcs3(ole.corners[0]),
                    to_wcs3(ole.corners[1]),
                    to_wcs3(ole.corners[3]),
                );
                with_entity_plane(out, plane, deferred_proj, |out| {
                    out.push_tri(RawTriPrim {
                        v0: p_ul,
                        v1: p_ur,
                        v2: p_lr,
                        rgba: [255, 255, 255, 255],
                        layer_id: style.layer_id,
                        viewport_id: ctx.viewport_id,
                        raw_order: bg_order,
                        flags: TRI_FLAG_LITERAL_COLOR,
                        entity_idx: bg_ent_idx,
                    })?;
                    out.push_tri(RawTriPrim {
                        v0: p_ul,
                        v1: p_lr,
                        v2: p_ll,
                        rgba: [255, 255, 255, 255],
                        layer_id: style.layer_id,
                        viewport_id: ctx.viewport_id,
                        raw_order: bg_order,
                        flags: TRI_FLAG_LITERAL_COLOR,
                        entity_idx: bg_ent_idx,
                    })
                })?;
            }
            // 2. Filled shapes (`PATCOPY` shading, filled rectangles/polygons)
            for child in &ole.vector_entities {
                if matches!(
                    child.kind,
                    CadEntityKind::Hatch { .. } | CadEntityKind::Solid { .. }
                ) {
                    emit_entity(ctx, child, xform, z_xform, inherited, depth + 1, out)?;
                }
            }
            // 3. Embedded raster images (`IMG0`)
            for img in &ole.raster_images {
                let child = CadEntity {
                    common: ent.common.clone(),
                    kind: CadEntityKind::RasterImage(img.clone()),
                };
                emit_entity(ctx, &child, xform, z_xform, inherited, depth + 1, out)?;
            }
            // 4. Stroked geometry (gridlines, borders, polylines)
            for child in &ole.vector_entities {
                if !matches!(
                    child.kind,
                    CadEntityKind::Hatch { .. } | CadEntityKind::Solid { .. }
                ) {
                    emit_entity(ctx, child, xform, z_xform, inherited, depth + 1, out)?;
                }
            }
            // 5. Searchable TrueType text runs (`TXT0` with `TEXT_FLAG_LITERAL_COLOR` + `SRH0`/`CHR0`)
            if !ole.texts.is_empty() {
                let codepage_enc = encoding_from_dwgcodepage(&ctx.doc.header.codepage);
                for ole_txt in &ole.texts {
                    if ole_txt.text.is_empty() {
                        continue;
                    }
                    let txt_ent_idx =
                        out.begin_entity(ent.common.handle, style.layer_id, 10, ctx.viewport_id);
                    let txt_order = out.alloc_order();
                    let fam = if ole_txt.font_family.trim().is_empty() {
                        "Arial"
                    } else {
                        ole_txt.font_family.as_str()
                    };
                    let style_input = TextStyleInput {
                        font_file: "arial.ttf",
                        bigfont_file: "",
                        ttf_family: fam,
                        bold: ole_txt.bold,
                        italic: ole_txt.italic,
                        height_mode: FontHeightMode::EmHeight,
                        codepage_enc: Some(codepage_enc),
                    };
                    let ins2 = [ole_txt.ins_pt[0], ole_txt.ins_pt[1]];
                    let routed = route_literal_single_line_text_with_profile_search(
                        ctx.fonts,
                        &ole_txt.text,
                        &style_input,
                        ins2,
                        ins2,
                        ole_txt.height,
                        ole_txt.rotation_rad,
                        ole_txt.width_factor,
                        0.0,
                        ole_txt.horiz_align,
                        ole_txt.vert_align,
                        out.collect_search,
                    );
                    let txt_style = ResolvedStyle {
                        rgba: ole_txt.rgba,
                        is_aci7: false,
                        literal_color: true,
                        ..style
                    };
                    with_entity_plane(out, ocs_z_plane(ole_txt.ins_pt[2]), deferred_proj, |out| {
                        emit_routed_text(
                            ctx,
                            &routed,
                            ole_txt.ins_pt[2],
                            None,
                            xform,
                            z_xform,
                            ole_txt.rotation_rad,
                            txt_style,
                            txt_order,
                            txt_ent_idx,
                            out,
                        )
                    })?;
                }
            }
        }
    }

    // Drop trailing ENT0 metadata record when every primitive of this entity was viewport-culled.
    out.prune_empty_entity(start_ent_len);
    Ok(())
}

#[derive(Clone, Copy)]
struct RibbonSeg {
    a_left: [f64; 2],
    a_right: [f64; 2],
    b_left: [f64; 2],
    b_right: [f64; 2],
    b_mid: [f64; 2],
    dir: [f64; 2],
    len: f64,
}

/// Streaming wide-polyline ribbon emitter using `O(1)` join state (`first_seg` + `prev_seg`).
///
/// Trims inner corners to their exact offset-line miter intersection (with safe fallback on
/// sharp/hairpin bends) and emits only the single outer bevel triangle so translucent wide
/// polylines never double-blend at inner corners.
struct WideRibbonEmitter {
    closed: bool,
    half_width: f64,
    style: ResolvedStyle,
    viewport_id: u8,
    order: u64,
    flags: u8,
    entity_idx: u32,
    first_seg: Option<RibbonSeg>,
    prev_seg: Option<RibbonSeg>,
}

impl WideRibbonEmitter {
    #[allow(clippy::too_many_arguments)]
    fn new(
        closed: bool,
        half_width: f64,
        style: ResolvedStyle,
        viewport_id: u8,
        order: u64,
        flags: u8,
        entity_idx: u32,
    ) -> Self {
        Self {
            closed,
            half_width,
            style,
            viewport_id,
            order,
            flags,
            entity_idx,
            first_seg: None,
            prev_seg: None,
        }
    }

    fn emit_tri<F>(
        &self,
        v0: [f64; 2],
        v1: [f64; 2],
        v2: [f64; 2],
        to_out: &F,
        out: &mut LayoutCollector,
    ) -> Result<(), VectorizeError>
    where
        F: Fn([f64; 2]) -> [f64; 2],
    {
        out.push_tri(RawTriPrim {
            v0: to_out(v0),
            v1: to_out(v1),
            v2: to_out(v2),
            rgba: self.style.rgba,
            layer_id: self.style.layer_id,
            viewport_id: self.viewport_id,
            raw_order: self.order,
            flags: self.flags,
            entity_idx: self.entity_idx,
        })
    }

    fn emit_seg_quad<F>(
        &self,
        seg: &RibbonSeg,
        to_out: &F,
        out: &mut LayoutCollector,
    ) -> Result<(), VectorizeError>
    where
        F: Fn([f64; 2]) -> [f64; 2],
    {
        self.emit_tri(seg.a_right, seg.b_right, seg.b_left, to_out, out)?;
        self.emit_tri(seg.a_right, seg.b_left, seg.a_left, to_out, out)
    }

    fn resolve_and_emit_join<F>(
        &self,
        prev: &mut RibbonSeg,
        next: &mut RibbonSeg,
        to_out: &F,
        out: &mut LayoutCollector,
    ) -> Result<(), VectorizeError>
    where
        F: Fn([f64; 2]) -> [f64; 2],
    {
        let cross = prev.dir[0] * next.dir[1] - prev.dir[1] * next.dir[0];
        let dot = prev.dir[0] * next.dir[0] + prev.dir[1] * next.dir[1];
        if cross.abs() <= 1.0e-6 {
            return Ok(());
        }
        let trim = self.half_width * (1.0 - dot) / cross.abs();
        let can_trim = trim.is_finite()
            && dot > -0.95
            && trim <= prev.len * 0.5
            && trim <= next.len * 0.5
            && trim <= self.half_width * 4.0;
        if cross > 0.0 {
            // Left turn: left side is inner corner, right side is outer corner.
            let pivot = if can_trim {
                let m_in = [
                    prev.b_left[0] - prev.dir[0] * trim,
                    prev.b_left[1] - prev.dir[1] * trim,
                ];
                prev.b_left = m_in;
                next.a_left = m_in;
                m_in
            } else {
                prev.b_mid
            };
            self.emit_tri(pivot, prev.b_right, next.a_right, to_out, out)?;
        } else {
            // Right turn: right side is inner corner, left side is outer corner.
            let pivot = if can_trim {
                let m_in = [
                    prev.b_right[0] - prev.dir[0] * trim,
                    prev.b_right[1] - prev.dir[1] * trim,
                ];
                prev.b_right = m_in;
                next.a_right = m_in;
                m_in
            } else {
                prev.b_mid
            };
            self.emit_tri(pivot, next.a_left, prev.b_left, to_out, out)?;
        }
        Ok(())
    }

    fn push_segment<F>(
        &mut self,
        a: [f64; 2],
        b: [f64; 2],
        to_out: &F,
        out: &mut LayoutCollector,
    ) -> Result<(), VectorizeError>
    where
        F: Fn([f64; 2]) -> [f64; 2],
    {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = (dx * dx + dy * dy).sqrt();
        if !len.is_finite() || len <= 1.0e-9 {
            return Ok(());
        }
        let tx = dx / len;
        let ty = dy / len;
        let nx = -ty * self.half_width;
        let ny = tx * self.half_width;
        let mut curr = RibbonSeg {
            a_left: [a[0] + nx, a[1] + ny],
            a_right: [a[0] - nx, a[1] - ny],
            b_left: [b[0] + nx, b[1] + ny],
            b_right: [b[0] - nx, b[1] - ny],
            b_mid: b,
            dir: [tx, ty],
            len,
        };
        out.push_wide_ribbon_centerline(
            to_out(a),
            to_out(b),
            to_out(curr.a_left),
            to_out(curr.a_right),
            self.style,
            self.viewport_id,
            self.order,
            self.entity_idx,
        );

        if self.closed {
            if let Some(mut prev) = self.prev_seg.take() {
                self.resolve_and_emit_join(&mut prev, &mut curr, to_out, out)?;
                self.emit_seg_quad(&prev, to_out, out)?;
                self.prev_seg = Some(curr);
            } else if let Some(mut first) = self.first_seg.take() {
                self.resolve_and_emit_join(&mut first, &mut curr, to_out, out)?;
                self.first_seg = Some(first);
                self.prev_seg = Some(curr);
            } else {
                self.first_seg = Some(curr);
            }
        } else if let Some(mut prev) = self.prev_seg.take() {
            self.resolve_and_emit_join(&mut prev, &mut curr, to_out, out)?;
            self.emit_seg_quad(&prev, to_out, out)?;
            self.prev_seg = Some(curr);
        } else {
            self.prev_seg = Some(curr);
        }
        Ok(())
    }

    fn finish<F>(mut self, to_out: &F, out: &mut LayoutCollector) -> Result<(), VectorizeError>
    where
        F: Fn([f64; 2]) -> [f64; 2],
    {
        if self.closed {
            match (self.first_seg.take(), self.prev_seg.take()) {
                (Some(mut first), Some(mut last)) => {
                    self.resolve_and_emit_join(&mut last, &mut first, to_out, out)?;
                    self.emit_seg_quad(&last, to_out, out)?;
                    self.emit_seg_quad(&first, to_out, out)?;
                }
                (Some(first), None) => {
                    self.emit_seg_quad(&first, to_out, out)?;
                }
                _ => {}
            }
        } else if let Some(last) = self.prev_seg.take() {
            self.emit_seg_quad(&last, to_out, out)?;
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_wide_styled_segments<F>(
    segs: &[StyledSegment],
    half_width: f64,
    to_out: &F,
    style: ResolvedStyle,
    viewport_id: u8,
    order: u64,
    flags: u8,
    entity_idx: u32,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError>
where
    F: Fn([f64; 2]) -> [f64; 2],
{
    let mut active: Option<(WideRibbonEmitter, [f64; 2])> = None;
    for seg in segs {
        if seg.is_dot {
            if let Some((em, _)) = active.take() {
                em.finish(to_out, out)?;
            }
            let cx = seg.p0[0];
            let cy = seg.p0[1];
            let c0 = to_out([cx - half_width, cy - half_width]);
            let c1 = to_out([cx + half_width, cy - half_width]);
            let c2 = to_out([cx + half_width, cy + half_width]);
            let c3 = to_out([cx - half_width, cy + half_width]);
            out.push_tri(RawTriPrim {
                v0: c0,
                v1: c1,
                v2: c2,
                rgba: style.rgba,
                layer_id: style.layer_id,
                viewport_id,
                raw_order: order,
                flags,
                entity_idx,
            })?;
            out.push_tri(RawTriPrim {
                v0: c0,
                v1: c2,
                v2: c3,
                rgba: style.rgba,
                layer_id: style.layer_id,
                viewport_id,
                raw_order: order,
                flags,
                entity_idx,
            })?;
            continue;
        }
        let connected = active.as_ref().is_some_and(|(_, prev_end)| {
            (prev_end[0] - seg.p0[0]).abs() <= 1.0e-6 && (prev_end[1] - seg.p0[1]).abs() <= 1.0e-6
        });
        if !connected {
            if let Some((em, _)) = active.take() {
                em.finish(to_out, out)?;
            }
            active = Some((
                WideRibbonEmitter::new(
                    false,
                    half_width,
                    style,
                    viewport_id,
                    order,
                    flags,
                    entity_idx,
                ),
                seg.p0,
            ));
        }
        if let Some((ref mut em, ref mut last_end)) = active {
            em.push_segment(seg.p0, seg.p1, to_out, out)?;
            *last_end = seg.p1;
        }
    }
    if let Some((em, _)) = active.take() {
        em.finish(to_out, out)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct VarWidthChord {
    p0: [f64; 2],
    p1: [f64; 2],
    s0: f64,
    s1: f64,
    hw0: f64,
    hw1: f64,
    extra_line_flags: u8,
}

#[allow(clippy::too_many_arguments)]
fn push_edge_var_width_chords(
    edge_pts: &[[f64; 2]],
    w0: f64,
    w1: f64,
    start_s: f64,
    extra_line_flags: u8,
    max_chords: usize,
    out_chords: &mut Vec<VarWidthChord>,
    chord_tracker: &mut TransientChordTracker,
) -> Result<f64, VectorizeError> {
    if edge_pts.len() < 2 {
        return Ok(start_s);
    }
    let mut edge_len = 0.0f64;
    for w in edge_pts.windows(2) {
        let d = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        if d.is_finite() && d > 0.0 {
            edge_len += d;
        }
    }
    if edge_len <= 1.0e-12 {
        return Ok(start_s);
    }
    let mut local_s = 0.0f64;
    let mut cur_s = start_s;
    for w in edge_pts.windows(2) {
        let d = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        if !d.is_finite() || d <= 1.0e-12 {
            continue;
        }
        if out_chords.len() >= max_chords {
            return Err(VectorizeError::BudgetExceeded(format!(
                "variable-width polyline chord count exceeded layout primitive cap ({max_chords})"
            )));
        }
        chord_tracker.record_chord()?;
        let t0 = (local_s / edge_len).clamp(0.0, 1.0);
        let t1 = ((local_s + d) / edge_len).clamp(0.0, 1.0);
        let hw0 = 0.5 * (w0 + (w1 - w0) * t0);
        let hw1 = 0.5 * (w0 + (w1 - w0) * t1);
        out_chords.push(VarWidthChord {
            p0: w[0],
            p1: w[1],
            s0: cur_s,
            s1: cur_s + d,
            hw0,
            hw1,
            extra_line_flags,
        });
        local_s += d;
        cur_s += d;
    }
    Ok(cur_s)
}

#[derive(Clone, Copy)]
struct VarRibbonSeg {
    a_left: [f64; 2],
    a_right: [f64; 2],
    b_left: [f64; 2],
    b_right: [f64; 2],
    b_mid: [f64; 2],
    dir: [f64; 2],
    len: f64,
    hw1: f64,
    hw0: f64,
}

/// Streaming variable-width polyline ribbon emitter joining consecutive positive-width chords
/// with inner-corner miter trimming (when adjacent widths match) and outer bevel triangles,
/// flushing cleanly on zero-width chords or dash gaps so negative gaps stay hollow.
struct VarWidthRibbonEmitter {
    closed: bool,
    style: ResolvedStyle,
    viewport_id: u8,
    order: u64,
    flags: u8,
    entity_idx: u32,
    first_seg: Option<VarRibbonSeg>,
    prev_seg: Option<VarRibbonSeg>,
}

impl VarWidthRibbonEmitter {
    #[allow(clippy::too_many_arguments)]
    fn new(
        closed: bool,
        style: ResolvedStyle,
        viewport_id: u8,
        order: u64,
        flags: u8,
        entity_idx: u32,
    ) -> Self {
        Self {
            closed,
            style,
            viewport_id,
            order,
            flags,
            entity_idx,
            first_seg: None,
            prev_seg: None,
        }
    }

    fn emit_tri<F>(
        &self,
        v0: [f64; 2],
        v1: [f64; 2],
        v2: [f64; 2],
        to_out: &F,
        out: &mut LayoutCollector,
    ) -> Result<(), VectorizeError>
    where
        F: Fn([f64; 2]) -> [f64; 2],
    {
        out.push_tri(RawTriPrim {
            v0: to_out(v0),
            v1: to_out(v1),
            v2: to_out(v2),
            rgba: self.style.rgba,
            layer_id: self.style.layer_id,
            viewport_id: self.viewport_id,
            raw_order: self.order,
            flags: self.flags,
            entity_idx: self.entity_idx,
        })
    }

    fn emit_seg_quad<F>(
        &self,
        seg: &VarRibbonSeg,
        to_out: &F,
        out: &mut LayoutCollector,
    ) -> Result<(), VectorizeError>
    where
        F: Fn([f64; 2]) -> [f64; 2],
    {
        self.emit_tri(seg.a_right, seg.b_right, seg.b_left, to_out, out)?;
        self.emit_tri(seg.a_right, seg.b_left, seg.a_left, to_out, out)
    }

    fn resolve_and_emit_join<F>(
        &self,
        prev: &mut VarRibbonSeg,
        next: &mut VarRibbonSeg,
        to_out: &F,
        out: &mut LayoutCollector,
    ) -> Result<(), VectorizeError>
    where
        F: Fn([f64; 2]) -> [f64; 2],
    {
        let cross = prev.dir[0] * next.dir[1] - prev.dir[1] * next.dir[0];
        let dot = prev.dir[0] * next.dir[0] + prev.dir[1] * next.dir[1];
        if cross.abs() <= 1.0e-6 {
            return Ok(());
        }
        let widths_match = (prev.hw1 - next.hw0).abs() <= 1.0e-6 && prev.hw1 > 1.0e-9;
        let can_trim = if widths_match {
            let trim = prev.hw1 * (1.0 - dot) / cross.abs();
            trim.is_finite()
                && dot > -0.95
                && trim <= prev.len * 0.5
                && trim <= next.len * 0.5
                && trim <= prev.hw1 * 4.0
        } else {
            false
        };
        if cross > 0.0 {
            let pivot = if can_trim {
                let trim = prev.hw1 * (1.0 - dot) / cross.abs();
                let m_in = [
                    prev.b_left[0] - prev.dir[0] * trim,
                    prev.b_left[1] - prev.dir[1] * trim,
                ];
                prev.b_left = m_in;
                next.a_left = m_in;
                m_in
            } else {
                prev.b_mid
            };
            self.emit_tri(pivot, prev.b_right, next.a_right, to_out, out)?;
        } else {
            let pivot = if can_trim {
                let trim = prev.hw1 * (1.0 - dot) / cross.abs();
                let m_in = [
                    prev.b_right[0] - prev.dir[0] * trim,
                    prev.b_right[1] - prev.dir[1] * trim,
                ];
                prev.b_right = m_in;
                next.a_right = m_in;
                m_in
            } else {
                prev.b_mid
            };
            self.emit_tri(pivot, next.a_left, prev.b_left, to_out, out)?;
        }
        Ok(())
    }

    fn push_positive_segment<F>(
        &mut self,
        a: [f64; 2],
        b: [f64; 2],
        hw0: f64,
        hw1: f64,
        to_out: &F,
        out: &mut LayoutCollector,
    ) -> Result<(), VectorizeError>
    where
        F: Fn([f64; 2]) -> [f64; 2],
    {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy);
        if !len.is_finite() || len <= 1.0e-9 {
            return Ok(());
        }
        let tx = dx / len;
        let ty = dy / len;
        let nx = -ty;
        let ny = tx;
        let mut curr = VarRibbonSeg {
            a_left: [a[0] + nx * hw0, a[1] + ny * hw0],
            a_right: [a[0] - nx * hw0, a[1] - ny * hw0],
            b_left: [b[0] + nx * hw1, b[1] + ny * hw1],
            b_right: [b[0] - nx * hw1, b[1] - ny * hw1],
            b_mid: b,
            dir: [tx, ty],
            len,
            hw0,
            hw1,
        };
        let (edge_l, edge_r) = if hw0 >= hw1 {
            (curr.a_left, curr.a_right)
        } else {
            (curr.b_left, curr.b_right)
        };
        out.push_wide_ribbon_centerline(
            to_out(a),
            to_out(b),
            to_out(edge_l),
            to_out(edge_r),
            self.style,
            self.viewport_id,
            self.order,
            self.entity_idx,
        );
        if self.closed {
            if let Some(mut prev) = self.prev_seg.take() {
                self.resolve_and_emit_join(&mut prev, &mut curr, to_out, out)?;
                self.emit_seg_quad(&prev, to_out, out)?;
                self.prev_seg = Some(curr);
            } else if let Some(mut first) = self.first_seg.take() {
                self.resolve_and_emit_join(&mut first, &mut curr, to_out, out)?;
                self.first_seg = Some(first);
                self.prev_seg = Some(curr);
            } else {
                self.first_seg = Some(curr);
            }
        } else if let Some(mut prev) = self.prev_seg.take() {
            self.resolve_and_emit_join(&mut prev, &mut curr, to_out, out)?;
            self.emit_seg_quad(&prev, to_out, out)?;
            self.prev_seg = Some(curr);
        } else {
            self.prev_seg = Some(curr);
        }
        Ok(())
    }

    fn finish<F>(mut self, to_out: &F, out: &mut LayoutCollector) -> Result<(), VectorizeError>
    where
        F: Fn([f64; 2]) -> [f64; 2],
    {
        if self.closed {
            match (self.first_seg.take(), self.prev_seg.take()) {
                (Some(mut first), Some(mut last)) => {
                    self.resolve_and_emit_join(&mut last, &mut first, to_out, out)?;
                    self.emit_seg_quad(&last, to_out, out)?;
                    self.emit_seg_quad(&first, to_out, out)?;
                }
                (Some(first), None) => {
                    self.emit_seg_quad(&first, to_out, out)?;
                }
                _ => {}
            }
        } else if let Some(last) = self.prev_seg.take() {
            self.emit_seg_quad(&last, to_out, out)?;
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_tapered_segment<F>(
    p0: [f64; 2],
    p1: [f64; 2],
    hw0: f64,
    hw1: f64,
    zero_line_flags: u8,
    to_out: &F,
    style: ResolvedStyle,
    viewport_id: u8,
    order: u64,
    tri_flags: u8,
    entity_idx: u32,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError>
where
    F: Fn([f64; 2]) -> [f64; 2],
{
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= 1.0e-9 {
        return Ok(());
    }
    if hw0 <= 1.0e-9 && hw1 <= 1.0e-9 {
        let line_flags = zero_line_flags | style.line_color_flag();
        out.push_line(RawLinePrim {
            p0: to_out(p0),
            p1: to_out(p1),
            rgba: style.rgba,
            layer_id: style.layer_id,
            viewport_id,
            lwt_01mm: style.lwt_01mm,
            raw_order: order,
            flags: line_flags,
            entity_idx,
        })?;
        return Ok(());
    }
    let nx = -dy / len;
    let ny = dx / len;
    if hw0 > 1.0e-9 && hw1 > 1.0e-9 {
        let a_l = to_out([p0[0] + nx * hw0, p0[1] + ny * hw0]);
        let a_r = to_out([p0[0] - nx * hw0, p0[1] - ny * hw0]);
        let b_l = to_out([p1[0] + nx * hw1, p1[1] + ny * hw1]);
        let b_r = to_out([p1[0] - nx * hw1, p1[1] - ny * hw1]);
        out.push_tri(RawTriPrim {
            v0: a_r,
            v1: b_r,
            v2: b_l,
            rgba: style.rgba,
            layer_id: style.layer_id,
            viewport_id,
            raw_order: order,
            flags: tri_flags,
            entity_idx,
        })?;
        out.push_tri(RawTriPrim {
            v0: a_r,
            v1: b_l,
            v2: a_l,
            rgba: style.rgba,
            layer_id: style.layer_id,
            viewport_id,
            raw_order: order,
            flags: tri_flags,
            entity_idx,
        })?;
        let (edge_l, edge_r) = if hw0 >= hw1 { (a_l, a_r) } else { (b_l, b_r) };
        out.push_wide_ribbon_centerline(
            to_out(p0),
            to_out(p1),
            edge_l,
            edge_r,
            style,
            viewport_id,
            order,
            entity_idx,
        );
    } else if hw1 > 1.0e-9 {
        let a_m = to_out(p0);
        let b_l = to_out([p1[0] + nx * hw1, p1[1] + ny * hw1]);
        let b_r = to_out([p1[0] - nx * hw1, p1[1] - ny * hw1]);
        out.push_tri(RawTriPrim {
            v0: a_m,
            v1: b_r,
            v2: b_l,
            rgba: style.rgba,
            layer_id: style.layer_id,
            viewport_id,
            raw_order: order,
            flags: tri_flags,
            entity_idx,
        })?;
        out.push_wide_ribbon_centerline(
            a_m,
            to_out(p1),
            b_l,
            b_r,
            style,
            viewport_id,
            order,
            entity_idx,
        );
    } else {
        let a_l = to_out([p0[0] + nx * hw0, p0[1] + ny * hw0]);
        let a_r = to_out([p0[0] - nx * hw0, p0[1] - ny * hw0]);
        let b_m = to_out(p1);
        out.push_tri(RawTriPrim {
            v0: a_r,
            v1: b_m,
            v2: a_l,
            rgba: style.rgba,
            layer_id: style.layer_id,
            viewport_id,
            raw_order: order,
            flags: tri_flags,
            entity_idx,
        })?;
        out.push_wide_ribbon_centerline(
            to_out(p0),
            b_m,
            a_l,
            a_r,
            style,
            viewport_id,
            order,
            entity_idx,
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_var_width_chords_with_spans<F>(
    chords: &[VarWidthChord],
    spans: &[StyledSpan],
    patterned: bool,
    closed: bool,
    to_out: &F,
    style: ResolvedStyle,
    viewport_id: u8,
    order: u64,
    tri_flags: u8,
    entity_idx: u32,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError>
where
    F: Fn([f64; 2]) -> [f64; 2],
{
    if chords.is_empty() {
        return Ok(());
    }
    let dash_flag = if patterned {
        LINE_FLAG_LINETYPE_DASH
    } else {
        0
    };
    let can_close_loop = closed
        && !patterned
        && spans.len() == 1
        && chords.iter().all(|c| c.hw0 > 1.0e-9 && c.hw1 > 1.0e-9);
    let mut chord_idx = 0usize;
    for span in spans {
        if span.is_dot {
            while chord_idx + 1 < chords.len() && chords[chord_idx].s1 < span.s0 {
                chord_idx += 1;
            }
            let c = chords[chord_idx];
            let len = (c.s1 - c.s0).max(1.0e-12);
            let t = ((span.s0 - c.s0) / len).clamp(0.0, 1.0);
            let cx = c.p0[0] + (c.p1[0] - c.p0[0]) * t;
            let cy = c.p0[1] + (c.p1[1] - c.p0[1]) * t;
            let hw = c.hw0 + (c.hw1 - c.hw0) * t;
            if hw > 1.0e-9 {
                let c0 = to_out([cx - hw, cy - hw]);
                let c1 = to_out([cx + hw, cy - hw]);
                let c2 = to_out([cx + hw, cy + hw]);
                let c3 = to_out([cx - hw, cy + hw]);
                out.push_tri(RawTriPrim {
                    v0: c0,
                    v1: c1,
                    v2: c2,
                    rgba: style.rgba,
                    layer_id: style.layer_id,
                    viewport_id,
                    raw_order: order,
                    flags: tri_flags,
                    entity_idx,
                })?;
                out.push_tri(RawTriPrim {
                    v0: c0,
                    v1: c2,
                    v2: c3,
                    rgba: style.rgba,
                    layer_id: style.layer_id,
                    viewport_id,
                    raw_order: order,
                    flags: tri_flags,
                    entity_idx,
                })?;
            } else {
                let pt = to_out([cx, cy]);
                out.push_line(RawLinePrim {
                    p0: pt,
                    p1: pt,
                    rgba: style.rgba,
                    layer_id: style.layer_id,
                    viewport_id,
                    lwt_01mm: style.lwt_01mm,
                    raw_order: order,
                    flags: LINE_FLAG_DOT_POINT
                        | dash_flag
                        | c.extra_line_flags
                        | style.line_color_flag(),
                    entity_idx,
                })?;
            }
            continue;
        }
        if span.s1 <= span.s0 + 1.0e-12 {
            continue;
        }
        while chord_idx < chords.len() && chords[chord_idx].s1 <= span.s0 + 1.0e-12 {
            chord_idx += 1;
        }
        let mut active: Option<(VarWidthRibbonEmitter, [f64; 2])> = None;
        let mut ci = chord_idx;
        while ci < chords.len() && chords[ci].s0 < span.s1 - 1.0e-12 {
            let c = chords[ci];
            let a = span.s0.max(c.s0);
            let b = span.s1.min(c.s1);
            if b > a + 1.0e-12 {
                let len = (c.s1 - c.s0).max(1.0e-12);
                let ta = ((a - c.s0) / len).clamp(0.0, 1.0);
                let tb = ((b - c.s0) / len).clamp(0.0, 1.0);
                let pa = [
                    c.p0[0] + (c.p1[0] - c.p0[0]) * ta,
                    c.p0[1] + (c.p1[1] - c.p0[1]) * ta,
                ];
                let pb = [
                    c.p0[0] + (c.p1[0] - c.p0[0]) * tb,
                    c.p0[1] + (c.p1[1] - c.p0[1]) * tb,
                ];
                let hwa = c.hw0 + (c.hw1 - c.hw0) * ta;
                let hwb = c.hw0 + (c.hw1 - c.hw0) * tb;
                if hwa > 1.0e-9 && hwb > 1.0e-9 {
                    let connected = active.as_ref().is_some_and(|(_, prev_end)| {
                        (prev_end[0] - pa[0]).abs() <= 1.0e-6
                            && (prev_end[1] - pa[1]).abs() <= 1.0e-6
                    });
                    if !connected {
                        if let Some((em, _)) = active.take() {
                            em.finish(to_out, out)?;
                        }
                        active = Some((
                            VarWidthRibbonEmitter::new(
                                can_close_loop,
                                style,
                                viewport_id,
                                order,
                                tri_flags,
                                entity_idx,
                            ),
                            pa,
                        ));
                    }
                    if let Some((ref mut em, ref mut last_end)) = active {
                        em.push_positive_segment(pa, pb, hwa, hwb, to_out, out)?;
                        *last_end = pb;
                    }
                } else {
                    if let Some((em, _)) = active.take() {
                        em.finish(to_out, out)?;
                    }
                    emit_tapered_segment(
                        pa,
                        pb,
                        hwa,
                        hwb,
                        dash_flag | c.extra_line_flags,
                        to_out,
                        style,
                        viewport_id,
                        order,
                        tri_flags,
                        entity_idx,
                        out,
                    )?;
                }
            }
            if c.s1 <= span.s1 + 1.0e-12 {
                ci += 1;
            } else {
                break;
            }
        }
        if let Some((em, _)) = active.take() {
            em.finish(to_out, out)?;
        }
        chord_idx = ci.min(chords.len().saturating_sub(1));
    }
    Ok(())
}

/// Emits a `RawTextPrim`, splitting multi-character runs into contiguous visible sub-runs when
/// an active `XCLIP` stack is present so clipped-out characters are excluded from `TXT0`.
fn push_text_clipped_split(
    fonts: &TextFontResources,
    prim: RawTextPrim,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError> {
    if out.clip_stack.is_empty() || prim.text.chars().count() <= 1 {
        return out.push_text(prim);
    }
    let raw_adv_sum: f64 = prim
        .text
        .chars()
        .map(|c| fonts.ttf_char_advance_for_family(&prim.font, c))
        .sum();
    let adv_scale = if raw_adv_sum > 1.0e-9 && prim.advance_units.is_finite() {
        prim.advance_units.max(0.1) / raw_adv_sum
    } else {
        1.0
    };
    let mut u_cursor = 0.0_f64;
    let mut sub_start_u = 0.0_f64;
    let mut sub_adv = 0.0_f64;
    let mut sub_text = String::new();

    for ch in prim.text.chars() {
        let du = (fonts.ttf_char_advance_for_family(&prim.font, ch) * adv_scale).max(1.0e-6);
        let c0 = [
            prim.anchor[0] + prim.basis_u[0] * u_cursor,
            prim.anchor[1] + prim.basis_u[1] * u_cursor,
        ];
        let c1 = [c0[0] + prim.basis_u[0] * du, c0[1] + prim.basis_u[1] * du];
        let c2 = [c0[0] + prim.basis_v[0], c0[1] + prim.basis_v[1]];
        let c3 = [c1[0] + prim.basis_v[0], c1[1] + prim.basis_v[1]];
        if clip_text_quad_bounds_wcs_on_plane([c0, c1, c2, c3], out.active_z_plane, &out.clip_stack)
            .is_some()
        {
            if sub_text.is_empty() {
                sub_start_u = u_cursor;
                sub_adv = 0.0;
            }
            sub_text.push(ch);
            sub_adv += du;
        } else if !sub_text.is_empty() {
            out.push_text(RawTextPrim {
                anchor: [
                    prim.anchor[0] + prim.basis_u[0] * sub_start_u,
                    prim.anchor[1] + prim.basis_u[1] * sub_start_u,
                ],
                basis_u: prim.basis_u,
                basis_v: prim.basis_v,
                advance_units: sub_adv.max(0.1),
                rgba: prim.rgba,
                is_aci7: prim.is_aci7,
                literal_color: prim.literal_color,
                layer_id: prim.layer_id,
                viewport_id: prim.viewport_id,
                decor_flags: prim.decor_flags,
                raw_order: prim.raw_order,
                text: std::mem::take(&mut sub_text),
                font: prim.font.clone(),
                entity_idx: prim.entity_idx,
            })?;
        }
        u_cursor += du;
    }
    if !sub_text.is_empty() {
        out.push_text(RawTextPrim {
            anchor: [
                prim.anchor[0] + prim.basis_u[0] * sub_start_u,
                prim.anchor[1] + prim.basis_u[1] * sub_start_u,
            ],
            basis_u: prim.basis_u,
            basis_v: prim.basis_v,
            advance_units: sub_adv.max(0.1),
            rgba: prim.rgba,
            is_aci7: prim.is_aci7,
            literal_color: prim.literal_color,
            layer_id: prim.layer_id,
            viewport_id: prim.viewport_id,
            decor_flags: prim.decor_flags,
            raw_order: prim.raw_order,
            text: sub_text,
            font: prim.font,
            entity_idx: prim.entity_idx,
        })?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_complex_linetype_texts<F>(
    ctx: &EmitContext<'_>,
    placements: &[ComplexTextPlacement],
    lt_complex: Option<&[Option<xcad_dwg_sandbox::ir::CadComplexLinetypeElement>]>,
    ltscale: f64,
    map_pt: &F,
    style: ResolvedStyle,
    order: u64,
    entity_idx: u32,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError>
where
    F: Fn([f64; 2]) -> [f64; 2],
{
    let Some(specs) = lt_complex else {
        return Ok(());
    };
    if placements.is_empty() || !ltscale.is_finite() || ltscale <= 1.0e-9 {
        return Ok(());
    }
    let codepage_enc = encoding_from_dwgcodepage(&ctx.doc.header.codepage);
    for pl in placements {
        if (pl.complex_flag & 0x02) == 0 {
            continue;
        }
        let Some(spec) = specs.get(pl.spec_idx).and_then(Option::as_ref) else {
            continue;
        };
        let label_text = truncate_ltype_text(&spec.text, MAX_LTYPE_SINGLE_TEXT_BYTES);
        if label_text.is_empty() {
            continue;
        }
        let style_upper = spec.style_name.trim().to_ascii_uppercase();
        let ts = ctx.lookup_text_style(&style_upper);
        let style_meta = ctx.lookup_style_meta(&style_upper);
        let style_fixed_h = style_meta
            .map(|m| m.fixed_height)
            .filter(|h| h.is_finite() && *h > 0.0)
            .unwrap_or(0.0);
        let base_h = if style_fixed_h > 0.0 {
            style_fixed_h
        } else {
            1.0
        };
        let elem_scale = if spec.scale.is_finite() && spec.scale > 0.0 {
            spec.scale
        } else {
            1.0
        };
        let h_txt = base_h * elem_scale * ltscale;
        if !h_txt.is_finite() || h_txt <= 1.0e-9 {
            continue;
        }
        let style_font = ts
            .map(|s| {
                if !s.bigfont_file.trim().is_empty() && is_engineering_rebar_font(&s.bigfont_file) {
                    s.bigfont_file.as_str()
                } else {
                    s.font_file.as_str()
                }
            })
            .unwrap_or("");
        let ttf_family = style_meta.map(|m| m.ttf_family.as_str()).unwrap_or("");
        let prefer_ttf_ascii =
            is_truetype_cjk_style(ts.map(|s| s.font_file.as_str()).unwrap_or(""), ttf_family)
                && (style_font.trim().is_empty() || !is_engineering_rebar_font(style_font));
        let width_factor = ts
            .map(|s| s.width_factor)
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(1.0);
        let oblique_rad = ts
            .map(|s| s.oblique_rad)
            .filter(|a| a.is_finite())
            .unwrap_or(0.0);

        let theta_seg = if pl.seg_angle_rad.is_finite() {
            pl.seg_angle_rad
        } else {
            0.0
        };
        let (sin_s, cos_s) = theta_seg.sin_cos();
        let t_vec = [cos_s, sin_s];
        let n_vec = [-sin_s, cos_s];
        let off_x = if spec.offset_x.is_finite() {
            spec.offset_x * ltscale
        } else {
            0.0
        };
        let off_y = if spec.offset_y.is_finite() {
            spec.offset_y * ltscale
        } else {
            0.0
        };
        let p_base = [
            pl.cursor_pos[0] + off_x * t_vec[0] + off_y * n_vec[0],
            pl.cursor_pos[1] + off_x * t_vec[1] + off_y * n_vec[1],
        ];
        let spec_rot = if spec.rotation_rad.is_finite() {
            spec.rotation_rad
        } else {
            0.0
        };
        let theta_raw = if (pl.complex_flag & 0x01) != 0 {
            spec_rot
        } else {
            theta_seg + spec_rot
        };
        let (mut theta_txt, mut p_txt) = (theta_raw, p_base);
        if (pl.complex_flag & 0x08) != 0 {
            let (sin_r, cos_r) = theta_raw.sin_cos();
            if cos_r < -1.0e-6 || (cos_r.abs() <= 1.0e-6 && sin_r < -1.0e-6) {
                let w_est = measure_single_line_text_width(
                    ctx.fonts,
                    label_text,
                    style_font,
                    prefer_ttf_ascii,
                    codepage_enc,
                    h_txt,
                    width_factor,
                );
                let u_raw = [cos_r, sin_r];
                let v_raw = [-sin_r, cos_r];
                p_txt = [
                    p_base[0] + w_est * u_raw[0] + h_txt * v_raw[0],
                    p_base[1] + w_est * u_raw[1] + h_txt * v_raw[1],
                ];
                theta_txt = theta_raw + std::f64::consts::PI;
            }
        }

        let routed = route_single_line_text_for_style_with_ttf_search(
            ctx.fonts,
            label_text,
            style_font,
            prefer_ttf_ascii,
            codepage_enc,
            p_txt,
            p_txt,
            h_txt,
            theta_txt,
            width_factor,
            oblique_rad,
            0,
            0,
            out.collect_search,
        );
        for s in &routed.shx_strokes {
            out.push_line(RawLinePrim {
                p0: map_pt(s.p0),
                p1: map_pt(s.p1),
                rgba: style.rgba,
                layer_id: style.layer_id,
                viewport_id: ctx.viewport_id,
                lwt_01mm: 0,
                raw_order: order,
                flags: LINE_FLAG_GLYPH_STROKE | style.line_color_flag(),
                entity_idx,
            })?;
        }
        for run in &routed.ttf_runs {
            let p0 = map_pt(run.anchor);
            let pu = map_pt([
                run.anchor[0] + run.basis_u[0],
                run.anchor[1] + run.basis_u[1],
            ]);
            let pv = map_pt([
                run.anchor[0] + run.basis_v[0],
                run.anchor[1] + run.basis_v[1],
            ]);
            push_text_clipped_split(
                ctx.fonts,
                RawTextPrim {
                    anchor: p0,
                    basis_u: [pu[0] - p0[0], pu[1] - p0[1]],
                    basis_v: [pv[0] - p0[0], pv[1] - p0[1]],
                    advance_units: run.advance_units,
                    rgba: style.rgba,
                    is_aci7: style.is_aci7,
                    literal_color: style.literal_color,
                    layer_id: style.layer_id,
                    viewport_id: ctx.viewport_id,
                    decor_flags: run.decor_flags,
                    raw_order: order,
                    text: run.text.clone(),
                    font: run.font_name.clone(),
                    entity_idx,
                },
                out,
            )?;
        }
    }
    Ok(())
}

#[inline]
fn for_each_model_prim_bbox(collector: &LayoutCollector, mut f: impl FnMut([f64; 4])) {
    for l in &collector.lines {
        if l.viewport_id == 0 {
            f([
                l.p0[0].min(l.p1[0]),
                l.p0[1].min(l.p1[1]),
                l.p0[0].max(l.p1[0]),
                l.p0[1].max(l.p1[1]),
            ]);
        }
    }
    for t in &collector.tris {
        if t.viewport_id == 0 {
            f([
                t.v0[0].min(t.v1[0]).min(t.v2[0]),
                t.v0[1].min(t.v1[1]).min(t.v2[1]),
                t.v0[0].max(t.v1[0]).max(t.v2[0]),
                t.v0[1].max(t.v1[1]).max(t.v2[1]),
            ]);
        }
    }
    for txt in &collector.texts {
        if txt.viewport_id == 0 {
            let adv = txt.advance_units.max(0.1);
            let c0 = txt.anchor;
            let c1 = [c0[0] + txt.basis_u[0] * adv, c0[1] + txt.basis_u[1] * adv];
            let c2 = [c0[0] + txt.basis_v[0], c0[1] + txt.basis_v[1]];
            let c3 = [c1[0] + txt.basis_v[0], c1[1] + txt.basis_v[1]];
            f([
                c0[0].min(c1[0]).min(c2[0]).min(c3[0]),
                c0[1].min(c1[1]).min(c2[1]).min(c3[1]),
                c0[0].max(c1[0]).max(c2[0]).max(c3[0]),
                c0[1].max(c1[1]).max(c2[1]).max(c3[1]),
            ]);
        }
    }
    for img in &collector.images {
        if img.viewport_id == 0 {
            if img.clip_polygon.len() >= 3 && (img.flags & IMG_FLAG_CLIP_INVERTED) == 0 {
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for &pt in &img.clip_polygon {
                    min_x = min_x.min(pt[0]);
                    min_y = min_y.min(pt[1]);
                    max_x = max_x.max(pt[0]);
                    max_y = max_y.max(pt[1]);
                }
                if min_x.is_finite() {
                    f([min_x, min_y, max_x, max_y]);
                }
            } else {
                let c0 = img.origin;
                let c1 = [c0[0] + img.u_extent[0], c0[1] + img.u_extent[1]];
                let c2 = [c0[0] + img.v_extent[0], c0[1] + img.v_extent[1]];
                let c3 = [c1[0] + img.v_extent[0], c1[1] + img.v_extent[1]];
                f([
                    c0[0].min(c1[0]).min(c2[0]).min(c3[0]),
                    c0[1].min(c1[1]).min(c2[1]).min(c3[1]),
                    c0[0].max(c1[0]).max(c2[0]).max(c3[0]),
                    c0[1].max(c1[1]).max(c2[1]).max(c3[1]),
                ]);
            }
        }
    }
}

const MAX_DISJOINT_PAIR_OPS: usize = 65_536;

fn polygon_aabb(poly: &[[f64; 2]]) -> [f64; 4] {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &p in poly {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    [min_x, min_y, max_x, max_y]
}

/// Returns `true` iff EVERY contour loop in `loops` is strictly disjoint from `hole` within the
/// shared `remaining_pair_ops` budget.
fn all_loops_strictly_disjoint(
    loops: &[Vec<[f64; 2]>],
    hole: &[[f64; 2]],
    remaining_pair_ops: &mut usize,
) -> bool {
    if loops.is_empty() || hole.len() < 3 {
        return false;
    }
    let hole_aabb = polygon_aabb(hole);
    if !hole_aabb[0].is_finite() {
        return false;
    }
    loops
        .iter()
        .all(|lp| polygons_strictly_disjoint_with_budget(lp, hole, hole_aabb, remaining_pair_ops))
}

/// Returns `true` iff simple 2D polygons `a` and `b` are strictly disjoint (no shared/touching
/// vertices or edges and neither polygon encloses any vertex of the other).
///
/// Uses an `O(n + m)` AABB fast-exit and caps exact pairwise checks against `remaining_pair_ops`
/// (`MAX_DISJOINT_PAIR_OPS = 65,536`), falling back conservatively to `false` for adversarial
/// high-vertex pairs whose AABBs overlap.
fn polygons_strictly_disjoint_with_budget(
    a: &[[f64; 2]],
    b: &[[f64; 2]],
    bb: [f64; 4],
    remaining_pair_ops: &mut usize,
) -> bool {
    if a.len() < 3 || b.len() < 3 {
        return false;
    }
    let ba = polygon_aabb(a);
    if !ba[0].is_finite() || !bb[0].is_finite() {
        return false;
    }
    if ba[2] < bb[0] - 1.0e-9
        || bb[2] < ba[0] - 1.0e-9
        || ba[3] < bb[1] - 1.0e-9
        || bb[3] < ba[1] - 1.0e-9
    {
        return true;
    }
    let pair_ops = a.len().saturating_mul(b.len());
    if pair_ops > *remaining_pair_ops {
        *remaining_pair_ops = 0;
        return false;
    }
    *remaining_pair_ops -= pair_ops;
    let point_on_seg = |p: [f64; 2], s0: [f64; 2], s1: [f64; 2]| -> bool {
        let dx = s1[0] - s0[0];
        let dy = s1[1] - s0[1];
        let len_sq = dx * dx + dy * dy;
        let eps = 1.0e-9 * len_sq.sqrt().max(1.0);
        if len_sq <= 1.0e-18 {
            return (p[0] - s0[0]).hypot(p[1] - s0[1]) <= 1.0e-9;
        }
        let cross = ((p[0] - s0[0]) * dy - (p[1] - s0[1]) * dx).abs();
        if cross > eps * len_sq.sqrt() {
            return false;
        }
        let dot = (p[0] - s0[0]) * dx + (p[1] - s0[1]) * dy;
        dot >= -eps * len_sq.sqrt() && dot <= len_sq + eps * len_sq.sqrt()
    };
    let point_in_or_on_poly = |p: [f64; 2], poly: &[[f64; 2]]| -> bool {
        let n = poly.len();
        let mut inside = false;
        for i in 0..n {
            let v0 = poly[i];
            let v1 = poly[(i + 1) % n];
            if point_on_seg(p, v0, v1) {
                return true;
            }
            let cond = (v0[1] > p[1]) != (v1[1] > p[1]);
            if cond {
                let x_int = v0[0] + (p[1] - v0[1]) * (v1[0] - v0[0]) / (v1[1] - v0[1]);
                if p[0] < x_int {
                    inside = !inside;
                }
            }
        }
        inside
    };
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| -> f64 {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let segs_intersect = |a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]| -> bool {
        if a0[0].max(a1[0]) < b0[0].min(b1[0]) - 1.0e-9
            || b0[0].max(b1[0]) < a0[0].min(a1[0]) - 1.0e-9
            || a0[1].max(a1[1]) < b0[1].min(b1[1]) - 1.0e-9
            || b0[1].max(b1[1]) < a0[1].min(a1[1]) - 1.0e-9
        {
            return false;
        }
        let o1 = orient(a0, a1, b0);
        let o2 = orient(a0, a1, b1);
        let o3 = orient(b0, b1, a0);
        let o4 = orient(b0, b1, a1);
        if (o1 > 0.0 && o2 < 0.0 || o1 < 0.0 && o2 > 0.0)
            && (o3 > 0.0 && o4 < 0.0 || o3 < 0.0 && o4 > 0.0)
        {
            return true;
        }
        point_on_seg(b0, a0, a1)
            || point_on_seg(b1, a0, a1)
            || point_on_seg(a0, b0, b1)
            || point_on_seg(a1, b0, b1)
    };

    for &p in a {
        if point_in_or_on_poly(p, b) {
            return false;
        }
    }
    for &p in b {
        if point_in_or_on_poly(p, a) {
            return false;
        }
    }
    let na = a.len();
    let nb = b.len();
    for i in 0..na {
        let a0 = a[i];
        let a1 = a[(i + 1) % na];
        for j in 0..nb {
            let b0 = b[j];
            let b1 = b[(j + 1) % nb];
            if segs_intersect(a0, a1, b0, b1) {
                return false;
            }
        }
    }
    true
}

/// Scale-invariant entity-level Model Space extents outlier filter (`P05..P95` core +
/// 8-connected spatial cluster rescue + core primitive-mass guard).
///
/// Uses bounded strided quantile sampling (`<= 65,536` entities, `O(M)` `select_nth_unstable_by`)
/// and zero-copy streaming classification so million-entity drawings consume `<= 3 MiB` RAM.
fn compute_entity_level_robust_extents(
    top_level_entities: &[TopLevelModelEntity],
    raw_extents: [f64; 4],
) -> Option<[f64; 4]> {
    const MIN_ENTITIES: usize = 20;
    const MAX_SAMPLE: usize = 65_536;
    if top_level_entities.len() < MIN_ENTITIES {
        return None;
    }

    let is_valid_ent = |ent: &TopLevelModelEntity| -> Option<([f64; 4], f64, f64)> {
        let [b0, b1, b2, b3] = ent.bbox;
        if !b0.is_finite() || !b1.is_finite() || !b2.is_finite() || !b3.is_finite() {
            return None;
        }
        let cx = 0.5 * (b0 + b2);
        let cy = 0.5 * (b1 + b3);
        if !cx.is_finite() || !cy.is_finite() {
            return None;
        }
        Some(([b0, b1, b2, b3], cx, cy))
    };

    // Pass 1: count valid finite top-level entities with zero allocation.
    let mut n = 0usize;
    for ent in top_level_entities {
        if is_valid_ent(ent).is_some() {
            n += 1;
        }
    }
    if n < MIN_ENTITIES {
        return None;
    }

    // Pass 2: bounded-memory strided quantile sample (`<= MAX_SAMPLE` centers, `<= 2*MAX_SAMPLE` endpoints).
    let sample_cap = n.min(MAX_SAMPLE);
    let mut xs: Vec<f64> = Vec::with_capacity(sample_cap);
    let mut ys: Vec<f64> = Vec::with_capacity(sample_cap);
    let mut x_ends: Vec<f64> = Vec::with_capacity(sample_cap * 2);
    let mut y_ends: Vec<f64> = Vec::with_capacity(sample_cap * 2);

    let mut valid_idx = 0usize;
    let mut next_sample_idx = 0usize;
    for ent in top_level_entities {
        let Some(([b0, b1, b2, b3], cx, cy)) = is_valid_ent(ent) else {
            continue;
        };
        if valid_idx == next_sample_idx && xs.len() < sample_cap {
            xs.push(cx);
            ys.push(cy);
            x_ends.push(b0);
            x_ends.push(b2);
            y_ends.push(b1);
            y_ends.push(b3);
            next_sample_idx = (xs.len() * n) / sample_cap;
        }
        valid_idx += 1;
    }

    let m = xs.len();
    if m < MIN_ENTITIES {
        return None;
    }

    // Extract p05, median, and p95 in O(M) via `select_nth_unstable_by` without full sorting.
    let p05_idx = ((m as f64) * 0.05).floor() as usize;
    let med_idx = m / 2;
    let p95_idx = (((m as f64) * 0.95).floor() as usize).min(m - 1);

    xs.select_nth_unstable_by(p05_idx, f64::total_cmp);
    let xp05 = xs[p05_idx];
    xs[p05_idx..].select_nth_unstable_by(med_idx - p05_idx, f64::total_cmp);
    let med_x = xs[med_idx];
    let xp95 = *xs[med_idx..]
        .select_nth_unstable_by(p95_idx - med_idx, f64::total_cmp)
        .1;

    ys.select_nth_unstable_by(p05_idx, f64::total_cmp);
    let yp05 = ys[p05_idx];
    ys[p05_idx..].select_nth_unstable_by(med_idx - p05_idx, f64::total_cmp);
    let med_y = ys[med_idx];
    let yp95 = *ys[med_idx..]
        .select_nth_unstable_by(p95_idx - med_idx, f64::total_cmp)
        .1;

    let e_len = x_ends.len();
    let ep05_idx = ((e_len as f64) * 0.05).floor() as usize;
    let ep95_idx = (((e_len as f64) * 0.95).floor() as usize).min(e_len - 1);
    x_ends.select_nth_unstable_by(ep05_idx, f64::total_cmp);
    let x_ep05 = x_ends[ep05_idx];
    let x_ep95 = *x_ends[ep05_idx..]
        .select_nth_unstable_by(ep95_idx - ep05_idx, f64::total_cmp)
        .1;

    y_ends.select_nth_unstable_by(ep05_idx, f64::total_cmp);
    let y_ep05 = y_ends[ep05_idx];
    let y_ep95 = *y_ends[ep05_idx..]
        .select_nth_unstable_by(ep95_idx - ep05_idx, f64::total_cmp)
        .1;

    let center_span = (xp95 - xp05).max(yp95 - yp05);
    let end_span = (x_ep95 - x_ep05).max(y_ep95 - y_ep05);
    let core_span = center_span.max(end_span).max(1.0);

    let raw_span = (raw_extents[2] - raw_extents[0])
        .max(raw_extents[3] - raw_extents[1])
        .max(0.0);
    if raw_span <= core_span * 4.5 {
        return Some(raw_extents);
    }

    let core_min_x = x_ep05 - core_span * 0.5;
    let core_max_x = x_ep95 + core_span * 0.5;
    let core_min_y = y_ep05 - core_span * 0.5;
    let core_max_y = y_ep95 + core_span * 0.5;

    let max_dist = core_span * 5.0;
    let max_ent_span = max_dist * 2.0;
    let max_baseline_span = core_span * 1000.0;
    let max_cluster_coord_dist = core_span * 200.0;
    let max_sparse_prim_cluster_dist = core_span * 50.0;

    let mut in_min_x = f64::INFINITY;
    let mut in_min_y = f64::INFINITY;
    let mut in_max_x = f64::NEG_INFINITY;
    let mut in_max_y = f64::NEG_INFINITY;
    let mut in_count = 0usize;
    let mut in_prim_weight = 0u128;
    let mut total_all_prim_weight = 0u128;
    let mut total_valid_prim_weight = 0u128;
    let mut candidates_prim_weight = 0u128;
    // Stores indices into `top_level_entities` only for the sparse candidate set (zero full copy).
    let mut candidates: Vec<usize> = Vec::new();

    for (idx, ent) in top_level_entities.iter().enumerate() {
        let Some(([b0, b1, b2, b3], cx, cy)) = is_valid_ent(ent) else {
            continue;
        };
        let bw = (b2 - b0).max(0.0);
        let bh = (b3 - b1).max(0.0);
        let w = ent.prim_count.max(1) as u128;
        total_all_prim_weight = total_all_prim_weight.saturating_add(w);
        let dx = (cx - med_x).abs();
        let dy = (cy - med_y).abs();
        let intersects_core =
            b2 >= core_min_x && b0 <= core_max_x && b3 >= core_min_y && b1 <= core_max_y;
        let is_normal_inlier =
            dx <= max_dist && dy <= max_dist && bw <= max_ent_span && bh <= max_ent_span;
        let is_core_baseline = intersects_core
            && dx <= max_dist
            && dy <= max_dist
            && bw <= max_baseline_span
            && bh <= max_baseline_span;

        if is_normal_inlier || is_core_baseline {
            in_min_x = in_min_x.min(b0);
            in_min_y = in_min_y.min(b1);
            in_max_x = in_max_x.max(b2);
            in_max_y = in_max_y.max(b3);
            in_count += 1;
            in_prim_weight = in_prim_weight.saturating_add(w);
            total_valid_prim_weight = total_valid_prim_weight.saturating_add(w);
        } else if bw <= max_ent_span
            && bh <= max_ent_span
            && dx <= max_cluster_coord_dist
            && dy <= max_cluster_coord_dist
        {
            candidates.push(idx);
            total_valid_prim_weight = total_valid_prim_weight.saturating_add(w);
            candidates_prim_weight = candidates_prim_weight.saturating_add(w);
        }
    }

    // Rescue substantial secondary clusters (e.g. multi-sheet layouts or single-INSERT sheets)
    // via entity count, primitive weight, or moderate-distance sheet-strip geometry, while
    // discarding isolated drafting garbage and extreme (> 200 * core_span) outliers.
    let min_cluster_ents = 10usize.max((n * 2).div_ceil(100));
    let min_cluster_prims = 10u128.max(total_valid_prim_weight.saturating_mul(2).div_ceil(100));
    let max_sheet_strip_dist = core_span * 30.0;
    if candidates.len() >= min_cluster_ents
        || candidates_prim_weight >= min_cluster_prims
        || candidates.len() >= 8
        || candidates_prim_weight >= 256
    {
        let cell_size = core_span * 2.0;
        let mut cell_map: std::collections::BTreeMap<(i64, i64), Vec<usize>> =
            std::collections::BTreeMap::new();
        for &cand_idx in &candidates {
            let [b0, b1, b2, b3] = top_level_entities[cand_idx].bbox;
            let cx = 0.5 * (b0 + b2);
            let cy = 0.5 * (b1 + b3);
            let gx = ((cx - med_x) / cell_size).floor() as i64;
            let gy = ((cy - med_y) / cell_size).floor() as i64;
            cell_map.entry((gx, gy)).or_default().push(cand_idx);
        }

        struct CandidateComp {
            items: Vec<usize>,
            prim_weight: u128,
            bbox: [f64; 4],
            rescue_base: bool,
            strip_eligible: bool,
            accepted: bool,
        }
        let mut components: Vec<CandidateComp> = Vec::new();
        let mut visited: std::collections::BTreeSet<(i64, i64)> = std::collections::BTreeSet::new();
        let keys: Vec<(i64, i64)> = cell_map.keys().copied().collect();
        for start_key in keys {
            if !visited.insert(start_key) {
                continue;
            }
            let mut queue = std::collections::VecDeque::new();
            queue.push_back(start_key);
            let mut comp_items: Vec<usize> = Vec::new();
            let mut comp_prim_weight = 0u128;

            while let Some((cx_cell, cy_cell)) = queue.pop_front() {
                if let Some(items) = cell_map.get(&(cx_cell, cy_cell)) {
                    for &item_idx in items {
                        comp_items.push(item_idx);
                        comp_prim_weight = comp_prim_weight
                            .saturating_add(top_level_entities[item_idx].prim_count.max(1) as u128);
                    }
                }
                for ox in -1..=1 {
                    for oy in -1..=1 {
                        if ox == 0 && oy == 0 {
                            continue;
                        }
                        let nk = (cx_cell + ox, cy_cell + oy);
                        if cell_map.contains_key(&nk) && visited.insert(nk) {
                            queue.push_back(nk);
                        }
                    }
                }
            }

            let mut bbox = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for &item_idx in &comp_items {
                let [b0, b1, b2, b3] = top_level_entities[item_idx].bbox;
                bbox[0] = bbox[0].min(b0);
                bbox[1] = bbox[1].min(b1);
                bbox[2] = bbox[2].max(b2);
                bbox[3] = bbox[3].max(b3);
            }
            let rescue_by_entities = comp_items.len() >= min_cluster_ents;
            let rescue_by_prims = comp_prim_weight >= min_cluster_prims
                && comp_items.iter().all(|&item_idx| {
                    let [b0, b1, b2, b3] = top_level_entities[item_idx].bbox;
                    let cx = 0.5 * (b0 + b2);
                    let cy = 0.5 * (b1 + b3);
                    (cx - med_x).abs() <= max_sparse_prim_cluster_dist
                        && (cy - med_y).abs() <= max_sparse_prim_cluster_dist
                });
            let strip_eligible = (comp_prim_weight >= 256 || comp_items.len() >= 8)
                && comp_items.iter().all(|&item_idx| {
                    let [b0, b1, b2, b3] = top_level_entities[item_idx].bbox;
                    let cx = 0.5 * (b0 + b2);
                    let cy = 0.5 * (b1 + b3);
                    (cx - med_x).abs() <= max_sheet_strip_dist
                        && (cy - med_y).abs() <= max_sheet_strip_dist
                });
            components.push(CandidateComp {
                items: comp_items,
                prim_weight: comp_prim_weight,
                bbox,
                rescue_base: rescue_by_entities || rescue_by_prims,
                strip_eligible,
                accepted: false,
            });
        }

        // Phase 1 (order-independent): accept entity/primitive-threshold clusters first.
        for comp in &mut components {
            if comp.rescue_base {
                in_min_x = in_min_x.min(comp.bbox[0]);
                in_min_y = in_min_y.min(comp.bbox[1]);
                in_max_x = in_max_x.max(comp.bbox[2]);
                in_max_y = in_max_y.max(comp.bbox[3]);
                in_count += comp.items.len();
                in_prim_weight = in_prim_weight.saturating_add(comp.prim_weight);
                comp.accepted = true;
            }
        }
        // Phase 2 (fixpoint): iteratively accept continuing sheet strips whose gap to the kept
        // bounds is <= `2 * max(core_span, strip_span)`, independent of cell-traversal order.
        loop {
            let mut changed = false;
            for comp in &mut components {
                if comp.accepted || !comp.strip_eligible {
                    continue;
                }
                let [c0, c1, c2, c3] = comp.bbox;
                let gap_x = (c0 - in_max_x).max(in_min_x - c2).max(0.0);
                let gap_y = (c1 - in_max_y).max(in_min_y - c3).max(0.0);
                let strip_span = (c2 - c0).max(c3 - c1);
                if !in_min_x.is_finite() || gap_x.max(gap_y) <= 2.0 * core_span.max(strip_span) {
                    in_min_x = in_min_x.min(c0);
                    in_min_y = in_min_y.min(c1);
                    in_max_x = in_max_x.max(c2);
                    in_max_y = in_max_y.max(c3);
                    in_count += comp.items.len();
                    in_prim_weight = in_prim_weight.saturating_add(comp.prim_weight);
                    comp.accepted = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    let min_in_count = (n * 85).div_ceil(100);
    // Require kept core + rescued clusters to retain >= 85% of top-level entities AND
    // substantial primitive mass (>= 20% of all primitives OR >= 10,000 real core primitives).
    // This protects drawings where one valid main-plan INSERT sits alongside sparse origin ticks
    // (tiny core prim mass) while still rejecting a single astronomically scaled stray INSERT
    // whose tessellation inflates to >50% of total primitives around a dense real drawing core.
    let core_has_substantial_prims =
        in_prim_weight.saturating_mul(5) >= total_all_prim_weight || in_prim_weight >= 10_000;
    if in_count >= min_in_count
        && in_count < n
        && core_has_substantial_prims
        && in_min_x.is_finite()
        && in_min_y.is_finite()
        && in_max_x.is_finite()
        && in_max_y.is_finite()
    {
        Some([in_min_x, in_min_y, in_max_x, in_max_y])
    } else {
        Some(raw_extents)
    }
}

fn is_valid_2d_bounds(mn: [f64; 2], mx: [f64; 2]) -> bool {
    mn[0].is_finite()
        && mn[1].is_finite()
        && mx[0].is_finite()
        && mx[1].is_finite()
        && mx[0] > mn[0] + 1.0e-6
        && mx[1] > mn[1] + 1.0e-6
        && mn[0].abs() < 1.0e15
        && mx[0].abs() < 1.0e15
        && mn[1].abs() < 1.0e15
        && mx[1].abs() < 1.0e15
}

fn is_valid_paper_bounds(mn: [f64; 2], mx: [f64; 2]) -> bool {
    const MAX_PAPER_BOUND: f64 = 1.0e12;
    is_valid_2d_bounds(mn, mx)
        && mn[0].abs() <= MAX_PAPER_BOUND
        && mx[0].abs() <= MAX_PAPER_BOUND
        && mn[1].abs() <= MAX_PAPER_BOUND
        && mx[1].abs() <= MAX_PAPER_BOUND
}

fn include_bulge_arc_extrema(
    a: [f64; 2],
    b: [f64; 2],
    bulge: f64,
    elevation: f64,
    include_ocs: &mut impl FnMut([f64; 3]),
) {
    if !bulge.is_finite() || bulge.abs() <= 1.0e-6 {
        return;
    }
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let chord = dx.hypot(dy);
    if !chord.is_finite() || chord <= 1.0e-9 {
        return;
    }
    let theta = 4.0 * bulge.atan();
    let half_theta = 0.5 * theta;
    let sin_half = half_theta.sin();
    if sin_half.abs() <= 1.0e-9 {
        return;
    }
    let radius = (0.5 * chord / sin_half).abs();
    if !radius.is_finite() || radius > MAX_SANE_WCS_COORD {
        return;
    }
    let cot_half = half_theta.cos() / sin_half;
    let mx = 0.5 * (a[0] + b[0]);
    let my = 0.5 * (a[1] + b[1]);
    let cx = mx - 0.5 * dy * cot_half;
    let cy = my + 0.5 * dx * cot_half;
    let start_ang = (a[1] - cy).atan2(a[0] - cx);
    let end_ang = start_ang + theta;
    let (lo, hi) = if theta >= 0.0 {
        (start_ang, end_ang)
    } else {
        (end_ang, start_ang)
    };
    let tau = core::f64::consts::TAU;
    for k in 0..4 {
        let base = (k as f64) * core::f64::consts::FRAC_PI_2;
        let turns = ((lo - base) / tau).ceil();
        let cand = base + turns * tau;
        if cand >= lo - 1.0e-9 && cand <= hi + 1.0e-9 {
            include_ocs([
                cx + radius * cand.cos(),
                cy + radius * cand.sin(),
                elevation,
            ]);
        }
    }
}

fn coarse_layer_visible(
    layer_name: &str,
    depth: usize,
    layer_index: &HashMap<String, (u16, CadLayer)>,
) -> bool {
    if depth > 0 && (layer_name.is_empty() || layer_name == "0") {
        return true;
    }
    match layer_index.get(&layer_name.to_ascii_uppercase()) {
        Some((_, lyr)) => lyr.visible && !lyr.frozen,
        None => true,
    }
}

type CoarseBlockBoundsCache = HashMap<(String, usize), Option<([f64; 4], usize)>>;

fn collect_entity_coarse_box(
    doc: &CadDocument,
    ent: &CadEntity,
    layer_index: &HashMap<String, (u16, CadLayer)>,
    block_cache: &mut CoarseBlockBoundsCache,
    visiting: &mut HashSet<String>,
    depth: usize,
) -> Option<([f64; 4], usize)> {
    if ent.common.invisible || !coarse_layer_visible(&ent.common.layer, depth, layer_index) {
        return None;
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut prim_est = 1usize;
    let mut include = |x: f64, y: f64| {
        if x.is_finite()
            && y.is_finite()
            && x.abs() <= MAX_SANE_WCS_COORD
            && y.abs() <= MAX_SANE_WCS_COORD
        {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    };
    let extrusion = ent.common.extrusion;
    let mut include_ocs = |p: [f64; 3]| {
        let w = ocs_to_wcs(p, extrusion);
        include(w[0], w[1]);
    };

    match &ent.kind {
        CadEntityKind::Line { start, end } => {
            include(start[0], start[1]);
            include(end[0], end[1]);
        }
        CadEntityKind::Point { pos } => {
            include(pos[0], pos[1]);
        }
        CadEntityKind::Circle { center, radius } => {
            let r = radius.abs();
            if r.is_finite() && r < MAX_SANE_WCS_COORD {
                let c = ocs_to_wcs(*center, extrusion);
                include(c[0] - r, c[1] - r);
                include(c[0] + r, c[1] + r);
            }
        }
        CadEntityKind::Arc {
            center,
            radius,
            start_angle_rad,
            end_angle_rad,
        } => {
            let r = radius.abs();
            if r.is_finite() && r < MAX_SANE_WCS_COORD {
                let sweep = (*end_angle_rad - *start_angle_rad).rem_euclid(TAU);
                let sweep = if sweep <= 1.0e-9 { TAU } else { sweep };
                let bb =
                    swept_arc_bbox_f64([center[0], center[1]], r, *start_angle_rad, sweep, false);
                let corners = [
                    [bb[0], bb[1]],
                    [bb[2], bb[1]],
                    [bb[2], bb[3]],
                    [bb[0], bb[3]],
                ];
                for pt in corners {
                    let w = ocs_to_wcs([pt[0], pt[1], center[2]], extrusion);
                    include(w[0], w[1]);
                }
            }
        }
        CadEntityKind::Ellipse {
            center, major_axis, ..
        } => {
            let r = major_axis[0].hypot(major_axis[1]);
            if r.is_finite() && r < MAX_SANE_WCS_COORD {
                include(center[0] - r, center[1] - r);
                include(center[0] + r, center[1] + r);
            }
        }
        CadEntityKind::LwPolyline {
            vertices,
            closed,
            elevation,
            ..
        } => {
            prim_est = vertices.len().max(1);
            for i in 0..vertices.len() {
                let v = vertices[i];
                include_ocs([v.x, v.y, *elevation]);
                if v.bulge.is_finite() && v.bulge.abs() > 1.0e-6 {
                    let next_idx = if i + 1 < vertices.len() {
                        Some(i + 1)
                    } else if *closed && vertices.len() >= 2 {
                        Some(0)
                    } else {
                        None
                    };
                    if let Some(ni) = next_idx {
                        let b = vertices[ni];
                        include_bulge_arc_extrema(
                            [v.x, v.y],
                            [b.x, b.y],
                            v.bulge,
                            *elevation,
                            &mut include_ocs,
                        );
                    }
                }
            }
        }
        CadEntityKind::Spline {
            control_points,
            fit_points,
            ..
        } => {
            prim_est = control_points.len().max(fit_points.len()).max(1);
            for p in control_points {
                include(p[0], p[1]);
            }
            for p in fit_points {
                include(p[0], p[1]);
            }
        }
        CadEntityKind::Hatch {
            loops, elevation, ..
        } => {
            for lp in loops {
                prim_est = prim_est.saturating_add(lp.vertices.len());
                for v in &lp.vertices {
                    include_ocs([v.x, v.y, *elevation]);
                }
            }
        }
        CadEntityKind::Solid { corners, elevation } => {
            for p in corners {
                include_ocs([p[0], p[1], *elevation]);
            }
        }
        CadEntityKind::Text {
            ins_pt,
            align_pt,
            height,
            rotation_rad,
            width_factor,
            horiz_align,
            vert_align,
            style,
            raw_text,
            ..
        } => {
            include_ocs(*ins_pt);
            let h = xcad_dwg_sandbox::resolve_effective_local_text_height(
                *height,
                doc.style_fixed_height(style),
                xcad_dwg_sandbox::DEFAULT_FALLBACK_TEXT_HEIGHT,
            );
            let wf = if width_factor.is_finite() && *width_factor > 0.05 {
                width_factor.clamp(0.05, 20.0)
            } else {
                1.0
            };
            let chars = raw_text.chars().count().max(1) as f64;
            let est_w = (chars * h * wf * 0.85).min(MAX_SANE_WCS_COORD * 0.1);
            let (sr, cr) = if rotation_rad.is_finite() {
                rotation_rad.sin_cos()
            } else {
                (0.0, 1.0)
            };
            let anchor = if *horiz_align != 0 || *vert_align != 0 {
                include_ocs([align_pt[0], align_pt[1], ins_pt[2]]);
                [align_pt[0], align_pt[1]]
            } else {
                [ins_pt[0], ins_pt[1]]
            };
            let (x0, x1) = match *horiz_align {
                1 | 4 => (-0.5 * est_w, 0.5 * est_w),
                2 => (-est_w, 0.0),
                _ => (0.0, est_w),
            };
            let (y0, y1) = match (*horiz_align, *vert_align) {
                (4, _) | (_, 2) => (-0.5 * h, 0.5 * h),
                (_, 3) => (-h, 0.0),
                _ => (0.0, h),
            };
            for [lx, ly] in [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] {
                include_ocs([
                    anchor[0] + lx * cr - ly * sr,
                    anchor[1] + lx * sr + ly * cr,
                    ins_pt[2],
                ]);
            }
        }
        CadEntityKind::MText {
            ins_pt,
            x_axis_dir,
            height,
            rect_width,
            attachment,
            style,
            raw_text,
            ..
        } => {
            include(ins_pt[0], ins_pt[1]);
            let h = xcad_dwg_sandbox::resolve_effective_local_text_height(
                *height,
                doc.style_fixed_height(style),
                xcad_dwg_sandbox::DEFAULT_FALLBACK_TEXT_HEIGHT,
            );
            let chars = raw_text.chars().count().max(1) as f64;
            let w = if rect_width.is_finite() && *rect_width > h * 0.5 {
                *rect_width
            } else {
                (chars * h * 0.85).min(MAX_SANE_WCS_COORD * 0.1)
            };
            let approx_lines = (raw_text.matches("\\P").count() + 1) as f64;
            let total_h = (approx_lines * h * 1.67).min(MAX_SANE_WCS_COORD * 0.1);
            let rot = x_axis_dir[1].atan2(x_axis_dir[0]);
            let (sr, cr) = if rot.is_finite() {
                rot.sin_cos()
            } else {
                (0.0, 1.0)
            };
            let (x0, x1) = match *attachment {
                2 | 5 | 8 => (-0.5 * w, 0.5 * w),
                3 | 6 | 9 => (-w, 0.0),
                _ => (0.0, w),
            };
            let (y0, y1) = match *attachment {
                1..=3 => (-total_h, 0.0),
                4..=6 => (-0.5 * total_h, 0.5 * total_h),
                _ => (0.0, total_h),
            };
            for [lx, ly] in [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] {
                include(ins_pt[0] + lx * cr - ly * sr, ins_pt[1] + lx * sr + ly * cr);
            }
        }
        CadEntityKind::Wipeout { boundary, .. } => {
            for p in boundary {
                include(p[0], p[1]);
            }
        }
        CadEntityKind::RasterImage(img) => {
            let w = img.image_size[0].abs();
            let h = img.image_size[1].abs();
            include(img.ins_pt[0], img.ins_pt[1]);
            include(
                img.ins_pt[0] + img.u_vec[0] * w,
                img.ins_pt[1] + img.u_vec[1] * w,
            );
            include(
                img.ins_pt[0] + img.v_vec[0] * h,
                img.ins_pt[1] + img.v_vec[1] * h,
            );
            include(
                img.ins_pt[0] + img.u_vec[0] * w + img.v_vec[0] * h,
                img.ins_pt[1] + img.u_vec[1] * w + img.v_vec[1] * h,
            );
        }
        CadEntityKind::Ole2Frame(ole) => {
            if ole.decoded_ok {
                for c in &ole.corners {
                    include(c[0], c[1]);
                }
            }
        }
        CadEntityKind::Insert {
            block_name,
            ins_pt,
            scale,
            rotation_rad,
            num_cols,
            num_rows,
            col_spacing,
            row_spacing,
            ..
        } => {
            if depth >= MAX_BLOCK_DEPTH {
                return None;
            }
            let blk_entry = doc.blocks.get_key_value(block_name).or_else(|| {
                doc.blocks.iter().find(|(k, b)| {
                    k.eq_ignore_ascii_case(block_name) || b.name.eq_ignore_ascii_case(block_name)
                })
            });
            let (resolved_key, blk) = blk_entry?;
            let cache_key = (resolved_key.clone(), depth);
            let cached = if let Some(&res) = block_cache.get(&cache_key) {
                res
            } else if visiting.insert(resolved_key.clone()) {
                let mut bmin_x = f64::INFINITY;
                let mut bmin_y = f64::INFINITY;
                let mut bmax_x = f64::NEG_INFINITY;
                let mut bmax_y = f64::NEG_INFINITY;
                let mut bprims = 0usize;
                for child in &blk.entities {
                    if let Some(([c0, c1, c2, c3], cp)) = collect_entity_coarse_box(
                        doc,
                        child,
                        layer_index,
                        block_cache,
                        visiting,
                        depth + 1,
                    ) {
                        bmin_x = bmin_x.min(c0 - blk.base_pt[0]);
                        bmin_y = bmin_y.min(c1 - blk.base_pt[1]);
                        bmax_x = bmax_x.max(c2 - blk.base_pt[0]);
                        bmax_y = bmax_y.max(c3 - blk.base_pt[1]);
                        bprims = bprims.saturating_add(cp);
                    }
                }
                let res = if bmin_x.is_finite() && bmax_x.is_finite() {
                    Some(([bmin_x, bmin_y, bmax_x, bmax_y], bprims.max(1)))
                } else {
                    None
                };
                visiting.remove(resolved_key);
                block_cache.insert(cache_key, res);
                res
            } else {
                None
            };
            if let Some(([l0, l1, l2, l3], bprims)) = cached {
                let sx = if scale[0].is_finite() && scale[0].abs() > 1e-9 {
                    scale[0]
                } else {
                    1.0
                };
                let sy = if scale[1].is_finite() && scale[1].abs() > 1e-9 {
                    scale[1]
                } else {
                    1.0
                };
                let (sin_r, cos_r) = rotation_rad.sin_cos();
                let cols = (*num_cols).clamp(1, 1000);
                let rows = (*num_rows).clamp(1, 1000);
                prim_est = bprims
                    .saturating_mul(cols as usize)
                    .saturating_mul(rows as usize);
                let col_ext = [0.0, f64::from(cols.saturating_sub(1)) * *col_spacing];
                let row_ext = [0.0, f64::from(rows.saturating_sub(1)) * *row_spacing];
                let local_corners = [[l0, l1], [l2, l1], [l2, l3], [l0, l3]];
                for &gx in &col_ext {
                    for &gy in &row_ext {
                        let tx = ins_pt[0] + gx * cos_r - gy * sin_r;
                        let ty = ins_pt[1] + gx * sin_r + gy * cos_r;
                        for [lx, ly] in local_corners {
                            let sx_pt = lx * sx;
                            let sy_pt = ly * sy;
                            let rx = tx + sx_pt * cos_r - sy_pt * sin_r;
                            let ry = ty + sx_pt * sin_r + sy_pt * cos_r;
                            let w = ocs_to_wcs([rx, ry, ins_pt[2]], extrusion);
                            include(w[0], w[1]);
                        }
                    }
                }
            }
        }
        CadEntityKind::Viewport(_) | CadEntityKind::CustomProxy(_) => {}
    }

    if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
        Some(([min_x, min_y, max_x, max_y], prim_est))
    } else {
        None
    }
}

fn collect_model_entity_coarse_extents(
    doc: &CadDocument,
    model_entities: &[CadEntity],
    layer_index: &HashMap<String, (u16, CadLayer)>,
) -> Option<[f64; 4]> {
    let mut top_ents: Vec<TopLevelModelEntity> =
        Vec::with_capacity(model_entities.len().min(65_536));
    let mut block_cache: CoarseBlockBoundsCache = HashMap::new();
    let mut visiting: HashSet<String> = HashSet::new();
    let mut raw_min_x = f64::INFINITY;
    let mut raw_min_y = f64::INFINITY;
    let mut raw_max_x = f64::NEG_INFINITY;
    let mut raw_max_y = f64::NEG_INFINITY;

    for ent in model_entities {
        if let Some((bbox, prim_count)) =
            collect_entity_coarse_box(doc, ent, layer_index, &mut block_cache, &mut visiting, 0)
        {
            raw_min_x = raw_min_x.min(bbox[0]);
            raw_min_y = raw_min_y.min(bbox[1]);
            raw_max_x = raw_max_x.max(bbox[2]);
            raw_max_y = raw_max_y.max(bbox[3]);
            top_ents.push(TopLevelModelEntity { bbox, prim_count });
        }
    }
    if !raw_min_x.is_finite() || !raw_max_x.is_finite() {
        return None;
    }
    let raw_extents = [raw_min_x, raw_min_y, raw_max_x, raw_max_y];
    let robust = compute_entity_level_robust_extents(&top_ents, raw_extents).unwrap_or(raw_extents);
    Some(robust)
}

fn synthesize_default_paper_viewport(
    doc: &CadDocument,
    layout: &CadLayout,
    model_entities: &[CadEntity],
    layer_index: &HashMap<String, (u16, CadLayer)>,
) -> Option<([f64; 4], CadViewport)> {
    // 1. Only synthesize on uninitialized Paper Space layouts with no explicit Model viewport
    //    (viewport_id > 1, even if turned OFF) and no visible paper geometry.
    let has_explicit_model_viewport = layout.entities.iter().any(|e| {
        matches!(
            &e.kind,
            CadEntityKind::Viewport(vp) if vp.id > 1
        )
    });
    let has_visible_paper_geom = layout
        .entities
        .iter()
        .any(|e| !matches!(e.kind, CadEntityKind::Viewport(_)) && !e.common.invisible);
    if has_explicit_model_viewport || has_visible_paper_geom || model_entities.is_empty() {
        return None;
    }
    // 2. Preserve intentionally blank primary `*PAPER_SPACE` when saved under `TILEMODE == 0`.
    if doc.header.tilemode == 0 && layout.block_name.eq_ignore_ascii_case("*PAPER_SPACE") {
        return None;
    }
    // 3. Preserve explicit positive-span `$PEXTMIN/$PEXTMAX` empty-sheet layouts (e.g. R07).
    let has_valid_pext = matches!(
        (doc.header.pextmin, doc.header.pextmax),
        (Some(pmin), Some(pmax))
            if is_valid_2d_bounds([pmin[0], pmin[1]], [pmax[0], pmax[1]])
    );
    if has_valid_pext {
        return None;
    }

    let meta = doc
        .layout_meta
        .get(&layout.name.to_ascii_uppercase())
        .or_else(|| doc.layout_meta.get(&layout.block_name.to_ascii_uppercase()));

    // 4. Resolve sheet bounds (`lim_min..lim_max` -> `paper_size` -> ISO A3 [0,0,420,297]).
    let valid_paper_size = meta.and_then(|m| m.paper_size).filter(|&[pw, ph]| {
        pw.is_finite()
            && ph.is_finite()
            && pw > 1.0e-6
            && ph > 1.0e-6
            && pw <= 1.0e12
            && ph <= 1.0e12
    });
    let (mut sx0, mut sy0, mut sx1, mut sy1, from_limits) = if let Some(m) = meta {
        if let (Some(lmin), Some(lmax)) = (m.lim_min, m.lim_max) {
            if is_valid_paper_bounds(lmin, lmax) {
                (lmin[0], lmin[1], lmax[0], lmax[1], true)
            } else if let Some([pw, ph]) = valid_paper_size {
                (0.0, 0.0, pw, ph, false)
            } else {
                (0.0, 0.0, 420.0, 297.0, false)
            }
        } else if let Some([pw, ph]) = valid_paper_size {
            (0.0, 0.0, pw, ph, false)
        } else {
            (0.0, 0.0, 420.0, 297.0, false)
        }
    } else {
        (0.0, 0.0, 420.0, 297.0, false)
    };

    // Normalize uninitialized Imperial inch paper limits (e.g. 12x9 in -> 304.8x228.6 mm).
    // Only apply to `lim_min..lim_max` (`from_limits`); `paper_size` (DXF 44/45 / DWG plot size)
    // is always stored in millimeters per specification. When `plot_paper_units` is absent, also
    // verify the limits don't already match a recorded small mm `paper_size` before scaling by 25.4.
    let raw_w = sx1 - sx0;
    let raw_h = sy1 - sy0;
    let plot_units = meta.and_then(|m| m.plot_paper_units);
    let matches_mm_paper_size = valid_paper_size.is_some_and(|[pw, ph]| {
        let same_orient =
            (raw_w - pw).abs() <= pw * 0.25 + 1.0 && (raw_h - ph).abs() <= ph * 0.25 + 1.0;
        let swapped =
            (raw_w - ph).abs() <= ph * 0.25 + 1.0 && (raw_h - pw).abs() <= pw * 0.25 + 1.0;
        same_orient || swapped
    });
    let mut scaled_imperial = false;
    if from_limits
        && raw_w > 0.0
        && raw_h > 0.0
        && ((plot_units == Some(0) && raw_w <= 120.0 && raw_h <= 120.0)
            || (plot_units.is_none() && !matches_mm_paper_size && raw_w <= 48.0 && raw_h <= 48.0))
    {
        sx0 *= 25.4;
        sy0 *= 25.4;
        sx1 *= 25.4;
        sy1 *= 25.4;
        scaled_imperial = true;
    }

    let sw = (sx1 - sx0).max(1.0);
    let sh = (sy1 - sy0).max(1.0);
    let scx = 0.5 * (sx0 + sx1);
    let scy = 0.5 * (sy0 + sy1);

    // 5. Resolve viewport frame: valid `ext_min..ext_max` within +-25% of sheet, else centered 0.88x inset.
    let (vp_cx, vp_cy, vp_w, vp_h) = meta
        .and_then(|m| match (m.ext_min, m.ext_max) {
            (Some(mut emin), Some(mut emax)) if is_valid_2d_bounds(emin, emax) => {
                if scaled_imperial && (emax[0] - emin[0]) <= 120.0 && (emax[1] - emin[1]) <= 120.0 {
                    emin[0] *= 25.4;
                    emin[1] *= 25.4;
                    emax[0] *= 25.4;
                    emax[1] *= 25.4;
                }
                let ew = emax[0] - emin[0];
                let eh = emax[1] - emin[1];
                if ew > 1.0e-3
                    && eh > 1.0e-3
                    && ew <= 1.5 * sw
                    && eh <= 1.5 * sh
                    && emin[0] >= sx0 - 0.25 * sw
                    && emax[0] <= sx1 + 0.25 * sw
                    && emin[1] >= sy0 - 0.25 * sh
                    && emax[1] <= sy1 + 0.25 * sh
                {
                    Some((0.5 * (emin[0] + emax[0]), 0.5 * (emin[1] + emax[1]), ew, eh))
                } else {
                    None
                }
            }
            _ => None,
        })
        .unwrap_or((scx, scy, sw * 0.88, sh * 0.88));

    // 6. Resolve Model Space target bounds (Priority 1: outlier-resistant coarse entity extents ->
    //    Priority 2: Model LAYOUT ext_min..ext_max -> Priority 3: header $EXTMIN..$EXTMAX).
    let coarse_opt = collect_model_entity_coarse_extents(doc, model_entities, layer_index);
    let mut model_ext = coarse_opt.filter(|e| (e[2] - e[0]) > 1.0e-6 || (e[3] - e[1]) > 1.0e-6);
    if model_ext.is_none() {
        model_ext = doc
            .layout_meta
            .get("*MODEL_SPACE")
            .or_else(|| doc.layout_meta.get("MODEL"))
            .and_then(|m| match (m.ext_min, m.ext_max) {
                (Some(mn), Some(mx)) if is_valid_2d_bounds(mn, mx) => {
                    Some([mn[0], mn[1], mx[0], mx[1]])
                }
                _ => None,
            });
    }
    if model_ext.is_none() {
        let mn = [doc.header.extmin[0], doc.header.extmin[1]];
        let mx = [doc.header.extmax[0], doc.header.extmax[1]];
        if is_valid_2d_bounds(mn, mx) {
            model_ext = Some([mn[0], mn[1], mx[0], mx[1]]);
        }
    }
    let [mx0, my0, mx1, my1] = match model_ext {
        Some(ext) => ext,
        None => {
            let [cx0, cy0, cx1, cy1] = coarse_opt?;
            [cx0 - 1.0, cy0 - 1.0, cx1 + 1.0, cy1 + 1.0]
        }
    };

    let mw = (mx1 - mx0).max(1.0e-3);
    let mh = (my1 - my0).max(1.0e-3);
    let view_center_dcs = [0.5 * (mx0 + mx1), 0.5 * (my0 + my1)];
    let view_height_dcs = mh.max(mw * (vp_h / vp_w)) * 1.02;

    Some((
        [sx0, sy0, sx1, sy1],
        CadViewport {
            id: 2,
            active: true,
            status_flags: 0,
            paper_center: [vp_cx, vp_cy],
            paper_size: [vp_w, vp_h],
            model_target: [0.0, 0.0, 0.0],
            view_dir: [0.0, 0.0, 1.0],
            view_center_dcs,
            view_height_dcs,
            view_twist_rad: 0.0,
            frozen_layers: Vec::new(),
            clip_polygon: Vec::new(),
        },
    ))
}

/// Computes an outlier-resistant Model Space `wcs_extents` bounding box when a layout has
/// at least 64 primitives.
///
/// Prefers entity-level `P05..P95` + spatial cluster filtering when `>= 20` top-level
/// Model Space entities exist (so a single stray `INSERT` expanding into `> 5%` of total
/// primitives cannot poison `wcs_extents` or `origin_f64`), and falls back to bounded-memory
/// primitive-level `Q02..Q98` filtering for drawings with `< 20` top-level entities.
fn compute_outlier_resistant_model_extents(
    collector: &LayoutCollector,
    raw_extents: [f64; 4],
) -> [f64; 4] {
    const MIN_PRIMS_FOR_OUTLIER_FILTER: usize = 64;
    const MAX_SAMPLE: usize = 65_536;
    if !raw_extents.iter().all(|v| v.is_finite()) {
        return raw_extents;
    }
    let total_est = collector.lines.len()
        + collector.tris.len()
        + collector.texts.len()
        + collector.images.len();
    if total_est < MIN_PRIMS_FOR_OUTLIER_FILTER {
        return raw_extents;
    }

    if let Some(robust) =
        compute_entity_level_robust_extents(&collector.top_level_model_entities, raw_extents)
    {
        return robust;
    }

    let mut total_count = 0usize;
    for_each_model_prim_bbox(collector, |_| total_count += 1);
    if total_count < MIN_PRIMS_FOR_OUTLIER_FILTER {
        return raw_extents;
    }

    let sample_cap = total_count.min(MAX_SAMPLE);
    let mut xs: Vec<f64> = Vec::with_capacity(sample_cap);
    let mut ys: Vec<f64> = Vec::with_capacity(sample_cap);
    let mut idx = 0usize;
    let mut next_sample_idx = 0usize;
    for_each_model_prim_bbox(collector, |b| {
        if idx == next_sample_idx && xs.len() < sample_cap {
            xs.push(0.5 * (b[0] + b[2]));
            ys.push(0.5 * (b[1] + b[3]));
            next_sample_idx = (xs.len() * total_count) / sample_cap;
        }
        idx += 1;
    });
    let n = total_count;
    if xs.len() < MIN_PRIMS_FOR_OUTLIER_FILTER {
        return raw_extents;
    }

    let m = xs.len();
    let lo_idx = (((m - 1) as f64) * 0.02).floor() as usize;
    let hi_idx = ((((m - 1) as f64) * 0.98).ceil() as usize).min(m - 1);
    xs.select_nth_unstable_by(lo_idx, f64::total_cmp);
    let q02_x = xs[lo_idx];
    let q98_x = *xs[lo_idx..]
        .select_nth_unstable_by(hi_idx - lo_idx, f64::total_cmp)
        .1;
    ys.select_nth_unstable_by(lo_idx, f64::total_cmp);
    let q02_y = ys[lo_idx];
    let q98_y = *ys[lo_idx..]
        .select_nth_unstable_by(hi_idx - lo_idx, f64::total_cmp)
        .1;

    let span_x = (q98_x - q02_x).max(0.0);
    let span_y = (q98_y - q02_y).max(0.0);
    let base_scale = span_x.max(span_y).max(1.0e-3);
    let core_span_x = span_x.max(base_scale * 1.0e-3);
    let core_span_y = span_y.max(base_scale * 1.0e-3);

    let raw_span_x = (raw_extents[2] - raw_extents[0]).max(0.0);
    let raw_span_y = (raw_extents[3] - raw_extents[1]).max(0.0);
    if raw_span_x <= 4.0 * core_span_x && raw_span_y <= 4.0 * core_span_y {
        return raw_extents;
    }

    let win_min_x = q02_x - 1.5 * core_span_x;
    let win_max_x = q98_x + 1.5 * core_span_x;
    let win_min_y = q02_y - 1.5 * core_span_y;
    let win_max_y = q98_y + 1.5 * core_span_y;

    let mut in_cluster = 0usize;
    let mut c_min_x = f64::INFINITY;
    let mut c_min_y = f64::INFINITY;
    let mut c_max_x = f64::NEG_INFINITY;
    let mut c_max_y = f64::NEG_INFINITY;
    for_each_model_prim_bbox(collector, |b| {
        let cx = 0.5 * (b[0] + b[2]);
        let cy = 0.5 * (b[1] + b[3]);
        if cx >= win_min_x && cx <= win_max_x && cy >= win_min_y && cy <= win_max_y {
            in_cluster += 1;
            c_min_x = c_min_x.min(b[0]);
            c_min_y = c_min_y.min(b[1]);
            c_max_x = c_max_x.max(b[2]);
            c_max_y = c_max_y.max(b[3]);
        }
    });

    let outliers = n.saturating_sub(in_cluster);
    if in_cluster > 0
        && in_cluster * 100 >= n * 90
        && outliers * 100 < n * 5
        && c_min_x.is_finite()
        && c_min_y.is_finite()
        && c_max_x.is_finite()
        && c_max_y.is_finite()
    {
        [c_min_x, c_min_y, c_max_x, c_max_y]
    } else {
        raw_extents
    }
}

#[cfg(test)]
const MAX_HATCH_PATTERN_PRIMS: usize = crate::pat::MAX_PURE_DOT_HATCH_PRIMS;

#[allow(clippy::too_many_arguments)]
fn emit_styled_polyline(
    ctx: &EmitContext<'_>,
    pts: &[[f64; 2]],
    lt_def: Option<&xcad_dwg_sandbox::CadLinetype>,
    lt_complex: Option<&[Option<xcad_dwg_sandbox::ir::CadComplexLinetypeElement>]>,
    eff_ltscale: f64,
    plinegen: bool,
    style: ResolvedStyle,
    order: u64,
    entity_idx: u32,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError> {
    emit_styled_polyline_with_flags(
        ctx,
        pts,
        lt_def,
        lt_complex,
        eff_ltscale,
        plinegen,
        style,
        order,
        0,
        true,
        entity_idx,
        out,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_styled_polyline_with_flags(
    ctx: &EmitContext<'_>,
    pts: &[[f64; 2]],
    lt_def: Option<&xcad_dwg_sandbox::CadLinetype>,
    lt_complex: Option<&[Option<xcad_dwg_sandbox::ir::CadComplexLinetypeElement>]>,
    eff_ltscale: f64,
    plinegen: bool,
    style: ResolvedStyle,
    order: u64,
    extra_flags: u8,
    emit_logical_segs_if_patterned: bool,
    entity_idx: u32,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError> {
    let mut text_budget = LinetypeTextBudget::default();
    emit_styled_polyline_with_flags_and_budget(
        ctx,
        pts,
        lt_def,
        lt_complex,
        eff_ltscale,
        plinegen,
        style,
        order,
        extra_flags,
        emit_logical_segs_if_patterned,
        entity_idx,
        &mut text_budget,
        out,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_styled_polyline_with_flags_and_budget(
    ctx: &EmitContext<'_>,
    pts: &[[f64; 2]],
    lt_def: Option<&xcad_dwg_sandbox::CadLinetype>,
    lt_complex: Option<&[Option<xcad_dwg_sandbox::ir::CadComplexLinetypeElement>]>,
    eff_ltscale: f64,
    plinegen: bool,
    style: ResolvedStyle,
    order: u64,
    extra_flags: u8,
    emit_logical_segs_if_patterned: bool,
    entity_idx: u32,
    text_budget: &mut LinetypeTextBudget,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError> {
    let patterned = is_patterned_linetype_with_complex(lt_def, lt_complex, eff_ltscale);
    let expanded = expand_linetype_polyline_with_complex_budget(
        pts,
        lt_def,
        lt_complex,
        eff_ltscale,
        plinegen,
        text_budget,
    );
    let base_flags = style.line_color_flag()
        | extra_flags
        | if patterned {
            LINE_FLAG_LINETYPE_DASH
        } else {
            0
        };
    for seg in expanded.segments {
        let flags = base_flags | if seg.is_dot { LINE_FLAG_DOT_POINT } else { 0 };
        out.push_line(RawLinePrim {
            p0: seg.p0,
            p1: seg.p1,
            rgba: style.rgba,
            layer_id: style.layer_id,
            viewport_id: ctx.viewport_id,
            lwt_01mm: style.lwt_01mm,
            raw_order: order,
            flags,
            entity_idx,
        })?;
    }
    if !expanded.texts.is_empty() {
        emit_complex_linetype_texts(
            ctx,
            &expanded.texts,
            lt_complex,
            eff_ltscale,
            &|p| p,
            style,
            order,
            entity_idx,
            out,
        )?;
    }
    if patterned
        && emit_logical_segs_if_patterned
        && (extra_flags & LINE_FLAG_ARC_TESSELLATION) == 0
    {
        for w in pts.windows(2) {
            out.push_snap_seg(RawSnapSegPrim {
                p0: w[0],
                p1: w[1],
                entity_idx,
                layer_id: style.layer_id,
                viewport_id: ctx.viewport_id,
            })?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_routed_text(
    ctx: &EmitContext<'_>,
    routed: &text_layout::RoutedTextOutput,
    z: f64,
    ocs_extrusion: Option<[f64; 3]>,
    xform: Mat3d,
    z_xform: (f64, f64),
    local_rot_rad: f64,
    style: ResolvedStyle,
    order: u64,
    entity_idx: u32,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError> {
    // Evaluate OCS + INSERT affine in Model WCS BEFORE Paper-Space viewport projection so
    // `$MIRRTEXT == 0` tests strictly the entity/block transform (never flipping unmirrored
    // model text inside a bottom-view paper viewport with `view_dir = [0, 0, -1]`).
    let raw_wcs_pt = |p: [f64; 2]| -> [f64; 3] {
        let wcs = if let Some(ext) = ocs_extrusion {
            ocs_to_wcs([p[0], p[1], z], ext)
        } else {
            [p[0], p[1], z]
        };
        let w = xform.transform_point2([wcs[0], wcs[1]]);
        [w[0], w[1], z_xform.0 * wcs[2] + z_xform.1]
    };

    let unmirror_plane: Option<([f64; 2], [f64; 2])> = if ctx.doc.header.mirrtext == 0 {
        let rot = if local_rot_rad.is_finite() {
            local_rot_rad
        } else {
            0.0
        };
        let (sin_r, cos_r) = rot.sin_cos();
        let o0 = raw_wcs_pt([0.0, 0.0]);
        let pu = raw_wcs_pt([cos_r, sin_r]);
        let pv = raw_wcs_pt([-sin_r, cos_r]);
        let u_w = [pu[0] - o0[0], pu[1] - o0[1]];
        let v_w = [pv[0] - o0[0], pv[1] - o0[1]];
        let det = u_w[0] * v_w[1] - u_w[1] * v_w[0];
        if det.is_finite() && det < -1.0e-12 {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            let mut include_pt = |pt: [f64; 2]| {
                if pt[0].is_finite() && pt[1].is_finite() {
                    min_x = min_x.min(pt[0]);
                    min_y = min_y.min(pt[1]);
                    max_x = max_x.max(pt[0]);
                    max_y = max_y.max(pt[1]);
                }
            };
            for s in &routed.shx_strokes {
                let p0 = raw_wcs_pt(s.p0);
                let p1 = raw_wcs_pt(s.p1);
                include_pt([p0[0], p0[1]]);
                include_pt([p1[0], p1[1]]);
            }
            for run in &routed.ttf_runs {
                let adv = run.advance_units.max(0.1);
                let a = raw_wcs_pt(run.anchor);
                let u_end = raw_wcs_pt([
                    run.anchor[0] + run.basis_u[0] * adv,
                    run.anchor[1] + run.basis_u[1] * adv,
                ]);
                let v_end = raw_wcs_pt([
                    run.anchor[0] + run.basis_v[0],
                    run.anchor[1] + run.basis_v[1],
                ]);
                let uv_end = [u_end[0] + v_end[0] - a[0], u_end[1] + v_end[1] - a[1]];
                include_pt([a[0], a[1]]);
                include_pt([u_end[0], u_end[1]]);
                include_pt([v_end[0], v_end[1]]);
                include_pt(uv_end);
            }
            if min_x.is_finite() && max_x.is_finite() {
                let center = [0.5 * (min_x + max_x), 0.5 * (min_y + max_y)];
                let v_len = (v_w[0] * v_w[0] + v_w[1] * v_w[1]).sqrt();
                let u_len = (u_w[0] * u_w[0] + u_w[1] * u_w[1]).sqrt();
                if v_len > 1.0e-12 && u_len > 1.0e-12 {
                    // Option A: reflect across line parallel to `v_w` (flips `u_w`, keeps `v_w`).
                    let n_a = [-v_w[1] / v_len, v_w[0] / v_len];
                    let dot_ua = u_w[0] * n_a[0] + u_w[1] * n_a[1];
                    let u_a = [
                        u_w[0] - 2.0 * dot_ua * n_a[0],
                        u_w[1] - 2.0 * dot_ua * n_a[1],
                    ];
                    let a_upright = u_a[0] > 1.0e-6 || (u_a[0].abs() <= 1.0e-6 && u_a[1] > 0.0);
                    // Option B: reflect across line parallel to `u_w` (keeps `u_w`, flips `v_w`).
                    let n_b = [-u_w[1] / u_len, u_w[0] / u_len];
                    let normal = if a_upright { n_a } else { n_b };
                    Some((center, normal))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let deferred_active = out.deferred_proj.is_some();
    let map_pt = |p: [f64; 2]| -> [f64; 2] {
        let q3 = raw_wcs_pt(p);
        let q2 = if let Some((c, n)) = unmirror_plane {
            let d = (q3[0] - c[0]) * n[0] + (q3[1] - c[1]) * n[1];
            [q3[0] - 2.0 * d * n[0], q3[1] - 2.0 * d * n[1]]
        } else {
            [q3[0], q3[1]]
        };
        if deferred_active {
            q2
        } else {
            ctx.project_pt(q2, q3[2])
        }
    };

    for s in &routed.shx_strokes {
        let (rgba, color_flag) = if style.literal_color {
            (style.rgba, LINE_FLAG_LITERAL_COLOR)
        } else {
            match s.color_aci_override {
                Some(a) => (
                    aci_to_rgba(a, style.rgba[3]),
                    if a == 7 { LINE_FLAG_ACI7 } else { 0 },
                ),
                None => (style.rgba, style.line_color_flag()),
            }
        };
        out.push_line(RawLinePrim {
            p0: map_pt(s.p0),
            p1: map_pt(s.p1),
            rgba,
            layer_id: style.layer_id,
            viewport_id: ctx.viewport_id,
            lwt_01mm: 0,
            raw_order: order,
            flags: LINE_FLAG_GLYPH_STROKE | color_flag,
            entity_idx,
        })?;
    }

    for run in &routed.ttf_runs {
        let p0 = map_pt(run.anchor);
        let pu = map_pt([
            run.anchor[0] + run.basis_u[0],
            run.anchor[1] + run.basis_u[1],
        ]);
        let pv = map_pt([
            run.anchor[0] + run.basis_v[0],
            run.anchor[1] + run.basis_v[1],
        ]);
        let (rgba, is_aci7) = if style.literal_color {
            (style.rgba, false)
        } else {
            match run.color_aci_override {
                Some(a) => (aci_to_rgba(a, style.rgba[3]), a == 7),
                None => (style.rgba, style.is_aci7),
            }
        };
        push_text_clipped_split(
            ctx.fonts,
            RawTextPrim {
                anchor: p0,
                basis_u: [pu[0] - p0[0], pu[1] - p0[1]],
                basis_v: [pv[0] - p0[0], pv[1] - p0[1]],
                advance_units: run.advance_units,
                rgba,
                is_aci7,
                literal_color: style.literal_color,
                layer_id: style.layer_id,
                viewport_id: ctx.viewport_id,
                decor_flags: run.decor_flags,
                raw_order: order,
                text: run.text.clone(),
                font: run.font_name.clone(),
                entity_idx,
            },
            out,
        )?;
    }

    if !out.collect_search {
        return Ok(());
    }

    for srun in &routed.search_runs {
        if srun.text.is_empty() || srun.char_boxes.is_empty() {
            continue;
        }
        if !out.clip_stack.is_empty() && srun.text.chars().count() == srun.char_boxes.len() {
            // Split search run into contiguous visible character sub-runs under active XCLIP.
            let mut sub_text = String::new();
            let mut sub_boxes: Vec<RoutedCharBox> = Vec::new();
            let mut sub_min_x = f64::INFINITY;
            let mut sub_min_y = f64::INFINITY;
            let mut sub_max_x = f64::NEG_INFINITY;
            let mut sub_max_y = f64::NEG_INFINITY;

            let flush_sub = |sub_text: &mut String,
                             sub_boxes: &mut Vec<RoutedCharBox>,
                             min_x: &mut f64,
                             min_y: &mut f64,
                             max_x: &mut f64,
                             max_y: &mut f64,
                             out: &mut LayoutCollector|
             -> Result<(), VectorizeError> {
                if sub_text.is_empty() || sub_boxes.is_empty() {
                    sub_text.clear();
                    sub_boxes.clear();
                    *min_x = f64::INFINITY;
                    *min_y = f64::INFINITY;
                    *max_x = f64::NEG_INFINITY;
                    *max_y = f64::NEG_INFINITY;
                    return Ok(());
                }
                if min_x.is_finite() && !out.culled_by_viewport(*min_x, *min_y, *max_x, *max_y) {
                    out.reserve_search_char_boxes(sub_boxes.len())?;
                    out.search_runs.push(RawSearchRun {
                        text: std::mem::take(sub_text),
                        char_boxes: std::mem::take(sub_boxes),
                        layer_id: style.layer_id,
                        viewport_id: ctx.viewport_id,
                        entity_idx,
                    });
                } else {
                    sub_text.clear();
                    sub_boxes.clear();
                }
                *min_x = f64::INFINITY;
                *min_y = f64::INFINITY;
                *max_x = f64::NEG_INFINITY;
                *max_y = f64::NEG_INFINITY;
                Ok(())
            };

            for (ch, cb) in srun.text.chars().zip(&srun.char_boxes) {
                let o = map_pt(cb.origin);
                let ou = map_pt([cb.origin[0] + cb.adv_u[0], cb.origin[1] + cb.adv_u[1]]);
                let ov = map_pt([cb.origin[0] + cb.height_v[0], cb.origin[1] + cb.height_v[1]]);
                let adv_u = [ou[0] - o[0], ou[1] - o[1]];
                let height_v = [ov[0] - o[0], ov[1] - o[1]];
                let corners = [
                    o,
                    ou,
                    ov,
                    [o[0] + adv_u[0] + height_v[0], o[1] + adv_u[1] + height_v[1]],
                ];
                if !corners.iter().all(|&c| is_sane_wcs_pt(c))
                    || clip_text_quad_bounds_wcs_on_plane(
                        corners,
                        out.active_z_plane,
                        &out.clip_stack,
                    )
                    .is_none()
                {
                    flush_sub(
                        &mut sub_text,
                        &mut sub_boxes,
                        &mut sub_min_x,
                        &mut sub_min_y,
                        &mut sub_max_x,
                        &mut sub_max_y,
                        out,
                    )?;
                    continue;
                }
                let o_out = out.project_deferred(o);
                let ou_out = out.project_deferred(ou);
                let ov_out = out.project_deferred(ov);
                let adv_out = [ou_out[0] - o_out[0], ou_out[1] - o_out[1]];
                let hv_out = [ov_out[0] - o_out[0], ov_out[1] - o_out[1]];
                let out_corners = [
                    o_out,
                    ou_out,
                    ov_out,
                    [
                        o_out[0] + adv_out[0] + hv_out[0],
                        o_out[1] + adv_out[1] + hv_out[1],
                    ],
                ];
                if !out_corners.iter().all(|&c| is_sane_wcs_pt(c)) {
                    flush_sub(
                        &mut sub_text,
                        &mut sub_boxes,
                        &mut sub_min_x,
                        &mut sub_min_y,
                        &mut sub_max_x,
                        &mut sub_max_y,
                        out,
                    )?;
                    continue;
                }
                for c in out_corners {
                    sub_min_x = sub_min_x.min(c[0]);
                    sub_min_y = sub_min_y.min(c[1]);
                    sub_max_x = sub_max_x.max(c[0]);
                    sub_max_y = sub_max_y.max(c[1]);
                }
                sub_text.push(ch);
                sub_boxes.push(RoutedCharBox {
                    origin: o_out,
                    adv_u: adv_out,
                    height_v: hv_out,
                });
            }
            flush_sub(
                &mut sub_text,
                &mut sub_boxes,
                &mut sub_min_x,
                &mut sub_min_y,
                &mut sub_max_x,
                &mut sub_max_y,
                out,
            )?;
            continue;
        }

        let mut mapped_boxes = Vec::with_capacity(srun.char_boxes.len());
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut all_sane = true;
        let mut any_in_clip = out.clip_stack.is_empty();
        for cb in &srun.char_boxes {
            let o = map_pt(cb.origin);
            let ou = map_pt([cb.origin[0] + cb.adv_u[0], cb.origin[1] + cb.adv_u[1]]);
            let ov = map_pt([cb.origin[0] + cb.height_v[0], cb.origin[1] + cb.height_v[1]]);
            let adv_u = [ou[0] - o[0], ou[1] - o[1]];
            let height_v = [ov[0] - o[0], ov[1] - o[1]];
            let corners = [
                o,
                ou,
                ov,
                [o[0] + adv_u[0] + height_v[0], o[1] + adv_u[1] + height_v[1]],
            ];
            if !corners.iter().all(|&c| is_sane_wcs_pt(c)) {
                all_sane = false;
                break;
            }
            if !any_in_clip
                && clip_text_quad_bounds_wcs_on_plane(corners, out.active_z_plane, &out.clip_stack)
                    .is_some()
            {
                any_in_clip = true;
            }
            let o_out = out.project_deferred(o);
            let ou_out = out.project_deferred(ou);
            let ov_out = out.project_deferred(ov);
            let adv_out = [ou_out[0] - o_out[0], ou_out[1] - o_out[1]];
            let hv_out = [ov_out[0] - o_out[0], ov_out[1] - o_out[1]];
            let out_corners = [
                o_out,
                ou_out,
                ov_out,
                [
                    o_out[0] + adv_out[0] + hv_out[0],
                    o_out[1] + adv_out[1] + hv_out[1],
                ],
            ];
            if !out_corners.iter().all(|&c| is_sane_wcs_pt(c)) {
                all_sane = false;
                break;
            }
            for c in out_corners {
                min_x = min_x.min(c[0]);
                min_y = min_y.min(c[1]);
                max_x = max_x.max(c[0]);
                max_y = max_y.max(c[1]);
            }
            mapped_boxes.push(RoutedCharBox {
                origin: o_out,
                adv_u: adv_out,
                height_v: hv_out,
            });
        }
        if all_sane
            && any_in_clip
            && min_x.is_finite()
            && !out.culled_by_viewport(min_x, min_y, max_x, max_y)
        {
            out.reserve_search_char_boxes(mapped_boxes.len())?;
            out.search_runs.push(RawSearchRun {
                text: srun.text.clone(),
                char_boxes: mapped_boxes,
                layer_id: style.layer_id,
                viewport_id: ctx.viewport_id,
                entity_idx,
            });
        }
    }
    Ok(())
}

/// Adaptive chord-height circular arc tessellation.
fn tessellate_arc(
    center: [f64; 2],
    radius: f64,
    start_angle: f64,
    sweep: f64,
    chord_tol: f64,
    in_paper_viewport: bool,
) -> Vec<[f64; 2]> {
    let r = radius.abs();
    if r <= 1.0e-9 || !sweep.is_finite() || sweep.abs() <= 1.0e-12 {
        return Vec::new();
    }
    let (floor_ratio, max_segs) = if in_paper_viewport {
        (0.004, 64usize)
    } else {
        (5.0e-4, 256usize)
    };
    let tol = chord_tol.max(r * floor_ratio);
    let cos_arg = (1.0 - tol / r).clamp(-1.0, 1.0);
    let max_step = (2.0 * cos_arg.acos()).max(TAU / (max_segs as f64));
    let segs = ((sweep.abs() / max_step).ceil() as usize).clamp(4, max_segs);

    let mut pts = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let a = start_angle + sweep * (i as f64) / (segs as f64);
        pts.push([center[0] + r * a.cos(), center[1] + r * a.sin()]);
    }
    pts
}

/// Tessellates a single `LWPOLYLINE` edge `(a -> b)` honoring `a.bulge` and `total_scale`.
fn tessellate_lwpolyline_edge(
    a: CadPolylineVertex,
    b: CadPolylineVertex,
    total_scale: f64,
    in_paper_viewport: bool,
) -> Vec<[f64; 2]> {
    let mut out = vec![[a.x, a.y]];
    if a.bulge.is_finite() && a.bulge.abs() > 1.0e-5 {
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let chord = (dx * dx + dy * dy).sqrt();
        if chord > 1.0e-9 {
            let theta = 4.0 * a.bulge.atan();
            let half_sin = (theta * 0.5).sin();
            if half_sin.abs() > 1.0e-9 {
                let radius = (chord * 0.5 / half_sin).abs();
                let mid_x = 0.5 * (a.x + b.x);
                let mid_y = 0.5 * (a.y + b.y);
                let sag = chord * 0.5 / (theta * 0.5).tan();
                let cx = mid_x + (-dy / chord) * sag;
                let cy = mid_y + (dx / chord) * sag;
                let start_a = (a.y - cy).atan2(a.x - cx);
                let tol = effective_chord_tol(radius, total_scale, in_paper_viewport);
                let arc_pts =
                    tessellate_arc([cx, cy], radius, start_a, theta, tol, in_paper_viewport);
                if arc_pts.len() > 2 {
                    out.extend_from_slice(&arc_pts[1..arc_pts.len() - 1]);
                }
            }
        }
    }
    out.push([b.x, b.y]);
    out
}

/// Tessellates an `LWPOLYLINE` with optional per-vertex bulges (`tan(theta/4)`).
fn tessellate_lwpolyline(
    vertices: &[CadPolylineVertex],
    closed: bool,
    total_scale: f64,
    in_paper_viewport: bool,
) -> Vec<[f64; 2]> {
    if vertices.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(vertices.len());
    let edge_count = if closed {
        vertices.len()
    } else {
        vertices.len().saturating_sub(1)
    };
    for i in 0..edge_count {
        let edge = tessellate_lwpolyline_edge(
            vertices[i],
            vertices[(i + 1) % vertices.len()],
            total_scale,
            in_paper_viewport,
        );
        let skip = usize::from(i > 0);
        out.extend_from_slice(&edge[skip..]);
    }
    out
}

/// Stage 8 line action: drop a redundant collapsed sliver.
const LINE_ACTION_DROP: u8 = 0;
/// Stage 8 line action: keep the record verbatim.
const LINE_ACTION_KEEP: u8 = 1;
/// Stage 8 line action (transient): collapsed non-dot record pending orphan arbitration.
const LINE_ACTION_PENDING: u8 = 2;
/// Stage 8 line action: keep the isolated representative nudged by exactly 1 f32 ULP.
const LINE_ACTION_NUDGE: u8 = 3;

/// Moves `v` by exactly one IEEE-754 binary32 ULP toward `+inf` (`up`) or `-inf`, mapping
/// `+-0.0` to `+-f32::MIN_POSITIVE` and never producing an infinity or returning `v` itself.
fn nudge_f32_one_ulp(v: f32, up: bool) -> f32 {
    if !v.is_finite() {
        return v;
    }
    if v == 0.0 {
        return if up {
            f32::MIN_POSITIVE
        } else {
            -f32::MIN_POSITIVE
        };
    }
    let bits = v.to_bits();
    let away_from_zero = (v > 0.0) == up;
    if away_from_zero {
        let next = bits + 1;
        if (next & 0x7F80_0000) == 0x7F80_0000 {
            f32::from_bits(bits - 1)
        } else {
            f32::from_bits(next)
        }
    } else if (bits & 0x7FFF_FFFF) <= 0x0080_0000 {
        0.0
    } else {
        f32::from_bits(bits - 1)
    }
}

/// Two-pass Stage 8 classifier over the merged deterministic line stream.
///
/// Pass 1 keeps explicit dots and non-collapsed lines (marking their entities as drawable) and
/// queues collapsed non-dot lines. Visible `TRI0` triangles with non-zero quantized area also mark
/// their entities drawable (OSnap-only `ARC0` records never do). Pass 2 drops queued slivers of
/// drawable entities or touching a surviving same-layer vertex, and keeps exactly one longest
/// (`f64`) representative per truly isolated entity as [`LINE_ACTION_NUDGE`].
fn classify_post_f32_line_actions(
    lines: &[RawLinePrim],
    tris: &[RawTriPrim],
    origin: [f64; 2],
    num_entities: usize,
) -> Vec<u8> {
    let mut actions = vec![LINE_ACTION_KEEP; lines.len()];
    let mut entity_drawable = vec![false; num_entities];
    let mark = |drawable: &mut Vec<bool>, e: u32| {
        if let Some(slot) = drawable.get_mut(e as usize) {
            *slot = true;
        }
    };

    for t in tris {
        if t.rgba[3] == 0 {
            continue;
        }
        let q0 = wcs_to_rte(t.v0, origin);
        let q1 = wcs_to_rte(t.v1, origin);
        let q2 = wcs_to_rte(t.v2, origin);
        let lhs = (f64::from(q1[0]) - f64::from(q0[0])) * (f64::from(q2[1]) - f64::from(q0[1]));
        let rhs = (f64::from(q1[1]) - f64::from(q0[1])) * (f64::from(q2[0]) - f64::from(q0[0]));
        if lhs.is_finite() && rhs.is_finite() && lhs != rhs {
            mark(&mut entity_drawable, t.entity_idx);
        }
    }

    let mut pending: Vec<usize> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let p0 = wcs_to_rte(l.p0, origin);
        let p1 = wcs_to_rte(l.p1, origin);
        if !rte_pt_finite(p0) || !rte_pt_finite(p1) {
            continue;
        }
        if (l.flags & LINE_FLAG_DOT_POINT) != 0 || p0 != p1 {
            mark(&mut entity_drawable, l.entity_idx);
        } else {
            actions[i] = LINE_ACTION_PENDING;
            pending.push(i);
        }
    }
    if pending.is_empty() {
        return actions;
    }

    let mut orphans: Vec<usize> = Vec::new();
    for &i in &pending {
        let e = lines[i].entity_idx as usize;
        if entity_drawable.get(e).copied().unwrap_or(false) {
            actions[i] = LINE_ACTION_DROP;
        } else {
            orphans.push(i);
        }
    }
    if orphans.is_empty() {
        return actions;
    }

    // Index ONLY the orphan coordinates (`O(orphans)` memory, never `O(survivors)`) keyed by
    // `(layer_id, viewport_id, qx_bits, qy_bits)` so projected viewport vertices never suppress
    // paper-space orphans and worst-case memory stays tiny near the 4M primitive cap.
    let mut orphan_layer_vps: HashSet<(u16, u8)> = HashSet::new();
    let mut orphan_hits: HashMap<(u16, u8, u32, u32), bool> = HashMap::with_capacity(orphans.len());
    for &i in &orphans {
        let l = &lines[i];
        let q = wcs_to_rte(l.p0, origin);
        orphan_layer_vps.insert((l.layer_id, l.viewport_id));
        orphan_hits.insert(
            (l.layer_id, l.viewport_id, q[0].to_bits(), q[1].to_bits()),
            false,
        );
    }
    for (j, l) in lines.iter().enumerate() {
        if actions[j] != LINE_ACTION_KEEP
            || !orphan_layer_vps.contains(&(l.layer_id, l.viewport_id))
        {
            continue;
        }
        for p in [wcs_to_rte(l.p0, origin), wcs_to_rte(l.p1, origin)] {
            if let Some(hit) =
                orphan_hits.get_mut(&(l.layer_id, l.viewport_id, p[0].to_bits(), p[1].to_bits()))
            {
                *hit = true;
            }
        }
    }

    // Deterministic best-representative selection per isolated entity (anonymous records are
    // keyed by their quantized vertex + layer + viewport) via ordered maps and first-index tie-breaking.
    let mut best: std::collections::BTreeMap<(u8, u64, u32, u32), (usize, f64)> =
        std::collections::BTreeMap::new();
    for &i in &orphans {
        let l = &lines[i];
        let q = wcs_to_rte(l.p0, origin);
        if orphan_hits
            .get(&(l.layer_id, l.viewport_id, q[0].to_bits(), q[1].to_bits()))
            .copied()
            .unwrap_or(false)
        {
            actions[i] = LINE_ACTION_DROP;
            continue;
        }
        actions[i] = LINE_ACTION_DROP;
        let key = if (l.entity_idx as usize) < num_entities {
            (0u8, u64::from(l.entity_idx), 0, 0)
        } else {
            (
                1u8,
                (u64::from(l.layer_id) << 8) | u64::from(l.viewport_id),
                q[0].to_bits(),
                q[1].to_bits(),
            )
        };
        let len_sq = (l.p1[0] - l.p0[0]).powi(2) + (l.p1[1] - l.p0[1]).powi(2);
        let entry = best.entry(key).or_insert((i, len_sq));
        if len_sq > entry.1 {
            *entry = (i, len_sq);
        }
    }
    for (idx, _) in best.into_values() {
        actions[idx] = LINE_ACTION_NUDGE;
    }
    actions
}

/// Resolves block-local spline points via the physical-mm decision table, returning the local
/// polyline plus the collinear-coalescing tolerance in mm (`0.0` = none), or `None` to skip.
/// Block children (`use_cache`) reuse the cached profile and up to 2 sampled point sets.
#[allow(clippy::too_many_arguments)]
fn spline_local_points(
    out: &mut LayoutCollector,
    use_cache: bool,
    degree: u16,
    closed: bool,
    knots: &[f64],
    ctrl: &[[f64; 4]],
    fit: &[[f64; 3]],
    sigma_mm: f64,
) -> Option<(Vec<[f64; 2]>, f64)> {
    let key = ctrl.as_ptr() as usize;
    let use_cache = use_cache && !ctrl.is_empty();
    let profile = if use_cache {
        out.spline_cache
            .entry(key)
            .or_insert_with(|| SplineCacheEntry {
                profile: curves::compute_spline_profile(degree, closed, knots, ctrl),
                samples: Vec::new(),
            })
            .profile
            .clone()
    } else {
        curves::compute_spline_profile(degree, closed, knots, ctrl)
    };
    let close_loop = |pts: &mut Vec<[f64; 2]>| {
        if closed && pts.len() >= 2 && pts[0] != pts[pts.len() - 1] {
            pts.push(pts[0]);
        }
    };
    let Some(prof) = profile else {
        let mut pts: Vec<[f64; 2]> = if fit.len() >= 2 {
            fit.iter().map(|p| [p[0], p[1]]).collect()
        } else {
            ctrl.iter().map(|p| [p[0], p[1]]).collect()
        };
        close_loop(&mut pts);
        return Some((pts, 1.0e-4));
    };
    match curves::plan_spline(&prof, ctrl.len(), sigma_mm) {
        curves::SplinePlan::Skip => None,
        curves::SplinePlan::Single(a, b) => Some((vec![a, b], 0.0)),
        curves::SplinePlan::ControlPolyline => {
            let mut pts: Vec<[f64; 2]> = ctrl.iter().map(|p| [p[0], p[1]]).collect();
            close_loop(&mut pts);
            Some((pts, 1.0e-4))
        }
        curves::SplinePlan::Sampled(steps) => {
            let cached = if use_cache {
                out.spline_cache.get(&key).and_then(|e| {
                    e.samples
                        .iter()
                        .find(|(s, _)| *s == steps)
                        .map(|(_, v)| v.clone())
                })
            } else {
                None
            };
            let mut pts = match cached {
                Some(v) => v,
                None => {
                    let v = curves::sample_spline(&prof, ctrl, steps);
                    if use_cache
                        && out.spline_cached_pts.saturating_add(v.len())
                            <= MAX_CACHED_SPLINE_SAMPLE_PTS
                    {
                        if let Some(e) = out.spline_cache.get_mut(&key) {
                            if e.samples.len() < MAX_SPLINE_SAMPLE_SLOTS {
                                e.samples.push((steps, v.clone()));
                                out.spline_cached_pts += v.len();
                            }
                        }
                    }
                    v
                }
            };
            close_loop(&mut pts);
            let eps_mm = (0.002 * prof.poly_len * sigma_mm).clamp(1.0e-4, 0.015);
            Some((pts, eps_mm))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xcad_core::XcfScene;
    use xcad_dwg_sandbox::{parse_dxf_bytes, CadBlock, CadEntityCommon};

    #[test]
    fn threshold_switches_at_300k_primitives() {
        assert_eq!(target_xcf_version(), XCF_PROTOCOL_VERSION);
        assert_eq!(select_output_mode(0), OutputMode::Compact);
        assert_eq!(
            select_output_mode(COMPACT_PRIMITIVE_THRESHOLD),
            OutputMode::Compact
        );
        assert_eq!(
            select_output_mode(COMPACT_PRIMITIVE_THRESHOLD + 1),
            OutputMode::ProgressiveLod
        );
    }

    #[test]
    fn paper_space_skips_viewport_id1_filters_frozen_layers_and_keeps_paper_extents() {
        let mut doc = CadDocument::new("dxf");
        doc.layers = vec![
            CadLayer::default(),
            CadLayer {
                name: "A-VISIBLE".to_string(),
                color: CadColor::Aci(1),
                ..CadLayer::default()
            },
            CadLayer {
                name: "A-FROZEN".to_string(),
                color: CadColor::Aci(3),
                ..CadLayer::default()
            },
        ];

        let model_ents = vec![
            CadEntity {
                common: CadEntityCommon {
                    handle: 10,
                    layer: "A-VISIBLE".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [39_500_000.0, 4_200_000.0, 0.0],
                    end: [39_501_000.0, 4_200_000.0, 0.0],
                },
            },
            // Far off-viewport model entity (must NOT pull paper layout extents to 1e6!).
            CadEntity {
                common: CadEntityCommon {
                    handle: 12,
                    layer: "A-VISIBLE".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [49_500_000.0, 4_200_000.0, 0.0],
                    end: [49_501_000.0, 4_200_000.0, 0.0],
                },
            },
            CadEntity {
                common: CadEntityCommon {
                    handle: 11,
                    layer: "A-FROZEN".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [39_500_000.0, 4_200_500.0, 0.0],
                    end: [39_501_000.0, 4_200_500.0, 0.0],
                },
            },
        ];

        let paper_ents = vec![
            CadEntity {
                common: CadEntityCommon {
                    handle: 20,
                    in_paper_space: true,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Viewport(CadViewport {
                    id: 1,
                    active: true,
                    paper_center: [148.5, 105.0],
                    paper_size: [297.0, 210.0],
                    ..CadViewport::default()
                }),
            },
            CadEntity {
                common: CadEntityCommon {
                    handle: 21,
                    in_paper_space: true,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Viewport(CadViewport {
                    id: 3,
                    active: false,
                    paper_center: [50.0, 50.0],
                    paper_size: [40.0, 40.0],
                    ..CadViewport::default()
                }),
            },
            CadEntity {
                common: CadEntityCommon {
                    handle: 22,
                    in_paper_space: true,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Viewport(CadViewport {
                    id: 2,
                    active: true,
                    paper_center: [150.0, 100.0],
                    paper_size: [200.0, 100.0],
                    model_target: [39_500_500.0, 4_200_000.0, 0.0],
                    view_dir: [0.0, 0.0, 1.0],
                    view_center_dcs: [0.0, 0.0],
                    view_height_dcs: 1000.0,
                    view_twist_rad: 0.0,
                    frozen_layers: vec!["A-FROZEN".to_string()],
                    clip_polygon: vec![[50.0, 50.0], [250.0, 50.0], [250.0, 150.0], [50.0, 150.0]],
                    status_flags: 0,
                }),
            },
            CadEntity {
                common: CadEntityCommon {
                    handle: 23,
                    layer: "0".to_string(),
                    in_paper_space: true,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [0.0, 0.0, 0.0],
                    end: [297.0, 0.0, 0.0],
                },
            },
        ];

        doc.layouts = vec![
            CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: model_ents,
            },
            CadLayout {
                name: "Layout1".to_string(),
                block_name: "*Paper_Space".to_string(),
                is_paper: true,
                tab_order: 1,
                entities: paper_ents,
            },
        ];

        let layouts = vectorize_document(&doc).unwrap();
        let paper = &layouts[1];
        let (_, decoded) = XcfScene::decode(&paper.xcf_raw_bytes).unwrap();
        assert_eq!(decoded.head.layout_kind, 1);
        assert_eq!(decoded.viewports.len(), 1);
        assert_eq!(decoded.viewports[0].viewport_id, 1);
        assert_eq!(decoded.viewports[0].clip_vert_count, 4);

        // Paper layout extents must remain bounded to the paper sheet/viewport clip frame (`[0..297, 0..150]`),
        // NOT expanded to 1_000_000 by the off-viewport model entity!
        assert!(
            decoded.head.wcs_extents[2] <= 300.0,
            "paper extents leaked off-viewport coords: {:?}",
            decoded.head.wcs_extents
        );

        let vp_lines: Vec<_> = decoded
            .lines
            .iter()
            .filter(|l| l.viewport_id == 1)
            .collect();
        let paper_lines: Vec<_> = decoded
            .lines
            .iter()
            .filter(|l| l.viewport_id == 0)
            .collect();
        assert_eq!(
            vp_lines.len(),
            2,
            "A-FROZEN must be filtered out of active viewport"
        );
        assert_eq!(
            paper_lines.len(),
            5,
            "paper space should contain 1 direct line + 4 border edges for active viewport id=2 (and 0 for id=1 or inactive id=3)"
        );
    }

    #[test]
    fn paper_space_viewport_border_emits_rect_and_clip_poly_on_viewport_layer_and_color() {
        let mut doc = CadDocument::new("dxf");
        doc.layers = vec![
            CadLayer::default(),
            CadLayer {
                name: "VP-BORDER".to_string(),
                color: CadColor::Aci(1), // Red
                ..CadLayer::default()
            },
            CadLayer {
                name: "VP-HIDDEN".to_string(),
                visible: false,
                color: CadColor::Aci(3),
                ..CadLayer::default()
            },
        ];
        doc.layouts = vec![
            CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: Vec::new(),
            },
            CadLayout {
                name: "Sheet1".to_string(),
                block_name: "*Paper_Space".to_string(),
                is_paper: true,
                tab_order: 1,
                entities: vec![
                    CadEntity {
                        common: CadEntityCommon {
                            handle: 100,
                            layer: "VP-BORDER".to_string(),
                            in_paper_space: true,
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::Viewport(CadViewport {
                            id: 2,
                            active: true,
                            paper_center: [50.0, 40.0],
                            paper_size: [80.0, 60.0],
                            ..CadViewport::default()
                        }),
                    },
                    CadEntity {
                        common: CadEntityCommon {
                            handle: 101,
                            layer: "VP-HIDDEN".to_string(),
                            in_paper_space: true,
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::Viewport(CadViewport {
                            id: 3,
                            active: true,
                            paper_center: [200.0, 40.0],
                            paper_size: [60.0, 60.0],
                            clip_polygon: vec![[170.0, 10.0], [230.0, 10.0], [200.0, 70.0]],
                            ..CadViewport::default()
                        }),
                    },
                ],
            },
        ];

        let layouts = vectorize_document(&doc).unwrap();
        let (_, decoded) = XcfScene::decode(&layouts[1].xcf_raw_bytes).unwrap();
        let vp_border_lines: Vec<_> = decoded
            .lines
            .iter()
            .filter(|l| l.viewport_id == 0 && l.layer_id == 1)
            .collect();
        assert_eq!(vp_border_lines.len(), 4);
        assert!(vp_border_lines.iter().all(|l| l.rgba == [255, 0, 0, 255]));

        let tri_border_lines: Vec<_> = decoded
            .lines
            .iter()
            .filter(|l| l.viewport_id == 0 && l.layer_id == 2)
            .collect();
        assert_eq!(tri_border_lines.len(), 3);
        assert_eq!(decoded.layers[2].flags & LAYER_FLAG_VISIBLE, 0);
    }

    #[test]
    fn lwpolyline_const_width_emits_solid_ribbon_and_hatch_gray_never_sets_aci7() {
        let mut doc = CadDocument::new("dxf");
        doc.layers = vec![CadLayer::default()];
        doc.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 201,
                        color: CadColor::Aci(1),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::LwPolyline {
                        closed: false,
                        plinegen: false,
                        elevation: 0.0,
                        const_width: 4.0,
                        vertices: vec![
                            CadPolylineVertex {
                                x: 0.0,
                                y: 0.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 20.0,
                                y: 0.0,
                                bulge: 0.0,
                            },
                            CadPolylineVertex {
                                x: 20.0,
                                y: 20.0,
                                bulge: 0.0,
                            },
                        ],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 202,
                        color: CadColor::Aci(251),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Hatch {
                        is_solid: true,
                        hatch_style: 0,
                        elevation: 0.0,
                        pattern_name: "SOLID".to_string(),
                        loops: vec![xcad_dwg_sandbox::CadHatchLoop {
                            closed: true,
                            vertices: vec![
                                CadPolylineVertex {
                                    x: 30.0,
                                    y: 0.0,
                                    bulge: 0.0,
                                },
                                CadPolylineVertex {
                                    x: 50.0,
                                    y: 0.0,
                                    bulge: 0.0,
                                },
                                CadPolylineVertex {
                                    x: 50.0,
                                    y: 20.0,
                                    bulge: 0.0,
                                },
                                CadPolylineVertex {
                                    x: 30.0,
                                    y: 20.0,
                                    bulge: 0.0,
                                },
                            ],
                        }],
                        def_lines: Vec::new(),
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 203,
                        color: CadColor::TrueColor([100, 110, 120]),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Hatch {
                        is_solid: true,
                        hatch_style: 0,
                        elevation: 0.0,
                        pattern_name: "SOLID".to_string(),
                        loops: vec![xcad_dwg_sandbox::CadHatchLoop {
                            closed: true,
                            vertices: vec![
                                CadPolylineVertex {
                                    x: 60.0,
                                    y: 0.0,
                                    bulge: 0.0,
                                },
                                CadPolylineVertex {
                                    x: 80.0,
                                    y: 0.0,
                                    bulge: 0.0,
                                },
                                CadPolylineVertex {
                                    x: 80.0,
                                    y: 20.0,
                                    bulge: 0.0,
                                },
                                CadPolylineVertex {
                                    x: 60.0,
                                    y: 20.0,
                                    bulge: 0.0,
                                },
                            ],
                        }],
                        def_lines: Vec::new(),
                    },
                },
            ],
        }];

        let layouts = vectorize_document(&doc).unwrap();
        let (_, decoded) = XcfScene::decode(&layouts[0].xcf_raw_bytes).unwrap();
        // Wide LWPOLYLINE emitted non-overlapping ribbon triangles:
        // 2 segments * 2 tris + 1 single outer bevel join tri = 5 red tris (no inner overlap!).
        let red_tris: Vec<_> = decoded
            .tris
            .iter()
            .filter(|t| t.rgba == [255, 0, 0, 255])
            .collect();
        assert_eq!(red_tris.len(), 5);
        assert!(decoded.lines.is_empty());

        // ACI 251 gray hatch preserves exact [91, 91, 91] RGB and does NOT set TRI_FLAG_ACI7
        let gray_tris: Vec<_> = decoded
            .tris
            .iter()
            .filter(|t| t.rgba == [91, 91, 91, 255])
            .collect();
        assert_eq!(gray_tris.len(), 2);
        assert!(gray_tris
            .iter()
            .all(|t| (unpack_order_flags(t.order_and_flags) & TRI_FLAG_ACI7) == 0));

        // TrueColor hatch preserves exact [100, 110, 120] RGB and does NOT set TRI_FLAG_ACI7
        let tc_tris: Vec<_> = decoded
            .tris
            .iter()
            .filter(|t| t.rgba == [100, 110, 120, 255])
            .collect();
        assert_eq!(tc_tris.len(), 2);
        assert!(tc_tris
            .iter()
            .all(|t| (unpack_order_flags(t.order_and_flags) & TRI_FLAG_ACI7) == 0));
    }

    #[test]
    fn dashed_wide_lwpolyline_preserves_gaps_and_model_or_insert_viewport_emits_no_border() {
        let mut doc = CadDocument::new("dxf");
        doc.layers = vec![CadLayer::default()];
        doc.blocks.insert(
            "VP_WRAP".to_string(),
            CadBlock {
                name: "VP_WRAP".to_string(),
                base_pt: [0.0; 3],
                entities: vec![CadEntity {
                    common: CadEntityCommon {
                        handle: 90,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Viewport(CadViewport {
                        id: 5,
                        active: true,
                        paper_center: [5000.0, 5000.0],
                        paper_size: [200.0, 100.0],
                        ..CadViewport::default()
                    }),
                }],
            },
        );
        doc.layouts = vec![
            CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: vec![
                    // Dashed wide LWPOLYLINE (100 units long, DASHED period = 19.05 -> multiple dashes!)
                    CadEntity {
                        common: CadEntityCommon {
                            handle: 1,
                            layer: "0".to_string(),
                            color: CadColor::Aci(3),
                            linetype: "DASHED".to_string(),
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::LwPolyline {
                            closed: false,
                            plinegen: false,
                            elevation: 0.0,
                            const_width: 2.0,
                            vertices: vec![
                                CadPolylineVertex {
                                    x: 0.0,
                                    y: 0.0,
                                    bulge: 0.0,
                                },
                                CadPolylineVertex {
                                    x: 100.0,
                                    y: 0.0,
                                    bulge: 0.0,
                                },
                            ],
                        },
                    },
                    // Direct VIEWPORT in Model Space must NOT emit a border frame or pull fitExtents!
                    CadEntity {
                        common: CadEntityCommon {
                            handle: 2,
                            layer: "0".to_string(),
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::Viewport(CadViewport {
                            id: 2,
                            active: true,
                            paper_center: [9000.0, 9000.0],
                            paper_size: [400.0, 300.0],
                            ..CadViewport::default()
                        }),
                    },
                ],
            },
            CadLayout {
                name: "Paper1".to_string(),
                block_name: "*Paper_Space".to_string(),
                is_paper: true,
                tab_order: 1,
                entities: vec![
                    // INSERT containing a VIEWPORT (depth > 0) must NOT emit a border frame!
                    CadEntity {
                        common: CadEntityCommon {
                            handle: 3,
                            layer: "0".to_string(),
                            in_paper_space: true,
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::Insert {
                            block_name: "VP_WRAP".to_string(),
                            ins_pt: [0.0, 0.0, 0.0],
                            scale: [1.0, 1.0, 1.0],
                            rotation_rad: 0.0,
                            num_cols: 1,
                            num_rows: 1,
                            col_spacing: 0.0,
                            row_spacing: 0.0,
                            attribs: Vec::new(),
                        },
                    },
                ],
            },
        ];

        let layouts = vectorize_document(&doc).unwrap();
        let (_, model) = XcfScene::decode(&layouts[0].xcf_raw_bytes).unwrap();
        // Dashed wide polyline produces >= 4 separate dashes (>= 8 ribbon tris), NOT 1 continuous 2-tri quad!
        assert!(
            model.tris.len() >= 8,
            "expected dashed wide polyline to emit >= 8 ribbon tris, got {}",
            model.tris.len()
        );
        // Model VIEWPORT at (9000, 9000) emitted 0 lines and did NOT pull model extents.
        assert!(model.lines.is_empty());
        assert!(model.head.wcs_extents[2] <= 105.0);

        let (_, paper) = XcfScene::decode(&layouts[1].xcf_raw_bytes).unwrap();
        // Nested INSERT VIEWPORT (depth > 0) emitted 0 lines.
        assert!(paper.lines.is_empty());
    }

    #[test]
    fn ocs_mirrored_extrusion_small_circle_batching_and_minsert_budget() {
        let mut doc = CadDocument::new("dxf");
        doc.layers = vec![
            CadLayer::default(),
            CadLayer {
                name: "L1".to_string(),
                color: CadColor::Aci(1),
                ..CadLayer::default()
            },
            CadLayer {
                name: "L_FROZEN".to_string(),
                frozen: true,
                ..CadLayer::default()
            },
        ];
        doc.blocks.insert(
            "UNIT".to_string(),
            CadBlock {
                name: "UNIT".to_string(),
                base_pt: [0.0; 3],
                entities: vec![CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [1.0, 0.0, 0.0],
                    },
                }],
            },
        );

        doc.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![
                // Mirrored OCS circle (extrusion = [0, 0, -1], center.x = +10 -> WCS x = -10) with small radius 0.15
                CadEntity {
                    common: CadEntityCommon {
                        handle: 1,
                        layer: "L1".to_string(),
                        extrusion: [0.0, 0.0, -1.0],
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Circle {
                        center: [10.0, 5.0, 0.0],
                        radius: 0.15,
                    },
                },
                // Translucent triangle emitted BEFORE opaque triangle: compact batching must place opaque first!
                CadEntity {
                    common: CadEntityCommon {
                        handle: 2,
                        layer: "L1".to_string(),
                        alpha: 128,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Solid {
                        elevation: 0.0,
                        corners: [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [10.0, 10.0]],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 3,
                        layer: "0".to_string(),
                        alpha: 255,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Solid {
                        elevation: 0.0,
                        corners: [[20.0, 0.0], [30.0, 0.0], [20.0, 10.0], [30.0, 10.0]],
                    },
                },
                // ACI 7 Chinese text must set LINE_FLAG_ACI7 in TXT0 order_and_flags
                CadEntity {
                    common: CadEntityCommon {
                        handle: 4,
                        layer: "0".to_string(),
                        color: CadColor::Aci(7),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Text {
                        ins_pt: [0.0, 0.0, 0.0],
                        align_pt: [0.0, 0.0],
                        height: 5.0,
                        rotation_rad: core::f64::consts::FRAC_PI_2,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        horiz_align: 0,
                        vert_align: 0,
                        style: "Standard".to_string(),
                        raw_text: "建筑".to_string(),
                    },
                },
                // INSERT on frozen layer must NOT expand its children!
                CadEntity {
                    common: CadEntityCommon {
                        handle: 5,
                        layer: "L_FROZEN".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Insert {
                        block_name: "UNIT".to_string(),
                        ins_pt: [500.0, 500.0, 0.0],
                        scale: [1.0, 1.0, 1.0],
                        rotation_rad: 0.0,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: Vec::new(),
                    },
                },
            ],
        }];

        let layouts = vectorize_document(&doc).unwrap();
        let scene = &layouts[0].scene;
        // Small r=0.15 circle must tessellate smoothly (>= 16 segments, not 4!) and mirror to x ~ -10.
        assert!(
            scene.lines.len() >= 16,
            "small r=0.15 circle should have >= 16 segments, got {}",
            scene.lines.len()
        );
        let circle_bbox = scene.entities[0].bbox_rte;
        let cx_wcs = scene.head.origin_f64[0] + 0.5 * f64::from(circle_bbox[0] + circle_bbox[2]);
        assert!(
            (cx_wcs - (-10.0)).abs() < 0.1,
            "mirrored OCS extrusion [0,0,-1] must map x=+10 to x=-10, got {cx_wcs}"
        );

        // Opaque triangles must strictly precede translucent triangles in TRI0.
        assert_eq!(scene.tris.len(), 4);
        assert_eq!(
            unpack_order_flags(scene.tris[0].order_and_flags) & TRI_FLAG_TRANSLUCENT,
            0
        );
        assert_eq!(
            unpack_order_flags(scene.tris[1].order_and_flags) & TRI_FLAG_TRANSLUCENT,
            0
        );
        assert_ne!(
            unpack_order_flags(scene.tris[2].order_and_flags) & TRI_FLAG_TRANSLUCENT,
            0
        );
        assert_ne!(
            unpack_order_flags(scene.tris[3].order_and_flags) & TRI_FLAG_TRANSLUCENT,
            0
        );

        // TXT0 ACI 7 flag must be set.
        assert_eq!(scene.texts.len(), 1);
        assert_ne!(
            unpack_order_flags(scene.texts[0].order_and_flags) & LINE_FLAG_ACI7,
            0
        );

        // Frozen INSERT at (500, 500) must not have been expanded.
        assert!(scene.head.wcs_extents[2] < 100.0);

        // MINSERT bomb budget check must return BudgetExceeded rather than OOM!
        let mut bomb = CadDocument::new("dxf");
        bomb.blocks.insert(
            "CELL".to_string(),
            CadBlock {
                name: "CELL".to_string(),
                base_pt: [0.0; 3],
                entities: vec![CadEntity {
                    common: CadEntityCommon::default(),
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [1.0, 0.0, 0.0],
                    },
                }],
            },
        );
        bomb.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::Insert {
                    block_name: "CELL".to_string(),
                    ins_pt: [0.0; 3],
                    scale: [1.0; 3],
                    rotation_rad: 0.0,
                    num_cols: 100,
                    num_rows: 100,
                    col_spacing: 2.0,
                    row_spacing: 2.0,
                    attribs: Vec::new(),
                },
            }],
        }];
        let err = vectorize_document_with_budgets(&bomb, 500, 500).unwrap_err();
        assert!(matches!(err, VectorizeError::BudgetExceeded(_)));
    }

    #[test]
    fn rank_compresses_draw_order_above_22bit_limit() {
        let huge = vec![
            10u64,
            1_000_000,
            u64::from(MAX_DRAW_ORDER) + 50,
            u64::from(MAX_DRAW_ORDER) + 5000,
        ];
        let compressed = compress_draw_orders(&huge);
        assert_eq!(compressed.len(), 4);
        for w in compressed.windows(2) {
            assert!(w[0] < w[1]);
        }
        assert!(compressed.iter().all(|&v| v <= MAX_DRAW_ORDER));
    }

    #[test]
    fn block_recursion_depth_cap_terminates_safely() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n2\r\nSELF_BLK\r\n10\r\n0\r\n20\r\n0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n10\r\n21\r\n0\r\n\
0\r\nINSERT\r\n8\r\n0\r\n2\r\nSELF_BLK\r\n10\r\n5\r\n20\r\n0\r\n\
0\r\nENDBLK\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nINSERT\r\n8\r\n0\r\n2\r\nSELF_BLK\r\n10\r\n0\r\n20\r\n0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";
        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        let layouts = vectorize_document(&doc).unwrap();
        assert_eq!(layouts[0].scene.lines.len(), MAX_BLOCK_DEPTH);
    }

    #[test]
    fn multi_viewport_paper_space_culls_strictly_off_viewport_primitives() {
        let mut doc = CadDocument::new("dxf");
        let model_ents = vec![
            CadEntity {
                common: CadEntityCommon {
                    handle: 1,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [10.0, 10.0, 0.0],
                    end: [90.0, 10.0, 0.0],
                },
            },
            CadEntity {
                common: CadEntityCommon {
                    handle: 2,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [1010.0, 10.0, 0.0],
                    end: [1090.0, 10.0, 0.0],
                },
            },
        ];
        let paper_ents = vec![
            CadEntity {
                common: CadEntityCommon {
                    handle: 10,
                    in_paper_space: true,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Viewport(CadViewport {
                    id: 2,
                    active: true,
                    paper_center: [50.0, 50.0],
                    paper_size: [100.0, 100.0],
                    model_target: [50.0, 50.0, 0.0],
                    view_dir: [0.0, 0.0, 1.0],
                    view_center_dcs: [0.0, 0.0],
                    view_height_dcs: 100.0,
                    ..CadViewport::default()
                }),
            },
            CadEntity {
                common: CadEntityCommon {
                    handle: 11,
                    in_paper_space: true,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Viewport(CadViewport {
                    id: 3,
                    active: true,
                    paper_center: [250.0, 50.0],
                    paper_size: [100.0, 100.0],
                    model_target: [1050.0, 50.0, 0.0],
                    view_dir: [0.0, 0.0, 1.0],
                    view_center_dcs: [0.0, 0.0],
                    view_height_dcs: 100.0,
                    ..CadViewport::default()
                }),
            },
        ];
        doc.layouts = vec![
            CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: model_ents,
            },
            CadLayout {
                name: "Layout1".to_string(),
                block_name: "*Paper_Space".to_string(),
                is_paper: true,
                tab_order: 1,
                entities: paper_ents,
            },
        ];

        let layouts = vectorize_document(&doc).unwrap();
        let paper = &layouts[1].scene;
        let vp1_lines: Vec<_> = paper.lines.iter().filter(|l| l.viewport_id == 1).collect();
        let vp2_lines: Vec<_> = paper.lines.iter().filter(|l| l.viewport_id == 2).collect();
        assert_eq!(
            vp1_lines.len(),
            1,
            "VP1 must cull off-viewport line at x=1010..1090"
        );
        assert_eq!(
            vp2_lines.len(),
            1,
            "VP2 must cull off-viewport line at x=10..90"
        );
        // Culled model entities must NOT leak empty ENT0 metadata records:
        // expect 2 retained baked model entities (viewport_id > 0) + 2 paper-space viewport border entities (viewport_id == 0).
        let baked_model_entities: Vec<_> = paper
            .entities
            .iter()
            .filter(|e| e.viewport_id > 0)
            .collect();
        let vp_border_entities: Vec<_> = paper
            .entities
            .iter()
            .filter(|e| e.viewport_id == 0 && e.entity_kind == 13)
            .collect();
        assert_eq!(
            baked_model_entities.len(),
            2,
            "expected exactly 2 retained baked model ENT0 records (1 per viewport), got {}",
            baked_model_entities.len()
        );
        assert_eq!(
            vp_border_entities.len(),
            2,
            "expected 2 paper-space viewport border ENT0 records, got {}",
            vp_border_entities.len()
        );
        assert_eq!(paper.entities.len(), 4);
    }

    #[test]
    fn text_descender_near_viewport_edge_is_not_falsely_culled() {
        let mut doc = CadDocument::new("dxf");
        // Two viewports enable viewport AABB culling. VP1 spans paper [0..100, 0..100] with margin
        // 100 * 0.03 + 5.0 = 8.0 -> cull box [-8..108, -8..108].
        // A text run with baseline y = 110.0 and height = 10.0 has descender reach down to
        // 110 - 0.5 * 10 = 105.0 <= 108.0, so it must NOT be culled; far text at y = 5000 must be culled.
        let model_ents = vec![
            CadEntity {
                common: CadEntityCommon {
                    handle: 1,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Text {
                    ins_pt: [20.0, 110.0, 0.0],
                    align_pt: [0.0, 0.0],
                    height: 10.0,
                    rotation_rad: 0.0,
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "Standard".to_string(),
                    raw_text: "建筑".to_string(),
                },
            },
            CadEntity {
                common: CadEntityCommon {
                    handle: 2,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Text {
                    ins_pt: [20.0, 5000.0, 0.0],
                    align_pt: [0.0, 0.0],
                    height: 10.0,
                    rotation_rad: 0.0,
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "Standard".to_string(),
                    raw_text: "远方".to_string(),
                },
            },
        ];
        let paper_ents = vec![
            CadEntity {
                common: CadEntityCommon {
                    handle: 10,
                    in_paper_space: true,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Viewport(CadViewport {
                    id: 2,
                    active: true,
                    paper_center: [50.0, 50.0],
                    paper_size: [100.0, 100.0],
                    model_target: [50.0, 50.0, 0.0],
                    view_dir: [0.0, 0.0, 1.0],
                    view_center_dcs: [0.0, 0.0],
                    view_height_dcs: 100.0,
                    ..CadViewport::default()
                }),
            },
            CadEntity {
                common: CadEntityCommon {
                    handle: 11,
                    in_paper_space: true,
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Viewport(CadViewport {
                    id: 3,
                    active: true,
                    paper_center: [300.0, 50.0],
                    paper_size: [100.0, 100.0],
                    model_target: [3000.0, 50.0, 0.0],
                    view_dir: [0.0, 0.0, 1.0],
                    view_center_dcs: [0.0, 0.0],
                    view_height_dcs: 100.0,
                    ..CadViewport::default()
                }),
            },
        ];
        doc.layouts = vec![
            CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: model_ents,
            },
            CadLayout {
                name: "Layout1".to_string(),
                block_name: "*Paper_Space".to_string(),
                is_paper: true,
                tab_order: 1,
                entities: paper_ents,
            },
        ];

        let layouts = vectorize_document(&doc).unwrap();
        let paper = &layouts[1].scene;
        let vp1_texts: Vec<_> = paper.texts.iter().filter(|t| t.viewport_id == 1).collect();
        assert_eq!(
            vp1_texts.len(),
            1,
            "edge TXT0 run with overlapping descender must be retained in VP1"
        );
        // Only the retained VP1 edge text should have a baked model ENT0 record (`viewport_id > 0`),
        // alongside the 2 paper-space viewport border ENT0 records (`viewport_id == 0`).
        let baked_model_entities: Vec<_> = paper
            .entities
            .iter()
            .filter(|e| e.viewport_id > 0)
            .collect();
        let vp_border_entities: Vec<_> = paper
            .entities
            .iter()
            .filter(|e| e.viewport_id == 0 && e.entity_kind == 13)
            .collect();
        assert_eq!(baked_model_entities.len(), 1);
        assert_eq!(vp_border_entities.len(), 2);
        assert_eq!(paper.entities.len(), 3);
    }

    #[test]
    fn model_space_curve_preserves_full_detail_while_paper_viewport_caps_segments() {
        let mut doc = CadDocument::new("dxf");
        let model_ents = vec![
            CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::Circle {
                    center: [0.0, 0.0, 0.0],
                    radius: 100.0,
                },
            },
            CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::Ellipse {
                    center: [2000.0, 0.0, 0.0],
                    major_axis: [5000.0, 0.0, 0.0],
                    axis_ratio: 0.5,
                    start_param: 0.0,
                    end_param: TAU,
                },
            },
        ];
        let paper_ents = vec![CadEntity {
            common: CadEntityCommon {
                handle: 10,
                in_paper_space: true,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Viewport(CadViewport {
                id: 2,
                active: true,
                paper_center: [100.0, 100.0],
                paper_size: [200.0, 200.0],
                model_target: [0.0, 0.0, 0.0],
                view_dir: [0.0, 0.0, 1.0],
                view_center_dcs: [0.0, 0.0],
                view_height_dcs: 20000.0,
                ..CadViewport::default()
            }),
        }];
        doc.layouts = vec![
            CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: model_ents,
            },
            CadLayout {
                name: "Layout1".to_string(),
                block_name: "*Paper_Space".to_string(),
                is_paper: true,
                tab_order: 1,
                entities: paper_ents,
            },
        ];

        let layouts = vectorize_document(&doc).unwrap();
        // Standalone r=100 Model Space circle must achieve <= 0.05 chord error:
        // r * (1 - cos(PI / N)) <= 0.05 => N >= 100 segments.
        let model_circle_segs = layouts[0]
            .scene
            .lines
            .iter()
            .filter(|l| l.entity_idx == 0)
            .count();
        let chord_err = 100.0 * (1.0 - (core::f64::consts::PI / (model_circle_segs as f64)).cos());
        assert!(
            chord_err <= 0.05,
            "Model Space r=100 circle chord error {chord_err:.5} exceeded 0.05 (segs={model_circle_segs})"
        );
        // Inside Paper Space viewport, coarser cap keeps both curves <= 64 segments each (<= 128 total).
        let paper_total = layouts[1].scene.lines.len();
        assert!(
            (32..=128).contains(&paper_total),
            "Paper viewport circle + ellipse should stay within 32..=128 segs, got {paper_total}"
        );
    }

    #[test]
    fn insert_owned_attribs_honor_visibility_and_enclosing_space() {
        let mut doc = CadDocument::new("dxf");
        doc.layers = vec![
            CadLayer::default(),
            CadLayer {
                name: "TITLE".to_string(),
                color: CadColor::Aci(1),
                ..CadLayer::default()
            },
            CadLayer {
                name: "FROZEN".to_string(),
                frozen: true,
                ..CadLayer::default()
            },
        ];
        doc.blocks.insert(
            "TB".to_string(),
            CadBlock {
                name: "TB".to_string(),
                base_pt: [0.0; 3],
                entities: Vec::new(),
            },
        );
        doc.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![
                // Visible INSERT on TITLE layer (ACI 1 = Red) with non-trivial ins_pt/scale:
                // owned ATTRIB on layer "0" with ByBlock color must inherit TITLE + Red WITHOUT
                // being double-transformed by INSERT's ins_pt/scale!
                CadEntity {
                    common: CadEntityCommon {
                        handle: 1,
                        layer: "TITLE".to_string(),
                        color: CadColor::Aci(1),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Insert {
                        block_name: "TB".to_string(),
                        ins_pt: [100.0, 200.0, 0.0],
                        scale: [2.0, 2.0, 1.0],
                        rotation_rad: 0.0,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: vec![CadEntity {
                            common: CadEntityCommon {
                                handle: 2,
                                layer: "0".to_string(),
                                color: CadColor::ByBlock,
                                ..CadEntityCommon::default()
                            },
                            kind: CadEntityKind::Text {
                                ins_pt: [110.0, 205.0, 0.0],
                                align_pt: [0.0, 0.0],
                                height: 5.0,
                                rotation_rad: 0.0,
                                width_factor: 1.0,
                                oblique_rad: 0.0,
                                horiz_align: 0,
                                vert_align: 0,
                                style: "Standard".to_string(),
                                raw_text: "标题".to_string(),
                            },
                        }],
                    },
                },
                // Frozen INSERT must suppress its owned ATTRIB completely!
                CadEntity {
                    common: CadEntityCommon {
                        handle: 3,
                        layer: "FROZEN".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Insert {
                        block_name: "TB".to_string(),
                        ins_pt: [0.0; 3],
                        scale: [1.0; 3],
                        rotation_rad: 0.0,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: vec![CadEntity {
                            common: CadEntityCommon {
                                handle: 4,
                                layer: "0".to_string(),
                                ..CadEntityCommon::default()
                            },
                            kind: CadEntityKind::Text {
                                ins_pt: [500.0, 500.0, 0.0],
                                align_pt: [0.0, 0.0],
                                height: 5.0,
                                rotation_rad: 0.0,
                                width_factor: 1.0,
                                oblique_rad: 0.0,
                                horiz_align: 0,
                                vert_align: 0,
                                style: "Standard".to_string(),
                                raw_text: "隐藏".to_string(),
                            },
                        }],
                    },
                },
            ],
        }];

        let layouts = vectorize_document(&doc).unwrap();
        let scene = &layouts[0].scene;
        assert_eq!(
            scene.texts.len(),
            1,
            "frozen INSERT ATTRIB must be suppressed"
        );
        let txt = &scene.texts[0];
        assert_eq!(
            txt.layer_id, 1,
            "layer 0 ATTRIB must inherit INSERT layer TITLE"
        );
        assert_eq!(
            txt.rgba,
            aci_to_rgba(1, 255),
            "ByBlock ATTRIB must inherit INSERT color"
        );
        let ax = scene.head.origin_f64[0] + f64::from(txt.anchor_rte[0]);
        let ay = scene.head.origin_f64[1] + f64::from(txt.anchor_rte[1]);
        assert!(
            (ax - 110.0).abs() < 0.01 && (ay - 205.0).abs() < 0.01,
            "ATTRIB must stay in enclosing space (110,205), got ({ax},{ay})"
        );
    }

    #[test]
    fn text_width_factor_not_double_multiplied_by_style_and_cw_hatch_stays_bounded() {
        // Synthetic DXF containing:
        // 1. STYLE "NARROW" with width_factor = 0.8 and a TEXT with explicit width_factor = 0.5:
        //    TEXT must use 0.5 directly (`basis_u = 5.0 * 0.5 = 2.5`), NOT `5.0 * 0.5 * 0.8 = 2.0`.
        // 2. Solid HATCH with a small 8x8 glyph box containing a tiny 1° CW elliptical arc of
        //    radius 45 (`73=0`): triangulated extents must remain within `[0..12, 0..12]`.
        let dxf = "\
0\r\nSECTION\r\n2\r\nTABLES\r\n0\r\nTABLE\r\n2\r\nSTYLE\r\n\
0\r\nSTYLE\r\n2\r\nNARROW\r\n40\r\n0.0\r\n41\r\n0.8\r\n50\r\n0.0\r\n\
0\r\nENDTAB\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nTEXT\r\n8\r\n0\r\n10\r\n2.0\r\n20\r\n2.0\r\n40\r\n5.0\r\n41\r\n0.5\r\n7\r\nNARROW\r\n1\r\n设计日期\r\n\
0\r\nHATCH\r\n8\r\n0\r\n70\r\n1\r\n91\r\n1\r\n92\r\n1\r\n93\r\n4\r\n\
72\r\n1\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n8.0\r\n21\r\n0.0\r\n\
72\r\n1\r\n10\r\n8.0\r\n20\r\n0.0\r\n11\r\n8.0\r\n21\r\n8.0\r\n\
72\r\n3\r\n10\r\n0.0\r\n20\r\n-37.0\r\n11\r\n45.0\r\n21\r\n0.0\r\n40\r\n1.0\r\n50\r\n270.0\r\n51\r\n280.0\r\n73\r\n0\r\n\
72\r\n1\r\n10\r\n0.0\r\n20\r\n8.0\r\n11\r\n0.0\r\n21\r\n0.0\r\n97\r\n0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        let layouts = vectorize_document(&doc).unwrap();
        let scene = &layouts[0].scene;

        assert_eq!(scene.texts.len(), 1);
        let bu_len =
            f64::from(scene.texts[0].basis_u[0]).hypot(f64::from(scene.texts[0].basis_u[1]));
        assert!(
            (bu_len - 2.5).abs() < 1e-4,
            "TEXT width_factor must not be multiplied by STYLE.width_factor: expected basis_u=2.5, got {bu_len}"
        );

        assert!(!scene.tris.is_empty(), "solid HATCH must triangulate");
        let ext = scene.head.wcs_extents;
        assert!(
            ext[0] >= -1.0 && ext[1] >= -1.0 && ext[2] <= 20.0 && ext[3] <= 20.0,
            "CW elliptical arc HATCH exploded extents: {ext:?}"
        );
    }

    #[test]
    fn pattern_hatch_clips_dots_and_dashes_with_island_cutout_and_no_boundary_stroke() {
        // Synthetic non-solid DOTS HATCH: 20x10 outer rectangle with a 6x4 inner hole `[7..13, 3..7]`.
        // Must emit ONLY LINE_FLAG_DOT_POINT dots (zero boundary outline segments) and strictly ZERO
        // dots inside the inner cutout hole.
        let mut doc = CadDocument::new("dxf");
        doc.layers = vec![CadLayer::default()];
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| xcad_dwg_sandbox::CadHatchLoop {
            closed: true,
            vertices: vec![
                CadPolylineVertex {
                    x: x0,
                    y: y0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: x1,
                    y: y0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: x1,
                    y: y1,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: x0,
                    y: y1,
                    bulge: 0.0,
                },
            ],
        };
        doc.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 501,
                        color: CadColor::Aci(3),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Hatch {
                        is_solid: false,
                        hatch_style: 0,
                        elevation: 0.0,
                        pattern_name: "DOTS".to_string(),
                        loops: vec![rect(0.0, 0.0, 20.0, 10.0), rect(7.0, 3.0, 13.0, 7.0)],
                        def_lines: vec![CadHatchDefLine {
                            angle_rad: 0.0,
                            base_pt: [0.5, 0.5],
                            offset: [0.0, 1.0],
                            dashes: vec![0.0, -1.0],
                        }],
                    },
                },
                // Ultra-dense pattern hatch must remain safely bounded by MAX_HATCH_PATTERN_PRIMS.
                CadEntity {
                    common: CadEntityCommon {
                        handle: 502,
                        color: CadColor::Aci(1),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Hatch {
                        is_solid: false,
                        hatch_style: 0,
                        elevation: 0.0,
                        pattern_name: "DENSE".to_string(),
                        loops: vec![rect(100.0, 0.0, 200.0, 100.0)],
                        def_lines: vec![CadHatchDefLine {
                            angle_rad: 0.0,
                            base_pt: [100.0, 0.0],
                            offset: [0.0, 0.05],
                            dashes: vec![0.0, -0.05],
                        }],
                    },
                },
            ],
        }];

        let layouts = vectorize_document(&doc).unwrap();
        let scene = &layouts[0].scene;
        let ox = scene.head.origin_f64[0];
        let oy = scene.head.origin_f64[1];

        let green_lines: Vec<_> = scene
            .lines
            .iter()
            .filter(|l| l.rgba == aci_to_rgba(3, 255))
            .collect();
        assert!(
            green_lines.len() >= 150,
            "DOTS hatch must emit clipped dot points, got {}",
            green_lines.len()
        );
        for l in &green_lines {
            let flags = unpack_order_flags(l.order_and_flags);
            assert_ne!(
                flags & LINE_FLAG_DOT_POINT,
                0,
                "DOTS hatch must emit ONLY dot points (no boundary stroke segments)"
            );
            let x = ox + f64::from(l.p0[0]);
            let y = oy + f64::from(l.p0[1]);
            assert!((0.0..=20.0).contains(&x) && (0.0..=10.0).contains(&y));
            let inside_hole = x > 7.001 && x < 12.999 && y > 3.001 && y < 6.999;
            assert!(
                !inside_hole,
                "dot ({x}, {y}) leaked inside island cutout hole [7..13, 3..7]"
            );
        }

        let red_count = scene
            .lines
            .iter()
            .filter(|l| l.rgba == aci_to_rgba(1, 255))
            .count();
        assert!(red_count > 0 && red_count <= MAX_HATCH_PATTERN_PRIMS);
    }

    #[test]
    fn hatch_ulp_guard_all_negative_dashes_and_style75_outer_ignore() {
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| xcad_dwg_sandbox::CadHatchLoop {
            closed: true,
            vertices: vec![
                CadPolylineVertex {
                    x: x0,
                    y: y0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: x1,
                    y: y0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: x1,
                    y: y1,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: x0,
                    y: y1,
                    bulge: 0.0,
                },
            ],
        };
        let mut doc = CadDocument::new("dxf");
        doc.layers = vec![CadLayer::default()];

        // 1. Extreme base_pt offset (1e17 along line direction) + tiny dash 1.0 + all-negative defline:
        //    must terminate cleanly without ULP infinite loop and still emit dashes inside [0..20].
        // 2. Three concentric rings (`outer [0..30]`, `mid [5..25]`, `inner [10..20]`):
        //    - style 1 (Outer): keeps depth <= 1 -> inner island `[10..20]` stays EMPTY (not filled!).
        //    - style 2 (Ignore): keeps depth == 0 -> center `[10..20]` IS filled!
        doc.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 601,
                        color: CadColor::Aci(3),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Hatch {
                        is_solid: false,
                        hatch_style: 0,
                        elevation: 0.0,
                        pattern_name: "ULP_TEST".to_string(),
                        loops: vec![rect(0.0, 0.0, 20.0, 4.0)],
                        def_lines: vec![
                            CadHatchDefLine {
                                angle_rad: 0.0,
                                base_pt: [-1.0e17, 1.0],
                                offset: [0.0, 2.0],
                                dashes: vec![1.0, -1.0],
                            },
                            CadHatchDefLine {
                                angle_rad: 0.0,
                                base_pt: [0.0, 1.0],
                                offset: [0.0, 1.0],
                                dashes: vec![-2.0, -3.0], // all-negative gaps: must skip cleanly
                            },
                        ],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 602,
                        color: CadColor::Aci(1),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Hatch {
                        is_solid: false,
                        hatch_style: 1, // Outer: depth <= 1 -> [5..25] stays hollow including [10..20]
                        elevation: 0.0,
                        pattern_name: "OUTER".to_string(),
                        loops: vec![
                            rect(50.0, 0.0, 80.0, 30.0),
                            rect(55.0, 5.0, 75.0, 25.0),
                            rect(60.0, 10.0, 70.0, 20.0),
                        ],
                        def_lines: vec![CadHatchDefLine {
                            angle_rad: 0.0,
                            base_pt: [50.0, 15.0],
                            offset: [0.0, 10.0],
                            dashes: Vec::new(),
                        }],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 603,
                        color: CadColor::Aci(5),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Hatch {
                        is_solid: false,
                        hatch_style: 2, // Ignore: depth == 0 only -> single full span [100..130]
                        elevation: 0.0,
                        pattern_name: "IGNORE".to_string(),
                        loops: vec![
                            rect(100.0, 0.0, 130.0, 30.0),
                            rect(105.0, 5.0, 125.0, 25.0),
                            rect(110.0, 10.0, 120.0, 20.0),
                        ],
                        def_lines: vec![CadHatchDefLine {
                            angle_rad: 0.0,
                            base_pt: [100.0, 15.0],
                            offset: [0.0, 10.0],
                            dashes: Vec::new(),
                        }],
                    },
                },
            ],
        }];

        let layouts = vectorize_document(&doc).unwrap();
        let scene = &layouts[0].scene;
        let ox = scene.head.origin_f64[0];
        let oy = scene.head.origin_f64[1];

        let green_lines: Vec<_> = scene
            .lines
            .iter()
            .filter(|l| l.rgba == aci_to_rgba(3, 255))
            .collect();
        assert!(
            !green_lines.is_empty(),
            "1e17 base_pt hatch must emit dashes cleanly without ULP stall"
        );

        // Style 1 (Outer) at y=15 must only span [50..55] and [75..80] (NEVER inside [60..70]!).
        let red_mid: Vec<_> = scene
            .lines
            .iter()
            .filter(|l| {
                l.rgba == aci_to_rgba(1, 255) && ((oy + f64::from(l.p0[1])) - 15.0).abs() < 0.1
            })
            .collect();
        assert_eq!(
            red_mid.len(),
            2,
            "style=1 Outer must drop depth>=2 island: {red_mid:?}"
        );
        for l in &red_mid {
            let mid_x = ox + 0.5 * (f64::from(l.p0[0]) + f64::from(l.p1[0]));
            assert!(
                !(60.0..=70.0).contains(&mid_x),
                "style=1 Outer must not fill depth=2 inner ring: mid_x={mid_x}"
            );
        }

        // Style 2 (Ignore) at y=15 must span continuously from 100 to 130 (1 single segment).
        let blue_mid: Vec<_> = scene
            .lines
            .iter()
            .filter(|l| {
                l.rgba == aci_to_rgba(5, 255) && ((oy + f64::from(l.p0[1])) - 15.0).abs() < 0.1
            })
            .collect();
        assert_eq!(
            blue_mid.len(),
            1,
            "style=2 Ignore must ignore all inner islands"
        );
        let bx0 = ox + f64::from(blue_mid[0].p0[0]);
        let bx1 = ox + f64::from(blue_mid[0].p1[0]);
        assert!(
            (bx1 - bx0).abs() > 29.0,
            "style=2 Ignore span must cross full outer width"
        );
    }

    #[test]
    fn m2a_predefined_pat_lookup_ocs_viewport_guard_parity_and_font_aware_text() {
        // 1. DXF with non-solid HATCH named "ANSI31" lacking inline deflines (scale=8.0, angle=45° -> 90° vertical lines),
        //    plus two TEXT entities using `%%134`: one on `ENG` style (`tssdeng.shx`) and one on `WEST` (`romans.shx`).
        let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$DWGCODEPAGE\r\n3\r\nANSI_1252\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nTABLES\r\n0\r\nTABLE\r\n2\r\nSTYLE\r\n\
0\r\nSTYLE\r\n2\r\nENG\r\n3\r\ntssdeng.shx\r\n41\r\n1.0\r\n50\r\n0.0\r\n\
0\r\nSTYLE\r\n2\r\nWEST\r\n3\r\nromans.shx\r\n41\r\n1.0\r\n50\r\n0.0\r\n\
0\r\nENDTAB\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nHATCH\r\n8\r\n0\r\n2\r\nansi31\r\n70\r\n0\r\n76\r\n1\r\n41\r\n8.0\r\n52\r\n45.0\r\n\
91\r\n1\r\n92\r\n2\r\n72\r\n0\r\n73\r\n1\r\n93\r\n4\r\n\
10\r\n0.0\r\n20\r\n0.0\r\n10\r\n10.0\r\n20\r\n0.0\r\n10\r\n10.0\r\n20\r\n10.0\r\n10\r\n0.0\r\n20\r\n10.0\r\n97\r\n0\r\n\
0\r\nTEXT\r\n8\r\n0\r\n10\r\n20.0\r\n20\r\n0.0\r\n40\r\n5.0\r\n7\r\nENG\r\n1\r\n%%134\r\n\
0\r\nTEXT\r\n8\r\n0\r\n10\r\n40.0\r\n20\r\n0.0\r\n40\r\n5.0\r\n7\r\nWEST\r\n1\r\n%%134\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        let layouts = vectorize_document(&doc).unwrap();
        let scene = &layouts[0].scene;

        // Predefined ANSI31 (45° + 45° = 90° vertical lines at spacing 0.125*8 = 1.0) must emit ~9..10 vertical hatch lines!
        let hatch_lines: Vec<_> = scene
            .lines
            .iter()
            .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) == 0)
            .collect();
        assert!(
            hatch_lines.len() >= 8,
            "predefined ANSI31 without inline deflines must emit hatch lines, got {}",
            hatch_lines.len()
        );
        for l in &hatch_lines {
            assert!(
                (l.p0[0] - l.p1[0]).abs() < 1e-3,
                "ANSI31 rotated by +45° must produce vertical hatch lines, got {:?}->{:?}",
                l.p0,
                l.p1
            );
        }

        // ENG style (`tssdeng.shx`) `%%134` routes to SHX rebar glyph strokes (LIN0).
        let glyph_strokes: Vec<_> = scene
            .lines
            .iter()
            .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_GLYPH_STROKE) != 0)
            .collect();
        assert!(
            !glyph_strokes.is_empty(),
            "ENG style %%134 must emit SHX rebar strokes"
        );

        // WEST style (`romans.shx`) `%%134` decodes via ANSI_1252 to '†' in TXT0.
        assert_eq!(scene.texts.len(), 1);
        let txt = &scene.texts[0];
        let s = core::str::from_utf8(
            &scene.strings[txt.text_off as usize..(txt.text_off + txt.text_len) as usize],
        )
        .unwrap();
        assert_eq!(s, "†");

        // 2. Pre-viewport OCS Guard 1 parity: same dense HATCH (E=1000 -> D_eff=8000, spacing=0.1 -> 10_000 > 8000)
        //    must degrade identically to solid TRI0 in BOTH Model Space and 1:100 Paper Space viewport!
        let mut doc2 = CadDocument::new("dxf");
        let dense_rect = xcad_dwg_sandbox::CadHatchLoop {
            closed: true,
            vertices: vec![
                CadPolylineVertex {
                    x: 0.0,
                    y: 0.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 1000.0,
                    y: 0.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 1000.0,
                    y: 1000.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 0.0,
                    y: 1000.0,
                    bulge: 0.0,
                },
            ],
        };
        let model_hatch = CadEntity {
            common: CadEntityCommon::default(),
            kind: CadEntityKind::Hatch {
                is_solid: false,
                hatch_style: 0,
                elevation: 0.0,
                pattern_name: "DENSE_GUARD1".to_string(),
                loops: vec![dense_rect],
                def_lines: vec![CadHatchDefLine {
                    angle_rad: 0.0,
                    base_pt: [0.0, 0.0],
                    offset: [0.0, 0.1],
                    dashes: Vec::new(),
                }],
            },
        };
        let vp_ent = CadEntity {
            common: CadEntityCommon {
                handle: 99,
                in_paper_space: true,
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Viewport(CadViewport {
                id: 2,
                active: true,
                paper_center: [50.0, 50.0],
                paper_size: [100.0, 100.0],
                model_target: [500.0, 500.0, 0.0],
                view_dir: [0.0, 0.0, 1.0],
                view_center_dcs: [0.0, 0.0],
                view_height_dcs: 10_000.0, // 1:100 scale!
                ..CadViewport::default()
            }),
        };
        doc2.layouts = vec![
            CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: vec![model_hatch],
            },
            CadLayout {
                name: "Layout1".to_string(),
                block_name: "*Paper_Space".to_string(),
                is_paper: true,
                tab_order: 1,
                entities: vec![vp_ent],
            },
        ];
        let vec2_a = vectorize_document(&doc2).unwrap();
        let vec2_b = vectorize_document(&doc2).unwrap();
        assert_eq!(vec2_a[0].xcf_raw_bytes, vec2_b[0].xcf_raw_bytes);
        assert_eq!(vec2_a[1].xcf_raw_bytes, vec2_b[1].xcf_raw_bytes);
        assert!(
            !vec2_a[0].scene.tris.is_empty() && vec2_a[0].scene.lines.is_empty(),
            "Model Space dense hatch must fall back to solid TRI0"
        );
        let paper_vp_tris = vec2_a[1]
            .scene
            .tris
            .iter()
            .filter(|t| t.viewport_id == 1)
            .count();
        let paper_vp_lines = vec2_a[1]
            .scene
            .lines
            .iter()
            .filter(|l| l.viewport_id == 1)
            .count();
        assert!(
            paper_vp_tris > 0 && paper_vp_lines == 0,
            "1:100 Paper Space viewport must match Model Space solid TRI0 fallback"
        );
    }

    #[test]
    fn patterned_figure8_hatch_normalizes_and_emits_lines() {
        let mut doc = CadDocument::new("dxf");
        let bowtie = xcad_dwg_sandbox::CadHatchLoop {
            closed: true,
            vertices: vec![
                CadPolylineVertex {
                    x: 0.0,
                    y: 0.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 10.0,
                    y: 10.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 10.0,
                    y: 0.0,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: 0.0,
                    y: 10.0,
                    bulge: 0.0,
                },
            ],
        };
        doc.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::Hatch {
                    is_solid: false,
                    hatch_style: 0,
                    elevation: 0.0,
                    pattern_name: "BOWTIE_PAT".to_string(),
                    loops: vec![bowtie],
                    def_lines: vec![CadHatchDefLine {
                        angle_rad: 0.0,
                        base_pt: [0.0, 0.5],
                        offset: [0.0, 1.0],
                        dashes: Vec::new(),
                    }],
                },
            }],
        }];
        let layouts = vectorize_document(&doc).unwrap();
        assert!(
            layouts[0].scene.lines.len() >= 10,
            "patterned symmetric figure-8 hatch must emit clipped lines in both lobes, got {}",
            layouts[0].scene.lines.len()
        );
    }

    #[test]
    fn step1_static_assets_oncelock_and_borrowed_linetypes() {
        let a1 = static_vectorizer_assets();
        let a2 = static_vectorizer_assets();
        assert!(
            std::ptr::eq(a1, a2),
            "OnceLock assets must share static address"
        );

        let empty_doc = CadDocument::new("dxf");
        let lt_borrowed = resolve_doc_linetypes(&empty_doc);
        assert!(
            matches!(lt_borrowed, Cow::Borrowed(_)),
            "empty doc.linetypes must borrow static LinetypeTable without cloning"
        );

        let mut custom_doc = CadDocument::new("dxf");
        custom_doc.linetypes.push(xcad_dwg_sandbox::CadLinetype {
            name: "CUSTOM_STEP1".to_string(),
            pattern_length: 10.0,
            elements: vec![
                xcad_dwg_sandbox::CadLinetypeElement {
                    length: 5.0,
                    complex_flag: 0,
                },
                xcad_dwg_sandbox::CadLinetypeElement {
                    length: -5.0,
                    complex_flag: 0,
                },
            ],
        });
        let lt_owned = resolve_doc_linetypes(&custom_doc);
        assert!(
            matches!(lt_owned, Cow::Owned(_)),
            "custom doc.linetypes must clone and extend"
        );
        assert!(lt_owned.get("  custom_step1 ").is_some());
        assert!(lt_owned.get("CUSTOM_STEP1").is_some());
    }

    #[test]
    fn step1_resolve_layer_and_style_borrows_linetype_with_exact_semantics() {
        let mut doc = CadDocument::new("dxf");
        doc.layers = vec![
            CadLayer {
                name: "0".to_string(),
                linetype: "LayerZeroLt".to_string(),
                ..CadLayer::default()
            },
            CadLayer {
                name: "WALLS".to_string(),
                linetype: "WallDash".to_string(),
                ..CadLayer::default()
            },
        ];
        let (_ordered, layer_index, xclip_noplot) = build_layer_table(&doc);
        let style_map = HashMap::new();
        let assets = static_vectorizer_assets();
        let raster_hashes = HashMap::new();
        let no_frozen = HashSet::new();
        let ctx = EmitContext {
            doc: &doc,
            layer_index: &layer_index,
            xclip_noplot_layer_id: xclip_noplot,
            ltypes: &assets.base_ltypes,
            pat_lib: &assets.pat_lib,
            style_map: &style_map,
            fonts: &assets.fonts,
            raster_hashes: &raster_hashes,
            is_paper_layout: false,
            viewport_id: 0,
            projection: None,
            frozen_layers: &no_frozen,
            proxy_style_overlay: None,
        };
        let inherited = InheritedProps {
            layer: "WALLS".to_string(),
            color: CadColor::Aci(7),
            alpha: 255,
            lineweight: CadLineweight::Default,
            linetype: "BlockDash".to_string(),
        };

        let make_ent = |layer: &str, lt: &str| CadEntity {
            common: CadEntityCommon {
                layer: layer.to_string(),
                linetype: lt.to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Line {
                start: [0.0, 0.0, 0.0],
                end: [10.0, 0.0, 0.0],
            },
        };

        let e_bylayer = make_ent(" walls ", "  byLayer ");
        let (st1, lt1) = ctx.resolve_layer_and_style(&e_bylayer, &inherited).unwrap();
        assert_eq!(st1.layer_id, 1);
        assert_eq!(lt1, "WallDash");

        let e_byblock = make_ent("0", " ByBlock\t");
        let (st2, lt2) = ctx.resolve_layer_and_style(&e_byblock, &inherited).unwrap();
        assert_eq!(st2.layer_id, 1);
        assert_eq!(lt2, "BlockDash");

        let e_explicit = make_ent("WALLS", "  MyCustomLt ");
        let (_st3, lt3) = ctx
            .resolve_layer_and_style(&e_explicit, &inherited)
            .unwrap();
        assert_eq!(lt3, "  MyCustomLt ");
    }

    #[test]
    fn step1_profiled_matches_unprofiled_and_reports_stage_timings() {
        let mut doc = CadDocument::new("dxf");
        doc.layouts = vec![CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: (0..200)
                .map(|i| CadEntity {
                    common: CadEntityCommon {
                        handle: 100 + i as u64,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [i as f64, 0.0, 0.0],
                        end: [i as f64 + 10.0, 10.0, 0.0],
                    },
                })
                .collect(),
        }];
        let opts = VectorizeOptions::default();
        let plain = vectorize_single_layout_bundle(&doc, 0, &opts).unwrap();
        let (profiled, timings) = vectorize_single_layout_bundle_profiled(&doc, 0, &opts).unwrap();
        assert_eq!(plain.primary_xcf_raw_bytes, profiled.primary_xcf_raw_bytes);
        assert_eq!(plain.search_xcf_raw_bytes, profiled.search_xcf_raw_bytes);
        assert!(timings.effective_threads >= 1);
        assert!(timings.shard_count >= 1);
        assert_eq!(timings.hatch_replayed_shards, 0);

        let (profiled_1t, timings_1t) =
            vectorize_single_layout_bundle_profiled_with_threads(&doc, 0, &opts, 1).unwrap();
        assert_eq!(
            plain.primary_xcf_raw_bytes,
            profiled_1t.primary_xcf_raw_bytes
        );
        assert_eq!(timings_1t.effective_threads, 1);
    }

    #[test]
    fn min_max_f64_signed_is_commutative_and_preserves_negative_zero() {
        assert_eq!(min_f64_signed(-0.0, 0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(min_f64_signed(0.0, -0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(min_f64_signed(0.0, 0.0).to_bits(), 0.0f64.to_bits());
        assert_eq!(min_f64_signed(-0.0, -0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(max_f64_signed(-0.0, 0.0).to_bits(), 0.0f64.to_bits());
        assert_eq!(max_f64_signed(0.0, -0.0).to_bits(), 0.0f64.to_bits());
        assert_eq!(max_f64_signed(-0.0, -0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(max_f64_signed(0.0, 0.0).to_bits(), 0.0f64.to_bits());
        assert_eq!(min_f64_signed(-2.0, 3.0), -2.0);
        assert_eq!(max_f64_signed(-2.0, 3.0), 3.0);
    }
}
