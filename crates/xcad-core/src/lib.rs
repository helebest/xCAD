#[cfg(target_endian = "big")]
compile_error!("XCF v1 requires little-endian target");

pub mod aci;
pub mod markup;
pub mod math;
pub mod measure;
pub mod snap;
pub mod stream;
pub mod xcf;

pub use aci::{
    aci7_auto_invert, aci_to_rgb, aci_to_rgba, is_light_background, resolve_entity_rgba, ACI_RGB,
};
pub use markup::{
    apply_grip_drag, centripetal_catmull_rom, hit_test_markup, rdp_simplify, tessellate_markup,
    tessellate_rev_cloud_draft, GripKind, MarkupGrip, MarkupHit, MarkupKind, MarkupTessellation,
    StampPreset,
};
pub use math::{
    arbitrary_axis_basis, compute_rte_origin, rte_to_wcs, solve_similarity_2pt, wcs_to_rte, Mat3d,
    Mat4d, Similarity2d, ViewportProjection, SIMILARITY_DEGENERATE_EPS,
};
pub use measure::{
    convert_area, convert_length, insunits_to_mm, measure_angle_3pt, measure_angle_3pt_true,
    measure_angle_lines, measure_angle_lines_true, measure_arc_3pt, measure_arc_3pt_true,
    measure_arc_analytic, measure_coordinate, measure_length, measure_polygon_area,
    measure_polygon_area_true, measure_polyline, measure_ring_area, resolve_first_pick_space,
    source_mm_for_space, AngleMeasurement, ArcMeasurement, AreaMeasurement, CoordinateMeasurement,
    DisplayUnit, LengthMeasurement, MeasureError, MeasureSpace, PolylineMeasurement,
    SpaceTransform, MAX_MANUAL_POLYGON_VERTICES,
};
pub use stream::{
    compress_raw_frame_to_deflate, decompress_frame_to_raw, IndexRange, IndexedChunk,
    XcfStreamIndex, XcfStreamValidator,
};
pub use xcf::{
    compute_xcf_checksum, decode_header_and_raw_chunks, decode_inline_rasters,
    encode_inline_rasters, encode_progressive_archive, is_chunk_allowed_for_mode, pack_entity_ref,
    pack_order_and_flags, parse_chunks, parse_progressive_archive_directory, read_str,
    unpack_draw_order, unpack_entity_ref, unpack_order_flags, xcf_align8, XcfAnalyticChunks,
    XcfArcRecord, XcfArchiveSubframeInput, XcfCharBox, XcfChunkHeader, XcfChunkRef, XcfClipVertex,
    XcfCompression, XcfEntityRecord, XcfError, XcfHeader, XcfImageRecord, XcfInlineRaster,
    XcfInlineRasterHeader, XcfLayerRecord, XcfLayoutEntry, XcfLayoutMetaRecord, XcfLineRecord,
    XcfMode, XcfRingLoop, XcfRingRecord, XcfRingVertex, XcfScene, XcfSceneHead, XcfSearchRun,
    XcfSnapSegRecord, XcfStandaloneExtras, XcfStringPool, XcfSubframeEntry, XcfTextRecord,
    XcfTileEntry, XcfTriRecord, XcfViewportRecord, ARC_FLAG_FULL_CIRCLE, DRAW_ORDER_MASK,
    ENTITY_REF_NONE, IMG_FLAG_ACI7, IMG_FLAG_CLIP_INVERTED, IMG_FLAG_TRANSPARENT, LAYER_FLAG_ACI7,
    LAYER_FLAG_FROZEN, LAYER_FLAG_LOCKED, LAYER_FLAG_PLOTTABLE, LAYER_FLAG_VISIBLE,
    LAYOUT_FLAG_ACTIVE, LAYOUT_FLAG_UCSICON_OFF, LINE_FLAG_ACI7, LINE_FLAG_ARC_TESSELLATION,
    LINE_FLAG_DOT_POINT, LINE_FLAG_GLYPH_STROKE, LINE_FLAG_HATCH_PATTERN, LINE_FLAG_LINETYPE_DASH,
    LINE_FLAG_LITERAL_COLOR, LINE_FLAG_WIPEOUT_FRAME, MAX_DRAW_ORDER, ORDER_FLAGS_SHIFT,
    ORDER_RESERVED_MASK, RASTER_MIME_BMP, RASTER_MIME_GIF, RASTER_MIME_JPEG, RASTER_MIME_PNG,
    RING_FLAG_HAS_HOLES, RING_FLAG_IS_HATCH, SUBFRAME_KIND_LOD0, SUBFRAME_KIND_SEARCH_INDEX,
    SUBFRAME_KIND_TILE, TAG_ARC0, TAG_BLOB, TAG_CHR0, TAG_ENT0, TAG_HEAD, TAG_IMG0, TAG_LAY0,
    TAG_LAYM, TAG_LIN0, TAG_LYR0, TAG_RAS0, TAG_RNG0, TAG_RNL0, TAG_RNV0, TAG_SEG0, TAG_SRH0,
    TAG_STR0, TAG_SUBF, TAG_TIL0, TAG_TRI0, TAG_TXT0, TAG_VPC0, TAG_VPT0, TEXT_DECOR_BOLD,
    TEXT_DECOR_ITALIC, TEXT_DECOR_OVERLINE, TEXT_DECOR_STRIKETHROUGH, TEXT_DECOR_UNDERLINE,
    TEXT_FLAG_ACI7, TEXT_FLAG_LITERAL_COLOR, TRI_FLAG_ACI7, TRI_FLAG_LITERAL_COLOR,
    TRI_FLAG_TRANSLUCENT, TRI_FLAG_WIPEOUT_MASK, XCF_MAGIC, XCF_MAX_RAW_BYTES,
    XCF_PROTOCOL_VERSION,
};

