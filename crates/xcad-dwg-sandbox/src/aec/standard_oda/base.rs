//! Non-obfuscated standard ODA bitstream reader, 3-stream remainder diagnostics,
//! `PropertyMap`, `EntityBase`, and shared intermediate base headers.

#![forbid(unsafe_code)]

use crate::aec::bitstream::{sanitize_f64_bits, AecError, MAX_CURVE_LOOP_VERTS, MAX_STRING_UNITS};
use crate::dxf::encoding_from_dwgcodepage;
use crate::ir::{CadCustomEntity, CadEntity};
use encoding_rs::Encoding;
use std::collections::BTreeMap;

/// Maximum recursion depth for nested `PropertyMap` entries.
pub const MAX_PROP_DEPTH: usize = 8;
/// Maximum property entries allowed in a single `PropertyMap`.
pub const MAX_PROP_COUNT: usize = 4_096;
/// Maximum handle slots allowed in a single `IdArray`.
pub const MAX_ID_ARRAY: usize = 65_536;
/// Maximum connectors allowed in a `PipeConnectorArray`.
pub const MAX_PIPE_CONNECTORS: usize = 1_024;
/// Maximum skin layers allowed in a `WallBase`.
pub const MAX_WALL_SKINS: usize = 256;

/// Three-stream unread remainder counters for verifying exact bit-level consumption.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StandardStreamRemainders {
    pub data_bits_left: usize,
    pub str_bits_left: usize,
    pub handles_left: usize,
}

impl StandardStreamRemainders {
    /// Returns `true` when both the primary data stream and string sub-stream are fully consumed.
    #[inline]
    #[must_use]
    pub const fn is_zero_bit_remainder(&self) -> bool {
        self.data_bits_left == 0 && self.str_bits_left == 0
    }
}

/// Snapshot of [`StandardOdaReader`] cursor state for transactional optional-tail probing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StandardReaderSnapshot {
    pub bit_pos: usize,
    pub str_pos: usize,
    pub handle_idx: usize,
}

/// Outcome of parametric standard ODA decoding for a single entity.
#[derive(Clone, Debug)]
pub enum StandardDecodeOutcome {
    /// Successfully decoded into one or more normalized `CadEntity` primitives.
    Handled(Vec<CadEntity>),
    /// Class/state is non-graphical or intentionally empty by specification (`0` primitives).
    EmptyBySpec,
    /// Class is not yet implemented or payload is degenerate/unparseable (`0` primitives).
    Unhandled,
}

/// Bounds-checked MSB-first non-obfuscated standard ODA bitstream reader with exact R2007+
/// three-stream boundary tracking.
pub struct StandardOdaReader<'a> {
    buf: &'a [u8],
    bit_pos: usize,
    data_end_bit: usize,
    dwg_version_code: u16,
    codepage_enc: &'static Encoding,
    has_string_stream: bool,
    str_pos: usize,
    str_end_bit: usize,
    linked_handles: &'a [u64],
    handle_idx: usize,
}

