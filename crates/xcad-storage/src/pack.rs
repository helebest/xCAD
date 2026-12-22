use crate::StorageError;
use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Optional instrumentation callback invoked right before each pack slice `sync_data()`.
pub type PackSyncHook = Arc<dyn Fn(VolumeKind, u32) + Send + Sync>;
use xxhash_rust::xxh3::{xxh3_64, Xxh3};

/// Four-byte magic identifier for XCPK pack slice headers.
pub const XCPK_MAGIC: [u8; 4] = *b"XCPK";

/// Current frozen XCPK slice header protocol version.
pub const XCPK_VERSION: u16 = 1;

/// Regular Pack Volume rolling threshold (64 MiB).
pub const PACK_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum permitted size of any single Pack Volume slice (256 MiB).
pub const MAX_SINGLE_SLICE_BYTES: u64 = 256 * 1024 * 1024;

const HEADER_SIZE_U64: u64 = 32;
const MAX_POOLED_HANDLES_PER_VOLUME: usize = 8;
const MAX_TOTAL_POOLED_HANDLES: usize = 32;

/// Six standard logical Pack storage volumes in xCAD.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum VolumeKind {
    Source = 1,
    Xcf2d = 2,
    ReviewMedia = 3,
    FontsXref = 4,
    Xcf3d = 5,
    Exports = 6,
}

impl VolumeKind {
    /// Logical volume `4` (`vol_4_*.xcpk`) used for fonts, xrefs, and companion raster assets.
    pub const RASTER: Self = Self::FontsXref;

    /// Returns all six logical volumes in numeric order.
    #[must_use]
    pub const fn all() -> [Self; 6] {
        [
            Self::Source,
            Self::Xcf2d,
            Self::ReviewMedia,
            Self::FontsXref,
            Self::Xcf3d,
            Self::Exports,
        ]
    }

    /// Parses a numeric volume identifier (`1..=6`).
    pub const fn from_u8(id: u8) -> Result<Self, StorageError> {
        match id {
            1 => Ok(Self::Source),
            2 => Ok(Self::Xcf2d),
            3 => Ok(Self::ReviewMedia),
            4 => Ok(Self::FontsXref),
            5 => Ok(Self::Xcf3d),
            6 => Ok(Self::Exports),
            other => Err(StorageError::InvalidVolumeKind(other)),
        }
    }

    /// Returns the numeric volume identifier (`1..=6`).
    #[must_use]
    pub const fn volume_id(self) -> u8 {
        self as u8
    }

    /// Returns the canonical label for this volume.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Xcf2d => "xcf2d",
            Self::ReviewMedia => "review_media",
            Self::FontsXref => "fonts_xref",
            Self::Xcf3d => "xcf3d",
            Self::Exports => "exports",
        }
    }
}

/// Payload compression codec stored inside an `XcpkSliceHeader`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum XcpkCodec {
    Raw = 0,
    Zstd = 1,
}

impl XcpkCodec {
    pub const fn from_u8(val: u8) -> Result<Self, StorageError> {
        match val {
            0 => Ok(Self::Raw),
            1 => Ok(Self::Zstd),
            other => Err(StorageError::InvalidCodec(other)),
        }
    }
}

/// Fixed 32-byte little-endian slice header (8-byte aligned, zero implicit padding).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct XcpkSliceHeader {
    pub magic: [u8; 4],
    pub version: u16,
    pub codec: u8,
    pub volume_kind: u8,
    pub stored_len: u64,
    pub raw_len: u64,
    pub checksum_xxh3: u64,
}

impl XcpkSliceHeader {
    #[must_use]
    pub const fn new(
        codec: XcpkCodec,
        volume_kind: VolumeKind,
        stored_len: u64,
        raw_len: u64,
        checksum_xxh3: u64,
    ) -> Self {
        Self {
            magic: XCPK_MAGIC,
            version: XCPK_VERSION,
            codec: codec as u8,
            volume_kind: volume_kind.volume_id(),
            stored_len,
            raw_len,
            checksum_xxh3,
        }
    }