use wasm_bindgen::prelude::*;

/// Returns the canonical XCF v1 handshake string for native and WASM verification.
#[wasm_bindgen]
#[must_use]
pub fn xcad_core_handshake() -> String {
    "XCF1:v1".to_string()
}

/// Validates an XCF v1 binary frame (header, checksum, chunk alignment, and deflate if present).
#[wasm_bindgen]
#[must_use]
pub fn xcf_validate_frame(bytes: &[u8]) -> bool {
    XcfScene::decode(bytes).is_ok()
}

/// Computes the canonical streaming XXH3-64 checksum for a normalized 32-byte header and raw chunk bytes.
/// Returns two `u32` words `[lo, hi]` to avoid BigInt conversion overhead across JS runtimes.
#[wasm_bindgen]
pub fn xcf_compute_raw_checksum_parts(
    header_32: &[u8],
    raw_chunks: &[u8],
) -> Result<Vec<u32>, JsValue> {
    if header_32.len() != 32 {
        return Err(JsValue::from_str("header must be exactly 32 bytes"));
    }
    let header: XcfHeader = bytemuck::pod_read_unaligned(header_32);
    let digest = compute_xcf_checksum(&header, raw_chunks);
    Ok(vec![digest as u32, (digest >> 32) as u32])
}

/// Validates and decompresses a `Deflate(1)` (or `Raw(0)`) XCF v1 frame into a canonical `Raw(0)` frame.
#[wasm_bindgen]
pub fn xcf_decompress_to_raw(bytes: &[u8]) -> Result<Vec<u8>, JsValue> {
    decompress_frame_to_raw(bytes).map_err(|e| JsValue::from_str(e.as_static_str()))
}

/// Streaming O(1)-memory XCF v1 validator and chunk/range indexer exposed to `xcad-wasm-worker`.
#[wasm_bindgen]
pub struct WasmXcfStreamValidator {
    inner: Option<XcfStreamValidator>,
}