impl<'a> StandardOdaReader<'a> {
    /// Creates a new reader from raw bitstream slices and R2007+ string sub-stream bounds.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        buf: &'a [u8],
        num_entity_bits: usize,
        dwg_version_code: u16,
        codepage: &str,
        has_string_stream: bool,
        str_start_bit: usize,
        str_end_bit: usize,
        linked_handles: &'a [u64],
    ) -> Self {
        let max_bits = buf.len().saturating_mul(8);
        let entity_total_bits = if num_entity_bits == 0 {
            max_bits
        } else {
            num_entity_bits.min(max_bits)
        };
        let clamped_end = str_end_bit.min(entity_total_bits);
        let clamped_start = str_start_bit.min(clamped_end);
        let active_str_stream = has_string_stream && clamped_start < clamped_end;

        // R2007+ (`dwg_version_code >= 27`) exact primary stream boundary:
        // - `has_string_stream == true`: data ends at `str_start_bit`.
        // - `has_string_stream == false`: trailing `has_strings = 0` sentinel bit sits at
        //   `entity_total_bits - 1`, so primary data ends at `entity_total_bits - 1`.
        let data_end_bit = if dwg_version_code >= 27 {
            if active_str_stream {
                clamped_start
            } else if num_entity_bits > 0 {
                entity_total_bits.saturating_sub(1)
            } else {
                entity_total_bits
            }
        } else {
            entity_total_bits
        };

        let (str_pos, str_end) = if active_str_stream {
            (clamped_start, clamped_end)
        } else {
            (0, 0)
        };

        Self {
            buf,
            bit_pos: 0,
            data_end_bit,
            dwg_version_code,
            codepage_enc: encoding_from_dwgcodepage(codepage),
            has_string_stream: active_str_stream,
            str_pos,
            str_end_bit: str_end,
            linked_handles,
            handle_idx: 0,
        }
    }

    /// Creates a reader directly from a [`CadCustomEntity`] and document codepage.
    #[must_use]
    pub fn from_custom_entity(custom: &'a CadCustomEntity, codepage: &str) -> Self {
        Self::new(
            &custom.entity_bits,
            custom.num_entity_bits as usize,
            custom.dwg_version_code,
            codepage,
            custom.has_string_stream,
            custom.str_start_bit as usize,
            custom.str_end_bit as usize,
            &custom.linked_handles,
        )
    }

    #[inline]
    #[must_use]
    pub const fn snapshot(&self) -> StandardReaderSnapshot {
        StandardReaderSnapshot {
            bit_pos: self.bit_pos,
            str_pos: self.str_pos,
            handle_idx: self.handle_idx,
        }
    }

    #[inline]
    pub fn restore(&mut self, snap: StandardReaderSnapshot) {
        self.bit_pos = snap.bit_pos.min(self.data_end_bit);
        self.str_pos = snap.str_pos.min(self.str_end_bit);
        self.handle_idx = snap.handle_idx.min(self.linked_handles.len());
    }

    #[inline]
    #[must_use]
    pub const fn dwg_version_code(&self) -> u16 {
        self.dwg_version_code
    }

    #[inline]
    #[must_use]
    pub const fn data_bits_left(&self) -> usize {
        self.data_end_bit.saturating_sub(self.bit_pos)
    }

    #[inline]
    #[must_use]
    pub const fn str_bits_left(&self) -> usize {
        self.str_end_bit.saturating_sub(self.str_pos)
    }

    #[inline]
    #[must_use]
    pub const fn handles_left(&self) -> usize {
        self.linked_handles.len().saturating_sub(self.handle_idx)
    }

    /// Returns the unread remainder across all three logical channels.
    #[inline]
    #[must_use]
    pub const fn remainders(&self) -> StandardStreamRemainders {
        StandardStreamRemainders {
            data_bits_left: self.data_bits_left(),
            str_bits_left: self.str_bits_left(),
            handles_left: self.handles_left(),
        }
    }

    #[inline]
    fn read_bit_from(buf: &[u8], pos: &mut usize, end: usize) -> Result<u8, AecError> {
        if *pos >= end {
            return Err(AecError::UnexpectedEof);
        }
        let byte_idx = *pos >> 3;
        let shift = 7 - (*pos & 7);
        let bit = (buf[byte_idx] >> shift) & 1;
        *pos += 1;
        Ok(bit)
    }

    fn read_bits_from(buf: &[u8], pos: &mut usize, end: usize, n: usize) -> Result<u32, AecError> {
        if n > 32 {
            return Err(AecError::InvalidCount(n));
        }
        let Some(next) = pos.checked_add(n) else {
            return Err(AecError::UnexpectedEof);
        };
        if next > end {
            return Err(AecError::UnexpectedEof);
        }
        let mut val = 0u32;
        for _ in 0..n {
            let b = Self::read_bit_from(buf, pos, end)?;
            val = (val << 1) | u32::from(b);
        }
        Ok(val)
    }

    #[inline]
    fn read_rc_from(buf: &[u8], pos: &mut usize, end: usize) -> Result<u8, AecError> {
        Ok(Self::read_bits_from(buf, pos, end, 8)? as u8)
    }

    #[inline]
    fn read_rs_from(buf: &[u8], pos: &mut usize, end: usize) -> Result<u16, AecError> {
        let lo = Self::read_rc_from(buf, pos, end)?;
        let hi = Self::read_rc_from(buf, pos, end)?;
        Ok(u16::from_le_bytes([lo, hi]))
    }

    fn read_bs_from(buf: &[u8], pos: &mut usize, end: usize) -> Result<u16, AecError> {
        match Self::read_bits_from(buf, pos, end, 2)? {
            0 => Self::read_rs_from(buf, pos, end),
            1 => Ok(u16::from(Self::read_rc_from(buf, pos, end)?)),
            2 => Ok(0),
            3 => Ok(256),
            _ => unreachable!(),
        }
    }

    /// Reads 1-bit boolean (`B`).
    #[inline]
    pub fn read_b(&mut self) -> Result<bool, AecError> {
        Ok(Self::read_bit_from(self.buf, &mut self.bit_pos, self.data_end_bit)? != 0)
    }

    /// Reads 1 raw unsigned byte (`RC`).
    #[inline]
    pub fn read_rc(&mut self) -> Result<u8, AecError> {
        Self::read_rc_from(self.buf, &mut self.bit_pos, self.data_end_bit)
    }

    /// Reads 1 raw signed byte (`sRC`).
    #[inline]
    pub fn read_src(&mut self) -> Result<i8, AecError> {
        Ok(self.read_rc()? as i8)
    }

    /// Reads 1 raw little-endian `u16` (`RS`).
    #[inline]
    pub fn read_rs(&mut self) -> Result<u16, AecError> {
        Self::read_rs_from(self.buf, &mut self.bit_pos, self.data_end_bit)
    }

    /// Reads 1 raw little-endian `u32` (`RL`).
    #[inline]
    pub fn read_rl(&mut self) -> Result<u32, AecError> {
        let lo = self.read_rs()?;
        let hi = self.read_rs()?;
        Ok(u32::from(lo) | (u32::from(hi) << 16))
    }

    /// Reads 1 raw little-endian IEEE-754 `f64` (`RD`), sanitized.
    pub fn read_rd(&mut self) -> Result<f64, AecError> {
        let mut bytes = [0u8; 8];
        for slot in &mut bytes {
            *slot = self.read_rc()?;
        }
        Ok(sanitize_f64_bits(u64::from_le_bytes(bytes)))
    }

    /// Reads an unsigned BitShort (`BS`).
    #[inline]
    pub fn read_bs(&mut self) -> Result<u16, AecError> {
        Self::read_bs_from(self.buf, &mut self.bit_pos, self.data_end_bit)
    }

    /// Reads a signed BitShort (`sBS`).
    #[inline]
    pub fn read_sbs(&mut self) -> Result<i16, AecError> {
        Ok(self.read_bs()? as i16)
    }

    /// Reads an unsigned BitLong (`BL`).
    pub fn read_bl(&mut self) -> Result<u32, AecError> {
        match Self::read_bits_from(self.buf, &mut self.bit_pos, self.data_end_bit, 2)? {
            0 | 3 => self.read_rl(),
            1 => Ok(u32::from(self.read_rc()?)),
            2 => Ok(0),
            _ => unreachable!(),
        }
    }

    /// Reads a signed BitLong (`sBL`).
    #[inline]
    pub fn read_sbl(&mut self) -> Result<i32, AecError> {
        Ok(self.read_bl()? as i32)
    }

    /// Reads a BitDouble (`BD`).
    pub fn read_bd(&mut self) -> Result<f64, AecError> {
        match Self::read_bits_from(self.buf, &mut self.bit_pos, self.data_end_bit, 2)? {
            0 => self.read_rd(),
            1 => Ok(1.0),
            2 | 3 => Ok(0.0),
            _ => unreachable!(),
        }
    }

    /// Reads 2 raw IEEE-754 doubles (`2RD`).
    pub fn read_2rd(&mut self) -> Result<[f64; 2], AecError> {
        Ok([self.read_rd()?, self.read_rd()?])
    }

    /// Reads 3 BitDoubles (`3BD`).
    pub fn read_3bd(&mut self) -> Result<[f64; 3], AecError> {
        Ok([self.read_bd()?, self.read_bd()?, self.read_bd()?])
    }

    /// Reads a text string (`TU` from R2007+ string sub-stream when `ver >= 27`, else `TV` from
    /// primary data stream).
    pub fn read_t(&mut self) -> Result<String, AecError> {
        if self.dwg_version_code >= 27 {
            if !self.has_string_stream {
                return Ok(String::new());
            }
            let unit_len = usize::from(Self::read_bs_from(
                self.buf,
                &mut self.str_pos,
                self.str_end_bit,
            )?);
            if unit_len > MAX_STRING_UNITS {
                return Err(AecError::InvalidCount(unit_len));
            }
            let Some(req_bits) = unit_len.checked_mul(16) else {
                return Err(AecError::InvalidCount(unit_len));
            };
            if req_bits > self.str_bits_left() {
                return Err(AecError::UnexpectedEof);
            }
            let mut units = Vec::with_capacity(unit_len);
            for _ in 0..unit_len {
                units.push(Self::read_rs_from(
                    self.buf,
                    &mut self.str_pos,
                    self.str_end_bit,
                )?);
            }
            while units.last() == Some(&0) {
                units.pop();
            }
            Ok(String::from_utf16_lossy(&units))
        } else {
            let byte_len = usize::from(self.read_bs()?);
            if byte_len > MAX_STRING_UNITS {
                return Err(AecError::InvalidCount(byte_len));
            }
            let Some(req_bits) = byte_len.checked_mul(8) else {
                return Err(AecError::InvalidCount(byte_len));
            };
            if req_bits > self.data_bits_left() {
                return Err(AecError::UnexpectedEof);
            }
            let mut bytes = Vec::with_capacity(byte_len);
            for _ in 0..byte_len {
                bytes.push(self.read_rc()?);
            }
            while bytes.last() == Some(&0) {
                bytes.pop();
            }
            let (cow, _, _) = self.codepage_enc.decode(&bytes);
            Ok(cow.into_owned())
        }
    }

    /// Consumes the next handle slot (`H`) from `linked_handles` (`0` if exhausted).
    #[inline]
    pub fn read_h(&mut self) -> u64 {
        if let Some(&h) = self.linked_handles.get(self.handle_idx) {
            self.handle_idx += 1;
            h
        } else {
            0
        }
    }

    /// Reads an `IdArray` (`sBL count` in `0..=max_cap` followed by `count × H`).
    pub fn read_id_array(&mut self, max_cap: usize) -> Result<Vec<u64>, AecError> {
        let count_i = self.read_sbl()?;
        if count_i < 0 {
            return Err(AecError::InvalidCount(count_i as usize));
        }
        let count = count_i as usize;
        if count > max_cap {
            return Err(AecError::InvalidCount(count));
        }
        let mut out = Vec::with_capacity(count.min(256));
        for _ in 0..count {
            out.push(self.read_h());
        }
        Ok(out)
    }

    /// Reads a non-obfuscated `Curve2d` (`sBL n_pts, sRC is_closed, n_pts × (3BD pt, BD bulge)`).
    pub fn read_curve2d(&mut self) -> Result<StandardCurve2d, AecError> {
        let n_i = self.read_sbl()?;
        if n_i < 0 {
            return Err(AecError::InvalidCount(n_i as usize));
        }
        let n = n_i as usize;
        if n > MAX_CURVE_LOOP_VERTS {
            return Err(AecError::InvalidCount(n));
        }
        let is_closed = self.read_src()? != 0;
        // Minimum wire bits per point: 3 × BD(>=2 bits) + BD(>=2 bits) = 8 bits.
        let Some(min_bits) = n.checked_mul(8) else {
            return Err(AecError::InvalidCount(n));
        };
        if min_bits > self.data_bits_left() {
            return Err(AecError::UnexpectedEof);
        }
        let mut pts = Vec::with_capacity(n.min(256));
        for _ in 0..n {
            let pt = self.read_3bd()?;
            let bulge = self.read_bd()?;
            pts.push(StandardCurveVertex { pt, bulge });
        }
        Ok(StandardCurve2d { is_closed, pts })
    }
}

