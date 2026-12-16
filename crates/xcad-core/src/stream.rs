use crate::xcf::{
    decode_header_and_raw_chunks, is_chunk_allowed_for_mode, read_str, validate_arc_record,
    validate_inline_raster_header, validate_ring_loop_record, validate_ring_record,
    validate_ring_vertex_record, validate_seg_record, validate_subframe_entry, xcf_align8,
    XcfArcRecord, XcfCharBox, XcfChunkHeader, XcfClipVertex, XcfCompression, XcfEntityRecord,
    XcfError, XcfHeader, XcfImageRecord, XcfInlineRasterHeader, XcfLayerRecord, XcfLayoutEntry,
    XcfLayoutMetaRecord, XcfLineRecord, XcfMode, XcfRingLoop, XcfRingRecord, XcfRingVertex,
    XcfSceneHead, XcfSearchRun, XcfSnapSegRecord, XcfSubframeEntry, XcfTextRecord, XcfTileEntry,
    XcfTriRecord, XcfViewportRecord, LAYOUT_FLAG_ACTIVE, LAYOUT_FLAG_UCSICON_OFF,
    ORDER_RESERVED_MASK, TAG_ARC0, TAG_BLOB, TAG_CHR0, TAG_ENT0, TAG_HEAD, TAG_IMG0, TAG_LAY0,
    TAG_LAYM, TAG_LIN0, TAG_LYR0, TAG_RAS0, TAG_RNG0, TAG_RNL0, TAG_RNV0, TAG_SEG0, TAG_SRH0,
    TAG_STR0, TAG_SUBF, TAG_TIL0, TAG_TRI0, TAG_TXT0, TAG_VPC0, TAG_VPT0, XCF_MAGIC,
    XCF_MAX_RAW_BYTES, XCF_PROTOCOL_VERSION,
};
use core::mem::size_of;
use xxhash_rust::xxh3::Xxh3;

/// Compact metadata for a validated chunk inside a Raw(0) XCF frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexedChunk {
    pub tag: [u8; 4],
    /// Byte offset of chunk payload relative to the start of the XCF frame (`>= 40`).
    pub payload_offset: u32,
    /// Unpadded payload length in bytes.
    pub payload_len: u32,
}

/// Contiguous primitive index run grouped by layer or viewport ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexRange {
    pub key: u32,
    pub start: u32,
    pub count: u32,
}

/// Finalized chunk directory and layer/viewport index ranges from streaming validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XcfStreamIndex {
    pub chunks: Vec<IndexedChunk>,
    pub line_layer_ranges: Vec<IndexRange>,
    pub line_vp_ranges: Vec<IndexRange>,
    pub tri_layer_ranges: Vec<IndexRange>,
    pub tri_vp_ranges: Vec<IndexRange>,
    pub text_layer_ranges: Vec<IndexRange>,
    pub text_vp_ranges: Vec<IndexRange>,
}