#[wasm_bindgen]
impl WasmXcfStreamValidator {
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Some(XcfStreamValidator::new()),
        }
    }

    /// Feeds a slice (e.g. 64 KiB) of an `XCF Raw(0)` frame into the validator.
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), JsValue> {
        let inner = self
            .inner
            .as_mut()
            .ok_or_else(|| JsValue::from_str("validator already finalized"))?;
        inner
            .push(chunk)
            .map_err(|e| JsValue::from_str(e.as_static_str()))
    }

    /// Finalizes validation and returns a compact flat `u32` chunk directory + range index table.
    pub fn finish(&mut self) -> Result<Vec<u32>, JsValue> {
        let inner = self
            .inner
            .take()
            .ok_or_else(|| JsValue::from_str("validator already finalized"))?;
        inner
            .finish()
            .map(|idx| idx.to_flat_u32())
            .map_err(|e| JsValue::from_str(e.as_static_str()))
    }
}

impl Default for WasmXcfStreamValidator {
    fn default() -> Self {
        Self::new()
    }
}

/// Streaming WASM builder ingesting `LIN0`/`SEG0`/`ARC0`/`RNG0`/`RNL0`/`RNV0` in bounded
/// slices (`256 KiB`) inside the Web Worker and exporting a flat Hilbert R-Tree SnapPack (`XSP1`).
#[wasm_bindgen]
pub struct WasmSnapPackBuilder {
    inner: Option<snap::SnapPackBuilder>,
}

#[wasm_bindgen]
impl WasmSnapPackBuilder {
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Some(snap::SnapPackBuilder::new()),
        }
    }

    pub fn begin_chunk(&mut self, chunk_kind: u8) -> Result<(), JsValue> {
        let inner = self
            .inner
            .as_mut()
            .ok_or_else(|| JsValue::from_str("snap pack builder already finalized"))?;
        inner.begin_chunk(chunk_kind);
        Ok(())
    }

    pub fn push_bytes(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        let inner = self
            .inner
            .as_mut()
            .ok_or_else(|| JsValue::from_str("snap pack builder already finalized"))?;
        inner.push_bytes(bytes);
        Ok(())
    }

    pub fn finish(&mut self) -> Result<Vec<u8>, JsValue> {
        let inner = self
            .inner
            .take()
            .ok_or_else(|| JsValue::from_str("snap pack builder already finalized"))?;
        Ok(inner.finish())
    }
}

impl Default for WasmSnapPackBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// Main-thread synchronous WASM 7-level OSnap & primitive picking scene over mounted `XSP1` packs.
#[wasm_bindgen]
pub struct WasmSnapScene {
    inner: snap::SnapScene,
}

