//! `AC1018` / `AC1024` / `AC1027` / `AC1032` (R2004–R2018+) encrypted paginated DWG container unpacker.

use super::bits::DwgRelease;
use super::{check_deadline, DwgContainer};
use crate::ir::SandboxError;
use std::collections::HashMap;
use std::time::Instant;

/// Default total decompressed section memory cap (`512 MiB`).
pub const DEFAULT_MAX_DECOMP_BYTES: usize = 512 * 1024 * 1024;
/// Per-section page decompression buffer ceiling (`16 MiB`, safely accommodates non-standard
/// sections such as `31,744 B` `AcDb:Preview` while rejecting decompression bombs).
const MAX_PAGE_DECOMP_BYTES: usize = 16 * 1024 * 1024;
/// Hard ceiling on logical `AcDb:Handles` section byte length (`64 MiB`).
const MAX_HANDLES_SECTION_BYTES: usize = 64 * 1024 * 1024;

const SYSTEM_PAGE_MAP_MAGIC: u32 = 0x4163_0E3B;
const SECTION_INFO_MAGIC: u32 = 0x4163_003B;
const DATA_PAGE_MAGIC: u32 = 0x4163_043B;
const PAGE_HEADER_XOR_BASE: u32 = 0x4164_536B;
const MAX_SECTION_DESCRIPTORS: usize = 1024;
const MAX_PAGES_PER_SECTION: usize = 65_536;

/// Standard reflected IEEE 802.3 CRC-32 lookup table (`0xEDB88320`).
const IEEE_CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

/// Computes the standard IEEE 802.3 CRC-32 (`0xEDB88320`, init `0xFFFFFFFF`, final XOR `0xFFFFFFFF`).
#[must_use]
pub fn ieee_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = (crc >> 8) ^ IEEE_CRC32_TABLE[((crc as u8) ^ b) as usize];
    }
    !crc
}

/// Computes the DWG R2004+ Adler-32 variant checksum (`mod 0xFFF1`, `0x15B0` block stride)
/// used on system pages (`0x41630E3B`, `0x4163003B`) and data pages (`0x4163043B`).
#[must_use]
pub fn dwg_adler32(seed: u32, data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 0xFFF1;
    const NMAX: usize = 0x15B0;
    let mut s1 = seed & 0xFFFF;
    let mut s2 = (seed >> 16) & 0xFFFF;
    for chunk in data.chunks(NMAX) {
        for &b in chunk {
            s1 += u32::from(b);
            s2 += s1;
        }
        s1 %= MOD_ADLER;
        s2 %= MOD_ADLER;
    }
    (s2 << 16) | s1
}

/// Unmasks the 128-byte R2004+ file header block at offset `0x80..0x100` using the standard LCG stream.
#[must_use]
pub fn unmask_r2004_header(encrypted: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(encrypted.len());
    let mut seed: u32 = 1;
    for &b in encrypted {
        seed = seed.wrapping_mul(0x0003_43FD).wrapping_add(0x0026_9EC3);
        out.push(b ^ ((seed >> 16) as u8));
    }
    out
}

