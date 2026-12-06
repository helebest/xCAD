//! Cipher cursor, entity base header, property table/map, and intermediate headers
//! for architectural & MEP custom entity bitstreams.

use crate::aec::bitstream::{sanitize_f64, AecBitStreamReader, AecError};
use std::collections::BTreeMap;

/// Maximum supported sub-version for cipher decoding.
pub const MAX_CIPHER_SUB_VER: u8 = 19;
/// Maximum supported kernel version in `AecEntityHeader`.
pub const MAX_KERNEL_VER: u8 = 12;
const MAX_PROP_TABLE_ENTRIES: usize = 4_096;
const MAX_PROP_TABLE_DEPTH: usize = 8;
const MAX_PROP_MAP_SCAN_STEPS: usize = 256;
const MAX_PROP_MAP_ENTRIES: usize = 4_096;
const MAX_POLYCURVE_VERTS: usize = 16_384;
const MAX_PIPE_PORTS: usize = 1_024;
const MAX_PIPE_LINKS: usize = 4_096;

/// Cipher cursor governing obfuscated scalar reads (`sub_ver >= 16`)
/// and coordinate axis un-permutation (`sub_ver >= 17`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AecCipherCursor {
    pub sub_ver: u8,
    pub key_base: u16,
    pub key_xor: u16,
}

impl AecCipherCursor {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sub_ver: 0,
            key_base: 0,
            key_xor: 0,
        }
    }

    /// Reads `sub_ver` when `seg_ver >= min_ver_for_sub`; aborts on `sub_ver > 19`.
    pub fn init_sub_ver(
        &mut self,
        raw: &mut AecBitStreamReader<'_>,
        seg_ver: u16,
        min_ver_for_sub: u16,
    ) -> Result<(), AecError> {
        if seg_ver < min_ver_for_sub {
            self.sub_ver = 0;
            return Ok(());
        }
        let sv = raw.read_rc()?;
        if sv > MAX_CIPHER_SUB_VER {
            return Err(AecError::UnsupportedVersion(u16::from(sv)));
        }
        self.sub_ver = sv;
        Ok(())
    }

    /// Derives `(key_base, key_xor)` from `self.sub_ver` and the header `stamp` digits at indices `[4, 16, 30]`.
    pub fn init_key(&mut self, stamp: &str) {
        let chars: Vec<char> = stamp.chars().collect();
        let k: u16 = if self.sub_ver >= 17 && chars.len() > 35 {
            let d4 = chars[4].to_digit(10).unwrap_or(0);
            let d16 = chars[16].to_digit(10).unwrap_or(0);
            let d30 = chars[30].to_digit(10).unwrap_or(0);
            ((d4 * 100 + d16 * 10 + d30) & 0xFF) as u16
        } else {
            0
        };

        let (base, x) = derive_key_schedule(self.sub_ver, k);
        self.key_base = base;
        self.key_xor = x;
    }

    /// Convenience constructor: initializes `sub_ver` and derives keys from `stamp`.
    pub fn for_segment(
        raw: &mut AecBitStreamReader<'_>,
        seg_ver: u16,
        min_ver_for_sub: u16,
        stamp: &str,
    ) -> Result<Self, AecError> {
        let mut cur = Self::new();
        cur.init_sub_ver(raw, seg_ver, min_ver_for_sub)?;
        cur.init_key(stamp);
        Ok(cur)
    }

    /// Decodes a Base-26 + XOR obfuscated scalar string when `sub_ver >= 16`.
    pub fn read_enc_scalar_string(
        &self,
        raw: &mut AecBitStreamReader<'_>,
    ) -> Result<String, AecError> {
        let enc = raw.read_string()?;
        Ok(decode_enc_scalar_string(
            &enc,
            self.sub_ver,
            self.key_base,
            self.key_xor,
        ))
    }

    pub fn read_u8(&self, raw: &mut AecBitStreamReader<'_>) -> Result<u8, AecError> {
        if self.sub_ver >= 16 {
            let s = self.read_enc_scalar_string(raw)?;
            Ok(parse_leading_i64(&s).clamp(0, i64::from(u8::MAX)) as u8)
        } else {
            raw.read_rc()
        }
    }

    pub fn read_i8(&self, raw: &mut AecBitStreamReader<'_>) -> Result<i8, AecError> {
        if self.sub_ver >= 16 {
            let s = self.read_enc_scalar_string(raw)?;
            Ok(parse_leading_i64(&s).clamp(i64::from(i8::MIN), i64::from(i8::MAX)) as i8)
        } else {
            Ok(raw.read_rc()? as i8)
        }
    }

    pub fn read_u16(&self, raw: &mut AecBitStreamReader<'_>) -> Result<u16, AecError> {
        if self.sub_ver >= 16 {
            let s = self.read_enc_scalar_string(raw)?;
            Ok(parse_leading_i64(&s).clamp(0, i64::from(u16::MAX)) as u16)
        } else {
            raw.read_bs()
        }
    }

    pub fn read_i16(&self, raw: &mut AecBitStreamReader<'_>) -> Result<i16, AecError> {
        if self.sub_ver >= 16 {
            let s = self.read_enc_scalar_string(raw)?;
            Ok(parse_leading_i64(&s).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16)
        } else {
            Ok(raw.read_bs()? as i16)
        }
    }

    pub fn read_u32(&self, raw: &mut AecBitStreamReader<'_>) -> Result<u32, AecError> {
        if self.sub_ver >= 16 {
            let s = self.read_enc_scalar_string(raw)?;
            Ok(parse_leading_i64(&s).clamp(0, i64::from(u32::MAX)) as u32)
        } else {
            Ok(raw.read_bl()? as u32)
        }
    }

    pub fn read_i32(&self, raw: &mut AecBitStreamReader<'_>) -> Result<i32, AecError> {
        if self.sub_ver >= 16 {
            let s = self.read_enc_scalar_string(raw)?;
            Ok(parse_leading_i64(&s).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
        } else {
            raw.read_bl()
        }
    }

    pub fn read_bool(&self, raw: &mut AecBitStreamReader<'_>) -> Result<bool, AecError> {
        if self.sub_ver >= 16 {
            let s = self.read_enc_scalar_string(raw)?;
            Ok(parse_leading_i64(&s) != 0)
        } else {
            Ok(raw.read_bit()? != 0)
        }
    }

    pub fn read_u8_bool(&self, raw: &mut AecBitStreamReader<'_>) -> Result<bool, AecError> {
        if self.sub_ver >= 16 {
            let s = self.read_enc_scalar_string(raw)?;
            Ok(parse_leading_i64(&s) != 0)
        } else {
            Ok(raw.read_rc()? != 0)
        }
    }

    pub fn read_f64(&self, raw: &mut AecBitStreamReader<'_>) -> Result<f64, AecError> {
        if self.sub_ver >= 16 {
            let s = self.read_enc_scalar_string(raw)?;
            Ok(sanitize_f64(parse_leading_f64(&s)))
        } else {
            raw.read_bd()
        }
    }

    /// Reads a 2D point/vector (`2RD`) and un-permutes `(y, x) -> (x, y)` when `sub_ver >= 17`.
    pub fn read_point2d(&self, raw: &mut AecBitStreamReader<'_>) -> Result<[f64; 2], AecError> {
        let [w0, w1] = raw.read_2rd()?;
        if self.sub_ver >= 17 {
            Ok([w1, w0])
        } else {
            Ok([w0, w1])
        }
    }

    /// Reads a 2D vector (`2RD`) with `sub_ver >= 17` un-permutation.
    #[inline]
    pub fn read_vec2d(&self, raw: &mut AecBitStreamReader<'_>) -> Result<[f64; 2], AecError> {
        self.read_point2d(raw)
    }

    /// Reads a 3D point/vector/scale (`3BD`) and un-permutes `(y, z, x) -> (x, y, z)` when `sub_ver >= 17`.
    pub fn read_point3d(&self, raw: &mut AecBitStreamReader<'_>) -> Result<[f64; 3], AecError> {
        let [w0, w1, w2] = raw.read_3bd()?;
        if self.sub_ver >= 17 {
            Ok([w2, w0, w1])
        } else {
            Ok([w0, w1, w2])
        }
    }

    /// Reads a 3D vector (`3BD`) with `sub_ver >= 17` un-permutation.
    #[inline]
    pub fn read_vec3d(&self, raw: &mut AecBitStreamReader<'_>) -> Result<[f64; 3], AecError> {
        self.read_point3d(raw)
    }
}