#[wasm_bindgen]
impl WasmSnapScene {
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: snap::SnapScene::new(),
        }
    }

    pub fn set_viewports(&mut self, vpt0_bytes: &[u8], vpc0_bytes: &[u8]) -> Result<(), JsValue> {
        self.inner
            .set_viewports_bytes(vpt0_bytes, vpc0_bytes)
            .map_err(JsValue::from_str)
    }

    pub fn mount_slot(&mut self, slot_id: u16, pack_bytes: &[u8]) -> Result<(), JsValue> {
        self.inner
            .mount_slot(slot_id, pack_bytes)
            .map_err(JsValue::from_str)
    }

    pub fn unmount_slot(&mut self, slot_id: u16) {
        self.inner.unmount_slot(slot_id);
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    #[must_use]
    pub fn slot_count(&self) -> u32 {
        self.inner.slot_count() as u32
    }

    /// Synchronous 7-level OSnap query returning an empty `Float64Array` on miss, or
    /// `[pos_x, pos_y, kind, slot_id, entity_idx, layer_id, viewport_id, dist_rte]` on hit.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn query_snap(
        &self,
        cursor_x: f64,
        cursor_y: f64,
        radius_rte: f64,
        mask: u32,
        has_base: bool,
        base_x: f64,
        base_y: f64,
        layer_visible_bitset: &[u32],
        locked_viewport_id: i32,
    ) -> Vec<f64> {
        let locked = if (0..=255).contains(&locked_viewport_id) {
            Some(locked_viewport_id as u8)
        } else {
            None
        };
        let q = snap::SnapQuery {
            cursor_rte: [cursor_x, cursor_y],
            radius_rte,
            mask,
            base_point_rte: if has_base {
                Some([base_x, base_y])
            } else {
                None
            },
            layer_visible_bitset,
            locked_viewport_id: locked,
        };
        match self.inner.query_snap(&q) {
            Some(hit) => vec![
                hit.pos_rte[0],
                hit.pos_rte[1],
                f64::from(hit.kind as u8),
                f64::from(hit.slot_id),
                f64::from(hit.entity_idx),
                f64::from(hit.layer_id),
                f64::from(hit.viewport_id),
                hit.dist_rte,
            ],
            None => Vec::new(),
        }
    }

    /// Independent primitive picker (`M-03`, `M-04`, `M-06`), unaffected by `F3` / OSnap mask.
    /// Returns empty `Float64Array` on miss, or 15 `f64` values on hit.
    #[must_use]
    pub fn query_pick_primitive(
        &self,
        cursor_x: f64,
        cursor_y: f64,
        radius_rte: f64,
        layer_visible_bitset: &[u32],
        locked_viewport_id: i32,
    ) -> Vec<f64> {
        let locked = if (0..=255).contains(&locked_viewport_id) {
            Some(locked_viewport_id as u8)
        } else {
            None
        };
        match self.inner.query_pick_primitive(
            [cursor_x, cursor_y],
            radius_rte,
            layer_visible_bitset,
            locked,
        ) {
            Some(pick) => {
                let mut out = vec![
                    f64::from(pick.kind as u8),
                    f64::from(pick.slot_id),
                    f64::from(pick.entity_idx),
                    f64::from(pick.layer_id),
                    f64::from(pick.viewport_id),
                    pick.dist_rte,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    f64::from(pick.flags),
                ];
                match pick.kind {
                    snap::SnapPickKind::Segment => {
                        out[6] = pick.p0_rte[0];
                        out[7] = pick.p0_rte[1];
                        out[8] = pick.p1_rte[0];
                        out[9] = pick.p1_rte[1];
                    }
                    snap::SnapPickKind::Arc => {
                        out[6] = pick.center_rel_f64[0];
                        out[7] = pick.center_rel_f64[1];
                        out[8] = pick.radius_f64;
                        out[9] = pick.start_angle_rad;
                        out[10] = pick.sweep_angle_rad;
                    }
                    snap::SnapPickKind::Ring => {
                        out[6] = pick.area_f64;
                        out[7] = pick.perimeter_f64;
                        out[8] = pick.centroid_rte[0];
                        out[9] = pick.centroid_rte[1];
                        out[10] = f64::from(pick.bbox_rte[0]);
                        out[11] = f64::from(pick.bbox_rte[1]);
                        out[12] = f64::from(pick.bbox_rte[2]);
                        out[13] = f64::from(pick.bbox_rte[3]);
                    }
                }
                out
            }
            None => Vec::new(),
        }
    }

    /// Unified lean measurement scene dispatcher (keeps WASM export table minimal):
    /// - `op = 0` (`resolve_measure_space`): `args = [is_paper, p0_x, p0_y, picked_vp, origin_x, origin_y]`
    ///   -> `[space_code, linear_scale, is_tilted_3d, viewport_scale_f64]`
    /// - `op = 1` (`get_space_info`): `args = [space_code, origin_x, origin_y]`
    ///   -> `[linear_scale, is_tilted_3d, viewport_scale_f64]`
    /// - `op = 2` (`unproject_point_rte`): `args = [space_code, origin_x, origin_y, x_rte, y_rte]`
    ///   -> `[x_true, y_true, wcs_x, wcs_y, wcs_z, linear_scale, is_tilted_3d]`
    /// - `op = 3` (`point_in_viewport`): `args = [viewport_id, x_rte, y_rte]` -> `[1.0 | 0.0]`
    /// - `op = 4` (`query_pick_ring`): `args = [cursor_x, cursor_y, radius_rte, locked_viewport_id]`
    ///   -> empty or `[slot_id, entity_idx, layer_id, viewport_id, dist_rte, area_f64, perimeter_f64,
    ///      centroid_x, centroid_y, bbox0..3, flags, loop_count, (vert_count, x0, y0, ...)*]`
    #[must_use]
    pub fn measure_scene_op(&self, op: u8, args: &[f64], layer_visible_bitset: &[u32]) -> Vec<f64> {
        let g = |i: usize| args.get(i).copied().unwrap_or(0.0);
        if op == 3 {
            let ok = self
                .inner
                .point_passes_viewport([g(1), g(2)], (g(0) as i32).clamp(0, 255) as u8);
            return vec![if ok { 1.0 } else { 0.0 }];
        }
        if op == 4 {
            let lv = g(3) as i32;
            let locked = if (0..=255).contains(&lv) {
                Some(lv as u8)
            } else {
                None
            };
            return self.inner.query_pick_ring_flat(
                [g(0), g(1)],
                g(2),
                layer_visible_bitset,
                locked,
            );
        }
        let (space, origin) = match op {
            0 => {
                let pv = g(3) as i32;
                let picked = if (0..=255).contains(&pv) {
                    Some(pv as u8)
                } else {
                    None
                };
                let s = measure::resolve_first_pick_space(
                    g(0) != 0.0,
                    [g(1), g(2)],
                    picked,
                    self.inner.viewports(),
                    self.inner.clip_verts(),
                );
                (s, [g(4), g(5)])
            }
            1 | 2 => (measure::MeasureSpace::from_i32(g(0) as i32), [g(1), g(2)]),
            _ => return Vec::new(),
        };
        let xf = measure::SpaceTransform::from_space(space, origin, self.inner.viewports());
        let tilted = if xf.is_tilted_3d_projection { 1.0 } else { 0.0 };
        let mut out = Vec::new();
        match op {
            0 => out.extend_from_slice(&[
                f64::from(space.to_i32()),
                xf.linear_scale,
                tilted,
                xf.viewport_scale_f64,
            ]),
            1 => out.extend_from_slice(&[xf.linear_scale, tilted, xf.viewport_scale_f64]),
            2 => {
                let p2 = xf.unproject_point_rte([g(3), g(4)]);
                let p3 = xf.unproject_point_wcs3([g(3), g(4)]);
                out.extend_from_slice(&[
                    p2[0],
                    p2[1],
                    p3[0],
                    p3[1],
                    p3[2],
                    xf.linear_scale,
                    tilted,
                ]);
            }
            _ => {}
        }
        out
    }
}

