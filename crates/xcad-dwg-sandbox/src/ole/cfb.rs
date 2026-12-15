//! Pure-Rust `#![forbid(unsafe_code)]` read-only Microsoft `[MS-CFB]` (Compound File Binary)
//! parser supporting v3 (`512 B` sectors) and v4 (`4096 B` sectors), DIFAT/FAT/MiniFAT chains,
//! strict `visited_sectors` cycle guards, and OLE2 presentation/native stream routing.

use std::collections::HashSet;

/// Standard 8-byte `[MS-CFB]` file signature (`D0 CF 11 E0 A1 B1 1A E1`).
pub const CFB_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Hard cap on any single extracted OLE stream (`32 MiB`).
pub const MAX_CFB_STREAM_BYTES: usize = 32 * 1024 * 1024;
const MAX_DIFAT_SECTORS: usize = 4_096;
const MAX_DIR_ENTRIES: usize = 16_384;

const FREESECT: u32 = 0xFFFF_FFFF;
const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
const FATSECT: u32 = 0xFFFF_FFFD;
const DIFSECT: u32 = 0xFFFF_FFFC;
const MAXREGSECT: u32 = 0xFFFF_FFFA;

/// Single directory entry parsed from a `[MS-CFB]` container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CfbEntry {
    pub name: String,
    pub object_type: u8,
    pub start_sector: u32,
    pub stream_size: u64,
}

/// Read-only parsed `[MS-CFB]` compound file view.
#[derive(Debug)]
pub struct CfbArchive<'a> {
    data: &'a [u8],
    major_version: u16,
    sector_size: usize,
    mini_sector_size: usize,
    mini_stream_cutoff: u64,
    fat: Vec<u32>,
    mini_fat: Vec<u32>,
    mini_stream: Vec<u8>,
    entries: Vec<CfbEntry>,
}

/// Routed candidate payload extracted from an OLE2 `[MS-CFB]` container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OleStreamKind {
    Emf,
    Wmf,
    Raster,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct OleExtractedStream {
    pub name: String,
    pub kind: OleStreamKind,
    pub bytes: Vec<u8>,
}