/// Vertex in a non-obfuscated `Curve2d`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StandardCurveVertex {
    pub pt: [f64; 3],
    pub bulge: f64,
}

/// Non-obfuscated 2D/3D polyline curve (`n_pts`, `is_closed`, `(pt, bulge)[]`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StandardCurve2d {
    pub is_closed: bool,
    pub pts: Vec<StandardCurveVertex>,
}

/// Typed value stored inside a standard non-obfuscated `PropertyMap`.
#[derive(Clone, Debug, PartialEq)]
pub enum StandardPropValue {
    Bool(bool),
    I8(i8),
    U8(u8),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    Map(StandardPropertyMap),
    Str(String),
    F64(f64),
    Pt2([f64; 2]),
    Pt3([f64; 3]),
    Handle(u64),
    RawU32(u32),
}

/// Recursive key-value `PropertyMap` (depth `<= 8`, count `<= 4096`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StandardPropertyMap {
    pub entries: BTreeMap<String, StandardPropValue>,
}

impl StandardPropertyMap {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        Self::read_depth(r, 0)
    }

    fn read_depth(r: &mut StandardOdaReader<'_>, depth: usize) -> Result<Self, AecError> {
        if depth > MAX_PROP_DEPTH {
            return Err(AecError::RecursionLimit);
        }
        let count_i = r.read_sbl()?;
        if count_i < 0 {
            return Err(AecError::InvalidCount(count_i as usize));
        }
        let count = count_i as usize;
        if count > MAX_PROP_COUNT {
            return Err(AecError::InvalidCount(count));
        }
        let mut entries = BTreeMap::new();
        for _ in 0..count {
            let key = r.read_t()?;
            let val_type = r.read_sbs()?;
            let val = match val_type {
                0 => StandardPropValue::Bool(r.read_b()?),
                1 | 2 => StandardPropValue::I8(r.read_src()?),
                3 => StandardPropValue::U8(r.read_rc()?),
                4 => StandardPropValue::I16(r.read_sbs()?),
                5 => StandardPropValue::U16(r.read_bs()?),
                6 => StandardPropValue::I32(r.read_sbl()?),
                7 => StandardPropValue::U32(r.read_bl()?),
                100 => StandardPropValue::Map(Self::read_depth(r, depth + 1)?),
                101 => StandardPropValue::Str(r.read_t()?),
                200 => StandardPropValue::F64(r.read_bd()?),
                201 | 203 => StandardPropValue::Pt2(r.read_2rd()?),
                202 | 204 | 205 => StandardPropValue::Pt3(r.read_3bd()?),
                206..=209 => StandardPropValue::Handle(r.read_h()),
                210 => StandardPropValue::RawU32(r.read_rl()?),
                _ => {
                    return Err(AecError::InvalidPayload(
                        "unknown StandardPropertyMap value type tag",
                    ));
                }
            };
            entries.insert(key, val);
        }
        Ok(Self { entries })
    }

    #[inline]
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }
}