    pub fn validate(&self, expected_kind: VolumeKind) -> Result<XcpkCodec, StorageError> {
        if self.magic != XCPK_MAGIC {
            return Err(StorageError::InvalidSliceHeader("invalid magic"));
        }
        if self.version != XCPK_VERSION {
            return Err(StorageError::InvalidSliceHeader("unsupported version"));
        }
        if self.volume_kind != expected_kind.volume_id() {
            return Err(StorageError::InvalidSliceHeader("volume kind mismatch"));
        }
        if self.stored_len > MAX_SINGLE_SLICE_BYTES || self.raw_len > MAX_SINGLE_SLICE_BYTES {
            return Err(StorageError::SliceTooLarge {
                len: self.stored_len.max(self.raw_len),
                max: MAX_SINGLE_SLICE_BYTES,
            });
        }
        let codec = XcpkCodec::from_u8(self.codec)?;
        if codec == XcpkCodec::Raw && self.stored_len != self.raw_len {
            return Err(StorageError::InvalidSliceHeader(
                "raw slice stored_len must equal raw_len",
            ));
        }
        Ok(codec)
    }
}

/// Locator pointing to a committed slice inside a Pack Volume file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XcpkSliceRef {
    pub volume_kind: VolumeKind,
    pub vol_seq: u32,
    pub offset: u64,
    pub stored_len: u64,
    pub raw_len: u64,
    pub codec: XcpkCodec,
    pub checksum_xxh3: u64,
}

#[derive(Clone, Copy, Debug)]
struct VolumeCursor {
    vol_seq: u32,
    current_offset: u64,
}

/// Cross-platform exact positional read loop handling partial/short reads on Unix (`pread`)
/// and Windows (`seek_read`).
fn read_exact_at(file: &File, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
    while !buf.is_empty() {
        #[cfg(unix)]
        let read_n = {
            use std::os::unix::fs::FileExt;
            file.read_at(buf, offset)?
        };
        #[cfg(windows)]
        let read_n = {
            use std::os::windows::fs::FileExt;
            file.seek_read(buf, offset)?
        };
        if read_n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "unexpected EOF while reading XCPK pack slice",
            ));
        }
        offset = offset
            .checked_add(read_n as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "pack offset overflow"))?;
        buf = &mut buf[read_n..];
    }
    Ok(())
}

/// Lightweight read-only `File` handle pool keyed by `(volume_kind_id, vol_seq)`.
/// Checking out an exclusive handle per concurrent reader eliminates Win32 `FILE_OBJECT`
/// lock contention on synchronous handles while bounding open file descriptors globally.
struct ReadHandlePoolState {
    buckets: HashMap<(u8, u32), Vec<File>>,
    total_idle: usize,
}

struct ReadHandlePool {
    state: Mutex<ReadHandlePoolState>,
}

impl ReadHandlePool {
    fn new() -> Self {
        Self {
            state: Mutex::new(ReadHandlePoolState {
                buckets: HashMap::new(),
                total_idle: 0,
            }),
        }
    }

    fn checkout(&self, key: (u8, u32), path: &Path) -> Result<PooledFile<'_>, StorageError> {
        let maybe_file = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| StorageError::LockPoisoned("read_handle_pool"))?;
            let popped = guard.buckets.get_mut(&key).and_then(Vec::pop);
            if popped.is_some() {
                guard.total_idle = guard.total_idle.saturating_sub(1);
            }
            popped
        };
        let file = match maybe_file {
            Some(f) => f,
            None => File::open(path)?,
        };
        Ok(PooledFile {
            pool: self,
            key,
            file: Some(file),
        })
    }

    fn release(&self, key: (u8, u32), file: File) {
        if let Ok(mut guard) = self.state.lock() {
            if guard.total_idle >= MAX_TOTAL_POOLED_HANDLES {
                return;
            }
            let bucket_len = guard.buckets.get(&key).map_or(0, Vec::len);
            if bucket_len < MAX_POOLED_HANDLES_PER_VOLUME {
                guard.buckets.entry(key).or_default().push(file);
                guard.total_idle += 1;
            }
        }
    }
}

struct PooledFile<'a> {
    pool: &'a ReadHandlePool,
    key: (u8, u32),
    file: Option<File>,
}

impl PooledFile<'_> {
    fn file(&self) -> Result<&File, StorageError> {
        self.file
            .as_ref()
            .ok_or(StorageError::InvalidSliceHeader("missing pooled handle"))
    }
}