#[inline]
fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let slice = buf.get(off..off + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let slice = buf.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
fn read_u64_le(buf: &[u8], off: usize) -> Option<u64> {
    let slice = buf.get(off..off + 8)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

/// Locates the first occurrence of `[MS-CFB]` magic `D0 CF 11 E0 A1 B1 1A E1` at or after `start`.
#[must_use]
pub fn find_cfb_magic(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.len() < start.saturating_add(CFB_MAGIC.len()) {
        return None;
    }
    bytes[start..]
        .windows(CFB_MAGIC.len())
        .position(|w| w == CFB_MAGIC)
        .map(|pos| start + pos)
}

impl<'a> CfbArchive<'a> {
    /// Parses a `[MS-CFB]` v3 (`512 B`) or v4 (`4096 B`) compound file slice.
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        if data.len() < 512 || data.get(0..8)? != CFB_MAGIC {
            return None;
        }
        let major_version = read_u16_le(data, 0x1A)?;
        let byte_order = read_u16_le(data, 0x1C)?;
        if byte_order != 0xFFFE {
            return None;
        }
        let sector_shift = read_u16_le(data, 0x1E)?;
        let mini_sector_shift = read_u16_le(data, 0x20)?;
        let sector_size: usize = match (major_version, sector_shift) {
            (3, 9) => 512,
            (4, 12) => 4096,
            (_, 9) => 512,
            (_, 12) => 4096,
            _ => return None,
        };
        if data.len() < sector_size {
            return None;
        }
        let mini_sector_size = 1usize
            .checked_shl(u32::from(mini_sector_shift))
            .filter(|&s| (16..=sector_size).contains(&s))
            .unwrap_or(64);

        let first_dir_sector = read_u32_le(data, 0x30)?;
        let mini_stream_cutoff = u64::from(read_u32_le(data, 0x38)?.clamp(64, 65_536));
        let first_minifat_sector = read_u32_le(data, 0x3C)?;
        let num_minifat_sectors = read_u32_le(data, 0x40)?;
        let first_difat_sector = read_u32_le(data, 0x44)?;
        let num_difat_sectors = read_u32_le(data, 0x48)?;

        // 1. Collect FAT sector IDs from inline 109 DIFAT slots + chained DIFAT sectors.
        let mut fat_sector_ids: Vec<u32> = Vec::new();
        for i in 0..109usize {
            let sid = read_u32_le(data, 0x4C + i * 4)?;
            if sid <= MAXREGSECT {
                fat_sector_ids.push(sid);
            }
        }
        let mut difat_sec = first_difat_sector;
        let mut difat_visited: HashSet<u32> = HashSet::new();
        let difat_cap = (num_difat_sectors as usize).min(MAX_DIFAT_SECTORS);
        let entries_per_sector = sector_size / 4;
        for _ in 0..difat_cap {
            if difat_sec > MAXREGSECT || !difat_visited.insert(difat_sec) {
                break;
            }
            let Some(sec_bytes) = sector_slice(data, sector_size, difat_sec) else {
                break;
            };
            if entries_per_sector < 2 {
                break;
            }
            for i in 0..(entries_per_sector - 1) {
                if let Some(sid) = read_u32_le(sec_bytes, i * 4) {
                    if sid <= MAXREGSECT {
                        fat_sector_ids.push(sid);
                    }
                }
            }
            difat_sec = read_u32_le(sec_bytes, (entries_per_sector - 1) * 4).unwrap_or(ENDOFCHAIN);
        }

        // 2. Build FAT table.
        let max_file_sectors = (data.len().saturating_sub(sector_size)) / sector_size + 1;
        let mut fat: Vec<u32> = Vec::with_capacity(
            fat_sector_ids
                .len()
                .saturating_mul(entries_per_sector)
                .min(max_file_sectors.saturating_add(entries_per_sector)),
        );
        let mut seen_fat_sec: HashSet<u32> = HashSet::new();
        for sid in fat_sector_ids {
            if !seen_fat_sec.insert(sid) {
                continue;
            }
            let Some(sec_bytes) = sector_slice(data, sector_size, sid) else {
                continue;
            };
            for i in 0..entries_per_sector {
                if let Some(val) = read_u32_le(sec_bytes, i * 4) {
                    fat.push(val);
                }
            }
            if fat.len() > max_file_sectors.saturating_add(entries_per_sector * 4) {
                break;
            }
        }
        if fat.is_empty() {
            return None;
        }

        // 3. Read directory stream along FAT chain.
        let dir_bytes = read_fat_chain(
            data,
            sector_size,
            &fat,
            first_dir_sector,
            MAX_DIR_ENTRIES * 128,
        );
        let mut entries = Vec::new();
        for chunk in dir_bytes.as_chunks::<128>().0.iter().take(MAX_DIR_ENTRIES) {
            let object_type = chunk[0x42];
            if object_type == 0 {
                continue;
            }
            let raw_name_len = usize::from(read_u16_le(chunk, 0x40).unwrap_or(0)).min(64);
            let utf16_units = raw_name_len / 2;
            let mut units = Vec::with_capacity(utf16_units);
            for i in 0..utf16_units {
                let cu = read_u16_le(chunk, i * 2).unwrap_or(0);
                if cu == 0 {
                    break;
                }
                units.push(cu);
            }
            let name = String::from_utf16_lossy(&units);
            let start_sector = read_u32_le(chunk, 0x74).unwrap_or(ENDOFCHAIN);
            let raw_size = read_u64_le(chunk, 0x78).unwrap_or(0);
            let stream_size = if major_version <= 3 {
                raw_size & 0xFFFF_FFFF
            } else {
                raw_size
            };
            entries.push(CfbEntry {
                name,
                object_type,
                start_sector,
                stream_size,
            });
        }

        // 4. Read MiniFAT & Root MiniStream when present.
        let mini_fat = if first_minifat_sector <= MAXREGSECT && num_minifat_sectors > 0 {
            let mf_cap = (num_minifat_sectors as usize)
                .min(MAX_DIFAT_SECTORS)
                .saturating_mul(sector_size)
                .min(MAX_CFB_STREAM_BYTES);
            let raw_mf = read_fat_chain(data, sector_size, &fat, first_minifat_sector, mf_cap);
            raw_mf
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect()
        } else {
            Vec::new()
        };

        let mini_stream = if let Some(root) = entries.iter().find(|e| e.object_type == 5) {
            if root.start_sector <= MAXREGSECT && root.stream_size > 0 {
                let cap = usize::try_from(root.stream_size)
                    .unwrap_or(MAX_CFB_STREAM_BYTES)
                    .min(MAX_CFB_STREAM_BYTES);
                let mut ms = read_fat_chain(data, sector_size, &fat, root.start_sector, cap);
                ms.truncate(cap);
                ms
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        Some(Self {
            data,
            major_version,
            sector_size,
            mini_sector_size,
            mini_stream_cutoff,
            fat,
            mini_fat,
            mini_stream,
            entries,
        })
    }

    #[must_use]
    pub fn entries(&self) -> &[CfbEntry] {
        &self.entries
    }

    #[must_use]
    pub fn major_version(&self) -> u16 {
        self.major_version
    }

    /// Reads the full byte payload of a stream entry (`object_type == 2`) with cycle and size guards.
    #[must_use]
    pub fn read_entry(&self, entry: &CfbEntry) -> Option<Vec<u8>> {
        if entry.object_type != 2 || entry.stream_size == 0 {
            return None;
        }
        let target_len = usize::try_from(entry.stream_size).ok()?;
        if target_len > MAX_CFB_STREAM_BYTES {
            return None;
        }
        let mut out = if entry.stream_size < self.mini_stream_cutoff
            && !self.mini_stream.is_empty()
            && !self.mini_fat.is_empty()
        {
            read_minifat_chain(
                &self.mini_stream,
                self.mini_sector_size,
                &self.mini_fat,
                entry.start_sector,
                target_len,
            )
        } else {
            read_fat_chain(
                self.data,
                self.sector_size,
                &self.fat,
                entry.start_sector,
                target_len,
            )
        };
        if out.is_empty() {
            return None;
        }
        out.truncate(target_len);
        Some(out)
    }

    /// Finds the first stream entry whose name matches `name` (ASCII case-insensitive).
    #[must_use]
    pub fn read_stream_by_name(&self, name: &str) -> Option<Vec<u8>> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.object_type == 2 && e.name.eq_ignore_ascii_case(name))?;
        self.read_entry(entry)
    }

    /// Extracts candidate renderable streams in OLE2 priority order:
    /// `CONTENTS` -> `Presentation` / `\x02OlePres000..009` -> `\x01Ole10Native` -> `Package` / others.
    #[must_use]
    pub fn extract_renderable_streams(&self) -> Vec<OleExtractedStream> {
        let mut ranked: Vec<(u8, &CfbEntry)> = self
            .entries
            .iter()
            .filter(|e| e.object_type == 2 && e.stream_size > 0)
            .map(|e| (stream_priority(&e.name), e))
            .collect();
        ranked.sort_by_key(|(prio, _)| *prio);

        let mut out = Vec::new();
        for (prio, entry) in ranked {
            let Some(raw) = self.read_entry(entry) else {
                continue;
            };
            let normalized = unwrap_ole_stream_envelope(&entry.name, prio, &raw);
            let kind = classify_payload(&normalized);
            if kind != OleStreamKind::Unknown {
                out.push(OleExtractedStream {
                    name: entry.name.clone(),
                    kind,
                    bytes: normalized,
                });
            }
        }
        out
    }
}

fn stream_priority(name: &str) -> u8 {
    let lower = name.to_ascii_lowercase();
    if lower == "contents" {
        0
    } else if lower == "presentation" || lower.starts_with("\u{0002}olepres") {
        1
    } else if lower == "\u{0001}ole10native" {
        2
    } else if lower == "package" {
        3
    } else if lower.contains("pres") || lower.contains("metafile") || lower.contains("emf") {
        4
    } else {
        5
    }
}

#[inline]
fn sector_slice(data: &[u8], sector_size: usize, sec_id: u32) -> Option<&[u8]> {
    let off = (usize::try_from(sec_id).ok()?.checked_add(1)?).checked_mul(sector_size)?;
    data.get(off..off.checked_add(sector_size)?)
}

fn read_fat_chain(
    data: &[u8],
    sector_size: usize,
    fat: &[u32],
    start_sector: u32,
    max_bytes: usize,
) -> Vec<u8> {
    let cap = max_bytes.min(MAX_CFB_STREAM_BYTES);
    let mut out = Vec::with_capacity(cap.min(65_536));
    let mut visited: HashSet<u32> = HashSet::new();
    let mut cur = start_sector;
    while cur <= MAXREGSECT && out.len() < cap {
        if !visited.insert(cur) {
            break;
        }
        let Some(sec) = sector_slice(data, sector_size, cur) else {
            break;
        };
        let need = (cap - out.len()).min(sec.len());
        out.extend_from_slice(&sec[..need]);
        let Some(&next) = fat.get(cur as usize) else {
            break;
        };
        if next == ENDOFCHAIN || next == FREESECT || next == FATSECT || next == DIFSECT {
            break;
        }
        cur = next;
    }
    out
}

fn read_minifat_chain(
    mini_stream: &[u8],
    mini_sector_size: usize,
    mini_fat: &[u32],
    start_sector: u32,
    max_bytes: usize,
) -> Vec<u8> {
    let cap = max_bytes.min(MAX_CFB_STREAM_BYTES);
    let mut out = Vec::with_capacity(cap.min(4_096));
    let mut visited: HashSet<u32> = HashSet::new();
    let mut cur = start_sector;
    while cur <= MAXREGSECT && out.len() < cap {
        if !visited.insert(cur) {
            break;
        }
        let Some(off) = usize::try_from(cur)
            .ok()
            .and_then(|i| i.checked_mul(mini_sector_size))
        else {
            break;
        };
        let Some(end) = off.checked_add(mini_sector_size) else {
            break;
        };
        let Some(sec) = mini_stream.get(off..end) else {
            break;
        };
        let need = (cap - out.len()).min(sec.len());
        out.extend_from_slice(&sec[..need]);
        let Some(&next) = mini_fat.get(cur as usize) else {
            break;
        };
        if next == ENDOFCHAIN || next == FREESECT || next == FATSECT || next == DIFSECT {
            break;
        }
        cur = next;
    }
    out
}

/// Strips `[MS-OLEDS]` `\x02OlePres*` or `\x01Ole10Native` wrapper headers when present.
fn unwrap_ole_stream_envelope(name: &str, prio: u8, raw: &[u8]) -> Vec<u8> {
    let direct = classify_payload(raw);
    if direct != OleStreamKind::Unknown {
        return raw.to_vec();
    }
    let lower = name.to_ascii_lowercase();
    if prio == 1 || lower.starts_with("\u{0002}olepres") || lower == "presentation" {
        if let Some(inner) = strip_ole_pres_header(raw) {
            if classify_payload(inner) != OleStreamKind::Unknown {
                return inner.to_vec();
            }
        }
    }
    if prio == 2 || lower == "\u{0001}ole10native" {
        if let Some(inner) = strip_ole10_native_header(raw) {
            if classify_payload(inner) != OleStreamKind::Unknown {
                return inner.to_vec();
            }
        }
    }
    if let Some(inner) = scan_embedded_magic(raw) {
        return inner.to_vec();
    }
    raw.to_vec()
}

fn strip_ole_pres_header(raw: &[u8]) -> Option<&[u8]> {
    if raw.len() < 40 {
        return None;
    }
    let mut pos = 0usize;
    let marker = read_u32_le(raw, pos)?;
    pos += 4;
    if marker == 0xFFFF_FFFF {
        let _std_clip_fmt = read_u32_le(raw, pos)?;
        pos += 4;
    } else if marker > 0 && (marker as usize) < 256 {
        pos = pos.checked_add(marker as usize)?;
    } else {
        return None;
    }
    let target_dev_size = read_u32_le(raw, pos)? as usize;
    if target_dev_size < 4 || target_dev_size > raw.len().saturating_sub(pos) {
        return None;
    }
    pos = pos.checked_add(target_dev_size)?;
    // aspect (4), lindex (4), advf (4), reserved (4), width (4), height (4), data_size (4) = 28 bytes
    if pos.checked_add(28)? > raw.len() {
        return None;
    }
    let data_size = read_u32_le(raw, pos + 24)? as usize;
    pos += 28;
    let end = pos.saturating_add(data_size).min(raw.len());
    raw.get(pos..end)
}

fn strip_ole10_native_header(raw: &[u8]) -> Option<&[u8]> {
    if raw.len() < 8 {
        return None;
    }
    let total_len = read_u32_le(raw, 0)? as usize;
    let body = raw.get(4..raw.len().min(4usize.saturating_add(total_len)))?;
    if classify_payload(body) != OleStreamKind::Unknown {
        return Some(body);
    }
    // Standard Ole10Native package: u16 flags (2), label\0, file_path\0, u16 flags2, u16 unknown,
    // u32 cmd_len + cmd, u32 data_size + data.
    if body.len() > 16 && read_u16_le(body, 0) == Some(2) {
        let mut p = 2usize;
        // skip label NUL-terminated
        let nul1 = body.get(p..)?.iter().position(|&b| b == 0)?;
        p += nul1 + 1;
        // skip file_path NUL-terminated
        let nul2 = body.get(p..)?.iter().position(|&b| b == 0)?;
        p += nul2 + 1;
        // skip 4 bytes flags/type + u32 tmp_path_len + tmp_path
        p = p.checked_add(4)?;
        let tmp_len = read_u32_le(body, p)? as usize;
        p = p.checked_add(4)?.checked_add(tmp_len)?;
        let data_len = read_u32_le(body, p)? as usize;
        p = p.checked_add(4)?;
        let end = p.saturating_add(data_len).min(body.len());
        return body.get(p..end);
    }
    None
}

fn scan_embedded_magic(raw: &[u8]) -> Option<&[u8]> {
    // Scan limited header prefix (up to 4 KiB) for known EMF/Aldus WMF/PNG/JPEG/BMP signatures.
    let scan_limit = raw.len().min(4_096);
    for off in 0..scan_limit {
        let s = &raw[off..];
        if is_emf_bytes(s) || is_aldus_wmf_bytes(s) {
            return Some(s);
        }
        if s.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
            || s.starts_with(&[0xFF, 0xD8, 0xFF])
            || (s.starts_with(b"BM") && s.len() >= 54 && read_u32_le(s, 14) == Some(40))
        {
            return Some(s);
        }
    }
    None
}

/// Classifies a raw payload slice into EMF, WMF, Raster (PNG/JPEG/GIF/BMP/DIB), or Unknown.
#[must_use]
pub fn classify_payload(bytes: &[u8]) -> OleStreamKind {
    if is_emf_bytes(bytes) {
        OleStreamKind::Emf
    } else if is_wmf_bytes(bytes) {
        OleStreamKind::Wmf
    } else if super::dib::looks_like_raster_or_dib(bytes) {
        OleStreamKind::Raster
    } else {
        OleStreamKind::Unknown
    }
}

/// Returns `true` if `bytes` starts with a valid `[MS-EMF]` `EMR_HEADER`.
#[must_use]
pub fn is_emf_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 88
        && read_u32_le(bytes, 0) == Some(1)
        && read_u32_le(bytes, 4).is_some_and(|sz| sz >= 88 && (sz as usize) <= bytes.len())
        && read_u32_le(bytes, 40) == Some(0x464D_4520) // " EMF"
}