/// Shared base header for all graphical standard ODA AEC/MEP entities.
#[derive(Clone, Debug)]
pub struct StandardEntityBase {
    pub ver: u8,
    pub imp_type_id: i32,
    pub imp_ver: u8,
    pub props: StandardPropertyMap,
    pub scale: f64,
    pub elev: f64,
    pub flag_byte: u8,
    pub id_arr1: Vec<u64>,
    pub id_arr2: Vec<u64>,
    pub extra_flags: u32,
}

impl StandardEntityBase {
    /// Reads `EntityBase`, decoding polymorphic `(imp_type_id, imp_ver)` when `ver > 1`.
    pub fn read(r: &mut StandardOdaReader<'_>, is_polymorphic: bool) -> Result<Self, AecError> {
        let ver = r.read_rc()?;
        if ver > 2 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let (imp_type_id, imp_ver) = if ver > 1 {
            let tid = r.read_sbl()?;
            let iv = r.read_rc()?;
            if iv > 2 {
                return Err(AecError::UnsupportedVersion(u16::from(iv)));
            }
            (tid, iv)
        } else {
            let _ = is_polymorphic;
            (0, 0)
        };
        let props = StandardPropertyMap::read(r)?;
        let raw_scale = r.read_bd()?;
        let scale = if raw_scale.is_finite() && raw_scale > 0.0 && raw_scale < 1.0e7 {
            raw_scale
        } else {
            100.0
        };
        let elev = r.read_bd()?;
        let flag_byte = r.read_rc()?;
        let id_arr1 = r.read_id_array(MAX_ID_ARRAY)?;
        let id_arr2 = r.read_id_array(MAX_ID_ARRAY)?;
        let extra_flags = if ver > 0 { r.read_bl()? } else { 0 };
        Ok(Self {
            ver,
            imp_type_id,
            imp_ver,
            props,
            scale,
            elev,
            flag_byte,
            id_arr1,
            id_arr2,
            extra_flags,
        })
    }
}

/// Non-graphical dictionary/settings object base (`ArchObjectBase`).
#[derive(Clone, Debug)]
pub struct StandardArchObjectBase {
    pub ver: u8,
    pub props: StandardPropertyMap,
    pub obj_flags: u32,
}

impl StandardArchObjectBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let ver = r.read_rc()?;
        if ver > 1 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let props = StandardPropertyMap::read(r)?;
        let obj_flags = if ver > 0 { r.read_bl()? } else { 0 };
        Ok(Self {
            ver,
            props,
            obj_flags,
        })
    }
}

/// Annotation/symbol intermediate base (`SymbBase`).
#[derive(Clone, Debug)]
pub struct StandardSymbBase {
    pub entity: StandardEntityBase,
    pub sym_ver: u8,
    pub sym_flags: u16,
    pub sym_scale: f64,
    pub style_id1: u64,
    pub style_id2: u64,
}

impl StandardSymbBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let entity = StandardEntityBase::read(r, false)?;
        let sym_ver = r.read_rc()?;
        if sym_ver > 1 {
            return Err(AecError::UnsupportedVersion(u16::from(sym_ver)));
        }
        let sym_flags = r.read_bs()?;
        let raw_s = r.read_bd()?;
        let sym_scale = if raw_s.is_finite() && raw_s > 0.0 && raw_s < 1.0e7 {
            raw_s
        } else {
            entity.scale
        };
        let style_id1 = r.read_h();
        let style_id2 = if sym_ver > 0 { r.read_h() } else { 0 };
        Ok(Self {
            entity,
            sym_ver,
            sym_flags,
            sym_scale,
            style_id1,
            style_id2,
        })
    }

    #[inline]
    #[must_use]
    pub fn effective_scale(&self) -> f64 {
        if self.sym_scale.is_finite() && self.sym_scale > 0.0 {
            if self.entity.scale > 5.0 && self.sym_scale <= 5.0 {
                self.entity.scale * self.sym_scale
            } else {
                self.sym_scale
            }
        } else {
            self.entity.scale
        }
    }
}

/// Structural column/wall shared base (`ColumnBase`).
#[derive(Clone, Debug)]
pub struct StandardColumnBase {
    pub entity: StandardEntityBase,
    pub ver: u8,
    pub height: f64,
    pub mat_id1: u64,
    pub mat_flag: u8,
    pub elev: f64,
    pub mat_id2: u64,
    pub assoc_ids: [Vec<u64>; 3],
    pub pts_2d: Vec<[f64; 2]>,
    pub mat_name1: String,
    pub mat_name2: String,
    pub extra_handle: u64,
}

impl StandardColumnBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let entity = StandardEntityBase::read(r, false)?;
        let ver = r.read_rc()?;
        if ver > 4 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let height = r.read_bd()?;
        let mat_id1 = if ver < 3 { r.read_h() } else { 0 };
        let mat_flag = r.read_rc()?;
        let elev = r.read_bd()?;
        let mat_id2 = if ver < 3 { r.read_h() } else { 0 };
        let id0 = r.read_id_array(MAX_ID_ARRAY)?;
        let id1 = r.read_id_array(MAX_ID_ARRAY)?;
        let id2 = r.read_id_array(MAX_ID_ARRAY)?;
        let pts_2d = if ver > 0 {
            let n_i = r.read_sbl()?;
            if n_i < 0 {
                return Err(AecError::InvalidCount(n_i as usize));
            }
            let n = n_i as usize;
            if n > MAX_CURVE_LOOP_VERTS {
                return Err(AecError::InvalidCount(n));
            }
            let Some(req_bits) = n.checked_mul(128) else {
                return Err(AecError::InvalidCount(n));
            };
            if req_bits > r.data_bits_left() {
                return Err(AecError::UnexpectedEof);
            }
            let mut v = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                v.push(r.read_2rd()?);
            }
            v
        } else {
            Vec::new()
        };
        if ver == 2 {
            let _ = r.read_rc()?;
        }
        let (mat_name1, mat_name2) = if ver > 2 {
            (r.read_t()?, r.read_t()?)
        } else {
            (String::new(), String::new())
        };
        let extra_handle = if ver > 3 { r.read_h() } else { 0 };
        Ok(Self {
            entity,
            ver,
            height,
            mat_id1,
            mat_flag,
            elev,
            mat_id2,
            assoc_ids: [id0, id1, id2],
            pts_2d,
            mat_name1,
            mat_name2,
            extra_handle,
        })
    }
}

