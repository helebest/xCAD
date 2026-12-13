//! Decoders for `AcDb:Header`, `AcDb:Classes`, `AcDb:Handles`, and `AcDb:Template`.

use super::bits::{locate_r2007_string_stream_u64, DwgBitReader, DwgRelease};
use super::{check_deadline, DwgContainer};
use crate::dxf::encoding_from_dwg_codepage_num;
use crate::ir::{CadHeader, SandboxError};
use encoding_rs::Encoding;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

const SENTINEL_VARIABLE_BEGIN: [u8; 16] = [
    0xCF, 0x7B, 0x1F, 0x23, 0xFD, 0xDE, 0x38, 0xA9, 0x5F, 0x7C, 0x68, 0xB8, 0x4E, 0x6D, 0x33, 0x5F,
];

const SENTINEL_CLASS_BEGIN: [u8; 16] = [
    0x8D, 0xA1, 0xC4, 0xB8, 0xC4, 0xA9, 0xF8, 0xC5, 0xC0, 0xDC, 0xF4, 0x5F, 0xE7, 0xCF, 0xB6, 0x8A,
];

const MAX_CLASSES: usize = 65_535;
const MAX_HANDLES: usize = 4_000_000;
const MAX_HANDLES_STREAM_BYTES: usize = 64 * 1024 * 1024;
const ODA_CRC16_SEED: u16 = 0xC0C1;
const ODA_CRC16_POLY: u16 = 0xA001;

