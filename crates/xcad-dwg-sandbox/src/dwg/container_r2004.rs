//! `AC1018` / `AC1024` / `AC1027` / `AC1032` (R2004–R2018+) encrypted paginated DWG container unpacker.

use super::bits::DwgRelease;
use super::{check_deadline, DwgContainer};
use crate::ir::SandboxError;
use std::collections::HashMap;
use std::time::Instant;

/// Default total decompressed section memory cap (`256 MiB`).
pub const DEFAULT_MAX_DECOMP_BYTES: usize = 256 * 1024 * 1024;

const SYSTEM_PAGE_MAP_MAGIC: u32 = 0x4163_0E3B;
const SECTION_INFO_MAGIC: u32 = 0x4163_003B;
const DATA_PAGE_MAGIC: u32 = 0x4163_043B;
const PAGE_HEADER_XOR_BASE: u32 = 0x4164_536B;
const MAX_SECTION_DESCRIPTORS: usize = 1024;
const MAX_PAGES_PER_SECTION: usize = 65_536;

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

        // Byte-by-byte copy preserves overlapping run-length repetition (`comp_offset < comp_bytes`).
        for i in dst_pos..end {
            if (i & 0xFFFF) == 0 {
                check_deadline(deadline, "R2004+ LZ77 back-reference copy")?;
            }
            dst[i] = dst[i - comp_offset];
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
    _size: u32,
}

#[derive(Debug)]
struct SectionDescriptor {
    name: String,
    size: usize,
    max_decomp_size: usize,
    compressed: u32,
    page_numbers: Vec<i32>,
}

