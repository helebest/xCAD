use bytemuck::{Pod, Zeroable};
use wasm_bindgen::prelude::*;

/// Four-byte magic identifier for XCF v1 binary geometric streams.
pub const XCF_MAGIC: [u8; 4] = *b"XCF1";

/// Current XCF binary stream protocol version.
pub const XCF_PROTOCOL_VERSION: u16 = 1;

/// Fixed 32-byte little-endian header for XCF v1 containers.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct XcfHeader {
    pub magic: [u8; 4],
    pub version: u16,
    pub mode_flags: u16,
    pub chunk_count: u32,
    pub raw_byte_len: u32,
    pub checksum_xxh3: u64,
    pub reserved: u64,
}

impl XcfHeader {
    /// Creates a new 32-byte XCF v1 header.
    #[must_use]
    pub const fn new(
        mode_flags: u16,
        chunk_count: u32,
        raw_byte_len: u32,
        checksum_xxh3: u64,
    ) -> Self {
        Self {
            magic: XCF_MAGIC,
            version: XCF_PROTOCOL_VERSION,
            mode_flags,
            chunk_count,
            raw_byte_len,
            checksum_xxh3,
            reserved: 0,
        }
    }

    /// Returns true if the magic bytes and protocol version match XCF v1.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.magic[0] == XCF_MAGIC[0]
            && self.magic[1] == XCF_MAGIC[1]
            && self.magic[2] == XCF_MAGIC[2]
            && self.magic[3] == XCF_MAGIC[3]
            && self.version == XCF_PROTOCOL_VERSION
    }
}

/// Aligns a byte length upward to the nearest 8-byte boundary.
#[must_use]
pub const fn xcf_align8(len: usize) -> usize {
    (len + 7) & !7
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_matches_xcf1_v1() {
        assert_eq!(xcad_core_handshake(), "XCF1:v1");
    }

    #[test]
    fn header_is_32_bytes_and_8_byte_aligned() {
        assert_eq!(core::mem::size_of::<XcfHeader>(), 32);
        assert_eq!(core::mem::align_of::<XcfHeader>(), 8);
        assert_eq!(xcf_align8(0), 0);
        assert_eq!(xcf_align8(1), 8);
        assert_eq!(xcf_align8(8), 8);
        assert_eq!(xcf_align8(9), 16);

        let header = XcfHeader::new(1, 4, 1024, 0x1234_5678);
        assert!(header.is_valid());
        let bytes = bytemuck::bytes_of(&header);
        assert_eq!(&bytes[0..4], b"XCF1");
    }
}