impl Drop for PooledFile<'_> {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            self.pool.release(self.key, file);
        }
    }
}

/// Append-only, rolling Pack Volume store (`vol_<kind>_<seq>.xcpk`) with positional reads.
pub struct PackStore {
    root_dir: PathBuf,
    roll_threshold: u64,
    cursors: Mutex<HashMap<u8, VolumeCursor>>,
    readers: ReadHandlePool,
    sync_hook: Option<PackSyncHook>,
}

impl PackStore {
    /// Opens or creates a Pack Volume store using the default `PACK_MAX_BYTES` (64 MiB) threshold.
    pub fn open(root_dir: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::with_roll_threshold(root_dir, PACK_MAX_BYTES)
    }

    /// Opens or creates a Pack Volume store with a custom rolling threshold.
    pub fn with_roll_threshold(
        root_dir: impl AsRef<Path>,
        roll_threshold: u64,
    ) -> Result<Self, StorageError> {
        let root_dir = root_dir.as_ref().to_path_buf();
        fs::create_dir_all(&root_dir)?;
        let cursors = scan_existing_volumes(&root_dir)?;
        Ok(Self {
            root_dir,
            roll_threshold: roll_threshold.max(HEADER_SIZE_U64 + 1),
            cursors: Mutex::new(cursors),
            readers: ReadHandlePool::new(),
            sync_hook: None,
        })
    }

    /// Attaches a deterministic pre-`sync_data()` hook (used by fault-injection / stall tests).
    #[doc(hidden)]
    #[must_use]
    pub fn with_sync_hook(mut self, hook: PackSyncHook) -> Self {
        self.sync_hook = Some(hook);
        self
    }

    /// Returns the filesystem path for a specific logical volume and sequence number.
    #[must_use]
    pub fn volume_path(&self, kind: VolumeKind, vol_seq: u32) -> PathBuf {
        self.root_dir
            .join(format!("vol_{}_{:06}.xcpk", kind.volume_id(), vol_seq))
    }

    /// Appends an uncompressed `Raw(0)` slice.
    pub fn append_raw(
        &self,
        kind: VolumeKind,
        payload: &[u8],
    ) -> Result<XcpkSliceRef, StorageError> {
        let len = payload.len() as u64;
        self.append_precompressed(kind, XcpkCodec::Raw, payload, len)
    }

    /// Compresses `raw_payload` with Zstd and appends it as a `Zstd(1)` slice.
    pub fn append_zstd(
        &self,
        kind: VolumeKind,
        raw_payload: &[u8],
        compression_level: i32,
    ) -> Result<XcpkSliceRef, StorageError> {
        let raw_len = raw_payload.len() as u64;
        if raw_len > MAX_SINGLE_SLICE_BYTES {
            return Err(StorageError::SliceTooLarge {
                len: raw_len,
                max: MAX_SINGLE_SLICE_BYTES,
            });
        }
        let compressed = zstd::bulk::compress(raw_payload, compression_level)
            .map_err(|e| StorageError::DecompressionFailed(format!("zstd compress failed: {e}")))?;
        self.append_precompressed(kind, XcpkCodec::Zstd, &compressed, raw_len)
    }

    /// Appends a pre-encoded slice payload (either `Raw` or `Zstd`) into the appropriate volume.
    pub fn append_precompressed(
        &self,
        kind: VolumeKind,
        codec: XcpkCodec,
        stored_payload: &[u8],
        raw_len: u64,
    ) -> Result<XcpkSliceRef, StorageError> {
        let stored_len = stored_payload.len() as u64;
        if stored_len > MAX_SINGLE_SLICE_BYTES || raw_len > MAX_SINGLE_SLICE_BYTES {
            return Err(StorageError::SliceTooLarge {
                len: stored_len.max(raw_len),
                max: MAX_SINGLE_SLICE_BYTES,
            });
        }

        let checksum_xxh3 = xxh3_64(stored_payload);
        let header = XcpkSliceHeader::new(codec, kind, stored_len, raw_len, checksum_xxh3);

        self.write_slice_locked(kind, header, |file| {
            file.write_all(bytemuck::bytes_of(&header))?;
            file.write_all(stored_payload)?;
            Ok(())
        })
    }