/// 5-segment 14-row key derivation schedule (`sub_ver 0..=19`).
#[must_use]
pub const fn derive_key_schedule(sub_ver: u8, k: u16) -> (u16, u16) {
    match sub_ver {
        0..=15 => (0, 0),
        16 => (0x0041, 0x0528),
        17 => {
            if k <= 99 {
                (0x00DF, 0x09D2u16.wrapping_add(k))
            } else {
                (0x00C6, 0x09D2)
            }
        }
        18 => {
            if k < 5 {
                (
                    8u16.wrapping_mul(k).wrapping_add(0x76),
                    10u16.wrapping_mul(k).wrapping_add(0x72),
                )
            } else if k <= 9 {
                (
                    8u16.wrapping_mul(k).wrapping_add(0xDA),
                    11u16.wrapping_mul(k).wrapping_add(0x93),
                )
            } else if k <= 14 {
                (
                    8u16.wrapping_mul(k).wrapping_add(0x13E),
                    13u16.wrapping_mul(k).wrapping_add(0x13A),
                )
            } else if k <= 19 {
                (
                    8u16.wrapping_mul(k).wrapping_add(0x1A2),
                    15u16.wrapping_mul(k).wrapping_add(0x9D),
                )
            } else {
                (
                    3u16.wrapping_mul(k).wrapping_add(0x206),
                    18u16.wrapping_mul(k).wrapping_add(0xD6),
                )
            }
        }
        19 => {
            if k < 20 {
                (
                    5u16.wrapping_mul(k).wrapping_add(0xDA),
                    10u16.wrapping_mul(k).wrapping_add(0x68),
                )
            } else if k <= 39 {
                (
                    6u16.wrapping_mul(k.wrapping_add(0x67)),
                    11u16.wrapping_mul(k).wrapping_add(0x89),
                )
            } else if k <= 54 {
                (
                    7u16.wrapping_mul(k).wrapping_add(0x76),
                    13u16.wrapping_mul(k).wrapping_add(0x144),
                )
            } else if k <= 89 {
                (
                    8u16.wrapping_mul(k).wrapping_add(0xDA),
                    15u16.wrapping_mul(k).wrapping_add(0x9D),
                )
            } else {
                (
                    3u16.wrapping_mul(k.wrapping_add(0x6A)),
                    8u16.wrapping_mul(k).wrapping_add(0xDF),
                )
            }
        }
        _ => (0, 0),
    }
}

