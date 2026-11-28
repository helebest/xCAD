use crate::xcf::{
    decode_header_and_raw_chunks, xcf_align8, XcfChunkHeader, XcfClipVertex, XcfCompression,
    XcfEntityRecord, XcfError, XcfHeader, XcfLayerRecord, XcfLayoutEntry, XcfLineRecord,
    XcfSceneHead, XcfTextRecord, XcfTriRecord, XcfViewportRecord, ORDER_RESERVED_MASK, TAG_ENT0,
    TAG_HEAD, TAG_LAY0, TAG_LIN0, TAG_LYR0, TAG_STR0, TAG_TRI0, TAG_TXT0, TAG_VPC0, TAG_VPT0,
    XCF_MAGIC, XCF_MAX_RAW_BYTES, XCF_PROTOCOL_VERSION,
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
        TAG_LYR0 => Some(size_of::<XcfLayerRecord>()),
        TAG_VPT0 => Some(size_of::<XcfViewportRecord>()),
        TAG_VPC0 => Some(size_of::<XcfClipVertex>()),
        TAG_LIN0 => Some(size_of::<XcfLineRecord>()),
        TAG_TRI0 => Some(size_of::<XcfTriRecord>()),
        TAG_TXT0 => Some(size_of::<XcfTextRecord>()),
        TAG_ENT0 => Some(size_of::<XcfEntityRecord>()),
        _ => None,
    }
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
    str0_len: usize,
    vpc_count: usize,
    max_clip_end: usize,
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
            str0_len: 0,
            vpc_count: 0,
            max_clip_end: 0,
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
                        let _mode = hdr.mode()?;
                        let comp = hdr.compression()?;
                        if comp != XcfCompression::Raw {
                            return Err(XcfError::UnsupportedCompression(comp as u8));
                        }
                        if !hdr.raw_byte_len.is_multiple_of(8) {
                            return Err(XcfError::UnalignedRawByteLen(hdr.raw_byte_len));
                        }
                        let raw_len = usize::try_from(hdr.raw_byte_len)
                            .map_err(|_| XcfError::RawByteLenExceedsLimit(hdr.raw_byte_len))?;
                        if raw_len > XCF_MAX_RAW_BYTES {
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
                        } else if let Some(rec_sz) = expected_record_size(chunk_hdr.tag) {
                            if !payload_len.is_multiple_of(rec_sz) {
                                return Err(XcfError::InvalidChunkRecordSize {
                                    tag: chunk_hdr.tag,
                                    payload_len,
                                    record_size: rec_sz,
                                });
                            }
                            if chunk_hdr.tag == TAG_VPC0 {
                                self.vpc_count = self
                                    .vpc_count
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
                            TAG_HEAD | TAG_LAY0 | TAG_LYR0 | TAG_VPT0 | TAG_LIN0 | TAG_TRI0
                            | TAG_TXT0 => expected_record_size(chunk_hdr.tag).unwrap_or(0),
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

                    if self.cur_rec_size > 0 {
                        self.consume_records(slice)?;
                    }

                    if self.cur_payload_remaining == 0 {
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
        Ok(())
    }

    fn inspect_record(&mut self, rec: &[u8]) -> Result<(), XcfError> {
        match self.cur_tag {
            TAG_HEAD => {
                let head: XcfSceneHead = bytemuck::pod_read_unaligned(rec);
                if head.reserved != [0; 6] {
                    return Err(XcfError::NonZeroReservedField("XcfSceneHead.reserved"));
                }
            }
            TAG_LAY0 => {
                let lay: XcfLayoutEntry = bytemuck::pod_read_unaligned(rec);
                self.record_str_ref(lay.name_off, lay.name_len)?;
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
        if !self.has_head {
            return Err(XcfError::MissingHeadChunk);
        }
        if self.max_clip_end > self.vpc_count {
            return Err(XcfError::InvalidClipVertexRange {
                start: 0,
                count: self.max_clip_end as u32,
                total: self.vpc_count,
            });
        }
        if self.max_str_end > self.str0_len {
            return Err(XcfError::InvalidStringSlice {
                offset: 0,
                len: u32::try_from(self.max_str_end).unwrap_or(u32::MAX),
            });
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
}