impl XcfStreamIndex {
    /// Packs the index into a compact flat `Vec<u32>` for zero-overhead WASM transfer:
    /// `[chunk_count, line_lyr_n, line_vp_n, tri_lyr_n, tri_vp_n, text_lyr_n, text_vp_n, ...]`
    #[must_use]
    pub fn to_flat_u32(&self) -> Vec<u32> {
        let total = 7
            + self.chunks.len() * 3
            + (self.line_layer_ranges.len()
                + self.line_vp_ranges.len()
                + self.tri_layer_ranges.len()
                + self.tri_vp_ranges.len()
                + self.text_layer_ranges.len()
                + self.text_vp_ranges.len())
                * 3;
        let mut out = Vec::with_capacity(total);
        out.push(self.chunks.len() as u32);
        out.push(self.line_layer_ranges.len() as u32);
        out.push(self.line_vp_ranges.len() as u32);
        out.push(self.tri_layer_ranges.len() as u32);
        out.push(self.tri_vp_ranges.len() as u32);
        out.push(self.text_layer_ranges.len() as u32);
        out.push(self.text_vp_ranges.len() as u32);

        for c in &self.chunks {
            out.push(u32::from_le_bytes(c.tag));
            out.push(c.payload_offset);
            out.push(c.payload_len);
        }
        for table in [
            &self.line_layer_ranges,
            &self.line_vp_ranges,
            &self.tri_layer_ranges,
            &self.tri_vp_ranges,
            &self.text_layer_ranges,
            &self.text_vp_ranges,
        ] {
            for r in table {
                out.push(r.key);
                out.push(r.start);
                out.push(r.count);
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamState {
    Header,
    ChunkHeader,
    ChunkPayload,
    ChunkPadding,
}

fn push_range(ranges: &mut Vec<IndexRange>, key: u32, idx: u32) {
    if let Some(last) = ranges.last_mut() {
        if last.key == key && last.start.saturating_add(last.count) == idx {
            last.count = last.count.saturating_add(1);
            return;
        }
    }
    ranges.push(IndexRange {
        key,
        start: idx,
        count: 1,
    });
}

fn expected_record_size(tag: [u8; 4]) -> Option<usize> {
    match tag {
        TAG_HEAD => Some(size_of::<XcfSceneHead>()),
        TAG_LAY0 => Some(size_of::<XcfLayoutEntry>()),
        TAG_LAYM => Some(size_of::<XcfLayoutMetaRecord>()),
        TAG_LYR0 => Some(size_of::<XcfLayerRecord>()),
        TAG_VPT0 => Some(size_of::<XcfViewportRecord>()),
        TAG_VPC0 => Some(size_of::<XcfClipVertex>()),
        TAG_IMG0 => Some(size_of::<XcfImageRecord>()),
        TAG_TIL0 => Some(size_of::<XcfTileEntry>()),
        TAG_SUBF => Some(size_of::<XcfSubframeEntry>()),
        TAG_LIN0 => Some(size_of::<XcfLineRecord>()),
        TAG_TRI0 => Some(size_of::<XcfTriRecord>()),
        TAG_TXT0 => Some(size_of::<XcfTextRecord>()),
        TAG_ENT0 => Some(size_of::<XcfEntityRecord>()),
        TAG_SRH0 => Some(size_of::<XcfSearchRun>()),
        TAG_CHR0 => Some(size_of::<XcfCharBox>()),
        TAG_ARC0 => Some(size_of::<XcfArcRecord>()),
        TAG_SEG0 => Some(size_of::<XcfSnapSegRecord>()),
        TAG_RNG0 => Some(size_of::<XcfRingRecord>()),
        TAG_RNL0 => Some(size_of::<XcfRingLoop>()),
        TAG_RNV0 => Some(size_of::<XcfRingVertex>()),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
enum RasStreamState {
    Header { buf: [u8; 16], filled: usize },
    Data { remaining: usize, pad: usize },
    Pad { remaining: usize },
}

/// O(1)-memory streaming validator and chunk/range indexer for `XCF v1` `Raw(0)` frames.
///
/// Processes arbitrary small byte slices so large JS-owned `ArrayBuffer` payloads never need
/// to be copied wholesale into WebAssembly linear memory.
pub struct XcfStreamValidator {
    state: StreamState,
    header_buf: [u8; 32],
    header_filled: usize,
    header: Option<XcfHeader>,
    hasher: Xxh3,
    frame_offset: usize,
    payload_bytes_seen: usize,

    chunk_hdr_buf: [u8; 8],
    chunk_hdr_filled: usize,
    cur_tag: [u8; 4],
    cur_payload_remaining: usize,
    cur_padding_remaining: usize,

    rec_buf: [u8; 112],
    rec_filled: usize,
    cur_rec_size: usize,

    has_head: bool,
    has_str0: bool,
    has_subf: bool,
    has_blob: bool,
    blob_range: Option<(u64, u64)>,
    subf_ranges: Vec<(u64, u32)>,
    lay0_count: usize,
    laym_count: usize,
    ras_state: RasStreamState,
    str0_len: usize,
    /// Captured `STR0` bytes so streaming validation verifies exact UTF-8 boundaries across
    /// `LAY0`/`LYR0`/`TXT0`/`IMG0`/`SRH0` and `SRH0` `chr_count == chars().count()` parity.
    str0_bytes: Vec<u8>,
    str_refs: Vec<(u32, u32)>,
    search_runs_meta: Vec<(u32, u32, u32)>,
    total_srh_bytes: usize,
    vpc_count: usize,
    chr_count: usize,
    rnl_count: usize,
    rnv_count: usize,
    max_clip_end: usize,
    max_chr_end: usize,
    max_rnl_end: usize,
    max_rnv_end: usize,
    max_str_end: usize,

    line_idx: u32,
    tri_idx: u32,
    text_idx: u32,

    chunks: Vec<IndexedChunk>,
    line_layer_ranges: Vec<IndexRange>,
    line_vp_ranges: Vec<IndexRange>,
    tri_layer_ranges: Vec<IndexRange>,
    tri_vp_ranges: Vec<IndexRange>,
    text_layer_ranges: Vec<IndexRange>,
    text_vp_ranges: Vec<IndexRange>,
}

impl Default for XcfStreamValidator {
    fn default() -> Self {
        Self::new()
    }
}

impl XcfStreamValidator {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: StreamState::Header,
            header_buf: [0; 32],
            header_filled: 0,
            header: None,
            hasher: Xxh3::new(),
            frame_offset: 0,
            payload_bytes_seen: 0,
            chunk_hdr_buf: [0; 8],
            chunk_hdr_filled: 0,
            cur_tag: [0; 4],
            cur_payload_remaining: 0,
            cur_padding_remaining: 0,
            rec_buf: [0; 112],
            rec_filled: 0,
            cur_rec_size: 0,
            has_head: false,
            has_str0: false,
            has_subf: false,
            has_blob: false,
            blob_range: None,
            subf_ranges: Vec::new(),
            lay0_count: 0,
            laym_count: 0,
            ras_state: RasStreamState::Header {
                buf: [0; 16],
                filled: 0,
            },
            str0_len: 0,
            str0_bytes: Vec::new(),
            str_refs: Vec::new(),
            search_runs_meta: Vec::new(),
            total_srh_bytes: 0,
            vpc_count: 0,
            chr_count: 0,
            rnl_count: 0,
            rnv_count: 0,
            max_clip_end: 0,
            max_chr_end: 0,
            max_rnl_end: 0,
            max_rnv_end: 0,
            max_str_end: 0,
            line_idx: 0,
            tri_idx: 0,
            text_idx: 0,
            chunks: Vec::new(),
            line_layer_ranges: Vec::new(),
            line_vp_ranges: Vec::new(),
            tri_layer_ranges: Vec::new(),
            tri_vp_ranges: Vec::new(),
            text_layer_ranges: Vec::new(),
            text_vp_ranges: Vec::new(),
        }
    }

    /// Feeds the next slice of an `XCF Raw(0)` frame into the streaming validator.
    pub fn push(&mut self, mut bytes: &[u8]) -> Result<(), XcfError> {
        while !bytes.is_empty() {
            match self.state {
                StreamState::Header => {
                    let need = 32 - self.header_filled;
                    let take = need.min(bytes.len());
                    self.header_buf[self.header_filled..self.header_filled + take]
                        .copy_from_slice(&bytes[..take]);
                    self.header_filled += take;
                    self.frame_offset += take;
                    bytes = &bytes[take..];

                    if self.header_filled == 32 {
                        let hdr: XcfHeader = bytemuck::pod_read_unaligned(&self.header_buf);
                        if hdr.magic != XCF_MAGIC {
                            return Err(XcfError::InvalidMagic(hdr.magic));
                        }
                        if hdr.version != XCF_PROTOCOL_VERSION {
                            return Err(XcfError::UnsupportedVersion(hdr.version));
                        }
                        if hdr.reserved != 0 {
                            return Err(XcfError::NonZeroHeaderReserved(hdr.reserved));
                        }
                        let mode = hdr.mode()?;
                        let comp = hdr.compression()?;
                        if comp != XcfCompression::Raw {
                            return Err(XcfError::UnsupportedCompression(comp as u8));
                        }
                        if !hdr.raw_byte_len.is_multiple_of(8) {
                            return Err(XcfError::UnalignedRawByteLen(hdr.raw_byte_len));
                        }
                        let raw_len = usize::try_from(hdr.raw_byte_len)
                            .map_err(|_| XcfError::RawByteLenExceedsLimit(hdr.raw_byte_len))?;
                        if mode != XcfMode::ProgressiveArchive && raw_len > XCF_MAX_RAW_BYTES {
                            return Err(XcfError::RawByteLenExceedsLimit(hdr.raw_byte_len));
                        }
                        let mut normalized = hdr;
                        normalized.checksum_xxh3 = 0;
                        self.hasher.update(bytemuck::bytes_of(&normalized));
                        self.header = Some(hdr);
                        self.state = StreamState::ChunkHeader;
                    }
                }
                StreamState::ChunkHeader => {
                    let hdr = self.header.ok_or(XcfError::TruncatedHeader)?;
                    let raw_len = hdr.raw_byte_len as usize;
                    let need = 8 - self.chunk_hdr_filled;
                    let take = need.min(bytes.len());
                    let next_payload_seen = self
                        .payload_bytes_seen
                        .checked_add(take)
                        .ok_or(XcfError::LengthOverflow)?;
                    if next_payload_seen > raw_len {
                        return Err(XcfError::PayloadLengthMismatch {
                            expected: raw_len,
                            actual: next_payload_seen,
                        });
                    }
                    self.hasher.update(&bytes[..take]);
                    self.chunk_hdr_buf[self.chunk_hdr_filled..self.chunk_hdr_filled + take]
                        .copy_from_slice(&bytes[..take]);
                    self.chunk_hdr_filled += take;
                    self.payload_bytes_seen = next_payload_seen;
                    self.frame_offset += take;
                    bytes = &bytes[take..];

                    if self.chunk_hdr_filled == 8 {
                        if self.chunks.len() as u64 >= u64::from(hdr.chunk_count) {
                            return Err(XcfError::ChunkCountMismatch {
                                expected: hdr.chunk_count,
                                actual: hdr.chunk_count.saturating_add(1),
                            });
                        }
                        let chunk_hdr: XcfChunkHeader =
                            bytemuck::pod_read_unaligned(&self.chunk_hdr_buf);
                        self.chunk_hdr_filled = 0;
                        let payload_len = usize::try_from(chunk_hdr.payload_len).map_err(|_| {
                            XcfError::TruncatedChunkPayload {
                                tag: chunk_hdr.tag,
                                offset: self.payload_bytes_seen.saturating_sub(8),
                            }
                        })?;
                        let aligned_len = payload_len.checked_add(7).map(|n| n & !7).ok_or(
                            XcfError::TruncatedChunkPayload {
                                tag: chunk_hdr.tag,
                                offset: self.payload_bytes_seen.saturating_sub(8),
                            },
                        )?;
                        let end_pos = self.payload_bytes_seen.checked_add(aligned_len).ok_or(
                            XcfError::TruncatedChunkPayload {
                                tag: chunk_hdr.tag,
                                offset: self.payload_bytes_seen.saturating_sub(8),
                            },
                        )?;
                        if end_pos > raw_len {
                            return Err(XcfError::TruncatedChunkPayload {
                                tag: chunk_hdr.tag,
                                offset: self.payload_bytes_seen.saturating_sub(8),
                            });
                        }

                        let mode = hdr.mode()?;
                        if !is_chunk_allowed_for_mode(mode, chunk_hdr.tag) {
                            return Err(XcfError::DisallowedChunkForMode {
                                mode: mode as u8,
                                tag: chunk_hdr.tag,
                            });
                        }

                        if chunk_hdr.tag == TAG_HEAD {
                            if self.has_head {
                                return Err(XcfError::DuplicateSingletonChunk(TAG_HEAD));
                            }
                            if payload_len != size_of::<XcfSceneHead>() {
                                return Err(XcfError::InvalidChunkRecordSize {
                                    tag: TAG_HEAD,
                                    payload_len,
                                    record_size: size_of::<XcfSceneHead>(),
                                });
                            }
                            self.has_head = true;
                        } else if chunk_hdr.tag == TAG_STR0 {
                            if self.has_str0 {
                                return Err(XcfError::DuplicateSingletonChunk(TAG_STR0));
                            }
                            self.has_str0 = true;
                            self.str0_len = payload_len;
                            self.str0_bytes.reserve(payload_len);
                        } else if chunk_hdr.tag == TAG_RAS0 {
                            if !payload_len.is_multiple_of(8) {
                                return Err(XcfError::InvalidInlineRaster(
                                    "RAS0 payload alignment",
                                ));
                            }
                            self.ras_state = RasStreamState::Header {
                                buf: [0; 16],
                                filled: 0,
                            };
                        } else if chunk_hdr.tag == TAG_BLOB {
                            if self.has_blob {
                                return Err(XcfError::DuplicateSingletonChunk(TAG_BLOB));
                            }
                            self.has_blob = true;
                            let start = u64::try_from(self.frame_offset)
                                .map_err(|_| XcfError::LengthOverflow)?;
                            let end = start
                                .checked_add(u64::from(chunk_hdr.payload_len))
                                .ok_or(XcfError::LengthOverflow)?;
                            self.blob_range = Some((start, end));
                        } else if let Some(rec_sz) = expected_record_size(chunk_hdr.tag) {
                            if !payload_len.is_multiple_of(rec_sz) {
                                return Err(XcfError::InvalidChunkRecordSize {
                                    tag: chunk_hdr.tag,
                                    payload_len,
                                    record_size: rec_sz,
                                });
                            }
                            if chunk_hdr.tag == TAG_SUBF {
                                if self.has_subf {
                                    return Err(XcfError::DuplicateSingletonChunk(TAG_SUBF));
                                }
                                self.has_subf = true;
                            } else if chunk_hdr.tag == TAG_LAY0 {
                                self.lay0_count = self
                                    .lay0_count
                                    .checked_add(payload_len / rec_sz)
                                    .ok_or(XcfError::LengthOverflow)?;
                            } else if chunk_hdr.tag == TAG_LAYM {
                                self.laym_count = self
                                    .laym_count
                                    .checked_add(payload_len / rec_sz)
                                    .ok_or(XcfError::LengthOverflow)?;
                            } else if chunk_hdr.tag == TAG_VPC0 {
                                self.vpc_count = self
                                    .vpc_count
                                    .checked_add(payload_len / rec_sz)
                                    .ok_or(XcfError::LengthOverflow)?;
                            } else if chunk_hdr.tag == TAG_CHR0 {
                                self.chr_count = self
                                    .chr_count
                                    .checked_add(payload_len / rec_sz)
                                    .ok_or(XcfError::LengthOverflow)?;
                            } else if chunk_hdr.tag == TAG_RNL0 {
                                self.rnl_count = self
                                    .rnl_count
                                    .checked_add(payload_len / rec_sz)
                                    .ok_or(XcfError::LengthOverflow)?;
                            } else if chunk_hdr.tag == TAG_RNV0 {
                                self.rnv_count = self
                                    .rnv_count
                                    .checked_add(payload_len / rec_sz)
                                    .ok_or(XcfError::LengthOverflow)?;
                            }
                        }

                        let payload_offset = u32::try_from(self.frame_offset)
                            .map_err(|_| XcfError::LengthOverflow)?;
                        self.chunks.push(IndexedChunk {
                            tag: chunk_hdr.tag,
                            payload_offset,
                            payload_len: chunk_hdr.payload_len,
                        });
                        self.cur_tag = chunk_hdr.tag;
                        self.cur_payload_remaining = payload_len;
                        self.cur_padding_remaining = xcf_align8(payload_len) - payload_len;
                        self.rec_filled = 0;
                        self.cur_rec_size = match chunk_hdr.tag {
                            TAG_HEAD | TAG_LAY0 | TAG_LAYM | TAG_LYR0 | TAG_VPT0 | TAG_IMG0
                            | TAG_TIL0 | TAG_SUBF | TAG_LIN0 | TAG_TRI0 | TAG_TXT0 | TAG_SRH0
                            | TAG_ARC0 | TAG_SEG0 | TAG_RNG0 | TAG_RNL0 | TAG_RNV0 => {
                                expected_record_size(chunk_hdr.tag).unwrap_or(0)
                            }
                            _ => 0,
                        };

                        if self.cur_payload_remaining > 0 {
                            self.state = StreamState::ChunkPayload;
                        } else if self.cur_padding_remaining > 0 {
                            self.state = StreamState::ChunkPadding;
                        } else {
                            self.state = StreamState::ChunkHeader;
                        }
                    }
                }
                StreamState::ChunkPayload => {
                    let take = self.cur_payload_remaining.min(bytes.len());
                    let slice = &bytes[..take];
                    self.hasher.update(slice);
                    self.payload_bytes_seen += take;
                    self.frame_offset += take;
                    self.cur_payload_remaining -= take;
                    bytes = &bytes[take..];

                    if self.cur_tag == TAG_STR0 {
                        self.str0_bytes.extend_from_slice(slice);
                    } else if self.cur_tag == TAG_RAS0 {
                        self.consume_ras0(slice)?;
                    }
                    if self.cur_rec_size > 0 {
                        self.consume_records(slice)?;
                    }

                    if self.cur_payload_remaining == 0 {
                        if self.cur_tag == TAG_RAS0
                            && !matches!(self.ras_state, RasStreamState::Header { filled: 0, .. })
                        {
                            return Err(XcfError::InvalidInlineRaster("RAS0 truncated entry"));
                        }
                        if self.cur_padding_remaining > 0 {
                            self.state = StreamState::ChunkPadding;
                        } else {
                            self.state = StreamState::ChunkHeader;
                        }
                    }
                }
                StreamState::ChunkPadding => {
                    let take = self.cur_padding_remaining.min(bytes.len());
                    let slice = &bytes[..take];
                    if let Some(bad_idx) = slice.iter().position(|&b| b != 0) {
                        return Err(XcfError::NonZeroChunkPadding {
                            tag: self.cur_tag,
                            offset: self.payload_bytes_seen + bad_idx,
                        });
                    }
                    self.hasher.update(slice);
                    self.payload_bytes_seen += take;
                    self.frame_offset += take;
                    self.cur_padding_remaining -= take;
                    bytes = &bytes[take..];

                    if self.cur_padding_remaining == 0 {
                        self.state = StreamState::ChunkHeader;
                    }
                }
            }
        }
        Ok(())
    }

    fn consume_ras0(&mut self, mut slice: &[u8]) -> Result<(), XcfError> {
        while !slice.is_empty() {
            match self.ras_state {
                RasStreamState::Header {
                    mut buf,
                    mut filled,
                } => {
                    let need = 16 - filled;
                    let take = need.min(slice.len());
                    buf[filled..filled + take].copy_from_slice(&slice[..take]);
                    filled += take;
                    slice = &slice[take..];
                    if filled == 16 {
                        let hdr: XcfInlineRasterHeader = bytemuck::pod_read_unaligned(&buf);
                        validate_inline_raster_header(&hdr)?;
                        let byte_len =
                            usize::try_from(hdr.byte_len).map_err(|_| XcfError::LengthOverflow)?;
                        let pad = xcf_align8(byte_len) - byte_len;
                        self.ras_state = RasStreamState::Data {
                            remaining: byte_len,
                            pad,
                        };
                    } else {
                        self.ras_state = RasStreamState::Header { buf, filled };
                    }
                }
                RasStreamState::Data { mut remaining, pad } => {
                    let take = remaining.min(slice.len());
                    remaining -= take;
                    slice = &slice[take..];
                    if remaining == 0 {
                        if pad > 0 {
                            self.ras_state = RasStreamState::Pad { remaining: pad };
                        } else {
                            self.ras_state = RasStreamState::Header {
                                buf: [0; 16],
                                filled: 0,
                            };
                        }
                    } else {
                        self.ras_state = RasStreamState::Data { remaining, pad };
                    }
                }
                RasStreamState::Pad { mut remaining } => {
                    let take = remaining.min(slice.len());
                    if slice[..take].iter().any(|&b| b != 0) {
                        return Err(XcfError::NonZeroChunkPadding {
                            tag: TAG_RAS0,
                            offset: self.payload_bytes_seen,
                        });
                    }
                    remaining -= take;
                    slice = &slice[take..];
                    if remaining == 0 {
                        self.ras_state = RasStreamState::Header {
                            buf: [0; 16],
                            filled: 0,
                        };
                    } else {
                        self.ras_state = RasStreamState::Pad { remaining };
                    }
                }
            }
        }
        Ok(())
    }

    fn consume_records(&mut self, mut slice: &[u8]) -> Result<(), XcfError> {
        let rec_sz = self.cur_rec_size;
        while !slice.is_empty() {
            if self.rec_filled == 0 && slice.len() >= rec_sz {
                self.inspect_record(&slice[..rec_sz])?;
                slice = &slice[rec_sz..];
            } else {
                let need = rec_sz - self.rec_filled;
                let take = need.min(slice.len());
                self.rec_buf[self.rec_filled..self.rec_filled + take]
                    .copy_from_slice(&slice[..take]);
                self.rec_filled += take;
                slice = &slice[take..];
                if self.rec_filled == rec_sz {
                    let mut tmp = [0u8; 112];
                    tmp[..rec_sz].copy_from_slice(&self.rec_buf[..rec_sz]);
                    self.rec_filled = 0;
                    self.inspect_record(&tmp[..rec_sz])?;
                }
            }
        }
        Ok(())
    }

    fn record_str_ref(&mut self, off: u32, len: u32) -> Result<(), XcfError> {
        let start =
            usize::try_from(off).map_err(|_| XcfError::InvalidStringSlice { offset: off, len })?;
        let length =
            usize::try_from(len).map_err(|_| XcfError::InvalidStringSlice { offset: off, len })?;
        let end = start
            .checked_add(length)
            .ok_or(XcfError::InvalidStringSlice { offset: off, len })?;
        if end > self.max_str_end {
            self.max_str_end = end;
        }
        self.str_refs.push((off, len));
        Ok(())
    }

    fn inspect_record(&mut self, rec: &[u8]) -> Result<(), XcfError> {
        match self.cur_tag {
            TAG_HEAD => {
                let head: XcfSceneHead = bytemuck::pod_read_unaligned(rec);
                if head.reserved[2..6] != [0; 4] {
                    return Err(XcfError::NonZeroReservedField("XcfSceneHead.reserved"));
                }
            }
            TAG_LAY0 => {
                let lay: XcfLayoutEntry = bytemuck::pod_read_unaligned(rec);
                if (lay.flags & !(LAYOUT_FLAG_UCSICON_OFF | LAYOUT_FLAG_ACTIVE)) != 0 {
                    return Err(XcfError::NonZeroReservedField("XcfLayoutEntry.flags"));
                }
                self.record_str_ref(lay.name_off, lay.name_len)?;
            }
            TAG_LAYM => {
                let meta: XcfLayoutMetaRecord = bytemuck::pod_read_unaligned(rec);
                self.record_str_ref(meta.global_name_off, meta.global_name_len)?;
            }
            TAG_SUBF => {
                let entry: XcfSubframeEntry = bytemuck::pod_read_unaligned(rec);
                validate_subframe_entry(&entry)?;
                self.subf_ranges.push((entry.file_offset, entry.byte_len));
            }
            TAG_LYR0 => {
                let lyr: XcfLayerRecord = bytemuck::pod_read_unaligned(rec);
                if lyr.reserved != [0; 2] {
                    return Err(XcfError::NonZeroReservedField("XcfLayerRecord.reserved"));
                }
                self.record_str_ref(lyr.name_off, lyr.name_len)?;
            }
            TAG_VPT0 => {
                let vpt: XcfViewportRecord = bytemuck::pod_read_unaligned(rec);
                if vpt.reserved != [0; 6] {
                    return Err(XcfError::NonZeroReservedField("XcfViewportRecord.reserved"));
                }
                let start = usize::try_from(vpt.clip_vert_start).map_err(|_| {
                    XcfError::InvalidClipVertexRange {
                        start: vpt.clip_vert_start,
                        count: vpt.clip_vert_count,
                        total: self.vpc_count,
                    }
                })?;
                let count = usize::try_from(vpt.clip_vert_count).map_err(|_| {
                    XcfError::InvalidClipVertexRange {
                        start: vpt.clip_vert_start,
                        count: vpt.clip_vert_count,
                        total: self.vpc_count,
                    }
                })?;
                let end = start
                    .checked_add(count)
                    .ok_or(XcfError::InvalidClipVertexRange {
                        start: vpt.clip_vert_start,
                        count: vpt.clip_vert_count,
                        total: self.vpc_count,
                    })?;
                if end > self.max_clip_end {
                    self.max_clip_end = end;
                }
            }
            TAG_IMG0 => {
                let img: XcfImageRecord = bytemuck::pod_read_unaligned(rec);
                if (img.order_and_flags & ORDER_RESERVED_MASK) != 0 {
                    return Err(XcfError::NonZeroReservedField(
                        "XcfImageRecord.order_and_flags[22..24]",
                    ));
                }
                self.record_str_ref(img.name_off, img.name_len)?;
                if img.clip_vert_count != 0 && img.clip_vert_count < 3 {
                    return Err(XcfError::InvalidClipVertexRange {
                        start: img.clip_vert_start,
                        count: img.clip_vert_count,
                        total: self.vpc_count,
                    });
                }
                let start = usize::try_from(img.clip_vert_start).map_err(|_| {
                    XcfError::InvalidClipVertexRange {
                        start: img.clip_vert_start,
                        count: img.clip_vert_count,
                        total: self.vpc_count,
                    }
                })?;
                let count = usize::try_from(img.clip_vert_count).map_err(|_| {
                    XcfError::InvalidClipVertexRange {
                        start: img.clip_vert_start,
                        count: img.clip_vert_count,
                        total: self.vpc_count,
                    }
                })?;
                let end = start
                    .checked_add(count)
                    .ok_or(XcfError::InvalidClipVertexRange {
                        start: img.clip_vert_start,
                        count: img.clip_vert_count,
                        total: self.vpc_count,
                    })?;
                if end > self.max_clip_end {
                    self.max_clip_end = end;
                }
            }
            TAG_TIL0 => {
                let tile: XcfTileEntry = bytemuck::pod_read_unaligned(rec);
                if tile.reserved != [0; 2] {
                    return Err(XcfError::NonZeroReservedField("XcfTileEntry.reserved"));
                }
            }
            TAG_SRH0 => {
                let srh: XcfSearchRun = bytemuck::pod_read_unaligned(rec);
                self.total_srh_bytes = self
                    .total_srh_bytes
                    .checked_add(srh.text_len as usize)
                    .ok_or(XcfError::LengthOverflow)?;
                if self.total_srh_bytes > crate::xcf::MAX_SEARCH_SCAN_BYTES {
                    return Err(XcfError::LengthOverflow);
                }
                self.record_str_ref(srh.text_off, srh.text_len)?;
                let start =
                    usize::try_from(srh.chr_start).map_err(|_| XcfError::InvalidCharBoxRange {
                        start: srh.chr_start,
                        count: srh.chr_count,
                        total: self.chr_count,
                    })?;
                let count =
                    usize::try_from(srh.chr_count).map_err(|_| XcfError::InvalidCharBoxRange {
                        start: srh.chr_start,
                        count: srh.chr_count,
                        total: self.chr_count,
                    })?;
                let end = start
                    .checked_add(count)
                    .ok_or(XcfError::InvalidCharBoxRange {
                        start: srh.chr_start,
                        count: srh.chr_count,
                        total: self.chr_count,
                    })?;
                if end > self.max_chr_end {
                    self.max_chr_end = end;
                }
                self.search_runs_meta
                    .push((srh.text_off, srh.text_len, srh.chr_count));
            }
            TAG_LIN0 => {
                let line: XcfLineRecord = bytemuck::pod_read_unaligned(rec);
                if (line.order_and_flags & ORDER_RESERVED_MASK) != 0 {
                    return Err(XcfError::NonZeroReservedField(
                        "XcfLineRecord.order_and_flags[22..24]",
                    ));
                }
                let idx = self.line_idx;
                self.line_idx = self.line_idx.saturating_add(1);
                push_range(&mut self.line_layer_ranges, u32::from(line.layer_id), idx);
                push_range(&mut self.line_vp_ranges, u32::from(line.viewport_id), idx);
            }
            TAG_TRI0 => {
                let tri: XcfTriRecord = bytemuck::pod_read_unaligned(rec);
                if tri.reserved != 0 {
                    return Err(XcfError::NonZeroReservedField("XcfTriRecord.reserved"));
                }
                if (tri.order_and_flags & ORDER_RESERVED_MASK) != 0 {
                    return Err(XcfError::NonZeroReservedField(
                        "XcfTriRecord.order_and_flags[22..24]",
                    ));
                }
                let idx = self.tri_idx;
                self.tri_idx = self.tri_idx.saturating_add(1);
                push_range(&mut self.tri_layer_ranges, u32::from(tri.layer_id), idx);
                push_range(&mut self.tri_vp_ranges, u32::from(tri.viewport_id), idx);
            }
            TAG_TXT0 => {
                let txt: XcfTextRecord = bytemuck::pod_read_unaligned(rec);
                if (txt.order_and_flags & ORDER_RESERVED_MASK) != 0 {
                    return Err(XcfError::NonZeroReservedField(
                        "XcfTextRecord.order_and_flags[22..24]",
                    ));
                }
                self.record_str_ref(txt.text_off, txt.text_len)?;
                self.record_str_ref(txt.font_off, txt.font_len)?;
                let idx = self.text_idx;
                self.text_idx = self.text_idx.saturating_add(1);
                push_range(&mut self.text_layer_ranges, u32::from(txt.layer_id), idx);
                push_range(&mut self.text_vp_ranges, u32::from(txt.viewport_id), idx);
            }
            TAG_ARC0 => {
                let arc: XcfArcRecord = bytemuck::pod_read_unaligned(rec);
                validate_arc_record(&arc)?;
            }
            TAG_SEG0 => {
                let seg: XcfSnapSegRecord = bytemuck::pod_read_unaligned(rec);
                validate_seg_record(&seg)?;
            }
            TAG_RNG0 => {
                let ring: XcfRingRecord = bytemuck::pod_read_unaligned(rec);
                let end = validate_ring_record(&ring, self.rnl_count)?;
                if end > self.max_rnl_end {
                    self.max_rnl_end = end;
                }
            }
            TAG_RNL0 => {
                let rnl: XcfRingLoop = bytemuck::pod_read_unaligned(rec);
                let end = validate_ring_loop_record(&rnl, self.rnv_count)?;
                if end > self.max_rnv_end {
                    self.max_rnv_end = end;
                }
            }
            TAG_RNV0 => {
                let rnv: XcfRingVertex = bytemuck::pod_read_unaligned(rec);
                validate_ring_vertex_record(&rnv)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Finalizes checksum, framing, clip ranges, and string bounds, returning the validated index.
    pub fn finish(self) -> Result<XcfStreamIndex, XcfError> {
        let hdr = self.header.ok_or(XcfError::TruncatedHeader)?;
        let expected_len = hdr.raw_byte_len as usize;
        if self.payload_bytes_seen != expected_len {
            return Err(XcfError::PayloadLengthMismatch {
                expected: expected_len,
                actual: self.payload_bytes_seen,
            });
        }
        if self.state != StreamState::ChunkHeader || self.chunk_hdr_filled != 0 {
            return Err(XcfError::TruncatedChunkHeader {
                offset: self.payload_bytes_seen,
            });
        }
        let actual_count =
            u32::try_from(self.chunks.len()).map_err(|_| XcfError::LengthOverflow)?;
        if actual_count != hdr.chunk_count {
            return Err(XcfError::ChunkCountMismatch {
                expected: hdr.chunk_count,
                actual: actual_count,
            });
        }
        let mode = hdr.mode()?;
        if mode == XcfMode::ProgressiveArchive {
            if !self.has_subf || !self.has_blob {
                return Err(XcfError::InvalidSubframeEntry(
                    "ProgressiveArchive requires TAG_SUBF and TAG_BLOB",
                ));
            }
            if let Some((blob_start, blob_end)) = self.blob_range {
                for &(file_off, byte_len) in &self.subf_ranges {
                    let end = file_off
                        .checked_add(u64::from(byte_len))
                        .ok_or(XcfError::LengthOverflow)?;
                    if file_off < blob_start || end > blob_end {
                        return Err(XcfError::InvalidSubframeEntry(
                            "XcfSubframeEntry range outside TAG_BLOB",
                        ));
                    }
                }
            }
        } else if !self.has_head {
            return Err(XcfError::MissingHeadChunk);
        }
        if self.laym_count > 0 && self.laym_count != self.lay0_count {
            return Err(XcfError::InvalidChunkRecordSize {
                tag: TAG_LAYM,
                payload_len: self.laym_count * size_of::<XcfLayoutMetaRecord>(),
                record_size: size_of::<XcfLayoutMetaRecord>(),
            });
        }
        if self.max_clip_end > self.vpc_count {
            return Err(XcfError::InvalidClipVertexRange {
                start: 0,
                count: self.max_clip_end as u32,
                total: self.vpc_count,
            });
        }
        if self.max_chr_end > self.chr_count {
            return Err(XcfError::InvalidCharBoxRange {
                start: 0,
                count: self.max_chr_end as u32,
                total: self.chr_count,
            });
        }
        if self.max_rnl_end > self.rnl_count {
            return Err(XcfError::InvalidRingLoopRange {
                start: 0,
                count: u32::try_from(self.max_rnl_end).unwrap_or(u32::MAX),
                total: self.rnl_count,
            });
        }
        if self.max_rnv_end > self.rnv_count {
            return Err(XcfError::InvalidRingVertexRange {
                start: 0,
                count: u32::try_from(self.max_rnv_end).unwrap_or(u32::MAX),
                total: self.rnv_count,
            });
        }
        if self.max_str_end > self.str0_len {
            return Err(XcfError::InvalidStringSlice {
                offset: 0,
                len: u32::try_from(self.max_str_end).unwrap_or(u32::MAX),
            });
        }
        for &(off, len) in &self.str_refs {
            let _ = read_str(&self.str0_bytes, off, len)?;
        }
        for &(off, len, chr_count) in &self.search_runs_meta {
            let text = read_str(&self.str0_bytes, off, len)?;
            let actual = text.chars().count();
            if actual != chr_count as usize {
                return Err(XcfError::SearchCharCountMismatch {
                    expected: chr_count,
                    actual,
                });
            }
        }
        let actual_checksum = self.hasher.digest();
        if actual_checksum != hdr.checksum_xxh3 {
            return Err(XcfError::ChecksumMismatch {
                expected: hdr.checksum_xxh3,
                actual: actual_checksum,
            });
        }

        Ok(XcfStreamIndex {
            chunks: self.chunks,
            line_layer_ranges: self.line_layer_ranges,
            line_vp_ranges: self.line_vp_ranges,
            tri_layer_ranges: self.tri_layer_ranges,
            tri_vp_ranges: self.tri_vp_ranges,
            text_layer_ranges: self.text_layer_ranges,
            text_vp_ranges: self.text_vp_ranges,
        })
    }
}

/// Validates and decompresses a `Deflate(1)` (or `Raw(0)`) XCF v1 frame into a canonical
/// `Raw(0)` frame with a freshly computed `xxh3` checksum, avoiding double full-buffer copies.
pub fn decompress_frame_to_raw(bytes: &[u8]) -> Result<Vec<u8>, XcfError> {
    let (hdr, raw_chunks) = decode_header_and_raw_chunks(bytes)?;
    let mode = hdr.mode()?;
    let new_flags = XcfHeader::pack_mode_flags(mode, XcfCompression::Raw);
    let mut new_hdr = XcfHeader::new(new_flags, hdr.chunk_count, hdr.raw_byte_len, 0);
    new_hdr.checksum_xxh3 = crate::xcf::compute_xcf_checksum(&new_hdr, &raw_chunks);
    let hdr_bytes = bytemuck::bytes_of(&new_hdr);
    let hdr_len = hdr_bytes.len();

    match raw_chunks {
        std::borrow::Cow::Owned(mut decompressed) => {
            // Reuse the decompressed Vec in-place without allocating a second full payload copy.
            let payload_len = decompressed.len();
            decompressed.reserve_exact(hdr_len);
            decompressed.resize(payload_len + hdr_len, 0);
            decompressed.copy_within(0..payload_len, hdr_len);
            decompressed[..hdr_len].copy_from_slice(hdr_bytes);
            Ok(decompressed)
        }
        std::borrow::Cow::Borrowed(borrowed) => {
            let mut out = Vec::with_capacity(hdr_len + borrowed.len());
            out.extend_from_slice(hdr_bytes);
            out.extend_from_slice(borrowed);
            Ok(out)
        }
    }
}

/// Compresses a validated `Raw(0)` XCF v1 frame directly into a `Deflate(1)` frame without
/// re-decoding chunk records, preserving exact uncompressed chunk bytes and recomputing the
/// canonical `Deflate(1)` XXH3-64 checksum.
pub fn compress_raw_frame_to_deflate(raw_frame: &[u8]) -> Result<Vec<u8>, XcfError> {
    let (hdr, raw_chunks) = decode_header_and_raw_chunks(raw_frame)?;
    let mode = hdr.mode()?;
    if mode == crate::xcf::XcfMode::ProgressiveArchive {
        return Err(XcfError::UnsupportedMode(mode as u8));
    }
    let new_flags = XcfHeader::pack_mode_flags(mode, XcfCompression::Deflate);
    let mut new_hdr = XcfHeader::new(new_flags, hdr.chunk_count, hdr.raw_byte_len, 0);
    new_hdr.checksum_xxh3 = crate::xcf::compute_xcf_checksum(&new_hdr, &raw_chunks);
    let body = miniz_oxide::deflate::compress_to_vec_zlib(&raw_chunks, 6);
    let mut out = Vec::with_capacity(core::mem::size_of::<XcfHeader>() + body.len());
    out.extend_from_slice(bytemuck::bytes_of(&new_hdr));
    out.extend_from_slice(&body);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xcf::{
        pack_order_and_flags, XcfMode, XcfScene, XcfStringPool, LAYER_FLAG_VISIBLE, LINE_FLAG_ACI7,
    };

    #[test]
    fn streaming_validator_matches_full_decode_across_chunk_sizes() {
        let mut pool = XcfStringPool::new();
        let (l0_off, l0_len) = pool.push("0").unwrap();
        let (l1_off, l1_len) = pool.push("WALL").unwrap();
        let (txt_off, txt_len) = pool.push("中文测试").unwrap();
        let (fnt_off, fnt_len) = pool.push("NotoSansSC-xCAD").unwrap();

        let mut scene = XcfScene::empty_model();
        scene.strings = pool.into_bytes();
        scene.layers = vec![
            XcfLayerRecord {
                name_off: l0_off,
                name_len: l0_len,
                prim_count: 1,
                rgba: [255, 255, 255, 255],
                layer_id: 0,
                flags: LAYER_FLAG_VISIBLE,
                default_lwt_01mm: 25,
                aci_index: 7,
                reserved: [0; 2],
            },
            XcfLayerRecord {
                name_off: l1_off,
                name_len: l1_len,
                prim_count: 2,
                rgba: [255, 0, 0, 255],
                layer_id: 1,
                flags: LAYER_FLAG_VISIBLE,
                default_lwt_01mm: 35,
                aci_index: 1,
                reserved: [0; 2],
            },
        ];
        scene.lines = vec![
            XcfLineRecord {
                p0: [0.0, 0.0],
                p1: [10.0, 0.0],
                rgba: [255, 255, 255, 255],
                layer_id: 0,
                viewport_id: 0,
                lwt_01mm: 25,
                order_and_flags: pack_order_and_flags(1, LINE_FLAG_ACI7),
                entity_idx: 0,
            },
            XcfLineRecord {
                p0: [10.0, 0.0],
                p1: [10.0, 10.0],
                rgba: [255, 0, 0, 255],
                layer_id: 1,
                viewport_id: 1,
                lwt_01mm: 35,
                order_and_flags: pack_order_and_flags(2, 0),
                entity_idx: 1,
            },
        ];
        scene.texts = vec![XcfTextRecord {
            anchor_rte: [1.0, 2.0],
            basis_u: [1.0, 0.0],
            basis_v: [0.0, 1.0],
            rgba: [255, 0, 0, 255],
            layer_id: 1,
            viewport_id: 0,
            decor_flags: 0,
            order_and_flags: pack_order_and_flags(3, 0),
            text_off: txt_off,
            text_len: txt_len,
            font_off: fnt_off,
            font_len: fnt_len,
            entity_idx: 2,
        }];

        let raw = scene.encode(XcfMode::Compact, XcfCompression::Raw).unwrap();
        for step in [1usize, 7, 13, 64, 4096] {
            let mut validator = XcfStreamValidator::new();
            for chunk in raw.chunks(step) {
                validator.push(chunk).unwrap();
            }
            let index = validator.finish().unwrap();
            assert_eq!(index.chunks.len(), 5);
            assert_eq!(
                index.line_layer_ranges,
                vec![
                    IndexRange {
                        key: 0,
                        start: 0,
                        count: 1
                    },
                    IndexRange {
                        key: 1,
                        start: 1,
                        count: 1
                    }
                ]
            );
            assert_eq!(
                index.line_vp_ranges,
                vec![
                    IndexRange {
                        key: 0,
                        start: 0,
                        count: 1
                    },
                    IndexRange {
                        key: 1,
                        start: 1,
                        count: 1
                    }
                ]
            );
            assert_eq!(
                index.text_layer_ranges,
                vec![IndexRange {
                    key: 1,
                    start: 0,
                    count: 1
                }]
            );
        }

        // Deflate -> Raw conversion round-trip.
        let deflated = scene
            .encode(XcfMode::Compact, XcfCompression::Deflate)
            .unwrap();
        let converted_raw = decompress_frame_to_raw(&deflated).unwrap();
        let (_, decoded) = XcfScene::decode(&converted_raw).unwrap();
        assert_eq!(decoded, scene);
    }

    fn build_raw_frame_unchecked(mode: XcfMode, chunks: &[([u8; 4], &[u8])]) -> Vec<u8> {
        let mut raw_chunks = Vec::new();
        for &(tag, payload) in chunks {
            let hdr = XcfChunkHeader {
                tag,
                payload_len: payload.len() as u32,
            };
            raw_chunks.extend_from_slice(bytemuck::bytes_of(&hdr));
            raw_chunks.extend_from_slice(payload);
            let pad = xcf_align8(payload.len()) - payload.len();
            raw_chunks.extend_from_slice(&[0u8; 8][..pad]);
        }
        let mut header = XcfHeader::new(
            XcfHeader::pack_mode_flags(mode, XcfCompression::Raw),
            chunks.len() as u32,
            raw_chunks.len() as u32,
            0,
        );
        header.checksum_xxh3 = crate::xcf::compute_xcf_checksum(&header, &raw_chunks);
        let mut out = Vec::with_capacity(32 + raw_chunks.len());
        out.extend_from_slice(bytemuck::bytes_of(&header));
        out.extend_from_slice(&raw_chunks);
        out
    }

    #[test]
    fn stream_validator_enforces_srh0_chr0_img0_til0_and_mode_chunk_rules() {
        let head = XcfScene::empty_model().head;
        let head_bytes = bytemuck::bytes_of(&head);

        // 1. Valid SearchIndex frame across arbitrary chunk slicing (even 3-byte slices).
        let text = "中文AB";
        let srh = XcfSearchRun {
            bbox_rte: [0.0, 0.0, 40.0, 10.0],
            text_off: 0,
            text_len: text.len() as u32,
            chr_start: 0,
            chr_count: 4,
            entity_ref: crate::xcf::pack_entity_ref(0, 9),
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        };
        let boxes = [XcfCharBox {
            origin_rte: [0.0, 0.0],
            adv_u: [10.0, 0.0],
            height_v: [0.0, 10.0],
        }; 4];
        let valid_srh = build_raw_frame_unchecked(
            XcfMode::SearchIndex,
            &[
                (TAG_HEAD, head_bytes),
                (TAG_STR0, text.as_bytes()),
                (TAG_SRH0, bytemuck::bytes_of(&srh)),
                (TAG_CHR0, bytemuck::cast_slice(&boxes)),
            ],
        );
        let mut v = XcfStreamValidator::new();
        for c in valid_srh.chunks(3) {
            v.push(c).unwrap();
        }
        let idx = v.finish().unwrap();
        assert_eq!(idx.chunks.len(), 4);

        // 2. Stream validator rejects mismatched chr_count != text.chars().count() & invalid UTF-8.
        let mut bad_srh = srh;
        bad_srh.chr_count = 3;
        let bad_chr_cnt_frame = build_raw_frame_unchecked(
            XcfMode::SearchIndex,
            &[
                (TAG_HEAD, head_bytes),
                (TAG_STR0, text.as_bytes()),
                (TAG_SRH0, bytemuck::bytes_of(&bad_srh)),
                (TAG_CHR0, bytemuck::cast_slice(&boxes)),
            ],
        );
        let mut v = XcfStreamValidator::new();
        v.push(&bad_chr_cnt_frame).unwrap();
        assert!(matches!(
            v.finish(),
            Err(XcfError::SearchCharCountMismatch {
                expected: 3,
                actual: 4
            })
        ));

        let invalid_utf8: &[u8] = &[0xFF, 0xFE, 0xFD, 0xFC];
        let mut utf8_srh = srh;
        utf8_srh.text_len = 4;
        let bad_utf8_frame = build_raw_frame_unchecked(
            XcfMode::SearchIndex,
            &[
                (TAG_HEAD, head_bytes),
                (TAG_STR0, invalid_utf8),
                (TAG_SRH0, bytemuck::bytes_of(&utf8_srh)),
                (TAG_CHR0, bytemuck::cast_slice(&boxes)),
            ],
        );
        let mut v = XcfStreamValidator::new();
        v.push(&bad_utf8_frame).unwrap();
        assert!(matches!(v.finish(), Err(XcfError::InvalidUtf8String)));

        // 3. Stream validator rejects IMG0 clip_vert_count == 2 and TIL0 reserved != [0, 0].
        let bad_img = XcfImageRecord {
            origin_rte: [0.0, 0.0],
            u_extent: [10.0, 0.0],
            v_extent: [0.0, 10.0],
            asset_hash64: 0,
            clip_vert_start: 0,
            clip_vert_count: 2,
            order_and_flags: pack_order_and_flags(1, 0),
            entity_idx: 0,
            name_off: 0,
            name_len: 1,
            pixel_width: 10,
            pixel_height: 10,
            layer_id: 0,
            viewport_id: 0,
            alpha: 255,
        };
        let bad_img_frame = build_raw_frame_unchecked(
            XcfMode::Compact,
            &[
                (TAG_HEAD, head_bytes),
                (TAG_STR0, b"a"),
                (TAG_VPC0, bytemuck::cast_slice(&[[0.0f32, 0.0]; 3])),
                (TAG_IMG0, bytemuck::bytes_of(&bad_img)),
            ],
        );
        let mut v = XcfStreamValidator::new();
        assert!(matches!(
            v.push(&bad_img_frame),
            Err(XcfError::InvalidClipVertexRange { count: 2, .. })
        ));

        let bad_tile = XcfTileEntry {
            bbox_rte: [0.0; 4],
            hilbert_code: 0,
            prim_count: 1,
            raw_byte_len: 64,
            entity_count: 1,
            etag_xxh3: 0,
            tile_id: 0,
            grid_x: 0,
            grid_y: 0,
            grid_order: 2,
            flags: 0,
            reserved: [1, 0],
        };
        let bad_tile_frame = build_raw_frame_unchecked(
            XcfMode::ProgressiveLod0,
            &[
                (TAG_HEAD, head_bytes),
                (TAG_TIL0, bytemuck::bytes_of(&bad_tile)),
            ],
        );
        let mut v = XcfStreamValidator::new();
        assert!(matches!(
            v.push(&bad_tile_frame),
            Err(XcfError::NonZeroReservedField("XcfTileEntry.reserved"))
        ));

        // 4. Stream validator rejects disallowed chunks per mode (TIL0 in ProgressiveTile, LIN0 in SearchIndex).
        let bad_mode_frame = build_raw_frame_unchecked(
            XcfMode::ProgressiveTile,
            &[
                (TAG_HEAD, head_bytes),
                (TAG_TIL0, bytemuck::bytes_of(&bad_tile)),
            ],
        );
        let mut v = XcfStreamValidator::new();
        assert!(matches!(
            v.push(&bad_mode_frame),
            Err(XcfError::DisallowedChunkForMode { tag: TAG_TIL0, .. })
        ));
    }

    #[test]
    fn stream_validator_rejects_non_utf8_img0_name_and_excess_srh0_scan_bytes() {
        let head = XcfSceneHead {
            wcs_extents: [0.0, 0.0, 10.0, 10.0],
            origin_f64: [0.0, 0.0],
            ltscale: 1.0,
            ins_units: 4,
            measurement: 1,
            layout_kind: 0,
            psltscale: 1,
            bg_hint: 0,
            reserved: [0; 6],
        };
        let head_bytes = bytemuck::bytes_of(&head);

        // 1. IMG0 name_off/name_len pointing inside invalid UTF-8 bytes in STR0 must be rejected.
        let bad_utf8_str0 = [0xFFu8, 0xFE, 0xFD, 0xFC];
        let bad_img = XcfImageRecord {
            origin_rte: [0.0, 0.0],
            u_extent: [10.0, 0.0],
            v_extent: [0.0, 10.0],
            asset_hash64: 1,
            clip_vert_start: 0,
            clip_vert_count: 0,
            order_and_flags: 1,
            entity_idx: 0,
            name_off: 0,
            name_len: 4,
            pixel_width: 10,
            pixel_height: 10,
            layer_id: 0,
            viewport_id: 0,
            alpha: 255,
        };
        let bad_utf8_frame = build_raw_frame_unchecked(
            XcfMode::Compact,
            &[
                (TAG_HEAD, head_bytes),
                (TAG_STR0, &bad_utf8_str0),
                (TAG_IMG0, bytemuck::bytes_of(&bad_img)),
            ],
        );
        let mut v = XcfStreamValidator::new();
        v.push(&bad_utf8_frame).unwrap();
        assert!(matches!(v.finish(), Err(XcfError::InvalidUtf8String)));
        assert!(matches!(
            XcfScene::decode(&bad_utf8_frame),
            Err(XcfError::InvalidUtf8String)
        ));

        // 2. Overlapping SRH0 records exceeding MAX_SEARCH_SCAN_BYTES (64 MiB) must be rejected.
        let big_str = vec![b'A'; 1024 * 1024]; // 1 MiB valid UTF-8
        let run = XcfSearchRun {
            bbox_rte: [0.0, 0.0, 1.0, 1.0],
            text_off: 0,
            text_len: big_str.len() as u32,
            chr_start: 0,
            chr_count: big_str.len() as u32,
            entity_ref: u32::MAX,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        };
        let mut srh_payload = Vec::with_capacity(65 * size_of::<XcfSearchRun>());
        for _ in 0..65 {
            srh_payload.extend_from_slice(bytemuck::bytes_of(&run));
        }
        let srh_bomb_frame = build_raw_frame_unchecked(
            XcfMode::SearchIndex,
            &[
                (TAG_HEAD, head_bytes),
                (TAG_STR0, &big_str),
                (TAG_SRH0, &srh_payload),
            ],
        );
        let mut v2 = XcfStreamValidator::new();
        assert!(matches!(
            v2.push(&srh_bomb_frame),
            Err(XcfError::LengthOverflow)
        ));
        assert!(matches!(
            XcfScene::decode(&srh_bomb_frame),
            Err(XcfError::LengthOverflow)
        ));
    }

    #[test]
    fn stream_validator_validates_compact_laym_ras0_srh0_and_progressive_archive() {
        use crate::xcf::{
            encode_progressive_archive, XcfAnalyticChunks, XcfArchiveSubframeInput,
            XcfInlineRaster, XcfLayoutMetaRecord, XcfStandaloneExtras, RASTER_MIME_PNG,
            SUBFRAME_KIND_LOD0, SUBFRAME_KIND_TILE,
        };

        let mut pool = XcfStringPool::new();
        let (m_off, m_len) = pool.push("Model").unwrap();
        let (g_off, g_len) = pool.push("*Model_Space").unwrap();
        let (s_off, s_len) = pool.push("OK").unwrap();

        let mut scene = XcfScene::empty_model();
        scene.head.set_encoder_version(11);
        scene.strings = pool.into_bytes();
        scene.layouts.push(XcfLayoutEntry {
            extents_f64: [0.0, 0.0, 10.0, 10.0],
            name_off: m_off,
            name_len: m_len,
            prim_count: 0,
            layout_id: 0,
            is_paper: 0,
            flags: LAYOUT_FLAG_ACTIVE,
        });
        scene.search_runs.push(XcfSearchRun {
            bbox_rte: [0.0, 0.0, 10.0, 5.0],
            text_off: s_off,
            text_len: s_len,
            chr_start: 0,
            chr_count: 2,
            entity_ref: crate::xcf::ENTITY_REF_NONE,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        });
        scene.char_boxes = vec![
            XcfCharBox {
                origin_rte: [0.0, 0.0],
                adv_u: [5.0, 0.0],
                height_v: [0.0, 5.0],
            };
            2
        ];

        let extras = XcfStandaloneExtras {
            layout_meta: vec![XcfLayoutMetaRecord {
                layout_handle: 0x1F,
                global_name_off: g_off,
                global_name_len: g_len,
            }],
            inline_rasters: vec![XcfInlineRaster {
                asset_hash64: 0xCAFE_BABE,
                mime_kind: RASTER_MIME_PNG,
                bytes: vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x42],
            }],
        };

        let compact_raw = scene
            .encode_with_extras(
                &XcfAnalyticChunks::default(),
                &extras,
                XcfMode::Compact,
                XcfCompression::Raw,
            )
            .unwrap();
        for step in [1usize, 5, 19, 128] {
            let mut v = XcfStreamValidator::new();
            for c in compact_raw.chunks(step) {
                v.push(c).unwrap();
            }
            let idx = v.finish().unwrap();
            assert!(idx.chunks.iter().any(|c| c.tag == TAG_LAYM));
            assert!(idx.chunks.iter().any(|c| c.tag == TAG_RAS0));
            assert!(idx.chunks.iter().any(|c| c.tag == TAG_SRH0));
        }

        // ProgressiveArchive streaming validation across 7-byte slices.
        let lod0_def = XcfScene::empty_model()
            .encode(XcfMode::ProgressiveLod0, XcfCompression::Deflate)
            .unwrap();
        let tile_def = XcfScene::empty_model()
            .encode(XcfMode::ProgressiveTile, XcfCompression::Deflate)
            .unwrap();
        let archive = encode_progressive_archive(&[
            XcfArchiveSubframeInput {
                subframe_kind: SUBFRAME_KIND_LOD0,
                tile_id: 0,
                hilbert_code: 0,
                bbox_rte: [0.0, 0.0, 1.0, 1.0],
                frame_bytes: &lod0_def,
            },
            XcfArchiveSubframeInput {
                subframe_kind: SUBFRAME_KIND_TILE,
                tile_id: 0,
                hilbert_code: 1,
                bbox_rte: [0.0, 0.0, 1.0, 1.0],
                frame_bytes: &tile_def,
            },
        ])
        .unwrap();
        let mut v_arch = XcfStreamValidator::new();
        for c in archive.chunks(7) {
            v_arch.push(c).unwrap();
        }
        let arch_idx = v_arch.finish().unwrap();
        assert_eq!(arch_idx.chunks.len(), 2);
        assert_eq!(arch_idx.chunks[0].tag, TAG_SUBF);
        assert_eq!(arch_idx.chunks[1].tag, TAG_BLOB);

        // Reject orphan TAG_LAYM when LAY0 is absent in stream validator.
        let head = XcfScene::empty_model().head;
        let laym_rec = XcfLayoutMetaRecord {
            layout_handle: 1,
            global_name_off: 0,
            global_name_len: 12,
        };
        let orphan_laym_frame = build_raw_frame_unchecked(
            XcfMode::Compact,
            &[
                (TAG_HEAD, bytemuck::bytes_of(&head)),
                (TAG_STR0, b"*Model_Space"),
                (TAG_LAYM, bytemuck::bytes_of(&laym_rec)),
            ],
        );
        let mut v_bad = XcfStreamValidator::new();
        v_bad.push(&orphan_laym_frame).unwrap();
        assert!(matches!(
            v_bad.finish(),
            Err(XcfError::InvalidChunkRecordSize { tag: TAG_LAYM, .. })
        ));
    }
}