/// Returns `true` if `bytes` starts with an Aldus Placeable WMF signature (`0x9AC6CDD7`).
#[must_use]
pub fn is_aldus_wmf_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 40 && read_u32_le(bytes, 0) == Some(0x9AC6_CDD7)
}

/// Returns `true` if `bytes` starts with an Aldus Placeable or standard 18-byte `[MS-WMF]` header.
#[must_use]
pub fn is_wmf_bytes(bytes: &[u8]) -> bool {
    if is_aldus_wmf_bytes(bytes) {
        return true;
    }
    if bytes.len() < 24 {
        return false;
    }
    let meta_type = read_u16_le(bytes, 0).unwrap_or(0);
    let hdr_size = read_u16_le(bytes, 2).unwrap_or(0);
    let version = read_u16_le(bytes, 4).unwrap_or(0);
    (meta_type == 1 || meta_type == 2) && hdr_size == 9 && (version == 0x0300 || version == 0x0100)
}

#[cfg(test)]
pub(crate) fn build_test_cfb_v3(streams: &[(&str, &[u8])]) -> Vec<u8> {
    // Minimal spec-compliant [MS-CFB] v3 builder for deterministic TDD fixtures:
    // Sector 0 = FAT, Sector 1 = Directory (supports up to 3 streams + Root Entry),
    // Sector 2.. = Stream data (mini-stream cutoff lowered to 0 via 4096 cutoff? Keep streams
    // in regular FAT when >= 4096 or use MiniStream when < 4096!).
    let sector_size = 512usize;
    let mini_sector_size = 64usize;
    let cutoff = 4096usize;

    let mut mini_data: Vec<u8> = Vec::new();
    let mut mini_fat: Vec<u32> = Vec::new();
    let mut reg_sectors: Vec<[u8; 512]> = Vec::new();
    let mut fat: Vec<u32> = vec![FATSECT, ENDOFCHAIN]; // sec 0 = FAT, sec 1 = Dir

    struct BuiltEntry {
        name: String,
        start: u32,
        size: u32,
    }
    let mut built = Vec::new();

    for &(name, bytes) in streams {
        if bytes.len() < cutoff {
            let start_mini = mini_fat.len() as u32;
            let n_mini = bytes.len().div_ceil(mini_sector_size).max(1);
            for i in 0..n_mini {
                let mut chunk = [0u8; 64];
                let s = i * mini_sector_size;
                let e = (s + mini_sector_size).min(bytes.len());
                if s < e {
                    chunk[..e - s].copy_from_slice(&bytes[s..e]);
                }
                mini_data.extend_from_slice(&chunk);
                if i + 1 < n_mini {
                    mini_fat.push(start_mini + i as u32 + 1);
                } else {
                    mini_fat.push(ENDOFCHAIN);
                }
            }
            built.push(BuiltEntry {
                name: name.to_string(),
                start: start_mini,
                size: bytes.len() as u32,
            });
        } else {
            let start_sec = (2 + reg_sectors.len()) as u32;
            let n_sec = bytes.len().div_ceil(sector_size);
            for i in 0..n_sec {
                let mut sec = [0u8; 512];
                let s = i * sector_size;
                let e = (s + sector_size).min(bytes.len());
                sec[..e - s].copy_from_slice(&bytes[s..e]);
                reg_sectors.push(sec);
                if i + 1 < n_sec {
                    fat.push(start_sec + i as u32 + 1);
                } else {
                    fat.push(ENDOFCHAIN);
                }
            }
            built.push(BuiltEntry {
                name: name.to_string(),
                start: start_sec,
                size: bytes.len() as u32,
            });
        }
    }

    let (first_minifat_sec, num_minifat_secs) = if !mini_fat.is_empty() {
        let mf_start = (2 + reg_sectors.len()) as u32;
        let mut mf_bytes = Vec::with_capacity(mini_fat.len() * 4);
        for &e in &mini_fat {
            mf_bytes.extend_from_slice(&e.to_le_bytes());
        }
        let n_sec = mf_bytes.len().div_ceil(sector_size);
        for i in 0..n_sec {
            let mut sec = [0xFFu8; 512];
            let s = i * sector_size;
            let e = (s + sector_size).min(mf_bytes.len());
            sec[..e - s].copy_from_slice(&mf_bytes[s..e]);
            reg_sectors.push(sec);
            if i + 1 < n_sec {
                fat.push(mf_start + i as u32 + 1);
            } else {
                fat.push(ENDOFCHAIN);
            }
        }
        (mf_start, n_sec as u32)
    } else {
        (ENDOFCHAIN, 0u32)
    };

    let (root_start_sec, root_size) = if !mini_data.is_empty() {
        let ms_start = (2 + reg_sectors.len()) as u32;
        let n_sec = mini_data.len().div_ceil(sector_size);
        for i in 0..n_sec {
            let mut sec = [0u8; 512];
            let s = i * sector_size;
            let e = (s + sector_size).min(mini_data.len());
            sec[..e - s].copy_from_slice(&mini_data[s..e]);
            reg_sectors.push(sec);
            if i + 1 < n_sec {
                fat.push(ms_start + i as u32 + 1);
            } else {
                fat.push(ENDOFCHAIN);
            }
        }
        (ms_start, mini_data.len() as u32)
    } else {
        (ENDOFCHAIN, 0u32)
    };

    // Build header (512 bytes)
    let mut hdr = [0u8; 512];
    hdr[0..8].copy_from_slice(&CFB_MAGIC);
    hdr[0x18..0x1A].copy_from_slice(&0x003Eu16.to_le_bytes());
    hdr[0x1A..0x1C].copy_from_slice(&3u16.to_le_bytes()); // v3
    hdr[0x1C..0x1E].copy_from_slice(&0xFFFEu16.to_le_bytes());
    hdr[0x1E..0x20].copy_from_slice(&9u16.to_le_bytes()); // 512B
    hdr[0x20..0x22].copy_from_slice(&6u16.to_le_bytes()); // 64B
    hdr[0x2C..0x30].copy_from_slice(&1u32.to_le_bytes()); // 1 FAT sector
    hdr[0x30..0x34].copy_from_slice(&1u32.to_le_bytes()); // first_dir_sector = 1
    hdr[0x38..0x3C].copy_from_slice(&(cutoff as u32).to_le_bytes());
    hdr[0x3C..0x40].copy_from_slice(&first_minifat_sec.to_le_bytes());
    hdr[0x40..0x44].copy_from_slice(&num_minifat_secs.to_le_bytes());
    hdr[0x44..0x48].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
    hdr[0x48..0x4C].copy_from_slice(&0u32.to_le_bytes());
    // DIFAT[0] = sector 0, rest FREESECT
    hdr[0x4C..0x50].copy_from_slice(&0u32.to_le_bytes());
    for i in 1..109 {
        hdr[0x4C + i * 4..0x4C + (i + 1) * 4].copy_from_slice(&FREESECT.to_le_bytes());
    }

    // Build FAT sector 0
    let mut fat_sec = [0xFFu8; 512];
    for (i, &entry) in fat.iter().enumerate().take(128) {
        fat_sec[i * 4..(i + 1) * 4].copy_from_slice(&entry.to_le_bytes());
    }

    // Build Directory sector 1 (Root Entry + up to 3 streams)
    let mut dir_sec = [0u8; 512];
    let write_dir_entry = |slot: &mut [u8], name: &str, obj_type: u8, start: u32, size: u32| {
        let mut units: Vec<u16> = name.encode_utf16().collect();
        units.push(0);
        let byte_len = (units.len() * 2).min(64);
        for (i, cu) in units.iter().take(32).enumerate() {
            slot[i * 2..(i + 1) * 2].copy_from_slice(&cu.to_le_bytes());
        }
        slot[0x40..0x42].copy_from_slice(&(byte_len as u16).to_le_bytes());
        slot[0x42] = obj_type;
        slot[0x43] = 1; // black
        slot[0x44..0x48].copy_from_slice(&FREESECT.to_le_bytes());
        slot[0x48..0x4C].copy_from_slice(&FREESECT.to_le_bytes());
        slot[0x4C..0x50].copy_from_slice(&FREESECT.to_le_bytes());
        slot[0x74..0x78].copy_from_slice(&start.to_le_bytes());
        slot[0x78..0x7C].copy_from_slice(&size.to_le_bytes());
    };
    write_dir_entry(
        &mut dir_sec[0..128],
        "Root Entry",
        5,
        root_start_sec,
        root_size,
    );
    for (idx, ent) in built.iter().take(3).enumerate() {
        let off = (idx + 1) * 128;
        write_dir_entry(
            &mut dir_sec[off..off + 128],
            &ent.name,
            2,
            ent.start,
            ent.size,
        );
    }

    let mut out = Vec::with_capacity((3 + reg_sectors.len()) * 512);
    out.extend_from_slice(&hdr);
    out.extend_from_slice(&fat_sec);
    out.extend_from_slice(&dir_sec);
    for s in reg_sectors {
        out.extend_from_slice(&s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfb_v3_reads_regular_fat_and_minifat_streams() {
        let small = b"small-minifat-payload-1234";
        let large = vec![0xABu8; 5_000];
        let cfb = build_test_cfb_v3(&[("SmallStream", small), ("LargeStream", &large)]);
        let archive = CfbArchive::parse(&cfb).expect("valid CFB v3 must parse");
        assert_eq!(archive.major_version(), 3);
        assert_eq!(
            archive.read_stream_by_name("smallstream").as_deref(),
            Some(&small[..])
        );
        assert_eq!(
            archive.read_stream_by_name("LARGESTREAM").as_deref(),
            Some(&large[..])
        );
    }

    #[test]
    fn cfb_cyclic_fat_chain_terminates_without_looping() {
        let large = vec![0x42u8; 4_500];
        let mut cfb = build_test_cfb_v3(&[("CONTENTS", &large)]);
        // Corrupt FAT sector (offset 512): make sector 2 point back to sector 2 (self-cycle).
        cfb[512 + 2 * 4..512 + 3 * 4].copy_from_slice(&2u32.to_le_bytes());
        let archive = CfbArchive::parse(&cfb).expect("archive parses with cycle guard");
        let got = archive.read_stream_by_name("CONTENTS").unwrap_or_default();
        assert_eq!(
            got.len(),
            512,
            "cycle guard must stop after visiting sector 2 once"
        );
    }

    #[test]
    fn cfb_v4_4096_sector_archive_parses_stream() {
        let payload = vec![0x5Au8; 6_000];
        let sec = 4096usize;
        let mut buf = vec![0u8; sec * 5]; // header + FAT(0) + Dir(1) + Data(2,3)
        buf[0..8].copy_from_slice(&CFB_MAGIC);
        buf[0x1A..0x1C].copy_from_slice(&4u16.to_le_bytes()); // v4
        buf[0x1C..0x1E].copy_from_slice(&0xFFFEu16.to_le_bytes());
        buf[0x1E..0x20].copy_from_slice(&12u16.to_le_bytes()); // 4096B
        buf[0x20..0x22].copy_from_slice(&6u16.to_le_bytes());
        buf[0x2C..0x30].copy_from_slice(&1u32.to_le_bytes());
        buf[0x30..0x34].copy_from_slice(&1u32.to_le_bytes());
        buf[0x38..0x3C].copy_from_slice(&4096u32.to_le_bytes());
        buf[0x3C..0x40].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
        buf[0x44..0x48].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
        buf[0x4C..0x50].copy_from_slice(&0u32.to_le_bytes());
        for i in 1..109 {
            buf[0x4C + i * 4..0x4C + (i + 1) * 4].copy_from_slice(&FREESECT.to_le_bytes());
        }
        // FAT at sec 0 (byte 4096): [FATSECT, ENDOFCHAIN, 3, ENDOFCHAIN]
        let fat_off = sec;
        buf[fat_off..fat_off + 4].copy_from_slice(&FATSECT.to_le_bytes());
        buf[fat_off + 4..fat_off + 8].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
        buf[fat_off + 8..fat_off + 12].copy_from_slice(&3u32.to_le_bytes());
        buf[fat_off + 12..fat_off + 16].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
        // Dir at sec 1 (byte 8192): Root + "CONTENTS"
        let dir_off = sec * 2;
        let root_name: Vec<u16> = "Root Entry\0".encode_utf16().collect();
        for (i, cu) in root_name.iter().enumerate() {
            buf[dir_off + i * 2..dir_off + (i + 1) * 2].copy_from_slice(&cu.to_le_bytes());
        }
        buf[dir_off + 0x40..dir_off + 0x42]
            .copy_from_slice(&((root_name.len() * 2) as u16).to_le_bytes());
        buf[dir_off + 0x42] = 5;
        let e1 = dir_off + 128;
        let c_name: Vec<u16> = "CONTENTS\0".encode_utf16().collect();
        for (i, cu) in c_name.iter().enumerate() {
            buf[e1 + i * 2..e1 + (i + 1) * 2].copy_from_slice(&cu.to_le_bytes());
        }
        buf[e1 + 0x40..e1 + 0x42].copy_from_slice(&((c_name.len() * 2) as u16).to_le_bytes());
        buf[e1 + 0x42] = 2;
        buf[e1 + 0x74..e1 + 0x78].copy_from_slice(&2u32.to_le_bytes());
        buf[e1 + 0x78..e1 + 0x80].copy_from_slice(&(payload.len() as u64).to_le_bytes());
        // Data at sec 2..4 (byte 12288..)
        buf[sec * 3..sec * 3 + payload.len()].copy_from_slice(&payload);

        let archive = CfbArchive::parse(&buf).expect("valid CFB v4 must parse");
        assert_eq!(archive.major_version(), 4);
        assert_eq!(
            archive.read_stream_by_name("CONTENTS").as_deref(),
            Some(&payload[..])
        );
    }
}
