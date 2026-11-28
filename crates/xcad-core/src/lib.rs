#[cfg(target_endian = "big")]
compile_error!("XCF v1 requires little-endian target");

pub mod aci;
pub mod math;
pub mod xcf;

pub use aci::{
    aci7_auto_invert, aci_to_rgb, aci_to_rgba, is_light_background, resolve_entity_rgba, ACI_RGB,
};
pub use math::{
    arbitrary_axis_basis, compute_rte_origin, rte_to_wcs, wcs_to_rte, Mat3d, Mat4d,
    ViewportProjection,
};
pub use xcf::{
    compute_xcf_checksum, decode_header_and_raw_chunks, pack_order_and_flags, parse_chunks,
    read_str, unpack_draw_order, unpack_order_flags, xcf_align8, XcfChunkHeader, XcfChunkRef,
    XcfClipVertex, XcfCompression, XcfEntityRecord, XcfError, XcfHeader, XcfLayerRecord,
    XcfLayoutEntry, XcfLineRecord, XcfMode, XcfScene, XcfSceneHead, XcfStringPool, XcfTextRecord,
    XcfTriRecord, XcfViewportRecord, DRAW_ORDER_MASK, LAYER_FLAG_ACI7, LAYER_FLAG_FROZEN,
    LAYER_FLAG_LOCKED, LAYER_FLAG_PLOTTABLE, LAYER_FLAG_VISIBLE, LINE_FLAG_ACI7,
    LINE_FLAG_DOT_POINT, LINE_FLAG_GLYPH_STROKE, LINE_FLAG_WIPEOUT_FRAME, MAX_DRAW_ORDER,
    ORDER_FLAGS_SHIFT, ORDER_RESERVED_MASK, TAG_ENT0, TAG_HEAD, TAG_LAY0, TAG_LIN0, TAG_LYR0,
    TAG_STR0, TAG_TRI0, TAG_TXT0, TAG_VPC0, TAG_VPT0, TRI_FLAG_ACI7, TRI_FLAG_TRANSLUCENT,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_matches_xcf1_v1() {
        assert_eq!(xcad_core_handshake(), "XCF1:v1");
    }
}
