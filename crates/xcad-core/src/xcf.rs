use bytemuck::{Pod, Zeroable};
use std::borrow::Cow;
use std::fmt;
use xxhash_rust::xxh3::Xxh3;

/// Four-byte magic identifier for XCF v1 binary geometric streams.
pub const XCF_MAGIC: [u8; 4] = *b"XCF1";

/// Current XCF binary stream protocol version.
pub const XCF_PROTOCOL_VERSION: u16 = 1;

/// Maximum normalized draw order value (22 bits = 4,194,303).
pub const MAX_DRAW_ORDER: u32 = (1 << 22) - 1;
/// Low 22-bit mask for `order_and_flags`.
pub const DRAW_ORDER_MASK: u32 = MAX_DRAW_ORDER;
/// Reserved bits `22..=23` in `order_and_flags` (must be 0).
pub const ORDER_RESERVED_MASK: u32 = 0x00C0_0000;
/// Bit shift for high 8-bit render flags inside `order_and_flags`.
pub const ORDER_FLAGS_SHIFT: u32 = 24;

/// Maximum uncompressed payload allowed for XCF decoding (256 MiB).
pub const XCF_MAX_RAW_BYTES: usize = 256 * 1024 * 1024;
/// Cumulative `SRH0` scanned-byte cap (64 MiB) preventing quadratic validation amplification
/// from overlapping `SRH0` slices into `STR0`.
pub const MAX_SEARCH_SCAN_BYTES: usize = 64 * 1024 * 1024;

// Canonical XCF v1 chunk tags.
pub const TAG_HEAD: [u8; 4] = *b"HEAD";
pub const TAG_STR0: [u8; 4] = *b"STR0";
pub const TAG_LAY0: [u8; 4] = *b"LAY0";
pub const TAG_LAYM: [u8; 4] = *b"LAYM";
pub const TAG_LYR0: [u8; 4] = *b"LYR0";
pub const TAG_VPT0: [u8; 4] = *b"VPT0";
pub const TAG_VPC0: [u8; 4] = *b"VPC0";
pub const TAG_LIN0: [u8; 4] = *b"LIN0";
pub const TAG_TRI0: [u8; 4] = *b"TRI0";
pub const TAG_TXT0: [u8; 4] = *b"TXT0";
pub const TAG_ENT0: [u8; 4] = *b"ENT0";
pub const TAG_SRH0: [u8; 4] = *b"SRH0";
pub const TAG_CHR0: [u8; 4] = *b"CHR0";
pub const TAG_IMG0: [u8; 4] = *b"IMG0";
pub const TAG_RAS0: [u8; 4] = *b"RAS0";
pub const TAG_TIL0: [u8; 4] = *b"TIL0";
pub const TAG_SUBF: [u8; 4] = *b"SUBF";
pub const TAG_BLOB: [u8; 4] = *b"BLOB";
pub const TAG_ARC0: [u8; 4] = *b"ARC0";
pub const TAG_SEG0: [u8; 4] = *b"SEG0";
pub const TAG_RNG0: [u8; 4] = *b"RNG0";
pub const TAG_RNL0: [u8; 4] = *b"RNL0";
pub const TAG_RNV0: [u8; 4] = *b"RNV0";

// Layout directory flags (`XcfLayoutEntry.flags`).
pub const LAYOUT_FLAG_UCSICON_OFF: u8 = 1 << 0;
/// Bit 1 (`0x02`): marks the active layout packaged inside a standalone self-contained `.xcf`.
pub const LAYOUT_FLAG_ACTIVE: u8 = 1 << 1;
const LAYOUT_FLAG_KNOWN_MASK: u8 = LAYOUT_FLAG_UCSICON_OFF | LAYOUT_FLAG_ACTIVE;

// Inline raster MIME kinds (`XcfInlineRasterHeader.mime_kind`).
pub const RASTER_MIME_PNG: u8 = 1;
pub const RASTER_MIME_JPEG: u8 = 2;
pub const RASTER_MIME_BMP: u8 = 3;
pub const RASTER_MIME_GIF: u8 = 4;

// ProgressiveArchive subframe kinds (`XcfSubframeEntry.subframe_kind`).
pub const SUBFRAME_KIND_LOD0: u8 = 0;
pub const SUBFRAME_KIND_TILE: u8 = 1;
pub const SUBFRAME_KIND_SEARCH_INDEX: u8 = 2;

// Layer flags (`XcfLayerRecord.flags`).
pub const LAYER_FLAG_VISIBLE: u16 = 1 << 0;
pub const LAYER_FLAG_FROZEN: u16 = 1 << 1;
pub const LAYER_FLAG_LOCKED: u16 = 1 << 2;
pub const LAYER_FLAG_PLOTTABLE: u16 = 1 << 3;
pub const LAYER_FLAG_ACI7: u16 = 1 << 4;

// Line render flags (high 8 bits of `XcfLineRecord.order_and_flags`).
pub const LINE_FLAG_ACI7: u8 = 1 << 0;
pub const LINE_FLAG_GLYPH_STROKE: u8 = 1 << 1;
pub const LINE_FLAG_WIPEOUT_FRAME: u8 = 1 << 2;
pub const LINE_FLAG_DOT_POINT: u8 = 1 << 3;
pub const LINE_FLAG_ARC_TESSELLATION: u8 = 1 << 4;
pub const LINE_FLAG_LINETYPE_DASH: u8 = 1 << 5;
pub const LINE_FLAG_HATCH_PATTERN: u8 = 1 << 6;
/// Bit 7 (`0x80`): literal sRGB RGBA color (bypasses theme ACI-7 inversion and contrast push).
pub const LINE_FLAG_LITERAL_COLOR: u8 = 1 << 7;

// Analytic arc flags (`XcfArcRecord.flags`).
pub const ARC_FLAG_FULL_CIRCLE: u8 = 1 << 0;

// Analytic ring flags (`XcfRingRecord.flags`).
pub const RING_FLAG_HAS_HOLES: u8 = 1 << 0;
pub const RING_FLAG_IS_HATCH: u8 = 1 << 1;

// Triangle render flags (high 8 bits of `XcfTriRecord.order_and_flags`).
pub const TRI_FLAG_ACI7: u8 = 1 << 0;
pub const TRI_FLAG_WIPEOUT_MASK: u8 = 1 << 1;
pub const TRI_FLAG_TRANSLUCENT: u8 = 1 << 2;
/// Bit 7 (`0x80`): literal sRGB RGBA color (bypasses theme ACI-7 inversion and contrast push).
pub const TRI_FLAG_LITERAL_COLOR: u8 = 1 << 7;

// Text render flags (high 8 bits of `XcfTextRecord.order_and_flags`).
pub const TEXT_FLAG_ACI7: u8 = 1 << 0;
/// Bit 7 (`0x80`): literal sRGB RGBA color (bypasses theme ACI-7 inversion and contrast push).
pub const TEXT_FLAG_LITERAL_COLOR: u8 = 1 << 7;

// Raster image render flags (high 8 bits of `XcfImageRecord.order_and_flags`).
pub const IMG_FLAG_ACI7: u8 = 1 << 0;
pub const IMG_FLAG_TRANSPARENT: u8 = 1 << 1;
pub const IMG_FLAG_CLIP_INVERTED: u8 = 1 << 2;

// Text decoration & style flags (`XcfTextRecord.decor_flags`).
pub const TEXT_DECOR_UNDERLINE: u8 = 1 << 0;
pub const TEXT_DECOR_OVERLINE: u8 = 1 << 1;
pub const TEXT_DECOR_STRIKETHROUGH: u8 = 1 << 2;
pub const TEXT_DECOR_BOLD: u8 = 1 << 3;
pub const TEXT_DECOR_ITALIC: u8 = 1 << 4;

/// Sentinel value for unbound `XcfSearchRun.entity_ref`.
pub const ENTITY_REF_NONE: u32 = u32::MAX;

/// Packs a frame-scoped entity reference `(frame_id << 24) | local_entity_idx`.
/// `frame_id = 0` for `Compact`/`ProgressiveLod0`, `frame_id = tile_idx + 1` for `ProgressiveTile`.
#[must_use]
pub const fn pack_entity_ref(frame_id: u8, local_entity_idx: u32) -> u32 {
    if local_entity_idx > 0x00FF_FFFF {
        ENTITY_REF_NONE
    } else {
        ((frame_id as u32) << 24) | local_entity_idx
    }
}

/// Unpacks a frame-scoped entity reference into `(frame_id, local_entity_idx)`, or `None` if unbound.
#[must_use]
pub const fn unpack_entity_ref(entity_ref: u32) -> Option<(u8, u32)> {
    if entity_ref == ENTITY_REF_NONE {
        None
    } else {
        Some(((entity_ref >> 24) as u8, entity_ref & 0x00FF_FFFF))
    }
}

/// XCF stream mode stored in `XcfHeader.mode_flags` bits `0..=3`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum XcfMode {
    Compact = 0,
    ProgressiveLod0 = 1,
    ProgressiveTile = 2,
    SearchIndex = 3,
    ProgressiveArchive = 4,
}

impl XcfMode {
    /// Alias for 2D compact stream mode (wire value `0`).
    pub const MODE_2D: Self = Self::Compact;

    pub const fn from_bits(bits: u16) -> Result<Self, XcfError> {
        match bits & 0x000F {
            0 => Ok(Self::Compact),
            1 => Ok(Self::ProgressiveLod0),
            2 => Ok(Self::ProgressiveTile),
            3 => Ok(Self::SearchIndex),
            4 => Ok(Self::ProgressiveArchive),
            other => Err(XcfError::UnsupportedMode(other as u8)),
        }
    }
}

/// Checks whether a known XCF v1 chunk tag is permitted in the given stream `mode`.
/// Unknown future tags return `true` for forward compatibility.
#[must_use]
pub const fn is_chunk_allowed_for_mode(mode: XcfMode, tag: [u8; 4]) -> bool {
    match mode {
        XcfMode::Compact => !matches!(tag, TAG_TIL0 | TAG_SUBF | TAG_BLOB),
        XcfMode::ProgressiveLod0 => !matches!(tag, TAG_SRH0 | TAG_CHR0 | TAG_SUBF | TAG_BLOB),
        XcfMode::ProgressiveTile => !matches!(
            tag,
            TAG_LAY0
                | TAG_LAYM
                | TAG_LYR0
                | TAG_VPT0
                | TAG_VPC0
                | TAG_IMG0
                | TAG_RAS0
                | TAG_TIL0
                | TAG_SRH0
                | TAG_CHR0
                | TAG_SUBF
                | TAG_BLOB
        ),
        XcfMode::SearchIndex => !matches!(
            tag,
            TAG_LAY0
                | TAG_LAYM
                | TAG_LYR0
                | TAG_VPT0
                | TAG_VPC0
                | TAG_IMG0
                | TAG_RAS0
                | TAG_TIL0
                | TAG_LIN0
                | TAG_TRI0
                | TAG_TXT0
                | TAG_ENT0
                | TAG_ARC0
                | TAG_SEG0
                | TAG_RNG0
                | TAG_RNL0
                | TAG_RNV0
                | TAG_SUBF
                | TAG_BLOB
        ),
        XcfMode::ProgressiveArchive => !matches!(
            tag,
            TAG_HEAD
                | TAG_STR0
                | TAG_LAY0
                | TAG_LAYM
                | TAG_LYR0
                | TAG_VPT0
                | TAG_VPC0
                | TAG_IMG0
                | TAG_RAS0
                | TAG_TIL0
                | TAG_LIN0
                | TAG_TRI0
                | TAG_TXT0
                | TAG_ENT0
                | TAG_SRH0
                | TAG_CHR0
                | TAG_ARC0
                | TAG_SEG0
                | TAG_RNG0
                | TAG_RNL0
                | TAG_RNV0
        ),
    }
}

/// XCF payload compression stored in `XcfHeader.mode_flags` bits `4..=7`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum XcfCompression {
    Raw = 0,
    Deflate = 1,
    ZstdNativeOnly = 2,
}

impl XcfCompression {
    pub const fn from_bits(bits: u16) -> Result<Self, XcfError> {
        match (bits >> 4) & 0x000F {
            0 => Ok(Self::Raw),
            1 => Ok(Self::Deflate),
            2 => Ok(Self::ZstdNativeOnly),
            other => Err(XcfError::UnsupportedCompression(other as u8)),
        }
    }
}

/// Structured errors returned by XCF v1 validation and decoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XcfError {
    TruncatedHeader,
    InvalidMagic([u8; 4]),
    UnsupportedVersion(u16),
    NonZeroHeaderReserved(u64),
    InvalidModeFlags(u16),
    UnsupportedMode(u8),
    UnsupportedCompression(u8),
    UnalignedRawByteLen(u32),
    RawByteLenExceedsLimit(u32),
    PayloadLengthMismatch {
        expected: usize,
        actual: usize,
    },
    DecompressionFailed,
    ChecksumMismatch {
        expected: u64,
        actual: u64,
    },
    TruncatedChunkHeader {
        offset: usize,
    },
    TruncatedChunkPayload {
        tag: [u8; 4],
        offset: usize,
    },
    NonZeroChunkPadding {
        tag: [u8; 4],
        offset: usize,
    },
    ChunkCountMismatch {
        expected: u32,
        actual: u32,
    },
    InvalidChunkRecordSize {
        tag: [u8; 4],
        payload_len: usize,
        record_size: usize,
    },
    MissingHeadChunk,
    DuplicateSingletonChunk([u8; 4]),
    InvalidStringSlice {
        offset: u32,
        len: u32,
    },
    InvalidUtf8String,
    InvalidClipVertexRange {
        start: u32,
        count: u32,
        total: usize,
    },
    InvalidCharBoxRange {
        start: u32,
        count: u32,
        total: usize,
    },
    InvalidRingLoopRange {
        start: u32,
        count: u32,
        total: usize,
    },
    InvalidRingVertexRange {
        start: u32,
        count: u32,
        total: usize,
    },
    InvalidAnalyticRecord(&'static str),
    SearchCharCountMismatch {
        expected: u32,
        actual: usize,
    },
    DisallowedChunkForMode {
        mode: u8,
        tag: [u8; 4],
    },
    InvalidInlineRaster(&'static str),
    InvalidSubframeEntry(&'static str),
    NonZeroReservedField(&'static str),
    LengthOverflow,
}

impl XcfError {
    /// Returns a compact, allocation-free static description suitable for WASM error boundaries.
    #[must_use]
    pub const fn as_static_str(&self) -> &'static str {
        match self {
            Self::TruncatedHeader => "TruncatedHeader",
            Self::InvalidMagic(_) => "InvalidMagic",
            Self::UnsupportedVersion(_) => "UnsupportedVersion",
            Self::NonZeroHeaderReserved(_) => "NonZeroHeaderReserved",
            Self::InvalidModeFlags(_) => "InvalidModeFlags",
            Self::UnsupportedMode(_) => "UnsupportedMode",
            Self::UnsupportedCompression(_) => "UnsupportedCompression",
            Self::UnalignedRawByteLen(_) => "UnalignedRawByteLen",
            Self::RawByteLenExceedsLimit(_) => "RawByteLenExceedsLimit",
            Self::PayloadLengthMismatch { .. } => "PayloadLengthMismatch",
            Self::DecompressionFailed => "DecompressionFailed",
            Self::ChecksumMismatch { .. } => "ChecksumMismatch",
            Self::TruncatedChunkHeader { .. } => "TruncatedChunkHeader",
            Self::TruncatedChunkPayload { .. } => "TruncatedChunkPayload",
            Self::NonZeroChunkPadding { .. } => "NonZeroChunkPadding",
            Self::ChunkCountMismatch { .. } => "ChunkCountMismatch",
            Self::InvalidChunkRecordSize { .. } => "InvalidChunkRecordSize",
            Self::MissingHeadChunk => "MissingHeadChunk",
            Self::DuplicateSingletonChunk(_) => "DuplicateSingletonChunk",
            Self::InvalidStringSlice { .. } => "InvalidStringSlice",
            Self::InvalidUtf8String => "Invalid UTF-8 string in STR0",
            Self::InvalidClipVertexRange { .. } => "InvalidClipVertexRange",
            Self::InvalidCharBoxRange { .. } => "InvalidCharBoxRange",
            Self::InvalidRingLoopRange { .. } => "InvalidRingLoopRange",
            Self::InvalidRingVertexRange { .. } => "InvalidRingVertexRange",
            Self::InvalidAnalyticRecord(msg)
            | Self::InvalidInlineRaster(msg)
            | Self::InvalidSubframeEntry(msg)
            | Self::NonZeroReservedField(msg) => msg,
            Self::SearchCharCountMismatch { .. } => "SearchCharCountMismatch",
            Self::DisallowedChunkForMode { .. } => "DisallowedChunkForMode",
            Self::LengthOverflow => "LengthOverflow",
        }
    }
}

impl fmt::Display for XcfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8String => f.write_str("Invalid UTF-8 string in STR0"),
            _ => write!(f, "{self:?}"),
        }
    }
}

impl std::error::Error for XcfError {}

/// Fixed 32-byte little-endian header for XCF v1 containers (align 8).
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

    /// Packs mode (bits 0..=3) and compression (bits 4..=7) into `mode_flags`.
    #[must_use]
    pub const fn pack_mode_flags(mode: XcfMode, compression: XcfCompression) -> u16 {
        (mode as u16) | ((compression as u16) << 4)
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

    /// Parses mode from `mode_flags`.
    pub const fn mode(&self) -> Result<XcfMode, XcfError> {
        if (self.mode_flags & 0xFF00) != 0 {
            return Err(XcfError::InvalidModeFlags(self.mode_flags));
        }
        XcfMode::from_bits(self.mode_flags)
    }

    /// Parses compression from `mode_flags`.
    pub const fn compression(&self) -> Result<XcfCompression, XcfError> {
        if (self.mode_flags & 0xFF00) != 0 {
            return Err(XcfError::InvalidModeFlags(self.mode_flags));
        }
        XcfCompression::from_bits(self.mode_flags)
    }
}

