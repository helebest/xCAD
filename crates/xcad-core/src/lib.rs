#[cfg(target_endian = "big")]
compile_error!("XCF v1 requires little-endian target");

pub mod aci;
pub mod math;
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
    unpack_order_flags, xcf_align8, XcfCharBox, XcfChunkHeader, XcfChunkRef, XcfClipVertex,
    XcfCompression, XcfEntityRecord, XcfError, XcfHeader, XcfImageRecord, XcfLayerRecord,
    XcfLayoutEntry, XcfLineRecord, XcfMode, XcfScene, XcfSceneHead, XcfSearchRun, XcfStringPool,
    XcfTextRecord, XcfTileEntry, XcfTriRecord, XcfViewportRecord, DRAW_ORDER_MASK, ENTITY_REF_NONE,
    IMG_FLAG_ACI7, IMG_FLAG_CLIP_INVERTED, IMG_FLAG_TRANSPARENT, LAYER_FLAG_ACI7,
    LAYER_FLAG_FROZEN, LAYER_FLAG_LOCKED, LAYER_FLAG_PLOTTABLE, LAYER_FLAG_VISIBLE, LINE_FLAG_ACI7,
    LINE_FLAG_DOT_POINT, LINE_FLAG_GLYPH_STROKE, LINE_FLAG_WIPEOUT_FRAME, MAX_DRAW_ORDER,
    ORDER_FLAGS_SHIFT, ORDER_RESERVED_MASK, TAG_CHR0, TAG_ENT0, TAG_HEAD, TAG_IMG0, TAG_LAY0,
    TAG_LIN0, TAG_LYR0, TAG_SRH0, TAG_STR0, TAG_TIL0, TAG_TRI0, TAG_TXT0, TAG_VPC0, TAG_VPT0,
    TRI_FLAG_ACI7, TRI_FLAG_TRANSLUCENT, TRI_FLAG_WIPEOUT_MASK, XCF_MAGIC, XCF_MAX_RAW_BYTES,
    XCF_PROTOCOL_VERSION,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_matches_xcf1_v1() {
        assert_eq!(xcad_core_handshake(), "XCF1:v1");
    }
}