const ODA_CRC16_TABLE: [u16; 256] = {
    let mut table = [0u16; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u16;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ ODA_CRC16_POLY;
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

/// Computes the standard DWG CRC-16 (reflected polynomial `0xA001`) with the given initial seed
/// (typically `0xC0C1` for `AcDb:Handles` blocks and object records).
#[must_use]
pub fn oda_crc16(data: &[u8], seed: u16) -> u16 {
    let mut crc = seed;
    for &b in data {
        crc = (crc >> 8) ^ ODA_CRC16_TABLE[((crc as u8) ^ b) as usize];
    }
    crc
}

/// Decoded dynamic class definition from `AcDb:Classes` (`class_num >= 500`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DwgClassDef {
    pub class_num: u16,
    pub proxy_flags: u16,
    pub app_name: String,
    pub cpp_name: String,
    pub dxf_name: String,
    pub was_zombie: bool,
    /// `0x1F2` (498) = entity, `0x1F3` (499) = non-graphical object.
    pub item_class_id: u16,
}

/// Decoded header variables plus key symbol table control object handles.
#[derive(Clone, Debug)]
pub struct ParsedHeader {
    pub header: CadHeader,
    pub legacy_encoding: &'static Encoding,
    pub block_control_handle: u64,
    pub layer_control_handle: u64,
    pub style_control_handle: u64,
    pub ltype_control_handle: u64,
    pub appid_control_handle: u64,
    pub block_record_mspace: u64,
    pub block_record_pspace: u64,
}

/// Ordered handle-to-byte-offset map parsed from `AcDb:Handles`.
#[derive(Clone, Debug)]
pub struct HandleIndex {
    pub map: HashMap<u64, usize>,
    pub ordered: Vec<(u64, usize)>,
    /// Count of handle entries dropped because their computed offset fell outside `objects_section`.
    pub invalid_offset_count: usize,
}

fn find_sentinel(haystack: &[u8], needle: &[u8; 16]) -> Option<usize> {
    haystack.windows(16).position(|w| w == needle)
}

fn codepage_name(cp_num: u16) -> String {
    match cp_num {
        0 => "UTF-8".to_string(),
        22 | 38 => "ANSI_932".to_string(),
        24 | 41 => "ANSI_950".to_string(),
        25 | 26 | 40 | 42 => "ANSI_949".to_string(),
        28 => "ANSI_1250".to_string(),
        29 => "ANSI_1251".to_string(),
        30 => "ANSI_1252".to_string(),
        31 | 39 => "ANSI_936".to_string(),
        32 => "ANSI_1253".to_string(),
        33 => "ANSI_1254".to_string(),
        34 => "ANSI_1255".to_string(),
        35 => "ANSI_1256".to_string(),
        36 => "ANSI_1257".to_string(),
        37 => "ANSI_874".to_string(),
        44 => "ANSI_1258".to_string(),
        other => format!("CP_{other}"),
    }
}

/// Decodes `AcDb:Classes` into a vector of dynamic class descriptors (`class_num >= 500`).
pub fn decode_classes(
    container: &DwgContainer,
    legacy_enc: &'static Encoding,
) -> Result<Vec<DwgClassDef>, SandboxError> {
    let sec = &container.classes_section;
    if sec.len() < 20 {
        return Ok(Vec::new());
    }

    let (sentinel_start, body_start) = match find_sentinel(sec, &SENTINEL_CLASS_BEGIN) {
        Some(pos) => (pos, pos + 16),
        None => {
            if container.release.is_r2004_plus() {
                return Ok(Vec::new());
            }
            (0, 0)
        }
    };

    let mut r = DwgBitReader::new(sec);
    r.set_bit_pos(body_start * 8)?;
    let size = r.read_rl()? as usize;

    if !container.release.is_r2004_plus() {
        // R2000 (AC1015): linear stream of class records until `end_byte - 1`.
        let end_byte = (body_start + 4).saturating_add(size).min(sec.len());
        let end_bit = end_byte.saturating_sub(1).saturating_mul(8);
        let mut classes = Vec::new();
        while r.bit_pos() < end_bit && classes.len() < MAX_CLASSES {
            let class_num = r.read_bs()?;
            let proxy_flags = r.read_bs()?;
            if r.bit_pos() >= end_byte * 8 {
                break;
            }
            let app_name = r.read_tv(legacy_enc)?;
            if r.bit_pos() >= end_byte * 8 {
                break;
            }
            let cpp_name = r.read_tv(legacy_enc)?;
            let dxf_name = r.read_tv(legacy_enc)?;
            let was_zombie = r.read_b()?;
            let item_class_id = r.read_bs()?;
            classes.push(DwgClassDef {
                class_num,
                proxy_flags,
                app_name,
                cpp_name,
                dxf_name,
                was_zombie,
                item_class_id,
            });
        }
        return Ok(classes);
    }

    // R2004–R2018+: optional `hsize` (R2010 maint > 3 or R2018+), optional `bitsize` (R2007+).
    let has_hsize = (container.release >= DwgRelease::R2010 && container.maint_version > 3)
        || container.release >= DwgRelease::R2018;
    if has_hsize {
        let _hsize = r.read_rl()?;
    }

    let mut str_reader: Option<DwgBitReader<'_>> = None;
    if container.release.is_r2007_plus() {
        let bitsize = u64::from(r.read_rl()?);
        let header_bits = (sentinel_start as u64) * 8 + if has_hsize { 192 } else { 160 };
        let end_bit = header_bits.saturating_add(bitsize);
        if end_bit <= (sec.len() as u64).saturating_mul(8) {
            let (has_str, s_start, s_end) = locate_r2007_string_stream_u64(sec, end_bit, false);
            if has_str {
                str_reader = Some(DwgBitReader::with_bit_range_u64(sec, s_start, s_end));
            }
        }
    }

    let max_num = r.read_bs()?;
    let _c0 = r.read_rc()?;
    let _c1 = r.read_rc()?;
    let _b = r.read_b()?;
    if max_num < 500 {
        return Ok(Vec::new());
    }
    let count = usize::from(max_num - 499).min(MAX_CLASSES);
    let mut classes = Vec::with_capacity(count.min(4096));

    for _ in 0..count {
        if r.remaining_bits() < 8 {
            break;
        }
        let class_num = r.read_bs()?;
        let proxy_flags = r.read_bs()?;
        let app_name = r.read_text(container.release, str_reader.as_mut(), legacy_enc)?;
        let cpp_name = r.read_text(container.release, str_reader.as_mut(), legacy_enc)?;
        let dxf_name = r.read_text(container.release, str_reader.as_mut(), legacy_enc)?;
        let was_zombie = r.read_b()?;
        let item_class_id = r.read_bs()?;
        let _num_instances = r.read_bl()?;
        let _dwg_ver = r.read_bl()?;
        let _maint_ver = r.read_bl()?;
        let _unk1 = r.read_bl()?;
        let _unk2 = r.read_bl()?;
        classes.push(DwgClassDef {
            class_num,
            proxy_flags,
            app_name,
            cpp_name,
            dxf_name,
            was_zombie,
            item_class_id,
        });
    }

    Ok(classes)
}

/// Decodes `AcDb:Handles` (chunked big-endian length-prefixed modular delta tables) into
/// a fast `handle -> objects_section_offset` lookup index, enforcing strict `bsz` framing,
/// `0x00` microblock tail padding, CRC-16 validation, `bsz == 2` termination, latest-microblock
/// handle overwrite, `max_objects`, and `deadline`.
pub fn decode_handles(
    container: &DwgContainer,
    max_objects: usize,
    deadline: Option<Instant>,
) -> Result<HandleIndex, SandboxError> {
    let sec = &container.handles_section;
    let obj_len = container.objects_section.len();
    if sec.len() > MAX_HANDLES_STREAM_BYTES {
        return Err(SandboxError::MalformedInput(format!(
            "AcDb:Handles stream size {} exceeds 64 MiB safety limit",
            sec.len()
        )));
    }
    if sec.is_empty() {
        if obj_len == 0 {
            return Ok(HandleIndex {
                map: HashMap::new(),
                ordered: Vec::new(),
                invalid_offset_count: 0,
            });
        }
        return Err(SandboxError::MalformedInput(
            "empty AcDb:Handles section for non-empty object stream".into(),
        ));
    }

    let mut map: HashMap<u64, usize> = HashMap::new();
    let mut order_pos: HashMap<u64, usize> = HashMap::new();
    let mut ordered_slots: Vec<Option<(u64, usize)>> = Vec::new();
    let mut invalid_handles: HashSet<u64> = HashSet::new();
    let mut zero_handle_invalid = 0usize;
    let mut pos = 0usize;
    let limit = max_objects.min(MAX_HANDLES);
    let mut saw_terminator = false;
    let mut saw_nonzero_crc = false;
    let mut saw_zero_crc = false;

    while pos + 2 <= sec.len() {
        check_deadline(deadline, "AcDb:Handles decode")?;
        let chunk_size = u16::from_be_bytes([sec[pos], sec[pos + 1]]) as usize;
        if !(2..=2040).contains(&chunk_size) {
            return Err(SandboxError::MalformedInput(format!(
                "invalid DWG handles page size {chunk_size} (expected 2..=2040)"
            )));
        }
        let chunk_end = pos.checked_add(chunk_size).ok_or_else(|| {
            SandboxError::MalformedInput("AcDb:Handles chunk offset overflow".into())
        })?;
        let next_pos = chunk_end.checked_add(2).ok_or_else(|| {
            SandboxError::MalformedInput("AcDb:Handles CRC offset overflow".into())
        })?;
        if next_pos > sec.len() {
            return Err(SandboxError::MalformedInput(format!(
                "AcDb:Handles chunk at 0x{pos:x} (bsz={chunk_size}) extends past section EOF"
            )));
        }

        // Deliberately allow all-zero CRC fields for writers that omit per-block CRCs; mixed
        // zero/non-zero streams are rejected, and bsz framing + tail padding remain strictly checked.
        let stored_crc = u16::from_be_bytes([sec[chunk_end], sec[chunk_end + 1]]);
        let expected_crc = oda_crc16(&sec[pos..chunk_end], ODA_CRC16_SEED);
        if stored_crc != 0 {
            saw_nonzero_crc = true;
            if stored_crc != expected_crc || saw_zero_crc {
                return Err(SandboxError::MalformedInput(format!(
                    "AcDb:Handles chunk CRC-16 mismatch at 0x{pos:x} (stored=0x{stored_crc:04x}, expected=0x{expected_crc:04x})"
                )));
            }
        } else if expected_crc != 0 {
            saw_zero_crc = true;
            if saw_nonzero_crc {
                return Err(SandboxError::MalformedInput(format!(
                    "AcDb:Handles chunk CRC-16 missing/zeroed at 0x{pos:x} (expected=0x{expected_crc:04x})"
                )));
            }
        }

        if chunk_size == 2 {
            saw_terminator = true;
            break;
        }

        let mut r = DwgBitReader::with_bit_range(sec, (pos + 2) * 8, chunk_end * 8);
        let mut last_handle: u64 = 0;
        let mut last_offset: i64 = 0;

        while r.remaining_bits() >= 8 {
            let start_bit = r.bit_pos();
            let handle_delta = r.read_umc()?;
            let consumed_bytes = (r.bit_pos() - start_bit) >> 3;
            if handle_delta == 0 {
                let tail_start = r.bit_pos() >> 3;
                if consumed_bytes == 1 && sec[tail_start..chunk_end].iter().all(|&b| b == 0) {
                    // Valid single-byte `0x00` microblock tail padding.
                    break;
                }
                return Err(SandboxError::MalformedInput(format!(
                    "invalid zero handle delta or non-zero tail padding in AcDb:Handles at 0x{pos:x}"
                )));
            }
            if r.remaining_bits() < 8 {
                return Err(SandboxError::MalformedInput(format!(
                    "truncated (UMC, MC) pair in AcDb:Handles at 0x{pos:x}"
                )));
            }
            let offset_delta = r.read_mc_i64()?;
            last_handle = last_handle.checked_add(handle_delta).ok_or_else(|| {
                SandboxError::MalformedInput("AcDb:Handles handle overflow".into())
            })?;
            last_offset = last_offset.checked_add(offset_delta).ok_or_else(|| {
                SandboxError::MalformedInput("AcDb:Handles offset overflow".into())
            })?;
            if last_handle != 0 && last_offset >= 0 && (last_offset as usize) < obj_len {
                invalid_handles.remove(&last_handle);
                let off = last_offset as usize;
                if let Some(&existing_idx) = order_pos.get(&last_handle) {
                    map.insert(last_handle, off);
                    ordered_slots[existing_idx] = Some((last_handle, off));
                } else {
                    if map.len().saturating_add(invalid_handles.len()) >= limit {
                        return Err(SandboxError::MemoryLimitExceeded(format!(
                            "DWG handle count exceeds configured max_objects limit {max_objects}"
                        )));
                    }
                    let idx = ordered_slots.len();
                    ordered_slots.push(Some((last_handle, off)));
                    map.insert(last_handle, off);
                    order_pos.insert(last_handle, idx);
                    if (map.len() & 0xFFF) == 0 {
                        check_deadline(deadline, "AcDb:Handles decode")?;
                    }
                }
            } else if last_handle != 0 {
                // Keep `ordered_slots` and `order_pos` strictly consistent with `map` when a later
                // microblock overwrites a previously valid handle with an out-of-range offset.
                // Never recycle tombstoned slots ahead of surviving handles (which would scramble
                // legacy POLYLINE/INSERT traversal order); instead compact tombstones in place
                // when they outnumber live entries.
                map.remove(&last_handle);
                if let Some(old_idx) = order_pos.remove(&last_handle) {
                    ordered_slots[old_idx] = None;
                    if ordered_slots.len() > order_pos.len().saturating_mul(2).saturating_add(64) {
                        let mut write_idx = 0usize;
                        for read_idx in 0..ordered_slots.len() {
                            if let Some((h, off)) = ordered_slots[read_idx] {
                                if write_idx != read_idx {
                                    ordered_slots[write_idx] = Some((h, off));
                                    ordered_slots[read_idx] = None;
                                }
                                order_pos.insert(h, write_idx);
                                write_idx += 1;
                            }
                        }
                        ordered_slots.truncate(write_idx);
                    }
                }
                if !invalid_handles.contains(&last_handle) {
                    if map.len().saturating_add(invalid_handles.len()) >= limit {
                        return Err(SandboxError::MemoryLimitExceeded(format!(
                            "DWG handle count exceeds configured max_objects limit {max_objects}"
                        )));
                    }
                    invalid_handles.insert(last_handle);
                    if (invalid_handles.len() & 0xFFF) == 0 {
                        check_deadline(deadline, "AcDb:Handles decode")?;
                    }
                }
            } else {
                zero_handle_invalid = zero_handle_invalid.saturating_add(1);
            }
        }

        // Unconditionally jump to the exact framed next block (`blockStart + bsz + 2`).
        pos = next_pos;
    }

    if !saw_terminator {
        return Err(SandboxError::MalformedInput(
            "AcDb:Handles stream missing terminating bsz == 2 block".into(),
        ));
    }

    let ordered: Vec<(u64, usize)> = ordered_slots.into_iter().flatten().collect();
    Ok(HandleIndex {
        map,
        ordered,
        invalid_offset_count: invalid_handles.len().saturating_add(zero_handle_invalid),
    })
}

fn decode_template_measurement(container: &DwgContainer) -> u8 {
    let sec = &container.template_section;
    if sec.len() < 4 {
        return 0;
    }
    let desc_len = u16::from_le_bytes([sec[0], sec[1]]) as usize;
    let desc_bytes = if container.release.is_r2007_plus() {
        desc_len.saturating_mul(2)
    } else {
        desc_len
    };
    let meas_off = 2usize.saturating_add(desc_bytes);
    if meas_off + 2 <= sec.len() {
        let val = u16::from_le_bytes([sec[meas_off], sec[meas_off + 1]]);
        if val == 0 {
            0
        } else {
            1
        }
    } else {
        0
    }
}

fn read_header_handle(
    dat: &mut DwgBitReader<'_>,
    hdl: &mut Option<DwgBitReader<'_>>,
) -> Result<u64, SandboxError> {
    let h = match hdl.as_mut() {
        Some(hr) => hr.read_h()?,
        None => dat.read_h()?,
    };
    Ok(h.resolve(0))
}

/// Decodes `AcDb:Header` variables and key symbol table control handles across R2000–R2018+.
pub fn decode_header(container: &DwgContainer) -> Result<ParsedHeader, SandboxError> {
    let release = container.release;
    let legacy_enc = encoding_from_dwg_codepage_num(container.codepage);
    let header = CadHeader {
        version: release.version_str().to_string(),
        codepage: codepage_name(container.codepage),
        measurement: decode_template_measurement(container),
        ..CadHeader::default()
    };

    let mut out = ParsedHeader {
        header,
        legacy_encoding: legacy_enc,
        block_control_handle: 0,
        layer_control_handle: 0,
        style_control_handle: 0,
        ltype_control_handle: 0,
        appid_control_handle: 0,
        block_record_mspace: 0,
        block_record_pspace: 0,
    };

    let sec = &container.header_section;
    let Some(sentinel_start) = find_sentinel(sec, &SENTINEL_VARIABLE_BEGIN) else {
        return Ok(out);
    };

    let mut dat = DwgBitReader::new(sec);
    dat.set_bit_pos((sentinel_start + 16) * 8)?;
    let _size = dat.read_rl()?;

    let mut hdl: Option<DwgBitReader<'_>> = None;
    let mut str_reader: Option<DwgBitReader<'_>> = None;

    if release.is_r2007_plus() {
        let has_hi = container.maint_version > 3 || release >= DwgRelease::R2018;
        if has_hi {
            let _bitsize_hi = dat.read_rl()?;
        }
        let bitsize = u64::from(dat.read_rl()?);
        let base_bit = (sentinel_start as u64) * 8 + if has_hi { 192 } else { 160 };
        let hdl_start_bit = base_bit.saturating_add(bitsize);
        let max_bits = (sec.len() as u64).saturating_mul(8);
        if hdl_start_bit <= max_bits {
            hdl = Some(DwgBitReader::with_bit_range_u64(
                sec,
                hdl_start_bit,
                max_bits,
            ));
            let (has_str, s_start, s_end) =
                locate_r2007_string_stream_u64(sec, hdl_start_bit, false);
            if has_str {
                str_reader = Some(DwgBitReader::with_bit_range_u64(sec, s_start, s_end));
            }
        }
    }

    // Validate mandatory early AcDb:Header prefix fields when a non-empty variables body exists;
    // tolerate partial reads only in trailing version-optional fields.
    if dat.remaining_bits() > 0 {
        parse_header_mandatory_prefix(
            release,
            legacy_enc,
            &mut dat,
            &mut hdl,
            &mut str_reader,
            &mut out,
        )?;
        let _ = parse_header_optional_tail(
            release,
            legacy_enc,
            &mut dat,
            &mut hdl,
            &mut str_reader,
            &mut out,
        );
    }
    Ok(out)
}

fn parse_header_mandatory_prefix<'a>(
    release: DwgRelease,
    legacy_enc: &'static Encoding,
    dat: &mut DwgBitReader<'a>,
    hdl: &mut Option<DwgBitReader<'a>>,
    str_reader: &mut Option<DwgBitReader<'a>>,
    out: &mut ParsedHeader,
) -> Result<(), SandboxError> {
    if release.is_r2013_plus() {
        let _required_versions = dat.read_bll()?;
    }

    // 4 unit ratios
    for _ in 0..4 {
        let _ = dat.read_bd()?;
    }
    if !release.is_r2007_plus() {
        for _ in 0..4 {
            let _ = dat.read_tv(legacy_enc)?;
        }
    }

    let _unk8 = dat.read_bl()?;
    let _unk9 = dat.read_bl()?;

    if release == DwgRelease::R2000 {
        let _vx_table_record = read_header_handle(dat, hdl)?;
    }

    let _dimaso = dat.read_b()?;
    let _dimsho = dat.read_b()?;
    let _plinegen = dat.read_b()?;
    let _orthomode = dat.read_b()?;
    let _regenmode = dat.read_b()?;
    let _fillmode = dat.read_b()?;
    let _qtextmode = dat.read_b()?;
    out.header.psltscale = dat.read_b()?;
    let _limcheck = dat.read_b()?;

    if release.is_r2004_plus() {
        let _unk11 = dat.read_b()?;
    }

    let _usrtimer = dat.read_b()?;
    let _skpoly = dat.read_b()?;
    let _angdir = dat.read_b()?;
    let _splframe = dat.read_b()?;
    out.header.mirrtext = u8::from(dat.read_b()?);
    let _worldview = dat.read_b()?;
    out.header.tilemode = u8::from(dat.read_b()?);
    let _plimcheck = dat.read_b()?;
    let _visretain = dat.read_b()?;
    let _dispsilh = dat.read_b()?;
    let _pellipse = dat.read_b()?;

    let _proxygraphics = dat.read_bs()?;
    let _treedepth = dat.read_bs()?;
    let _lunits = dat.read_bs()?;
    let _luprec = dat.read_bs()?;
    let _aunits = dat.read_bs()?;
    let _auprec = dat.read_bs()?;
    out.header.attmode = (dat.read_bs()? as u8).min(2);
    let _pdmode = dat.read_bs()?;

    if release.is_r2004_plus() {
        let _ = dat.read_bl()?;
        let _ = dat.read_bl()?;
        let _ = dat.read_bl()?;
    }

    // USERI1..5 + 14 BS fields = 19 BS values
    for _ in 0..19 {
        let _ = dat.read_bs()?;
    }

    let ltscale = dat.read_bd()?;
    out.header.ltscale = if ltscale > 0.0 { ltscale } else { 1.0 };

    // TEXTSIZE .. CELTSCALE = 20 BD values
    for _ in 0..20 {
        let _ = dat.read_bd()?;
    }

    if !release.is_r2007_plus() {
        let _menu = dat.read_tv(legacy_enc)?;
    }

    // TDUCREATE, TDUUPDATE (each 2x BL)
    for _ in 0..4 {
        let _ = dat.read_bl()?;
    }
    if release.is_r2004_plus() {
        for _ in 0..3 {
            let _ = dat.read_bl()?;
        }
    }
    // TDINDWG, TDUSRTIMER (each 2x BL)
    for _ in 0..4 {
        let _ = dat.read_bl()?;
    }

    let _cecolor = dat.read_cmc(release, str_reader.as_mut(), legacy_enc)?;
    // HANDSEED is stored inline in the header data stream rather than the separate handle stream.
    let _handseed = dat.read_h()?;

    let _clayer = read_header_handle(dat, hdl)?;
    let _textstyle = read_header_handle(dat, hdl)?;
    let _celtype = read_header_handle(dat, hdl)?;
    if release.is_r2007_plus() {
        let _cmaterial = read_header_handle(dat, hdl)?;
    }
    let _dimstyle = read_header_handle(dat, hdl)?;
    let _cmlstyle = read_header_handle(dat, hdl)?;

    Ok(())
}