/// Unified lean stateless measurement kernel for WASM (`M-03B`, `M-04`, `M-06`, `M-08`):
/// - `op = 0` (`insunits_to_mm`): `[insunits, measurement, source_override]` -> `[mm]`
/// - `op = 1` (`source_mm_for_space`): `[space_code, insunits, measurement, source_override]` -> `[mm]`
/// - `op = 2` (`polygon_area`): `[x0, y0, ...]` -> `[area, perimeter, is_self_ix, status]`
/// - `op = 3` (`angle_lines`): `[a0x, a0y, a1x, a1y, b0x, b0y, b1x, b1y, has_cur, cx, cy]` -> `[9 f64]`
/// - `op = 4` (`angle_3pt`): `[vx, vy, ax, ay, bx, by]` -> `[9 f64]`
/// - `op = 5` (`arc_3pt`): `[x1, y1, xm, ym, x2, y2]` -> `[]` or `[9 f64]`
#[wasm_bindgen]
#[must_use]
pub fn xcad_measure_eval(op: u8, args: &[f64]) -> Vec<f64> {
    let g = |i: usize| args.get(i).copied().unwrap_or(0.0);
    let opt_u16 = |v: f64| {
        let i = v as i32;
        if (0..=65535).contains(&i) {
            Some(i as u16)
        } else {
            None
        }
    };
    let mut out = Vec::new();
    match op {
        0 => out.push(measure::insunits_to_mm(
            g(0) as u16,
            g(1) as u8,
            opt_u16(g(2)),
        )),
        1 => out.push(measure::source_mm_for_space(
            measure::MeasureSpace::from_i32(g(0) as i32),
            g(1) as u16,
            g(2) as u8,
            opt_u16(g(3)),
        )),
        2 => {
            let n = args.len() / 2;
            let mut pts = Vec::with_capacity(n);
            for i in 0..n {
                pts.push([args[i * 2], args[i * 2 + 1]]);
            }
            let vals = match measure::measure_polygon_area_true(&pts, false) {
                Ok(r) => [
                    r.area,
                    r.perimeter,
                    if r.is_self_intersecting { 1.0 } else { 0.0 },
                    0.0,
                ],
                Err(measure::MeasureError::TooFewVertices) => [0.0, 0.0, 0.0, 1.0],
                Err(measure::MeasureError::TooManyVertices) => [0.0, 0.0, 0.0, 2.0],
                Err(measure::MeasureError::CollinearPoints) => [0.0, 0.0, 0.0, 3.0],
            };
            out.extend_from_slice(&vals);
        }
        3 | 4 => {
            let r = if op == 3 {
                let cur = if g(8) != 0.0 {
                    Some([g(9), g(10)])
                } else {
                    None
                };
                measure::measure_angle_lines_true(
                    [g(0), g(1)],
                    [g(2), g(3)],
                    [g(4), g(5)],
                    [g(6), g(7)],
                    cur,
                    false,
                )
            } else {
                measure::measure_angle_3pt_true([g(0), g(1)], [g(2), g(3)], [g(4), g(5)], false)
            };
            out.extend_from_slice(&[
                r.angle_rad,
                r.angle_deg,
                r.supplementary_rad,
                r.supplementary_deg,
                r.vertex_true[0],
                r.vertex_true[1],
                if r.is_parallel { 1.0 } else { 0.0 },
                r.ray1_angle_rad,
                r.ray2_angle_rad,
            ]);
        }
        5 => {
            if let Ok(r) =
                measure::measure_arc_3pt_true([g(0), g(1)], [g(2), g(3)], [g(4), g(5)], false)
            {
                out.extend_from_slice(&[
                    r.arc_length,
                    r.radius,
                    r.chord_length,
                    r.central_angle_rad,
                    r.central_angle_deg,
                    r.center_true[0],
                    r.center_true[1],
                    r.start_angle_rad,
                    r.sweep_angle_rad,
                ]);
            }
        }
        _ => {}
    }
    out
}