fn read_u32_le(slice: &[u8], off: usize) -> Result<u32, SandboxError> {
    let b = slice
        .get(off..off + 4)
        .ok_or_else(|| SandboxError::MalformedInput("truncated R2004 u32 field".into()))?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_i32_le(slice: &[u8], off: usize) -> Result<i32, SandboxError> {
    Ok(read_u32_le(slice, off)? as i32)
}

fn read_u64_le(slice: &[u8], off: usize) -> Result<u64, SandboxError> {
    let b = slice
        .get(off..off + 8)
        .ok_or_else(|| SandboxError::MalformedInput("truncated R2004 u64 field".into()))?;
    Ok(u64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

fn read_lz77_literal_length(src: &[u8], pos: &mut usize, opcode: u8, cap: usize) -> usize {
    let mut lowbits = usize::from(opcode & 0x0F);
    if lowbits == 0 {
        while *pos < src.len() {
            let b = src[*pos];
            *pos += 1;
            if b == 0 {
                lowbits = lowbits.saturating_add(0xFF);
                if lowbits > cap {
                    return cap.saturating_add(1);
                }
            } else {
                lowbits = lowbits.saturating_add(0x0F + usize::from(b));
                break;
            }
        }
    }
    lowbits.saturating_add(3)
}

fn read_lz77_match_length(src: &[u8], pos: &mut usize, opcode: u8, mask: u8, cap: usize) -> usize {
    let mut len = usize::from(opcode & mask);
    if len == 0 {
        while *pos < src.len() {
            let b = src[*pos];
            *pos += 1;
            if b == 0 {
                len = len.saturating_add(0xFF);
                if len > cap {
                    return cap.saturating_add(1);
                }
            } else {
                len = len.saturating_add(usize::from(b) + usize::from(mask));
                break;
            }
        }
    }
    len.saturating_add(2)
}

fn read_lz77_two_byte_offset(
    src: &[u8],
    pos: &mut usize,
    base_add: usize,
    offset: &mut usize,
) -> Result<u8, SandboxError> {
    if *pos + 2 > src.len() {
        return Err(SandboxError::MalformedInput(
            "truncated R2004 LZ77 two-byte offset".into(),
        ));
    }
    let first = src[*pos];
    let second = src[*pos + 1];
    *pos += 2;
    *offset |= usize::from(first >> 2);
    *offset |= usize::from(second) << 6;
    *offset = offset.saturating_add(base_add);
    Ok(first)
}

fn copy_lz77_literals(
    src: &[u8],
    src_pos: &mut usize,
    dst: &mut [u8],
    dst_pos: &mut usize,
    lit_len: usize,
) -> Result<u8, SandboxError> {
    let dst_end = dst_pos
        .checked_add(lit_len)
        .ok_or_else(|| SandboxError::MalformedInput("LZ77 literal length overflow".into()))?;
    if dst_end > dst.len() {
        return Err(SandboxError::MalformedInput(
            "LZ77 literal run exceeds destination buffer".into(),
        ));
    }
    let src_end = src_pos
        .checked_add(lit_len)
        .ok_or_else(|| SandboxError::MalformedInput("LZ77 source offset overflow".into()))?;
    if src_end > src.len() {
        // Clamp copy to available source bytes and terminate cleanly on truncated trailing stream.
        let avail = src.len().saturating_sub(*src_pos);
        dst[*dst_pos..*dst_pos + avail].copy_from_slice(&src[*src_pos..*src_pos + avail]);
        *dst_pos += avail;
        *src_pos = src.len();
        return Ok(0x11);
    }
    dst[*dst_pos..dst_end].copy_from_slice(&src[*src_pos..src_end]);
    *dst_pos = dst_end;
    *src_pos = src_end;
    if *src_pos < src.len() {
        let next = src[*src_pos];
        *src_pos += 1;
        Ok(next)
    } else {
        Ok(0x11)
    }
}

/// Decompresses an R2004+ LZ77 compressed stream into a pre-sized output buffer `dst`
/// starting at `dst_offset`. Returns the number of bytes written.
pub fn decompress_r2004_lz77(
    src: &[u8],
    dst: &mut [u8],
    dst_offset: usize,
) -> Result<usize, SandboxError> {
    decompress_r2004_lz77_with_deadline(src, dst, dst_offset, None)
}

pub(crate) fn decompress_r2004_lz77_with_deadline(
    src: &[u8],
    dst: &mut [u8],
    dst_offset: usize,
    deadline: Option<Instant>,
) -> Result<usize, SandboxError> {
    check_deadline(deadline, "R2004+ LZ77 decompression")?;
    if dst_offset > dst.len() {
        return Err(SandboxError::MalformedInput(
            "LZ77 destination offset exceeds buffer".into(),
        ));
    }
    if src.is_empty() {
        return Ok(0);
    }

    let mut src_pos = 0usize;
    let mut dst_pos = dst_offset;

    let mut opcode = src[src_pos];
    src_pos += 1;

    if (opcode & 0xF0) == 0 {
        let lit_len = read_lz77_literal_length(src, &mut src_pos, opcode, dst.len() - dst_pos);
        opcode = copy_lz77_literals(src, &mut src_pos, dst, &mut dst_pos, lit_len)?;
    }

    let mut iter_count = 0u32;
    while src_pos <= src.len() && dst_pos < dst.len() && opcode != 0x11 {
        iter_count = iter_count.wrapping_add(1);
        if (iter_count & 0xFFF) == 0 {
            check_deadline(deadline, "R2004+ LZ77 decompression")?;
        }
        let comp_bytes: usize;
        let mut comp_offset: usize = 0;

        if !(0x10..0x40).contains(&opcode) {
            if opcode < 0x10 {
                return Err(SandboxError::MalformedInput(format!(
                    "unexpected R2004 LZ77 opcode 0x{opcode:02x}"
                )));
            }
            comp_bytes = usize::from((opcode >> 4) - 1);
            if src_pos >= src.len() {
                return Err(SandboxError::MalformedInput(
                    "truncated R2004 LZ77 short match offset".into(),
                ));
            }
            let op2 = src[src_pos];
            src_pos += 1;
            comp_offset = (usize::from((opcode >> 2) & 0x03) | (usize::from(op2) << 2)) + 1;
        } else if opcode < 0x20 {
            // 0x12..=0x1F long back-reference
            comp_bytes =
                read_lz77_match_length(src, &mut src_pos, opcode, 0x07, dst.len() - dst_pos);
            comp_offset = usize::from(opcode & 0x08) << 11;
            opcode = read_lz77_two_byte_offset(src, &mut src_pos, 0x4000, &mut comp_offset)?;
        } else {
            // 0x20..=0x3F medium back-reference
            comp_bytes =
                read_lz77_match_length(src, &mut src_pos, opcode, 0x1F, dst.len() - dst_pos);
            opcode = read_lz77_two_byte_offset(src, &mut src_pos, 1, &mut comp_offset)?;
        }

        let end = dst_pos
            .checked_add(comp_bytes)
            .ok_or_else(|| SandboxError::MalformedInput("LZ77 match length overflow".into()))?;
        if comp_offset == 0 || comp_offset > dst_pos || end > dst.len() {
            return Err(SandboxError::MalformedInput(format!(
                "invalid R2004 LZ77 back-reference (pos={dst_pos}, offset={comp_offset}, len={comp_bytes}, cap={})",
                dst.len()
            )));
        }

        // Preserve overlapping run-length repetition (`comp_offset < comp_bytes`), fast-pathing
        // `comp_offset == 1` byte fills (`memset`) for large zero/constant runs.
        if comp_offset == 1 {
            if comp_bytes >= 0x10000 {
                check_deadline(deadline, "R2004+ LZ77 back-reference copy")?;
            }
            let fill_byte = dst[dst_pos - 1];
            dst[dst_pos..end].fill(fill_byte);
        } else {
            for i in dst_pos..end {
                if (i & 0xFFFF) == 0 {
                    check_deadline(deadline, "R2004+ LZ77 back-reference copy")?;
                }
                dst[i] = dst[i - comp_offset];
            }
        }
        dst_pos = end;

        let mut lit_len = usize::from(opcode & 0x03);
        if lit_len == 0 {
            if src_pos >= src.len() {
                break;
            }
            opcode = src[src_pos];
            src_pos += 1;
            if (opcode & 0xF0) == 0 {
                lit_len = read_lz77_literal_length(src, &mut src_pos, opcode, dst.len() - dst_pos);
            }
        }
        if lit_len > 0 {
            if dst_pos.saturating_add(lit_len) <= dst.len() {
                opcode = copy_lz77_literals(src, &mut src_pos, dst, &mut dst_pos, lit_len)?;
            } else {
                break;
            }
        }
    }

    Ok(dst_pos.saturating_sub(dst_offset))
}

#[derive(Clone, Copy, Debug)]
struct PageMapEntry {
    address: u64,
    size: u32,
}

#[derive(Clone, Copy, Debug)]
struct SectionPageRef {
    page_number: i32,
    _comp_size: u32,
    start_offset: u64,
}

#[derive(Debug)]
struct SectionDescriptor {
    name: String,
    size: usize,
    max_decomp_size: usize,
    compressed: u32,
    pages: Vec<SectionPageRef>,
}

#[derive(Default, Clone, Copy, Debug)]
struct ChecksumPolicyState {
    authenticated: bool,
    saw_zero_data_page: bool,
    saw_nonzero_data_page: bool,
}

fn validate_r2004_header_108(encrypted_108: &[u8]) -> Option<(Vec<u8>, bool)> {
    if encrypted_108.len() < 0x6C {
        return None;
    }
    let plain = unmask_r2004_header(&encrypted_108[..0x6C]);
    if &plain[0..12] != b"AcFssFcAJMB\0" {
        return None;
    }
    let stored_crc = read_u32_le(&plain, 0x68).ok()?;
    if stored_crc != 0 {
        let mut zeroed = plain.clone();
        zeroed[0x68..0x6C].fill(0);
        if ieee_crc32(&zeroed) != stored_crc {
            return None;
        }
        Some((plain, true))
    } else {
        Some((plain, false))
    }
}

fn resolve_r2004_header(bytes: &[u8]) -> Result<(Vec<u8>, bool), SandboxError> {
    if let Some(valid) = validate_r2004_header_108(&bytes[0x80..0xEC]) {
        return Ok(valid);
    }

    // Primary header failed magic or IEEE CRC-32; probe trailing mirror via `secondHeaderAddr`
    // and standard `EOF - 0x6C` / `EOF - 0x80` fallback offsets.
    let primary_plain = unmask_r2004_header(&bytes[0x80..0xEC]);
    let primary_had_crc = read_u32_le(&primary_plain, 0x68).unwrap_or(0) != 0;
    let second_hdr_addr = read_u64_le(&primary_plain, 0x34)
        .ok()
        .and_then(|v| usize::try_from(v).ok());

    let mut candidates = [None; 3];
    let mut n = 0usize;
    let mut push_cand = |off_opt: Option<usize>| {
        if let Some(off) = off_opt {
            if off >= 0x100
                && off.checked_add(0x6C).is_some_and(|end| end <= bytes.len())
                && !candidates[..n].contains(&Some(off))
            {
                candidates[n] = Some(off);
                n += 1;
            }
        }
    };
    push_cand(second_hdr_addr);
    push_cand(bytes.len().checked_sub(0x6C));
    push_cand(bytes.len().checked_sub(0x80));

    for off in candidates[..n].iter().flatten() {
        if let Some((mirror_plain, mirror_has_crc)) =
            validate_r2004_header_108(&bytes[*off..*off + 0x6C])
        {
            if !primary_had_crc || mirror_has_crc {
                return Ok((mirror_plain, mirror_has_crc));
            }
        }
    }

    Err(SandboxError::MalformedInput(
        "R2004+ file header validation failed (invalid AcFssFcAJMB magic or IEEE CRC-32 in primary and mirror headers)"
            .into(),
    ))
}

fn verify_system_page_checksum(
    bytes: &[u8],
    page_addr: usize,
    comp_end: usize,
    require_auth: bool,
    page_name: &str,
) -> Result<bool, SandboxError> {
    let stored = read_u32_le(bytes, page_addr + 16)?;
    if stored != 0 || require_auth {
        let mut hdr0 = [0u8; 20];
        hdr0.copy_from_slice(&bytes[page_addr..page_addr + 20]);
        hdr0[16..20].fill(0);
        let expected = dwg_adler32(dwg_adler32(0, &hdr0), &bytes[page_addr + 20..comp_end]);
        if stored != expected {
            return Err(SandboxError::MalformedInput(format!(
                "R2004+ {page_name} system page checksum mismatch (stored=0x{stored:08x}, computed=0x{expected:08x})"
            )));
        }
    }
    Ok(stored != 0)
}

/// Unpacks an `AC1018`–`AC1032` paginated DWG container into normalized logical sections.
pub fn unpack_r2004(
    bytes: &[u8],
    release: DwgRelease,
    max_decomp_bytes: usize,
    deadline: Option<Instant>,
) -> Result<DwgContainer, SandboxError> {
    unpack_r2004_verified(bytes, release, max_decomp_bytes, deadline).map(|(c, _)| c)
}

/// Unpacks an `AC1018`–`AC1032` paginated DWG container and returns `(container, authenticated_checksums)`
/// indicating whether the container carried authenticated non-zero R2004 checksums.
pub(crate) fn unpack_r2004_verified(
    bytes: &[u8],
    release: DwgRelease,
    max_decomp_bytes: usize,
    deadline: Option<Instant>,
) -> Result<(DwgContainer, bool), SandboxError> {
    check_deadline(deadline, "R2004+ container header")?;
    if bytes.len() < 0x100 {
        return Err(SandboxError::MalformedInput(
            "R2004+ DWG file is smaller than 256-byte file header".into(),
        ));
    }

    let maint_version = bytes[0x12];
    let codepage = u16::from_le_bytes([bytes[0x13], bytes[0x14]]);
    let security_type = read_u32_le(bytes, 0x18)?;
    if (security_type & 0x0001) != 0 {
        return Err(SandboxError::UnsupportedFormat(
            "password-encrypted DWG files are not supported".into(),
        ));
    }

    let (decrypted, header_has_crc) = resolve_r2004_header(bytes)?;

    let section_map_id = read_i32_le(&decrypted, 0x50)?;
    let section_map_rel = read_u64_le(&decrypted, 0x54)?;
    let section_info_id = read_i32_le(&decrypted, 0x5C)?;
    let _section_array_size = read_i32_le(&decrypted, 0x60)?;

    // Locate Section Page Map (system section 0x41630E3B) at `section_map_rel + 0x100`.
    let mut map_addr = section_map_rel
        .checked_add(0x100)
        .ok_or_else(|| SandboxError::MalformedInput("R2004 section map offset overflow".into()))?
        as usize;

    if map_addr.saturating_add(20) > bytes.len()
        || read_u32_le(bytes, map_addr).unwrap_or(0) != SYSTEM_PAGE_MAP_MAGIC
    {
        // Fallback backwards scan on 0x20-byte boundaries (some generators write a shifted offset).
        let mut found = None;
        let mut cur = bytes.len() & !0x1F;
        while cur >= 0x120 {
            cur -= 0x20;
            if cur + 20 <= bytes.len()
                && read_u32_le(bytes, cur).unwrap_or(0) == SYSTEM_PAGE_MAP_MAGIC
            {
                found = Some(cur);
                break;
            }
        }
        map_addr = found.ok_or_else(|| {
            SandboxError::MalformedInput(
                "failed to locate R2004+ Section Page Map (0x41630E3B)".into(),
            )
        })?;
    }

    let map_decomp_size = read_u32_le(bytes, map_addr + 4)? as usize;
    let map_comp_size = read_u32_le(bytes, map_addr + 8)? as usize;
    let map_comp_type = read_u32_le(bytes, map_addr + 12)?;
    let map_data_start = map_addr + 20;
    let map_data_end = map_data_start
        .checked_add(map_comp_size)
        .ok_or_else(|| SandboxError::MalformedInput("section map size overflow".into()))?;
    if map_data_end > bytes.len() {
        return Err(SandboxError::MalformedInput(
            "R2004+ Section Page Map compressed payload extends past EOF".into(),
        ));
    }
    let map_has_crc = verify_system_page_checksum(
        bytes,
        map_addr,
        map_data_end,
        header_has_crc,
        "Section Page Map",
    )?;
    if map_decomp_size == 0 || map_decomp_size > max_decomp_bytes.min(64 * 1024 * 1024) {
        return Err(SandboxError::MemoryLimitExceeded(format!(
            "R2004+ Section Page Map decompressed size {map_decomp_size} exceeds budget"
        )));
    }

    let mut page_map_raw = vec![0u8; map_decomp_size];
    if map_comp_type == 2 {
        let written = decompress_r2004_lz77_with_deadline(
            &bytes[map_data_start..map_data_end],
            &mut page_map_raw,
            0,
            deadline,
        )?;
        if written < map_decomp_size {
            return Err(SandboxError::MalformedInput(format!(
                "R2004+ Section Page Map decompressed {written} bytes (< required {map_decomp_size})"
            )));
        }
    } else {
        if map_comp_size < map_decomp_size {
            return Err(SandboxError::MalformedInput(format!(
                "R2004+ uncompressed Section Page Map {map_comp_size} < {map_decomp_size}"
            )));
        }
        page_map_raw.copy_from_slice(&bytes[map_data_start..map_data_start + map_decomp_size]);
    }

    // Parse Section Page Map entries: `(number: i32, size: u32)` with running address starting at 0x100.
    // Negative `number` indicates a free-space gap record with 4 extra u32 fields (16 bytes:
    // parent, left, right, reserved) following `(number, size)`.
    let mut page_map: HashMap<i32, PageMapEntry> = HashMap::new();
    let mut running_addr: u64 = 0x100;
    let mut off = 0usize;
    let mut map_iters = 0u32;
    while off + 8 <= page_map_raw.len() {
        map_iters = map_iters.wrapping_add(1);
        if (map_iters & 0x3FF) == 0 {
            check_deadline(deadline, "R2004+ Section Page Map")?;
        }
        let number = read_i32_le(&page_map_raw, off)?;
        let size = read_u32_le(&page_map_raw, off + 4)?;
        off += 8;

        if number < 0 {
            if off
                .checked_add(16)
                .is_none_or(|end| end > page_map_raw.len())
            {
                return Err(SandboxError::MalformedInput(
                    "truncated R2004+ free-space page record in Section Page Map".into(),
                ));
            }
            off += 16;
            running_addr = running_addr.saturating_add(u64::from(size));
            continue;
        }

        let addr = if number == section_map_id {
            map_addr as u64
        } else {
            running_addr
        };
        if number > 0 {
            page_map.insert(
                number,
                PageMapEntry {
                    address: addr,
                    size,
                },
            );
            running_addr = running_addr.saturating_add(u64::from(size));
        }
    }
    drop(page_map_raw);

    // Locate & decompress Section Info (Data Section Map, 0x4163003B).
    let info_entry = page_map.get(&section_info_id).ok_or_else(|| {
        SandboxError::MalformedInput(format!(
            "R2004+ Section Info page id {section_info_id} not found in Page Map"
        ))
    })?;
    let info_addr = info_entry.address as usize;
    if info_addr.saturating_add(20) > bytes.len() {
        return Err(SandboxError::MalformedInput(
            "R2004+ Section Info header extends past EOF".into(),
        ));
    }
    let info_magic = read_u32_le(bytes, info_addr)?;
    if info_magic != SECTION_INFO_MAGIC {
        return Err(SandboxError::MalformedInput(format!(
            "invalid R2004+ Section Info magic 0x{info_magic:08x}"
        )));
    }
    let info_decomp_size = read_u32_le(bytes, info_addr + 4)? as usize;
    let info_comp_size = read_u32_le(bytes, info_addr + 8)? as usize;
    let info_comp_type = read_u32_le(bytes, info_addr + 12)?;
    let info_data_start = info_addr + 20;
    let info_data_end = info_data_start
        .checked_add(info_comp_size)
        .ok_or_else(|| SandboxError::MalformedInput("Section Info size overflow".into()))?;
    if info_data_end > bytes.len() {
        return Err(SandboxError::MalformedInput(
            "R2004+ Section Info payload extends past EOF".into(),
        ));
    }
    let info_has_crc = verify_system_page_checksum(
        bytes,
        info_addr,
        info_data_end,
        header_has_crc || map_has_crc,
        "Section Info",
    )?;
    let scratch_overhead = page_map
        .len()
        .saturating_mul(std::mem::size_of::<(i32, PageMapEntry)>());
    if info_decomp_size < 20
        || info_decomp_size > max_decomp_bytes.min(64 * 1024 * 1024)
        || scratch_overhead.saturating_add(info_decomp_size) > max_decomp_bytes
    {
        return Err(SandboxError::MemoryLimitExceeded(format!(
            "R2004+ Section Info size {info_decomp_size} exceeds budget"
        )));
    }

    let mut info_raw = vec![0u8; info_decomp_size];
    if info_comp_type == 2 {
        let written = decompress_r2004_lz77_with_deadline(
            &bytes[info_data_start..info_data_end],
            &mut info_raw,
            0,
            deadline,
        )?;
        if written < info_decomp_size {
            return Err(SandboxError::MalformedInput(format!(
                "R2004+ Section Info decompressed {written} bytes (< required {info_decomp_size})"
            )));
        }
    } else {
        if info_comp_size < info_decomp_size {
            return Err(SandboxError::MalformedInput(format!(
                "R2004+ uncompressed Section Info {info_comp_size} < {info_decomp_size}"
            )));
        }
        info_raw.copy_from_slice(&bytes[info_data_start..info_data_start + info_decomp_size]);
    }

    let num_desc = (read_u32_le(&info_raw, 0)? as usize).min(MAX_SECTION_DESCRIPTORS);
    let mut cursor = 20usize;
    let mut descriptors = Vec::with_capacity(num_desc);

    for _ in 0..num_desc {
        if cursor + 96 > info_raw.len() {
            return Err(SandboxError::MalformedInput(
                "truncated R2004+ Section Info descriptor".into(),
            ));
        }
        let sec_size = read_u64_le(&info_raw, cursor)? as usize;
        let mut num_pages = read_u32_le(&info_raw, cursor + 8)? as usize;
        let max_page_decomp = read_u32_le(&info_raw, cursor + 12)? as usize;
        let _unknown = read_u32_le(&info_raw, cursor + 16)?;
        let compressed = read_u32_le(&info_raw, cursor + 20)?;
        let _sec_type = read_u32_le(&info_raw, cursor + 24)?;
        let _encrypted = read_u32_le(&info_raw, cursor + 28)?;
        let name_raw = &info_raw[cursor + 32..cursor + 96];
        let name_end = name_raw
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(name_raw.len());
        let name = String::from_utf8_lossy(&name_raw[..name_end]).into_owned();
        cursor += 96;

        if num_pages > MAX_PAGES_PER_SECTION {
            return Err(SandboxError::MalformedInput(format!(
                "section {name} page count {num_pages} exceeds safety cap"
            )));
        }
        if max_page_decomp > MAX_PAGE_DECOMP_BYTES {
            return Err(SandboxError::MalformedInput(format!(
                "section {name} max_decomp_size {max_page_decomp} exceeds safety cap {MAX_PAGE_DECOMP_BYTES}"
            )));
        }

        let mut pages = Vec::with_capacity(num_pages);
        let mut idx = 0usize;
        while idx < num_pages {
            if cursor + 16 > info_raw.len() {
                return Err(SandboxError::MalformedInput(format!(
                    "truncated R2004+ Section Info page entry for section {name}"
                )));
            }
            let pnum = read_i32_le(&info_raw, cursor)?;
            let psize = read_u32_le(&info_raw, cursor + 4)?;
            let paddr = read_u64_le(&info_raw, cursor + 8)?;
            cursor += 16;
            if pnum < 0 {
                // Gap entry: extend loop bound by 1 (up to safety cap) and skip page.
                if num_pages < MAX_PAGES_PER_SECTION {
                    num_pages += 1;
                }
            } else {
                pages.push(SectionPageRef {
                    page_number: pnum,
                    _comp_size: psize,
                    start_offset: paddr,
                });
            }
            idx += 1;
        }

        descriptors.push(SectionDescriptor {
            name,
            size: sec_size,
            max_decomp_size: max_page_decomp,
            compressed,
            pages,
        });
    }
    drop(info_raw);

    let mut total_budget_used = scratch_overhead;
    let mut header_section = Vec::new();
    let mut classes_section = Vec::new();
    let mut handles_section = Vec::new();
    let mut objects_section = Vec::new();
    let mut template_section = Vec::new();
    let mut checksum_policy = ChecksumPolicyState {
        authenticated: header_has_crc || map_has_crc || info_has_crc,
        saw_zero_data_page: false,
        saw_nonzero_data_page: false,
    };

    for desc in &descriptors {
        check_deadline(deadline, "R2004+ section reassembly")?;
        let target_slot = if desc.name.eq_ignore_ascii_case("AcDb:Header") {
            Some(&mut header_section)
        } else if desc.name.eq_ignore_ascii_case("AcDb:Classes") {
            Some(&mut classes_section)
        } else if desc.name.eq_ignore_ascii_case("AcDb:Handles") {
            Some(&mut handles_section)
        } else if desc.name.eq_ignore_ascii_case("AcDb:AcDbObjects") {
            Some(&mut objects_section)
        } else if desc.name.eq_ignore_ascii_case("AcDb:Template") {
            Some(&mut template_section)
        } else {
            None
        };

        let Some(slot) = target_slot else {
            continue;
        };

        let section_bytes = reassemble_section_checked(
            bytes,
            desc,
            &page_map,
            max_decomp_bytes.saturating_sub(total_budget_used),
            deadline,
            &mut checksum_policy,
        )?;
        total_budget_used = total_budget_used.saturating_add(section_bytes.capacity());
        *slot = section_bytes;
    }

    if header_section.is_empty() || handles_section.is_empty() || objects_section.is_empty() {
        return Err(SandboxError::MalformedInput(
            "R2004+ container missing required AcDb:Header, AcDb:Handles, or AcDb:AcDbObjects section"
                .into(),
        ));
    }

    let authenticated_checksums =
        checksum_policy.authenticated || checksum_policy.saw_nonzero_data_page;
    Ok((
        DwgContainer {
            release,
            maint_version,
            codepage,
            header_section,
            classes_section,
            handles_section,
            objects_section,
            template_section,
        },
        authenticated_checksums,
    ))
}

#[cfg(test)]
fn reassemble_section(
    file_bytes: &[u8],
    desc: &SectionDescriptor,
    page_map: &HashMap<i32, PageMapEntry>,
    remaining_budget: usize,
    deadline: Option<Instant>,
) -> Result<Vec<u8>, SandboxError> {
    let mut policy = ChecksumPolicyState::default();
    reassemble_section_checked(
        file_bytes,
        desc,
        page_map,
        remaining_budget,
        deadline,
        &mut policy,
    )
}

fn reassemble_section_checked(
    file_bytes: &[u8],
    desc: &SectionDescriptor,
    page_map: &HashMap<i32, PageMapEntry>,
    remaining_budget: usize,
    deadline: Option<Instant>,
    checksum_policy: &mut ChecksumPolicyState,
) -> Result<Vec<u8>, SandboxError> {
    if desc.pages.is_empty() || desc.size == 0 {
        return Ok(Vec::new());
    }

    let is_handles = desc.name.eq_ignore_ascii_case("AcDb:Handles");
    if is_handles && desc.size > MAX_HANDLES_SECTION_BYTES {
        return Err(SandboxError::MalformedInput(format!(
            "section {} size {} exceeds 64 MiB safety limit",
            desc.name, desc.size
        )));
    }
    if desc.max_decomp_size == 0 || desc.max_decomp_size > MAX_PAGE_DECOMP_BYTES {
        return Err(SandboxError::MalformedInput(format!(
            "section {} has invalid max_decomp_size {}",
            desc.name, desc.max_decomp_size
        )));
    }

    let live_need = if desc.compressed == 2 {
        desc.size.checked_add(desc.max_decomp_size).ok_or_else(|| {
            SandboxError::MemoryLimitExceeded(format!(
                "section {} live allocation size overflow",
                desc.name
            ))
        })?
    } else {
        desc.size
    };
    if live_need > remaining_budget {
        return Err(SandboxError::MemoryLimitExceeded(format!(
            "section {} requires {} live bytes (exceeds remaining budget {})",
            desc.name, live_need, remaining_budget
        )));
    }

    let mut out = vec![0u8; desc.size];
    let mut page_buf = if desc.compressed == 2 {
        vec![0u8; desc.max_decomp_size]
    } else {
        Vec::new()
    };
    let mut intervals: Vec<(usize, usize)> = Vec::with_capacity(desc.pages.len());

    for &page_ref in &desc.pages {
        check_deadline(deadline, "R2004+ data page")?;
        let pnum = page_ref.page_number;
        if pnum == 0 {
            continue;
        }
        let start_offset = usize::try_from(page_ref.start_offset).map_err(|_| {
            SandboxError::MalformedInput(format!(
                "section {} page {pnum} start_offset {} overflows usize",
                desc.name, page_ref.start_offset
            ))
        })?;
        if start_offset >= desc.size {
            return Err(SandboxError::MalformedInput(format!(
                "section {} page {pnum} authoritative start_offset 0x{start_offset:x} exceeds section size 0x{:x}",
                desc.name, desc.size
            )));
        }
        let expected_len = (desc.size - start_offset).min(desc.max_decomp_size);
        let dst_end = start_offset + expected_len;

        let entry = page_map.get(&pnum).ok_or_else(|| {
            SandboxError::MalformedInput(format!(
                "section {} references missing page {pnum}",
                desc.name
            ))
        })?;
        let addr = entry.address as usize;
        if addr.saturating_add(32) > file_bytes.len() {
            return Err(SandboxError::MalformedInput(format!(
                "section {} page {pnum} header at 0x{addr:x} exceeds EOF",
                desc.name
            )));
        }

        let sec_mask = PAGE_HEADER_XOR_BASE ^ (addr as u32);
        let mut hdr = [0u32; 8];
        for (k, word) in hdr.iter_mut().enumerate() {
            let raw = read_u32_le(file_bytes, addr + k * 4)?;
            *word = raw ^ sec_mask;
        }
        let page_type = hdr[0];
        let data_size = hdr[2] as usize; // compressed size on disk

        if page_type != DATA_PAGE_MAGIC {
            return Err(SandboxError::MalformedInput(format!(
                "section {} page {pnum} has invalid magic 0x{page_type:08x}",
                desc.name
            )));
        }

        let payload_start = addr + 32;
        let payload_crc_end = payload_start
            .checked_add(data_size)
            .ok_or_else(|| SandboxError::MalformedInput("data page size overflow".into()))?;
        if payload_crc_end > file_bytes.len() {
            return Err(SandboxError::MalformedInput(format!(
                "section {} page {pnum} payload (0x{payload_start:x}..0x{payload_crc_end:x}) exceeds EOF",
                desc.name
            )));
        }

        // Verify two-level DWG Adler-32 data & header checksums (`hdr[7]` & `hdr[6]`).
        // All-zero `(0, 0)` checksums are accepted only in unauthenticated synthetic fixtures;
        // mixed zero/non-zero streams or any 1-bit mismatch fail closed.
        let stored_hdr_crc = hdr[6];
        let stored_data_crc = hdr[7];
        if stored_hdr_crc == 0 && stored_data_crc == 0 {
            if checksum_policy.authenticated || checksum_policy.saw_nonzero_data_page {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} page {pnum} missing required R2004+ data/header checksum in authenticated container",
                    desc.name
                )));
            }
            checksum_policy.saw_zero_data_page = true;
        } else {
            if checksum_policy.saw_zero_data_page {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} page {pnum} mixed zero and non-zero R2004+ data page checksums",
                    desc.name
                )));
            }
            checksum_policy.saw_nonzero_data_page = true;
            checksum_policy.authenticated = true;
            let calc_data_crc = dwg_adler32(0, &file_bytes[payload_start..payload_crc_end]);
            if stored_data_crc != calc_data_crc {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} page {pnum} dataChecksum mismatch (stored=0x{stored_data_crc:08x}, computed=0x{calc_data_crc:08x})",
                    desc.name
                )));
            }
            let mut plain_hdr = [0u8; 32];
            for (k, &w) in hdr.iter().enumerate() {
                let word = if k == 6 { 0 } else { w };
                plain_hdr[k * 4..(k + 1) * 4].copy_from_slice(&word.to_le_bytes());
            }
            let calc_hdr_crc = dwg_adler32(calc_data_crc, &plain_hdr);
            if stored_hdr_crc != calc_hdr_crc {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} page {pnum} headerChecksum mismatch (stored=0x{stored_hdr_crc:08x}, computed=0x{calc_hdr_crc:08x})",
                    desc.name
                )));
            }
        }

        if desc.compressed == 2 {
            let written = decompress_r2004_lz77_with_deadline(
                &file_bytes[payload_start..payload_crc_end],
                &mut page_buf,
                0,
                deadline,
            )?;
            if written < expected_len {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} page {pnum} decompressed {written} bytes (< required {expected_len})",
                    desc.name
                )));
            }
            out[start_offset..dst_end].copy_from_slice(&page_buf[..expected_len]);
        } else {
            let map_payload_len = (entry.size as usize).saturating_sub(32);
            let avail_payload = data_size.min(map_payload_len);
            if avail_payload < expected_len {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} uncompressed page {pnum} payload too short ({avail_payload} < required {expected_len}, hdr_size={data_size}, page_map_payload={map_payload_len})",
                    desc.name
                )));
            }
            let payload_end = payload_start
                .checked_add(expected_len)
                .ok_or_else(|| SandboxError::MalformedInput("page copy overflow".into()))?;
            if payload_end > file_bytes.len() {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} uncompressed page {pnum} out of bounds",
                    desc.name
                )));
            }
            out[start_offset..dst_end].copy_from_slice(&file_bytes[payload_start..payload_end]);
        }
        intervals.push((start_offset, dst_end));
    }

    intervals.sort_unstable_by_key(|&(start, _)| start);
    let mut covered_end = 0usize;
    for (start, end) in intervals {
        if is_handles {
            if start != covered_end {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} page coverage gap or overlap (expected 0x{covered_end:x}, got 0x{start:x})",
                    desc.name
                )));
            }
        } else if start < covered_end {
            return Err(SandboxError::MalformedInput(format!(
                "section {} page overlap (prev_end=0x{covered_end:x}, next_start=0x{start:x})",
                desc.name
            )));
        }
        covered_end = covered_end.max(end);
    }
    if is_handles && covered_end != desc.size {
        return Err(SandboxError::MalformedInput(format!(
            "section {} incomplete page coverage ({covered_end} != {})",
            desc.name, desc.size
        )));
    }

    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn unmask_r2004_header_is_self_inverse_and_recovers_acfss_magic() {
        let mut plain = vec![0u8; 128];
        plain[0..11].copy_from_slice(b"AcFssFcAJMB");
        let masked = unmask_r2004_header(&plain);
        assert_ne!(&masked[0..11], b"AcFssFcAJMB");
        let recovered = unmask_r2004_header(&masked);
        assert_eq!(recovered, plain);
    }

    #[test]
    fn lz77_decompresses_literals_short_and_overlapping_backrefs_and_stops_at_0x11() {
        let comp = [0x01, b'A', b'B', b'C', b'D', 0x40, 0x00, 0x11];
        let mut out = vec![0u8; 16];
        let written = decompress_r2004_lz77(&comp, &mut out, 0).unwrap();
        assert_eq!(written, 7);
        assert_eq!(&out[..7], b"ABCDDDD");

        let comp2 = [0x01, b'X', b'Y', b'Z', b'W', 0x24, 0x04, 0x00, 0x11];
        let mut out2 = vec![0u8; 16];
        let written2 = decompress_r2004_lz77(&comp2, &mut out2, 0).unwrap();
        assert_eq!(written2, 10);
        assert_eq!(&out2[..10], b"XYZWZWZWZW");
    }

    #[test]
    fn lz77_rejects_out_of_bounds_backref_and_buffer_overrun() {
        let bad_off = [0x40, 0x05, 0x11];
        let mut out = vec![0u8; 16];
        assert!(decompress_r2004_lz77(&bad_off, &mut out, 0).is_err());

        let bad_lit = [0x0F, 1, 2, 3, 4];
        let mut tiny = vec![0u8; 4];
        assert!(decompress_r2004_lz77(&bad_lit, &mut tiny, 0).is_err());
    }

    fn encode_r2004_lz77_literals(raw: &[u8]) -> Vec<u8> {
        assert!(raw.len() >= 4, "literal stream requires >= 4 bytes");
        let mut out = Vec::with_capacity(raw.len() + 8);
        if raw.len() <= 18 {
            out.push((raw.len() - 3) as u8);
        } else {
            out.push(0x00);
            let mut rem = raw.len() - 18;
            while rem > 0xFF {
                out.push(0x00);
                rem -= 0xFF;
            }
            out.push(rem as u8);
        }
        out.extend_from_slice(raw);
        out.push(0x11);
        out
    }

    pub(crate) fn build_synthetic_r2004_container(
        sections: &[(&str, Vec<u8>)],
        insert_negative_gap: bool,
        inject_missing_positive_page: bool,
    ) -> Vec<u8> {
        let mut file = vec![0u8; 0x100];
        file[0..6].copy_from_slice(b"AC1024");
        file[0x12] = 0; // maint_version
        file[0x13..0x15].copy_from_slice(&30u16.to_le_bytes()); // ANSI_1252

        let mut page_map_raw = Vec::new();
        let mut info_raw = Vec::new();
        info_raw.extend_from_slice(&(sections.len() as u32).to_le_bytes());
        info_raw.extend_from_slice(&[0u8; 16]); // Section Info header tail

        let mut next_page_id: i32 = 1;
        for (idx, (name, payload)) in sections.iter().enumerate() {
            if insert_negative_gap && idx == 1 {
                // Insert a 0x40-byte free-space gap at current file offset with 4 extra u32 fields.
                let gap_size = 0x40u32;
                file.extend_from_slice(&vec![0xCCu8; gap_size as usize]);
                page_map_raw.extend_from_slice(&(-1i32).to_le_bytes());
                page_map_raw.extend_from_slice(&gap_size.to_le_bytes());
                // parent, left, right, reserved (16 bytes)
                page_map_raw.extend_from_slice(&0u32.to_le_bytes());
                page_map_raw.extend_from_slice(&0u32.to_le_bytes());
                page_map_raw.extend_from_slice(&0u32.to_le_bytes());
                page_map_raw.extend_from_slice(&0u32.to_le_bytes());
            }

            let comp = encode_r2004_lz77_literals(payload);
            let addr = file.len() as u32;
            let page_id = next_page_id;
            next_page_id += 1;

            let sec_mask = PAGE_HEADER_XOR_BASE ^ addr;
            let hdr_words: [u32; 8] = [
                DATA_PAGE_MAGIC,
                (idx + 1) as u32,
                comp.len() as u32,
                payload.len() as u32,
                0, // start_offset
                0,
                0,
                0,
            ];
            for w in hdr_words {
                file.extend_from_slice(&(w ^ sec_mask).to_le_bytes());
            }
            file.extend_from_slice(&comp);
            let total_page_bytes = (32 + comp.len()) as u32;
            page_map_raw.extend_from_slice(&page_id.to_le_bytes());
            page_map_raw.extend_from_slice(&total_page_bytes.to_le_bytes());

            // Section descriptor (96 bytes + 16-byte page ref)
            info_raw.extend_from_slice(&(payload.len() as u64).to_le_bytes());
            let page_count = if inject_missing_positive_page && idx == 0 {
                2u32
            } else {
                1u32
            };
            info_raw.extend_from_slice(&page_count.to_le_bytes());
            info_raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            info_raw.extend_from_slice(&0u32.to_le_bytes()); // unknown
            info_raw.extend_from_slice(&2u32.to_le_bytes()); // compressed = 2 (LZ77)
            info_raw.extend_from_slice(&((idx + 1) as u32).to_le_bytes()); // sec_type
            info_raw.extend_from_slice(&0u32.to_le_bytes()); // encrypted = 0
            let mut name_buf = [0u8; 64];
            let nb = name.as_bytes();
            name_buf[..nb.len()].copy_from_slice(nb);
            info_raw.extend_from_slice(&name_buf);

            // Page reference entry (16 bytes)
            info_raw.extend_from_slice(&page_id.to_le_bytes());
            info_raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            info_raw.extend_from_slice(&0u64.to_le_bytes());
            if inject_missing_positive_page && idx == 0 {
                // Missing positive page id 999
                info_raw.extend_from_slice(&999i32.to_le_bytes());
                info_raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
                info_raw.extend_from_slice(&(payload.len() as u64).to_le_bytes());
            }
        }

        // Write Section Info (0x4163003B)
        let info_page_id = next_page_id;
        next_page_id += 1;
        let info_comp = encode_r2004_lz77_literals(&info_raw);
        let info_total = (20 + info_comp.len()) as u32;
        file.extend_from_slice(&SECTION_INFO_MAGIC.to_le_bytes());
        file.extend_from_slice(&(info_raw.len() as u32).to_le_bytes());
        file.extend_from_slice(&(info_comp.len() as u32).to_le_bytes());
        file.extend_from_slice(&2u32.to_le_bytes()); // LZ77
        file.extend_from_slice(&0u32.to_le_bytes()); // unknown
        file.extend_from_slice(&info_comp);
        page_map_raw.extend_from_slice(&info_page_id.to_le_bytes());
        page_map_raw.extend_from_slice(&info_total.to_le_bytes());

        // Write Section Page Map (0x41630E3B)
        let map_page_id = next_page_id;
        let map_addr = file.len() as u64;
        let map_comp = encode_r2004_lz77_literals(&page_map_raw);
        file.extend_from_slice(&SYSTEM_PAGE_MAP_MAGIC.to_le_bytes());
        file.extend_from_slice(&(page_map_raw.len() as u32).to_le_bytes());
        file.extend_from_slice(&(map_comp.len() as u32).to_le_bytes());
        file.extend_from_slice(&2u32.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&map_comp);

        // Fill & mask 0x80..0x100 file header
        let mut plain_hdr = vec![0u8; 0x80];
        plain_hdr[0..11].copy_from_slice(b"AcFssFcAJMB");
        plain_hdr[0x50..0x54].copy_from_slice(&map_page_id.to_le_bytes());
        plain_hdr[0x54..0x5C].copy_from_slice(&(map_addr - 0x100).to_le_bytes());
        plain_hdr[0x5C..0x60].copy_from_slice(&info_page_id.to_le_bytes());
        plain_hdr[0x60..0x64].copy_from_slice(&(map_page_id + 10).to_le_bytes());
        let masked = unmask_r2004_header(&plain_hdr);
        file[0x80..0x100].copy_from_slice(&masked);
        file
    }

    #[test]
    fn unpack_r2004_handles_negative_free_page_gap_and_lz77_sections() {
        let hdr_bytes = b"HEADER_PAYLOAD_12345678".to_vec();
        let cls_bytes = b"CLASSES_PAYLOAD_87654321".to_vec();
        let hdl_bytes = b"HANDLES_PAYLOAD_ABCDEFGH".to_vec();
        let obj_bytes = b"OBJECTS_PAYLOAD_IJKLMNOP".to_vec();
        let dwg = build_synthetic_r2004_container(
            &[
                ("AcDb:Header", hdr_bytes.clone()),
                ("AcDb:Classes", cls_bytes.clone()),
                ("AcDb:Handles", hdl_bytes.clone()),
                ("AcDb:AcDbObjects", obj_bytes.clone()),
            ],
            true,
            false,
        );

        let unpacked =
            unpack_r2004(&dwg, DwgRelease::R2010, 4 * 1024 * 1024, None).expect("unpack r2004");
        assert_eq!(unpacked.header_section, hdr_bytes);
        assert_eq!(unpacked.classes_section, cls_bytes);
        assert_eq!(unpacked.handles_section, hdl_bytes);
        assert_eq!(unpacked.objects_section, obj_bytes);
    }

    #[test]
    fn unpack_r2004_rejects_missing_positive_page_and_enforces_budget_and_timeout() {
        let sections = [
            ("AcDb:Header", b"HEADER_PAYLOAD_12345678".to_vec()),
            ("AcDb:Handles", b"HANDLES_PAYLOAD_ABCDEFGH".to_vec()),
            ("AcDb:AcDbObjects", b"OBJECTS_PAYLOAD_IJKLMNOP".to_vec()),
        ];

        // 1. Missing positive page id must return MalformedInput (not silent zero-fill)
        let missing_page_dwg = build_synthetic_r2004_container(&sections, false, true);
        assert!(matches!(
            unpack_r2004(&missing_page_dwg, DwgRelease::R2010, 4 * 1024 * 1024, None),
            Err(SandboxError::MalformedInput(_))
        ));

        // 2. Tiny budget must return MemoryLimitExceeded
        let valid_dwg = build_synthetic_r2004_container(&sections, true, false);
        assert!(matches!(
            unpack_r2004(&valid_dwg, DwgRelease::R2010, 64, None),
            Err(SandboxError::MemoryLimitExceeded(_))
        ));

        // 3. Expired deadline must return Timeout
        let expired = Instant::now().checked_sub(std::time::Duration::from_millis(5));
        assert!(matches!(
            unpack_r2004(&valid_dwg, DwgRelease::R2010, 4 * 1024 * 1024, expired),
            Err(SandboxError::Timeout(_))
        ));

        // 4. Truncated compressed data page payload must fail with MalformedInput (no EOF clamping)
        let mut trunc_dwg = build_synthetic_r2004_container(&sections, false, false);
        // Flip the compressed data_size word of page 1 (at file offset 0x100) to exceed EOF.
        let sec_mask = PAGE_HEADER_XOR_BASE ^ 0x100u32;
        let bad_data_size = (trunc_dwg.len() as u32 + 1024) ^ sec_mask;
        trunc_dwg[0x108..0x10C].copy_from_slice(&bad_data_size.to_le_bytes());
        assert!(matches!(
            unpack_r2004(&trunc_dwg, DwgRelease::R2010, 4 * 1024 * 1024, None),
            Err(SandboxError::MalformedInput(_))
        ));
    }

    #[test]
    fn unpack_r2004_handles_incremental_gaps_stale_hdr_offset_and_large_preview() {
        assert_eq!(DEFAULT_MAX_DECOMP_BYTES, 512 * 1024 * 1024);

        // Multi-page objects section (2 pages of 64 bytes each = 128 bytes) written in reverse
        // physical order with stale/wrong 32-bit `hdr[4]` start_offset, 54 negative gap records,
        // `lastSectionId < sectionMapId`, `pageNumber > sectionArraySize`, and a 31,744-byte
        // Preview section (`0x7C00 > 0x7400`).
        let hdr_bytes = b"HEADER_INC_PAYLOAD_0001".to_vec();
        let hdl_bytes = b"HANDLES_INC_PAYLOAD_002".to_vec();
        let mut obj_bytes = Vec::with_capacity(128);
        for i in 0..128u8 {
            obj_bytes.push(i.wrapping_mul(3).wrapping_add(7));
        }
        let preview_bytes = vec![0x5Au8; 31_744];

        let mut file = vec![0u8; 0x100];
        file[0..6].copy_from_slice(b"AC1024");
        file[0x12] = 0;
        file[0x13..0x15].copy_from_slice(&30u16.to_le_bytes());

        let mut page_map_raw = Vec::new();
        let mut info_raw = Vec::new();
        info_raw.extend_from_slice(&4u32.to_le_bytes()); // 4 logical sections
        info_raw.extend_from_slice(&[0u8; 16]);

        let mut next_page_id: i32 = 1;
        let push_gap = |file: &mut Vec<u8>, page_map_raw: &mut Vec<u8>, gap_id: i32| {
            let gap_size = 0x20u32;
            file.extend_from_slice(&vec![0xEEu8; gap_size as usize]);
            page_map_raw.extend_from_slice(&gap_id.to_le_bytes());
            page_map_raw.extend_from_slice(&gap_size.to_le_bytes());
            page_map_raw.extend_from_slice(&[0u8; 16]);
        };
        let push_data_page = |file: &mut Vec<u8>,
                              page_map_raw: &mut Vec<u8>,
                              page_id: i32,
                              sec_id: u32,
                              payload: &[u8],
                              stale_hdr_start_offset: u32|
         -> u32 {
            let comp = encode_r2004_lz77_literals(payload);
            let addr = file.len() as u32;
            let sec_mask = PAGE_HEADER_XOR_BASE ^ addr;
            let hdr_words: [u32; 8] = [
                DATA_PAGE_MAGIC,
                sec_id,
                comp.len() as u32,
                payload.len() as u32,
                stale_hdr_start_offset,
                0,
                0,
                0,
            ];
            for w in hdr_words {
                file.extend_from_slice(&(w ^ sec_mask).to_le_bytes());
            }
            file.extend_from_slice(&comp);
            let total = (32 + comp.len()) as u32;
            page_map_raw.extend_from_slice(&page_id.to_le_bytes());
            page_map_raw.extend_from_slice(&total.to_le_bytes());
            comp.len() as u32
        };

        // Inject 54 negative gaps interleaved with pages.
        for g in 1..=27i32 {
            push_gap(&mut file, &mut page_map_raw, -g);
        }

        // Write AcDb:Header (page 1)
        let hdr_pid = next_page_id;
        next_page_id += 1;
        let hdr_comp_len =
            push_data_page(&mut file, &mut page_map_raw, hdr_pid, 1, &hdr_bytes, 999);

        // Write AcDb:AcDbObjects page 1 (logical offset 64..128) BEFORE page 0 (0..64),
        // with deliberately stale `hdr[4]` values (0 and 64 swapped!).
        let obj_pid_hi = next_page_id;
        next_page_id += 1;
        let obj_comp_hi = push_data_page(
            &mut file,
            &mut page_map_raw,
            obj_pid_hi,
            3,
            &obj_bytes[64..128],
            0,
        );

        for g in 28..=54i32 {
            push_gap(&mut file, &mut page_map_raw, -g);
        }

        // Deliberately use high page numbers > section_array_size (e.g. section_array_size = 4).
        let obj_pid_lo = 120i32;
        let obj_comp_lo = push_data_page(
            &mut file,
            &mut page_map_raw,
            obj_pid_lo,
            3,
            &obj_bytes[0..64],
            64,
        );

        let hdl_pid = 121i32;
        let hdl_comp_len =
            push_data_page(&mut file, &mut page_map_raw, hdl_pid, 2, &hdl_bytes, 512);

        let prev_pid = 122i32;
        let prev_comp_len =
            push_data_page(&mut file, &mut page_map_raw, prev_pid, 4, &preview_bytes, 0);
        let _ = next_page_id;

        // Helper to push a section descriptor to info_raw.
        let push_desc = |info_raw: &mut Vec<u8>,
                         name: &str,
                         sec_size: u64,
                         max_decomp: u32,
                         sec_id: u32,
                         pages: &[(i32, u32, u64)]| {
            info_raw.extend_from_slice(&sec_size.to_le_bytes());
            info_raw.extend_from_slice(&(pages.len() as u32).to_le_bytes());
            info_raw.extend_from_slice(&max_decomp.to_le_bytes());
            info_raw.extend_from_slice(&0u32.to_le_bytes());
            info_raw.extend_from_slice(&2u32.to_le_bytes());
            info_raw.extend_from_slice(&sec_id.to_le_bytes());
            info_raw.extend_from_slice(&0u32.to_le_bytes());
            let mut nb = [0u8; 64];
            nb[..name.len()].copy_from_slice(name.as_bytes());
            info_raw.extend_from_slice(&nb);
            for &(pid, csz, start_off) in pages {
                info_raw.extend_from_slice(&pid.to_le_bytes());
                info_raw.extend_from_slice(&csz.to_le_bytes());
                info_raw.extend_from_slice(&start_off.to_le_bytes());
            }
        };

        push_desc(
            &mut info_raw,
            "AcDb:Header",
            hdr_bytes.len() as u64,
            hdr_bytes.len() as u32,
            1,
            &[(hdr_pid, hdr_comp_len, 0)],
        );
        push_desc(
            &mut info_raw,
            "AcDb:Handles",
            hdl_bytes.len() as u64,
            hdl_bytes.len() as u32,
            2,
            &[(hdl_pid, hdl_comp_len, 0)],
        );
        push_desc(
            &mut info_raw,
            "AcDb:AcDbObjects",
            obj_bytes.len() as u64,
            64,
            3,
            &[(obj_pid_hi, obj_comp_hi, 64), (obj_pid_lo, obj_comp_lo, 0)],
        );
        push_desc(
            &mut info_raw,
            "AcDb:Preview",
            preview_bytes.len() as u64,
            31_744,
            4,
            &[(prev_pid, prev_comp_len, 0)],
        );

        // Section Info page id = 200 (> lastSectionId = 10 and > sectionArraySize = 4)
        let info_page_id = 200i32;
        let info_comp = encode_r2004_lz77_literals(&info_raw);
        let info_total = (20 + info_comp.len()) as u32;
        file.extend_from_slice(&SECTION_INFO_MAGIC.to_le_bytes());
        file.extend_from_slice(&(info_raw.len() as u32).to_le_bytes());
        file.extend_from_slice(&(info_comp.len() as u32).to_le_bytes());
        file.extend_from_slice(&2u32.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&info_comp);
        page_map_raw.extend_from_slice(&info_page_id.to_le_bytes());
        page_map_raw.extend_from_slice(&info_total.to_le_bytes());

        // Section Page Map at EOF
        let map_page_id = 201i32;
        let map_addr = file.len() as u64;
        let map_comp = encode_r2004_lz77_literals(&page_map_raw);
        file.extend_from_slice(&SYSTEM_PAGE_MAP_MAGIC.to_le_bytes());
        file.extend_from_slice(&(page_map_raw.len() as u32).to_le_bytes());
        file.extend_from_slice(&(map_comp.len() as u32).to_le_bytes());
        file.extend_from_slice(&2u32.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&map_comp);

        let mut plain_hdr = vec![0u8; 0x80];
        plain_hdr[0..11].copy_from_slice(b"AcFssFcAJMB");
        plain_hdr[0x28..0x2C].copy_from_slice(&10u32.to_le_bytes()); // lastSectionId < sectionMapId
        plain_hdr[0x50..0x54].copy_from_slice(&map_page_id.to_le_bytes());
        plain_hdr[0x54..0x5C].copy_from_slice(&(map_addr - 0x100).to_le_bytes());
        plain_hdr[0x5C..0x60].copy_from_slice(&info_page_id.to_le_bytes());
        plain_hdr[0x60..0x64].copy_from_slice(&4u32.to_le_bytes()); // sectionArraySize < page numbers!
        let masked = unmask_r2004_header(&plain_hdr);
        file[0x80..0x100].copy_from_slice(&masked);

        let unpacked = unpack_r2004(&file, DwgRelease::R2010, DEFAULT_MAX_DECOMP_BYTES, None)
            .expect("incremental R2004 container must unpack losslessly");
        assert_eq!(unpacked.header_section, hdr_bytes);
        assert_eq!(unpacked.handles_section, hdl_bytes);
        assert_eq!(unpacked.objects_section, obj_bytes);
    }

    #[test]
    fn reassemble_section_enforces_live_compressed_budget_and_uncompressed_page_bounds() {
        // 1. Compressed section where desc.size and max_decomp_size each fit in budget
        //    individually, but their simultaneous live allocation (`out + page_buf`) exceeds budget.
        let mut page_map = HashMap::new();
        let compressed_desc = SectionDescriptor {
            name: "AcDb:AcDbObjects".to_string(),
            size: 1024,
            max_decomp_size: 1024,
            compressed: 2,
            pages: vec![SectionPageRef {
                page_number: 1,
                _comp_size: 16,
                start_offset: 0,
            }],
        };
        let err = reassemble_section(&[], &compressed_desc, &page_map, 1500, None)
            .expect_err("live out + page_buf allocation exceeding budget must fail");
        assert!(matches!(err, SandboxError::MemoryLimitExceeded(_)));

        // 2. Uncompressed page whose stored payload size (`hdr[2]` / page-map size) is shorter
        //    than `expected_len` must fail instead of reading into subsequent file bytes.
        let mut file = vec![0u8; 0x200];
        let page_addr = 0x100usize;
        let sec_mask = PAGE_HEADER_XOR_BASE ^ (page_addr as u32);
        let hdr_words: [u32; 8] = [
            DATA_PAGE_MAGIC,
            1,
            16, // hdr[2]: only 16 bytes stored in page payload
            64,
            0,
            0,
            0,
            0,
        ];
        for (k, w) in hdr_words.iter().enumerate() {
            file[page_addr + k * 4..page_addr + (k + 1) * 4]
                .copy_from_slice(&(w ^ sec_mask).to_le_bytes());
        }
        file[page_addr + 32..page_addr + 32 + 64].fill(0xAB);
        page_map.insert(
            1,
            PageMapEntry {
                address: page_addr as u64,
                size: 32 + 64,
            },
        );
        let uncomp_desc = SectionDescriptor {
            name: "AcDb:Handles".to_string(),
            size: 64,
            max_decomp_size: 64,
            compressed: 1,
            pages: vec![SectionPageRef {
                page_number: 1,
                _comp_size: 16,
                start_offset: 0,
            }],
        };
        let err_hdr = reassemble_section(&file, &uncomp_desc, &page_map, 4096, None)
            .expect_err("uncompressed page shorter in hdr[2] must fail");
        assert!(matches!(err_hdr, SandboxError::MalformedInput(_)));

        // Also fail when hdr[2] claims 64 bytes but page-map slot size only holds 32 + 16 bytes.
        let hdr_words_wide: [u32; 8] = [DATA_PAGE_MAGIC, 1, 64, 64, 0, 0, 0, 0];
        for (k, w) in hdr_words_wide.iter().enumerate() {
            file[page_addr + k * 4..page_addr + (k + 1) * 4]
                .copy_from_slice(&(w ^ sec_mask).to_le_bytes());
        }
        page_map.insert(
            1,
            PageMapEntry {
                address: page_addr as u64,
                size: 32 + 16,
            },
        );
        let err_map = reassemble_section(&file, &uncomp_desc, &page_map, 4096, None)
            .expect_err("uncompressed page shorter in page-map slot must fail");
        assert!(matches!(err_map, SandboxError::MalformedInput(_)));
    }

    pub(crate) fn encode_r2004_lz77_zero_page(len: usize) -> Vec<u8> {
        assert!(len >= 4, "zero page requires >= 4 bytes");
        // 4 literal zero bytes (`0x01, 0, 0, 0, 0`), then medium back-references (dist = 1, max
        // match length per token = 2 + 31 + 255*k) to reach `len`, ending with `0x11`.
        let mut out = vec![0x01, 0x00, 0x00, 0x00, 0x00];
        let mut rem = len - 4;
        while rem > 0 {
            if rem <= 33 {
                if rem >= 3 {
                    // Medium match opcode 0x20 | (rem - 2), 2-byte offset (0, 0) => dist = 1, trail lit = 0
                    out.push(0x20 | ((rem - 2) as u8));
                    out.push(0x00);
                    out.push(0x00);
                    rem = 0;
                } else {
                    // Short literal run for 1..=2 trailing zeros via 1-byte dist=1 match isn't
                    // possible (< 3); instead, backtrack is handled below by keeping `rem >= 3`.
                    unreachable!();
                }
            } else {
                // Keep at least 3 bytes if splitting, or emit whole `rem` in one extended medium match!
                out.push(0x20); // extended match length: base = 2 + 0x1F = 33
                let mut extra = rem - 33;
                while extra > 0xFF {
                    out.push(0x00);
                    extra -= 0xFF;
                }
                out.push(extra as u8);
                out.push(0x00); // offset low (dist = 1, lit_len = 0)
                out.push(0x00); // offset high
                rem = 0;
            }
        }
        out.push(0x11);
        out
    }

    pub(crate) fn build_authenticated_r2004_container(
        sections: &[(&str, Vec<u8>)],
        append_mirror: bool,
    ) -> (Vec<u8>, usize, usize, usize) {
        let mut file = vec![0u8; 0x100];
        file[0..6].copy_from_slice(b"AC1024");
        file[0x12] = 0;
        file[0x13..0x15].copy_from_slice(&30u16.to_le_bytes());

        let mut page_map_raw = Vec::new();
        let mut info_raw = Vec::new();
        info_raw.extend_from_slice(&(sections.len() as u32).to_le_bytes());
        info_raw.extend_from_slice(&[0u8; 16]);

        let mut first_data_page_addr = 0usize;
        let mut next_page_id: i32 = 1;
        for (idx, (name, payload)) in sections.iter().enumerate() {
            let comp = encode_r2004_lz77_literals(payload);
            let addr = file.len();
            if idx == 0 {
                first_data_page_addr = addr;
            }
            let page_id = next_page_id;
            next_page_id += 1;

            let data_crc = dwg_adler32(0, &comp);
            let mut hdr_words: [u32; 8] = [
                DATA_PAGE_MAGIC,
                (idx + 1) as u32,
                comp.len() as u32,
                (32 + comp.len()) as u32,
                0,
                0,
                0, // headerChecksum zeroed for computation
                data_crc,
            ];
            let mut plain_hdr = [0u8; 32];
            for (k, w) in hdr_words.iter().enumerate() {
                plain_hdr[k * 4..(k + 1) * 4].copy_from_slice(&w.to_le_bytes());
            }
            hdr_words[6] = dwg_adler32(data_crc, &plain_hdr);

            let sec_mask = PAGE_HEADER_XOR_BASE ^ (addr as u32);
            for w in hdr_words {
                file.extend_from_slice(&(w ^ sec_mask).to_le_bytes());
            }
            file.extend_from_slice(&comp);
            let total_page_bytes = (32 + comp.len()) as u32;
            page_map_raw.extend_from_slice(&page_id.to_le_bytes());
            page_map_raw.extend_from_slice(&total_page_bytes.to_le_bytes());

            info_raw.extend_from_slice(&(payload.len() as u64).to_le_bytes());
            info_raw.extend_from_slice(&1u32.to_le_bytes());
            info_raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            info_raw.extend_from_slice(&0u32.to_le_bytes());
            info_raw.extend_from_slice(&2u32.to_le_bytes());
            info_raw.extend_from_slice(&((idx + 1) as u32).to_le_bytes());
            info_raw.extend_from_slice(&0u32.to_le_bytes());
            let mut name_buf = [0u8; 64];
            name_buf[..name.len()].copy_from_slice(name.as_bytes());
            info_raw.extend_from_slice(&name_buf);
            info_raw.extend_from_slice(&page_id.to_le_bytes());
            info_raw.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            info_raw.extend_from_slice(&0u64.to_le_bytes());
        }

        // Write Section Info with authentic dwg_adler32 checksum.
        let info_page_id = next_page_id;
        next_page_id += 1;
        let info_addr = file.len();
        let info_comp = encode_r2004_lz77_literals(&info_raw);
        let mut info_hdr = [0u8; 20];
        info_hdr[0..4].copy_from_slice(&SECTION_INFO_MAGIC.to_le_bytes());
        info_hdr[4..8].copy_from_slice(&(info_raw.len() as u32).to_le_bytes());
        info_hdr[8..12].copy_from_slice(&(info_comp.len() as u32).to_le_bytes());
        info_hdr[12..16].copy_from_slice(&2u32.to_le_bytes());
        let info_crc = dwg_adler32(dwg_adler32(0, &info_hdr), &info_comp);
        info_hdr[16..20].copy_from_slice(&info_crc.to_le_bytes());
        file.extend_from_slice(&info_hdr);
        file.extend_from_slice(&info_comp);
        let info_total = (20 + info_comp.len()) as u32;
        page_map_raw.extend_from_slice(&info_page_id.to_le_bytes());
        page_map_raw.extend_from_slice(&info_total.to_le_bytes());

        // Write Section Page Map with authentic dwg_adler32 checksum.
        let map_page_id = next_page_id;
        let map_addr = file.len();
        let map_comp = encode_r2004_lz77_literals(&page_map_raw);
        let mut map_hdr = [0u8; 20];
        map_hdr[0..4].copy_from_slice(&SYSTEM_PAGE_MAP_MAGIC.to_le_bytes());
        map_hdr[4..8].copy_from_slice(&(page_map_raw.len() as u32).to_le_bytes());
        map_hdr[8..12].copy_from_slice(&(map_comp.len() as u32).to_le_bytes());
        map_hdr[12..16].copy_from_slice(&2u32.to_le_bytes());
        let map_crc = dwg_adler32(dwg_adler32(0, &map_hdr), &map_comp);
        map_hdr[16..20].copy_from_slice(&map_crc.to_le_bytes());
        file.extend_from_slice(&map_hdr);
        file.extend_from_slice(&map_comp);

        let second_hdr_addr = if append_mirror {
            file.len() as u64
        } else {
            0u64
        };
        let mut plain_hdr = vec![0u8; 0x6C];
        plain_hdr[0..12].copy_from_slice(b"AcFssFcAJMB\0");
        plain_hdr[0x34..0x3C].copy_from_slice(&second_hdr_addr.to_le_bytes());
        plain_hdr[0x50..0x54].copy_from_slice(&map_page_id.to_le_bytes());
        plain_hdr[0x54..0x5C].copy_from_slice(&((map_addr as u64) - 0x100).to_le_bytes());
        plain_hdr[0x5C..0x60].copy_from_slice(&info_page_id.to_le_bytes());
        plain_hdr[0x60..0x64].copy_from_slice(&(map_page_id + 10).to_le_bytes());
        let hdr_crc = ieee_crc32(&plain_hdr);
        plain_hdr[0x68..0x6C].copy_from_slice(&hdr_crc.to_le_bytes());
        let masked_108 = unmask_r2004_header(&plain_hdr);
        file[0x80..0xEC].copy_from_slice(&masked_108);
        if append_mirror {
            file.extend_from_slice(&masked_108);
        }
        (file, first_data_page_addr, info_addr, map_addr)
    }

    #[test]
    fn r22_dwg_adler32_and_ieee_crc32_match_known_vectors() {
        assert_eq!(ieee_crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(dwg_adler32(0, b""), 0);
        // Verify multi-block (> 0x15B0) stride avoids u32 overflow and matches byte-by-byte mod.
        let big = vec![0xFFu8; 12_000];
        let mut s1 = 0u32;
        let mut s2 = 0u32;
        for &b in &big {
            s1 = (s1 + u32::from(b)) % 0xFFF1;
            s2 = (s2 + s1) % 0xFFF1;
        }
        assert_eq!(dwg_adler32(0, &big), (s2 << 16) | s1);

        // Zero-run LZ77 encoder roundtrip for 29,696-byte page.
        let comp = encode_r2004_lz77_zero_page(0x7400);
        assert!(comp.len() < 160, "zero-run page must be ultra-compact");
        let mut out = vec![0xAAu8; 0x7400];
        let written = decompress_r2004_lz77(&comp, &mut out, 0).expect("decompress zero page");
        assert_eq!(written, 0x7400);
        assert!(out.iter().all(|&b| b == 0));
    }

    #[test]
    fn r22_r2004_checksums_fail_closed_and_second_header_mirror_recovers() {
        let sections = [
            ("AcDb:Header", b"AUTH_HEADER_PAYLOAD_0001".to_vec()),
            ("AcDb:Handles", b"AUTH_HANDLES_PAYLOAD_002".to_vec()),
            ("AcDb:AcDbObjects", b"AUTH_OBJECTS_PAYLOAD_003".to_vec()),
        ];
        let (clean, data_addr, info_addr, map_addr) =
            build_authenticated_r2004_container(&sections, true);

        // 1. Clean authenticated container unpacks cleanly with `authenticated_checksums = true`.
        let (unpacked, authenticated) =
            unpack_r2004_verified(&clean, DwgRelease::R2010, DEFAULT_MAX_DECOMP_BYTES, None)
                .expect("authenticated container must unpack");
        assert!(authenticated);
        assert_eq!(unpacked.objects_section, sections[2].1);

        // 2. Corrupt primary 0x80..0xEC header magic -> recovers from secondHeaderAddr mirror!
        let mut bad_pri_magic = clean.clone();
        bad_pri_magic[0x80] ^= 0xFF;
        let (rec1, auth1) = unpack_r2004_verified(
            &bad_pri_magic,
            DwgRelease::R2010,
            DEFAULT_MAX_DECOMP_BYTES,
            None,
        )
        .expect("primary magic corruption must recover via secondHeaderAddr mirror");
        assert!(auth1);
        assert_eq!(rec1.objects_section, sections[2].1);

        // 3. Wipe ENTIRE primary 0x80..0xEC header (including secondHeaderAddr) -> recovers via EOF - 0x6C fallback!
        let mut wiped_pri = clean.clone();
        wiped_pri[0x80..0xEC].fill(0xAA);
        let (rec2, auth2) = unpack_r2004_verified(
            &wiped_pri,
            DwgRelease::R2010,
            DEFAULT_MAX_DECOMP_BYTES,
            None,
        )
        .expect("wiped primary header must recover via EOF-0x6C mirror fallback");
        assert!(auth2);
        assert_eq!(rec2.header_section, sections[0].1);

        // 4. Corrupt BOTH primary and mirror -> Fail-Closed MalformedInput.
        let mut both_bad = wiped_pri.clone();
        let last = both_bad.len() - 1;
        both_bad[last] ^= 0x01;
        assert!(matches!(
            unpack_r2004_verified(&both_bad, DwgRelease::R2010, DEFAULT_MAX_DECOMP_BYTES, None),
            Err(SandboxError::MalformedInput(_))
        ));

        // 5. Corrupt 1 bit of a literal byte inside data page payload (LZ77 written == expected_len!)
        //    -> Fail-Closed MalformedInput via dataChecksum!
        let mut bad_lit = clean.clone();
        bad_lit[data_addr + 32 + 4] ^= 0x01;
        assert!(matches!(
            unpack_r2004_verified(&bad_lit, DwgRelease::R2010, DEFAULT_MAX_DECOMP_BYTES, None),
            Err(SandboxError::MalformedInput(_))
        ));

        // 6. Corrupt 1 bit in data page headerChecksum (hdr[6]) -> Fail-Closed!
        let mut bad_dhdr = clean.clone();
        bad_dhdr[data_addr + 24] ^= 0x01;
        assert!(matches!(
            unpack_r2004_verified(&bad_dhdr, DwgRelease::R2010, DEFAULT_MAX_DECOMP_BYTES, None),
            Err(SandboxError::MalformedInput(_))
        ));

        // 7. Zero out hdr[6] & hdr[7] on one data page inside authenticated container -> Fail-Closed!
        let mut zeroed_page_crc = clean.clone();
        let mask = PAGE_HEADER_XOR_BASE ^ (data_addr as u32);
        zeroed_page_crc[data_addr + 24..data_addr + 28].copy_from_slice(&mask.to_le_bytes());
        zeroed_page_crc[data_addr + 28..data_addr + 32].copy_from_slice(&mask.to_le_bytes());
        assert!(matches!(
            unpack_r2004_verified(
                &zeroed_page_crc,
                DwgRelease::R2010,
                DEFAULT_MAX_DECOMP_BYTES,
                None
            ),
            Err(SandboxError::MalformedInput(_))
        ));

        // 8. Corrupt 1 bit in Section Info system page checksum -> Fail-Closed!
        let mut bad_info_crc = clean.clone();
        bad_info_crc[info_addr + 16] ^= 0x01;
        assert!(matches!(
            unpack_r2004_verified(
                &bad_info_crc,
                DwgRelease::R2010,
                DEFAULT_MAX_DECOMP_BYTES,
                None
            ),
            Err(SandboxError::MalformedInput(_))
        ));

        // 9. Corrupt 1 bit in Section Page Map system page checksum -> Fail-Closed!
        let mut bad_map_crc = clean.clone();
        bad_map_crc[map_addr + 16] ^= 0x01;
        assert!(matches!(
            unpack_r2004_verified(
                &bad_map_crc,
                DwgRelease::R2010,
                DEFAULT_MAX_DECOMP_BYTES,
                None
            ),
            Err(SandboxError::MalformedInput(_))
        ));
    }

    #[test]
    fn r22_reassemble_section_rejects_overlapping_pages_on_core_sections() {
        let mut file = vec![0u8; 0x100];
        let mut page_map = HashMap::new();
        for pid in 1..=2i32 {
            let addr = file.len();
            let comp = encode_r2004_lz77_literals(&[pid as u8; 32]);
            let sec_mask = PAGE_HEADER_XOR_BASE ^ (addr as u32);
            let hdr_words: [u32; 8] = [DATA_PAGE_MAGIC, 1, comp.len() as u32, 32, 0, 0, 0, 0];
            for w in hdr_words {
                file.extend_from_slice(&(w ^ sec_mask).to_le_bytes());
            }
            file.extend_from_slice(&comp);
            page_map.insert(
                pid,
                PageMapEntry {
                    address: addr as u64,
                    size: (32 + comp.len()) as u32,
                },
            );
        }
        // Page 1 covers [0..32), Page 2 covers [16..48) -> overlaps by 16 bytes!
        let overlap_desc = SectionDescriptor {
            name: "AcDb:AcDbObjects".to_string(),
            size: 64,
            max_decomp_size: 32,
            compressed: 2,
            pages: vec![
                SectionPageRef {
                    page_number: 1,
                    _comp_size: 32,
                    start_offset: 0,
                },
                SectionPageRef {
                    page_number: 2,
                    _comp_size: 32,
                    start_offset: 16,
                },
            ],
        };
        let mut state = ChecksumPolicyState::default();
        assert!(matches!(
            reassemble_section_checked(&file, &overlap_desc, &page_map, 4096, None, &mut state),
            Err(SandboxError::MalformedInput(_))
        ));
    }
}