fn parse_header_optional_tail<'a>(
    release: DwgRelease,
    legacy_enc: &'static Encoding,
    dat: &mut DwgBitReader<'a>,
    hdl: &mut Option<DwgBitReader<'a>>,
    str_reader: &mut Option<DwgBitReader<'a>>,
    out: &mut ParsedHeader,
) -> Result<(), SandboxError> {
    let _psvpscale = dat.read_bd()?;

    // Paper-space extents & UCS
    let _pinsbase = dat.read_3bd()?;
    let pextmin = dat.read_3bd()?;
    let pextmax = dat.read_3bd()?;
    if pextmin[0].is_finite()
        && pextmin[1].is_finite()
        && pextmax[0].is_finite()
        && pextmax[1].is_finite()
        && pextmax[0] > pextmin[0] + 1.0e-6
        && pextmax[1] > pextmin[1] + 1.0e-6
        && pextmax[2] >= pextmin[2]
        && pextmin[0].abs() < 1.0e19
        && pextmax[0].abs() < 1.0e19
        && pextmin[1].abs() < 1.0e19
        && pextmax[1].abs() < 1.0e19
    {
        out.header.pextmin = Some(pextmin);
        out.header.pextmax = Some(pextmax);
    }
    let _plimmin = dat.read_2rd()?;
    let _plimmax = dat.read_2rd()?;
    let _pelevation = dat.read_bd()?;
    let _pucsorg = dat.read_3bd()?;
    let _pucsxdir = dat.read_3bd()?;
    let _pucsydir = dat.read_3bd()?;
    let _pucsname = read_header_handle(dat, hdl)?;
    let _pucsorthoref = read_header_handle(dat, hdl)?;
    let _pucsorthoview = dat.read_bs()?;
    let _pucsbase = read_header_handle(dat, hdl)?;
    for _ in 0..6 {
        let _ = dat.read_3bd()?;
    }

    // Model-space extents & UCS
    let _insbase = dat.read_3bd()?;
    out.header.extmin = dat.read_3bd()?;
    out.header.extmax = dat.read_3bd()?;
    let _limmin = dat.read_2rd()?;
    let _limmax = dat.read_2rd()?;
    let _elevation = dat.read_bd()?;
    let _ucsorg = dat.read_3bd()?;
    let _ucsxdir = dat.read_3bd()?;
    let _ucsydir = dat.read_3bd()?;
    let _ucsname = read_header_handle(dat, hdl)?;
    let _ucsorthoref = read_header_handle(dat, hdl)?;
    let _ucsorthoview = dat.read_bs()?;
    let _ucsbase = read_header_handle(dat, hdl)?;
    for _ in 0..6 {
        let _ = dat.read_3bd()?;
    }

    if !release.is_r2007_plus() {
        let _dimpost = dat.read_tv(legacy_enc)?;
        let _dimapost = dat.read_tv(legacy_enc)?;
    }

    // DIMSCALE .. DIMTM (9 BD)
    for _ in 0..9 {
        let _ = dat.read_bd()?;
    }
    if release.is_r2007_plus() {
        let _dimfxl = dat.read_bd()?;
        let _dimjogang = dat.read_bd()?;
        let _dimtfill = dat.read_bs()?;
        let _dimtfillclr = dat.read_cmc(release, str_reader.as_mut(), legacy_enc)?;
    }

    // DIMTOL..DIMSE2 (6 B), DIMTAD/DIMZIN/DIMAZIN (3 BS)
    for _ in 0..6 {
        let _ = dat.read_b()?;
    }
    for _ in 0..3 {
        let _ = dat.read_bs()?;
    }
    if release.is_r2007_plus() {
        let _dimarcsym = dat.read_bs()?;
    }

    // DIMTXT..DIMGAP (8 BD)
    for _ in 0..8 {
        let _ = dat.read_bd()?;
    }

    // DIMALTRND (BD), DIMALT (B), DIMALTD (BS), DIMTOFL/DIMSAH/DIMTIX/DIMSOXD (4 B)
    let _dimaltrnd = dat.read_bd()?;
    let _dimalt = dat.read_b()?;
    let _dimaltd = dat.read_bs()?;
    for _ in 0..4 {
        let _ = dat.read_b()?;
    }

    // DIMCLRD, DIMCLRE, DIMCLRT (3 CMC)
    for _ in 0..3 {
        let _ = dat.read_cmc(release, str_reader.as_mut(), legacy_enc)?;
    }

    // DIMADEC..DIMJUST (11 BS), DIMSD1/DIMSD2 (2 B), DIMTOLJ..DIMALTTZ (4 BS), DIMUPT (B), DIMATFIT (BS)
    for _ in 0..11 {
        let _ = dat.read_bs()?;
    }
    let _dimsd1 = dat.read_b()?;
    let _dimsd2 = dat.read_b()?;
    for _ in 0..4 {
        let _ = dat.read_bs()?;
    }
    let _dimupt = dat.read_b()?;
    let _dimatfit = dat.read_bs()?;

    if release.is_r2007_plus() {
        let _dimfxlon = dat.read_b()?;
    }
    if release.is_r2010_plus() {
        let _dimtxtdirection = dat.read_b()?;
        let _dimaltmzf = dat.read_bd()?;
        let _dimmzf = dat.read_bd()?;
    }

    // 5 dim handles (DIMTXSTY, DIMLDRBLK, DIMBLK, DIMBLK1, DIMBLK2)
    for _ in 0..5 {
        let _ = read_header_handle(dat, hdl)?;
    }
    if release.is_r2007_plus() {
        // DIMLTYPE, DIMLTEX1, DIMLTEX2
        for _ in 0..3 {
            let _ = read_header_handle(dat, hdl)?;
        }
    }

    let _dimlwd = dat.read_bs()?;
    let _dimlwe = dat.read_bs()?;

    // Symbol table control object handles
    out.block_control_handle = read_header_handle(dat, hdl)?;
    out.layer_control_handle = read_header_handle(dat, hdl)?;
    out.style_control_handle = read_header_handle(dat, hdl)?;
    out.ltype_control_handle = read_header_handle(dat, hdl)?;
    let _view_ctrl = read_header_handle(dat, hdl)?;
    let _ucs_ctrl = read_header_handle(dat, hdl)?;
    let _vport_ctrl = read_header_handle(dat, hdl)?;
    out.appid_control_handle = read_header_handle(dat, hdl)?;
    let _dimstyle_ctrl = read_header_handle(dat, hdl)?;
    if release == DwgRelease::R2000 {
        let _vx_ctrl = read_header_handle(dat, hdl)?;
    }

    // Named dictionaries
    let _dict_group = read_header_handle(dat, hdl)?;
    let _dict_mlinestyle = read_header_handle(dat, hdl)?;
    let _dict_named_obj = read_header_handle(dat, hdl)?;

    let _tstackalign = dat.read_bs()?;
    let _tstacksize = dat.read_bs()?;
    if !release.is_r2007_plus() {
        let _hyperlinkbase = dat.read_tv(legacy_enc)?;
        let _stylesheet = dat.read_tv(legacy_enc)?;
    }
    let _dict_layout = read_header_handle(dat, hdl)?;
    let _dict_plotsettings = read_header_handle(dat, hdl)?;
    let _dict_plotstylename = read_header_handle(dat, hdl)?;

    if release.is_r2004_plus() {
        let _dict_material = read_header_handle(dat, hdl)?;
        let _dict_color = read_header_handle(dat, hdl)?;
    }
    if release.is_r2007_plus() {
        let _dict_visualstyle = read_header_handle(dat, hdl)?;
    }
    if release.is_r2013_plus() {
        let _unk20 = read_header_handle(dat, hdl)?;
    }

    let _flags = dat.read_bl()?;
    out.header.ins_units = dat.read_bs()?;
    let cepsntype = dat.read_bs()?;
    if cepsntype == 3 {
        let _cpsnid = read_header_handle(dat, hdl)?;
    }
    if !release.is_r2007_plus() {
        let _fp_guid = dat.read_tv(legacy_enc)?;
        let _ver_guid = dat.read_tv(legacy_enc)?;
    }

    if release.is_r2004_plus() {
        let _sortents = dat.read_rc()?;
        let _indexctl = dat.read_rc()?;
        let _hidetext = dat.read_rc()?;
        out.header.xclipframe = dat.read_rc()?;
        let _dimassoc = dat.read_rc()?;
        let _halogap = dat.read_rc()?;
        let _obscolor = dat.read_bs()?;
        let _intersectioncolor = dat.read_bs()?;
        let _obsltype = dat.read_rc()?;
        let _intersectiondisplay = dat.read_rc()?;
        if !release.is_r2007_plus() {
            let _projectname = dat.read_tv(legacy_enc)?;
        }
    }

    out.block_record_pspace = read_header_handle(dat, hdl)?;
    out.block_record_mspace = read_header_handle(dat, hdl)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dwg::container_r2000::unpack_r2000;
    use std::path::Path;

    #[test]
    fn decodes_header_classes_and_handles_from_r2000_fixtures() {
        let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures");

        let cp936_bytes =
            std::fs::read(fixtures_dir.join("sample_r2000_cp936.dwg")).expect("fixture exists");
        let container = unpack_r2000(&cp936_bytes, 16 * 1024 * 1024, None).expect("R2000 unpack");
        let hdr = decode_header(&container).expect("header decode");
        assert_eq!(hdr.header.version, "AC1015");
        assert_eq!(hdr.legacy_encoding, encoding_rs::GB18030);
        assert!(hdr.layer_control_handle != 0);
        assert!(hdr.block_control_handle != 0);

        let classes = decode_classes(&container, hdr.legacy_encoding).expect("classes decode");
        assert!(
            classes.is_empty(),
            "minimal R2000 fixture has 0 dynamic classes (uses fixed type 77 for LWPOLYLINE)"
        );
        assert_eq!(hdr.header.measurement, 1);

        let handles = decode_handles(&container, 100_000, None).expect("handles decode");
        assert!(
            handles.map.len() >= 10,
            "expected >= 10 object handles, got {}",
            handles.map.len()
        );
        assert!(handles.map.contains_key(&hdr.layer_control_handle));
        assert!(handles.map.contains_key(&hdr.block_control_handle));
    }

    #[test]
    fn decodes_synthetic_r2000_classes_section() {
        let mut sec = Vec::new();
        sec.extend_from_slice(&SENTINEL_CLASS_BEGIN);
        // Build 1 R2000 class record in MSB-first bits:
        // class_num=500 (BS: 00 + 500u16 LE), proxy_flags=0 (BS: 10),
        // app="App" (TV: 01, 3, b"App"), cpp="AcDbLwPolyline", dxf="LWPOLYLINE",
        // was_zombie=0 (B: 0), item_class_id=0x1F2 (BS: 00 + 0x01F2 LE)
        struct Bw {
            buf: Vec<u8>,
            bits: usize,
        }
        impl Bw {
            fn bit(&mut self, b: u8) {
                if self.bits.is_multiple_of(8) {
                    self.buf.push(0);
                }
                if (b & 1) != 0 {
                    self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
                }
                self.bits += 1;
            }
            fn u(&mut self, v: u64, n: usize) {
                for i in (0..n).rev() {
                    self.bit(((v >> i) & 1) as u8);
                }
            }
            fn bs(&mut self, v: u16) {
                if v == 0 {
                    self.u(2, 2);
                } else if v == 256 {
                    self.u(3, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.u(u64::from(v), 8);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.u(u64::from(b), 8);
                    }
                }
            }
            fn tv(&mut self, s: &str) {
                self.bs((s.len() + 1) as u16);
                for &b in s.as_bytes() {
                    self.u(u64::from(b), 8);
                }
                self.u(0, 8);
            }
        }
        let mut bw = Bw {
            buf: Vec::new(),
            bits: 0,
        };
        bw.bs(500);
        bw.bs(0);
        bw.tv("App");
        bw.tv("AcDbPolyline");
        bw.tv("LWPOLYLINE");
        bw.bit(0);
        bw.bs(0x01F2);
        sec.extend_from_slice(&(bw.buf.len() as u32).to_le_bytes());
        sec.extend_from_slice(&bw.buf);
        sec.extend_from_slice(&[0u8; 18]); // CRC + end sentinel placeholder

        let container = DwgContainer {
            release: DwgRelease::R2000,
            maint_version: 0,
            codepage: 30,
            header_section: Vec::new(),
            classes_section: sec,
            handles_section: Vec::new(),
            objects_section: Vec::new(),
            template_section: Vec::new(),
        };
        let classes = decode_classes(&container, encoding_rs::WINDOWS_1252).expect("classes");
        assert_eq!(classes.len(), 1);
        assert_eq!(classes[0].class_num, 500);
        assert_eq!(classes[0].dxf_name, "LWPOLYLINE");
        assert_eq!(classes[0].item_class_id, 0x01F2);
    }

    #[test]
    fn decodes_r2010_header_variables_and_rejects_truncated_mandatory_prefix() {
        // Build a synthetic R2010 AcDb:Header section with non-default PSLTSCALE=false,
        // MIRRTEXT=1, ATTMODE=2, LTSCALE=2.5.
        struct Bw {
            buf: Vec<u8>,
            bits: usize,
        }
        impl Bw {
            fn bit(&mut self, b: bool) {
                if self.bits.is_multiple_of(8) {
                    self.buf.push(0);
                }
                if b {
                    self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
                }
                self.bits += 1;
            }
            fn u(&mut self, v: u64, n: usize) {
                for i in (0..n).rev() {
                    self.bit(((v >> i) & 1) != 0);
                }
            }
            fn rc(&mut self, v: u8) {
                self.u(u64::from(v), 8);
            }
            fn bs(&mut self, v: u16) {
                if v == 0 {
                    self.u(2, 2);
                } else if v == 256 {
                    self.u(3, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn bl(&mut self, v: u32) {
                if v == 0 {
                    self.u(2, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn bd(&mut self, v: f64) {
                if v == 0.0 {
                    self.u(2, 2);
                } else if v == 1.0 {
                    self.u(1, 2);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
        }

        let mut dat = Bw {
            buf: Vec::new(),
            bits: 0,
        };
        // 4 unit ratios (BD)
        for _ in 0..4 {
            dat.bd(1.0);
        }
        // unk8, unk9 (BL)
        dat.bl(0);
        dat.bl(0);
        // dimaso..psltscale..limcheck
        dat.bit(true); // dimaso
        dat.bit(true); // dimsho
        dat.bit(false); // plinegen
        dat.bit(false); // orthomode
        dat.bit(true); // regenmode
        dat.bit(true); // fillmode
        dat.bit(false); // qtextmode
        dat.bit(false); // PSLTSCALE = false (non-default!)
        dat.bit(false); // limcheck
        dat.bit(false); // unk11 (R2004+)
        dat.bit(true); // usrtimer
        dat.bit(false); // skpoly
        dat.bit(false); // angdir
        dat.bit(false); // splframe
        dat.bit(true); // MIRRTEXT = 1 (non-default!)
        dat.bit(true); // worldview
        dat.bit(true); // tilemode
        dat.bit(false); // plimcheck
        dat.bit(true); // visretain
        dat.bit(false); // dispsilh
        dat.bit(false); // pellipse
                        // proxygraphics..pdmode (8 BS)
        dat.bs(1); // proxygraphics
        dat.bs(3020); // treedepth
        dat.bs(2); // lunits
        dat.bs(4); // luprec
        dat.bs(0); // aunits
        dat.bs(0); // auprec
        dat.bs(2); // ATTMODE = 2 (non-default!)
        dat.bs(0); // pdmode
                   // R2004+ 3 BLs
        for _ in 0..3 {
            dat.bl(0);
        }
        // 19 BS fields
        for _ in 0..19 {
            dat.bs(0);
        }
        // LTSCALE = 2.5 (non-default!)
        dat.bd(2.5);
        // 20 BD fields
        for _ in 0..20 {
            dat.bd(0.0);
        }
        // 4 + 3 + 4 = 11 BL fields (TDUCREATE..TDUSRTIMER)
        for _ in 0..11 {
            dat.bl(0);
        }
        // CECOLOR (CMC: index BS, rgb BL, flag RC)
        dat.bs(256);
        dat.bl(0);
        dat.rc(0);
        // HANDSEED inline handle (code=0, size=1, val=0x50)
        dat.rc(0x01);
        dat.rc(0x50);
        // Terminator bit (has_string_stream = 0) right before handle stream.
        // R2007+ AcDb:Header `bitsize` is measured from right after `RL size` (includes the 32-bit `bitsize` field itself).
        dat.bit(false);
        let bitsize = (dat.bits + 32) as u32;
        // Append 6 handles in handle stream (clayer, textstyle, celtype, cmaterial, dimstyle, cmlstyle)
        for h in [0x10u8, 0x11, 0x12, 0x13, 0x14, 0x15] {
            dat.rc(0x01);
            dat.rc(h);
        }

        let mut sec = Vec::new();
        sec.extend_from_slice(&SENTINEL_VARIABLE_BEGIN);
        sec.extend_from_slice(&(dat.buf.len() as u32).to_le_bytes()); // RL size
        sec.extend_from_slice(&bitsize.to_le_bytes()); // RL bitsize (R2007+, maint=0 -> no hi)
        sec.extend_from_slice(&dat.buf);

        let container = DwgContainer {
            release: DwgRelease::R2010,
            maint_version: 0,
            codepage: 30,
            header_section: sec,
            classes_section: Vec::new(),
            handles_section: Vec::new(),
            objects_section: Vec::new(),
            template_section: Vec::new(),
        };
        let parsed = decode_header(&container).expect("decode synthetic R2010 header");
        assert!(!parsed.header.psltscale);
        assert_eq!(parsed.header.mirrtext, 1);
        assert_eq!(parsed.header.attmode, 2);
        assert!((parsed.header.ltscale - 2.5).abs() < 1e-9);

        // Truncated mandatory prefix must return MalformedInput rather than silently defaulting.
        let mut trunc_sec = Vec::new();
        trunc_sec.extend_from_slice(&SENTINEL_VARIABLE_BEGIN);
        trunc_sec.extend_from_slice(&8u32.to_le_bytes());
        trunc_sec.extend_from_slice(&16u32.to_le_bytes());
        trunc_sec.extend_from_slice(&[0u8; 2]);
        let trunc_container = DwgContainer {
            release: DwgRelease::R2010,
            maint_version: 0,
            codepage: 30,
            header_section: trunc_sec,
            classes_section: Vec::new(),
            handles_section: Vec::new(),
            objects_section: Vec::new(),
            template_section: Vec::new(),
        };
        assert!(matches!(
            decode_header(&trunc_container),
            Err(SandboxError::MalformedInput(_))
        ));
    }

    #[test]
    fn decode_handles_enforces_max_objects_cap_and_timeout() {
        // Chunk with 3 handle entries: (1,0), (2,4), (3,8)
        let mut hsec = Vec::new();
        // chunk body: 3 pairs of (UMC=1, MC=4) -> 6 bytes; chunk_size = 2 + 6 = 8
        let chunk_body = [0x01u8, 0x00, 0x01, 0x04, 0x01, 0x04];
        hsec.extend_from_slice(&((2 + chunk_body.len()) as u16).to_be_bytes());
        hsec.extend_from_slice(&chunk_body);
        hsec.extend_from_slice(&[0u8; 2]); // CRC16
        hsec.extend_from_slice(&2u16.to_be_bytes()); // terminating empty chunk
        hsec.extend_from_slice(&[0u8; 2]);

        let container = DwgContainer {
            release: DwgRelease::R2010,
            maint_version: 0,
            codepage: 30,
            header_section: Vec::new(),
            classes_section: Vec::new(),
            handles_section: hsec,
            objects_section: vec![0u8; 64],
            template_section: Vec::new(),
        };

        let ok = decode_handles(&container, 3, None).expect("3 handles fit limit 3");
        assert_eq!(ok.ordered.len(), 3);

        assert!(matches!(
            decode_handles(&container, 2, None),
            Err(SandboxError::MemoryLimitExceeded(_))
        ));

        let expired = Instant::now().checked_sub(std::time::Duration::from_millis(5));
        assert!(matches!(
            decode_handles(&container, 10, expired),
            Err(SandboxError::Timeout(_))
        ));
    }

    #[test]
    fn decode_handles_handles_microblock_zero_padding_overwrite_and_strict_framing() {
        fn test_crc16(data: &[u8]) -> u16 {
            let mut crc: u16 = 0xC0C1;
            for &b in data {
                crc ^= u16::from(b);
                for _ in 0..8 {
                    if (crc & 1) != 0 {
                        crc = (crc >> 1) ^ 0xA001;
                    } else {
                        crc >>= 1;
                    }
                }
            }
            crc
        }
        fn push_block(dst: &mut Vec<u8>, body: &[u8]) {
            let start = dst.len();
            let bsz = (2 + body.len()) as u16;
            dst.extend_from_slice(&bsz.to_be_bytes());
            dst.extend_from_slice(body);
            let crc = test_crc16(&dst[start..]);
            dst.extend_from_slice(&crc.to_be_bytes());
        }

        // Microblock 1: handle 0x10 -> offset 8, handle 0x20 -> offset 16, followed by 3 bytes of 0x00 tail padding.
        // Microblock 2: handle 0x20 overwritten -> offset 40, plus new handle 0x05 -> offset 24 (non-monotonic across blocks!).
        let mut hsec = Vec::new();
        push_block(&mut hsec, &[0x10, 0x08, 0x10, 0x08, 0x00, 0x00, 0x00]);
        push_block(&mut hsec, &[0x05, 0x18, 0x1B, 0x10]);
        push_block(&mut hsec, &[]); // bsz == 2 terminator with valid CRC-16

        let make_container = |handles_section: Vec<u8>| DwgContainer {
            release: DwgRelease::R2010,
            maint_version: 0,
            codepage: 30,
            header_section: Vec::new(),
            classes_section: Vec::new(),
            handles_section,
            objects_section: vec![0u8; 128],
            template_section: Vec::new(),
        };

        let idx = decode_handles(&make_container(hsec.clone()), 100, None)
            .expect("valid incremental microblocks must decode");
        assert_eq!(idx.map.get(&0x10), Some(&8));
        assert_eq!(idx.map.get(&0x05), Some(&24));
        assert_eq!(
            idx.map.get(&0x20),
            Some(&40),
            "later microblock must overwrite earlier handle offset"
        );
        assert!(
            idx.ordered.contains(&(0x20, 40)) && !idx.ordered.contains(&(0x20, 16)),
            "ordered index must reflect overwritten offset for handle 0x20"
        );

        // 1. Corrupted CRC-16 must fail closed.
        let mut bad_crc = hsec.clone();
        bad_crc[10] ^= 0x01;
        assert!(matches!(
            decode_handles(&make_container(bad_crc), 100, None),
            Err(SandboxError::MalformedInput(_))
        ));

        // 2. Missing bsz == 2 terminator must fail closed.
        let mut no_term = Vec::new();
        push_block(&mut no_term, &[0x10, 0x08]);
        assert!(matches!(
            decode_handles(&make_container(no_term), 100, None),
            Err(SandboxError::MalformedInput(_))
        ));

        // 3. Non-zero byte after 0x00 tail padding must fail closed.
        let mut bad_pad = Vec::new();
        push_block(&mut bad_pad, &[0x10, 0x08, 0x00, 0x01]);
        push_block(&mut bad_pad, &[]);
        assert!(matches!(
            decode_handles(&make_container(bad_pad), 100, None),
            Err(SandboxError::MalformedInput(_))
        ));

        // 4. Truncated (UMC, MC) pair (handle delta without MC offset) must fail closed.
        let mut trunc_pair = Vec::new();
        push_block(&mut trunc_pair, &[0x10, 0x08, 0x05]);
        push_block(&mut trunc_pair, &[]);
        assert!(matches!(
            decode_handles(&make_container(trunc_pair), 100, None),
            Err(SandboxError::MalformedInput(_))
        ));

        // 5. Out-of-range offsets must be counted in `invalid_offset_count` instead of silently dropped.
        let mut bad_off = Vec::new();
        // handle 0x10 -> offset 8 (valid), handle 0x11 -> offset 8 + 120 = 128 (>= obj_len 128, invalid),
        // handle 0x12 -> offset 128 + 1 = 129 (invalid)
        push_block(&mut bad_off, &[0x10, 0x08, 0x01, 0xF8, 0x00, 0x01, 0x01]);
        push_block(&mut bad_off, &[]);
        let bad_idx = decode_handles(&make_container(bad_off), 100, None)
            .expect("out-of-range offsets are tracked for circuit breaker");
        assert_eq!(bad_idx.map.len(), 1);
        assert_eq!(bad_idx.invalid_offset_count, 2);

        // 6. When a later microblock overwrites a previously valid handle with an out-of-range
        //    offset, both `map` AND `ordered` must drop the superseded entry and count it once.
        let mut overwrite_bad = Vec::new();
        // Microblock 1: handle 0x10 -> offset 8 (valid), handle 0x30 -> offset 16 (valid)
        push_block(&mut overwrite_bad, &[0x10, 0x08, 0x20, 0x08]);
        // Microblock 2: handle 0x30 -> offset 200 (0xC8: MC = [0xC8, 0x01], >= obj_len 128, invalid)
        push_block(&mut overwrite_bad, &[0x30, 0xC8, 0x01]);
        push_block(&mut overwrite_bad, &[]);
        let ov_idx = decode_handles(&make_container(overwrite_bad), 100, None)
            .expect("valid->invalid overwrite must compact ordered and count invalid offset");
        assert_eq!(ov_idx.map.get(&0x10), Some(&8));
        assert!(
            !ov_idx.map.contains_key(&0x30),
            "superseded handle 0x30 must be removed from map"
        );
        assert!(
            !ov_idx.ordered.iter().any(|&(h, _)| h == 0x30),
            "superseded handle 0x30 must be removed from ordered, got {:?}",
            ov_idx.ordered
        );
        assert_eq!(ov_idx.ordered.len(), ov_idx.map.len());
        assert_eq!(ov_idx.invalid_offset_count, 1);

        // 7. Repeated valid -> invalid -> valid toggling must preserve traversal order
        //    (re-added handles append AFTER surviving entries, never moving ahead of them)
        //    and compact tombstones cleanly across many toggles.
        let mut toggle_buf = Vec::new();
        push_block(&mut toggle_buf, &[0x10, 0x08, 0x20, 0x08]); // 0x10->8, 0x30->16
        push_block(&mut toggle_buf, &[0x10, 0xC8, 0x01]); // 0x10 -> invalid (200)
        push_block(&mut toggle_buf, &[0x10, 0x20]); // 0x10 -> valid again (32)
                                                    // Trigger tombstone compaction (> 64 tombstones) while keeping 0x30 ahead of 0x10.
        for _ in 0..70 {
            push_block(&mut toggle_buf, &[0x10, 0xC8, 0x01]);
            push_block(&mut toggle_buf, &[0x10, 0x20]);
        }
        push_block(&mut toggle_buf, &[]);
        let tog_idx = decode_handles(&make_container(toggle_buf), 100, None)
            .expect("valid->invalid->valid toggle must succeed");
        assert_eq!(tog_idx.map.get(&0x10), Some(&32));
        assert_eq!(tog_idx.map.get(&0x30), Some(&16));
        assert_eq!(
            tog_idx.ordered,
            vec![(0x30, 16), (0x10, 32)],
            "re-added handle 0x10 must stay ordered AFTER surviving handle 0x30"
        );
        assert_eq!(tog_idx.invalid_offset_count, 0);
    }
}