/// 8-byte chunk header preceding each aligned chunk payload.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct XcfChunkHeader {
    pub tag: [u8; 4],
    pub payload_len: u32,
}

/// `HEAD` chunk record: 64 bytes, 8-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfSceneHead {
    pub wcs_extents: [f64; 4],
    pub origin_f64: [f64; 2],
    pub ltscale: f32,
    pub ins_units: u16,
    pub measurement: u8,
    pub layout_kind: u8,
    pub psltscale: u8,
    pub bg_hint: u8,
    /// Bytes `0..2`: optional little-endian `u16` encoder version (`0` for legacy frames).
    /// Bytes `2..6`: reserved (must remain `[0; 4]`).
    pub reserved: [u8; 6],
}

impl XcfSceneHead {
    /// Returns the optional little-endian encoder version recorded in `reserved[0..2]`.
    #[must_use]
    pub const fn encoder_version(&self) -> u16 {
        u16::from_le_bytes([self.reserved[0], self.reserved[1]])
    }

    /// Sets the little-endian encoder version in `reserved[0..2]`, keeping `reserved[2..6]` untouched.
    pub fn set_encoder_version(&mut self, version: u16) {
        let le = version.to_le_bytes();
        self.reserved[0] = le[0];
        self.reserved[1] = le[1];
    }
}

/// `LAY0` layout directory entry: 48 bytes, 8-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfLayoutEntry {
    pub extents_f64: [f64; 4],
    pub name_off: u32,
    pub name_len: u32,
    pub prim_count: u32,
    pub layout_id: u16,
    pub is_paper: u8,
    pub flags: u8,
}

/// `LAYM` parallel layout metadata record (1:1 with `LAY0`): 16 bytes, 8-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct XcfLayoutMetaRecord {
    pub layout_handle: u64,
    pub global_name_off: u32,
    pub global_name_len: u32,
}

/// `RAS0` inline raster asset entry header: 16 bytes, 8-byte aligned, zero implicit padding.
/// Followed immediately by `byte_len` raw image bytes and `0..7` zero pad bytes (`xcf_align8(16 + byte_len)`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct XcfInlineRasterHeader {
    pub asset_hash64: u64,
    pub byte_len: u32,
    /// `1 = image/png`, `2 = image/jpeg`, `3 = image/bmp`, `4 = image/gif`.
    pub mime_kind: u8,
    pub flags: u8,
    pub reserved: [u8; 2],
}

/// Owned inline raster entry stored inside a `RAS0` chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XcfInlineRaster {
    pub asset_hash64: u64,
    pub mime_kind: u8,
    pub bytes: Vec<u8>,
}

/// `SUBF` progressive archive subframe directory entry: 48 bytes, 8-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfSubframeEntry {
    /// Exact byte offset from byte `0` of the outer `.xcf` archive file for direct `HTTP Range` slicing.
    pub file_offset: u64,
    pub byte_len: u32,
    pub raw_len: u32,
    pub etag_xxh3: u64,
    pub bbox_rte: [f32; 4],
    pub hilbert_code: u32,
    pub tile_id: u16,
    /// `0 = Lod0`, `1 = Tile`, `2 = SearchIndex`.
    pub subframe_kind: u8,
    pub flags: u8,
}

/// Input descriptor for encoding one sub-frame into an `XcfMode::ProgressiveArchive` container.
#[derive(Clone, Copy, Debug)]
pub struct XcfArchiveSubframeInput<'a> {
    pub subframe_kind: u8,
    pub tile_id: u16,
    pub hilbert_code: u32,
    pub bbox_rte: [f32; 4],
    pub frame_bytes: &'a [u8],
}

/// `LYR0` layer table record: 24 bytes, 4-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct XcfLayerRecord {
    pub name_off: u32,
    pub name_len: u32,
    pub prim_count: u32,
    pub rgba: [u8; 4],
    pub layer_id: u16,
    pub flags: u16,
    pub default_lwt_01mm: u8,
    pub aci_index: u8,
    pub reserved: [u8; 2],
}

/// `VPT0` paper-space viewport record: 112 bytes, 8-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfViewportRecord {
    pub model_target_f64: [f64; 3],
    pub view_dir_f64: [f64; 3],
    pub view_center_dcs: [f64; 2],
    pub view_twist_rad: f64,
    pub scale_f64: f64,
    pub paper_center_rte: [f32; 2],
    pub paper_size: [f32; 2],
    pub clip_vert_start: u32,
    pub clip_vert_count: u32,
    pub viewport_id: u8,
    pub flags: u8,
    pub reserved: [u8; 6],
}

/// `VPC0` non-rectangular viewport clipping polygon vertex (8 bytes, align 4).
pub type XcfClipVertex = [f32; 2];

/// `LIN0` line primitive record: 32 bytes, 4-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfLineRecord {
    pub p0: [f32; 2],
    pub p1: [f32; 2],
    pub rgba: [u8; 4],
    pub layer_id: u16,
    pub viewport_id: u8,
    pub lwt_01mm: u8,
    pub order_and_flags: u32,
    pub entity_idx: u32,
}

/// `TRI0` triangle primitive record: 40 bytes, 4-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfTriRecord {
    pub v0: [f32; 2],
    pub v1: [f32; 2],
    pub v2: [f32; 2],
    pub rgba: [u8; 4],
    pub layer_id: u16,
    pub viewport_id: u8,
    pub reserved: u8,
    pub order_and_flags: u32,
    pub entity_idx: u32,
}

/// `TXT0` text glyph-run record: 56 bytes, 4-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfTextRecord {
    pub anchor_rte: [f32; 2],
    pub basis_u: [f32; 2],
    pub basis_v: [f32; 2],
    pub rgba: [u8; 4],
    pub layer_id: u16,
    pub viewport_id: u8,
    pub decor_flags: u8,
    pub order_and_flags: u32,
    pub text_off: u32,
    pub text_len: u32,
    pub font_off: u32,
    pub font_len: u32,
    pub entity_idx: u32,
}

/// `ENT0` entity metadata record: 32 bytes, 8-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfEntityRecord {
    pub handle: u64,
    pub bbox_rte: [f32; 4],
    pub geom_hash32: u32,
    pub layer_id: u16,
    pub entity_kind: u8,
    pub viewport_id: u8,
}

/// `SRH0` searchable text paragraph run record: 40 bytes, 4-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfSearchRun {
    pub bbox_rte: [f32; 4],
    pub text_off: u32,
    pub text_len: u32,
    pub chr_start: u32,
    pub chr_count: u32,
    pub entity_ref: u32,
    pub layer_id: u16,
    pub viewport_id: u8,
    pub flags: u8,
}

/// `CHR0` per-character oriented parallelogram box: 24 bytes, 4-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfCharBox {
    pub origin_rte: [f32; 2],
    pub adv_u: [f32; 2],
    pub height_v: [f32; 2],
}

/// `IMG0` raster image placement record: 64 bytes, 8-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfImageRecord {
    pub origin_rte: [f32; 2],
    pub u_extent: [f32; 2],
    pub v_extent: [f32; 2],
    pub asset_hash64: u64,
    pub clip_vert_start: u32,
    pub clip_vert_count: u32,
    pub order_and_flags: u32,
    pub entity_idx: u32,
    pub name_off: u32,
    pub name_len: u32,
    pub pixel_width: u16,
    pub pixel_height: u16,
    pub layer_id: u16,
    pub viewport_id: u8,
    pub alpha: u8,
}

/// `TIL0` spatial Hilbert tile directory entry: 48 bytes, 8-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfTileEntry {
    pub bbox_rte: [f32; 4],
    pub hilbert_code: u32,
    pub prim_count: u32,
    pub raw_byte_len: u32,
    pub entity_count: u32,
    pub etag_xxh3: u64,
    pub tile_id: u16,
    pub grid_x: u8,
    pub grid_y: u8,
    pub grid_order: u8,
    pub flags: u8,
    pub reserved: [u8; 2],
}

/// `ARC0` analytic circular arc/circle record: 48 bytes, 8-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfArcRecord {
    pub center_rel_f64: [f64; 2],
    pub radius_f64: f64,
    pub start_angle_rad: f64,
    pub sweep_angle_rad: f64,
    pub entity_idx: u32,
    pub layer_id: u16,
    pub viewport_id: u8,
    pub flags: u8,
}

/// `SEG0` logical snap centerline segment record: 24 bytes, 4-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfSnapSegRecord {
    pub p0_rte: [f32; 2],
    pub p1_rte: [f32; 2],
    pub entity_idx: u32,
    pub layer_id: u16,
    pub viewport_id: u8,
    pub flags: u8,
}

/// `RNG0` analytic closed region/ring record: 56 bytes, 8-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfRingRecord {
    pub bbox_rte: [f32; 4],
    pub area_f64: f64,
    pub perimeter_f64: f64,
    pub centroid_rte: [f32; 2],
    pub loop_start: u32,
    pub loop_count: u32,
    pub entity_idx: u32,
    pub layer_id: u16,
    pub viewport_id: u8,
    pub flags: u8,
}

/// `RNL0` closed ring boundary loop slice into `RNV0`: 8 bytes, 4-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct XcfRingLoop {
    pub vert_start: u32,
    pub vert_count: u32,
}

/// `RNV0` closed ring boundary vertex in RTE coordinates: 8 bytes, 4-byte aligned, zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct XcfRingVertex {
    pub pos_rte: [f32; 2],
}

pub(crate) fn validate_arc_record(arc: &XcfArcRecord) -> Result<(), XcfError> {
    if (arc.flags & !ARC_FLAG_FULL_CIRCLE) != 0 {
        return Err(XcfError::NonZeroReservedField("XcfArcRecord.flags"));
    }
    if !arc.center_rel_f64[0].is_finite() || !arc.center_rel_f64[1].is_finite() {
        return Err(XcfError::InvalidAnalyticRecord(
            "XcfArcRecord.center_rel_f64",
        ));
    }
    if !arc.radius_f64.is_finite() || arc.radius_f64 <= 0.0 {
        return Err(XcfError::InvalidAnalyticRecord("XcfArcRecord.radius_f64"));
    }
    if !arc.start_angle_rad.is_finite()
        || arc.start_angle_rad < 0.0
        || arc.start_angle_rad > core::f64::consts::TAU
    {
        return Err(XcfError::InvalidAnalyticRecord(
            "XcfArcRecord.start_angle_rad",
        ));
    }
    if !arc.sweep_angle_rad.is_finite()
        || arc.sweep_angle_rad == 0.0
        || arc.sweep_angle_rad.abs() > core::f64::consts::TAU + 1.0e-12
    {
        return Err(XcfError::InvalidAnalyticRecord(
            "XcfArcRecord.sweep_angle_rad",
        ));
    }
    Ok(())
}

pub(crate) fn validate_seg_record(seg: &XcfSnapSegRecord) -> Result<(), XcfError> {
    if seg.flags != 0 {
        return Err(XcfError::NonZeroReservedField("XcfSnapSegRecord.flags"));
    }
    if !seg.p0_rte[0].is_finite()
        || !seg.p0_rte[1].is_finite()
        || !seg.p1_rte[0].is_finite()
        || !seg.p1_rte[1].is_finite()
    {
        return Err(XcfError::InvalidAnalyticRecord(
            "XcfSnapSegRecord.endpoints",
        ));
    }
    Ok(())
}

/// Validates per-record `RNG0` fields and returns `loop_start + loop_count` for range bound verification.
pub(crate) fn validate_ring_record(
    ring: &XcfRingRecord,
    total_rnl: usize,
) -> Result<usize, XcfError> {
    if (ring.flags & !(RING_FLAG_HAS_HOLES | RING_FLAG_IS_HATCH)) != 0 {
        return Err(XcfError::NonZeroReservedField("XcfRingRecord.flags"));
    }
    if !ring.bbox_rte.iter().all(|v| v.is_finite())
        || ring.bbox_rte[0] > ring.bbox_rte[2]
        || ring.bbox_rte[1] > ring.bbox_rte[3]
    {
        return Err(XcfError::InvalidAnalyticRecord("XcfRingRecord.bbox_rte"));
    }
    if !ring.area_f64.is_finite() || ring.area_f64 < 0.0 {
        return Err(XcfError::InvalidAnalyticRecord("XcfRingRecord.area_f64"));
    }
    if !ring.perimeter_f64.is_finite() || ring.perimeter_f64 < 0.0 {
        return Err(XcfError::InvalidAnalyticRecord(
            "XcfRingRecord.perimeter_f64",
        ));
    }
    if !ring.centroid_rte[0].is_finite() || !ring.centroid_rte[1].is_finite() {
        return Err(XcfError::InvalidAnalyticRecord(
            "XcfRingRecord.centroid_rte",
        ));
    }
    if ring.loop_count < 1 {
        return Err(XcfError::InvalidRingLoopRange {
            start: ring.loop_start,
            count: ring.loop_count,
            total: total_rnl,
        });
    }
    let start = usize::try_from(ring.loop_start).map_err(|_| XcfError::InvalidRingLoopRange {
        start: ring.loop_start,
        count: ring.loop_count,
        total: total_rnl,
    })?;
    let count = usize::try_from(ring.loop_count).map_err(|_| XcfError::InvalidRingLoopRange {
        start: ring.loop_start,
        count: ring.loop_count,
        total: total_rnl,
    })?;
    start
        .checked_add(count)
        .ok_or(XcfError::InvalidRingLoopRange {
            start: ring.loop_start,
            count: ring.loop_count,
            total: total_rnl,
        })
}

/// Validates per-record `RNL0` fields and returns `vert_start + vert_count` for range bound verification.
pub(crate) fn validate_ring_loop_record(
    rnl: &XcfRingLoop,
    total_rnv: usize,
) -> Result<usize, XcfError> {
    if rnl.vert_count < 3 {
        return Err(XcfError::InvalidRingVertexRange {
            start: rnl.vert_start,
            count: rnl.vert_count,
            total: total_rnv,
        });
    }
    let start = usize::try_from(rnl.vert_start).map_err(|_| XcfError::InvalidRingVertexRange {
        start: rnl.vert_start,
        count: rnl.vert_count,
        total: total_rnv,
    })?;
    let count = usize::try_from(rnl.vert_count).map_err(|_| XcfError::InvalidRingVertexRange {
        start: rnl.vert_start,
        count: rnl.vert_count,
        total: total_rnv,
    })?;
    start
        .checked_add(count)
        .ok_or(XcfError::InvalidRingVertexRange {
            start: rnl.vert_start,
            count: rnl.vert_count,
            total: total_rnv,
        })
}

pub(crate) fn validate_ring_vertex_record(rnv: &XcfRingVertex) -> Result<(), XcfError> {
    if !rnv.pos_rte[0].is_finite() || !rnv.pos_rte[1].is_finite() {
        return Err(XcfError::InvalidAnalyticRecord("XcfRingVertex.pos_rte"));
    }
    Ok(())
}

/// Validates a `RAS0` inline raster entry header.
pub(crate) fn validate_inline_raster_header(hdr: &XcfInlineRasterHeader) -> Result<(), XcfError> {
    if !(RASTER_MIME_PNG..=RASTER_MIME_GIF).contains(&hdr.mime_kind) {
        return Err(XcfError::InvalidInlineRaster(
            "XcfInlineRasterHeader.mime_kind",
        ));
    }
    if hdr.flags != 0 {
        return Err(XcfError::NonZeroReservedField(
            "XcfInlineRasterHeader.flags",
        ));
    }
    if hdr.reserved != [0; 2] {
        return Err(XcfError::NonZeroReservedField(
            "XcfInlineRasterHeader.reserved",
        ));
    }
    if hdr.byte_len == 0 {
        return Err(XcfError::InvalidInlineRaster(
            "XcfInlineRasterHeader.byte_len",
        ));
    }
    Ok(())
}

/// Encodes inline raster assets into the canonical 8-byte aligned `RAS0` chunk payload.
pub fn encode_inline_rasters(rasters: &[XcfInlineRaster]) -> Result<Vec<u8>, XcfError> {
    let mut total_len = 0usize;
    for r in rasters {
        let byte_len = u32::try_from(r.bytes.len()).map_err(|_| XcfError::LengthOverflow)?;
        let hdr = XcfInlineRasterHeader {
            asset_hash64: r.asset_hash64,
            byte_len,
            mime_kind: r.mime_kind,
            flags: 0,
            reserved: [0; 2],
        };
        validate_inline_raster_header(&hdr)?;
        let entry_len = xcf_align8(
            core::mem::size_of::<XcfInlineRasterHeader>()
                .checked_add(r.bytes.len())
                .ok_or(XcfError::LengthOverflow)?,
        );
        total_len = total_len
            .checked_add(entry_len)
            .ok_or(XcfError::LengthOverflow)?;
    }
    let mut out = Vec::with_capacity(total_len);
    for r in rasters {
        let byte_len = u32::try_from(r.bytes.len()).map_err(|_| XcfError::LengthOverflow)?;
        let hdr = XcfInlineRasterHeader {
            asset_hash64: r.asset_hash64,
            byte_len,
            mime_kind: r.mime_kind,
            flags: 0,
            reserved: [0; 2],
        };
        out.extend_from_slice(bytemuck::bytes_of(&hdr));
        out.extend_from_slice(&r.bytes);
        let pad = xcf_align8(r.bytes.len()) - r.bytes.len();
        if pad > 0 {
            out.extend_from_slice(&[0u8; 8][..pad]);
        }
    }
    Ok(out)
}

