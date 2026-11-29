//! xCAD vectorization pipeline: block expansion with safety budgets, OCS (`extrusion`)
//! transforms, scale-aware adaptive curve tessellation, linetype expansion, `WIPEOUT`/`HATCH`
//! ear-clipping triangulation, paper-space viewport double-precision baking, compact
//! layer/pass batch ordering, and `LIN0 ⊕ TXT0` text routing.

pub mod linetype;
pub mod text_layout;
pub mod triangulate;

use crate::linetype::{
    compute_effective_ltscale, expand_linetype_polyline, is_patterned_linetype, LinetypeTable,
    StyledSegment,
};
use crate::text_layout::{route_mtext, route_single_line_text_aligned, TextFontResources};
use crate::triangulate::{
    clean_polygon_ring, filter_hatch_rings_by_style, triangulate_hatch_loops_styled,
    triangulate_single_ring,
};
use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;
use std::fmt;
use xcad_core::{
    aci_to_rgba, arbitrary_axis_basis, compute_rte_origin, pack_order_and_flags, unpack_draw_order,
    unpack_order_flags, wcs_to_rte, Mat3d, ViewportProjection, XcfCompression, XcfEntityRecord,
    XcfLayerRecord, XcfLayoutEntry, XcfLineRecord, XcfMode, XcfScene, XcfSceneHead, XcfStringPool,
    XcfTextRecord, XcfTriRecord, XcfViewportRecord, LAYER_FLAG_ACI7, LAYER_FLAG_FROZEN,
    LAYER_FLAG_LOCKED, LAYER_FLAG_PLOTTABLE, LAYER_FLAG_VISIBLE, LINE_FLAG_ACI7,
    LINE_FLAG_DOT_POINT, LINE_FLAG_GLYPH_STROKE, LINE_FLAG_WIPEOUT_FRAME, MAX_DRAW_ORDER,
    TRI_FLAG_ACI7, TRI_FLAG_TRANSLUCENT, TRI_FLAG_WIPEOUT_MASK, XCF_PROTOCOL_VERSION,
};
use xcad_dwg_sandbox::{
    CadColor, CadDocument, CadEntity, CadEntityKind, CadHatchDefLine, CadLayer, CadLayout,
    CadLineweight, CadPolylineVertex, CadViewport,
};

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
/// Hard safety budget on total emitted primitives per layout (guards against MINSERT bombs).
pub const MAX_LAYOUT_PRIMITIVES: usize = 4_000_000;
/// Hard safety budget on total expanded block instances per layout.
pub const MAX_EXPANDED_BLOCKS: usize = 100_000;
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

/// Output of vectorizing a single CAD layout into an `XCF v1` `Raw(0)` frame.
#[derive(Clone, Debug)]
pub struct VectorizedLayout {
    pub name: String,
    pub is_paper: bool,
    pub scene: XcfScene,
    pub xcf_raw_bytes: Vec<u8>,
    pub prim_count: u32,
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
    lwt_01mm: u8,
    layer_id: u16,
    layer_frozen: bool,
    layer_visible: bool,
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
    layer_id: u16,
    viewport_id: u8,
    decor_flags: u8,
    raw_order: u64,
    text: String,
    font: String,
    entity_idx: u32,
}

#[derive(Clone, Debug)]
struct RawEntityMeta {
    handle: u64,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    has_bounds: bool,
    geom_hash32: u32,
    layer_id: u16,
    entity_kind: u8,
    viewport_id: u8,
}