/// Decodes a Base-26 + XOR obfuscated scalar string using `(sub_ver, key_base, key_xor)`.
#[must_use]
pub fn decode_enc_scalar_string(enc: &str, sub_ver: u8, key_base: u16, key_xor: u16) -> String {
    let units: Vec<u16> = enc.encode_utf16().collect();
    let n_pairs = units.len() / 2;
    let xor_byte = (key_xor >> 8) & 0xFF;
    let mut decoded: Vec<u16> = Vec::with_capacity(n_pairs);
    for i in 0..n_pairs {
        let c0 = i32::from(units[2 * i]);
        let c1 = i32::from(units[2 * i + 1]);
        let raw = c0
            .wrapping_mul(26)
            .wrapping_add(c1)
            .wrapping_sub(27i32.wrapping_mul(i32::from(key_base)));
        let ch = (raw as u16) ^ xor_byte;
        decoded.push(ch);
    }
    if sub_ver >= 18 && !decoded.is_empty() {
        decoded.remove(0);
    }
    if sub_ver >= 17 {
        if !decoded.is_empty() {
            decoded.remove(0);
        }
        if decoded.len() > 1 {
            decoded.remove(1);
        }
    }
    String::from_utf16_lossy(&decoded)
}

/// Test helper: encodes a plaintext ASCII scalar string into Base-26 + XOR cipher form.
#[cfg(test)]
pub(crate) fn encode_enc_scalar_string(
    plain: &str,
    sub_ver: u8,
    key_base: u16,
    key_xor: u16,
) -> String {
    let mut units: Vec<u16> = plain.encode_utf16().collect();
    // Reverse the removal order:
    // Decode removes: [if >=18: idx 0], then [if >=17: idx 0, then new idx 1].
    if sub_ver >= 17 {
        if !units.is_empty() {
            units.insert(1, u16::from(b'X'));
        }
        units.insert(0, u16::from(b'Y'));
    }
    if sub_ver >= 18 {
        units.insert(0, u16::from(b'Z'));
    }
    let xor_byte = (key_xor >> 8) & 0xFF;
    let mut out_units = Vec::with_capacity(units.len() * 2);
    for ch in units {
        let v = u32::from(ch ^ xor_byte);
        let q = (v / 26) as u16;
        let r = (v % 26) as u16;
        out_units.push(key_base.wrapping_add(q));
        out_units.push(key_base.wrapping_add(r));
    }
    String::from_utf16_lossy(&out_units)
}

fn parse_leading_i64(s: &str) -> i64 {
    let trimmed = s.trim_start();
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() {
        return 0;
    }
    let mut end = 0usize;
    if bytes[0] == b'-' || bytes[0] == b'+' {
        end = 1;
    }
    let start_digits = end;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == start_digits {
        return 0;
    }
    trimmed[..end].parse::<i64>().unwrap_or(0)
}

fn parse_leading_f64(s: &str) -> f64 {
    let trimmed = s.trim_start();
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() {
        return 0.0;
    }
    let mut end = 0usize;
    if bytes[0] == b'-' || bytes[0] == b'+' {
        end = 1;
    }
    let mut has_digit = false;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        has_digit = true;
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'.' {
        end += 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            has_digit = true;
            end += 1;
        }
    }
    if !has_digit {
        return 0.0;
    }
    if end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
        let save = end;
        end += 1;
        if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
            end += 1;
        }
        let exp_start = end;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == exp_start {
            end = save;
        }
    }
    trimmed[..end].parse::<f64>().unwrap_or(0.0)
}

/// Typed value stored in [`AecPropertyTable`] or [`AecPropertyMap`].
#[derive(Clone, Debug, PartialEq)]
pub enum AecPropValue {
    Bool(bool),
    Int(i32),
    Float(f64),
    String(String),
    Point2d([f64; 2]),
    Point3d([f64; 3]),
    Handle(u64),
    Nested(BTreeMap<String, AecPropValue>),
}

/// 21-tag optional property table carried in `AecEntityHeader` (`kernel_ver > 4`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AecPropertyTable {
    pub entries: BTreeMap<String, AecPropValue>,
}

impl AecPropertyTable {
    pub fn read(raw: &mut AecBitStreamReader<'_>, depth: usize) -> Result<Self, AecError> {
        if depth > MAX_PROP_TABLE_DEPTH {
            return Err(AecError::RecursionLimit);
        }
        let count_i32 = raw.read_bl()?;
        if count_i32 < 0 {
            return Err(AecError::InvalidCount(0));
        }
        let count = count_i32 as usize;
        if count > MAX_PROP_TABLE_ENTRIES {
            return Err(AecError::InvalidCount(count));
        }
        let mut entries = BTreeMap::new();
        for _ in 0..count {
            let key = raw.read_string()?;
            let tag = raw.read_bs()?;
            if tag > 210 {
                return Err(AecError::InvalidPayload("property table tag > 210"));
            }
            let val = match tag {
                0 => AecPropValue::Bool(raw.read_bit()? != 0),
                1..=3 => AecPropValue::Int(i32::from(raw.read_rc()?)),
                4..=5 => AecPropValue::Int(i32::from(raw.read_bs()?)),
                6..=7 => AecPropValue::Int(raw.read_bl()?),
                100 => {
                    let nested = Self::read(raw, depth + 1)?;
                    AecPropValue::Nested(nested.entries)
                }
                101 => AecPropValue::String(raw.read_string()?),
                200 => AecPropValue::Float(raw.read_bd()?),
                201 | 203 => AecPropValue::Point2d(raw.read_2rd()?),
                202 | 204 | 205 => AecPropValue::Point3d(raw.read_3bd()?),
                206..=210 => AecPropValue::Handle(raw.pop_handle()),
                _ => {
                    return Err(AecError::InvalidPayload(
                        "unknown property table tag; cannot advance bitstream safely",
                    ))
                }
            };
            entries.insert(key, val);
        }
        Ok(Self { entries })
    }
}

/// Key-value property dictionary framed by `"TDBXDATAMAP_BLOCK_BEGIN_"` .. `"TDBXDATAMAP_BLOCK_END_"`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AecPropertyMap {
    pub entries: BTreeMap<String, AecPropValue>,
}

