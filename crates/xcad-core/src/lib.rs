#[cfg(target_endian = "big")]
compile_error!("XCF v1 requires little-endian target");

pub mod aci;
pub mod math;
pub mod snap;
pub mod stream;
pub mod xcf;

pub use aci::{
    aci7_auto_invert, aci_to_rgb, aci_to_rgba, is_light_background, resolve_entity_rgba, ACI_RGB,
};
pub use math::{
    arbitrary_axis_basis, compute_rte_origin, rte_to_wcs, wcs_to_rte, Mat3d, Mat4d,
    ViewportProjection,
};
pub use stream::{
    decompress_frame_to_raw, IndexRange, IndexedChunk, XcfStreamIndex, XcfStreamValidator,
};
pub use xcf::{
    compute_xcf_checksum, decode_header_and_raw_chunks, is_chunk_allowed_for_mode, pack_entity_ref,
    pack_order_and_flags, parse_chunks, read_str, unpack_draw_order, unpack_entity_ref,
    unpack_order_flags, xcf_align8, XcfAnalyticChunks, XcfArcRecord, XcfCharBox, XcfChunkHeader,
    XcfChunkRef, XcfClipVertex, XcfCompression, XcfEntityRecord, XcfError, XcfHeader,
    XcfImageRecord, XcfLayerRecord, XcfLayoutEntry, XcfLineRecord, XcfMode, XcfRingLoop,
    XcfRingRecord, XcfRingVertex, XcfScene, XcfSceneHead, XcfSearchRun, XcfSnapSegRecord,
    XcfStringPool, XcfTextRecord, XcfTileEntry, XcfTriRecord, XcfViewportRecord,
    ARC_FLAG_FULL_CIRCLE, DRAW_ORDER_MASK, ENTITY_REF_NONE, IMG_FLAG_ACI7, IMG_FLAG_CLIP_INVERTED,
    IMG_FLAG_TRANSPARENT, LAYER_FLAG_ACI7, LAYER_FLAG_FROZEN, LAYER_FLAG_LOCKED,
    LAYER_FLAG_PLOTTABLE, LAYER_FLAG_VISIBLE, LINE_FLAG_ACI7, LINE_FLAG_ARC_TESSELLATION,
    LINE_FLAG_DOT_POINT, LINE_FLAG_GLYPH_STROKE, LINE_FLAG_HATCH_PATTERN, LINE_FLAG_LINETYPE_DASH,
    LINE_FLAG_WIPEOUT_FRAME, MAX_DRAW_ORDER, ORDER_FLAGS_SHIFT, ORDER_RESERVED_MASK,
    RING_FLAG_HAS_HOLES, RING_FLAG_IS_HATCH, TAG_ARC0, TAG_CHR0, TAG_ENT0, TAG_HEAD, TAG_IMG0,
    TAG_LAY0, TAG_LIN0, TAG_LYR0, TAG_RNG0, TAG_RNL0, TAG_RNV0, TAG_SEG0, TAG_SRH0, TAG_STR0,
    TAG_TIL0, TAG_TRI0, TAG_TXT0, TAG_VPC0, TAG_VPT0, TRI_FLAG_ACI7, TRI_FLAG_TRANSLUCENT,
    TRI_FLAG_WIPEOUT_MASK, XCF_MAGIC, XCF_MAX_RAW_BYTES, XCF_PROTOCOL_VERSION,
};

use wasm_bindgen::prelude::*;

/// Returns the canonical XCF v1 handshake string for native and WASM verification.
#[wasm_bindgen]
#[must_use]
pub fn xcad_core_handshake() -> String {
    format!(
        "{}:v{}",
        core::str::from_utf8(&XCF_MAGIC).unwrap_or("XCF1"),
        XCF_PROTOCOL_VERSION
    )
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
    decompress_frame_to_raw(bytes).map_err(|e| JsValue::from_str(&e.to_string()))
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
            .map_err(|e| JsValue::from_str(&e.to_string()))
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
            .map_err(|e| JsValue::from_str(&e.to_string()))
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
}

impl Default for WasmSnapScene {
    fn default() -> Self {
        Self::new()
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