/// Decodes and validates a `RAS0` chunk payload into owned inline raster entries.
pub fn decode_inline_rasters(payload: &[u8]) -> Result<Vec<XcfInlineRaster>, XcfError> {
    if !payload.len().is_multiple_of(8) {
        return Err(XcfError::InvalidInlineRaster("RAS0 payload alignment"));
    }
    let hdr_size = core::mem::size_of::<XcfInlineRasterHeader>();
    let mut offset = 0usize;
    let mut out = Vec::new();
    while offset < payload.len() {
        let hdr_end = offset
            .checked_add(hdr_size)
            .ok_or(XcfError::InvalidInlineRaster("RAS0 header overflow"))?;
        let hdr_slice = payload
            .get(offset..hdr_end)
            .ok_or(XcfError::InvalidInlineRaster("RAS0 truncated header"))?;
        let hdr: XcfInlineRasterHeader = bytemuck::pod_read_unaligned(hdr_slice);
        validate_inline_raster_header(&hdr)?;
        let byte_len = usize::try_from(hdr.byte_len).map_err(|_| XcfError::LengthOverflow)?;
        let data_end = hdr_end
            .checked_add(byte_len)
            .ok_or(XcfError::InvalidInlineRaster("RAS0 payload overflow"))?;
        let aligned_end = hdr_end
            .checked_add(xcf_align8(byte_len))
            .ok_or(XcfError::InvalidInlineRaster("RAS0 aligned overflow"))?;
        let data = payload
            .get(hdr_end..data_end)
            .ok_or(XcfError::InvalidInlineRaster("RAS0 truncated bytes"))?;
        let pad = payload
            .get(data_end..aligned_end)
            .ok_or(XcfError::InvalidInlineRaster("RAS0 truncated padding"))?;
        if pad.iter().any(|&b| b != 0) {
            return Err(XcfError::NonZeroChunkPadding {
                tag: TAG_RAS0,
                offset: data_end,
            });
        }
        out.push(XcfInlineRaster {
            asset_hash64: hdr.asset_hash64,
            mime_kind: hdr.mime_kind,
            bytes: data.to_vec(),
        });
        offset = aligned_end;
    }
    Ok(out)
}

/// Validates a single `SUBF` subframe directory entry.
pub(crate) fn validate_subframe_entry(entry: &XcfSubframeEntry) -> Result<(), XcfError> {
    if entry.flags != 0 {
        return Err(XcfError::NonZeroReservedField("XcfSubframeEntry.flags"));
    }
    if entry.subframe_kind > SUBFRAME_KIND_SEARCH_INDEX {
        return Err(XcfError::InvalidSubframeEntry(
            "XcfSubframeEntry.subframe_kind",
        ));
    }
    if entry.byte_len < core::mem::size_of::<XcfHeader>() as u32 {
        return Err(XcfError::InvalidSubframeEntry("XcfSubframeEntry.byte_len"));
    }
    if !entry.raw_len.is_multiple_of(8) {
        return Err(XcfError::UnalignedRawByteLen(entry.raw_len));
    }
    if entry.raw_len as usize > XCF_MAX_RAW_BYTES {
        return Err(XcfError::RawByteLenExceedsLimit(entry.raw_len));
    }
    if !entry.bbox_rte.iter().all(|v| v.is_finite()) {
        return Err(XcfError::InvalidSubframeEntry("XcfSubframeEntry.bbox_rte"));
    }
    Ok(())
}

/// Encodes one or more `Deflate(1)` sub-frames into a single `XcfMode::ProgressiveArchive` (`Raw(0)`)
/// container with `TAG_SUBF` at offset `32` followed immediately by `TAG_BLOB`.
pub fn encode_progressive_archive(
    subframes: &[XcfArchiveSubframeInput<'_>],
) -> Result<Vec<u8>, XcfError> {
    if subframes.is_empty() {
        return Err(XcfError::InvalidSubframeEntry(
            "ProgressiveArchive requires at least one subframe",
        ));
    }
    let header_size = core::mem::size_of::<XcfHeader>();
    let chunk_hdr_size = core::mem::size_of::<XcfChunkHeader>();
    let entry_size = core::mem::size_of::<XcfSubframeEntry>();

    let subf_payload_len = subframes
        .len()
        .checked_mul(entry_size)
        .ok_or(XcfError::LengthOverflow)?;
    let blob_payload_file_offset = header_size
        .checked_add(chunk_hdr_size)
        .and_then(|n| n.checked_add(subf_payload_len))
        .and_then(|n| n.checked_add(chunk_hdr_size))
        .ok_or(XcfError::LengthOverflow)?;

    let mut entries = Vec::with_capacity(subframes.len());
    let mut blob_rel_offset = 0usize;

    for sf in subframes {
        let hdr_slice = sf
            .frame_bytes
            .get(0..header_size)
            .ok_or(XcfError::TruncatedHeader)?;
        let sf_hdr: XcfHeader = bytemuck::pod_read_unaligned(hdr_slice);
        if sf_hdr.magic != XCF_MAGIC {
            return Err(XcfError::InvalidMagic(sf_hdr.magic));
        }
        if sf_hdr.version != XCF_PROTOCOL_VERSION {
            return Err(XcfError::UnsupportedVersion(sf_hdr.version));
        }
        let sf_comp = sf_hdr.compression()?;
        if sf_comp != XcfCompression::Deflate {
            return Err(XcfError::UnsupportedCompression(sf_comp as u8));
        }
        let byte_len = u32::try_from(sf.frame_bytes.len()).map_err(|_| XcfError::LengthOverflow)?;
        let file_offset = u64::try_from(
            blob_payload_file_offset
                .checked_add(blob_rel_offset)
                .ok_or(XcfError::LengthOverflow)?,
        )
        .map_err(|_| XcfError::LengthOverflow)?;
        let entry = XcfSubframeEntry {
            file_offset,
            byte_len,
            raw_len: sf_hdr.raw_byte_len,
            etag_xxh3: sf_hdr.checksum_xxh3,
            bbox_rte: sf.bbox_rte,
            hilbert_code: sf.hilbert_code,
            tile_id: sf.tile_id,
            subframe_kind: sf.subframe_kind,
            flags: 0,
        };
        validate_subframe_entry(&entry)?;
        entries.push(entry);

        let aligned = xcf_align8(sf.frame_bytes.len());
        blob_rel_offset = blob_rel_offset
            .checked_add(aligned)
            .ok_or(XcfError::LengthOverflow)?;
    }

    let blob_payload_len = blob_rel_offset;
    let raw_chunks_len = chunk_hdr_size
        .checked_add(subf_payload_len)
        .and_then(|n| n.checked_add(chunk_hdr_size))
        .and_then(|n| n.checked_add(blob_payload_len))
        .ok_or(XcfError::LengthOverflow)?;
    let raw_byte_len = u32::try_from(raw_chunks_len).map_err(|_| XcfError::LengthOverflow)?;
    let mode_flags = XcfHeader::pack_mode_flags(XcfMode::ProgressiveArchive, XcfCompression::Raw);
    let mut header = XcfHeader::new(mode_flags, 2, raw_byte_len, 0);

    let total_len = header_size
        .checked_add(raw_chunks_len)
        .ok_or(XcfError::LengthOverflow)?;
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&[0u8; core::mem::size_of::<XcfHeader>()]);

    push_chunk(&mut out, TAG_SUBF, bytemuck::cast_slice(&entries))?;

    let blob_chunk_hdr = XcfChunkHeader {
        tag: TAG_BLOB,
        payload_len: u32::try_from(blob_payload_len).map_err(|_| XcfError::LengthOverflow)?,
    };
    out.extend_from_slice(bytemuck::bytes_of(&blob_chunk_hdr));
    for sf in subframes {
        out.extend_from_slice(sf.frame_bytes);
        let pad = xcf_align8(sf.frame_bytes.len()) - sf.frame_bytes.len();
        if pad > 0 {
            out.extend_from_slice(&[0u8; 8][..pad]);
        }
    }
    debug_assert_eq!(out.len(), total_len);
    header.checksum_xxh3 = compute_xcf_checksum(&header, &out[header_size..]);
    out[..header_size].copy_from_slice(bytemuck::bytes_of(&header));
    Ok(out)
}

/// Parses the `TAG_SUBF` subframe directory from a prefix slice (at least `40 + subf_payload_len` bytes)
/// of an `XcfMode::ProgressiveArchive` container.
pub fn parse_progressive_archive_directory(
    prefix_bytes: &[u8],
) -> Result<(XcfHeader, Vec<XcfSubframeEntry>), XcfError> {
    let header_size = core::mem::size_of::<XcfHeader>();
    let chunk_hdr_size = core::mem::size_of::<XcfChunkHeader>();
    let header_slice = prefix_bytes
        .get(0..header_size)
        .ok_or(XcfError::TruncatedHeader)?;
    let header: XcfHeader = read_pod_unaligned(header_slice).ok_or(XcfError::TruncatedHeader)?;

    if header.magic != XCF_MAGIC {
        return Err(XcfError::InvalidMagic(header.magic));
    }
    if header.version != XCF_PROTOCOL_VERSION {
        return Err(XcfError::UnsupportedVersion(header.version));
    }
    if header.reserved != 0 {
        return Err(XcfError::NonZeroHeaderReserved(header.reserved));
    }
    let mode = header.mode()?;
    if mode != XcfMode::ProgressiveArchive {
        return Err(XcfError::UnsupportedMode(mode as u8));
    }
    let comp = header.compression()?;
    if comp != XcfCompression::Raw {
        return Err(XcfError::UnsupportedCompression(comp as u8));
    }
    if !header.raw_byte_len.is_multiple_of(8) {
        return Err(XcfError::UnalignedRawByteLen(header.raw_byte_len));
    }

    let subf_hdr_slice = prefix_bytes
        .get(header_size..header_size + chunk_hdr_size)
        .ok_or(XcfError::TruncatedChunkHeader { offset: 0 })?;
    let subf_hdr: XcfChunkHeader =
        read_pod_unaligned(subf_hdr_slice).ok_or(XcfError::TruncatedChunkHeader { offset: 0 })?;
    if subf_hdr.tag != TAG_SUBF {
        return Err(XcfError::InvalidSubframeEntry(
            "expected TAG_SUBF at offset 32",
        ));
    }

    let payload_len =
        usize::try_from(subf_hdr.payload_len).map_err(|_| XcfError::LengthOverflow)?;
    let payload_start = header_size + chunk_hdr_size;
    let payload_end = payload_start
        .checked_add(payload_len)
        .ok_or(XcfError::LengthOverflow)?;
    let payload =
        prefix_bytes
            .get(payload_start..payload_end)
            .ok_or(XcfError::TruncatedChunkPayload {
                tag: TAG_SUBF,
                offset: 0,
            })?;
    let entries = decode_pod_vec::<XcfSubframeEntry>(TAG_SUBF, payload)?;

    let total_file_len = u64::from(header_size as u32)
        .checked_add(u64::from(header.raw_byte_len))
        .ok_or(XcfError::LengthOverflow)?;
    let min_blob_offset = u64::try_from(
        payload_start
            .checked_add(xcf_align8(payload_len))
            .and_then(|n| n.checked_add(chunk_hdr_size))
            .ok_or(XcfError::LengthOverflow)?,
    )
    .map_err(|_| XcfError::LengthOverflow)?;

    for entry in &entries {
        validate_subframe_entry(entry)?;
        let end = entry
            .file_offset
            .checked_add(u64::from(entry.byte_len))
            .ok_or(XcfError::LengthOverflow)?;
        if entry.file_offset < min_blob_offset || end > total_file_len {
            return Err(XcfError::InvalidSubframeEntry(
                "XcfSubframeEntry file range out of bounds",
            ));
        }
    }
    Ok((header, entries))
}

/// Aligns a byte length upward to the nearest 8-byte boundary.
#[must_use]
pub const fn xcf_align8(len: usize) -> usize {
    (len + 7) & !7
}

/// Packs a 22-bit draw order (clamped to `MAX_DRAW_ORDER`) and 8-bit flags into `order_and_flags`.
#[must_use]
pub const fn pack_order_and_flags(draw_order: u32, flags: u8) -> u32 {
    let clamped = if draw_order > MAX_DRAW_ORDER {
        MAX_DRAW_ORDER
    } else {
        draw_order
    };
    clamped | ((flags as u32) << ORDER_FLAGS_SHIFT)
}

/// Extracts the 22-bit draw order from `order_and_flags`.
#[must_use]
pub const fn unpack_draw_order(order_and_flags: u32) -> u32 {
    order_and_flags & DRAW_ORDER_MASK
}

/// Extracts the high 8-bit render flags from `order_and_flags`.
#[must_use]
pub const fn unpack_order_flags(order_and_flags: u32) -> u8 {
    (order_and_flags >> ORDER_FLAGS_SHIFT) as u8
}

/// Reads and validates a UTF-8 string slice from a `STR0` byte pool.
pub fn read_str(pool: &[u8], off: u32, len: u32) -> Result<&str, XcfError> {
    let start =
        usize::try_from(off).map_err(|_| XcfError::InvalidStringSlice { offset: off, len })?;
    let length =
        usize::try_from(len).map_err(|_| XcfError::InvalidStringSlice { offset: off, len })?;
    let end = start
        .checked_add(length)
        .ok_or(XcfError::InvalidStringSlice { offset: off, len })?;
    let slice = pool
        .get(start..end)
        .ok_or(XcfError::InvalidStringSlice { offset: off, len })?;
    core::str::from_utf8(slice).map_err(|_| XcfError::InvalidUtf8String)
}

/// Computes the canonical streaming XXH3-64 checksum for an XCF v1 frame:
/// 32-byte header copy (with `checksum_xxh3 = 0u64`) followed by `raw_byte_len` uncompressed chunk bytes.
#[must_use]
pub fn compute_xcf_checksum(header: &XcfHeader, uncompressed_chunks: &[u8]) -> u64 {
    let mut normalized = *header;
    normalized.checksum_xxh3 = 0;
    let mut hasher = Xxh3::new();
    hasher.update(bytemuck::bytes_of(&normalized));
    hasher.update(uncompressed_chunks);
    hasher.digest()
}

/// Flat UTF-8 string pool builder for `STR0`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XcfStringPool {
    bytes: Vec<u8>,
}

impl XcfStringPool {
    #[must_use]
    pub const fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    /// Appends a UTF-8 string and returns its `(offset, byte_len)` pair.
    pub fn push(&mut self, value: &str) -> Result<(u32, u32), XcfError> {
        let off = u32::try_from(self.bytes.len()).map_err(|_| XcfError::LengthOverflow)?;
        let len = u32::try_from(value.len()).map_err(|_| XcfError::LengthOverflow)?;
        self.bytes.extend_from_slice(value.as_bytes());
        Ok((off, len))
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// Borrowed view over a single validated chunk inside an uncompressed chunk stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XcfChunkRef<'a> {
    pub tag: [u8; 4],
    pub payload: &'a [u8],
}

/// Safely reads a single `Pod` value from an arbitrarily aligned byte slice.
fn read_pod_unaligned<T: Pod>(bytes: &[u8]) -> Option<T> {
    if bytes.len() != core::mem::size_of::<T>() {
        return None;
    }
    Some(bytemuck::pod_read_unaligned(bytes))
}

/// Safely decodes a slice of `Pod` records, using zero-copy cast when aligned
/// and falling back to `pod_collect_to_vec` when the input slice is unaligned.
fn decode_pod_vec<T: Pod>(tag: [u8; 4], payload: &[u8]) -> Result<Vec<T>, XcfError> {
    let record_size = core::mem::size_of::<T>();
    if record_size == 0 || !payload.len().is_multiple_of(record_size) {
        return Err(XcfError::InvalidChunkRecordSize {
            tag,
            payload_len: payload.len(),
            record_size,
        });
    }
    if payload.is_empty() {
        return Ok(Vec::new());
    }
    if let Ok(aligned) = bytemuck::try_cast_slice::<u8, T>(payload) {
        Ok(aligned.to_vec())
    } else {
        Ok(bytemuck::pod_collect_to_vec(payload))
    }
}

/// Decodes and verifies the XCF header, optional decompression, and streaming XXH3 checksum,
/// returning the validated header and uncompressed 8-byte-aligned chunk byte stream.
pub fn decode_header_and_raw_chunks(bytes: &[u8]) -> Result<(XcfHeader, Cow<'_, [u8]>), XcfError> {
    let header_size = core::mem::size_of::<XcfHeader>();
    let header_slice = bytes.get(0..header_size).ok_or(XcfError::TruncatedHeader)?;
    let header: XcfHeader = read_pod_unaligned(header_slice).ok_or(XcfError::TruncatedHeader)?;

    if header.magic != XCF_MAGIC {
        return Err(XcfError::InvalidMagic(header.magic));
    }
    if header.version != XCF_PROTOCOL_VERSION {
        return Err(XcfError::UnsupportedVersion(header.version));
    }
    if header.reserved != 0 {
        return Err(XcfError::NonZeroHeaderReserved(header.reserved));
    }
    let mode = header.mode()?;
    let compression = header.compression()?;

    if mode == XcfMode::ProgressiveArchive && compression != XcfCompression::Raw {
        return Err(XcfError::UnsupportedCompression(compression as u8));
    }

    if !header.raw_byte_len.is_multiple_of(8) {
        return Err(XcfError::UnalignedRawByteLen(header.raw_byte_len));
    }
    let raw_len = usize::try_from(header.raw_byte_len)
        .map_err(|_| XcfError::RawByteLenExceedsLimit(header.raw_byte_len))?;
    if mode != XcfMode::ProgressiveArchive && raw_len > XCF_MAX_RAW_BYTES {
        return Err(XcfError::RawByteLenExceedsLimit(header.raw_byte_len));
    }

    let payload = &bytes[header_size..];
    let raw_chunks: Cow<'_, [u8]> = match compression {
        XcfCompression::Raw => {
            if payload.len() != raw_len {
                return Err(XcfError::PayloadLengthMismatch {
                    expected: raw_len,
                    actual: payload.len(),
                });
            }
            Cow::Borrowed(payload)
        }
        XcfCompression::Deflate => {
            let decompressed =
                miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(payload, raw_len)
                    .map_err(|_| XcfError::DecompressionFailed)?;
            if decompressed.len() != raw_len {
                return Err(XcfError::PayloadLengthMismatch {
                    expected: raw_len,
                    actual: decompressed.len(),
                });
            }
            Cow::Owned(decompressed)
        }
        XcfCompression::ZstdNativeOnly => {
            return Err(XcfError::UnsupportedCompression(
                XcfCompression::ZstdNativeOnly as u8,
            ));
        }
    };