/// Multi-skin wall base (`WallBase`).
#[derive(Clone, Debug)]
pub struct StandardWallBase {
    pub col: StandardColumnBase,
    pub wb_ver: u8,
    pub wall_type: u32,
    pub wall_mat: u8,
    pub left_w: f64,
    pub right_w: f64,
    pub top_off: f64,
    pub bot_off: f64,
    pub wall_assoc: Vec<u64>,
    pub extra_curve: Option<StandardCurve2d>,
    pub extra_d: f64,
}

impl StandardWallBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let col = StandardColumnBase::read(r)?;
        let wb_ver = r.read_rc()?;
        if wb_ver > 1 {
            return Err(AecError::UnsupportedVersion(u16::from(wb_ver)));
        }
        let wall_type = r.read_bl()?;
        let wall_mat = r.read_rc()?;
        let left_w = r.read_bd()?;
        let right_w = r.read_bd()?;
        let top_off = r.read_bd()?;
        let bot_off = r.read_bd()?;
        let n_skins_i = r.read_sbl()?;
        if n_skins_i < 0 {
            return Err(AecError::InvalidCount(n_skins_i as usize));
        }
        let n_skins = n_skins_i as usize;
        if n_skins > MAX_WALL_SKINS {
            return Err(AecError::InvalidCount(n_skins));
        }
        for _ in 0..n_skins {
            let ids = r.read_id_array(MAX_ID_ARRAY)?;
            for _ in 0..ids.len() {
                let _ = r.read_src()?;
            }
            let _ = r.read_bd()?;
        }
        let wall_assoc = r.read_id_array(MAX_ID_ARRAY)?;
        let (extra_curve, extra_d) = if wb_ver > 0 {
            (Some(r.read_curve2d()?), r.read_bd()?)
        } else {
            (None, 0.0)
        };
        Ok(Self {
            col,
            wb_ver,
            wall_type,
            wall_mat,
            left_w,
            right_w,
            top_off,
            bot_off,
            wall_assoc,
            extra_curve,
            extra_d,
        })
    }
}

/// Door/window opening base (`OpeningBase`).
#[derive(Clone, Debug)]
pub struct StandardOpeningBase {
    pub entity: StandardEntityBase,
    pub ver: u8,
    pub extra_h0: u64,
    pub flags: u32,
    pub label: String,
    pub label_pos: [f64; 3],
    pub text_style_id: u64,
    pub label_color: u16,
    pub ds: [f64; 10],
    pub curve: StandardCurve2d,
    pub style_handles: [u64; 4],
    pub tail_d: [f64; 2],
    pub type_name: String,
}

impl StandardOpeningBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let entity = StandardEntityBase::read(r, false)?;
        let ver = r.read_rc()?;
        if ver > 2 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let extra_h0 = if ver > 0 { r.read_h() } else { 0 };
        let flags = r.read_bl()?;
        let label = r.read_t()?;
        let label_pos = r.read_3bd()?;
        let text_style_id = r.read_h();
        let label_color = r.read_bs()?;
        let mut ds = [0.0f64; 10];
        for slot in &mut ds {
            *slot = r.read_bd()?;
        }
        let curve = r.read_curve2d()?;
        let style_handles = [r.read_h(), r.read_h(), r.read_h(), r.read_h()];
        let tail_d = [r.read_bd()?, r.read_bd()?];
        let type_name = if ver > 1 {
            let tn = r.read_t()?;
            for _ in 0..5 {
                let _ = r.read_bd()?;
            }
            for _ in 0..3 {
                let _ = r.read_h();
            }
            tn
        } else {
            String::new()
        };
        Ok(Self {
            entity,
            ver,
            extra_h0,
            flags,
            label,
            label_pos,
            text_style_id,
            label_color,
            ds,
            curve,
            style_handles,
            tail_d,
            type_name,
        })
    }
}

/// Single-flight stair base (`StairBase`).
#[derive(Clone, Debug)]
pub struct StandardStairBase {
    pub entity: StandardEntityBase,
    pub s_ver: u8,
    pub step_count: u16,
    pub step_height: f64,
    pub stair_flags: u8,
    pub cut_ratio1: f64,
    pub cut_ratio2: f64,
    pub stair_mode: u32,
    pub beam_h: f64,
    pub slab_thick: f64,
    pub rail_off: f64,
    pub style_id2: u64,
    pub style_id1: u64,
}

impl StandardStairBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let entity = StandardEntityBase::read(r, false)?;
        let s_ver = r.read_rc()?;
        if s_ver > 0 {
            return Err(AecError::UnsupportedVersion(u16::from(s_ver)));
        }
        let step_count = r.read_bs()?;
        let step_height = r.read_bd()?;
        let stair_flags = r.read_rc()?;
        let cut_ratio1 = r.read_bd()?;
        let cut_ratio2 = r.read_bd()?;
        let stair_mode = r.read_bl()?;
        let beam_h = r.read_bd()?;
        let slab_thick = r.read_bd()?;
        let rail_off = r.read_bd()?;
        let style_id2 = r.read_h();
        let style_id1 = r.read_h();
        Ok(Self {
            entity,
            s_ver,
            step_count,
            step_height,
            stair_flags,
            cut_ratio1,
            cut_ratio2,
            stair_mode,
            beam_h,
            slab_thick,
            rail_off,
            style_id2,
            style_id1,
        })
    }
}

/// Composite multi-flight stair base (`ComposeStairBase`).
#[derive(Clone, Debug)]
pub struct StandardComposeStairBase {
    pub entity: StandardEntityBase,
    pub c_ver: u8,
    pub display_flags: u32,
    pub floor_pos: u8,
    pub dims: [f64; 10],
    pub extra_flag16: i16,
    pub cut_angle: f64,
    pub rotation: f64,
    pub pos: [f64; 3],
    pub text_h_mm: f64,
    pub cut_off1: f64,
    pub cut_off2: f64,
    pub handrail_flags: u16,
    pub style_ids: [u64; 6],
    pub up_label: String,
    pub down_label: String,
    pub text_style_id: u64,
}