impl RawEntityMeta {
    fn include_pt(&mut self, p: [f64; 2]) {
        if !p[0].is_finite() || !p[1].is_finite() {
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

struct LayoutCollector {
    lines: Vec<RawLinePrim>,
    tris: Vec<RawTriPrim>,
    texts: Vec<RawTextPrim>,
    entities: Vec<RawEntityMeta>,
    next_order: u64,
    expanded_blocks: usize,
    max_primitives: usize,
    max_blocks: usize,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    has_extents: bool,
    /// Optional paper-space viewport clip AABB `[min_x, min_y, max_x, max_y]` used to cull
    /// strictly off-viewport primitives before consuming memory/primitive budget.
    active_cull_aabb: Option<[f64; 4]>,
}

impl LayoutCollector {
    fn new(max_primitives: usize, max_blocks: usize) -> Self {
        Self {
            lines: Vec::new(),
            tris: Vec::new(),
            texts: Vec::new(),
            entities: Vec::new(),
            next_order: 1,
            expanded_blocks: 0,
            max_primitives,
            max_blocks,
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.0,
            max_y: 0.0,
            has_extents: false,
            active_cull_aabb: None,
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
        self.lines.len() + self.tris.len() + self.texts.len()
    }

    fn check_prim_budget(&self, extra: usize) -> Result<(), VectorizeError> {
        if self.total_prims().saturating_add(extra) > self.max_primitives {
            return Err(VectorizeError::BudgetExceeded(format!(
                "layout primitive count exceeded safety cap ({})",
                self.max_primitives
            )));
        }
        Ok(())
    }

    fn record_block_instance(&mut self) -> Result<(), VectorizeError> {
        self.expanded_blocks = self.expanded_blocks.saturating_add(1);
        if self.expanded_blocks > self.max_blocks {
            return Err(VectorizeError::BudgetExceeded(format!(
                "block expansion instance count exceeded safety cap ({})",
                self.max_blocks
            )));
        }
        Ok(())
    }

    fn alloc_order(&mut self) -> u64 {
        let cur = self.next_order;
        self.next_order = self.next_order.saturating_add(1);
        cur
    }

    fn include_layout_pt(&mut self, p: [f64; 2]) {
        if !p[0].is_finite() || !p[1].is_finite() {
            return;
        }
        if !self.has_extents {
            self.min_x = p[0];
            self.max_x = p[0];
            self.min_y = p[1];
            self.max_y = p[1];
            self.has_extents = true;
        } else {
            self.min_x = self.min_x.min(p[0]);
            self.max_x = self.max_x.max(p[0]);
            self.min_y = self.min_y.min(p[1]);
            self.max_y = self.max_y.max(p[1]);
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
        });
        idx
    }

    fn prune_empty_entity(&mut self, expected_idx: usize) {
        if self.entities.len() == expected_idx + 1 && !self.entities[expected_idx].has_bounds {
            self.entities.pop();
        }
    }

    fn push_line(&mut self, prim: RawLinePrim) -> Result<(), VectorizeError> {
        if !prim.p0[0].is_finite()
            || !prim.p0[1].is_finite()
            || !prim.p1[0].is_finite()
            || !prim.p1[1].is_finite()
        {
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
            ent.mix_f64(prim.p0[0]);
            ent.mix_f64(prim.p0[1]);
            ent.mix_f64(prim.p1[0]);
            ent.mix_f64(prim.p1[1]);
        }
        self.lines.push(prim);
        Ok(())
    }

    fn push_tri(&mut self, prim: RawTriPrim) -> Result<(), VectorizeError> {
        if !prim.v0[0].is_finite()
            || !prim.v0[1].is_finite()
            || !prim.v1[0].is_finite()
            || !prim.v1[1].is_finite()
            || !prim.v2[0].is_finite()
            || !prim.v2[1].is_finite()
        {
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

    fn push_text(&mut self, prim: RawTextPrim) -> Result<(), VectorizeError> {
        if !prim.anchor[0].is_finite() || !prim.anchor[1].is_finite() {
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
        let cull_corners = [
            [
                prim.anchor[0] - 0.5 * v_vec[0],
                prim.anchor[1] - 0.5 * v_vec[1],
            ],
            [
                prim.anchor[0] + u_vec[0] - 0.5 * v_vec[0],
                prim.anchor[1] + u_vec[1] - 0.5 * v_vec[1],
            ],
            [
                prim.anchor[0] + 1.25 * v_vec[0],
                prim.anchor[1] + 1.25 * v_vec[1],
            ],
            [
                prim.anchor[0] + u_vec[0] + 1.25 * v_vec[0],
                prim.anchor[1] + u_vec[1] + 1.25 * v_vec[1],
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
            for c in corners {
                self.include_layout_pt(c);
            }
        }
        if let Some(ent) = self.entities.get_mut(prim.entity_idx as usize) {
            for c in corners {
                ent.include_pt(c);
            }
            ent.mix_f64(prim.anchor[0]);
            ent.mix_f64(prim.anchor[1]);
            ent.mix_bytes(prim.text.as_bytes());
        }
        self.texts.push(prim);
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
    let fonts = TextFontResources::load_open_assets();
    let mut ltypes = LinetypeTable::with_defaults();
    ltypes.extend_from_doc(&doc.linetypes);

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

    let mut results = Vec::new();
    for (layout_idx, layout) in layouts_to_build.iter().enumerate() {
        let vec_layout = vectorize_single_layout(
            doc,
            layout,
            layout_idx as u16,
            model_entities,
            &ordered_layers,
            &layer_index,
            &ltypes,
            &style_map,
            &fonts,
            max_primitives,
            max_blocks,
        )?;
        results.push(vec_layout);
    }

    if results.is_empty() {
        let empty = CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: Vec::new(),
        };
        results.push(vectorize_single_layout(
            doc,
            &empty,
            0,
            &[],
            &ordered_layers,
            &layer_index,
            &ltypes,
            &style_map,
            &fonts,
            max_primitives,
            max_blocks,
        )?);
    }

    Ok(results)
}

#[allow(clippy::too_many_arguments)]
fn vectorize_single_layout(
    doc: &CadDocument,
    layout: &CadLayout,
    layout_id: u16,
    model_entities: &[CadEntity],
    ordered_layers: &[CadLayer],
    layer_index: &HashMap<String, (u16, CadLayer)>,
    ltypes: &LinetypeTable,
    style_map: &HashMap<String, &xcad_dwg_sandbox::CadTextStyle>,
    fonts: &TextFontResources,
    max_primitives: usize,
    max_blocks: usize,
) -> Result<VectorizedLayout, VectorizeError> {
    let mut collector = LayoutCollector::new(max_primitives, max_blocks);
    let mut active_viewports: Vec<(u8, &CadViewport, ViewportProjection)> = Vec::new();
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
                if vp.clip_polygon.len() >= 3 {
                    for &pt in &vp.clip_polygon {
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

        // 2. Bake visible model-space geometry per active viewport in `f64` (`WCS -> DCS -> Paper`)
        //    with per-viewport `frozen_layers` filtering, AABB frustum culling on multi-viewport /
        //    large scenes, and `viewport_id (1..=255)`.
        let enable_vp_cull = active_viewports.len() > 1 || model_entities.len() > 100;
        for (vp_id, vp, proj) in &active_viewports {
            collector.active_cull_aabb = if enable_vp_cull {
                let (mut vx0, mut vy0, mut vx1, mut vy1) = if vp.clip_polygon.len() >= 3 {
                    let mut min_x = f64::INFINITY;
                    let mut min_y = f64::INFINITY;
                    let mut max_x = f64::NEG_INFINITY;
                    let mut max_y = f64::NEG_INFINITY;
                    for &pt in &vp.clip_polygon {
                        if pt[0].is_finite() && pt[1].is_finite() {
                            min_x = min_x.min(pt[0]);
                            min_y = min_y.min(pt[1]);
                            max_x = max_x.max(pt[0]);
                            max_y = max_y.max(pt[1]);
                        }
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
            let vp_frozen: HashSet<String> = vp
                .frozen_layers
                .iter()
                .map(|s| s.trim().to_ascii_uppercase())
                .collect();
            let ctx = EmitContext {
                doc,
                layer_index,
                ltypes,
                style_map,
                fonts,
                is_paper_layout: true,
                viewport_id: *vp_id,
                projection: Some(*proj),
                frozen_layers: &vp_frozen,
            };
            let inherited = InheritedProps {
                layer: "0".to_string(),
                color: CadColor::Aci(7),
                alpha: 255,
                lineweight: CadLineweight::Default,
                linetype: "CONTINUOUS".to_string(),
            };
            for ent in model_entities {
                emit_entity(&ctx, ent, Mat3d::identity(), &inherited, 0, &mut collector)?;
            }
        }
        collector.active_cull_aabb = None;

        // 3. Emit direct paper-space entities (`viewport_id = 0`), including active Paper Space
        //    VIEWPORT border frames (VPC0 clip polygon outline or rectangular frame) on each
        //    viewport's own layer & color so they respect layer visibility/off/frozen state.
        let ctx = EmitContext {
            doc,
            layer_index,
            ltypes,
            style_map,
            fonts,
            is_paper_layout: true,
            viewport_id: 0,
            projection: None,
            frozen_layers: &no_frozen,
        };
        let inherited = InheritedProps {
            layer: "0".to_string(),
            color: CadColor::Aci(7),
            alpha: 255,
            lineweight: CadLineweight::Default,
            linetype: "CONTINUOUS".to_string(),
        };
        for ent in &layout.entities {
            if let CadEntityKind::Viewport(vp) = &ent.kind {
                if vp.id == 1
                    || !vp.active
                    || vp.paper_size[0] <= 1.0e-6
                    || vp.paper_size[1] <= 1.0e-6
                {
                    continue;
                }
            }
            emit_entity(&ctx, ent, Mat3d::identity(), &inherited, 0, &mut collector)?;
        }
    } else {
        // Model space (`layout_kind == 0`, `viewport_id = 0`).
        let ctx = EmitContext {
            doc,
            layer_index,
            ltypes,
            style_map,
            fonts,
            is_paper_layout: false,
            viewport_id: 0,
            projection: None,
            frozen_layers: &no_frozen,
        };
        let inherited = InheritedProps {
            layer: "0".to_string(),
            color: CadColor::Aci(7),
            alpha: 255,
            lineweight: CadLineweight::Default,
            linetype: "CONTINUOUS".to_string(),
        };
        for ent in &layout.entities {
            emit_entity(&ctx, ent, Mat3d::identity(), &inherited, 0, &mut collector)?;
        }
    }

    let extents = if collector.has_extents {
        [
            collector.min_x,
            collector.min_y,
            collector.max_x,
            collector.max_y,
        ]
    } else {
        [0.0, 0.0, 0.0, 0.0]
    };
    let origin = compute_rte_origin(extents);

    // Order-preserving draw_order rank compression when > MAX_DRAW_ORDER.
    let mut all_orders =
        Vec::with_capacity(collector.lines.len() + collector.tris.len() + collector.texts.len());
    all_orders.extend(collector.lines.iter().map(|p| p.raw_order));
    all_orders.extend(collector.tris.iter().map(|p| p.raw_order));
    all_orders.extend(collector.texts.iter().map(|p| p.raw_order));
    let compressed = compress_draw_orders(&all_orders);
    let n_lines = collector.lines.len();
    let n_tris = collector.tris.len();

    let mut pool = XcfStringPool::new();
    let (lay_name_off, lay_name_len) = pool
        .push(&layout.name)
        .map_err(|e| VectorizeError::Encode(e.to_string()))?;

    let mut layer_prim_counts = vec![0u32; ordered_layers.len()];

    let mut xcf_lines = Vec::with_capacity(n_lines);
    for (i, l) in collector.lines.into_iter().enumerate() {
        if let Some(c) = layer_prim_counts.get_mut(l.layer_id as usize) {
            *c = c.saturating_add(1);
        }
        xcf_lines.push(XcfLineRecord {
            p0: wcs_to_rte(l.p0, origin),
            p1: wcs_to_rte(l.p1, origin),
            rgba: l.rgba,
            layer_id: l.layer_id,
            viewport_id: l.viewport_id,
            lwt_01mm: l.lwt_01mm,
            order_and_flags: pack_order_and_flags(compressed[i], l.flags),
            entity_idx: l.entity_idx,
        });
    }
    // Compact XCF1 batch ordering: group LIN0 stably by `layer_id`.
    xcf_lines.sort_by_key(|l| l.layer_id);

    let mut xcf_tris = Vec::with_capacity(n_tris);
    for (i, t) in collector.tris.into_iter().enumerate() {
        if let Some(c) = layer_prim_counts.get_mut(t.layer_id as usize) {
            *c = c.saturating_add(1);
        }
        xcf_tris.push(XcfTriRecord {
            v0: wcs_to_rte(t.v0, origin),
            v1: wcs_to_rte(t.v1, origin),
            v2: wcs_to_rte(t.v2, origin),
            rgba: t.rgba,
            layer_id: t.layer_id,
            viewport_id: t.viewport_id,
            reserved: 0,
            order_and_flags: pack_order_and_flags(compressed[n_lines + i], t.flags),
            entity_idx: t.entity_idx,
        });
    }
    // Compact XCF1 Pass 1 / Pass 2 ordering: opaque triangles (grouped stably by `layer_id`)
    // strictly precede translucent triangles (sorted stably by `draw_order` ascending).
    xcf_tris.sort_by_key(|t| {
        let flags = unpack_order_flags(t.order_and_flags);
        let is_translucent = (flags & TRI_FLAG_TRANSLUCENT) != 0;
        if is_translucent {
            (1u8, 0u16, unpack_draw_order(t.order_and_flags))
        } else {
            (0u8, t.layer_id, 0u32)
        }
    });

    let mut xcf_texts = Vec::with_capacity(collector.texts.len());
    for (i, txt) in collector.texts.into_iter().enumerate() {
        if let Some(c) = layer_prim_counts.get_mut(txt.layer_id as usize) {
            *c = c.saturating_add(1);
        }
        let (text_off, text_len) = pool
            .push(&txt.text)
            .map_err(|e| VectorizeError::Encode(e.to_string()))?;
        let (font_off, font_len) = pool
            .push(&txt.font)
            .map_err(|e| VectorizeError::Encode(e.to_string()))?;
        let text_flags = if txt.is_aci7 { LINE_FLAG_ACI7 } else { 0 };
        xcf_texts.push(XcfTextRecord {
            anchor_rte: wcs_to_rte(txt.anchor, origin),
            basis_u: [txt.basis_u[0] as f32, txt.basis_u[1] as f32],
            basis_v: [txt.basis_v[0] as f32, txt.basis_v[1] as f32],
            rgba: txt.rgba,
            layer_id: txt.layer_id,
            viewport_id: txt.viewport_id,
            decor_flags: txt.decor_flags,
            order_and_flags: pack_order_and_flags(compressed[n_lines + n_tris + i], text_flags),
            text_off,
            text_len,
            font_off,
            font_len,
            entity_idx: txt.entity_idx,
        });
    }

    let mut xcf_layers = Vec::with_capacity(ordered_layers.len());
    for (idx, lyr) in ordered_layers.iter().enumerate() {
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

    let mut xcf_viewports = Vec::with_capacity(active_viewports.len());
    let mut xcf_clip_verts: Vec<[f32; 2]> = Vec::new();
    for (vp_id, vp, proj) in &active_viewports {
        let clip_start = xcf_clip_verts.len() as u32;
        let clip_count = if vp.clip_polygon.len() >= 3 {
            for &pt in &vp.clip_polygon {
                xcf_clip_verts.push(wcs_to_rte(pt, origin));
            }
            vp.clip_polygon.len() as u32
        } else {
            0
        };
        xcf_viewports.push(XcfViewportRecord {
            model_target_f64: vp.model_target,
            view_dir_f64: vp.view_dir,
            view_center_dcs: vp.view_center_dcs,
            view_twist_rad: vp.view_twist_rad,
            scale_f64: proj.scale_f64,
            paper_center_rte: wcs_to_rte(vp.paper_center, origin),
            paper_size: [vp.paper_size[0] as f32, vp.paper_size[1] as f32],
            clip_vert_start: clip_start,
            clip_vert_count: clip_count,
            viewport_id: *vp_id,
            flags: if clip_count >= 3 { 1 } else { 0 },
            reserved: [0; 6],
        });
    }

    let xcf_entities: Vec<XcfEntityRecord> = collector
        .entities
        .into_iter()
        .map(|e| {
            let bbox_rte = if e.has_bounds {
                let p0 = wcs_to_rte([e.min_x, e.min_y], origin);
                let p1 = wcs_to_rte([e.max_x, e.max_y], origin);
                [p0[0], p0[1], p1[0], p1[1]]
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

    let prim_count =
        u32::try_from(xcf_lines.len() + xcf_tris.len() + xcf_texts.len()).unwrap_or(u32::MAX);

    let scene = XcfScene {
        head: XcfSceneHead {
            wcs_extents: extents,
            origin_f64: origin,
            ltscale: doc.header.ltscale as f32,
            ins_units: doc.header.ins_units,
            measurement: doc.header.measurement,
            layout_kind: u8::from(layout.is_paper),
            psltscale: u8::from(doc.header.psltscale),
            bg_hint: 0,
            reserved: [0; 6],
        },
        strings: pool.into_bytes(),
        layouts: vec![XcfLayoutEntry {
            extents_f64: extents,
            name_off: lay_name_off,
            name_len: lay_name_len,
            prim_count,
            layout_id,
            is_paper: u8::from(layout.is_paper),
            flags: 0,
        }],
        layers: xcf_layers,
        viewports: xcf_viewports,
        clip_verts: xcf_clip_verts,
        lines: xcf_lines,
        tris: xcf_tris,
        texts: xcf_texts,
        entities: xcf_entities,
    };

    let xcf_raw_bytes = scene
        .encode(XcfMode::Compact, XcfCompression::Raw)
        .map_err(|e| {
            VectorizeError::Encode(format!(
                "failed encoding XCF v1 layout '{}': {e}",
                layout.name
            ))
        })?;

    Ok(VectorizedLayout {
        name: layout.name.clone(),
        is_paper: layout.is_paper,
        scene,
        xcf_raw_bytes,
        prim_count,
    })
}

struct EmitContext<'a> {
    doc: &'a CadDocument,
    layer_index: &'a HashMap<String, (u16, CadLayer)>,
    ltypes: &'a LinetypeTable,
    style_map: &'a HashMap<String, &'a xcad_dwg_sandbox::CadTextStyle>,
    fonts: &'a TextFontResources,
    is_paper_layout: bool,
    viewport_id: u8,
    projection: Option<ViewportProjection>,
    frozen_layers: &'a HashSet<String>,
}

impl<'a> EmitContext<'a> {
    fn project_pt(&self, p2: [f64; 2], z: f64) -> [f64; 2] {
        if let Some(proj) = self.projection {
            proj.wcs_to_layout([p2[0], p2[1], z])
        } else {
            p2
        }
    }

    fn resolve_layer_and_style(
        &self,
        ent: &CadEntity,
        inherited: &InheritedProps,
    ) -> Option<(ResolvedStyle, String)> {
        let eff_layer_name = if ent.common.layer.eq_ignore_ascii_case("0")
            && !inherited.layer.eq_ignore_ascii_case("0")
        {
            inherited.layer.as_str()
        } else {
            ent.common.layer.as_str()
        };
        let layer_key = eff_layer_name.trim().to_ascii_uppercase();

        if self.frozen_layers.contains(&layer_key) {
            return None;
        }

        let (layer_id, layer_rec) = self
            .layer_index
            .get(&layer_key)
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
        let (rgba, is_aci7) = match resolved_color {
            CadColor::Aci(a) => (aci_to_rgba(a, alpha), a == 7),
            CadColor::TrueColor([r, g, b]) => ([r, g, b, alpha], false),
            _ => ([255, 255, 255, alpha], true),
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

        let lt_upper = ent.common.linetype.trim().to_ascii_uppercase();
        let resolved_lt = if lt_upper.is_empty() || lt_upper == "BYLAYER" {
            layer_rec.linetype.clone()
        } else if lt_upper == "BYBLOCK" {
            inherited.linetype.clone()
        } else {
            ent.common.linetype.clone()
        };

        Some((
            ResolvedStyle {
                rgba,
                is_aci7,
                lwt_01mm,
                layer_id,
                layer_frozen: layer_rec.frozen,
                layer_visible: layer_rec.visible,
            },
            resolved_lt,
        ))
    }
}

fn emit_entity(
    ctx: &EmitContext<'_>,
    ent: &CadEntity,
    xform: Mat3d,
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
    let total_scale = mat3_max_scale(xform) * vp_scale;
    let eff_ltscale = compute_effective_ltscale(
        ctx.doc.header.ltscale,
        ent.common.ltscale,
        in_paper_viewport,
        ctx.doc.header.psltscale,
        vp_scale,
    );
    let lt_def = ctx.ltypes.get(&resolved_lt_name);
    let extrusion = ent.common.extrusion;
    let start_ent_len = out.entities.len();

    // WCS 3D point -> block 2D affine -> viewport 3D projection.
    let to_out_wcs = |pt_wcs: [f64; 3]| -> [f64; 2] {
        let w = xform.transform_point2([pt_wcs[0], pt_wcs[1]]);
        ctx.project_pt(w, pt_wcs[2])
    };
    // OCS 2D+elev point -> AAA OCS->WCS -> block 2D affine -> viewport 3D projection.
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
                linetype: resolved_lt_name,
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
                let (sin_r, cos_r) = rotation_rad.sin_cos();

                // Build OCS-to-WCS 2D linear matrix for mirrored/rotated extrusion (e.g. [0, 0, -1]).
                let (ax, ay, az) = arbitrary_axis_basis(extrusion);
                let ocs_m = Mat3d::from_rows([
                    [ax[0], ay[0], ins_pt[2] * az[0]],
                    [ax[1], ay[1], ins_pt[2] * az[1]],
                    [0.0, 0.0, 1.0],
                ]);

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
                        for child in &block.entities {
                            emit_entity(ctx, child, child_xform, &next_inherited, depth + 1, out)?;
                        }
                    }
                }
            }
            // Owned ATTRIB entities are positioned in the INSERT's enclosing space (`xform`),
            // not the block definition's local space (`child_xform`), while inheriting ByBlock/layer-0 props.
            for attr in attribs {
                emit_entity(ctx, attr, xform, &next_inherited, depth + 1, out)?;
            }
        }
        CadEntityKind::Line { start, end } => {
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 1, ctx.viewport_id);
            let order = out.alloc_order();
            let p0 = to_out_wcs(*start);
            let p1 = to_out_wcs(*end);
            emit_styled_polyline(
                &[p0, p1],
                lt_def,
                eff_ltscale,
                false,
                style,
                ctx.viewport_id,
                order,
                entity_idx,
                out,
            )?;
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
            if const_width.is_finite() && *const_width > 1.0e-6 {
                let hw = *const_width * 0.5;
                let mut tri_flags = if style.is_aci7 { TRI_FLAG_ACI7 } else { 0 };
                if style.rgba[3] < 255 {
                    tri_flags |= TRI_FLAG_TRANSLUCENT;
                }
                let ocs_ltscale = eff_ltscale / total_scale.max(1.0e-9);
                let map_ocs = |p: [f64; 2]| to_out_ocs(p, *elevation);
                if !is_patterned_linetype(lt_def, ocs_ltscale) {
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
                    let ocs_pts =
                        tessellate_lwpolyline(vertices, *closed, total_scale, in_paper_viewport);
                    let segs = expand_linetype_polyline(&ocs_pts, lt_def, ocs_ltscale, true);
                    emit_wide_styled_segments(
                        &segs,
                        hw,
                        &map_ocs,
                        style,
                        ctx.viewport_id,
                        order,
                        tri_flags,
                        entity_idx,
                        out,
                    )?;
                } else {
                    for i in 0..edge_count {
                        let edge_pts = tessellate_lwpolyline_edge(
                            vertices[i],
                            vertices[(i + 1) % vertices.len()],
                            total_scale,
                            in_paper_viewport,
                        );
                        let is_curved_edge = edge_pts.len() > 2;
                        let segs = expand_linetype_polyline(
                            &edge_pts,
                            lt_def,
                            ocs_ltscale,
                            is_curved_edge,
                        );
                        emit_wide_styled_segments(
                            &segs,
                            hw,
                            &map_ocs,
                            style,
                            ctx.viewport_id,
                            order,
                            tri_flags,
                            entity_idx,
                            out,
                        )?;
                    }
                }
            } else if *plinegen {
                let mut full_pts = Vec::with_capacity(vertices.len());
                for i in 0..edge_count {
                    let edge_pts = tessellate_lwpolyline_edge(
                        vertices[i],
                        vertices[(i + 1) % vertices.len()],
                        total_scale,
                        in_paper_viewport,
                    );
                    let start_idx = usize::from(i > 0);
                    for p in edge_pts.into_iter().skip(start_idx) {
                        full_pts.push(to_out_ocs(p, *elevation));
                    }
                }
                emit_styled_polyline(
                    &full_pts,
                    lt_def,
                    eff_ltscale,
                    true,
                    style,
                    ctx.viewport_id,
                    order,
                    entity_idx,
                    out,
                )?;
            } else {
                // `PLINEGEN == 0`: expand linetype per CAD edge (continuously across all chords of
                // each bulged arc so linetypes never restart on every tessellated chord!).
                for i in 0..edge_count {
                    let edge_pts: Vec<[f64; 2]> = tessellate_lwpolyline_edge(
                        vertices[i],
                        vertices[(i + 1) % vertices.len()],
                        total_scale,
                        in_paper_viewport,
                    )
                    .into_iter()
                    .map(|p| to_out_ocs(p, *elevation))
                    .collect();
                    let is_curved_edge = edge_pts.len() > 2;
                    emit_styled_polyline(
                        &edge_pts,
                        lt_def,
                        eff_ltscale,
                        is_curved_edge,
                        style,
                        ctx.viewport_id,
                        order,
                        entity_idx,
                        out,
                    )?;
                }
            }
        }
        CadEntityKind::Circle { center, radius } => {
            if *radius <= 1.0e-9 {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 3, ctx.viewport_id);
            let order = out.alloc_order();
            let tol = effective_chord_tol(*radius, total_scale, in_paper_viewport);
            let pts = tessellate_arc(
                [center[0], center[1]],
                *radius,
                0.0,
                TAU,
                tol,
                in_paper_viewport,
            );
            let projected: Vec<[f64; 2]> =
                pts.into_iter().map(|p| to_out_ocs(p, center[2])).collect();
            emit_styled_polyline(
                &projected,
                lt_def,
                eff_ltscale,
                true,
                style,
                ctx.viewport_id,
                order,
                entity_idx,
                out,
            )?;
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
            let tol = effective_chord_tol(*radius, total_scale, in_paper_viewport);
            let pts = tessellate_arc(
                [center[0], center[1]],
                *radius,
                *start_angle_rad,
                sweep,
                tol,
                in_paper_viewport,
            );
            let projected: Vec<[f64; 2]> =
                pts.into_iter().map(|p| to_out_ocs(p, center[2])).collect();
            emit_styled_polyline(
                &projected,
                lt_def,
                eff_ltscale,
                true,
                style,
                ctx.viewport_id,
                order,
                entity_idx,
                out,
            )?;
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
            let tol = effective_chord_tol(a.max(1e-6), total_scale, in_paper_viewport);
            let pts = tessellate_ellipse(
                [center[0], center[1]],
                [major_axis[0], major_axis[1]],
                *axis_ratio,
                *start_param,
                *end_param,
                tol,
                in_paper_viewport,
            );
            let projected: Vec<[f64; 2]> = pts
                .into_iter()
                .map(|p| to_out_wcs([p[0], p[1], center[2]]))
                .collect();
            emit_styled_polyline(
                &projected,
                lt_def,
                eff_ltscale,
                true,
                style,
                ctx.viewport_id,
                order,
                entity_idx,
                out,
            )?;
        }
        CadEntityKind::Spline {
            degree,
            closed,
            knots,
            control_points,
            fit_points,
        } => {
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 6, ctx.viewport_id);
            let order = out.alloc_order();
            let pts = tessellate_spline(*degree, *closed, knots, control_points, fit_points);
            let projected: Vec<[f64; 2]> = pts
                .into_iter()
                .map(|p| to_out_wcs([p[0], p[1], 0.0]))
                .collect();
            emit_styled_polyline(
                &projected,
                lt_def,
                eff_ltscale,
                true,
                style,
                ctx.viewport_id,
                order,
                entity_idx,
                out,
            )?;
        }
        CadEntityKind::Solid { elevation, corners } => {
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 7, ctx.viewport_id);
            let order = out.alloc_order();
            let ring = [
                to_out_ocs(corners[0], *elevation),
                to_out_ocs(corners[1], *elevation),
                to_out_ocs(corners[3], *elevation),
                to_out_ocs(corners[2], *elevation),
            ];
            let tris = triangulate_single_ring(&ring);
            let mut flags = if style.is_aci7 { TRI_FLAG_ACI7 } else { 0 };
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
        }
        CadEntityKind::Hatch {
            is_solid,
            hatch_style,
            elevation,
            loops,
            def_lines,
            ..
        } => {
            if loops.is_empty() {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 8, ctx.viewport_id);
            let order = out.alloc_order();
            let mut ocs_loops: Vec<Vec<[f64; 2]>> = Vec::with_capacity(loops.len());
            for lp in loops {
                let tess =
                    tessellate_lwpolyline(&lp.vertices, true, total_scale, in_paper_viewport);
                if tess.len() >= 3 {
                    ocs_loops.push(tess);
                }
            }
            if *is_solid {
                let poly_loops: Vec<Vec<[f64; 2]>> = ocs_loops
                    .into_iter()
                    .map(|lp| lp.into_iter().map(|p| to_out_ocs(p, *elevation)).collect())
                    .collect();
                let tris = triangulate_hatch_loops_styled(&poly_loops, *hatch_style);
                let mut flags = if style.is_aci7 { TRI_FLAG_ACI7 } else { 0 };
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
            } else if !ocs_loops.is_empty() {
                // Record transformed boundary bounds into ENT0 & HEAD.wcs_extents (respecting
                // viewport culling) without stroking the boundary loops.
                let map_ocs = |p: [f64; 2]| to_out_ocs(p, *elevation);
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
                let hatch_visible = b_min_x.is_finite()
                    && !out.culled_by_viewport(b_min_x, b_min_y, b_max_x, b_max_y);
                if hatch_visible {
                    if ctx.viewport_id == 0 {
                        out.include_layout_pt([b_min_x, b_min_y]);
                        out.include_layout_pt([b_max_x, b_max_y]);
                    }
                    if let Some(meta) = out.entities.get_mut(entity_idx as usize) {
                        meta.include_pt([b_min_x, b_min_y]);
                        meta.include_pt([b_max_x, b_max_y]);
                    }
                    if !def_lines.is_empty() {
                        // CAD HATCH entities never stroke their boundary loops; clip embedded
                        // pattern definition lines/dots against the OCS rings via even-odd sweep.
                        emit_hatch_pattern_lines(
                            &ocs_loops,
                            *hatch_style,
                            def_lines,
                            &map_ocs,
                            style,
                            ctx.viewport_id,
                            order,
                            entity_idx,
                            out,
                        )?;
                    }
                }
            }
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
                    flags: LINE_FLAG_WIPEOUT_FRAME | if style.is_aci7 { LINE_FLAG_ACI7 } else { 0 },
                    entity_idx,
                })?;
            }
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
            style: _style_name,
            raw_text,
        } => {
            if raw_text.is_empty() {
                return Ok(());
            }
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 10, ctx.viewport_id);
            let order = out.alloc_order();
            // Per DXF/DWG spec, TEXT group 41 (`width_factor`) and 51 (`oblique_rad`) are final
            // entity-level overrides (never multiplied by or added to `STYLE` defaults).
            let routed = route_single_line_text_aligned(
                ctx.fonts,
                raw_text,
                [ins_pt[0], ins_pt[1]],
                *align_pt,
                *height,
                *rotation_rad,
                *width_factor,
                *oblique_rad,
                *horiz_align,
                *vert_align,
            );
            emit_routed_text(
                ctx,
                &routed,
                ins_pt[2],
                Some(extrusion),
                xform,
                style,
                order,
                entity_idx,
                out,
            )?;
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
            let order = out.alloc_order();
            let ts = ctx.style_map.get(&style_name.to_ascii_uppercase());
            let rot = x_axis_dir[1].atan2(x_axis_dir[0]);
            let routed = route_mtext(
                ctx.fonts,
                raw_text,
                [ins_pt[0], ins_pt[1]],
                *height,
                *rect_width,
                rot,
                ts.map(|s| s.width_factor).unwrap_or(1.0),
                ts.map(|s| s.oblique_rad).unwrap_or(0.0),
                *attachment,
            );
            emit_routed_text(
                ctx, &routed, ins_pt[2], None, xform, style, order, entity_idx, out,
            )?;
        }
        CadEntityKind::Point { pos } => {
            let entity_idx =
                out.begin_entity(ent.common.handle, style.layer_id, 12, ctx.viewport_id);
            let order = out.alloc_order();
            let p = to_out_wcs(*pos);
            out.push_line(RawLinePrim {
                p0: p,
                p1: p,
                rgba: style.rgba,
                layer_id: style.layer_id,
                viewport_id: ctx.viewport_id,
                lwt_01mm: style.lwt_01mm,
                raw_order: order,
                flags: LINE_FLAG_DOT_POINT | if style.is_aci7 { LINE_FLAG_ACI7 } else { 0 },
                entity_idx,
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
            let mut border_pts: Vec<[f64; 2]> = if vp.clip_polygon.len() >= 3 {
                let mut pts = Vec::with_capacity(vp.clip_polygon.len() + 1);
                for &pt in &vp.clip_polygon {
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
                    &border_pts,
                    lt_def,
                    eff_ltscale,
                    true,
                    style,
                    ctx.viewport_id,
                    order,
                    entity_idx,
                    out,
                )?;
                border_pts.clear();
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

const MAX_HATCH_PATTERN_PRIMS: usize = 16_384;
const MAX_HATCH_SCAN_ROWS: i64 = 16_384;
const MAX_HATCH_VISIBLE_SPANS: usize = 65_536;
const MAX_HATCH_CYCLES_PER_SPAN: usize = 32_768;

/// Clips embedded non-solid `HATCH` pattern definition lines/dots against cleaned OCS boundary
/// loops using an active-edge even-odd sweep and two-pass visible primitive budgeting, honoring
/// `hatch_style` (`75`), Paper Space viewport culling, and ULP-safe row-local dash stepping.
#[allow(clippy::too_many_arguments)]
fn emit_hatch_pattern_lines<F>(
    raw_ocs_loops: &[Vec<[f64; 2]>],
    hatch_style: u8,
    def_lines: &[CadHatchDefLine],
    to_out: &F,
    style: ResolvedStyle,
    viewport_id: u8,
    order: u64,
    entity_idx: u32,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError>
where
    F: Fn([f64; 2]) -> [f64; 2],
{
    let cleaned: Vec<Vec<[f64; 2]>> = raw_ocs_loops
        .iter()
        .filter_map(|r| clean_polygon_ring(r))
        .collect();
    let rings = filter_hatch_rings_by_style(cleaned, hatch_style);
    if rings.is_empty() || def_lines.is_empty() {
        return Ok(());
    }

    struct PreparedDefLine<'a> {
        dl: &'a CadHatchDefLine,
        dir: [f64; 2],
        normal: [f64; 2],
        perp_step: f64,
        k_min: i64,
        k_max: i64,
        period: f64,
        active_in_period: usize,
    }

    struct SweepEdge {
        a: [f64; 2],
        b: [f64; 2],
        k_lo: i64,
        k_hi: i64,
    }

    struct VisibleSpan {
        dl_idx: usize,
        row_ox: f64,
        row_oy: f64,
        t0: f64,
        t1: f64,
        est_prims: f64,
    }

    let mut prepared: Vec<PreparedDefLine<'_>> = Vec::with_capacity(def_lines.len());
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
        // Skip all-negative-gap deflines (no pen-down dashes or dots can ever be emitted).
        if !dl.dashes.is_empty() && active_in_period == 0 {
            continue;
        }

        let (sin_a, cos_a) = dl.angle_rad.sin_cos();
        let dir = [cos_a, sin_a];
        let normal = [-sin_a, cos_a];
        let perp_step = dl.offset[0] * normal[0] + dl.offset[1] * normal[1];
        if !perp_step.is_finite() || perp_step.abs() <= 1.0e-9 {
            continue;
        }

        // Project actual ring vertices (not an axis-aligned AABB) onto `normal` so narrow
        // diagonal strips never inflate their row count or skip their only intersecting row.
        let mut k_f_min = f64::INFINITY;
        let mut k_f_max = f64::NEG_INFINITY;
        for ring in &rings {
            for &v in ring {
                let kf = ((v[0] - dl.base_pt[0]) * normal[0] + (v[1] - dl.base_pt[1]) * normal[1])
                    / perp_step;
                if kf.is_finite() {
                    k_f_min = k_f_min.min(kf);
                    k_f_max = k_f_max.max(kf);
                }
            }
        }
        let k_span = k_f_max - k_f_min;
        if !k_f_min.is_finite()
            || !k_f_max.is_finite()
            || !k_span.is_finite()
            || !(0.0..=1.0e9).contains(&k_span)
            || k_f_min.abs() > 1.0e14
            || k_f_max.abs() > 1.0e14
        {
            continue;
        }
        let k_min = k_f_min.floor() as i64;
        let k_max = k_f_max.ceil() as i64;
        if k_max < k_min {
            continue;
        }

        prepared.push(PreparedDefLine {
            dl,
            dir,
            normal,
            perp_step,
            k_min,
            k_max,
            period,
            active_in_period,
        });
    }

    if prepared.is_empty() {
        return Ok(());
    }

    // Pass 1: Active-edge sweep per defline to collect strictly viewport-visible clipped spans.
    let mut visible_spans: Vec<VisibleSpan> = Vec::new();
    let mut total_visible_prims = 0.0f64;
    let mut hits: Vec<f64> = Vec::with_capacity(64);
    let mut sweep_edges: Vec<SweepEdge> = Vec::new();
    let mut active_edges: Vec<SweepEdge> = Vec::new();

    for (dl_idx, item) in prepared.iter().enumerate() {
        if visible_spans.len() >= MAX_HATCH_VISIBLE_SPANS {
            break;
        }
        let num_rows = (item.k_max - item.k_min + 1).max(1);
        let scan_stride = if num_rows > MAX_HATCH_SCAN_ROWS {
            (num_rows + MAX_HATCH_SCAN_ROWS - 1) / MAX_HATCH_SCAN_ROWS
        } else {
            1
        };

        sweep_edges.clear();
        for ring in &rings {
            let n = ring.len();
            if n < 2 {
                continue;
            }
            let mut prev = ring[n - 1];
            for &curr in ring {
                let ka = ((prev[0] - item.dl.base_pt[0]) * item.normal[0]
                    + (prev[1] - item.dl.base_pt[1]) * item.normal[1])
                    / item.perp_step;
                let kb = ((curr[0] - item.dl.base_pt[0]) * item.normal[0]
                    + (curr[1] - item.dl.base_pt[1]) * item.normal[1])
                    / item.perp_step;
                if ka.is_finite() && kb.is_finite() && (ka - kb).abs() > 1.0e-12 {
                    let k_lo = ka.min(kb).floor() as i64;
                    let k_hi = ka.max(kb).ceil() as i64;
                    if k_hi >= item.k_min && k_lo <= item.k_max {
                        sweep_edges.push(SweepEdge {
                            a: prev,
                            b: curr,
                            k_lo,
                            k_hi,
                        });
                    }
                }
                prev = curr;
            }
        }
        if sweep_edges.is_empty() {
            continue;
        }
        sweep_edges.sort_unstable_by_key(|e| e.k_lo);

        active_edges.clear();
        let mut next_edge = 0usize;
        let mut k = item.k_min;
        while k <= item.k_max && visible_spans.len() < MAX_HATCH_VISIBLE_SPANS {
            while next_edge < sweep_edges.len() && sweep_edges[next_edge].k_lo <= k {
                let e = &sweep_edges[next_edge];
                if e.k_hi >= k {
                    active_edges.push(SweepEdge {
                        a: e.a,
                        b: e.b,
                        k_lo: e.k_lo,
                        k_hi: e.k_hi,
                    });
                }
                next_edge += 1;
            }
            active_edges.retain(|e| e.k_hi >= k);

            if !active_edges.is_empty() {
                let kf = k as f64;
                let row_ox = item.dl.base_pt[0] + kf * item.dl.offset[0];
                let row_oy = item.dl.base_pt[1] + kf * item.dl.offset[1];
                hits.clear();

                for e in &active_edges {
                    let an =
                        (e.a[0] - row_ox) * item.normal[0] + (e.a[1] - row_oy) * item.normal[1];
                    let bn =
                        (e.b[0] - row_ox) * item.normal[0] + (e.b[1] - row_oy) * item.normal[1];
                    if (an > 0.0) != (bn > 0.0) {
                        let denom = an - bn;
                        if denom.abs() > 1.0e-18 {
                            let frac = an / denom;
                            let ix = e.a[0] + frac * (e.b[0] - e.a[0]);
                            let iy = e.a[1] + frac * (e.b[1] - e.a[1]);
                            let t = (ix - row_ox) * item.dir[0] + (iy - row_oy) * item.dir[1];
                            if t.is_finite() {
                                hits.push(t);
                            }
                        }
                    }
                }

                if hits.len() >= 2 {
                    hits.sort_by(f64::total_cmp);
                    for &[t0, t1] in hits.as_chunks::<2>().0 {
                        let span = t1 - t0;
                        if !span.is_finite() || span <= 1.0e-9 {
                            continue;
                        }
                        if out.active_cull_aabb.is_some() {
                            let p0 = to_out([row_ox + t0 * item.dir[0], row_oy + t0 * item.dir[1]]);
                            let p1 = to_out([row_ox + t1 * item.dir[0], row_oy + t1 * item.dir[1]]);
                            if out.culled_by_viewport(
                                p0[0].min(p1[0]),
                                p0[1].min(p1[1]),
                                p0[0].max(p1[0]),
                                p0[1].max(p1[1]),
                            ) {
                                continue;
                            }
                        }
                        let est = if item.dl.dashes.is_empty() || item.period <= 1.0e-9 {
                            1.0
                        } else {
                            (span / item.period).ceil().max(1.0) * (item.active_in_period as f64)
                        };
                        total_visible_prims += est;
                        visible_spans.push(VisibleSpan {
                            dl_idx,
                            row_ox,
                            row_oy,
                            t0,
                            t1,
                            est_prims: est,
                        });
                        if visible_spans.len() >= MAX_HATCH_VISIBLE_SPANS {
                            break;
                        }
                    }
                }
            }

            k = k.saturating_add(scan_stride);
        }
    }

    if visible_spans.is_empty() {
        return Ok(());
    }

    // Pass 2: Uniform thinning computed strictly from actual visible primitive counts so
    // disjoint multi-ring hatches and Paper Space viewports fill evenly without starving.
    let global_factor = if total_visible_prims > MAX_HATCH_PATTERN_PRIMS as f64 {
        (total_visible_prims / MAX_HATCH_PATTERN_PRIMS as f64).ceil()
    } else {
        1.0
    };
    let avg_prims_per_span = total_visible_prims / (visible_spans.len() as f64);
    let (span_stride, dash_stride) = if global_factor <= 1.0 {
        (1usize, 1usize)
    } else if avg_prims_per_span <= 2.0 {
        ((global_factor as usize).max(1), 1usize)
    } else {
        let s = (global_factor.sqrt().ceil() as usize).clamp(1, (visible_spans.len() / 4).max(1));
        let d = ((global_factor / (s as f64)).ceil() as usize).max(1);
        (s, d)
    };

    let base_flags = if style.is_aci7 { LINE_FLAG_ACI7 } else { 0 };
    let mut emitted = 0usize;

    for (span_idx, sp) in visible_spans.iter().enumerate() {
        if span_idx % span_stride != 0 {
            continue;
        }
        if emitted >= MAX_HATCH_PATTERN_PRIMS {
            break;
        }
        let item = &prepared[sp.dl_idx];
        let span = sp.t1 - sp.t0;
        if item.dl.dashes.is_empty() || item.period <= 1.0e-9 {
            let p0 = to_out([
                sp.row_ox + sp.t0 * item.dir[0],
                sp.row_oy + sp.t0 * item.dir[1],
            ]);
            let p1 = to_out([
                sp.row_ox + sp.t1 * item.dir[0],
                sp.row_oy + sp.t1 * item.dir[1],
            ]);
            out.push_line(RawLinePrim {
                p0,
                p1,
                rgba: style.rgba,
                layer_id: style.layer_id,
                viewport_id,
                lwt_01mm: style.lwt_01mm,
                raw_order: order,
                flags: base_flags,
                entity_idx,
            })?;
            emitted += 1;
            continue;
        }

        // Row-local `rel` stepping prevents IEEE-754 f64 ULP stalls when `t0` is far from `base_pt`.
        let local_dash_stride = if sp.est_prims > (MAX_HATCH_PATTERN_PRIMS as f64) {
            dash_stride.max((sp.est_prims / (MAX_HATCH_PATTERN_PRIMS as f64)).ceil() as usize)
        } else {
            dash_stride
        };
        let cycle_step = item.period * (local_dash_stride as f64);
        if !cycle_step.is_finite() || cycle_step <= 1.0e-12 {
            continue;
        }
        let phase = if (sp.t0 / cycle_step).abs() <= 1.0e12 {
            sp.t0.rem_euclid(cycle_step)
        } else {
            0.0
        };
        let mut rel = -phase;
        let mut cycle_guard = 0usize;
        while rel <= span + 1.0e-9
            && emitted < MAX_HATCH_PATTERN_PRIMS
            && cycle_guard < MAX_HATCH_CYCLES_PER_SPAN
        {
            let prev_rel = rel;
            cycle_guard += 1;
            for &dash in &item.dl.dashes {
                if !dash.is_finite() || emitted >= MAX_HATCH_PATTERN_PRIMS {
                    continue;
                }
                if dash == 0.0 {
                    if rel >= -1.0e-9 && rel <= span + 1.0e-9 {
                        let t = sp.t0 + rel.clamp(0.0, span);
                        let pt = to_out([sp.row_ox + t * item.dir[0], sp.row_oy + t * item.dir[1]]);
                        out.push_line(RawLinePrim {
                            p0: pt,
                            p1: pt,
                            rgba: style.rgba,
                            layer_id: style.layer_id,
                            viewport_id,
                            lwt_01mm: style.lwt_01mm,
                            raw_order: order,
                            flags: base_flags | LINE_FLAG_DOT_POINT,
                            entity_idx,
                        })?;
                        emitted += 1;
                    }
                } else if dash > 0.0 {
                    let r0 = rel.max(0.0);
                    let r1 = (rel + dash).min(span);
                    if r1 - r0 > 1.0e-9 {
                        let t_a = sp.t0 + r0;
                        let t_b = sp.t0 + r1;
                        let p0 =
                            to_out([sp.row_ox + t_a * item.dir[0], sp.row_oy + t_a * item.dir[1]]);
                        let p1 =
                            to_out([sp.row_ox + t_b * item.dir[0], sp.row_oy + t_b * item.dir[1]]);
                        out.push_line(RawLinePrim {
                            p0,
                            p1,
                            rgba: style.rgba,
                            layer_id: style.layer_id,
                            viewport_id,
                            lwt_01mm: style.lwt_01mm,
                            raw_order: order,
                            flags: base_flags,
                            entity_idx,
                        })?;
                        emitted += 1;
                    }
                    rel += dash;
                } else {
                    rel += -dash;
                }
            }
            if local_dash_stride > 1 {
                rel += item.period * ((local_dash_stride - 1) as f64);
            }
            if !rel.is_finite() || rel <= prev_rel {
                break;
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_styled_polyline(
    pts: &[[f64; 2]],
    lt_def: Option<&xcad_dwg_sandbox::CadLinetype>,
    eff_ltscale: f64,
    plinegen: bool,
    style: ResolvedStyle,
    viewport_id: u8,
    order: u64,
    entity_idx: u32,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError> {
    let segs = expand_linetype_polyline(pts, lt_def, eff_ltscale, plinegen);
    let base_flags = if style.is_aci7 { LINE_FLAG_ACI7 } else { 0 };
    for seg in segs {
        let flags = base_flags | if seg.is_dot { LINE_FLAG_DOT_POINT } else { 0 };
        out.push_line(RawLinePrim {
            p0: seg.p0,
            p1: seg.p1,
            rgba: style.rgba,
            layer_id: style.layer_id,
            viewport_id,
            lwt_01mm: style.lwt_01mm,
            raw_order: order,
            flags,
            entity_idx,
        })?;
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
    style: ResolvedStyle,
    order: u64,
    entity_idx: u32,
    out: &mut LayoutCollector,
) -> Result<(), VectorizeError> {
    let map_pt = |p: [f64; 2]| -> [f64; 2] {
        let wcs = if let Some(ext) = ocs_extrusion {
            ocs_to_wcs([p[0], p[1], z], ext)
        } else {
            [p[0], p[1], z]
        };
        let w = xform.transform_point2([wcs[0], wcs[1]]);
        ctx.project_pt(w, wcs[2])
    };

    for s in &routed.shx_strokes {
        let (rgba, is_aci7) = match s.color_aci_override {
            Some(a) => (aci_to_rgba(a, style.rgba[3]), a == 7),
            None => (style.rgba, style.is_aci7),
        };
        out.push_line(RawLinePrim {
            p0: map_pt(s.p0),
            p1: map_pt(s.p1),
            rgba,
            layer_id: style.layer_id,
            viewport_id: ctx.viewport_id,
            lwt_01mm: style.lwt_01mm,
            raw_order: order,
            flags: LINE_FLAG_GLYPH_STROKE | if is_aci7 { LINE_FLAG_ACI7 } else { 0 },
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
        let (rgba, is_aci7) = match run.color_aci_override {
            Some(a) => (aci_to_rgba(a, style.rgba[3]), a == 7),
            None => (style.rgba, style.is_aci7),
        };
        out.push_text(RawTextPrim {
            anchor: p0,
            basis_u: [pu[0] - p0[0], pu[1] - p0[1]],
            basis_v: [pv[0] - p0[0], pv[1] - p0[1]],
            advance_units: run.advance_units,
            rgba,
            is_aci7,
            layer_id: style.layer_id,
            viewport_id: ctx.viewport_id,
            decor_flags: run.decor_flags,
            raw_order: order,
            text: run.text.clone(),
            font: run.font_name.clone(),
            entity_idx,
        })?;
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

/// Adaptive chord-height ellipse tessellation.
fn tessellate_ellipse(
    center: [f64; 2],
    major: [f64; 2],
    ratio: f64,
    start_param: f64,
    end_param: f64,
    chord_tol: f64,
    in_paper_viewport: bool,
) -> Vec<[f64; 2]> {
    let a = (major[0] * major[0] + major[1] * major[1]).sqrt();
    if a <= 1.0e-9 {
        return Vec::new();
    }
    let b = (a * ratio.abs()).max(1.0e-9);
    let rot = major[1].atan2(major[0]);
    let (sin_r, cos_r) = rot.sin_cos();

    let mut sweep = end_param - start_param;
    if sweep <= 0.0 {
        sweep += TAU;
    }
    let (floor_ratio, max_segs) = if in_paper_viewport {
        (0.004, 64usize)
    } else {
        (5.0e-4, 256usize)
    };
    let tol = chord_tol.max(a * floor_ratio);
    let cos_arg = (1.0 - tol / a.max(b)).clamp(-1.0, 1.0);
    let max_step = (2.0 * cos_arg.acos()).max(TAU / (max_segs as f64));
    let segs = ((sweep / max_step).ceil() as usize).clamp(8, max_segs);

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

/// Evaluates a B-spline (NURBS / rational De Boor) or falls back cleanly to fit/control polyline.
fn tessellate_spline(
    degree: u16,
    closed: bool,
    knots: &[f64],
    ctrl: &[[f64; 4]],
    fit: &[[f64; 3]],
) -> Vec<[f64; 2]> {
    let p = usize::from(degree.clamp(1, 7));
    if ctrl.len() > p && knots.len() > ctrl.len() + p {
        let n = ctrl.len() - 1;
        let t_min = knots[p];
        let t_max = knots[n + 1];
        if t_max > t_min && t_min.is_finite() && t_max.is_finite() {
            let steps = (ctrl.len() * 8).clamp(16, 256);
            let mut out = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let t = if i == steps {
                    t_max
                } else {
                    t_min + (t_max - t_min) * (i as f64) / (steps as f64)
                };
                if let Some(pt) = eval_nurbs_point(p, knots, ctrl, t) {
                    out.push(pt);
                }
            }
            if closed && out.len() >= 2 {
                out.push(out[0]);
            }
            if out.len() >= 2 {
                return out;
            }
        }
    }
    let mut fallback: Vec<[f64; 2]> = if fit.len() >= 2 {
        fit.iter().map(|p| [p[0], p[1]]).collect()
    } else {
        ctrl.iter().map(|p| [p[0], p[1]]).collect()
    };
    if closed && fallback.len() >= 2 {
        fallback.push(fallback[0]);
    }
    fallback
}

fn eval_nurbs_point(p: usize, knots: &[f64], ctrl: &[[f64; 4]], t: f64) -> Option<[f64; 2]> {
    let n = ctrl.len() - 1;
    let mut k = p;
    if t >= knots[n + 1] {
        k = n;
    } else {
        for idx in p..=n {
            if t >= knots[idx] && t < knots[idx + 1] {
                k = idx;
                break;
            }
        }
    }
    let mut d: Vec<[f64; 3]> = (0..=p)
        .map(|j| {
            let c = ctrl[k - p + j];
            let w = if c[3].is_finite() && c[3] > 1.0e-9 {
                c[3]
            } else {
                1.0
            };
            [c[0] * w, c[1] * w, w]
        })
        .collect();

    for r in 1..=p {
        for j in (r..=p).rev() {
            let i = k - p + j;
            let denom = knots[i + p + 1 - r] - knots[i];
            let alpha = if denom.abs() > 1.0e-12 {
                (t - knots[i]) / denom
            } else {
                0.0
            };
            for c in 0..3 {
                d[j][c] = (1.0 - alpha) * d[j - 1][c] + alpha * d[j][c];
            }
        }
    }
    let w = d[p][2];
    if w.abs() <= 1.0e-12 || !w.is_finite() {
        return None;
    }
    Some([d[p][0] / w, d[p][1] / w])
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
}