    let actual_checksum = compute_xcf_checksum(&header, &raw_chunks);
    if actual_checksum != header.checksum_xxh3 {
        return Err(XcfError::ChecksumMismatch {
            expected: header.checksum_xxh3,
            actual: actual_checksum,
        });
    }

    Ok((header, raw_chunks))
}

/// Parses and validates all 8-byte-aligned chunks in an uncompressed chunk stream.
pub fn parse_chunks<'a>(
    raw_chunks: &'a [u8],
    expected_chunk_count: u32,
) -> Result<Vec<XcfChunkRef<'a>>, XcfError> {
    if !raw_chunks.len().is_multiple_of(8) {
        return Err(XcfError::UnalignedRawByteLen(
            u32::try_from(raw_chunks.len()).unwrap_or(u32::MAX),
        ));
    }

    let mut chunks = Vec::new();
    let mut offset = 0usize;
    let hdr_size = core::mem::size_of::<XcfChunkHeader>();

    while offset < raw_chunks.len() {
        if chunks.len() as u64 >= u64::from(expected_chunk_count) {
            return Err(XcfError::ChunkCountMismatch {
                expected: expected_chunk_count,
                actual: expected_chunk_count.saturating_add(1),
            });
        }

        let hdr_end = offset
            .checked_add(hdr_size)
            .ok_or(XcfError::TruncatedChunkHeader { offset })?;
        let hdr_bytes = raw_chunks
            .get(offset..hdr_end)
            .ok_or(XcfError::TruncatedChunkHeader { offset })?;
        let chunk_hdr: XcfChunkHeader =
            read_pod_unaligned(hdr_bytes).ok_or(XcfError::TruncatedChunkHeader { offset })?;

        let payload_len = usize::try_from(chunk_hdr.payload_len).map_err(|_| {
            XcfError::TruncatedChunkPayload {
                tag: chunk_hdr.tag,
                offset,
            }
        })?;
        let aligned_len =
            payload_len
                .checked_add(7)
                .map(|n| n & !7)
                .ok_or(XcfError::TruncatedChunkPayload {
                    tag: chunk_hdr.tag,
                    offset,
                })?;
        let payload_end =
            hdr_end
                .checked_add(payload_len)
                .ok_or(XcfError::TruncatedChunkPayload {
                    tag: chunk_hdr.tag,
                    offset,
                })?;
        let next_offset =
            hdr_end
                .checked_add(aligned_len)
                .ok_or(XcfError::TruncatedChunkPayload {
                    tag: chunk_hdr.tag,
                    offset,
                })?;

        let payload =
            raw_chunks
                .get(hdr_end..payload_end)
                .ok_or(XcfError::TruncatedChunkPayload {
                    tag: chunk_hdr.tag,
                    offset,
                })?;
        let padding =
            raw_chunks
                .get(payload_end..next_offset)
                .ok_or(XcfError::TruncatedChunkPayload {
                    tag: chunk_hdr.tag,
                    offset,
                })?;

        if padding.iter().any(|&b| b != 0) {
            return Err(XcfError::NonZeroChunkPadding {
                tag: chunk_hdr.tag,
                offset: payload_end,
            });
        }

        chunks.push(XcfChunkRef {
            tag: chunk_hdr.tag,
            payload,
        });
        offset = next_offset;
    }

    let actual_count = u32::try_from(chunks.len()).map_err(|_| XcfError::LengthOverflow)?;
    if actual_count != expected_chunk_count {
        return Err(XcfError::ChunkCountMismatch {
            expected: expected_chunk_count,
            actual: actual_count,
        });
    }

    Ok(chunks)
}

/// Optional analytic geometry and logical snap chunks paired with an `XcfScene`.
/// Kept separate from `XcfScene`'s frozen 14 visual/metadata fields for zero-breakage compatibility.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct XcfAnalyticChunks {
    pub arcs: Vec<XcfArcRecord>,
    pub segs: Vec<XcfSnapSegRecord>,
    pub rings: Vec<XcfRingRecord>,
    pub ring_loops: Vec<XcfRingLoop>,
    pub ring_verts: Vec<XcfRingVertex>,
}

impl XcfAnalyticChunks {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.arcs.is_empty()
            && self.segs.is_empty()
            && self.rings.is_empty()
            && self.ring_loops.is_empty()
            && self.ring_verts.is_empty()
    }

    pub fn validate_for_mode(&self, mode: XcfMode) -> Result<(), XcfError> {
        let present_tags: &[(bool, [u8; 4])] = &[
            (!self.arcs.is_empty(), TAG_ARC0),
            (!self.segs.is_empty(), TAG_SEG0),
            (!self.rings.is_empty(), TAG_RNG0),
            (!self.ring_loops.is_empty(), TAG_RNL0),
            (!self.ring_verts.is_empty(), TAG_RNV0),
        ];
        for &(present, tag) in present_tags {
            if present && !is_chunk_allowed_for_mode(mode, tag) {
                return Err(XcfError::DisallowedChunkForMode {
                    mode: mode as u8,
                    tag,
                });
            }
        }
        self.validate_invariants()
    }

    pub fn validate_invariants(&self) -> Result<(), XcfError> {
        for arc in &self.arcs {
            validate_arc_record(arc)?;
        }
        for seg in &self.segs {
            validate_seg_record(seg)?;
        }
        let rnl_count = self.ring_loops.len();
        let rnv_count = self.ring_verts.len();
        for ring in &self.rings {
            let end = validate_ring_record(ring, rnl_count)?;
            if end > rnl_count {
                return Err(XcfError::InvalidRingLoopRange {
                    start: ring.loop_start,
                    count: ring.loop_count,
                    total: rnl_count,
                });
            }
        }
        for rnl in &self.ring_loops {
            let end = validate_ring_loop_record(rnl, rnv_count)?;
            if end > rnv_count {
                return Err(XcfError::InvalidRingVertexRange {
                    start: rnl.vert_start,
                    count: rnl.vert_count,
                    total: rnv_count,
                });
            }
        }
        for rnv in &self.ring_verts {
            validate_ring_vertex_record(rnv)?;
        }
        Ok(())
    }
}

/// Optional standalone self-contained metadata & inline raster chunks (`LAYM`, `RAS0`) paired with an `XcfScene`.
/// Kept separate from `XcfScene`'s frozen 14 fields for zero-breakage compatibility.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XcfStandaloneExtras {
    pub layout_meta: Vec<XcfLayoutMetaRecord>,
    pub inline_rasters: Vec<XcfInlineRaster>,
}

impl XcfStandaloneExtras {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.layout_meta.is_empty() && self.inline_rasters.is_empty()
    }

    pub fn validate_for_scene(&self, scene: &XcfScene, mode: XcfMode) -> Result<(), XcfError> {
        if !self.layout_meta.is_empty() {
            if !is_chunk_allowed_for_mode(mode, TAG_LAYM) {
                return Err(XcfError::DisallowedChunkForMode {
                    mode: mode as u8,
                    tag: TAG_LAYM,
                });
            }
            if self.layout_meta.len() != scene.layouts.len() {
                return Err(XcfError::InvalidChunkRecordSize {
                    tag: TAG_LAYM,
                    payload_len: self.layout_meta.len()
                        * core::mem::size_of::<XcfLayoutMetaRecord>(),
                    record_size: core::mem::size_of::<XcfLayoutMetaRecord>(),
                });
            }
            for meta in &self.layout_meta {
                let _ = read_str(&scene.strings, meta.global_name_off, meta.global_name_len)?;
            }
        }
        if !self.inline_rasters.is_empty() {
            if !is_chunk_allowed_for_mode(mode, TAG_RAS0) {
                return Err(XcfError::DisallowedChunkForMode {
                    mode: mode as u8,
                    tag: TAG_RAS0,
                });
            }
            for r in &self.inline_rasters {
                let byte_len =
                    u32::try_from(r.bytes.len()).map_err(|_| XcfError::LengthOverflow)?;
                let hdr = XcfInlineRasterHeader {
                    asset_hash64: r.asset_hash64,
                    byte_len,
                    mime_kind: r.mime_kind,
                    flags: 0,
                    reserved: [0; 2],
                };
                validate_inline_raster_header(&hdr)?;
            }
        }
        Ok(())
    }
}

/// Complete owned XCF v1 scene representation for encoding and decoding.
#[derive(Clone, Debug, PartialEq)]
pub struct XcfScene {
    pub head: XcfSceneHead,
    pub strings: Vec<u8>,
    pub layouts: Vec<XcfLayoutEntry>,
    pub layers: Vec<XcfLayerRecord>,
    pub viewports: Vec<XcfViewportRecord>,
    pub clip_verts: Vec<XcfClipVertex>,
    pub lines: Vec<XcfLineRecord>,
    pub tris: Vec<XcfTriRecord>,
    pub texts: Vec<XcfTextRecord>,
    pub entities: Vec<XcfEntityRecord>,
    pub images: Vec<XcfImageRecord>,
    pub tiles: Vec<XcfTileEntry>,
    pub search_runs: Vec<XcfSearchRun>,
    pub char_boxes: Vec<XcfCharBox>,
}

fn push_chunk(buf: &mut Vec<u8>, tag: [u8; 4], payload: &[u8]) -> Result<(), XcfError> {
    let payload_len = u32::try_from(payload.len()).map_err(|_| XcfError::LengthOverflow)?;
    let chunk_hdr = XcfChunkHeader { tag, payload_len };
    buf.extend_from_slice(bytemuck::bytes_of(&chunk_hdr));
    buf.extend_from_slice(payload);
    let pad = xcf_align8(payload.len()) - payload.len();
    if pad > 0 {
        buf.extend_from_slice(&[0u8; 8][..pad]);
    }
    Ok(())
}

impl XcfScene {
    /// Creates an empty 2D model-space scene with default header fields.
    #[must_use]
    pub fn empty_model() -> Self {
        Self {
            head: XcfSceneHead {
                wcs_extents: [0.0, 0.0, 0.0, 0.0],
                origin_f64: [0.0, 0.0],
                ltscale: 1.0,
                ins_units: 4, // Millimeters
                measurement: 1,
                layout_kind: 0,
                psltscale: 1,
                bg_hint: 0,
                reserved: [0; 6],
            },
            strings: Vec::new(),
            layouts: Vec::new(),
            layers: Vec::new(),
            viewports: Vec::new(),
            clip_verts: Vec::new(),
            lines: Vec::new(),
            tris: Vec::new(),
            texts: Vec::new(),
            entities: Vec::new(),
            images: Vec::new(),
            tiles: Vec::new(),
            search_runs: Vec::new(),
            char_boxes: Vec::new(),
        }
    }

    /// Encodes the scene into an XCF v1 binary frame with 8-byte aligned chunks and streaming XXH3 checksum.
    pub fn encode(&self, mode: XcfMode, compression: XcfCompression) -> Result<Vec<u8>, XcfError> {
        self.encode_with_analytic(&XcfAnalyticChunks::default(), mode, compression)
    }