    /// Streams a file from disk into a `Raw(0)` slice using a fixed 64 KiB buffer
    /// (supports large single slices up to `MAX_SINGLE_SLICE_BYTES` without loading into RAM).
    pub fn append_file_raw(
        &self,
        kind: VolumeKind,
        source_path: &Path,
    ) -> Result<XcpkSliceRef, StorageError> {
        let meta = fs::metadata(source_path)?;
        let raw_len = meta.len();
        if raw_len > MAX_SINGLE_SLICE_BYTES {
            return Err(StorageError::SliceTooLarge {
                len: raw_len,
                max: MAX_SINGLE_SLICE_BYTES,
            });
        }

        // First streaming pass to compute XXH3-64 checksum with bounded 64 KiB memory.
        let mut hasher = Xxh3::new();
        let mut src = File::open(source_path)?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut counted: u64 = 0;
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            counted = counted
                .checked_add(n as u64)
                .ok_or(StorageError::SliceTooLarge {
                    len: u64::MAX,
                    max: MAX_SINGLE_SLICE_BYTES,
                })?;
        }
        if counted != raw_len {
            return Err(StorageError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "source file length changed during streaming pack write",
            )));
        }
        let checksum_xxh3 = hasher.digest();
        let header = XcpkSliceHeader::new(XcpkCodec::Raw, kind, raw_len, raw_len, checksum_xxh3);

        src.seek(SeekFrom::Start(0))?;
        self.write_slice_locked(kind, header, |file| {
            file.write_all(bytemuck::bytes_of(&header))?;
            let mut verify_hasher = Xxh3::new();
            let mut written: u64 = 0;
            loop {
                let n = src.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                written = written.checked_add(n as u64).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "source grew beyond u64")
                })?;
                if written > raw_len {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "source file grew during streaming pack write",
                    ));
                }
                verify_hasher.update(&buf[..n]);
                file.write_all(&buf[..n])?;
            }
            if written != raw_len || verify_hasher.digest() != checksum_xxh3 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "source file mutated concurrently during streaming pack write",
                ));
            }
            Ok(())
        })
    }

    fn write_slice_locked<F>(
        &self,
        kind: VolumeKind,
        header: XcpkSliceHeader,
        write_fn: F,
    ) -> Result<XcpkSliceRef, StorageError>
    where
        F: FnOnce(&mut File) -> io::Result<()>,
    {
        let slice_disk_len =
            HEADER_SIZE_U64
                .checked_add(header.stored_len)
                .ok_or(StorageError::SliceTooLarge {
                    len: u64::MAX,
                    max: MAX_SINGLE_SLICE_BYTES,
                })?;

        let mut cursors = self
            .cursors
            .lock()
            .map_err(|_| StorageError::LockPoisoned("pack_cursors"))?;
        let cursor = cursors.entry(kind.volume_id()).or_insert(VolumeCursor {
            vol_seq: 1,
            current_offset: 0,
        });

        let oversized_single_slice = slice_disk_len > self.roll_threshold;
        if oversized_single_slice {
            if cursor.current_offset > 0 {
                cursor.vol_seq = cursor.vol_seq.saturating_add(1);
                cursor.current_offset = 0;
            }
        } else if cursor.current_offset > 0
            && cursor.current_offset.saturating_add(slice_disk_len) > self.roll_threshold
        {
            cursor.vol_seq = cursor.vol_seq.saturating_add(1);
            cursor.current_offset = 0;
        }

        let target_seq = cursor.vol_seq;
        let target_offset = cursor.current_offset;
        let vol_path = self.volume_path(kind, target_seq);

        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&vol_path)?;
        file.seek(SeekFrom::Start(target_offset))?;
        if let Err(err) = write_fn(&mut file) {
            let _ = file.set_len(target_offset);
            let _ = file.sync_data();
            return Err(StorageError::Io(err));
        }
        file.flush()?;
        if let Some(ref hook) = self.sync_hook {
            hook(kind, target_seq);
        }
        file.sync_data()?;

        if oversized_single_slice {
            // Dedicate this volume exclusively to the oversized slice; roll next writes to seq + 1.
            cursor.vol_seq = target_seq.saturating_add(1);
            cursor.current_offset = 0;
        } else {
            cursor.current_offset = target_offset.saturating_add(slice_disk_len);
        }

        let codec = XcpkCodec::from_u8(header.codec)?;
        Ok(XcpkSliceRef {
            volume_kind: kind,
            vol_seq: target_seq,
            offset: target_offset,
            stored_len: header.stored_len,
            raw_len: header.raw_len,
            codec,
            checksum_xxh3: header.checksum_xxh3,
        })
    }

    /// Reads and validates only the 32-byte `XcpkSliceHeader` at `(kind, vol_seq, offset)`
    /// in `O(1)` I/O without reading or verifying the slice payload.
    pub fn read_slice_header_at(
        &self,
        kind: VolumeKind,
        vol_seq: u32,
        offset: u64,
    ) -> Result<XcpkSliceHeader, StorageError> {
        let vol_path = self.volume_path(kind, vol_seq);
        let handle = self
            .readers
            .checkout((kind.volume_id(), vol_seq), &vol_path)?;
        let file = handle.file()?;

        let mut hdr_bytes = [0u8; 32];
        read_exact_at(file, offset, &mut hdr_bytes)?;
        let header: XcpkSliceHeader = bytemuck::pod_read_unaligned(&hdr_bytes);
        let _codec = header.validate(kind)?;
        Ok(header)
    }

    /// Reads and verifies the stored (on-disk) payload bytes and header at `(kind, vol_seq, offset)`.
    pub fn read_slice_at(
        &self,
        kind: VolumeKind,
        vol_seq: u32,
        offset: u64,
    ) -> Result<(XcpkSliceHeader, Vec<u8>), StorageError> {
        let vol_path = self.volume_path(kind, vol_seq);
        let handle = self
            .readers
            .checkout((kind.volume_id(), vol_seq), &vol_path)?;
        let file = handle.file()?;

        let mut hdr_bytes = [0u8; 32];
        read_exact_at(file, offset, &mut hdr_bytes)?;
        let header: XcpkSliceHeader = bytemuck::pod_read_unaligned(&hdr_bytes);
        let _codec = header.validate(kind)?;

        let stored_len_usize =
            usize::try_from(header.stored_len).map_err(|_| StorageError::SliceTooLarge {
                len: header.stored_len,
                max: MAX_SINGLE_SLICE_BYTES,
            })?;
        let mut stored = vec![0u8; stored_len_usize];
        let data_offset = offset
            .checked_add(HEADER_SIZE_U64)
            .ok_or(StorageError::InvalidSliceHeader("offset overflow"))?;
        read_exact_at(file, data_offset, &mut stored)?;

        let actual_checksum = xxh3_64(&stored);
        if actual_checksum != header.checksum_xxh3 {
            return Err(StorageError::ChecksumMismatch {
                expected: header.checksum_xxh3,
                actual: actual_checksum,
            });
        }

        Ok((header, stored))
    }

    /// Reads and verifies the stored payload referenced by `slice_ref`.
    pub fn read_slice_stored(
        &self,
        slice_ref: &XcpkSliceRef,
    ) -> Result<(XcpkSliceHeader, Vec<u8>), StorageError> {
        let (header, stored) =
            self.read_slice_at(slice_ref.volume_kind, slice_ref.vol_seq, slice_ref.offset)?;
        if XcpkCodec::from_u8(header.codec)? != slice_ref.codec
            || header.stored_len != slice_ref.stored_len
            || header.raw_len != slice_ref.raw_len
            || header.checksum_xxh3 != slice_ref.checksum_xxh3
        {
            return Err(StorageError::InvalidSliceHeader(
                "slice metadata does not match header",
            ));
        }
        Ok((header, stored))
    }

    /// Reads, verifies, and (if Zstd-compressed) decompresses the slice payload to raw bytes.
    pub fn read_slice_decoded(
        &self,
        kind: VolumeKind,
        vol_seq: u32,
        offset: u64,
    ) -> Result<Vec<u8>, StorageError> {
        let (header, stored) = self.read_slice_at(kind, vol_seq, offset)?;
        let codec = header.validate(kind)?;
        match codec {
            XcpkCodec::Raw => Ok(stored),
            XcpkCodec::Zstd => {
                let raw_cap =
                    usize::try_from(header.raw_len).map_err(|_| StorageError::SliceTooLarge {
                        len: header.raw_len,
                        max: MAX_SINGLE_SLICE_BYTES,
                    })?;
                let decoded = zstd::bulk::decompress(&stored, raw_cap)
                    .map_err(|e| StorageError::DecompressionFailed(e.to_string()))?;
                if decoded.len() as u64 != header.raw_len {
                    return Err(StorageError::DecompressionFailed(format!(
                        "raw length mismatch: expected {}, got {}",
                        header.raw_len,
                        decoded.len()
                    )));
                }
                Ok(decoded)
            }
        }
    }

    /// Reads an exact byte sub-range `[range_start, range_start + range_len)` from an
    /// `XcpkCodec::Raw` slice in `O(range_len)` I/O without loading the entire slice.
    pub fn read_slice_raw_range(
        &self,
        kind: VolumeKind,
        vol_seq: u32,
        offset: u64,
        range_start: u64,
        range_len: usize,
    ) -> Result<(XcpkSliceHeader, Vec<u8>), StorageError> {
        let vol_path = self.volume_path(kind, vol_seq);
        let handle = self
            .readers
            .checkout((kind.volume_id(), vol_seq), &vol_path)?;
        let file = handle.file()?;

        let mut hdr_bytes = [0u8; 32];
        read_exact_at(file, offset, &mut hdr_bytes)?;
        let header: XcpkSliceHeader = bytemuck::pod_read_unaligned(&hdr_bytes);
        let codec = header.validate(kind)?;
        if codec != XcpkCodec::Raw {
            return Err(StorageError::InvalidCodec(header.codec));
        }

        let range_end = range_start
            .checked_add(range_len as u64)
            .ok_or(StorageError::InvalidSliceHeader("range overflow"))?;
        if range_end > header.stored_len {
            return Err(StorageError::InvalidSliceHeader("range out of bounds"));
        }

        let data_offset = offset
            .checked_add(HEADER_SIZE_U64)
            .and_then(|o| o.checked_add(range_start))
            .ok_or(StorageError::InvalidSliceHeader("offset overflow"))?;
        let mut buf = vec![0u8; range_len];
        if range_len > 0 {
            read_exact_at(file, data_offset, &mut buf)?;
        }
        Ok((header, buf))
    }
}