/// Unpacks an `AC1018`–`AC1032` paginated DWG container into normalized logical sections.
pub fn unpack_r2004(
    bytes: &[u8],
    release: DwgRelease,
    max_decomp_bytes: usize,
    deadline: Option<Instant>,
) -> Result<DwgContainer, SandboxError> {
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

    let decrypted = unmask_r2004_header(&bytes[0x80..0x100]);
    if decrypted.len() < 0x6C || &decrypted[0..8] != b"AcFssFcA" {
        return Err(SandboxError::MalformedInput(
            "R2004+ file header decryption failed (missing AcFssFcA signature)".into(),
        ));
    }

    let section_map_id = read_i32_le(&decrypted, 0x50)?;
    let section_map_rel = read_u64_le(&decrypted, 0x54)?;
    let section_info_id = read_i32_le(&decrypted, 0x5C)?;
    let section_array_size = read_i32_le(&decrypted, 0x60)?;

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
    if map_decomp_size == 0 || map_decomp_size > max_decomp_bytes.min(64 * 1024 * 1024) {
        return Err(SandboxError::MemoryLimitExceeded(format!(
            "R2004+ Section Page Map decompressed size {map_decomp_size} exceeds budget"
        )));
    }

    let mut page_map_raw = vec![0u8; map_decomp_size];
    if map_comp_type == 2 {
        decompress_r2004_lz77_with_deadline(
            &bytes[map_data_start..map_data_end],
            &mut page_map_raw,
            0,
            deadline,
        )?;
    } else {
        let copy_len = map_decomp_size.min(map_comp_size);
        page_map_raw[..copy_len].copy_from_slice(&bytes[map_data_start..map_data_start + copy_len]);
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
                    _size: size,
                },
            );
        }
        if number <= section_array_size {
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
        decompress_r2004_lz77_with_deadline(
            &bytes[info_data_start..info_data_end],
            &mut info_raw,
            0,
            deadline,
        )?;
    } else {
        let copy_len = info_decomp_size.min(info_comp_size);
        info_raw[..copy_len].copy_from_slice(&bytes[info_data_start..info_data_start + copy_len]);
    }

    let num_desc = (read_u32_le(&info_raw, 0)? as usize).min(MAX_SECTION_DESCRIPTORS);
    let mut cursor = 20usize;
    let mut descriptors = Vec::with_capacity(num_desc);

    for _ in 0..num_desc {
        if cursor + 96 > info_raw.len() {
            break;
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

        let mut page_numbers = Vec::with_capacity(num_pages);
        let mut idx = 0usize;
        while idx < num_pages {
            if cursor + 16 > info_raw.len() {
                break;
            }
            let pnum = read_i32_le(&info_raw, cursor)?;
            let _psize = read_u32_le(&info_raw, cursor + 4)?;
            let _paddr = read_u64_le(&info_raw, cursor + 8)?;
            cursor += 16;
            if pnum < 0 {
                // Gap entry: extend loop bound by 1 (up to safety cap) and skip page.
                if num_pages < MAX_PAGES_PER_SECTION {
                    num_pages += 1;
                }
            } else {
                page_numbers.push(pnum);
            }
            idx += 1;
        }

        descriptors.push(SectionDescriptor {
            name,
            size: sec_size,
            max_decomp_size: max_page_decomp,
            compressed,
            page_numbers,
        });
    }
    drop(info_raw);

    let mut total_budget_used = scratch_overhead;
    let mut header_section = Vec::new();
    let mut classes_section = Vec::new();
    let mut handles_section = Vec::new();
    let mut objects_section = Vec::new();
    let mut template_section = Vec::new();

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

        let section_bytes = reassemble_section(
            bytes,
            desc,
            &page_map,
            max_decomp_bytes.saturating_sub(total_budget_used),
            deadline,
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

    Ok(DwgContainer {
        release,
        maint_version,
        codepage,
        header_section,
        classes_section,
        handles_section,
        objects_section,
        template_section,
    })
}

fn reassemble_section(
    file_bytes: &[u8],
    desc: &SectionDescriptor,
    page_map: &HashMap<i32, PageMapEntry>,
    remaining_budget: usize,
    deadline: Option<Instant>,
) -> Result<Vec<u8>, SandboxError> {
    if desc.page_numbers.is_empty() || desc.size == 0 {
        return Ok(Vec::new());
    }

    let pages_alloc = desc
        .page_numbers
        .len()
        .checked_mul(desc.max_decomp_size)
        .ok_or_else(|| SandboxError::MalformedInput("section allocation overflow".into()))?;
    let alloc_size = if desc.size > pages_alloc {
        desc.size.saturating_add(desc.max_decomp_size)
    } else {
        pages_alloc
    };
    if alloc_size == 0 || alloc_size > remaining_budget {
        return Err(SandboxError::MemoryLimitExceeded(format!(
            "section {} requires {} bytes (exceeds remaining budget {})",
            desc.name, alloc_size, remaining_budget
        )));
    }

    let mut out = vec![0u8; alloc_size];

    for &pnum in &desc.page_numbers {
        check_deadline(deadline, "R2004+ data page")?;
        if pnum == 0 {
            continue;
        }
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
        let data_size = hdr[2] as usize; // compressed size
        let page_size = hdr[3] as usize; // decompressed size
        let start_offset = hdr[4] as usize; // offset inside output section

        if page_type != DATA_PAGE_MAGIC {
            return Err(SandboxError::MalformedInput(format!(
                "section {} page {pnum} has invalid magic 0x{page_type:08x}",
                desc.name
            )));
        }

        let payload_start = addr + 32;
        if desc.compressed == 2 {
            let payload_end = payload_start.checked_add(data_size).ok_or_else(|| {
                SandboxError::MalformedInput("compressed page size overflow".into())
            })?;
            if payload_end > file_bytes.len() {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} page {pnum} compressed payload (0x{payload_start:x}..0x{payload_end:x}) exceeds EOF",
                    desc.name
                )));
            }
            // In R2004+ data page headers, `hdr[3]` is the padded compressed slot size on disk,
            // while each page's decompressed destination window is bounded by `desc.max_decomp_size`.
            let dst_end = start_offset
                .checked_add(desc.max_decomp_size)
                .ok_or_else(|| {
                    SandboxError::MalformedInput("page destination end overflow".into())
                })?;
            if start_offset > out.len() || dst_end > out.len() {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} page {pnum} destination range 0x{start_offset:x}..0x{dst_end:x} out of bounds",
                    desc.name
                )));
            }
            let written = decompress_r2004_lz77_with_deadline(
                &file_bytes[payload_start..payload_end],
                &mut out[..dst_end],
                start_offset,
                deadline,
            )?;
            let expected_min = desc
                .size
                .saturating_sub(start_offset)
                .min(desc.max_decomp_size);
            if written < expected_min {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} page {pnum} decompressed {written} bytes (< required {expected_min})",
                    desc.name
                )));
            }
        } else {
            let copy_len = if start_offset > desc.size {
                page_size
            } else {
                (desc.size - start_offset).min(page_size)
            };
            let payload_end = payload_start
                .checked_add(copy_len)
                .ok_or_else(|| SandboxError::MalformedInput("page copy overflow".into()))?;
            if payload_end > file_bytes.len() || start_offset.saturating_add(copy_len) > out.len() {
                return Err(SandboxError::MalformedInput(format!(
                    "section {} uncompressed page {pnum} out of bounds",
                    desc.name
                )));
            }
            out[start_offset..start_offset + copy_len]
                .copy_from_slice(&file_bytes[payload_start..payload_end]);
        }
    }

    if desc.size < out.len() {
        out.truncate(desc.size);
        out.shrink_to_fit();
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
}