/// Minimal `f64` 2-point similarity registration binding for WASM (`B-16` compare/overlay):
/// - `args = [a1x, a1y, a2x, a2y, b1x, b1y, b2x, b2y]` -> `[scale, rotation_rad, tx, ty]` (or `[]` on degenerate).
/// - Optional trailing `[oAx, oAy, oBx, oBy]` (`args.len() >= 12`) appends CPU `f64` RTE residual `[dx, dy]`.
#[wasm_bindgen]
#[must_use]
pub fn xcad_solve_similarity_2pt(args: &[f64]) -> Vec<f64> {
    if args.len() < 8 {
        return Vec::new();
    }
    let Some(sim) = math::solve_similarity_2pt(
        [args[0], args[1]],
        [args[2], args[3]],
        [args[4], args[5]],
        [args[6], args[7]],
    ) else {
        return Vec::new();
    };
    if args.len() >= 12 {
        let delta = sim.rte_residual_f64([args[8], args[9]], [args[10], args[11]]);
        vec![
            sim.scale,
            sim.rotation_rad,
            sim.translation_wcs[0],
            sim.translation_wcs[1],
            delta[0],
            delta[1],
        ]
    } else {
        vec![
            sim.scale,
            sim.rotation_rad,
            sim.translation_wcs[0],
            sim.translation_wcs[1],
        ]
    }
}

impl Default for WasmSnapScene {
    fn default() -> Self {
        Self::new()
    }
}

