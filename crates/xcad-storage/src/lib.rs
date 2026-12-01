pub mod pack;
pub mod repo;

pub use pack::{
    PackStore, VolumeKind, XcpkCodec, XcpkSliceHeader, XcpkSliceRef, MAX_SINGLE_SLICE_BYTES,
    PACK_MAX_BYTES, XCPK_MAGIC, XCPK_VERSION,
};
pub use repo::{
    sql_i64_to_u64, u64_to_sql_i64, DocumentDetail, DocumentSummary, IncompleteLayoutRecord,
    LayoutRecord, LayoutTileRecord, NewDocumentInput, NewLayoutInput, NewLayoutTileInput,
    NewLayoutV2Input, NewLayoutV3Input, NewRevisionInput, OutdatedLayoutItem,
    OutdatedRevisionRecord, RasterAssetRecord, RevisionRecord, StorageRepo,
    CURRENT_XCF_ENCODER_VERSION, XCAD_SCHEMA_VERSION,
};

use std::fmt;

/// Unified error type for `xcad-storage` pack and SQLite operations.
#[derive(Debug)]
pub enum StorageError {
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
    InvalidVolumeKind(u8),
    InvalidCodec(u8),
    SliceTooLarge { len: u64, max: u64 },
    InvalidSliceHeader(&'static str),
    ChecksumMismatch { expected: u64, actual: u64 },
    DecompressionFailed(String),
    LockPoisoned(&'static str),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "storage I/O error: {e}"),
            Self::Sqlite(e) => write!(f, "storage SQLite error: {e}"),
            Self::InvalidVolumeKind(v) => write!(f, "invalid pack volume kind: {v}"),
            Self::InvalidCodec(c) => write!(f, "invalid pack codec: {c}"),
            Self::SliceTooLarge { len, max } => {
                write!(f, "pack slice length {len} exceeds maximum {max}")
            }
            Self::InvalidSliceHeader(msg) => write!(f, "invalid XCPK slice header: {msg}"),
            Self::ChecksumMismatch { expected, actual } => {
                write!(
                    f,
                    "XCPK slice checksum mismatch: expected {expected:#018x}, got {actual:#018x}"
                )
            }
            Self::DecompressionFailed(msg) => write!(f, "XCPK decompression failed: {msg}"),
            Self::LockPoisoned(label) => write!(f, "storage lock poisoned: {label}"),
        }
    }
}

impl std::error::Error for StorageError {}

impl From<std::io::Error> for StorageError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<rusqlite::Error> for StorageError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Sqlite(value)
    }
}