impl StandardComposeStairBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let entity = StandardEntityBase::read(r, false)?;
        let c_ver = r.read_rc()?;
        if c_ver > 1 {
            return Err(AecError::UnsupportedVersion(u16::from(c_ver)));
        }
        let display_flags = r.read_bl()?;
        let floor_pos = r.read_rc()?;
        let mut dims = [0.0f64; 10];
        for slot in &mut dims {
            *slot = r.read_bd()?;
        }
        let extra_flag16 = r.read_sbs()?;
        let cut_angle = r.read_bd()?;
        let rotation = r.read_bd()?;
        let pos = r.read_3bd()?;
        let text_h_mm = r.read_bd()?;
        let cut_off1 = r.read_bd()?;
        let cut_off2 = r.read_bd()?;
        let handrail_flags = r.read_bs()?;
        let style_ids = [
            r.read_h(),
            r.read_h(),
            r.read_h(),
            r.read_h(),
            r.read_h(),
            r.read_h(),
        ];
        let up_label = r.read_t()?;
        let down_label = r.read_t()?;
        let text_style_id = if c_ver > 0 { r.read_h() } else { 0 };
        Ok(Self {
            entity,
            c_ver,
            display_flags,
            floor_pos,
            dims,
            extra_flag16,
            cut_angle,
            rotation,
            pos,
            text_h_mm,
            cut_off1,
            cut_off2,
            handrail_flags,
            style_ids,
            up_label,
            down_label,
            text_style_id,
        })
    }
}

/// MEP polymorphic system base (`PipeSysBase`).
#[derive(Clone, Debug)]
pub struct StandardPipeSysBase {
    pub entity: StandardEntityBase,
    pub ver: u8,
    pub id_arr1: Vec<u64>,
    pub id_arr2: Vec<u64>,
    pub normal: [f64; 3],
    pub sys_code: i16,
    pub extra_u32: u32,
}

impl StandardPipeSysBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let entity = StandardEntityBase::read(r, true)?;
        let ver = r.read_rc()?;
        if ver > 1 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let id_arr1 = r.read_id_array(MAX_ID_ARRAY)?;
        let id_arr2 = r.read_id_array(MAX_ID_ARRAY)?;
        let normal = r.read_3bd()?;
        let sys_code = r.read_sbs()?;
        let extra_u32 = if ver > 0 { r.read_bl()? } else { 0 };
        Ok(Self {
            entity,
            ver,
            id_arr1,
            id_arr2,
            normal,
            sys_code,
            extra_u32,
        })
    }
}

/// Connector record inside `PipeEntityBase`.
#[derive(Clone, Debug)]
pub struct StandardPipeConnector {
    pub conn_type: i32,
    pub pt: [f64; 3],
    pub target: u64,
    pub refs: Vec<u64>,
}

/// MEP connected entity base (`PipeEntityBase`).
#[derive(Clone, Debug)]
pub struct StandardPipeEntityBase {
    pub sys: StandardPipeSysBase,
    pub ver: u8,
    pub connectors: Vec<StandardPipeConnector>,
    pub pipe_entity_flag: i32,
}

impl StandardPipeEntityBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let sys = StandardPipeSysBase::read(r)?;
        let ver = r.read_rc()?;
        if ver > 0 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let n_i = r.read_sbl()?;
        if n_i < 0 {
            return Err(AecError::InvalidCount(n_i as usize));
        }
        let n = n_i as usize;
        if n > MAX_PIPE_CONNECTORS {
            return Err(AecError::InvalidCount(n));
        }
        let mut connectors = Vec::with_capacity(n.min(16));
        for _ in 0..n {
            let conn_type = r.read_sbl()?;
            let pt = r.read_3bd()?;
            let target = r.read_h();
            let refs = r.read_id_array(MAX_ID_ARRAY)?;
            connectors.push(StandardPipeConnector {
                conn_type,
                pt,
                target,
                refs,
            });
        }
        let pipe_entity_flag = r.read_sbl()?;
        Ok(Self {
            sys,
            ver,
            connectors,
            pipe_entity_flag,
        })
    }
}

/// Linear pipe/duct segment base (`PipeBase`).
#[derive(Clone, Debug)]
pub struct StandardPipeBase {
    pub pipe_ent: StandardPipeEntityBase,
    pub ver: u8,
    pub i32_val: i32,
    pub i16_val: i16,
}

impl StandardPipeBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let pipe_ent = StandardPipeEntityBase::read(r)?;
        let ver = r.read_rc()?;
        if ver > 0 {
            return Err(AecError::UnsupportedVersion(u16::from(ver)));
        }
        let i32_val = r.read_sbl()?;
        let i16_val = r.read_sbs()?;
        Ok(Self {
            pipe_ent,
            ver,
            i32_val,
            i16_val,
        })
    }
}

/// MEP equipment base (`PipeEquipmentBase`).
#[derive(Clone, Debug)]
pub struct StandardPipeEquipmentBase {
    pub pipe_ent: StandardPipeEntityBase,
    pub eq_ver: u8,
    pub center: [f64; 3],
    pub eq_flags: i32,
}

impl StandardPipeEquipmentBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let pipe_ent = StandardPipeEntityBase::read(r)?;
        let eq_ver = r.read_rc()?;
        if eq_ver > 0 {
            return Err(AecError::UnsupportedVersion(u16::from(eq_ver)));
        }
        let center = r.read_3bd()?;
        let eq_flags = r.read_sbl()?;
        Ok(Self {
            pipe_ent,
            eq_ver,
            center,
            eq_flags,
        })
    }
}

/// MEP node/fitting base (`PipeNodeBase`).
#[derive(Clone, Debug)]
pub struct StandardPipeNodeBase {
    pub equip: StandardPipeEquipmentBase,
    pub node_ver: u8,
    pub node_flags: i32,
}

impl StandardPipeNodeBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let equip = StandardPipeEquipmentBase::read(r)?;
        let node_ver = r.read_rc()?;
        if node_ver > 0 {
            return Err(AecError::UnsupportedVersion(u16::from(node_ver)));
        }
        let node_flags = r.read_sbl()?;
        Ok(Self {
            equip,
            node_ver,
            node_flags,
        })
    }
}