/// Stateful zero-`serde` WASM procedural markup engine reusing internal scratch buffers
/// (`lines_buf`, `fills_buf`, `grips_buf`) across 60fps interactive frames (`A-01`..`A-13`).
#[wasm_bindgen]
pub struct WasmMarkupEngine {
    tess: markup::MarkupTessellation,
}

#[wasm_bindgen]
impl WasmMarkupEngine {
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self {
            tess: markup::MarkupTessellation::default(),
        }
    }

    /// Tessellates one of the 17 `MarkupKind` codes (`1..=17`) into internal scratch buffers.
    pub fn tessellate(&mut self, kind: u8, params: &[f64]) -> bool {
        let Some(k) = markup::MarkupKind::from_u8(kind) else {
            self.tess.clear();
            return false;
        };
        markup::tessellate_markup(k, params, &mut self.tess)
    }

    /// Tessellates an open or closed revision cloud draft path (`flat_pts = [x0, y0, x1, y1, ...]`)
    /// into flat line segments `[x0, y0, x1, y1, ...]`, normalizing both CW and CCW paths outward.
    #[must_use]
    pub fn tessellate_rev_cloud_draft(
        &mut self,
        chord_len: f64,
        flat_pts: &[f64],
        closed: bool,
    ) -> Vec<f64> {
        self.tess.clear();
        if !chord_len.is_finite() || !flat_pts.iter().all(|v| v.is_finite()) {
            return Vec::new();
        }
        let n = flat_pts.len() / 2;
        if n < 2 || (closed && n < 3) {
            return Vec::new();
        }
        let mut pts = Vec::with_capacity(n);
        for i in 0..n {
            pts.push([flat_pts[i * 2], flat_pts[i * 2 + 1]]);
        }
        markup::tessellate_rev_cloud_draft(chord_len, &pts, closed, &mut self.tess);
        self.tess.lines.clone()
    }

    /// Returns the flat line segments buffer `[x0, y0, x1, y1, ...]` from the last `tessellate`.
    #[must_use]
    pub fn take_lines(&self) -> Vec<f64> {
        self.tess.lines.clone()
    }

    /// Returns the flat filled triangles buffer `[x0, y0, x1, y1, x2, y2, ...]` from the last `tessellate`.
    #[must_use]
    pub fn take_fills(&self) -> Vec<f64> {
        self.tess.fills.clone()
    }

    /// Returns the flat control grips buffer `[x, y, grip_id, grip_kind, ...]` from the last `tessellate`.
    #[must_use]
    pub fn take_grips(&self) -> Vec<f64> {
        self.tess.grips.clone()
    }

    /// Applies an interactive blue Grip drag and returns the updated `params` vector.
    #[must_use]
    pub fn apply_grip_drag(
        &self,
        kind: u8,
        params: &[f64],
        grip_id: u32,
        target_x: f64,
        target_y: f64,
    ) -> Vec<f64> {
        let Some(k) = markup::MarkupKind::from_u8(kind) else {
            return params.to_vec();
        };
        markup::apply_grip_drag(k, params, grip_id, [target_x, target_y])
    }
}

impl Default for WasmMarkupEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Stateless WASM hit-test for all 17 `MarkupKind` codes (`1..=17`).
/// Returns empty `Vec` on miss, `[1.0, grip_id, dist]` on grip hit, or `[2.0, -1.0, dist]` on body hit.
#[wasm_bindgen]
#[must_use]
pub fn xcad_markup_hit_test(kind: u8, params: &[f64], x: f64, y: f64, tol: f64) -> Vec<f64> {
    let Some(k) = markup::MarkupKind::from_u8(kind) else {
        return Vec::new();
    };
    match markup::hit_test_markup(k, params, [x, y], tol) {
        Some(markup::MarkupHit::Grip { grip_id, dist }) => vec![1.0, f64::from(grip_id), dist],
        Some(markup::MarkupHit::Body { dist }) => vec![2.0, -1.0, dist],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_matches_xcf1_v1() {
        assert_eq!(xcad_core_handshake(), "XCF1:v1");
    }
}