impl AecPropertyMap {
    /// Reads an `AecPropertyMap` block, normalizing keys by stripping optional `"$..."` type suffixes.
    pub fn read(raw: &mut AecBitStreamReader<'_>) -> Result<Self, AecError> {
        let mut found_begin = false;
        for _ in 0..MAX_PROP_MAP_SCAN_STEPS {
            let tok = raw.read_string()?;
            if tok == "TDBXDATAMAP_BLOCK_BEGIN_" {
                found_begin = true;
                break;
            }
            if tok == "TDBXDATAMAP_BLOCK_END_" {
                return Ok(Self::default());
            }
        }
        if !found_begin {
            return Err(AecError::InvalidPayload(
                "missing property map begin sentinel",
            ));
        }

        let mut entries = BTreeMap::new();
        for _ in 0..MAX_PROP_MAP_ENTRIES {
            let raw_key = raw.read_string()?;
            if raw_key == "TDBXDATAMAP_BLOCK_END_" {
                return Ok(Self { entries });
            }
            let key = raw_key
                .split_once('$')
                .map_or(raw_key.as_str(), |(prefix, _)| prefix)
                .to_string();
            let tag = raw.read_bl()?;
            let val = match tag {
                3 => AecPropValue::Int(raw.read_bl()?),
                5 => AecPropValue::Float(raw.read_bd()?),
                8 | 0x4009 => AecPropValue::String(raw.read_string()?),
                0x13 | 0x15 => AecPropValue::Handle(raw.pop_handle()),
                0x4005..=0x4008 => AecPropValue::Point3d(raw.read_3bd()?),
                _ => {
                    return Err(AecError::InvalidPayload(
                        "unknown property map tag; cannot advance bitstream safely",
                    ))
                }
            };
            entries.insert(key, val);
        }
        Err(AecError::InvalidCount(MAX_PROP_MAP_ENTRIES))
    }