/// MEP flange base (`PipeFlangeBase`).
#[derive(Clone, Debug)]
pub struct StandardPipeFlangeBase {
    pub sys: StandardPipeSysBase,
    pub attach_ver: u8,
    pub fl_ver: u8,
    pub pt: [f64; 3],
    pub dir: [f64; 3],
    pub flange_w: f64,
    pub flange_h: f64,
    pub shape: i8,
}

impl StandardPipeFlangeBase {
    pub fn read(r: &mut StandardOdaReader<'_>) -> Result<Self, AecError> {
        let sys = StandardPipeSysBase::read(r)?;
        let attach_ver = r.read_rc()?;
        if attach_ver > 0 {
            return Err(AecError::UnsupportedVersion(u16::from(attach_ver)));
        }
        let fl_ver = r.read_rc()?;
        if fl_ver > 0 {
            return Err(AecError::UnsupportedVersion(u16::from(fl_ver)));
        }
        let pt = r.read_3bd()?;
        let dir = r.read_3bd()?;
        let flange_w = r.read_bd()?;
        let flange_h = r.read_bd()?;
        let shape = r.read_src()?;
        Ok(Self {
            sys,
            attach_ver,
            fl_ver,
            pt,
            dir,
            flange_w,
            flange_h,
            shape,
        })
    }
}

/// Original-IP MSB-first non-obfuscated standard ODA bitstream writer for building verified
/// synthetic R2000–R2018+ DWG/DXF regression payloads.
pub struct StandardOdaBitWriter {
    pub data_buf: Vec<u8>,
    pub data_bits: usize,
    pub str_buf: Vec<u8>,
    pub str_bits: usize,
    pub dwg_version_code: u16,
    pub codepage_enc: &'static Encoding,
    pub handles: Vec<u64>,
}

impl StandardOdaBitWriter {
    #[must_use]
    pub fn new(dwg_version_code: u16, codepage: &str) -> Self {
        Self {
            data_buf: Vec::new(),
            data_bits: 0,
            str_buf: Vec::new(),
            str_bits: 0,
            dwg_version_code,
            codepage_enc: encoding_from_dwgcodepage(codepage),
            handles: Vec::new(),
        }
    }

    fn push_bit_to(buf: &mut Vec<u8>, bit_len: &mut usize, bit: u8) {
        if (*bit_len).is_multiple_of(8) {
            buf.push(0);
        }
        if (bit & 1) != 0 {
            let idx = *bit_len >> 3;
            let shift = 7 - (*bit_len & 7);
            buf[idx] |= 1u8 << shift;
        }
        *bit_len += 1;
    }

    fn push_bits_to(buf: &mut Vec<u8>, bit_len: &mut usize, val: u32, n: usize) {
        for i in (0..n).rev() {
            Self::push_bit_to(buf, bit_len, ((val >> i) & 1) as u8);
        }
    }

