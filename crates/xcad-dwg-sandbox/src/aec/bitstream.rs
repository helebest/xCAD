//! Bounds-checked MSB-first DWG bitstream reader for architectural & MEP custom entities.
//!
//! Guarantees:
//! - Zero panics, zero arithmetic overflows, zero blind pre-allocations.
//! - Supports both `< R2007` codepage `TV` strings (via `encoding_from_dwgcodepage`)
//!   and `>= R2007` UTF-16LE `TU` string sub-streams.
//! - Sanitizes every IEEE-754 `f64` (subnormals `exp == 0` and `NaN`/`±Inf` `exp == 0x7FF` -> `0.0`).

use crate::dxf::encoding_from_dwgcodepage;
use crate::ir::CadCustomEntity;
use encoding_rs::Encoding;
use std::fmt;

/// Maximum vertices allowed in a single 2D curve loop.
pub const MAX_CURVE_LOOP_VERTS: usize = 16_384;
/// Maximum byte length allowed for a single raw string or blob read.
pub const MAX_STRING_UNITS: usize = 65_536;

/// Error returned while decoding an AEC custom entity bitstream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AecError {
    UnexpectedEof,
    UnsupportedVersion(u16),
    UnsupportedFormat(u8),
    InvalidCount(usize),
    InvalidPayload(&'static str),
    RecursionLimit,
}

impl fmt::Display for AecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof => write!(f, "unexpected end of AEC bitstream"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported AEC format version {v}"),
            Self::UnsupportedFormat(v) => write!(f, "unsupported AEC original data format {v}"),
            Self::InvalidCount(n) => write!(f, "invalid AEC collection count {n}"),
            Self::InvalidPayload(msg) => write!(f, "invalid AEC payload: {msg}"),
            Self::RecursionLimit => write!(f, "AEC recursion depth exceeded"),
        }
    }
}

impl std::error::Error for AecError {}

/// Single 2D curve loop vertex with optional polyline bulge (`tan(theta / 4)`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AecCurveVertex2d {
    pub pt: [f64; 2],
    pub bulge: f64,
}

/// Unencrypted 2D curve loop (`is_closed`, `vertices`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AecCurveLoop2d {
    pub is_closed: bool,
    pub vertices: Vec<AecCurveVertex2d>,
}

/// Sanitizes IEEE-754 `f64` bit patterns: subnormals (`exp == 0`) and `NaN`/`±Inf`
/// (`exp == 0x7FF`) normalize to `+0.0`.
#[inline]
#[must_use]
pub fn sanitize_f64_bits(bits: u64) -> f64 {
    let exp = ((bits >> 52) & 0x7FF) as u16;
    if exp == 0 || exp == 0x7FF {
        0.0
    } else {
        f64::from_bits(bits)
    }
}

/// Sanitizes an `f64` value via [`sanitize_f64_bits`].
#[inline]
#[must_use]
pub fn sanitize_f64(v: f64) -> f64 {
    sanitize_f64_bits(v.to_bits())
}

/// MSB-first DWG bitstream reader supporting `< R2007` codepage `TV` strings,
/// `>= R2007` separate `TU` string sub-streams, and ordered handle-slot consumption.
pub struct AecBitStreamReader<'a> {
    buf: &'a [u8],
    bit_pos: usize,
    total_bits: usize,
    dwg_version_code: u16,
    codepage_enc: &'static Encoding,
    has_string_stream: bool,
    str_pos: usize,
    str_end: usize,
    linked_handles: &'a [u64],
    handle_idx: usize,
}