    #[must_use]
    pub fn get_f64(&self, key: &str) -> Option<f64> {
        match self.entries.get(key)? {
            AecPropValue::Float(v) => Some(*v),
            AecPropValue::Int(v) => Some(f64::from(*v)),
            AecPropValue::String(s) => s.trim().parse::<f64>().ok().map(sanitize_f64),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_i32(&self, key: &str) -> Option<i32> {
        match self.entries.get(key)? {
            AecPropValue::Int(v) => Some(*v),
            AecPropValue::Float(v) => Some(*v as i32),
            AecPropValue::Bool(b) => Some(i32::from(*b)),
            AecPropValue::String(s) => s.trim().parse::<i32>().ok(),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_str(&self, key: &str) -> Option<&str> {
        match self.entries.get(key)? {
            AecPropValue::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_point3d(&self, key: &str) -> Option<[f64; 3]> {
        match self.entries.get(key)? {
            AecPropValue::Point3d(p) => Some(*p),
            AecPropValue::Point2d(p) => Some([p[0], p[1], 0.0]),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_handle(&self, key: &str) -> Option<u64> {
        match self.entries.get(key)? {
            AecPropValue::Handle(h) => Some(*h),
            _ => None,
        }
    }
}

/// Common base header shared by all architectural & MEP custom entities (except `BlockInsert`).
#[derive(Clone, Debug, PartialEq)]
pub struct AecEntityHeader {
    pub kernel_ver: u8,
    pub stamp: String,
    pub unit_scale: f64,
    pub base_elev: f64,
    pub assoc_handles_1: Vec<u64>,
    pub assoc_handles_2: Vec<u64>,
    pub prop_table: AecPropertyTable,
    pub prop_map: AecPropertyMap,
    pub category: String,
    pub ext_flags: u8,
}

impl Default for AecEntityHeader {
    fn default() -> Self {
        Self {
            kernel_ver: 1,
            stamp: String::new(),
            unit_scale: 100.0,
            base_elev: 0.0,
            assoc_handles_1: Vec::new(),
            assoc_handles_2: Vec::new(),
            prop_table: AecPropertyTable::default(),
            prop_map: AecPropertyMap::default(),
            category: String::new(),
            ext_flags: 0,
        }
    }
}

impl AecEntityHeader {
    /// Parses `AecEntityHeader` from `raw`, enforcing `1 <= kernel_ver <= 12`.
    pub fn read(raw: &mut AecBitStreamReader<'_>) -> Result<Self, AecError> {
        let kernel_ver = raw.read_rc()?;
        if kernel_ver == 0 || kernel_ver > MAX_KERNEL_VER {
            return Err(AecError::UnsupportedVersion(u16::from(kernel_ver)));
        }
        let mut cur = AecCipherCursor::new();
        if kernel_ver >= 9 {
            cur.init_sub_ver(raw, u16::from(kernel_ver), 9)?;
            cur.init_key("");
        }
        let stamp = if kernel_ver >= 10 {
            let s = raw.read_string()?;
            cur.init_key(&s);
            s
        } else {
            String::new()
        };

        let raw_scale = if kernel_ver > 1 {
            cur.read_f64(raw)?
        } else {
            100.0
        };
        let unit_scale = if raw_scale > 1.0e-6 { raw_scale } else { 100.0 };

        let base_elev = if kernel_ver > 2 {
            cur.read_f64(raw)?
        } else {
            0.0
        };

        let mut assoc_handles_1 = Vec::new();
        let mut assoc_handles_2 = Vec::new();
        if kernel_ver > 3 {
            let assoc_mask = cur.read_u8(raw)?;
            if (assoc_mask & 1) != 0 {
                let mut n1 = i32::from(cur.read_u8(raw)?);
                if kernel_ver > 6 {
                    n1 -= 5;
                }
                let count = n1.max(0) as usize;
                assoc_handles_1.reserve(count);
                for _ in 0..count {
                    assoc_handles_1.push(raw.pop_handle());
                }
            }
            if (assoc_mask & 2) != 0 {
                let mut n2 = i32::from(cur.read_u8(raw)?);
                if kernel_ver > 6 {
                    n2 -= 3;
                }
                let count = n2.max(0) as usize;
                assoc_handles_2.reserve(count);
                for _ in 0..count {
                    assoc_handles_2.push(raw.pop_handle());
                }
            }
        }

        let prop_table = if kernel_ver > 4 {
            AecPropertyTable::read(raw, 0)?
        } else {
            AecPropertyTable::default()
        };

        let prop_map = if kernel_ver > 5 {
            AecPropertyMap::read(raw)?
        } else {
            AecPropertyMap::default()
        };

        let category = if kernel_ver >= 8 {
            raw.read_string()?
        } else {
            String::new()
        };

        let ext_flags = if kernel_ver > 9 { cur.read_u8(raw)? } else { 0 };

        Ok(Self {
            kernel_ver,
            stamp,
            unit_scale,
            base_elev,
            assoc_handles_1,
            assoc_handles_2,
            prop_table,
            prop_map,
            category,
            ext_flags,
        })
    }

    /// Paper-to-model scale factor (`unit_scale / 100.0` when `unit_scale` is architectural 1:S, or direct `unit_scale`).
    /// Wait: in architectural coordinates, `unit_scale` (e.g. `100.0` for 1:100) multiplies millimeter paper sizes directly (`3.0 mm * 100 = 300 model mm`).
    #[inline]
    #[must_use]
    pub const fn paper_scale(&self) -> f64 {
        self.unit_scale
    }
}

/// Intermediate header 1: `AecPolyPathHeader`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AecPolyPathHeader {
    pub ver: u8,
    pub boundary_id: u64,
}

impl AecPolyPathHeader {
    pub fn read(raw: &mut AecBitStreamReader<'_>, stamp: &str) -> Result<Self, AecError> {
        let ver = raw.read_rc()?;
        if ver > 3 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let _cur = AecCipherCursor::for_segment(raw, u16::from(ver), 3, stamp)?;
        let boundary_id = raw.pop_handle();
        Ok(Self { ver, boundary_id })
    }
}

/// Intermediate header 2: `AecPolyCurveHeader`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AecPolyCurveHeader {
    pub ver: u8,
    pub style_id: u64,
    pub vertices: Vec<([f64; 3], f64)>,
    pub is_closed: bool,
    pub normal: [f64; 3],
}

impl AecPolyCurveHeader {
    pub fn read(raw: &mut AecBitStreamReader<'_>, stamp: &str) -> Result<Self, AecError> {
        let ver = raw.read_rc()?;
        if ver > 1 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 1, stamp)?;
        let style_id = raw.pop_handle();
        let n = usize::from(cur.read_u16(raw)?);
        if n > MAX_POLYCURVE_VERTS {
            return Err(AecError::InvalidCount(n));
        }
        // Minimum wire bits per vertex (4 BDs = 8 bits minimum when unencrypted).
        let Some(min_bits) = n.checked_mul(8) else {
            return Err(AecError::InvalidCount(n));
        };
        if min_bits > raw.remaining_bits() {
            return Err(AecError::UnexpectedEof);
        }
        let mut vertices = Vec::with_capacity(n);
        for _ in 0..n {
            let pt = cur.read_point3d(raw)?;
            let bulge = cur.read_f64(raw)?;
            vertices.push((pt, bulge));
        }
        let is_closed = cur.read_bool(raw)?;
        let normal = cur.read_vec3d(raw)?;
        Ok(Self {
            ver,
            style_id,
            vertices,
            is_closed,
            normal,
        })
    }
}

/// Intermediate header 3: `AecSymbWithTextHeader`.
#[derive(Clone, Debug, PartialEq)]
pub struct AecSymbWithTextHeader {
    pub ver: u8,
    pub text_style_id: u64,
    pub text_height: f64,
    pub width_factor: f64,
    pub sub_style_id: u64,
    pub text_color: u16,
}

impl Default for AecSymbWithTextHeader {
    fn default() -> Self {
        Self {
            ver: 1,
            text_style_id: 0,
            text_height: 3.5,
            width_factor: 0.7,
            sub_style_id: 0,
            text_color: 256,
        }
    }
}

impl AecSymbWithTextHeader {
    pub fn read(raw: &mut AecBitStreamReader<'_>, stamp: &str) -> Result<Self, AecError> {
        let ver = raw.read_rc()?;
        if ver > 4 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 4, stamp)?;
        let text_style_id = raw.pop_handle();
        let raw_h = cur.read_f64(raw)?;
        let text_height = if raw_h > 1.0e-6 { raw_h } else { 3.5 };
        let (width_factor, sub_style_id) = if ver > 1 {
            let wf = cur.read_f64(raw)?;
            let sub_id = raw.pop_handle();
            (if wf > 1.0e-6 { wf } else { 0.0 }, sub_id)
        } else {
            (0.0, 0)
        };
        let text_color = if ver > 2 { cur.read_u16(raw)? } else { 256 };
        Ok(Self {
            ver,
            text_style_id,
            text_height,
            width_factor,
            sub_style_id,
            text_color,
        })
    }
}

/// Intermediate header 4: `AecStairHeader`.
#[derive(Clone, Debug, PartialEq)]
pub struct AecStairHeader {
    pub ver: u8,
    pub flags: u16,
    pub height: f64,
    pub steps: u8,
    pub tread_w: f64,
    pub rail_h: f64,
}

impl Default for AecStairHeader {
    fn default() -> Self {
        Self {
            ver: 1,
            flags: 0,
            height: 3000.0,
            steps: 10,
            tread_w: 280.0,
            rail_h: 900.0,
        }
    }
}

impl AecStairHeader {
    pub fn read(raw: &mut AecBitStreamReader<'_>, stamp: &str) -> Result<Self, AecError> {
        let ver = raw.read_rc()?;
        if ver > 4 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 4, stamp)?;
        let flags = cur.read_u16(raw)?;
        let height = cur.read_f64(raw)?;
        let steps = cur.read_u8(raw)?;
        let (tread_w, rail_h) = if ver >= 2 {
            (cur.read_f64(raw)?, cur.read_f64(raw)?)
        } else {
            (280.0, 900.0)
        };
        if ver >= 3 {
            let _ = cur.read_u32(raw)?;
            let _ = cur.read_f64(raw)?;
            let _ = cur.read_f64(raw)?;
            let _ = cur.read_f64(raw)?;
            let _ = raw.pop_handle();
            let _ = raw.pop_handle();
        }
        Ok(Self {
            ver,
            flags,
            height,
            steps,
            tread_w,
            rail_h,
        })
    }
}

/// Intermediate header 5: `AecInterfacesHeader`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AecInterfacesHeader {
    pub ver: u16,
    pub handles: [u64; 2],
    pub flag_i8: i8,
    pub flag_i16: i16,
}

impl AecInterfacesHeader {
    pub fn read(raw: &mut AecBitStreamReader<'_>, stamp: &str) -> Result<Self, AecError> {
        let ver = raw.read_bs()?;
        if ver > 3 {
            return Err(AecError::UnsupportedVersion(ver));
        }
        let cur = AecCipherCursor::for_segment(raw, ver, 2, stamp)?;
        let h0 = raw.pop_handle();
        let h1 = raw.pop_handle();
        let (flag_i8, flag_i16) = if ver > 2 {
            (cur.read_i8(raw)?, cur.read_i16(raw)?)
        } else {
            (0, 0)
        };
        Ok(Self {
            ver,
            handles: [h0, h1],
            flag_i8,
            flag_i16,
        })
    }
}

/// Intermediate header 6: `AecPipeBaseHeader`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AecPipeBaseHeader {
    pub interfaces: AecInterfacesHeader,
    pub ver: u16,
    pub extra_prop_map: AecPropertyMap,
    pub link_handles: Vec<u64>,
    pub pt_start: Option<[f64; 3]>,
    pub pt_end: Option<[f64; 3]>,
    pub normal: [f64; 3],
}

impl AecPipeBaseHeader {
    pub fn read(
        raw: &mut AecBitStreamReader<'_>,
        header: &AecEntityHeader,
    ) -> Result<Self, AecError> {
        let interfaces = AecInterfacesHeader::read(raw, &header.stamp)?;
        let ver = raw.read_bs()?;
        if ver > 4 {
            return Err(AecError::UnsupportedVersion(ver));
        }
        let cur = AecCipherCursor::for_segment(raw, ver, 3, &header.stamp)?;
        let extra_prop_map = if ver == 1 && header.kernel_ver <= 5 {
            AecPropertyMap::read(raw)?
        } else {
            AecPropertyMap::default()
        };
        let n_ports_i32 = cur.read_i32(raw)?;
        if n_ports_i32 < 0 || (n_ports_i32 as usize) > MAX_PIPE_PORTS {
            return Err(AecError::InvalidCount(n_ports_i32.max(0) as usize));
        }
        for _ in 0..(n_ports_i32 as usize) {
            let _port_h = raw.pop_handle();
            let sub_n = raw.read_bl()?;
            if sub_n < 0 || (sub_n as usize) > MAX_PIPE_PORTS {
                return Err(AecError::InvalidCount(sub_n.max(0) as usize));
            }
            for _ in 0..(sub_n as usize) {
                let _ = raw.read_3bd()?;
            }
        }
        let n_links_i32 = cur.read_i32(raw)?;
        if n_links_i32 < 0 || (n_links_i32 as usize) > MAX_PIPE_LINKS {
            return Err(AecError::InvalidCount(n_links_i32.max(0) as usize));
        }
        let mut link_handles = Vec::with_capacity(n_links_i32 as usize);
        for _ in 0..(n_links_i32 as usize) {
            link_handles.push(raw.pop_handle());
        }
        let (pt_start, pt_end, normal) = if ver > 3 {
            let ps = cur.read_point3d(raw)?;
            let pe = cur.read_point3d(raw)?;
            let norm = cur.read_vec3d(raw)?;
            let _ = cur.read_f64(raw)?;
            let _ = cur.read_u16(raw)?;
            (Some(ps), Some(pe), norm)
        } else {
            (None, None, [0.0, 0.0, 1.0])
        };

        Ok(Self {
            interfaces,
            ver,
            extra_prop_map,
            link_handles,
            pt_start,
            pt_end,
            normal,
        })
    }
}

/// Intermediate header 7: `AecFittingBaseHeader`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AecFittingBaseHeader {
    pub interfaces: AecInterfacesHeader,
    pub ver: u16,
    pub fitting_handle: u64,
    pub extra_prop_map: AecPropertyMap,
}