fn scan_existing_volumes(root_dir: &Path) -> Result<HashMap<u8, VolumeCursor>, StorageError> {
    let mut cursors: HashMap<u8, VolumeCursor> = HashMap::new();
    for entry in fs::read_dir(root_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(rest) = name_str.strip_prefix("vol_") else {
            continue;
        };
        let Some(stem) = rest.strip_suffix(".xcpk") else {
            continue;
        };
        let Some((kind_str, seq_str)) = stem.split_once('_') else {
            continue;
        };
        let (Ok(kind_id), Ok(vol_seq)) = (kind_str.parse::<u8>(), seq_str.parse::<u32>()) else {
            continue;
        };
        if VolumeKind::from_u8(kind_id).is_err() || vol_seq == 0 {
            continue;
        }
        let len = entry.metadata()?.len();
        let replace = match cursors.get(&kind_id) {
            None => true,
            Some(existing) => vol_seq > existing.vol_seq,
        };
        if replace {
            cursors.insert(
                kind_id,
                VolumeCursor {
                    vol_seq,
                    current_offset: len,
                },
            );
        }
    }
    Ok(cursors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{align_of, offset_of, size_of};
    use proptest::prelude::*;
    use std::sync::Arc;
    use std::thread;
    use tempfile::TempDir;

    #[test]
    fn xcpk_header_layout_is_32_bytes_align_8() {
        assert_eq!(size_of::<XcpkSliceHeader>(), 32);
        assert_eq!(align_of::<XcpkSliceHeader>(), 8);
        assert_eq!(offset_of!(XcpkSliceHeader, magic), 0);
        assert_eq!(offset_of!(XcpkSliceHeader, version), 4);
        assert_eq!(offset_of!(XcpkSliceHeader, codec), 6);
        assert_eq!(offset_of!(XcpkSliceHeader, volume_kind), 7);
        assert_eq!(offset_of!(XcpkSliceHeader, stored_len), 8);
        assert_eq!(offset_of!(XcpkSliceHeader, raw_len), 16);
        assert_eq!(offset_of!(XcpkSliceHeader, checksum_xxh3), 24);
    }

    #[test]
    fn pack_limit_and_volumes_match_spec() {
        assert_eq!(PACK_MAX_BYTES, 64 * 1024 * 1024);
        assert_eq!(MAX_SINGLE_SLICE_BYTES, 256 * 1024 * 1024);
        let all = VolumeKind::all();
        assert_eq!(all.len(), 6);
        assert_eq!(all[0].volume_id(), 1);
        assert_eq!(all[0].label(), "source");
        assert_eq!(all[5].volume_id(), 6);
        assert_eq!(all[5].label(), "exports");
    }

    #[test]
    fn oversized_single_slice_gets_dedicated_volume_and_rolls_next() {
        let dir = TempDir::new().unwrap();
        // Use a 1024-byte roll threshold to test oversized slice > threshold quickly and deterministically.
        let store = PackStore::with_roll_threshold(dir.path(), 1024).unwrap();

        let s1 = store.append_raw(VolumeKind::Source, &[1u8; 400]).unwrap();
        assert_eq!(s1.vol_seq, 1);
        assert_eq!(s1.offset, 0);

        // Oversized slice (2048 B > 1024 B) must roll into its own dedicated volume (vol 2, offset 0).
        let big_payload = vec![0x7Au8; 2048];
        let s_big = store.append_raw(VolumeKind::Source, &big_payload).unwrap();
        assert_eq!(s_big.vol_seq, 2);
        assert_eq!(s_big.offset, 0);

        // Next small slice must roll into vol 3 so vol 2 stays exclusively for s_big.
        let s3 = store.append_raw(VolumeKind::Source, &[3u8; 100]).unwrap();
        assert_eq!(s3.vol_seq, 3);
        assert_eq!(s3.offset, 0);

        assert_eq!(
            store
                .read_slice_decoded(VolumeKind::Source, s1.vol_seq, s1.offset)
                .unwrap(),
            vec![1u8; 400]
        );
        assert_eq!(
            store
                .read_slice_decoded(VolumeKind::Source, s_big.vol_seq, s_big.offset)
                .unwrap(),
            big_payload
        );
        assert_eq!(
            store
                .read_slice_decoded(VolumeKind::Source, s3.vol_seq, s3.offset)
                .unwrap(),
            vec![3u8; 100]
        );
    }

    #[test]
    fn read_slice_header_at_returns_validated_raw_len_for_raw_and_zstd_slices() {
        let dir = TempDir::new().unwrap();
        let store = PackStore::open(dir.path()).unwrap();

        let raw_payload = vec![0x42u8; 1_234];
        let s_raw = store.append_raw(VolumeKind::Source, &raw_payload).unwrap();
        let h_raw = store
            .read_slice_header_at(VolumeKind::Source, s_raw.vol_seq, s_raw.offset)
            .unwrap();
        assert_eq!(h_raw.raw_len, 1_234);
        assert_eq!(h_raw.stored_len, 1_234);

        let zstd_payload = vec![0x55u8; 8_192];
        let s_zstd = store
            .append_zstd(VolumeKind::Source, &zstd_payload, 3)
            .unwrap();
        let h_zstd = store
            .read_slice_header_at(VolumeKind::Source, s_zstd.vol_seq, s_zstd.offset)
            .unwrap();
        assert_eq!(h_zstd.raw_len, 8_192);
        assert!(h_zstd.stored_len < h_zstd.raw_len);

        // Wrong volume kind or missing volume returns Err cleanly.
        assert!(store
            .read_slice_header_at(VolumeKind::Xcf2d, s_raw.vol_seq, s_raw.offset)
            .is_err());
        assert!(store
            .read_slice_header_at(VolumeKind::Source, 99, 0)
            .is_err());
    }

    #[test]
    fn default_64mib_threshold_handles_over_64mib_single_slice_via_streaming() {
        let dir = TempDir::new().unwrap();
        let store = PackStore::open(dir.path()).unwrap();

        let small = store
            .append_raw(VolumeKind::Source, b"small-source")
            .unwrap();
        assert_eq!(small.vol_seq, 1);

        // Create a 65 MiB temporary file (> 64 MiB PACK_MAX_BYTES) and stream it into vol=1.
        let src_path = dir.path().join("large_65mib.bin");
        let chunk = vec![0x55u8; 1024 * 1024];
        {
            let mut f = File::create(&src_path).unwrap();
            for _ in 0..65 {
                f.write_all(&chunk).unwrap();
            }
            f.flush().unwrap();
        }
        let big_ref = store
            .append_file_raw(VolumeKind::Source, &src_path)
            .unwrap();
        assert_eq!(big_ref.vol_seq, 2);
        assert_eq!(big_ref.offset, 0);
        assert_eq!(big_ref.raw_len, 65 * 1024 * 1024);

        let after = store.append_raw(VolumeKind::Source, b"after-big").unwrap();
        assert_eq!(after.vol_seq, 3);
        assert_eq!(after.offset, 0);

        let (hdr, stored) = store.read_slice_stored(&big_ref).unwrap();
        assert_eq!(hdr.raw_len, 65 * 1024 * 1024);
        assert_eq!(stored.len(), 65 * 1024 * 1024);
        assert_eq!(stored[0], 0x55);
        assert_eq!(stored[stored.len() - 1], 0x55);
    }

    #[test]
    fn zstd_slice_roundtrip_and_corruption_detection() {
        let dir = TempDir::new().unwrap();
        let store = PackStore::open(dir.path()).unwrap();
        let raw = b"XCF1-sample-repeated-payload-".repeat(200);
        let sref = store.append_zstd(VolumeKind::Xcf2d, &raw, 3).unwrap();
        assert_eq!(sref.codec, XcpkCodec::Zstd);
        assert!(sref.stored_len < sref.raw_len);
        let decoded = store
            .read_slice_decoded(VolumeKind::Xcf2d, sref.vol_seq, sref.offset)
            .unwrap();
        assert_eq!(decoded, raw);

        // Corrupt a byte inside the stored payload on disk.
        let vol_path = store.volume_path(VolumeKind::Xcf2d, sref.vol_seq);
        let mut bytes = fs::read(&vol_path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        fs::write(&vol_path, bytes).unwrap();

        let err = store
            .read_slice_decoded(VolumeKind::Xcf2d, sref.vol_seq, sref.offset)
            .unwrap_err();
        assert!(matches!(err, StorageError::ChecksumMismatch { .. }));
    }

    // P-06: Pack regular rolling, oversized dedicated volumes, and multi-threaded random-order pread consistency.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p06_pack_rolling_and_multithreaded_pread_consistency(
            roll_threshold in 128u64..1024u64,
            payloads in prop::collection::vec((any::<bool>(), prop::collection::vec(any::<u8>(), 0..1536)), 1..16),
            read_order_seed in any::<u64>(),
        ) {
            let dir = TempDir::new().unwrap();
            let store = Arc::new(PackStore::with_roll_threshold(dir.path(), roll_threshold).unwrap());
            let mut entries = Vec::with_capacity(payloads.len());

            for (use_zstd, data) in payloads {
                let sref = if use_zstd {
                    store.append_zstd(VolumeKind::Xcf2d, &data, 1).unwrap()
                } else {
                    store.append_raw(VolumeKind::Xcf2d, &data).unwrap()
                };
                entries.push((sref, data));
            }

            let entries = Arc::new(entries);
            let mut handles = Vec::new();
            for worker in 0..4u64 {
                let store_c = Arc::clone(&store);
                let entries_c = Arc::clone(&entries);
                handles.push(thread::spawn(move || {
                    let n = entries_c.len();
                    for step in 0..n {
                        let idx = ((read_order_seed
                            .wrapping_add(worker.wrapping_mul(31))
                            .wrapping_add((step as u64).wrapping_mul(17))) as usize)
                            % n;
                        let (sref, expected) = &entries_c[idx];
                        let got = store_c
                            .read_slice_decoded(sref.volume_kind, sref.vol_seq, sref.offset)
                            .unwrap();
                        assert_eq!(&got, expected);
                    }
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
        }
    }
}