    fn encoded_chunk_slices<'a>(
        &'a self,
        analytic: &'a XcfAnalyticChunks,
        layout_meta: &'a [XcfLayoutMetaRecord],
        ras0_payload: &'a [u8],
    ) -> [([u8; 4], &'a [u8]); 21] {
        // Core geometry chunks first; optional [RAS0, SRH0, CHR0] placed at tail.
        [
            (TAG_HEAD, bytemuck::bytes_of(&self.head)),
            (TAG_STR0, &self.strings),
            (TAG_LAY0, bytemuck::cast_slice(&self.layouts)),
            (TAG_LAYM, bytemuck::cast_slice(layout_meta)),
            (TAG_LYR0, bytemuck::cast_slice(&self.layers)),
            (TAG_VPT0, bytemuck::cast_slice(&self.viewports)),
            (TAG_VPC0, bytemuck::cast_slice(&self.clip_verts)),
            (TAG_IMG0, bytemuck::cast_slice(&self.images)),
            (TAG_TIL0, bytemuck::cast_slice(&self.tiles)),
            (TAG_LIN0, bytemuck::cast_slice(&self.lines)),
            (TAG_TRI0, bytemuck::cast_slice(&self.tris)),
            (TAG_TXT0, bytemuck::cast_slice(&self.texts)),
            (TAG_ENT0, bytemuck::cast_slice(&self.entities)),
            (TAG_ARC0, bytemuck::cast_slice(&analytic.arcs)),
            (TAG_SEG0, bytemuck::cast_slice(&analytic.segs)),
            (TAG_RNG0, bytemuck::cast_slice(&analytic.rings)),
            (TAG_RNL0, bytemuck::cast_slice(&analytic.ring_loops)),
            (TAG_RNV0, bytemuck::cast_slice(&analytic.ring_verts)),
            (TAG_RAS0, ras0_payload),
            (TAG_SRH0, bytemuck::cast_slice(&self.search_runs)),
            (TAG_CHR0, bytemuck::cast_slice(&self.char_boxes)),
        ]
    }

    /// Precomputes the exact `(chunk_count, aligned_raw_byte_len)` for all emitted chunks,
    /// enforcing per-chunk `u32` payload bounds and `XCF_MAX_RAW_BYTES` prior to allocation.
    pub fn measure_encoded_chunks(
        &self,
        analytic: &XcfAnalyticChunks,
    ) -> Result<(u32, usize), XcfError> {
        self.measure_encoded_chunks_with_extras(analytic, &[], &[])
    }

    fn measure_encoded_chunks_with_extras(
        &self,
        analytic: &XcfAnalyticChunks,
        layout_meta: &[XcfLayoutMetaRecord],
        ras0_payload: &[u8],
    ) -> Result<(u32, usize), XcfError> {
        let chunks = self.encoded_chunk_slices(analytic, layout_meta, ras0_payload);
        let mut chunk_count = 0u32;
        let mut raw_len = 0usize;
        let chunk_hdr_len = core::mem::size_of::<XcfChunkHeader>();

        for (idx, &(_tag, payload)) in chunks.iter().enumerate() {
            if idx > 0 && payload.is_empty() {
                continue;
            }
            let _ = u32::try_from(payload.len()).map_err(|_| XcfError::LengthOverflow)?;
            let padded = xcf_align8(payload.len());
            let entry_len = chunk_hdr_len
                .checked_add(padded)
                .ok_or(XcfError::LengthOverflow)?;
            raw_len = raw_len
                .checked_add(entry_len)
                .ok_or(XcfError::LengthOverflow)?;
            chunk_count = chunk_count.checked_add(1).ok_or(XcfError::LengthOverflow)?;
        }

        if raw_len > XCF_MAX_RAW_BYTES {
            return Err(XcfError::RawByteLenExceedsLimit(
                u32::try_from(raw_len).unwrap_or(u32::MAX),
            ));
        }
        Ok((chunk_count, raw_len))
    }

    fn write_encoded_chunks(
        &self,
        analytic: &XcfAnalyticChunks,
        layout_meta: &[XcfLayoutMetaRecord],
        ras0_payload: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<(), XcfError> {
        let chunks = self.encoded_chunk_slices(analytic, layout_meta, ras0_payload);
        for (idx, &(tag, payload)) in chunks.iter().enumerate() {
            if idx > 0 && payload.is_empty() {
                continue;
            }
            push_chunk(out, tag, payload)?;
        }
        Ok(())
    }

    /// Encodes the scene together with optional analytic geometry chunks (`ARC0`, `SEG0`, `RNG0`, `RNL0`, `RNV0`).
    pub fn encode_with_analytic(
        &self,
        analytic: &XcfAnalyticChunks,
        mode: XcfMode,
        compression: XcfCompression,
    ) -> Result<Vec<u8>, XcfError> {
        self.encode_with_extras(analytic, &XcfStandaloneExtras::default(), mode, compression)
    }

    /// Encodes the scene together with analytic chunks and standalone extras (`LAYM`, `RAS0`).
    pub fn encode_with_extras(
        &self,
        analytic: &XcfAnalyticChunks,
        extras: &XcfStandaloneExtras,
        mode: XcfMode,
        compression: XcfCompression,
    ) -> Result<Vec<u8>, XcfError> {
        if mode == XcfMode::ProgressiveArchive {
            return Err(XcfError::UnsupportedMode(mode as u8));
        }
        self.validate_invariants_for_mode(mode)?;
        analytic.validate_for_mode(mode)?;
        extras.validate_for_scene(self, mode)?;

        let ras0_payload = if extras.inline_rasters.is_empty() {
            Vec::new()
        } else {
            encode_inline_rasters(&extras.inline_rasters)?
        };
        let (chunk_count, raw_len) =
            self.measure_encoded_chunks_with_extras(analytic, &extras.layout_meta, &ras0_payload)?;
        let raw_byte_len = u32::try_from(raw_len).map_err(|_| XcfError::LengthOverflow)?;
        let mode_flags = XcfHeader::pack_mode_flags(mode, compression);
        let mut header = XcfHeader::new(mode_flags, chunk_count, raw_byte_len, 0);

        match compression {
            XcfCompression::Raw => {
                let hdr_len = core::mem::size_of::<XcfHeader>();
                let total_len = hdr_len
                    .checked_add(raw_len)
                    .ok_or(XcfError::LengthOverflow)?;
                let mut frame = Vec::with_capacity(total_len);
                frame.extend_from_slice(&[0u8; core::mem::size_of::<XcfHeader>()]);
                self.write_encoded_chunks(
                    analytic,
                    &extras.layout_meta,
                    &ras0_payload,
                    &mut frame,
                )?;
                debug_assert_eq!(frame.len(), total_len);
                header.checksum_xxh3 = compute_xcf_checksum(&header, &frame[hdr_len..]);
                frame[..hdr_len].copy_from_slice(bytemuck::bytes_of(&header));
                Ok(frame)
            }
            XcfCompression::Deflate => {
                let mut raw_chunks = Vec::with_capacity(raw_len);
                self.write_encoded_chunks(
                    analytic,
                    &extras.layout_meta,
                    &ras0_payload,
                    &mut raw_chunks,
                )?;
                debug_assert_eq!(raw_chunks.len(), raw_len);
                header.checksum_xxh3 = compute_xcf_checksum(&header, &raw_chunks);
                let body = miniz_oxide::deflate::compress_to_vec_zlib(&raw_chunks, 6);
                let mut frame = Vec::with_capacity(core::mem::size_of::<XcfHeader>() + body.len());
                frame.extend_from_slice(bytemuck::bytes_of(&header));
                frame.extend_from_slice(&body);
                Ok(frame)
            }
            XcfCompression::ZstdNativeOnly => Err(XcfError::UnsupportedCompression(
                XcfCompression::ZstdNativeOnly as u8,
            )),
        }
    }

    /// Decodes an XCF v1 binary frame from arbitrarily aligned bytes, verifying header,
    /// checksum, chunk alignment, padding bytes, string pool bounds, reserved fields,
    /// and all analytic geometry chunks (`ARC0`, `SEG0`, `RNG0`, `RNL0`, `RNV0`).
    pub fn decode(bytes: &[u8]) -> Result<(XcfHeader, Self), XcfError> {
        let (header, scene, _analytic, _extras) = Self::decode_with_extras(bytes)?;
        Ok((header, scene))
    }

    /// Decodes an XCF v1 binary frame returning both `XcfScene` and `XcfAnalyticChunks`.
    pub fn decode_with_analytic(
        bytes: &[u8],
    ) -> Result<(XcfHeader, Self, XcfAnalyticChunks), XcfError> {
        let (header, scene, analytic, _extras) = Self::decode_with_extras(bytes)?;
        Ok((header, scene, analytic))
    }

    /// Decodes an XCF v1 binary frame returning `XcfScene`, `XcfAnalyticChunks`, and `XcfStandaloneExtras`.
    pub fn decode_with_extras(
        bytes: &[u8],
    ) -> Result<(XcfHeader, Self, XcfAnalyticChunks, XcfStandaloneExtras), XcfError> {
        let (header, raw_chunks) = decode_header_and_raw_chunks(bytes)?;
        let mode = header.mode()?;
        let chunks = parse_chunks(&raw_chunks, header.chunk_count)?;

        let mut head: Option<XcfSceneHead> = None;
        let mut strings: Option<Vec<u8>> = None;
        let mut layouts = Vec::new();
        let mut layout_meta = Vec::new();
        let mut layers = Vec::new();
        let mut viewports = Vec::new();
        let mut clip_verts = Vec::new();
        let mut lines = Vec::new();
        let mut tris = Vec::new();
        let mut texts = Vec::new();
        let mut entities = Vec::new();
        let mut images = Vec::new();
        let mut inline_rasters = Vec::new();
        let mut tiles = Vec::new();
        let mut search_runs = Vec::new();
        let mut char_boxes = Vec::new();
        let mut arcs = Vec::new();
        let mut segs = Vec::new();
        let mut rings = Vec::new();
        let mut ring_loops = Vec::new();
        let mut ring_verts = Vec::new();

        for chunk in chunks {
            if !is_chunk_allowed_for_mode(mode, chunk.tag) {
                return Err(XcfError::DisallowedChunkForMode {
                    mode: mode as u8,
                    tag: chunk.tag,
                });
            }
            match chunk.tag {
                TAG_HEAD => {
                    if head.is_some() {
                        return Err(XcfError::DuplicateSingletonChunk(TAG_HEAD));
                    }
                    let rec = read_pod_unaligned::<XcfSceneHead>(chunk.payload).ok_or(
                        XcfError::InvalidChunkRecordSize {
                            tag: TAG_HEAD,
                            payload_len: chunk.payload.len(),
                            record_size: core::mem::size_of::<XcfSceneHead>(),
                        },
                    )?;
                    head = Some(rec);
                }
                TAG_STR0 => {
                    if strings.is_some() {
                        return Err(XcfError::DuplicateSingletonChunk(TAG_STR0));
                    }
                    strings = Some(chunk.payload.to_vec());
                }
                TAG_LAY0 => {
                    layouts.extend(decode_pod_vec::<XcfLayoutEntry>(TAG_LAY0, chunk.payload)?);
                }
                TAG_LAYM => {
                    layout_meta.extend(decode_pod_vec::<XcfLayoutMetaRecord>(
                        TAG_LAYM,
                        chunk.payload,
                    )?);
                }
                TAG_LYR0 => {
                    layers.extend(decode_pod_vec::<XcfLayerRecord>(TAG_LYR0, chunk.payload)?);
                }
                TAG_VPT0 => {
                    viewports.extend(decode_pod_vec::<XcfViewportRecord>(
                        TAG_VPT0,
                        chunk.payload,
                    )?);
                }
                TAG_VPC0 => {
                    clip_verts.extend(decode_pod_vec::<XcfClipVertex>(TAG_VPC0, chunk.payload)?);
                }
                TAG_LIN0 => {
                    lines.extend(decode_pod_vec::<XcfLineRecord>(TAG_LIN0, chunk.payload)?);
                }
                TAG_TRI0 => {
                    tris.extend(decode_pod_vec::<XcfTriRecord>(TAG_TRI0, chunk.payload)?);
                }
                TAG_TXT0 => {
                    texts.extend(decode_pod_vec::<XcfTextRecord>(TAG_TXT0, chunk.payload)?);
                }
                TAG_ENT0 => {
                    entities.extend(decode_pod_vec::<XcfEntityRecord>(TAG_ENT0, chunk.payload)?);
                }
                TAG_IMG0 => {
                    images.extend(decode_pod_vec::<XcfImageRecord>(TAG_IMG0, chunk.payload)?);
                }
                TAG_RAS0 => {
                    inline_rasters.extend(decode_inline_rasters(chunk.payload)?);
                }
                TAG_TIL0 => {
                    tiles.extend(decode_pod_vec::<XcfTileEntry>(TAG_TIL0, chunk.payload)?);
                }
                TAG_SRH0 => {
                    search_runs.extend(decode_pod_vec::<XcfSearchRun>(TAG_SRH0, chunk.payload)?);
                }
                TAG_CHR0 => {
                    char_boxes.extend(decode_pod_vec::<XcfCharBox>(TAG_CHR0, chunk.payload)?);
                }
                TAG_ARC0 => {
                    arcs.extend(decode_pod_vec::<XcfArcRecord>(TAG_ARC0, chunk.payload)?);
                }
                TAG_SEG0 => {
                    segs.extend(decode_pod_vec::<XcfSnapSegRecord>(TAG_SEG0, chunk.payload)?);
                }
                TAG_RNG0 => {
                    rings.extend(decode_pod_vec::<XcfRingRecord>(TAG_RNG0, chunk.payload)?);
                }
                TAG_RNL0 => {
                    ring_loops.extend(decode_pod_vec::<XcfRingLoop>(TAG_RNL0, chunk.payload)?);
                }
                TAG_RNV0 => {
                    ring_verts.extend(decode_pod_vec::<XcfRingVertex>(TAG_RNV0, chunk.payload)?);
                }
                _ => {
                    // Forward-compatible: unknown chunk tags with valid alignment and zero padding are skipped.
                }
            }
        }

        let scene = Self {
            head: head.ok_or(XcfError::MissingHeadChunk)?,
            strings: strings.unwrap_or_default(),
            layouts,
            layers,
            viewports,
            clip_verts,
            lines,
            tris,
            texts,
            entities,
            images,
            tiles,
            search_runs,
            char_boxes,
        };
        let analytic = XcfAnalyticChunks {
            arcs,
            segs,
            rings,
            ring_loops,
            ring_verts,
        };
        let extras = XcfStandaloneExtras {
            layout_meta,
            inline_rasters,
        };
        scene.validate_invariants_for_mode(mode)?;
        analytic.validate_for_mode(mode)?;
        extras.validate_for_scene(&scene, mode)?;
        Ok((header, scene, analytic, extras))
    }

    fn validate_invariants_for_mode(&self, mode: XcfMode) -> Result<(), XcfError> {
        let present_tags: &[(bool, [u8; 4])] = &[
            (!self.layouts.is_empty(), TAG_LAY0),
            (!self.layers.is_empty(), TAG_LYR0),
            (!self.viewports.is_empty(), TAG_VPT0),
            (!self.clip_verts.is_empty(), TAG_VPC0),
            (!self.images.is_empty(), TAG_IMG0),
            (!self.tiles.is_empty(), TAG_TIL0),
            (!self.lines.is_empty(), TAG_LIN0),
            (!self.tris.is_empty(), TAG_TRI0),
            (!self.texts.is_empty(), TAG_TXT0),
            (!self.entities.is_empty(), TAG_ENT0),
            (!self.search_runs.is_empty(), TAG_SRH0),
            (!self.char_boxes.is_empty(), TAG_CHR0),
        ];
        for &(present, tag) in present_tags {
            if present && !is_chunk_allowed_for_mode(mode, tag) {
                return Err(XcfError::DisallowedChunkForMode {
                    mode: mode as u8,
                    tag,
                });
            }
        }
        self.validate_invariants()
    }

    pub fn validate_invariants(&self) -> Result<(), XcfError> {
        if self.head.reserved[2..6] != [0; 4] {
            return Err(XcfError::NonZeroReservedField("XcfSceneHead.reserved"));
        }
        for lay in &self.layouts {
            if (lay.flags & !LAYOUT_FLAG_KNOWN_MASK) != 0 {
                return Err(XcfError::NonZeroReservedField("XcfLayoutEntry.flags"));
            }
            let _ = read_str(&self.strings, lay.name_off, lay.name_len)?;
        }
        for lyr in &self.layers {
            if lyr.reserved != [0; 2] {
                return Err(XcfError::NonZeroReservedField("XcfLayerRecord.reserved"));
            }
            let _ = read_str(&self.strings, lyr.name_off, lyr.name_len)?;
        }
        for vpt in &self.viewports {
            if vpt.reserved != [0; 6] {
                return Err(XcfError::NonZeroReservedField("XcfViewportRecord.reserved"));
            }
            let start = usize::try_from(vpt.clip_vert_start).map_err(|_| {
                XcfError::InvalidClipVertexRange {
                    start: vpt.clip_vert_start,
                    count: vpt.clip_vert_count,
                    total: self.clip_verts.len(),
                }
            })?;
            let count = usize::try_from(vpt.clip_vert_count).map_err(|_| {
                XcfError::InvalidClipVertexRange {
                    start: vpt.clip_vert_start,
                    count: vpt.clip_vert_count,
                    total: self.clip_verts.len(),
                }
            })?;
            let end = start
                .checked_add(count)
                .ok_or(XcfError::InvalidClipVertexRange {
                    start: vpt.clip_vert_start,
                    count: vpt.clip_vert_count,
                    total: self.clip_verts.len(),
                })?;
            if end > self.clip_verts.len() {
                return Err(XcfError::InvalidClipVertexRange {
                    start: vpt.clip_vert_start,
                    count: vpt.clip_vert_count,
                    total: self.clip_verts.len(),
                });
            }
        }
        for img in &self.images {
            if (img.order_and_flags & ORDER_RESERVED_MASK) != 0 {
                return Err(XcfError::NonZeroReservedField(
                    "XcfImageRecord.order_and_flags[22..24]",
                ));
            }
            let _ = read_str(&self.strings, img.name_off, img.name_len)?;
            if img.clip_vert_count != 0 && img.clip_vert_count < 3 {
                return Err(XcfError::InvalidClipVertexRange {
                    start: img.clip_vert_start,
                    count: img.clip_vert_count,
                    total: self.clip_verts.len(),
                });
            }
            let start = usize::try_from(img.clip_vert_start).map_err(|_| {
                XcfError::InvalidClipVertexRange {
                    start: img.clip_vert_start,
                    count: img.clip_vert_count,
                    total: self.clip_verts.len(),
                }
            })?;
            let count = usize::try_from(img.clip_vert_count).map_err(|_| {
                XcfError::InvalidClipVertexRange {
                    start: img.clip_vert_start,
                    count: img.clip_vert_count,
                    total: self.clip_verts.len(),
                }
            })?;
            let end = start
                .checked_add(count)
                .ok_or(XcfError::InvalidClipVertexRange {
                    start: img.clip_vert_start,
                    count: img.clip_vert_count,
                    total: self.clip_verts.len(),
                })?;
            if end > self.clip_verts.len() {
                return Err(XcfError::InvalidClipVertexRange {
                    start: img.clip_vert_start,
                    count: img.clip_vert_count,
                    total: self.clip_verts.len(),
                });
            }
        }
        for tile in &self.tiles {
            if tile.reserved != [0; 2] {
                return Err(XcfError::NonZeroReservedField("XcfTileEntry.reserved"));
            }
        }
        for line in &self.lines {
            if (line.order_and_flags & ORDER_RESERVED_MASK) != 0 {
                return Err(XcfError::NonZeroReservedField(
                    "XcfLineRecord.order_and_flags[22..24]",
                ));
            }
        }
        for tri in &self.tris {
            if tri.reserved != 0 {
                return Err(XcfError::NonZeroReservedField("XcfTriRecord.reserved"));
            }
            if (tri.order_and_flags & ORDER_RESERVED_MASK) != 0 {
                return Err(XcfError::NonZeroReservedField(
                    "XcfTriRecord.order_and_flags[22..24]",
                ));
            }
        }
        for txt in &self.texts {
            if (txt.order_and_flags & ORDER_RESERVED_MASK) != 0 {
                return Err(XcfError::NonZeroReservedField(
                    "XcfTextRecord.order_and_flags[22..24]",
                ));
            }
            let _ = read_str(&self.strings, txt.text_off, txt.text_len)?;
            let _ = read_str(&self.strings, txt.font_off, txt.font_len)?;
        }
        let mut total_srh_bytes: usize = 0;
        for srh in &self.search_runs {
            total_srh_bytes = total_srh_bytes
                .checked_add(srh.text_len as usize)
                .ok_or(XcfError::LengthOverflow)?;
            if total_srh_bytes > MAX_SEARCH_SCAN_BYTES {
                return Err(XcfError::LengthOverflow);
            }
        }
        for srh in &self.search_runs {
            let text = read_str(&self.strings, srh.text_off, srh.text_len)?;
            let actual_chars = text.chars().count();
            if actual_chars != srh.chr_count as usize {
                return Err(XcfError::SearchCharCountMismatch {
                    expected: srh.chr_count,
                    actual: actual_chars,
                });
            }
            let start =
                usize::try_from(srh.chr_start).map_err(|_| XcfError::InvalidCharBoxRange {
                    start: srh.chr_start,
                    count: srh.chr_count,
                    total: self.char_boxes.len(),
                })?;
            let count =
                usize::try_from(srh.chr_count).map_err(|_| XcfError::InvalidCharBoxRange {
                    start: srh.chr_start,
                    count: srh.chr_count,
                    total: self.char_boxes.len(),
                })?;
            let end = start
                .checked_add(count)
                .ok_or(XcfError::InvalidCharBoxRange {
                    start: srh.chr_start,
                    count: srh.chr_count,
                    total: self.char_boxes.len(),
                })?;
            if end > self.char_boxes.len() {
                return Err(XcfError::InvalidCharBoxRange {
                    start: srh.chr_start,
                    count: srh.chr_count,
                    total: self.char_boxes.len(),
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{align_of, offset_of, size_of};
    use proptest::prelude::*;

    #[test]
    fn exact_zero_padding_struct_layouts_match_v3_spec() {
        // XcfHeader (32 B / 8)
        assert_eq!(size_of::<XcfHeader>(), 32);
        assert_eq!(align_of::<XcfHeader>(), 8);
        assert_eq!(offset_of!(XcfHeader, magic), 0);
        assert_eq!(offset_of!(XcfHeader, version), 4);
        assert_eq!(offset_of!(XcfHeader, mode_flags), 6);
        assert_eq!(offset_of!(XcfHeader, chunk_count), 8);
        assert_eq!(offset_of!(XcfHeader, raw_byte_len), 12);
        assert_eq!(offset_of!(XcfHeader, checksum_xxh3), 16);
        assert_eq!(offset_of!(XcfHeader, reserved), 24);

        // XcfChunkHeader (8 B / 4)
        assert_eq!(size_of::<XcfChunkHeader>(), 8);
        assert_eq!(align_of::<XcfChunkHeader>(), 4);
        assert_eq!(offset_of!(XcfChunkHeader, tag), 0);
        assert_eq!(offset_of!(XcfChunkHeader, payload_len), 4);

        // XcfSceneHead (64 B / 8)
        assert_eq!(size_of::<XcfSceneHead>(), 64);
        assert_eq!(align_of::<XcfSceneHead>(), 8);
        assert_eq!(offset_of!(XcfSceneHead, wcs_extents), 0);
        assert_eq!(offset_of!(XcfSceneHead, origin_f64), 32);
        assert_eq!(offset_of!(XcfSceneHead, ltscale), 48);
        assert_eq!(offset_of!(XcfSceneHead, ins_units), 52);
        assert_eq!(offset_of!(XcfSceneHead, measurement), 54);
        assert_eq!(offset_of!(XcfSceneHead, layout_kind), 55);
        assert_eq!(offset_of!(XcfSceneHead, psltscale), 56);
        assert_eq!(offset_of!(XcfSceneHead, bg_hint), 57);
        assert_eq!(offset_of!(XcfSceneHead, reserved), 58);

        // XcfLayoutEntry (48 B / 8)
        assert_eq!(size_of::<XcfLayoutEntry>(), 48);
        assert_eq!(align_of::<XcfLayoutEntry>(), 8);
        assert_eq!(offset_of!(XcfLayoutEntry, extents_f64), 0);
        assert_eq!(offset_of!(XcfLayoutEntry, name_off), 32);
        assert_eq!(offset_of!(XcfLayoutEntry, name_len), 36);
        assert_eq!(offset_of!(XcfLayoutEntry, prim_count), 40);
        assert_eq!(offset_of!(XcfLayoutEntry, layout_id), 44);
        assert_eq!(offset_of!(XcfLayoutEntry, is_paper), 46);
        assert_eq!(offset_of!(XcfLayoutEntry, flags), 47);

        // XcfLayerRecord (24 B / 4)
        assert_eq!(size_of::<XcfLayerRecord>(), 24);
        assert_eq!(align_of::<XcfLayerRecord>(), 4);
        assert_eq!(offset_of!(XcfLayerRecord, name_off), 0);
        assert_eq!(offset_of!(XcfLayerRecord, name_len), 4);
        assert_eq!(offset_of!(XcfLayerRecord, prim_count), 8);
        assert_eq!(offset_of!(XcfLayerRecord, rgba), 12);
        assert_eq!(offset_of!(XcfLayerRecord, layer_id), 16);
        assert_eq!(offset_of!(XcfLayerRecord, flags), 18);
        assert_eq!(offset_of!(XcfLayerRecord, default_lwt_01mm), 20);
        assert_eq!(offset_of!(XcfLayerRecord, aci_index), 21);
        assert_eq!(offset_of!(XcfLayerRecord, reserved), 22);

        // XcfViewportRecord (112 B / 8)
        assert_eq!(size_of::<XcfViewportRecord>(), 112);
        assert_eq!(align_of::<XcfViewportRecord>(), 8);
        assert_eq!(offset_of!(XcfViewportRecord, model_target_f64), 0);
        assert_eq!(offset_of!(XcfViewportRecord, view_dir_f64), 24);
        assert_eq!(offset_of!(XcfViewportRecord, view_center_dcs), 48);
        assert_eq!(offset_of!(XcfViewportRecord, view_twist_rad), 64);
        assert_eq!(offset_of!(XcfViewportRecord, scale_f64), 72);
        assert_eq!(offset_of!(XcfViewportRecord, paper_center_rte), 80);
        assert_eq!(offset_of!(XcfViewportRecord, paper_size), 88);
        assert_eq!(offset_of!(XcfViewportRecord, clip_vert_start), 96);
        assert_eq!(offset_of!(XcfViewportRecord, clip_vert_count), 100);
        assert_eq!(offset_of!(XcfViewportRecord, viewport_id), 104);
        assert_eq!(offset_of!(XcfViewportRecord, flags), 105);
        assert_eq!(offset_of!(XcfViewportRecord, reserved), 106);

        // VPC0 (8 B / 4)
        assert_eq!(size_of::<XcfClipVertex>(), 8);
        assert_eq!(align_of::<XcfClipVertex>(), 4);

        // XcfLineRecord (32 B / 4)
        assert_eq!(size_of::<XcfLineRecord>(), 32);
        assert_eq!(align_of::<XcfLineRecord>(), 4);
        assert_eq!(offset_of!(XcfLineRecord, p0), 0);
        assert_eq!(offset_of!(XcfLineRecord, p1), 8);
        assert_eq!(offset_of!(XcfLineRecord, rgba), 16);
        assert_eq!(offset_of!(XcfLineRecord, layer_id), 20);
        assert_eq!(offset_of!(XcfLineRecord, viewport_id), 22);
        assert_eq!(offset_of!(XcfLineRecord, lwt_01mm), 23);
        assert_eq!(offset_of!(XcfLineRecord, order_and_flags), 24);
        assert_eq!(offset_of!(XcfLineRecord, entity_idx), 28);

        // XcfTriRecord (40 B / 4)
        assert_eq!(size_of::<XcfTriRecord>(), 40);
        assert_eq!(align_of::<XcfTriRecord>(), 4);
        assert_eq!(offset_of!(XcfTriRecord, v0), 0);
        assert_eq!(offset_of!(XcfTriRecord, v1), 8);
        assert_eq!(offset_of!(XcfTriRecord, v2), 16);
        assert_eq!(offset_of!(XcfTriRecord, rgba), 24);
        assert_eq!(offset_of!(XcfTriRecord, layer_id), 28);
        assert_eq!(offset_of!(XcfTriRecord, viewport_id), 30);
        assert_eq!(offset_of!(XcfTriRecord, reserved), 31);
        assert_eq!(offset_of!(XcfTriRecord, order_and_flags), 32);
        assert_eq!(offset_of!(XcfTriRecord, entity_idx), 36);

        // XcfTextRecord (56 B / 4)
        assert_eq!(size_of::<XcfTextRecord>(), 56);
        assert_eq!(align_of::<XcfTextRecord>(), 4);
        assert_eq!(offset_of!(XcfTextRecord, anchor_rte), 0);
        assert_eq!(offset_of!(XcfTextRecord, basis_u), 8);
        assert_eq!(offset_of!(XcfTextRecord, basis_v), 16);
        assert_eq!(offset_of!(XcfTextRecord, rgba), 24);
        assert_eq!(offset_of!(XcfTextRecord, layer_id), 28);
        assert_eq!(offset_of!(XcfTextRecord, viewport_id), 30);
        assert_eq!(offset_of!(XcfTextRecord, decor_flags), 31);
        assert_eq!(offset_of!(XcfTextRecord, order_and_flags), 32);
        assert_eq!(offset_of!(XcfTextRecord, text_off), 36);
        assert_eq!(offset_of!(XcfTextRecord, text_len), 40);
        assert_eq!(offset_of!(XcfTextRecord, font_off), 44);
        assert_eq!(offset_of!(XcfTextRecord, font_len), 48);
        assert_eq!(offset_of!(XcfTextRecord, entity_idx), 52);

        // XcfEntityRecord (32 B / 8)
        assert_eq!(size_of::<XcfEntityRecord>(), 32);
        assert_eq!(align_of::<XcfEntityRecord>(), 8);
        assert_eq!(offset_of!(XcfEntityRecord, handle), 0);
        assert_eq!(offset_of!(XcfEntityRecord, bbox_rte), 8);
        assert_eq!(offset_of!(XcfEntityRecord, geom_hash32), 24);
        assert_eq!(offset_of!(XcfEntityRecord, layer_id), 28);
        assert_eq!(offset_of!(XcfEntityRecord, entity_kind), 30);
        assert_eq!(offset_of!(XcfEntityRecord, viewport_id), 31);
    }

    #[test]
    fn align8_and_order_packing_bounds() {
        assert_eq!(xcf_align8(0), 0);
        assert_eq!(xcf_align8(1), 8);
        assert_eq!(xcf_align8(7), 8);
        assert_eq!(xcf_align8(8), 8);
        assert_eq!(xcf_align8(9), 16);

        let packed =
            pack_order_and_flags(MAX_DRAW_ORDER + 999, LINE_FLAG_ACI7 | LINE_FLAG_DOT_POINT);
        assert_eq!(unpack_draw_order(packed), MAX_DRAW_ORDER);
        assert_eq!(packed & ORDER_RESERVED_MASK, 0);
        assert_eq!(
            unpack_order_flags(packed),
            LINE_FLAG_ACI7 | LINE_FLAG_DOT_POINT
        );
    }

    fn build_sample_scene() -> XcfScene {
        let mut pool = XcfStringPool::new();
        let (model_off, model_len) = pool.push("Model").unwrap();
        let (layer_off, layer_len) = pool.push("0").unwrap();
        let (text_off, text_len) = pool.push("XCAD-M1A").unwrap();
        let (font_off, font_len) = pool.push("NotoSansCJK").unwrap();

        XcfScene {
            head: XcfSceneHead {
                wcs_extents: [-100.0, -50.0, 200.0, 150.0],
                origin_f64: [50.0, 50.0],
                ltscale: 1.0,
                ins_units: 4,
                measurement: 1,
                layout_kind: 0,
                psltscale: 1,
                bg_hint: 0,
                reserved: [0; 6],
            },
            strings: pool.into_bytes(),
            layouts: vec![XcfLayoutEntry {
                extents_f64: [-100.0, -50.0, 200.0, 150.0],
                name_off: model_off,
                name_len: model_len,
                prim_count: 3,
                layout_id: 0,
                is_paper: 0,
                flags: 0,
            }],
            layers: vec![XcfLayerRecord {
                name_off: layer_off,
                name_len: layer_len,
                prim_count: 3,
                rgba: [255, 255, 255, 255],
                layer_id: 0,
                flags: LAYER_FLAG_VISIBLE | LAYER_FLAG_PLOTTABLE | LAYER_FLAG_ACI7,
                default_lwt_01mm: 25,
                aci_index: 7,
                reserved: [0; 2],
            }],
            viewports: vec![XcfViewportRecord {
                model_target_f64: [50.0, 50.0, 0.0],
                view_dir_f64: [0.0, 0.0, 1.0],
                view_center_dcs: [12.5, -7.25],
                view_twist_rad: 0.25,
                scale_f64: 0.5,
                paper_center_rte: [100.0, 80.0],
                paper_size: [210.0, 148.0],
                clip_vert_start: 0,
                clip_vert_count: 3,
                viewport_id: 1,
                flags: 1,
                reserved: [0; 6],
            }],
            clip_verts: vec![[0.0, 0.0], [200.0, 0.0], [100.0, 140.0]],
            lines: vec![XcfLineRecord {
                p0: [-50.0, -25.0],
                p1: [150.0, 100.0],
                rgba: [255, 255, 255, 255],
                layer_id: 0,
                viewport_id: 0,
                lwt_01mm: 25,
                order_and_flags: pack_order_and_flags(1, LINE_FLAG_ACI7),
                entity_idx: 0,
            }],
            tris: vec![XcfTriRecord {
                v0: [0.0, 0.0],
                v1: [10.0, 0.0],
                v2: [0.0, 10.0],
                rgba: [0, 128, 255, 200],
                layer_id: 0,
                viewport_id: 0,
                reserved: 0,
                order_and_flags: pack_order_and_flags(2, TRI_FLAG_TRANSLUCENT),
                entity_idx: 1,
            }],
            texts: vec![XcfTextRecord {
                anchor_rte: [10.0, 20.0],
                basis_u: [1.0, 0.0],
                basis_v: [0.0, 1.0],
                rgba: [255, 255, 0, 255],
                layer_id: 0,
                viewport_id: 0,
                decor_flags: 0,
                order_and_flags: pack_order_and_flags(3, 0),
                text_off,
                text_len,
                font_off,
                font_len,
                entity_idx: 2,
            }],
            entities: vec![XcfEntityRecord {
                handle: 0x1A2B_3C4D,
                bbox_rte: [-50.0, -25.0, 150.0, 100.0],
                geom_hash32: 0xDEAD_BEEF,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
            }],
            images: Vec::new(),
            tiles: Vec::new(),
            search_runs: Vec::new(),
            char_boxes: Vec::new(),
        }
    }

    #[test]
    fn roundtrip_raw_deflate_and_unaligned_slice() {
        let scene = build_sample_scene();

        for compression in [XcfCompression::Raw, XcfCompression::Deflate] {
            let encoded = scene.encode(XcfMode::Compact, compression).unwrap();
            let (hdr, decoded) = XcfScene::decode(&encoded).unwrap();
            assert!(hdr.is_valid());
            assert_eq!(hdr.mode().unwrap(), XcfMode::Compact);
            assert_eq!(hdr.compression().unwrap(), compression);
            assert_eq!(decoded, scene);

            // Force non-8-byte alignment by prefixing 3 bytes.
            let mut shifted = vec![0xAAu8; 3];
            shifted.extend_from_slice(&encoded);
            let (_, decoded_unaligned) = XcfScene::decode(&shifted[3..]).unwrap();
            assert_eq!(decoded_unaligned, scene);
        }
    }

    #[test]
    fn rejects_non_zero_chunk_padding_and_corrupted_bits() {
        let scene = build_sample_scene();
        let mut encoded = scene.encode(XcfMode::Compact, XcfCompression::Raw).unwrap();

        // STR0 has non-multiple-of-8 length, so padding exists inside the frame.
        // Flip a header byte (bit flip in mode_flags or chunk_count -> checksum mismatch or invalid).
        let mut corrupted_hdr = encoded.clone();
        corrupted_hdr[12] ^= 0x08;
        assert!(XcfScene::decode(&corrupted_hdr).is_err());

        // Flip a payload byte -> checksum mismatch.
        let last = encoded.len() - 1;
        encoded[last] ^= 0x01;
        assert!(matches!(
            XcfScene::decode(&encoded),
            Err(XcfError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn parse_chunks_rejects_u32_max_len_and_excess_chunk_count() {
        let bad_hdr = XcfChunkHeader {
            tag: TAG_HEAD,
            payload_len: u32::MAX,
        };
        let raw = bytemuck::bytes_of(&bad_hdr);
        assert!(matches!(
            parse_chunks(raw, 1),
            Err(XcfError::TruncatedChunkPayload { .. })
        ));

        let mut two_empty = Vec::new();
        let empty = XcfChunkHeader {
            tag: TAG_STR0,
            payload_len: 0,
        };
        two_empty.extend_from_slice(bytemuck::bytes_of(&empty));
        two_empty.extend_from_slice(bytemuck::bytes_of(&empty));
        assert!(matches!(
            parse_chunks(&two_empty, 1),
            Err(XcfError::ChunkCountMismatch { expected: 1, .. })
        ));
    }

    fn finite_f64() -> impl Strategy<Value = f64> {
        (-1.0e8f64..1.0e8f64).prop_filter("finite", |v| v.is_finite())
    }

    fn finite_f32() -> impl Strategy<Value = f32> {
        (-1.0e5f32..1.0e5f32).prop_filter("finite", |v| v.is_finite())
    }

    fn arb_scene() -> impl Strategy<Value = XcfScene> {
        (
            prop::collection::vec("[a-zA-Z0-9_-]{1,12}", 1..5),
            prop::collection::vec(
                (
                    finite_f32(),
                    finite_f32(),
                    finite_f32(),
                    finite_f32(),
                    0u32..MAX_DRAW_ORDER,
                    any::<u8>(),
                ),
                0..8,
            ),
            prop::collection::vec(
                (
                    finite_f32(),
                    finite_f32(),
                    finite_f32(),
                    finite_f32(),
                    finite_f32(),
                    finite_f32(),
                    0u32..MAX_DRAW_ORDER,
                    any::<u8>(),
                ),
                0..6,
            ),
            prop::collection::vec(
                (finite_f64(), finite_f64(), finite_f64(), finite_f64()),
                0..3,
            ),
        )
            .prop_map(|(names, line_specs, tri_specs, vp_specs)| {
                let mut pool = XcfStringPool::new();
                let mut layers = Vec::new();
                for (idx, name) in names.iter().enumerate() {
                    let (off, len) = pool.push(name).unwrap();
                    layers.push(XcfLayerRecord {
                        name_off: off,
                        name_len: len,
                        prim_count: 0,
                        rgba: [255, 255, 255, 255],
                        layer_id: idx as u16,
                        flags: LAYER_FLAG_VISIBLE,
                        default_lwt_01mm: 25,
                        aci_index: 7,
                        reserved: [0; 2],
                    });
                }
                let (lay_off, lay_len) = pool.push("Model").unwrap();
                let mut clip_verts = Vec::new();
                let mut viewports = Vec::new();
                for (idx, (tx, ty, cx, cy)) in vp_specs.into_iter().enumerate() {
                    let start = clip_verts.len() as u32;
                    clip_verts.push([0.0, 0.0]);
                    clip_verts.push([10.0, 0.0]);
                    clip_verts.push([10.0, 10.0]);
                    viewports.push(XcfViewportRecord {
                        model_target_f64: [tx, ty, 0.0],
                        view_dir_f64: [0.0, 0.0, 1.0],
                        view_center_dcs: [cx, cy],
                        view_twist_rad: 0.0,
                        scale_f64: 1.0,
                        paper_center_rte: [0.0, 0.0],
                        paper_size: [100.0, 100.0],
                        clip_vert_start: start,
                        clip_vert_count: 3,
                        viewport_id: (idx + 1) as u8,
                        flags: 0,
                        reserved: [0; 6],
                    });
                }
                let lines: Vec<XcfLineRecord> = line_specs
                    .into_iter()
                    .enumerate()
                    .map(|(i, (x0, y0, x1, y1, ord, flg))| XcfLineRecord {
                        p0: [x0, y0],
                        p1: [x1, y1],
                        rgba: [200, 100, 50, 255],
                        layer_id: 0,
                        viewport_id: 0,
                        lwt_01mm: 25,
                        order_and_flags: pack_order_and_flags(ord, flg),
                        entity_idx: i as u32,
                    })
                    .collect();
                let tris: Vec<XcfTriRecord> = tri_specs
                    .into_iter()
                    .enumerate()
                    .map(|(i, (x0, y0, x1, y1, x2, y2, ord, flg))| XcfTriRecord {
                        v0: [x0, y0],
                        v1: [x1, y1],
                        v2: [x2, y2],
                        rgba: [10, 20, 30, 180],
                        layer_id: 0,
                        viewport_id: 0,
                        reserved: 0,
                        order_and_flags: pack_order_and_flags(ord, flg),
                        entity_idx: i as u32,
                    })
                    .collect();

                XcfScene {
                    head: XcfSceneHead {
                        wcs_extents: [-10.0, -10.0, 10.0, 10.0],
                        origin_f64: [0.0, 0.0],
                        ltscale: 1.0,
                        ins_units: 4,
                        measurement: 1,
                        layout_kind: 0,
                        psltscale: 1,
                        bg_hint: 0,
                        reserved: [0; 6],
                    },
                    strings: pool.into_bytes(),
                    layouts: vec![XcfLayoutEntry {
                        extents_f64: [-10.0, -10.0, 10.0, 10.0],
                        name_off: lay_off,
                        name_len: lay_len,
                        prim_count: (lines.len() + tris.len()) as u32,
                        layout_id: 0,
                        is_paper: 0,
                        flags: 0,
                    }],
                    layers,
                    viewports,
                    clip_verts,
                    lines,
                    tris,
                    texts: Vec::new(),
                    entities: Vec::new(),
                    images: Vec::new(),
                    tiles: Vec::new(),
                    search_runs: Vec::new(),
                    char_boxes: Vec::new(),
                }
            })
    }

    // P-01: XCF v1 isomorphism, 8-byte alignment, unaligned fallback, single-bit flip rejection,
    // and arbitrary bytes zero-panic safety.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p01_xcf_roundtrip_alignment_and_bitflip_rejection(
            scene in arb_scene(),
            use_deflate in any::<bool>(),
            shift in 1usize..8usize,
            flip_seed in any::<usize>(),
            bit_idx in 0u8..8u8,
        ) {
            let raw_encoded = scene.encode(XcfMode::Compact, XcfCompression::Raw).unwrap();
            let encoded = if use_deflate {
                scene.encode(XcfMode::Compact, XcfCompression::Deflate).unwrap()
            } else {
                raw_encoded.clone()
            };
            let (hdr, decoded) = XcfScene::decode(&encoded).unwrap();
            prop_assert_eq!(hdr.raw_byte_len % 8, 0);
            prop_assert_eq!(decoded, scene.clone());

            // Unaligned slice fallback
            let mut padded = vec![0x5Au8; shift];
            padded.extend_from_slice(&encoded);
            let (_, unaligned) = XcfScene::decode(&padded[shift..]).unwrap();
            prop_assert_eq!(unaligned, scene);

            // Any single bit flip in the Raw header or chunk stream must be rejected deterministically.
            let mut flipped = raw_encoded;
            let byte_idx = flip_seed % flipped.len();
            flipped[byte_idx] ^= 1u8 << bit_idx;
            prop_assert!(XcfScene::decode(&flipped).is_err());
        }

        #[test]
        fn p01_arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..512)) {
            let _ = XcfScene::decode(&data);
        }
    }

    #[test]
    fn exact_zero_padding_m2c_extension_struct_layouts() {
        // XcfSearchRun (40 B / 4)
        assert_eq!(size_of::<XcfSearchRun>(), 40);
        assert_eq!(align_of::<XcfSearchRun>(), 4);
        assert_eq!(offset_of!(XcfSearchRun, bbox_rte), 0);
        assert_eq!(offset_of!(XcfSearchRun, text_off), 16);
        assert_eq!(offset_of!(XcfSearchRun, text_len), 20);
        assert_eq!(offset_of!(XcfSearchRun, chr_start), 24);
        assert_eq!(offset_of!(XcfSearchRun, chr_count), 28);
        assert_eq!(offset_of!(XcfSearchRun, entity_ref), 32);
        assert_eq!(offset_of!(XcfSearchRun, layer_id), 36);
        assert_eq!(offset_of!(XcfSearchRun, viewport_id), 38);
        assert_eq!(offset_of!(XcfSearchRun, flags), 39);

        // XcfCharBox (24 B / 4)
        assert_eq!(size_of::<XcfCharBox>(), 24);
        assert_eq!(align_of::<XcfCharBox>(), 4);
        assert_eq!(offset_of!(XcfCharBox, origin_rte), 0);
        assert_eq!(offset_of!(XcfCharBox, adv_u), 8);
        assert_eq!(offset_of!(XcfCharBox, height_v), 16);

        // XcfImageRecord (64 B / 8)
        assert_eq!(size_of::<XcfImageRecord>(), 64);
        assert_eq!(align_of::<XcfImageRecord>(), 8);
        assert_eq!(offset_of!(XcfImageRecord, origin_rte), 0);
        assert_eq!(offset_of!(XcfImageRecord, u_extent), 8);
        assert_eq!(offset_of!(XcfImageRecord, v_extent), 16);
        assert_eq!(offset_of!(XcfImageRecord, asset_hash64), 24);
        assert_eq!(offset_of!(XcfImageRecord, clip_vert_start), 32);
        assert_eq!(offset_of!(XcfImageRecord, clip_vert_count), 36);
        assert_eq!(offset_of!(XcfImageRecord, order_and_flags), 40);
        assert_eq!(offset_of!(XcfImageRecord, entity_idx), 44);
        assert_eq!(offset_of!(XcfImageRecord, name_off), 48);
        assert_eq!(offset_of!(XcfImageRecord, name_len), 52);
        assert_eq!(offset_of!(XcfImageRecord, pixel_width), 56);
        assert_eq!(offset_of!(XcfImageRecord, pixel_height), 58);
        assert_eq!(offset_of!(XcfImageRecord, layer_id), 60);
        assert_eq!(offset_of!(XcfImageRecord, viewport_id), 62);
        assert_eq!(offset_of!(XcfImageRecord, alpha), 63);

        // XcfTileEntry (48 B / 8)
        assert_eq!(size_of::<XcfTileEntry>(), 48);
        assert_eq!(align_of::<XcfTileEntry>(), 8);
        assert_eq!(offset_of!(XcfTileEntry, bbox_rte), 0);
        assert_eq!(offset_of!(XcfTileEntry, hilbert_code), 16);
        assert_eq!(offset_of!(XcfTileEntry, prim_count), 20);
        assert_eq!(offset_of!(XcfTileEntry, raw_byte_len), 24);
        assert_eq!(offset_of!(XcfTileEntry, entity_count), 28);
        assert_eq!(offset_of!(XcfTileEntry, etag_xxh3), 32);
        assert_eq!(offset_of!(XcfTileEntry, tile_id), 40);
        assert_eq!(offset_of!(XcfTileEntry, grid_x), 42);
        assert_eq!(offset_of!(XcfTileEntry, grid_y), 43);
        assert_eq!(offset_of!(XcfTileEntry, grid_order), 44);
        assert_eq!(offset_of!(XcfTileEntry, flags), 45);
        assert_eq!(offset_of!(XcfTileEntry, reserved), 46);

        // Frame-scoped entity_ref packing
        assert_eq!(unpack_entity_ref(ENTITY_REF_NONE), None);
        assert_eq!(unpack_entity_ref(pack_entity_ref(0, 42)), Some((0, 42)));
        assert_eq!(
            unpack_entity_ref(pack_entity_ref(5, 123_456)),
            Some((5, 123_456))
        );
    }

    #[test]
    fn m2c_chunks_roundtrip_and_reject_invalid_invariants() {
        // 1. Valid SearchIndex round-trip (SRH0 + CHR0 + STR0 + HEAD).
        let mut pool = XcfStringPool::new();
        let (txt_off, txt_len) = pool.push("轴A1").unwrap();
        let mut srh_scene = XcfScene::empty_model();
        srh_scene.strings = pool.into_bytes();
        srh_scene.search_runs = vec![XcfSearchRun {
            bbox_rte: [0.0, 0.0, 30.0, 10.0],
            text_off: txt_off,
            text_len: txt_len,
            chr_start: 0,
            chr_count: 3, // '轴', 'A', '1' -> 3 Unicode scalar chars (5 UTF-8 bytes!)
            entity_ref: pack_entity_ref(2, 17),
            layer_id: 1,
            viewport_id: 0,
            flags: 0,
        }];
        srh_scene.char_boxes = vec![
            XcfCharBox {
                origin_rte: [0.0, 0.0],
                adv_u: [10.0, 0.0],
                height_v: [0.0, 10.0],
            },
            XcfCharBox {
                origin_rte: [10.0, 0.0],
                adv_u: [10.0, 0.0],
                height_v: [0.0, 10.0],
            },
            XcfCharBox {
                origin_rte: [20.0, 0.0],
                adv_u: [10.0, 0.0],
                height_v: [0.0, 10.0],
            },
        ];
        let encoded_srh = srh_scene
            .encode(XcfMode::SearchIndex, XcfCompression::Raw)
            .unwrap();
        let (hdr, decoded_srh) = XcfScene::decode(&encoded_srh).unwrap();
        assert_eq!(hdr.mode().unwrap(), XcfMode::SearchIndex);
        assert_eq!(decoded_srh, srh_scene);

        // Reject mismatched chr_count != chars().count().
        let mut bad_chr_count = srh_scene.clone();
        bad_chr_count.search_runs[0].chr_count = 2;
        assert!(matches!(
            bad_chr_count.encode(XcfMode::SearchIndex, XcfCompression::Raw),
            Err(XcfError::SearchCharCountMismatch {
                expected: 2,
                actual: 3
            })
        ));

        // Reject out-of-bounds CHR0 range.
        let mut bad_chr_range = srh_scene.clone();
        bad_chr_range.search_runs[0].chr_start = 1;
        assert!(matches!(
            bad_chr_range.encode(XcfMode::SearchIndex, XcfCompression::Raw),
            Err(XcfError::InvalidCharBoxRange { .. })
        ));

        // Reject geometry chunks inside SearchIndex.
        let mut bad_srh_mode = srh_scene.clone();
        bad_srh_mode.lines.push(XcfLineRecord {
            p0: [0.0, 0.0],
            p1: [1.0, 1.0],
            rgba: [255; 4],
            layer_id: 0,
            viewport_id: 0,
            lwt_01mm: 25,
            order_and_flags: pack_order_and_flags(1, 0),
            entity_idx: 0,
        });
        assert!(matches!(
            bad_srh_mode.encode(XcfMode::SearchIndex, XcfCompression::Raw),
            Err(XcfError::DisallowedChunkForMode { tag: TAG_LIN0, .. })
        ));

        // 2. Valid ProgressiveLod0 round-trip with IMG0 + VPC0 + TIL0.
        let mut lod_pool = XcfStringPool::new();
        let (img_name_off, img_name_len) = lod_pool.push("plan.png").unwrap();
        let mut lod0 = XcfScene::empty_model();
        lod0.strings = lod_pool.into_bytes();
        lod0.clip_verts = vec![[0.0, 0.0], [100.0, 0.0], [100.0, 80.0], [0.0, 80.0]];
        lod0.images = vec![XcfImageRecord {
            origin_rte: [0.0, 0.0],
            u_extent: [100.0, 0.0],
            v_extent: [0.0, 80.0],
            asset_hash64: 0xDEAD_BEEF_CAFE_BABE,
            clip_vert_start: 0,
            clip_vert_count: 4,
            order_and_flags: pack_order_and_flags(1, IMG_FLAG_TRANSPARENT | IMG_FLAG_CLIP_INVERTED),
            entity_idx: 0,
            name_off: img_name_off,
            name_len: img_name_len,
            pixel_width: 1024,
            pixel_height: 768,
            layer_id: 0,
            viewport_id: 0,
            alpha: 200,
        }];
        lod0.tiles = vec![XcfTileEntry {
            bbox_rte: [0.0, 0.0, 50.0, 50.0],
            hilbert_code: 3,
            prim_count: 100,
            raw_byte_len: 4096,
            entity_count: 12,
            etag_xxh3: 0x1122_3344_5566_7788,
            tile_id: 0,
            grid_x: 1,
            grid_y: 2,
            grid_order: 2,
            flags: 0,
            reserved: [0; 2],
        }];
        let enc_lod0 = lod0
            .encode(XcfMode::ProgressiveLod0, XcfCompression::Raw)
            .unwrap();
        let (lod_hdr, dec_lod0) = XcfScene::decode(&enc_lod0).unwrap();
        assert_eq!(lod_hdr.mode().unwrap(), XcfMode::ProgressiveLod0);
        assert_eq!(dec_lod0, lod0);

        // Reject TIL0 in Compact and ProgressiveTile modes.
        assert!(matches!(
            lod0.encode(XcfMode::Compact, XcfCompression::Raw),
            Err(XcfError::DisallowedChunkForMode { tag: TAG_TIL0, .. })
        ));
        assert!(matches!(
            lod0.encode(XcfMode::ProgressiveTile, XcfCompression::Raw),
            Err(XcfError::DisallowedChunkForMode { .. })
        ));

        // Reject IMG0 clip_vert_count == 2 (must be 0 or >= 3).
        let mut bad_img_clip = lod0.clone();
        bad_img_clip.images[0].clip_vert_count = 2;
        assert!(matches!(
            bad_img_clip.encode(XcfMode::ProgressiveLod0, XcfCompression::Raw),
            Err(XcfError::InvalidClipVertexRange { count: 2, .. })
        ));

        // Reject IMG0 non-zero reserved order bits.
        let mut bad_img_ord = lod0.clone();
        bad_img_ord.images[0].order_and_flags |= ORDER_RESERVED_MASK;
        assert!(matches!(
            bad_img_ord.encode(XcfMode::ProgressiveLod0, XcfCompression::Raw),
            Err(XcfError::NonZeroReservedField(_))
        ));

        // Reject TIL0 non-zero reserved bytes.
        let mut bad_til_res = lod0.clone();
        bad_til_res.tiles[0].reserved = [0, 1];
        assert!(matches!(
            bad_til_res.encode(XcfMode::ProgressiveLod0, XcfCompression::Raw),
            Err(XcfError::NonZeroReservedField("XcfTileEntry.reserved"))
        ));
    }

    #[test]
    fn raw_single_alloc_encode_matches_measure_and_handles_all_alignments_and_analytic() {
        for str_len in 0..=17usize {
            let mut scene = build_sample_scene();
            let mut pool = XcfStringPool::new();
            let (m_off, m_len) = pool.push("Model").unwrap();
            let (l_off, l_len) = pool.push("0").unwrap();
            let (t_off, t_len) = pool.push("XCAD").unwrap();
            let (f_off, f_len) = pool.push("Font").unwrap();
            if str_len > 0 {
                let extra = "a".repeat(str_len);
                let _ = pool.push(&extra).unwrap();
            }
            scene.strings = pool.into_bytes();
            scene.layouts[0].name_off = m_off;
            scene.layouts[0].name_len = m_len;
            scene.layers[0].name_off = l_off;
            scene.layers[0].name_len = l_len;
            scene.texts[0].text_off = t_off;
            scene.texts[0].text_len = t_len;
            scene.texts[0].font_off = f_off;
            scene.texts[0].font_len = f_len;

            let analytic = XcfAnalyticChunks {
                arcs: vec![XcfArcRecord {
                    center_rel_f64: [1.0, 2.0],
                    radius_f64: 5.0,
                    start_angle_rad: 0.0,
                    sweep_angle_rad: core::f64::consts::PI,
                    entity_idx: 0,
                    layer_id: 0,
                    viewport_id: 0,
                    flags: 0,
                }],
                segs: vec![XcfSnapSegRecord {
                    p0_rte: [0.0, 0.0],
                    p1_rte: [10.0, 0.0],
                    entity_idx: 0,
                    layer_id: 0,
                    viewport_id: 0,
                    flags: 0,
                }],
                rings: vec![XcfRingRecord {
                    bbox_rte: [0.0, 0.0, 10.0, 10.0],
                    area_f64: 100.0,
                    perimeter_f64: 40.0,
                    centroid_rte: [5.0, 5.0],
                    loop_start: 0,
                    loop_count: 1,
                    entity_idx: 0,
                    layer_id: 0,
                    viewport_id: 0,
                    flags: 0,
                }],
                ring_loops: vec![XcfRingLoop {
                    vert_start: 0,
                    vert_count: 3,
                }],
                ring_verts: vec![
                    XcfRingVertex {
                        pos_rte: [0.0, 0.0],
                    },
                    XcfRingVertex {
                        pos_rte: [10.0, 0.0],
                    },
                    XcfRingVertex {
                        pos_rte: [0.0, 10.0],
                    },
                ],
            };

            let (chunk_count, raw_len) = scene
                .measure_encoded_chunks(&analytic)
                .expect("measure chunks");
            let raw_frame = scene
                .encode_with_analytic(&analytic, XcfMode::Compact, XcfCompression::Raw)
                .expect("raw encode");
            assert_eq!(raw_frame.len(), core::mem::size_of::<XcfHeader>() + raw_len);
            assert_eq!(
                raw_frame.capacity(),
                raw_frame.len(),
                "Raw XCF encode must perform a single exact-capacity allocation"
            );

            let (hdr, dec_scene, dec_analytic) =
                XcfScene::decode_with_analytic(&raw_frame).expect("decode raw");
            assert_eq!(hdr.chunk_count, chunk_count);
            assert_eq!(hdr.raw_byte_len as usize, raw_len);
            assert_eq!(dec_scene, scene);
            assert_eq!(dec_analytic, analytic);

            // Deflate must decode to the exact same scene & analytic payload and header checksum.
            let def_frame = scene
                .encode_with_analytic(&analytic, XcfMode::Compact, XcfCompression::Deflate)
                .expect("deflate encode");
            let (def_hdr, dec_def_scene, dec_def_analytic) =
                XcfScene::decode_with_analytic(&def_frame).expect("decode deflate");
            assert_eq!(def_hdr.chunk_count, chunk_count);
            assert_eq!(def_hdr.raw_byte_len as usize, raw_len);
            assert_eq!(dec_def_scene, scene);
            assert_eq!(dec_def_analytic, analytic);

            // ZstdNativeOnly remains rejected.
            assert!(matches!(
                scene.encode_with_analytic(
                    &analytic,
                    XcfMode::Compact,
                    XcfCompression::ZstdNativeOnly
                ),
                Err(XcfError::UnsupportedCompression(_))
            ));
        }
    }

    #[test]
    fn r19_layout_flag_ucsicon_off_roundtrips_and_rejects_reserved_bits() {
        let mut pool = XcfStringPool::default();
        let (name_off, name_len) = pool.push("Model").unwrap();
        let mut scene = XcfScene::empty_model();
        scene.strings = pool.into_bytes();
        scene.layouts.push(XcfLayoutEntry {
            extents_f64: [0.0, 0.0, 100.0, 100.0],
            name_off,
            name_len,
            prim_count: 0,
            layout_id: 0,
            is_paper: 0,
            flags: LAYOUT_FLAG_UCSICON_OFF,
        });
        let encoded = scene
            .encode(XcfMode::Compact, XcfCompression::Raw)
            .expect("LAYOUT_FLAG_UCSICON_OFF must encode");
        let (_, decoded) = XcfScene::decode(&encoded).expect("decode ok");
        assert_eq!(decoded.layouts[0].flags, LAYOUT_FLAG_UCSICON_OFF);

        scene.layouts[0].flags = 1 << 2; // reserved bit (bit 0 = UCSICON_OFF, bit 1 = ACTIVE)
        assert!(matches!(
            scene.encode(XcfMode::Compact, XcfCompression::Raw),
            Err(XcfError::NonZeroReservedField("XcfLayoutEntry.flags"))
        ));
    }

    #[test]
    fn r27_literal_color_flag_roundtrips_with_unchanged_record_layout() {
        assert_eq!(LINE_FLAG_LITERAL_COLOR, 128);
        assert_eq!(TRI_FLAG_LITERAL_COLOR, 128);
        assert_eq!(TEXT_FLAG_LITERAL_COLOR, 128);
        assert_eq!(TEXT_FLAG_ACI7, LINE_FLAG_ACI7);
        assert_eq!(core::mem::size_of::<XcfLineRecord>() % 8, 0);
        assert_eq!(core::mem::size_of::<XcfTriRecord>() % 8, 0);
        assert_eq!(core::mem::size_of::<XcfTextRecord>() % 8, 0);

        let mut pool = XcfStringPool::default();
        let (text_off, text_len) = pool.push("R27_CELL").unwrap();
        let (font_off, font_len) = pool.push("sans-serif").unwrap();
        let mut scene = XcfScene::empty_model();
        scene.strings = pool.into_bytes();
        scene.lines.push(XcfLineRecord {
            p0: [0.0, 0.0],
            p1: [10.0, 0.0],
            rgba: [0, 0, 0, 255],
            layer_id: 0,
            viewport_id: 0,
            lwt_01mm: 0,
            order_and_flags: pack_order_and_flags(1, LINE_FLAG_LITERAL_COLOR),
            entity_idx: 0,
        });
        scene.tris.push(XcfTriRecord {
            v0: [0.0, 0.0],
            v1: [10.0, 0.0],
            v2: [10.0, 10.0],
            rgba: [255, 255, 255, 255],
            layer_id: 0,
            viewport_id: 0,
            reserved: 0,
            order_and_flags: pack_order_and_flags(2, TRI_FLAG_LITERAL_COLOR),
            entity_idx: 0,
        });
        scene.texts.push(XcfTextRecord {
            anchor_rte: [1.0, 2.0],
            basis_u: [2.0, 0.0],
            basis_v: [0.0, 2.0],
            rgba: [0, 0, 0, 255],
            text_off,
            text_len,
            font_off,
            font_len,
            layer_id: 0,
            viewport_id: 0,
            decor_flags: 0,
            order_and_flags: pack_order_and_flags(3, TEXT_FLAG_LITERAL_COLOR),
            entity_idx: 0,
        });

        let encoded = scene
            .encode(XcfMode::Compact, XcfCompression::Raw)
            .expect("encode literal color flags");
        let (_, decoded) = XcfScene::decode(&encoded).expect("decode literal color flags");
        assert_eq!(
            unpack_order_flags(decoded.lines[0].order_and_flags),
            LINE_FLAG_LITERAL_COLOR
        );
        assert_eq!(
            unpack_order_flags(decoded.tris[0].order_and_flags),
            TRI_FLAG_LITERAL_COLOR
        );
        assert_eq!(
            unpack_order_flags(decoded.texts[0].order_and_flags),
            TEXT_FLAG_LITERAL_COLOR
        );
    }

    #[test]
    fn standalone_wire_structs_have_exact_zero_padding_layouts() {
        assert_eq!(size_of::<XcfLayoutMetaRecord>(), 16);
        assert_eq!(align_of::<XcfLayoutMetaRecord>(), 8);
        assert_eq!(offset_of!(XcfLayoutMetaRecord, layout_handle), 0);
        assert_eq!(offset_of!(XcfLayoutMetaRecord, global_name_off), 8);
        assert_eq!(offset_of!(XcfLayoutMetaRecord, global_name_len), 12);

        assert_eq!(size_of::<XcfInlineRasterHeader>(), 16);
        assert_eq!(align_of::<XcfInlineRasterHeader>(), 8);
        assert_eq!(offset_of!(XcfInlineRasterHeader, asset_hash64), 0);
        assert_eq!(offset_of!(XcfInlineRasterHeader, byte_len), 8);
        assert_eq!(offset_of!(XcfInlineRasterHeader, mime_kind), 12);
        assert_eq!(offset_of!(XcfInlineRasterHeader, flags), 13);
        assert_eq!(offset_of!(XcfInlineRasterHeader, reserved), 14);

        assert_eq!(size_of::<XcfSubframeEntry>(), 48);
        assert_eq!(align_of::<XcfSubframeEntry>(), 8);
        assert_eq!(offset_of!(XcfSubframeEntry, file_offset), 0);
        assert_eq!(offset_of!(XcfSubframeEntry, byte_len), 8);
        assert_eq!(offset_of!(XcfSubframeEntry, raw_len), 12);
        assert_eq!(offset_of!(XcfSubframeEntry, etag_xxh3), 16);
        assert_eq!(offset_of!(XcfSubframeEntry, bbox_rte), 24);
        assert_eq!(offset_of!(XcfSubframeEntry, hilbert_code), 40);
        assert_eq!(offset_of!(XcfSubframeEntry, tile_id), 44);
        assert_eq!(offset_of!(XcfSubframeEntry, subframe_kind), 46);
        assert_eq!(offset_of!(XcfSubframeEntry, flags), 47);
    }

    #[test]
    fn compact_standalone_roundtrips_laym_ras0_srh0_and_orders_tail_chunks() {
        let mut pool = XcfStringPool::new();
        let (m_off, m_len) = pool.push("Model").unwrap();
        let (mg_off, mg_len) = pool.push("*Model_Space").unwrap();
        let (p_off, p_len) = pool.push("Layout1").unwrap();
        let (pg_off, pg_len) = pool.push("*Paper_Space").unwrap();
        let (srh_off, srh_len) = pool.push("A1").unwrap();

        let mut scene = XcfScene::empty_model();
        scene.head.set_encoder_version(11);
        scene.strings = pool.into_bytes();
        scene.layouts = vec![
            XcfLayoutEntry {
                extents_f64: [0.0, 0.0, 100.0, 50.0],
                name_off: m_off,
                name_len: m_len,
                prim_count: 1,
                layout_id: 0,
                is_paper: 0,
                flags: LAYOUT_FLAG_ACTIVE,
            },
            XcfLayoutEntry {
                extents_f64: [0.0, 0.0, 297.0, 210.0],
                name_off: p_off,
                name_len: p_len,
                prim_count: 0,
                layout_id: 1,
                is_paper: 1,
                flags: LAYOUT_FLAG_UCSICON_OFF,
            },
        ];
        scene.lines.push(XcfLineRecord {
            p0: [0.0, 0.0],
            p1: [10.0, 0.0],
            rgba: [255, 255, 255, 255],
            layer_id: 0,
            viewport_id: 0,
            lwt_01mm: 25,
            order_and_flags: pack_order_and_flags(1, LINE_FLAG_ACI7),
            entity_idx: 0,
        });
        scene.search_runs.push(XcfSearchRun {
            bbox_rte: [0.0, 0.0, 10.0, 5.0],
            text_off: srh_off,
            text_len: srh_len,
            chr_start: 0,
            chr_count: 2,
            entity_ref: pack_entity_ref(0, 0),
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        });
        scene.char_boxes = vec![
            XcfCharBox {
                origin_rte: [0.0, 0.0],
                adv_u: [5.0, 0.0],
                height_v: [0.0, 5.0],
            },
            XcfCharBox {
                origin_rte: [5.0, 0.0],
                adv_u: [5.0, 0.0],
                height_v: [0.0, 5.0],
            },
        ];

        let extras = XcfStandaloneExtras {
            layout_meta: vec![
                XcfLayoutMetaRecord {
                    layout_handle: 0x1F,
                    global_name_off: mg_off,
                    global_name_len: mg_len,
                },
                XcfLayoutMetaRecord {
                    layout_handle: 0x2A,
                    global_name_off: pg_off,
                    global_name_len: pg_len,
                },
            ],
            inline_rasters: vec![
                XcfInlineRaster {
                    asset_hash64: 0x1122_3344_5566_7788,
                    mime_kind: RASTER_MIME_PNG,
                    bytes: vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x01],
                },
                XcfInlineRaster {
                    asset_hash64: 0x99AA_BBCC_DDEE_FF00,
                    mime_kind: RASTER_MIME_JPEG,
                    bytes: vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00],
                },
            ],
        };

        let deflated = scene
            .encode_with_extras(
                &XcfAnalyticChunks::default(),
                &extras,
                XcfMode::Compact,
                XcfCompression::Deflate,
            )
            .expect("compact standalone encode");
        let (hdr, dec_scene, _, dec_extras) =
            XcfScene::decode_with_extras(&deflated).expect("compact standalone decode");
        assert_eq!(hdr.mode().unwrap(), XcfMode::Compact);
        assert_eq!(dec_scene.head.encoder_version(), 11);
        assert_eq!(dec_scene, scene);
        assert_eq!(dec_extras, extras);

        // Verify chunk ordering: geometry (LIN0) comes before [RAS0, SRH0, CHR0] at tail.
        let (_, raw_chunks) = decode_header_and_raw_chunks(&deflated).unwrap();
        let tags: Vec<[u8; 4]> = parse_chunks(&raw_chunks, hdr.chunk_count)
            .unwrap()
            .into_iter()
            .map(|c| c.tag)
            .collect();
        let lin_pos = tags.iter().position(|&t| t == TAG_LIN0).unwrap();
        let ras_pos = tags.iter().position(|&t| t == TAG_RAS0).unwrap();
        let srh_pos = tags.iter().position(|&t| t == TAG_SRH0).unwrap();
        let chr_pos = tags.iter().position(|&t| t == TAG_CHR0).unwrap();
        assert!(lin_pos < ras_pos && ras_pos < srh_pos && srh_pos < chr_pos);

        // Reject non-zero reserved[2..6] in HEAD.
        let mut bad_head = scene.clone();
        bad_head.head.reserved[2] = 1;
        assert!(matches!(
            bad_head.encode(XcfMode::Compact, XcfCompression::Raw),
            Err(XcfError::NonZeroReservedField("XcfSceneHead.reserved"))
        ));
    }

    #[test]
    fn progressive_archive_roundtrips_and_slices_exact_range_subframes() {
        let mut lod0_scene = XcfScene::empty_model();
        lod0_scene.head.set_encoder_version(11);
        let lod0_bytes = lod0_scene
            .encode(XcfMode::ProgressiveLod0, XcfCompression::Deflate)
            .unwrap();

        let mut tile_scene = XcfScene::empty_model();
        tile_scene.lines.push(XcfLineRecord {
            p0: [0.0, 0.0],
            p1: [5.0, 5.0],
            rgba: [255, 0, 0, 255],
            layer_id: 0,
            viewport_id: 0,
            lwt_01mm: 25,
            order_and_flags: pack_order_and_flags(1, 0),
            entity_idx: 0,
        });
        let tile_bytes = tile_scene
            .encode(XcfMode::ProgressiveTile, XcfCompression::Deflate)
            .unwrap();

        let search_scene = XcfScene::empty_model();
        let search_bytes = search_scene
            .encode(XcfMode::SearchIndex, XcfCompression::Deflate)
            .unwrap();

        let archive = encode_progressive_archive(&[
            XcfArchiveSubframeInput {
                subframe_kind: SUBFRAME_KIND_LOD0,
                tile_id: 0,
                hilbert_code: 0,
                bbox_rte: [0.0, 0.0, 10.0, 10.0],
                frame_bytes: &lod0_bytes,
            },
            XcfArchiveSubframeInput {
                subframe_kind: SUBFRAME_KIND_TILE,
                tile_id: 7,
                hilbert_code: 42,
                bbox_rte: [0.0, 0.0, 5.0, 5.0],
                frame_bytes: &tile_bytes,
            },
            XcfArchiveSubframeInput {
                subframe_kind: SUBFRAME_KIND_SEARCH_INDEX,
                tile_id: 0,
                hilbert_code: 0,
                bbox_rte: [0.0, 0.0, 10.0, 10.0],
                frame_bytes: &search_bytes,
            },
        ])
        .expect("encode progressive archive");

        // Partial prefix parse (exactly 40 + 3 * 48 = 184 bytes).
        let (arch_hdr, entries) =
            parse_progressive_archive_directory(&archive[..40 + 3 * 48]).expect("parse prefix");
        assert_eq!(arch_hdr.mode().unwrap(), XcfMode::ProgressiveArchive);
        assert_eq!(arch_hdr.compression().unwrap(), XcfCompression::Raw);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].subframe_kind, SUBFRAME_KIND_LOD0);
        assert_eq!(entries[1].subframe_kind, SUBFRAME_KIND_TILE);
        assert_eq!(entries[1].tile_id, 7);
        assert_eq!(entries[1].hilbert_code, 42);
        assert_eq!(entries[2].subframe_kind, SUBFRAME_KIND_SEARCH_INDEX);

        // Exact HTTP Range slice from outer archive must yield the exact Deflate sub-frames.
        let s0 = &archive[entries[0].file_offset as usize
            ..(entries[0].file_offset as usize + entries[0].byte_len as usize)];
        let s1 = &archive[entries[1].file_offset as usize
            ..(entries[1].file_offset as usize + entries[1].byte_len as usize)];
        let s2 = &archive[entries[2].file_offset as usize
            ..(entries[2].file_offset as usize + entries[2].byte_len as usize)];
        assert_eq!(s0, lod0_bytes.as_slice());
        assert_eq!(s1, tile_bytes.as_slice());
        assert_eq!(s2, search_bytes.as_slice());
        assert_eq!(XcfScene::decode(s0).unwrap().1, lod0_scene);
        assert_eq!(XcfScene::decode(s1).unwrap().1, tile_scene);
        assert_eq!(XcfScene::decode(s2).unwrap().1, search_scene);

        // Reject ProgressiveArchive with Deflate compression even when raw_byte_len > 256 MiB (zip-bomb guard).
        let bomb_hdr = XcfHeader::new(
            XcfHeader::pack_mode_flags(XcfMode::ProgressiveArchive, XcfCompression::Deflate),
            2,
            (XCF_MAX_RAW_BYTES as u32) + 8,
            0,
        );
        let mut bomb_frame = Vec::from(bytemuck::bytes_of(&bomb_hdr));
        bomb_frame.extend_from_slice(&[0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]);
        assert!(matches!(
            decode_header_and_raw_chunks(&bomb_frame),
            Err(XcfError::UnsupportedCompression(1))
        ));

        // Reject non-empty TAG_LAYM when LAY0 is empty.
        let mut pool = XcfStringPool::new();
        let (g_off, g_len) = pool.push("*Model_Space").unwrap();
        let mut empty_lay0_scene = XcfScene::empty_model();
        empty_lay0_scene.strings = pool.into_bytes();
        let orphan_extras = XcfStandaloneExtras {
            layout_meta: vec![XcfLayoutMetaRecord {
                layout_handle: 1,
                global_name_off: g_off,
                global_name_len: g_len,
            }],
            inline_rasters: Vec::new(),
        };
        assert!(matches!(
            empty_lay0_scene.encode_with_extras(
                &XcfAnalyticChunks::default(),
                &orphan_extras,
                XcfMode::Compact,
                XcfCompression::Raw,
            ),
            Err(XcfError::InvalidChunkRecordSize { tag: TAG_LAYM, .. })
        ));
    }
}