    fn push_rc_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u8) {
        Self::push_bits_to(buf, bit_len, u32::from(v), 8);
    }

    fn push_rs_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u16) {
        let [lo, hi] = v.to_le_bytes();
        Self::push_rc_to(buf, bit_len, lo);
        Self::push_rc_to(buf, bit_len, hi);
    }

    fn push_bs_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u16) {
        if v == 0 {
            Self::push_bits_to(buf, bit_len, 2, 2);
        } else if v == 256 {
            Self::push_bits_to(buf, bit_len, 3, 2);
        } else if v < 256 {
            Self::push_bits_to(buf, bit_len, 1, 2);
            Self::push_rc_to(buf, bit_len, v as u8);
        } else {
            Self::push_bits_to(buf, bit_len, 0, 2);
            Self::push_rs_to(buf, bit_len, v);
        }
    }

    pub fn write_b(&mut self, v: bool) {
        Self::push_bit_to(&mut self.data_buf, &mut self.data_bits, u8::from(v));
    }

    pub fn write_rc(&mut self, v: u8) {
        Self::push_rc_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    pub fn write_src(&mut self, v: i8) {
        self.write_rc(v as u8);
    }

    pub fn write_rs(&mut self, v: u16) {
        Self::push_rs_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    pub fn write_rl(&mut self, v: u32) {
        self.write_rs((v & 0xFFFF) as u16);
        self.write_rs((v >> 16) as u16);
    }

    pub fn write_rd(&mut self, v: f64) {
        for b in v.to_le_bytes() {
            self.write_rc(b);
        }
    }

    pub fn write_bs(&mut self, v: u16) {
        Self::push_bs_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    pub fn write_sbs(&mut self, v: i16) {
        self.write_bs(v as u16);
    }

    pub fn write_bl(&mut self, v: u32) {
        if v == 0 {
            Self::push_bits_to(&mut self.data_buf, &mut self.data_bits, 2, 2);
        } else if v < 256 {
            Self::push_bits_to(&mut self.data_buf, &mut self.data_bits, 1, 2);
            self.write_rc(v as u8);
        } else {
            Self::push_bits_to(&mut self.data_buf, &mut self.data_bits, 0, 2);
            self.write_rl(v);
        }
    }

    pub fn write_sbl(&mut self, v: i32) {
        self.write_bl(v as u32);
    }

    pub fn write_bd(&mut self, v: f64) {
        if v == 0.0 && v.to_bits() == 0 {
            Self::push_bits_to(&mut self.data_buf, &mut self.data_bits, 2, 2);
        } else if v == 1.0 {
            Self::push_bits_to(&mut self.data_buf, &mut self.data_bits, 1, 2);
        } else {
            Self::push_bits_to(&mut self.data_buf, &mut self.data_bits, 0, 2);
            self.write_rd(v);
        }
    }

    pub fn write_2rd(&mut self, p: [f64; 2]) {
        self.write_rd(p[0]);
        self.write_rd(p[1]);
    }

    pub fn write_3bd(&mut self, p: [f64; 3]) {
        self.write_bd(p[0]);
        self.write_bd(p[1]);
        self.write_bd(p[2]);
    }

    pub fn write_t(&mut self, s: &str) {
        if self.dwg_version_code >= 27 {
            let mut units: Vec<u16> = s.encode_utf16().collect();
            units.push(0);
            Self::push_bs_to(&mut self.str_buf, &mut self.str_bits, units.len() as u16);
            for u in units {
                Self::push_rs_to(&mut self.str_buf, &mut self.str_bits, u);
            }
        } else {
            let (cow, _, _) = self.codepage_enc.encode(s);
            let mut bytes = cow.into_owned();
            bytes.push(0);
            self.write_bs(bytes.len() as u16);
            for b in bytes {
                self.write_rc(b);
            }
        }
    }

    pub fn write_h(&mut self, h: u64) {
        self.handles.push(h);
    }

    pub fn write_id_array(&mut self, ids: &[u64]) {
        self.write_sbl(ids.len() as i32);
        for &h in ids {
            self.write_h(h);
        }
    }

    pub fn write_curve2d(&mut self, is_closed: bool, pts: &[([f64; 3], f64)]) {
        self.write_sbl(pts.len() as i32);
        self.write_src(i8::from(is_closed));
        for &(pt, bulge) in pts {
            self.write_3bd(pt);
            self.write_bd(bulge);
        }
    }

    /// Writes an empty `PropertyMap` (`count = 0`).
    pub fn write_empty_prop_map(&mut self) {
        self.write_sbl(0);
    }

    /// Writes a standard direct (`ver = 1`) or polymorphic (`ver = 2`) `EntityBase`.
    pub fn write_entity_base(&mut self, ver: u8, imp_type_id: Option<i32>, scale: f64, elev: f64) {
        self.write_rc(ver);
        if ver > 1 {
            self.write_sbl(imp_type_id.unwrap_or(0));
            self.write_rc(0);
        }
        self.write_empty_prop_map();
        self.write_bd(scale);
        self.write_bd(elev);
        self.write_rc(0);
        self.write_id_array(&[]);
        self.write_id_array(&[]);
        if ver > 0 {
            self.write_bl(0);
        }
    }

    /// Writes a `SymbBase` (`ver = 1`, `sym_ver = 0`).
    pub fn write_symb_base(&mut self, scale: f64, style_id: u64) {
        self.write_entity_base(1, None, scale, 0.0);
        self.write_rc(0); // sym_ver
        self.write_bs(0); // sym_flags
        self.write_bd(scale);
        self.write_h(style_id);
    }

    /// Writes a `PipeSysBase` (`ver = 0`, polymorphic `EntityBase ver = 2`).
    pub fn write_pipe_sys_base(&mut self, imp_type_id: i32, scale: f64, normal: [f64; 3]) {
        self.write_entity_base(2, Some(imp_type_id), scale, 0.0);
        self.write_rc(0); // PipeSysBase ver
        self.write_id_array(&[]);
        self.write_id_array(&[]);
        self.write_3bd(normal);
        self.write_sbs(0); // sys_code
    }

    /// Writes a `PipeEntityBase` (`ver = 0`, 0 connectors).
    pub fn write_pipe_entity_base(&mut self, imp_type_id: i32, scale: f64, normal: [f64; 3]) {
        self.write_pipe_sys_base(imp_type_id, scale, normal);
        self.write_rc(0); // PipeEntityBase ver
        self.write_sbl(0); // 0 connectors
        self.write_sbl(0); // pipe_entity_flag
    }

    /// Writes a `PipeBase` (`ver = 0`).
    pub fn write_pipe_base(&mut self, imp_type_id: i32, scale: f64, normal: [f64; 3]) {
        self.write_pipe_entity_base(imp_type_id, scale, normal);
        self.write_rc(0);
        self.write_sbl(0);
        self.write_sbs(0);
    }

    /// Writes a `PipeNodeBase` (`eq_ver = 0, node_ver = 0`).
    pub fn write_pipe_node_base(&mut self, imp_type_id: i32, scale: f64, center: [f64; 3]) {
        self.write_pipe_entity_base(imp_type_id, scale, [0.0, 0.0, 1.0]);
        self.write_rc(0); // eq_ver
        self.write_3bd(center);
        self.write_sbl(0); // eq_flags
        self.write_rc(0); // node_ver
        self.write_sbl(0); // node_flags
    }

    /// Assembles the final [`CadCustomEntity`], including the R2007+ trailing string sub-stream
    /// (or the single `has_strings = 0` sentinel bit when `dwg_version_code >= 27` and no strings
    /// were emitted).
    #[must_use]
    pub fn finish(&self, dxf_class_name: &str, proxy_graphics: Vec<u8>) -> CadCustomEntity {
        let mut combined = self.data_buf.clone();
        let mut total_bits = self.data_bits;
        let mut has_string_stream = false;
        let mut str_start_bit = 0usize;
        let mut str_end_bit = 0usize;

        if self.dwg_version_code >= 27 {
            if self.str_bits > 0 {
                has_string_stream = true;
                str_start_bit = total_bits;
                for bit_idx in 0..self.str_bits {
                    let b = (self.str_buf[bit_idx >> 3] >> (7 - (bit_idx & 7))) & 1;
                    Self::push_bit_to(&mut combined, &mut total_bits, b);
                }
                str_end_bit = total_bits;
                let len_bits = (str_end_bit - str_start_bit) as u32;
                if len_bits < 0x8000 {
                    Self::push_rs_to(&mut combined, &mut total_bits, len_bits as u16);
                } else {
                    let hi = ((len_bits >> 15) & 0x7FFF) as u16;
                    let lo = ((len_bits & 0x7FFF) | 0x8000) as u16;
                    Self::push_rs_to(&mut combined, &mut total_bits, hi);
                    Self::push_rs_to(&mut combined, &mut total_bits, lo);
                }
                Self::push_bit_to(&mut combined, &mut total_bits, 1);
            } else {
                // R2007+ trailing `has_strings = 0` sentinel bit!
                Self::push_bit_to(&mut combined, &mut total_bits, 0);
            }
        }

        CadCustomEntity {
            dxf_class_name: dxf_class_name.to_string(),
            dwg_version_code: self.dwg_version_code,
            original_data_format: 0,
            proxy_graphics,
            entity_bits: combined,
            num_entity_bits: total_bits as u32,
            has_string_stream,
            str_start_bit: str_start_bit as u32,
            str_end_bit: str_end_bit as u32,
            linked_handles: self.handles.clone(),
        }
    }
}