impl<'a> AecBitStreamReader<'a> {
    /// Creates a new bitstream reader over raw bytes with explicit string sub-stream bounds.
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
        // For R2007+ payloads with a trailing string sub-stream, cap the primary cursor at
        // `clamped_start` so optional trailing field reads never consume string sub-stream bits.
        let primary_total_bits = if dwg_version_code >= 27 && active_str_stream {
            clamped_start
        } else {
            entity_total_bits
        };
        Self {
            buf,
            bit_pos: 0,
            total_bits: primary_total_bits,
            dwg_version_code,
            codepage_enc: encoding_from_dwgcodepage(codepage),
            has_string_stream: active_str_stream,
            str_pos: clamped_start,
            str_end: clamped_end,
            linked_handles,
            handle_idx: 0,
        }
    }

    /// Creates a reader directly from a [`CadCustomEntity`] payload and document codepage.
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

    /// Current bit offset in the primary data stream.
    #[inline]
    #[must_use]
    pub const fn bit_pos(&self) -> usize {
        self.bit_pos
    }

    /// Remaining unread bits in the primary data stream.
    #[inline]
    #[must_use]
    pub const fn remaining_bits(&self) -> usize {
        self.total_bits.saturating_sub(self.bit_pos)
    }

    /// Restores the primary bitstream cursor to a previously saved bit offset.
    pub fn set_bit_pos(&mut self, pos: usize) {
        self.bit_pos = pos.min(self.total_bits);
    }

    /// Captures `(bit_pos, str_pos, handle_idx)` for transactional stream probing.
    #[inline]
    #[must_use]
    pub const fn snapshot_all(&self) -> (usize, usize, usize) {
        (self.bit_pos, self.str_pos, self.handle_idx)
    }

    /// Restores `(bit_pos, str_pos, handle_idx)` captured by [`Self::snapshot_all`].
    #[inline]
    pub fn restore_all(&mut self, snap: (usize, usize, usize)) {
        self.bit_pos = snap.0.min(self.total_bits);
        self.str_pos = snap.1.min(self.str_end);
        self.handle_idx = snap.2.min(self.linked_handles.len());
    }

    /// Remaining unread bits in the R2007+ string sub-stream.
    #[inline]
    #[must_use]
    pub const fn str_remaining_bits(&self) -> usize {
        self.str_end.saturating_sub(self.str_pos)
    }

    /// DWG version code (`21..=33`).
    #[inline]
    #[must_use]
    pub const fn dwg_version_code(&self) -> u16 {
        self.dwg_version_code
    }

    /// Reads 1 bit from an arbitrary `(buf, pos, end)` cursor (MSB-first).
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

    /// Reads `n` bits (`0..=32`, MSB-first) from an arbitrary cursor.
    fn read_bits_from(buf: &[u8], pos: &mut usize, end: usize, n: usize) -> Result<u32, AecError> {
        if n > 32 {
            return Err(AecError::InvalidCount(n));
        }
        let Some(next_pos) = pos.checked_add(n) else {
            return Err(AecError::UnexpectedEof);
        };
        if next_pos > end {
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

    /// Reads a single bit (`B`).
    #[inline]
    pub fn read_bit(&mut self) -> Result<u8, AecError> {
        Self::read_bit_from(self.buf, &mut self.bit_pos, self.total_bits)
    }

    /// Reads `n` bits (`0..=32`) MSB-first.
    #[inline]
    pub fn read_bits(&mut self, n: usize) -> Result<u32, AecError> {
        Self::read_bits_from(self.buf, &mut self.bit_pos, self.total_bits, n)
    }

    /// Reads 1 raw byte (`RC`).
    #[inline]
    pub fn read_rc(&mut self) -> Result<u8, AecError> {
        Self::read_rc_from(self.buf, &mut self.bit_pos, self.total_bits)
    }

    /// Reads 1 raw little-endian `u16` (`RS`).
    #[inline]
    pub fn read_rs(&mut self) -> Result<u16, AecError> {
        Self::read_rs_from(self.buf, &mut self.bit_pos, self.total_bits)
    }

    /// Reads 1 raw little-endian `u32` (`RL`).
    #[inline]
    pub fn read_rl(&mut self) -> Result<u32, AecError> {
        let lo = self.read_rs()?;
        let hi = self.read_rs()?;
        Ok(u32::from(lo) | (u32::from(hi) << 16))
    }

    /// Reads 1 raw little-endian IEEE-754 `f64` (`RD`), sanitized against NaN/Inf/subnormals.
    pub fn read_rd(&mut self) -> Result<f64, AecError> {
        let mut bytes = [0u8; 8];
        for slot in &mut bytes {
            *slot = self.read_rc()?;
        }
        Ok(sanitize_f64_bits(u64::from_le_bytes(bytes)))
    }

    /// Reads a DWG bit-short (`BS`).
    #[inline]
    pub fn read_bs(&mut self) -> Result<u16, AecError> {
        Self::read_bs_from(self.buf, &mut self.bit_pos, self.total_bits)
    }

    /// Reads a DWG bit-long (`BL`).
    pub fn read_bl(&mut self) -> Result<i32, AecError> {
        match self.read_bits(2)? {
            0 | 3 => Ok(self.read_rl()? as i32),
            1 => Ok(i32::from(self.read_rc()?)),
            2 => Ok(0),
            _ => unreachable!(),
        }
    }

    /// Reads a DWG bit-double (`BD`).
    pub fn read_bd(&mut self) -> Result<f64, AecError> {
        match self.read_bits(2)? {
            0 => self.read_rd(),
            1 => Ok(1.0),
            2 | 3 => Ok(0.0),
            _ => unreachable!(),
        }
    }

    /// Reads 2 raw doubles (`2RD`, 128 bits with NO 2-bit prefixes).
    pub fn read_2rd(&mut self) -> Result<[f64; 2], AecError> {
        Ok([self.read_rd()?, self.read_rd()?])
    }

    /// Reads 3 bit-doubles (`3BD`).
    pub fn read_3bd(&mut self) -> Result<[f64; 3], AecError> {
        Ok([self.read_bd()?, self.read_bd()?, self.read_bd()?])
    }

    /// Reads a 3D extrusion vector (`BE`): in R2000+ (`dwg_version_code >= 23`),
    /// a `1`-bit shorthand expands to `[0.0, 0.0, 1.0]`.
    pub fn read_be(&mut self) -> Result<[f64; 3], AecError> {
        if self.dwg_version_code >= 23 && self.read_bit()? == 1 {
            Ok([0.0, 0.0, 1.0])
        } else {
            self.read_3bd()
        }
    }

    /// Reads a default-double (`DD`) relative to `default`.
    pub fn read_dd(&mut self, default: f64) -> Result<f64, AecError> {
        let def_bits = default.to_bits();
        match self.read_bits(2)? {
            0 => Ok(sanitize_f64_bits(def_bits)),
            1 => {
                let lo = u64::from(self.read_rl()?);
                Ok(sanitize_f64_bits((def_bits & !0xFFFF_FFFFu64) | lo))
            }
            2 => {
                // DWG DD code 0b10 wire order: bytes 4..6 FIRST (`RS`), then bytes 0..4 (`RL`).
                let b4_5 = u64::from(self.read_rs()?);
                let b0_3 = u64::from(self.read_rl()?);
                Ok(sanitize_f64_bits(
                    (def_bits & !0x0000_FFFF_FFFF_FFFFu64) | (b4_5 << 32) | b0_3,
                ))
            }
            3 => self.read_rd(),
            _ => unreachable!(),
        }
    }

    /// Reads a 2D default-double point (`2DD`).
    pub fn read_2dd(&mut self, default: [f64; 2]) -> Result<[f64; 2], AecError> {
        Ok([self.read_dd(default[0])?, self.read_dd(default[1])?])
    }

    /// Reads `n` raw `RC` bytes with strict pre-allocation bounds checking.
    pub fn read_raw_bytes(&mut self, n: usize) -> Result<Vec<u8>, AecError> {
        let Some(req_bits) = n.checked_mul(8) else {
            return Err(AecError::InvalidCount(n));
        };
        if req_bits > self.remaining_bits() {
            return Err(AecError::UnexpectedEof);
        }
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.read_rc()?);
        }
        Ok(out)
    }

    /// Reads a DWG text string:
    /// - `< R2007` (`dwg_version_code < 27`): `TV` (`BS` byte length + codepage bytes).
    /// - `>= R2007` (`dwg_version_code >= 27`): `TU` from the R2007+ string sub-stream (`BS` UTF-16 unit count + `RS` units).
    pub fn read_string(&mut self) -> Result<String, AecError> {
        if self.dwg_version_code >= 27 {
            if !self.has_string_stream {
                return Ok(String::new());
            }
            let unit_len = usize::from(Self::read_bs_from(
                self.buf,
                &mut self.str_pos,
                self.str_end,
            )?);
            if unit_len > MAX_STRING_UNITS {
                return Err(AecError::InvalidCount(unit_len));
            }
            let Some(req_bits) = unit_len.checked_mul(16) else {
                return Err(AecError::InvalidCount(unit_len));
            };
            if req_bits > self.str_remaining_bits() {
                return Err(AecError::UnexpectedEof);
            }
            let mut units = Vec::with_capacity(unit_len);
            for _ in 0..unit_len {
                units.push(Self::read_rs_from(
                    self.buf,
                    &mut self.str_pos,
                    self.str_end,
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
            if req_bits > self.remaining_bits() {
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

    /// Consumes the next handle slot from `linked_handles` (returns `0` if exhausted).
    /// Handles occupy `0` bits in `entity_bits`.
    #[inline]
    pub fn pop_handle(&mut self) -> u64 {
        if let Some(&h) = self.linked_handles.get(self.handle_idx) {
            self.handle_idx += 1;
            h
        } else {
            0
        }
    }

    /// Reads an unencrypted 2D curve loop (`is_closed: RC`, `n_verts: BS`, `n_verts * {2RD, BD}`).
    pub fn read_curve_loop_2d(&mut self) -> Result<AecCurveLoop2d, AecError> {
        let is_closed = self.read_rc()? != 0;
        let n_verts = usize::from(self.read_bs()?);
        if n_verts > MAX_CURVE_LOOP_VERTS {
            return Err(AecError::InvalidCount(n_verts));
        }
        // Minimum wire bits per vertex: 2RD (128 bits) + BD (at least 2 bits) = 130 bits.
        let Some(req_bits) = n_verts.checked_mul(130) else {
            return Err(AecError::InvalidCount(n_verts));
        };
        if req_bits > self.remaining_bits() {
            return Err(AecError::UnexpectedEof);
        }
        let mut vertices = Vec::with_capacity(n_verts);
        for _ in 0..n_verts {
            let pt = self.read_2rd()?;
            let bulge = self.read_bd()?;
            vertices.push(AecCurveVertex2d { pt, bulge });
        }
        Ok(AecCurveLoop2d {
            is_closed,
            vertices,
        })
    }
}

/// Test-only MSB-first DWG bitstream builder for synthesizing verified test payloads.
#[cfg(test)]
pub(crate) struct AecBitStreamWriter {
    pub data_buf: Vec<u8>,
    pub data_bits: usize,
    pub str_buf: Vec<u8>,
    pub str_bits: usize,
    pub dwg_version_code: u16,
    pub codepage_enc: &'static Encoding,
    pub handles: Vec<u64>,
}

#[cfg(test)]
impl AecBitStreamWriter {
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

    pub fn write_bit(&mut self, b: u8) {
        Self::push_bit_to(&mut self.data_buf, &mut self.data_bits, b);
    }

    pub fn write_bits(&mut self, val: u32, n: usize) {
        Self::push_bits_to(&mut self.data_buf, &mut self.data_bits, val, n);
    }

    pub fn write_rc(&mut self, v: u8) {
        Self::push_rc_to(&mut self.data_buf, &mut self.data_bits, v);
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

    pub fn write_bl(&mut self, v: i32) {
        if v == 0 {
            self.write_bits(2, 2);
        } else if (0..256).contains(&v) {
            self.write_bits(1, 2);
            self.write_rc(v as u8);
        } else {
            self.write_bits(0, 2);
            self.write_rl(v as u32);
        }
    }

    pub fn write_bd(&mut self, v: f64) {
        if v == 0.0 && v.to_bits() == 0 {
            self.write_bits(2, 2);
        } else if v == 1.0 {
            self.write_bits(1, 2);
        } else {
            self.write_bits(0, 2);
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

    pub fn write_be(&mut self, v: [f64; 3]) {
        if self.dwg_version_code >= 23 && v == [0.0, 0.0, 1.0] {
            self.write_bit(1);
        } else {
            if self.dwg_version_code >= 23 {
                self.write_bit(0);
            }
            self.write_3bd(v);
        }
    }

    pub fn write_string(&mut self, s: &str) {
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

    pub fn write_raw_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_rc(b);
        }
    }

    pub fn push_handle(&mut self, h: u64) {
        self.handles.push(h);
    }

    pub fn write_curve_loop_2d(&mut self, is_closed: bool, verts: &[([f64; 2], f64)]) {
        self.write_rc(u8::from(is_closed));
        self.write_bs(verts.len() as u16);
        for &(pt, bulge) in verts {
            self.write_2rd(pt);
            self.write_bd(bulge);
        }
    }

    /// Assembles the final [`CadCustomEntity`] (packing the R2007+ string sub-stream when present).
    pub fn finish(&self, dxf_class_name: &str) -> CadCustomEntity {
        let mut combined = self.data_buf.clone();
        let mut total_bits = self.data_bits;
        let mut has_string_stream = false;
        let mut str_start_bit = 0usize;
        let mut str_end_bit = 0usize;

        if self.dwg_version_code >= 27 && self.str_bits > 0 {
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
        }

        CadCustomEntity {
            dxf_class_name: dxf_class_name.to_string(),
            dwg_version_code: self.dwg_version_code,
            original_data_format: 0,
            proxy_graphics: Vec::new(),
            entity_bits: combined,
            num_entity_bits: total_bits as u32,
            has_string_stream,
            str_start_bit: str_start_bit as u32,
            str_end_bit: str_end_bit as u32,
            linked_handles: self.handles.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_decodes_pre_r2007_cp936_and_r2007_string_substream_and_primitives() {
        // 1. Pre-R2007 (ver=23, ANSI_936)
        let mut w23 = AecBitStreamWriter::new(23, "ANSI_936");
        w23.write_rc(0x5A);
        w23.write_bs(256);
        w23.write_bl(-42);
        w23.write_2rd([12.5, -34.25]);
        w23.write_3bd([1.0, 0.0, 99.5]);
        w23.write_be([0.0, 0.0, 1.0]);
        w23.write_string("剪力墙-1");
        w23.write_curve_loop_2d(true, &[([0.0, 0.0], 0.0), ([100.0, 0.0], 0.5)]);
        w23.push_handle(0x101);
        w23.push_handle(0);
        w23.push_handle(0x102);

        let ent23 = w23.finish("TEST_ENT");
        let mut r23 = AecBitStreamReader::from_custom_entity(&ent23, "ANSI_936");
        assert_eq!(r23.read_rc().unwrap(), 0x5A);
        assert_eq!(r23.read_bs().unwrap(), 256);
        assert_eq!(r23.read_bl().unwrap(), -42);
        assert_eq!(r23.read_2rd().unwrap(), [12.5, -34.25]);
        assert_eq!(r23.read_3bd().unwrap(), [1.0, 0.0, 99.5]);
        assert_eq!(r23.read_be().unwrap(), [0.0, 0.0, 1.0]);
        assert_eq!(r23.read_string().unwrap(), "剪力墙-1");
        let loop2d = r23.read_curve_loop_2d().unwrap();
        assert!(loop2d.is_closed);
        assert_eq!(loop2d.vertices.len(), 2);
        assert_eq!(loop2d.vertices[1].pt, [100.0, 0.0]);
        assert!((loop2d.vertices[1].bulge - 0.5).abs() < 1e-12);
        assert_eq!(r23.pop_handle(), 0x101);
        assert_eq!(r23.pop_handle(), 0);
        assert_eq!(r23.pop_handle(), 0x102);
        assert_eq!(r23.pop_handle(), 0);

        // 2. R2007+ (ver=29) with separate UTF-16LE string sub-stream
        let mut w29 = AecBitStreamWriter::new(29, "ANSI_1252");
        w29.write_bs(42);
        w29.write_string("建筑平面-A1");
        w29.write_string("Normal$vector3d");
        let ent29 = w29.finish("TEST_ENT");
        assert!(ent29.has_string_stream);
        let mut r29 = AecBitStreamReader::from_custom_entity(&ent29, "ANSI_1252");
        assert_eq!(r29.read_bs().unwrap(), 42);
        assert_eq!(r29.read_string().unwrap(), "建筑平面-A1");
        assert_eq!(r29.read_string().unwrap(), "Normal$vector3d");
    }

    #[test]
    fn reader_sanitizes_nan_inf_subnormal_and_blocks_huge_curve_loop_prealloc() {
        let mut w = AecBitStreamWriter::new(23, "ANSI_1252");
        w.write_rd(f64::NAN);
        w.write_rd(f64::INFINITY);
        w.write_rd(f64::from_bits(1)); // subnormal
                                       // Malicious curve loop claiming 5000 vertices with 0 bytes left
        w.write_rc(1);
        w.write_bs(5000);
        let ent = w.finish("TEST_ENT");
        let mut r = AecBitStreamReader::from_custom_entity(&ent, "ANSI_1252");
        assert_eq!(r.read_rd().unwrap(), 0.0);
        assert_eq!(r.read_rd().unwrap(), 0.0);
        assert_eq!(r.read_rd().unwrap(), 0.0);
        assert_eq!(r.read_curve_loop_2d(), Err(AecError::UnexpectedEof));
    }

    #[test]
    fn dd_code_0b10_reads_bytes_4_5_before_bytes_0_3_and_r2007_primary_stops_at_str_start() {
        // Build a default f64 and a target f64 sharing bytes 6..8 (top 16 bits identical),
        // differing in bytes 0..6 so DD code 0b10 applies.
        let default = 100.0f64;
        let target_bits = (default.to_bits() & 0xFFFF_0000_0000_0000u64) | 0x0000_1234_5678_9ABCu64;
        let target = f64::from_bits(target_bits);
        let b4_5 = ((target_bits >> 32) & 0xFFFF) as u16;
        let b0_3 = (target_bits & 0xFFFF_FFFF) as u32;

        let mut w = AecBitStreamWriter::new(29, "ANSI_1252");
        w.write_bits(2, 2); // DD prefix 0b10
        w.write_rs(b4_5); // bytes 4..6 FIRST per DWG wire spec!
        w.write_rl(b0_3); // bytes 0..4 SECOND!
        w.write_string("R2007_LABEL");

        let ent = w.finish("TEST_DD");
        assert!(ent.has_string_stream);
        let mut r = AecBitStreamReader::from_custom_entity(&ent, "ANSI_1252");
        let got = r.read_dd(default).expect("DD code 0b10 must decode");
        assert_eq!(got.to_bits(), target.to_bits());
        // Primary data cursor MUST stop cleanly at str_start_bit (0 primary bits remaining)!
        assert_eq!(r.remaining_bits(), 0);
        assert_eq!(r.read_rc(), Err(AecError::UnexpectedEof));
        // String sub-stream remains intact and readable.
        assert_eq!(r.read_string().unwrap(), "R2007_LABEL");
    }
}