impl AecFittingBaseHeader {
    pub fn read(
        raw: &mut AecBitStreamReader<'_>,
        header: &AecEntityHeader,
    ) -> Result<Self, AecError> {
        let interfaces = AecInterfacesHeader::read(raw, &header.stamp)?;
        let ver = raw.read_bs()?;
        if ver > 3 {
            return Err(AecError::UnsupportedVersion(ver));
        }
        let _cur = AecCipherCursor::for_segment(raw, ver, 3, &header.stamp)?;
        let fitting_handle = raw.pop_handle();
        let extra_prop_map = if ver < 2 && header.kernel_ver <= 5 {
            AecPropertyMap::read(raw)?
        } else {
            AecPropertyMap::default()
        };
        Ok(Self {
            interfaces,
            ver,
            fitting_handle,
            extra_prop_map,
        })
    }
}

/// Intermediate header 8: `AecPipeProtoHeader`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AecPipeProtoHeader {
    pub ver: u8,
    pub start_pt: [f64; 3],
    pub end_pt: [f64; 3],
    pub bulge: f64,
    pub sys_code: String,
    pub linked_1: Vec<u64>,
    pub linked_2: Vec<u64>,
}

impl AecPipeProtoHeader {
    pub fn read(raw: &mut AecBitStreamReader<'_>, stamp: &str) -> Result<Self, AecError> {
        let ver = raw.read_rc()?;
        if ver > 2 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 2, stamp)?;
        let _ = cur.read_u8(raw)?;
        let _ = cur.read_u8(raw)?;
        let _ = cur.read_u8(raw)?;
        let start_pt = cur.read_point3d(raw)?;
        let end_pt = cur.read_point3d(raw)?;
        let bulge = cur.read_f64(raw)?;
        let sys_code = raw.read_string()?;
        let _ = raw.pop_handle();
        let _ = cur.read_u8(raw)?;
        let _ = raw.pop_handle();
        let _ = cur.read_u8(raw)?;
        let n1 = usize::from(cur.read_u8(raw)?);
        let mut linked_1 = Vec::with_capacity(n1);
        for _ in 0..n1 {
            linked_1.push(raw.pop_handle());
        }
        let _ = cur.read_i8(raw)?;
        let n2 = usize::from(cur.read_u8(raw)?);
        let mut linked_2 = Vec::with_capacity(n2);
        for _ in 0..n2 {
            linked_2.push(raw.pop_handle());
        }
        let _ = raw.pop_handle();
        let _ = raw.pop_handle();
        let _ = cur.read_f64(raw)?;
        let _ = cur.read_point3d(raw)?;
        let _ = cur.read_bool(raw)?;
        Ok(Self {
            ver,
            start_pt,
            end_pt,
            bulge,
            sys_code,
            linked_1,
            linked_2,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aec::bitstream::AecBitStreamWriter;

    #[test]
    fn cipher_key_schedule_scalar_roundtrip_and_axis_unpermutation() {
        // Test all 5 sub_ver segments (16, 17, 18, 19) and key schedule rows.
        assert_eq!(derive_key_schedule(15, 50), (0, 0));
        assert_eq!(derive_key_schedule(16, 50), (0x0041, 0x0528));
        assert_eq!(derive_key_schedule(17, 42), (0x00DF, 0x09D2 + 42));
        assert_eq!(derive_key_schedule(17, 120), (0x00C6, 0x09D2));
        assert_eq!(derive_key_schedule(18, 3), (8 * 3 + 0x76, 10 * 3 + 0x72));
        assert_eq!(derive_key_schedule(18, 7), (8 * 7 + 0xDA, 11 * 7 + 0x93));
        assert_eq!(
            derive_key_schedule(18, 12),
            (8 * 12 + 0x13E, 13 * 12 + 0x13A)
        );
        assert_eq!(
            derive_key_schedule(18, 17),
            (8 * 17 + 0x1A2, 15 * 17 + 0x9D)
        );
        assert_eq!(
            derive_key_schedule(18, 25),
            (3 * 25 + 0x206, 18 * 25 + 0xD6)
        );
        assert_eq!(derive_key_schedule(19, 10), (5 * 10 + 0xDA, 10 * 10 + 0x68));
        assert_eq!(
            derive_key_schedule(19, 30),
            (6 * (30 + 0x67), 11 * 30 + 0x89)
        );
        assert_eq!(
            derive_key_schedule(19, 45),
            (7 * 45 + 0x76, 13 * 45 + 0x144)
        );
        assert_eq!(derive_key_schedule(19, 70), (8 * 70 + 0xDA, 15 * 70 + 0x9D));
        assert_eq!(
            derive_key_schedule(19, 95),
            (3 * (95 + 0x6A), 8 * 95 + 0xDF)
        );

        // Stamp with digits at indices 4 ('0'), 16 ('4'), 30 ('2') -> k = 42, len > 35.
        let mut stamp_chars = vec!['a'; 40];
        stamp_chars[4] = '0';
        stamp_chars[16] = '4';
        stamp_chars[30] = '2';
        let stamp: String = stamp_chars.into_iter().collect();

        for sub_ver in [16u8, 17, 18, 19] {
            let mut cur = AecCipherCursor::new();
            cur.sub_ver = sub_ver;
            cur.init_key(&stamp);

            let mut w = AecBitStreamWriter::new(29, "ANSI_1252");
            let enc_f64 = encode_enc_scalar_string("-123.75", sub_ver, cur.key_base, cur.key_xor);
            let enc_u16 = encode_enc_scalar_string("420", sub_ver, cur.key_base, cur.key_xor);
            w.write_string(&enc_f64);
            w.write_string(&enc_u16);
            // 2D point: wire (y=20, x=10) when sub_ver >= 17, else (x=10, y=20)
            if sub_ver >= 17 {
                w.write_2rd([20.0, 10.0]);
                // 3D point: wire (y=2, z=3, x=1) -> un-permuted [1, 2, 3]
                w.write_3bd([2.0, 3.0, 1.0]);
            } else {
                w.write_2rd([10.0, 20.0]);
                w.write_3bd([1.0, 2.0, 3.0]);
            }

            let ent = w.finish("TEST");
            let mut r = AecBitStreamReader::from_custom_entity(&ent, "ANSI_1252");
            assert!((cur.read_f64(&mut r).unwrap() + 123.75).abs() < 1e-12);
            assert_eq!(cur.read_u16(&mut r).unwrap(), 420);
            assert_eq!(cur.read_point2d(&mut r).unwrap(), [10.0, 20.0]);
            assert_eq!(cur.read_point3d(&mut r).unwrap(), [1.0, 2.0, 3.0]);
        }

        // sub_ver > 19 MUST fail with UnsupportedVersion.
        let mut w_bad = AecBitStreamWriter::new(29, "ANSI_1252");
        w_bad.write_rc(20);
        let ent_bad = w_bad.finish("TEST");
        let mut r_bad = AecBitStreamReader::from_custom_entity(&ent_bad, "ANSI_1252");
        let mut cur = AecCipherCursor::new();
        assert_eq!(
            cur.init_sub_ver(&mut r_bad, 10, 9),
            Err(AecError::UnsupportedVersion(20))
        );
    }

    #[test]
    fn entity_header_parses_assoc_offsets_prop_table_and_stripped_prop_map() {
        let mut stamp_chars = vec!['x'; 40];
        stamp_chars[4] = '0';
        stamp_chars[16] = '1';
        stamp_chars[30] = '5';
        let stamp: String = stamp_chars.into_iter().collect();

        // kernel_ver = 10, sub_ver = 18 -> k = 15
        let (kb, kx) = derive_key_schedule(18, 15);
        let mut w = AecBitStreamWriter::new(29, "ANSI_1252");
        w.write_rc(10); // kernel_ver
        w.write_rc(18); // sub_ver
        w.write_string(&stamp);
        // unit_scale = 50.0, base_elev = 300.0
        w.write_string(&encode_enc_scalar_string("50.0", 18, kb, kx));
        w.write_string(&encode_enc_scalar_string("300.0", 18, kb, kx));
        // assoc_mask = 3 (both groups): n1 = 7 (-5 => 2 handles), n2 = 4 (-3 => 1 handle)
        w.write_string(&encode_enc_scalar_string("3", 18, kb, kx));
        w.write_string(&encode_enc_scalar_string("7", 18, kb, kx));
        w.write_string(&encode_enc_scalar_string("4", 18, kb, kx));
        w.push_handle(0x11);
        w.push_handle(0x12);
        w.push_handle(0x21);
        // Property table: 2 entries (tag 200 float, tag 101 string)
        w.write_bl(2);
        w.write_string("Thickness");
        w.write_bs(200);
        w.write_bd(240.0);
        w.write_string("Kind");
        w.write_bs(101);
        w.write_string("Brick");
        // Property map with "$..." suffix stripping
        w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
        w.write_string("Start$point3d");
        w.write_bl(0x4005);
        w.write_3bd([100.0, 200.0, 3500.0]);
        w.write_string("B$double");
        w.write_bl(5);
        w.write_bd(600.0);
        w.write_string("TDBXDATAMAP_BLOCK_END_");
        // category (kernel_ver >= 8) & ext_flags (kernel_ver > 9)
        w.write_string("ARCH");
        w.write_string(&encode_enc_scalar_string("7", 18, kb, kx));

        let ent = w.finish("TEST");
        let mut r = AecBitStreamReader::from_custom_entity(&ent, "ANSI_1252");
        let hdr = AecEntityHeader::read(&mut r).expect("header must decode");
        assert_eq!(hdr.kernel_ver, 10);
        assert!((hdr.unit_scale - 50.0).abs() < 1e-12);
        assert!((hdr.base_elev - 300.0).abs() < 1e-12);
        assert_eq!(hdr.assoc_handles_1, vec![0x11, 0x12]);
        assert_eq!(hdr.assoc_handles_2, vec![0x21]);
        assert_eq!(
            hdr.prop_table.entries.get("Thickness"),
            Some(&AecPropValue::Float(240.0))
        );
        assert_eq!(
            hdr.prop_map.get_point3d("Start"),
            Some([100.0, 200.0, 3500.0])
        );
        assert_eq!(hdr.prop_map.get_f64("B"), Some(600.0));
        assert_eq!(hdr.category, "ARCH");
        assert_eq!(hdr.ext_flags, 7);
    }

    #[test]
    fn unknown_property_table_and_map_tags_error_cleanly() {
        // 1. Unknown property table tag (99) -> Err
        let mut w_tbl = AecBitStreamWriter::new(23, "ANSI_1252");
        w_tbl.write_bl(1);
        w_tbl.write_string("BadProp");
        w_tbl.write_bs(99);
        let ent_tbl = w_tbl.finish("TEST");
        let mut r_tbl = AecBitStreamReader::from_custom_entity(&ent_tbl, "ANSI_1252");
        assert!(matches!(
            AecPropertyTable::read(&mut r_tbl, 0),
            Err(AecError::InvalidPayload(_))
        ));

        // 2. Unknown property map tag (0x9999) -> Err
        let mut w_map = AecBitStreamWriter::new(23, "ANSI_1252");
        w_map.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
        w_map.write_string("UnknownKey$custom");
        w_map.write_bl(0x9999);
        w_map.write_string("TDBXDATAMAP_BLOCK_END_");
        let ent_map = w_map.finish("TEST");
        let mut r_map = AecBitStreamReader::from_custom_entity(&ent_map, "ANSI_1252");
        assert!(matches!(
            AecPropertyMap::read(&mut r_map),
            Err(AecError::InvalidPayload(_))
        ));
    }
}
