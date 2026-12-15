//! Bounds-checked MSB-first DWG bitstream primitives and dual-stream object reader.

use crate::ir::{CadColor, CadLineweight, SandboxError};
use encoding_rs::Encoding;

/// Maximum byte length allowed for a single DWG text/binary field read (`4 MiB`).
const MAX_FIELD_BYTES: usize = 4 * 1024 * 1024;

/// Standard 32-entry DWG 5-bit lineweight table in units of `0.01 mm`
/// (`-1` = ByLayer, `-2` = ByBlock, `-3` = Default).
const DWG_LINEWEIGHT_TABLE: [i16; 32] = [
    0, 5, 9, 13, 15, 18, 20, 25, 30, 35, // 0..=9
    40, 50, 53, 60, 70, 80, 90, 100, 106, 120, // 10..=19
    140, 158, 200, 211, // 20..=23
    0, 0, 0, 0, 0,  // 24..=28 (reserved)
    -1, // 29 = ByLayer
    -2, // 30 = ByBlock
    -3, // 31 = Default
];

/// Supported binary DWG format releases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DwgRelease {
    R2000, // AC1015
    R2004, // AC1018
    R2010, // AC1024
    R2013, // AC1027
    R2018, // AC1032
}

impl DwgRelease {
    /// Parses a 6-byte `AC10xx` DWG version header.
    ///
    /// Returns `SandboxError::UnsupportedFormat` for unsupported releases (`< AC1015`, `AC1021`, etc.).
    pub fn from_magic(magic: &[u8]) -> Result<Self, SandboxError> {
        if magic.len() < 6 || &magic[0..4] != b"AC10" {
            return Err(SandboxError::MalformedInput(
                "input does not start with valid AC10xx DWG magic".to_string(),
            ));
        }
        match &magic[0..6] {
            b"AC1015" => Ok(Self::R2000),
            b"AC1018" => Ok(Self::R2004),
            b"AC1024" => Ok(Self::R2010),
            b"AC1027" => Ok(Self::R2013),
            b"AC1032" => Ok(Self::R2018),
            other => {
                let tag = core::str::from_utf8(other).unwrap_or("unknown");
                Err(SandboxError::UnsupportedFormat(format!(
                    "unsupported DWG version {tag} (supported: AC1015, AC1018, AC1024, AC1027, AC1032)"
                )))
            }
        }
    }

    #[must_use]
    pub const fn version_str(self) -> &'static str {
        match self {
            Self::R2000 => "AC1015",
            Self::R2004 => "AC1018",
            Self::R2010 => "AC1024",
            Self::R2013 => "AC1027",
            Self::R2018 => "AC1032",
        }
    }

    #[must_use]
    pub const fn dwg_version_code(self) -> u16 {
        match self {
            Self::R2000 => 23,
            Self::R2004 => 25,
            Self::R2010 => 29,
            Self::R2013 => 31,
            Self::R2018 => 33,
        }
    }

    #[must_use]
    pub const fn is_r2007_plus(self) -> bool {
        matches!(self, Self::R2010 | Self::R2013 | Self::R2018)
    }

    #[must_use]
    pub const fn is_r2004_plus(self) -> bool {
        !matches!(self, Self::R2000)
    }

    #[must_use]
    pub const fn is_r2010_plus(self) -> bool {
        matches!(self, Self::R2010 | Self::R2013 | Self::R2018)
    }

    #[must_use]
    pub const fn is_r2013_plus(self) -> bool {
        matches!(self, Self::R2013 | Self::R2018)
    }

    #[must_use]
    pub const fn is_r2018_plus(self) -> bool {
        matches!(self, Self::R2018)
    }
}

/// Decoded DWG handle reference before relative resolution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DwgHandleRef {
    pub code: u8,
    pub size: u8,
    pub value: u64,
}

impl DwgHandleRef {
    /// Resolves a potentially relative handle reference against `base_handle`.
    #[must_use]
    pub const fn resolve(self, base_handle: u64) -> u64 {
        if self.size == 0 && self.code < 6 {
            return 0;
        }
        match self.code {
            6 => base_handle.saturating_add(1),
            8 => base_handle.saturating_sub(1),
            10 => base_handle.saturating_add(self.value),
            12 => base_handle.saturating_sub(self.value),
            _ => self.value,
        }
    }
}

/// Decoded DWG color (`CMC` or entity `ENC`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DwgColorValue {
    pub index: i16,
    pub rgb: u32,
    pub method: u8,
    pub flag: u16,
    pub alpha_type: u8,
    pub alpha: u8,
}

impl DwgColorValue {
    #[must_use]
    pub fn to_cad_color(self) -> CadColor {
        let method = if self.method != 0 {
            self.method
        } else {
            ((self.rgb >> 24) & 0xFF) as u8
        };
        if method == 0xC2 {
            let rgb = self.rgb & 0x00FF_FFFF;
            return CadColor::TrueColor([
                ((rgb >> 16) & 0xFF) as u8,
                ((rgb >> 8) & 0xFF) as u8,
                (rgb & 0xFF) as u8,
            ]);
        }
        let aci = match method {
            0xC0 => 256,
            0xC1 => 0,
            0xC3 => {
                let low24 = self.rgb & 0x00FF_FFFF;
                if low24 == 0x100 {
                    256
                } else if low24 == 0 {
                    0
                } else {
                    (self.rgb & 0xFF) as i16
                }
            }
            _ => self.index,
        };
        CadColor::from_cad_values(aci, None)
    }

    #[must_use]
    pub const fn effective_alpha(self) -> u8 {
        if self.alpha_type == 3 {
            self.alpha
        } else {
            255
        }
    }
}

/// Converts a DWG 5-bit lineweight index into `CadLineweight` (`0.01 mm` units).
#[must_use]
pub fn decode_dwg_lineweight(raw: u8) -> CadLineweight {
    CadLineweight::from_dxf_370(DWG_LINEWEIGHT_TABLE[(raw & 0x1F) as usize])
}

/// Sanitizes IEEE-754 doubles to ensure non-finite values never propagate downstream.
#[inline]
#[must_use]
pub fn sanitize_f64(v: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// Computes a checked 64-bit relative bit cursor step without 32-bit signed/unsigned wrap.
pub fn advance_bit_cursor_u64(bit_pos: u64, bit_end: u64, delta: i64) -> Result<u64, SandboxError> {
    if delta < 0 {
        let back = delta.unsigned_abs();
        if back > bit_pos {
            return Err(SandboxError::MalformedInput(
                "DWG bit cursor underflow".into(),
            ));
        }
        Ok(bit_pos - back)
    } else {
        let next = bit_pos
            .checked_add(delta as u64)
            .ok_or_else(|| SandboxError::MalformedInput("DWG bit offset overflow".into()))?;
        if next > bit_end {
            return Err(SandboxError::MalformedInput(
                "DWG bit position out of bounds".into(),
            ));
        }
        Ok(next)
    }
}

/// Bounds-checked MSB-first 64-bit-addressed bit reader over a byte slice.
#[derive(Clone, Debug)]
pub struct DwgBitReader<'a> {
    data: &'a [u8],
    bit_pos: u64,
    bit_end: u64,
}

impl<'a> DwgBitReader<'a> {
    #[must_use]
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            bit_pos: 0,
            bit_end: (data.len() as u64).saturating_mul(8),
        }
    }

    #[must_use]
    pub fn with_bit_range(data: &'a [u8], start_bit: usize, end_bit: usize) -> Self {
        Self::with_bit_range_u64(data, start_bit as u64, end_bit as u64)
    }

    #[must_use]
    pub fn with_bit_range_u64(data: &'a [u8], start_bit: u64, end_bit: u64) -> Self {
        let max_bits = (data.len() as u64).saturating_mul(8);
        let end = end_bit.min(max_bits);
        let start = start_bit.min(end);
        Self {
            data,
            bit_pos: start,
            bit_end: end,
        }
    }

    #[must_use]
    pub const fn data(&self) -> &'a [u8] {
        self.data
    }

    #[must_use]
    pub const fn bit_pos(&self) -> usize {
        self.bit_pos as usize
    }

    #[must_use]
    pub const fn bit_pos_u64(&self) -> u64 {
        self.bit_pos
    }

    #[must_use]
    pub const fn bit_end(&self) -> usize {
        self.bit_end as usize
    }

    #[must_use]
    pub const fn bit_end_u64(&self) -> u64 {
        self.bit_end
    }

    #[must_use]
    pub const fn remaining_bits(&self) -> usize {
        self.remaining_bits_u64() as usize
    }

    #[must_use]
    pub const fn remaining_bits_u64(&self) -> u64 {
        self.bit_end.saturating_sub(self.bit_pos)
    }

    pub fn set_bit_pos(&mut self, pos: usize) -> Result<(), SandboxError> {
        self.set_bit_pos_u64(pos as u64)
    }

    pub fn set_bit_pos_u64(&mut self, pos: u64) -> Result<(), SandboxError> {
        if pos > self.bit_end {
            return Err(SandboxError::MalformedInput(
                "DWG bit position out of bounds".into(),
            ));
        }
        self.bit_pos = pos;
        Ok(())
    }

    pub fn advance_bits_i64(&mut self, delta: i64) -> Result<(), SandboxError> {
        self.bit_pos = advance_bit_cursor_u64(self.bit_pos, self.bit_end, delta)?;
        Ok(())
    }

    pub fn skip_bits(&mut self, count: usize) -> Result<(), SandboxError> {
        let next = self
            .bit_pos
            .checked_add(count as u64)
            .ok_or_else(|| SandboxError::MalformedInput("DWG bit offset overflow".into()))?;
        self.set_bit_pos_u64(next)
    }

    #[inline]
    fn read_bit_raw(&mut self) -> Result<u8, SandboxError> {
        if self.bit_pos >= self.bit_end {
            return Err(SandboxError::MalformedInput(
                "unexpected end of DWG bitstream".into(),
            ));
        }
        let byte_idx = usize::try_from(self.bit_pos >> 3)
            .map_err(|_| SandboxError::MalformedInput("DWG bitstream out of bounds".into()))?;
        let bit_off = (self.bit_pos & 7) as u8;
        let byte = *self
            .data
            .get(byte_idx)
            .ok_or_else(|| SandboxError::MalformedInput("DWG bitstream out of bounds".into()))?;
        self.bit_pos += 1;
        Ok((byte >> (7 - bit_off)) & 1)
    }

    /// Reads `count` bits (`0..=64`) in MSB-first order.
    pub fn read_bits_u64(&mut self, count: usize) -> Result<u64, SandboxError> {
        if count > 64 || (count as u64) > self.remaining_bits_u64() {
            return Err(SandboxError::MalformedInput(
                "DWG bitstream underflow".into(),
            ));
        }
        let mut out = 0u64;
        for _ in 0..count {
            out = (out << 1) | u64::from(self.read_bit_raw()?);
        }
        Ok(out)
    }

    #[inline]
    pub fn read_b(&mut self) -> Result<bool, SandboxError> {
        Ok(self.read_bit_raw()? != 0)
    }

    #[inline]
    pub fn read_bb(&mut self) -> Result<u8, SandboxError> {
        if self.remaining_bits_u64() < 2 {
            return Err(SandboxError::MalformedInput(
                "DWG bitstream underflow reading BB".into(),
            ));
        }
        let b0 = self.read_bit_raw()?;
        let b1 = self.read_bit_raw()?;
        Ok((b0 << 1) | b1)
    }

    /// Reads a 3-bit unsigned integer (used by `BLL`).
    #[inline]
    pub fn read_3b(&mut self) -> Result<u8, SandboxError> {
        let hi = self.read_bb()?;
        let lo = self.read_bit_raw()?;
        Ok((hi << 1) | lo)
    }

    /// Reads one unaligned byte (`RC`).
    #[inline]
    pub fn read_rc(&mut self) -> Result<u8, SandboxError> {
        if self.remaining_bits_u64() < 8 {
            return Err(SandboxError::MalformedInput(
                "DWG bitstream underflow reading RC".into(),
            ));
        }
        let byte_idx = usize::try_from(self.bit_pos >> 3)
            .map_err(|_| SandboxError::MalformedInput("DWG RC out of bounds".into()))?;
        let shift = (self.bit_pos & 7) as u8;
        self.bit_pos += 8;
        if shift == 0 {
            self.data
                .get(byte_idx)
                .copied()
                .ok_or_else(|| SandboxError::MalformedInput("DWG RC out of bounds".into()))
        } else {
            let hi = *self
                .data
                .get(byte_idx)
                .ok_or_else(|| SandboxError::MalformedInput("DWG RC hi out of bounds".into()))?;
            let lo = *self
                .data
                .get(byte_idx + 1)
                .ok_or_else(|| SandboxError::MalformedInput("DWG RC lo out of bounds".into()))?;
            Ok((hi << shift) | (lo >> (8 - shift)))
        }
    }

    /// Reads a raw little-endian 16-bit unsigned integer (`RS`).
    #[inline]
    pub fn read_rs(&mut self) -> Result<u16, SandboxError> {
        let b0 = self.read_rc()?;
        let b1 = self.read_rc()?;
        Ok(u16::from_le_bytes([b0, b1]))
    }

    /// Reads a raw big-endian 16-bit unsigned integer (`RS_BE`).
    #[inline]
    pub fn read_rs_be(&mut self) -> Result<u16, SandboxError> {
        let b0 = self.read_rc()?;
        let b1 = self.read_rc()?;
        Ok(u16::from_be_bytes([b0, b1]))
    }

    /// Reads a raw little-endian 32-bit unsigned integer (`RL`).
    #[inline]
    pub fn read_rl(&mut self) -> Result<u32, SandboxError> {
        let b0 = self.read_rc()?;
        let b1 = self.read_rc()?;
        let b2 = self.read_rc()?;
        let b3 = self.read_rc()?;
        Ok(u32::from_le_bytes([b0, b1, b2, b3]))
    }

    /// Reads a raw little-endian 64-bit unsigned integer (`RLL`).
    #[inline]
    pub fn read_rll(&mut self) -> Result<u64, SandboxError> {
        let mut buf = [0u8; 8];
        for slot in &mut buf {
            *slot = self.read_rc()?;
        }
        Ok(u64::from_le_bytes(buf))
    }

    /// Reads a raw IEEE-754 little-endian double (`RD`), sanitizing non-finite values to `0.0`.
    #[inline]
    pub fn read_rd(&mut self) -> Result<f64, SandboxError> {
        Ok(sanitize_f64(f64::from_bits(self.read_rll()?)))
    }

    /// Reads a 2D raw double point (`2RD`).
    #[inline]
    pub fn read_2rd(&mut self) -> Result<[f64; 2], SandboxError> {
        Ok([self.read_rd()?, self.read_rd()?])
    }

    /// Reads a 3D raw double point (`3RD`).
    #[inline]
    pub fn read_3rd(&mut self) -> Result<[f64; 3], SandboxError> {
        Ok([self.read_rd()?, self.read_rd()?, self.read_rd()?])
    }

    /// Reads a bit-short (`BS`): `00` -> `RS`, `01` -> `RC`, `10` -> `0`, `11` -> `256`.
    #[inline]
    pub fn read_bs(&mut self) -> Result<u16, SandboxError> {
        match self.read_bb()? {
            0 => self.read_rs(),
            1 => Ok(u16::from(self.read_rc()?)),
            2 => Ok(0),
            _ => Ok(256),
        }
    }

    /// Reads a bit-long (`BL`): `00` -> `RL`, `01` -> `RC`, `10` -> `0`, `11` -> `256`.
    #[inline]
    pub fn read_bl(&mut self) -> Result<u32, SandboxError> {
        match self.read_bb()? {
            0 => self.read_rl(),
            1 => Ok(u32::from(self.read_rc()?)),
            2 => Ok(0),
            _ => Ok(256),
        }
    }

    /// Reads a bit-longlong (`BLL`, R2010+): 3-bit byte count `len` followed by `len` LE bytes.
    #[inline]
    pub fn read_bll(&mut self) -> Result<u64, SandboxError> {
        let len = usize::from(self.read_3b()?);
        let mut out = 0u64;
        for i in 0..len {
            let b = self.read_rc()?;
            out |= u64::from(b) << (8 * i);
        }
        Ok(out)
    }

    /// Reads an R2010+ compact object type (`OT`/`BOT`).
    #[inline]
    pub fn read_bot(&mut self) -> Result<u16, SandboxError> {
        match self.read_bb()? {
            0 => Ok(u16::from(self.read_rc()?)),
            1 => Ok(u16::from(self.read_rc()?) + 0x01F0),
            _ => self.read_rs(),
        }
    }

    /// Reads a bit-double (`BD`): `00` -> `RD`, `01` -> `1.0`, `10` -> `0.0`, `11` -> `0.0`.
    #[inline]
    pub fn read_bd(&mut self) -> Result<f64, SandboxError> {
        match self.read_bb()? {
            0 => self.read_rd(),
            1 => Ok(1.0),
            _ => Ok(0.0),
        }
    }

    /// Reads a 2D bit-double point (`2BD`).
    #[inline]
    pub fn read_2bd(&mut self) -> Result<[f64; 2], SandboxError> {
        Ok([self.read_bd()?, self.read_bd()?])
    }

    /// Reads a 3D bit-double point (`3BD`).
    #[inline]
    pub fn read_3bd(&mut self) -> Result<[f64; 3], SandboxError> {
        Ok([self.read_bd()?, self.read_bd()?, self.read_bd()?])
    }

    /// Reads a bit-double with default (`DD`).
    pub fn read_dd(&mut self, default_val: f64) -> Result<f64, SandboxError> {
        match self.read_bb()? {
            0 => Ok(sanitize_f64(default_val)),
            1 => {
                let mut bytes = default_val.to_le_bytes();
                for slot in bytes.iter_mut().take(4) {
                    *slot = self.read_rc()?;
                }
                Ok(sanitize_f64(f64::from_le_bytes(bytes)))
            }
            2 => {
                let mut bytes = default_val.to_le_bytes();
                const ORDER: [usize; 6] = [4, 5, 0, 1, 2, 3];
                for idx in ORDER {
                    bytes[idx] = self.read_rc()?;
                }
                Ok(sanitize_f64(f64::from_le_bytes(bytes)))
            }
            _ => self.read_rd(),
        }
    }

    /// Reads a bit-thickness (`BT`, R2000+): `1` -> `0.0`, `0` -> `BD`.
    #[inline]
    pub fn read_bt(&mut self) -> Result<f64, SandboxError> {
        if self.read_b()? {
            Ok(0.0)
        } else {
            self.read_bd()
        }
    }

    /// Reads a bit-extrusion (`BE`, R2000+): `1` -> `[0, 0, 1]`, `0` -> `3BD` (normalized on Z axis).
    #[inline]
    pub fn read_be(&mut self) -> Result<[f64; 3], SandboxError> {
        if self.read_b()? {
            Ok([0.0, 0.0, 1.0])
        } else {
            let x = self.read_bd()?;
            let y = self.read_bd()?;
            let mut z = self.read_bd()?;
            if x == 0.0 && y == 0.0 {
                z = if z <= 0.0 { -1.0 } else { 1.0 };
            }
            Ok([x, y, z])
        }
    }

    /// Reads a modular short (`MS`, up to 2 LE 16-bit words, bit 15 = continuation).
    pub fn read_ms(&mut self) -> Result<u32, SandboxError> {
        let mut result = 0u32;
        for word_idx in 0..2u32 {
            let word = self.read_rs()?;
            result |= u32::from(word & 0x7FFF) << (15 * word_idx);
            if (word & 0x8000) == 0 {
                return Ok(result);
            }
        }
        Err(SandboxError::MalformedInput(
            "DWG modular short exceeded 2 words".into(),
        ))
    }

    /// Reads a signed modular char (`MC`, up to 5 bytes, bit 7 = continuation, final bit 6 = sign).
    pub fn read_mc(&mut self) -> Result<i32, SandboxError> {
        let mut accum = 0u64;
        for idx in 0..5u32 {
            let mut b = self.read_rc()?;
            if (b & 0x80) == 0 {
                let negative = (b & 0x40) != 0;
                if negative {
                    b &= 0x3F;
                }
                accum |= u64::from(b) << (7 * idx);
                if accum > i32::MAX as u64 {
                    return Err(SandboxError::MalformedInput(
                        "DWG modular char overflow".into(),
                    ));
                }
                let val = accum as i32;
                return Ok(if negative { -val } else { val });
            }
            accum |= u64::from(b & 0x7F) << (7 * idx);
        }
        Err(SandboxError::MalformedInput(
            "DWG modular char exceeded 5 bytes".into(),
        ))
    }

    /// Reads a signed modular char (`MC`, up to 10 bytes, bit 7 = continuation, final bit 6 = sign)
    /// into a full 64-bit signed integer (`i64`), supporting object streams larger than `256 MiB`.
    pub fn read_mc_i64(&mut self) -> Result<i64, SandboxError> {
        let mut accum = 0u64;
        for idx in 0..10u32 {
            let b = self.read_rc()?;
            if (b & 0x80) == 0 {
                let negative = (b & 0x40) != 0;
                let low6 = u64::from(b & 0x3F);
                if idx == 9 {
                    if low6 == 0 {
                        let val = accum as i64;
                        return Ok(if negative { -val } else { val });
                    }
                    if low6 == 1 && accum == 0 && negative {
                        return Ok(i64::MIN);
                    }
                    return Err(SandboxError::MalformedInput(
                        "DWG 64-bit modular char overflow".into(),
                    ));
                }
                accum |= low6 << (7 * idx);
                if accum > i64::MAX as u64 {
                    if negative && accum == (i64::MAX as u64) + 1 {
                        return Ok(i64::MIN);
                    }
                    return Err(SandboxError::MalformedInput(
                        "DWG 64-bit modular char overflow".into(),
                    ));
                }
                let val = accum as i64;
                return Ok(if negative { -val } else { val });
            }
            if idx == 9 {
                return Err(SandboxError::MalformedInput(
                    "DWG 64-bit modular char exceeded 10 bytes".into(),
                ));
            }
            accum |= u64::from(b & 0x7F) << (7 * idx);
        }
        Err(SandboxError::MalformedInput(
            "DWG 64-bit modular char exceeded 10 bytes".into(),
        ))
    }

    /// Reads an unsigned modular char (`UMC`, up to 10 bytes, bit 7 = continuation).
    pub fn read_umc(&mut self) -> Result<u64, SandboxError> {
        let mut accum = 0u64;
        for idx in 0..10u32 {
            let b = self.read_rc()?;
            if idx == 9 && b > 1 {
                return Err(SandboxError::MalformedInput(
                    "DWG unsigned modular char overflow".into(),
                ));
            }
            accum |= u64::from(b & 0x7F) << (7 * idx);
            if (b & 0x80) == 0 {
                return Ok(accum);
            }
        }
        Err(SandboxError::MalformedInput(
            "DWG unsigned modular char exceeded 10 bytes".into(),
        ))
    }

    /// Reads a DWG handle reference (`H`: 4-bit code, 4-bit byte count, big-endian bytes).
    pub fn read_h(&mut self) -> Result<DwgHandleRef, SandboxError> {
        let header = self.read_rc()?;
        let code = (header >> 4) & 0x0F;
        let size = header & 0x0F;
        if size > 8 {
            return Err(SandboxError::MalformedInput(format!(
                "invalid DWG handle byte size {size}"
            )));
        }
        let mut value = 0u64;
        for _ in 0..size {
            value = (value << 8) | u64::from(self.read_rc()?);
        }
        Ok(DwgHandleRef { code, size, value })
    }

    /// Reads `n` raw bytes (`TF`) into a newly allocated vector (capped at `MAX_FIELD_BYTES`).
    pub fn read_bytes(&mut self, n: usize) -> Result<Vec<u8>, SandboxError> {
        self.read_bytes_capped(n, MAX_FIELD_BYTES)
    }

    /// Reads `n` raw bytes (`TF`) into a newly allocated vector with an explicit byte cap.
    pub fn read_bytes_capped(&mut self, n: usize, cap: usize) -> Result<Vec<u8>, SandboxError> {
        if n > cap {
            return Err(SandboxError::MalformedInput(format!(
                "DWG byte field length {n} exceeds cap {cap}"
            )));
        }
        let need_bits = (n as u64)
            .checked_mul(8)
            .ok_or_else(|| SandboxError::MalformedInput("DWG byte count overflow".into()))?;
        if need_bits > self.remaining_bits_u64() {
            return Err(SandboxError::MalformedInput(
                "DWG bitstream underflow reading fixed bytes".into(),
            ));
        }
        if (self.bit_pos & 7) == 0 {
            let start = usize::try_from(self.bit_pos >> 3).map_err(|_| {
                SandboxError::MalformedInput("DWG byte slice start overflow".into())
            })?;
            let end = start + n;
            self.bit_pos += need_bits;
            return Ok(self.data[start..end].to_vec());
        }
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.read_rc()?);
        }
        Ok(out)
    }

    /// Reads a pre-R2007 length-prefixed legacy text string (`TV`: `BS` byte count + codepage bytes).
    pub fn read_tv(&mut self, enc: &'static Encoding) -> Result<String, SandboxError> {
        let len = usize::from(self.read_bs()?);
        if len == 0 {
            return Ok(String::new());
        }
        let raw = self.read_bytes(len)?;
        let trimmed = match raw.iter().position(|&b| b == 0) {
            Some(nul) => &raw[..nul],
            None => &raw[..],
        };
        if trimmed.is_empty() {
            return Ok(String::new());
        }
        let (decoded, _, _) = enc.decode(trimmed);
        Ok(decoded.into_owned())
    }

    /// Reads an R2007+ length-prefixed UTF-16LE text string (`TU`: `BS` code-unit count + UTF-16LE).
    pub fn read_tu(&mut self) -> Result<String, SandboxError> {
        let units = usize::from(self.read_bs()?);
        if units == 0 {
            return Ok(String::new());
        }
        let byte_len = units.saturating_mul(2);
        let raw = self.read_bytes(byte_len)?;
        let mut utf16 = Vec::with_capacity(units);
        for chunk in raw.as_chunks::<2>().0 {
            let u = u16::from_le_bytes(*chunk);
            if u == 0 {
                break;
            }
            utf16.push(u);
        }
        Ok(String::from_utf16_lossy(&utf16))
    }

    /// Reads version-aware text `T`: `TU` from `str_reader` on R2007+, or `TV` from `self` on `< R2007`.
    pub fn read_text(
        &mut self,
        release: DwgRelease,
        str_reader: Option<&mut DwgBitReader<'a>>,
        enc: &'static Encoding,
    ) -> Result<String, SandboxError> {
        if release.is_r2007_plus() {
            if let Some(sr) = str_reader {
                if sr.remaining_bits() >= 2 {
                    return sr.read_tu();
                }
            }
            Ok(String::new())
        } else {
            self.read_tv(enc)
        }
    }

    /// Reads a DWG `CMC` color record (used by `LAYER` and `HEADER` variables).
    pub fn read_cmc(
        &mut self,
        release: DwgRelease,
        mut str_reader: Option<&mut DwgBitReader<'a>>,
        enc: &'static Encoding,
    ) -> Result<DwgColorValue, SandboxError> {
        let index = self.read_bs()? as i16;
        if !release.is_r2004_plus() {
            return Ok(DwgColorValue {
                index,
                rgb: 0,
                method: 0,
                flag: 0,
                alpha_type: 0,
                alpha: 255,
            });
        }
        let rgb = self.read_bl()?;
        let method = ((rgb >> 24) & 0xFF) as u8;
        let flag = self.read_rc()?;
        if flag < 4 {
            if (flag & 1) != 0 {
                let _name = self.read_text(release, str_reader.as_deref_mut(), enc)?;
            }
            if (flag & 2) != 0 {
                let _book = self.read_text(release, str_reader, enc)?;
            }
        }
        Ok(DwgColorValue {
            index,
            rgb,
            method,
            flag: u16::from(flag),
            alpha_type: 0,
            alpha: 255,
        })
    }

    /// Reads an entity `ENC` color record (used in common entity data).
    ///
    /// Note: when `(flag & 0x40) != 0` on R2004+, the corresponding color handle resides
    /// in the entity handle stream and is consumed during common entity handle parsing.
    pub fn read_enc(&mut self, release: DwgRelease) -> Result<DwgColorValue, SandboxError> {
        if !release.is_r2004_plus() {
            let index = self.read_bs()? as i16;
            return Ok(DwgColorValue {
                index,
                rgb: 0,
                method: 0,
                flag: 0,
                alpha_type: 0,
                alpha: 255,
            });
        }
        let raw = self.read_bs()?;
        let flag = raw >> 8;
        let index = (raw & 0x01FF) as i16;
        let mut rgb = 0u32;
        let mut method = 0u8;
        let mut alpha_type = 0u8;
        let mut alpha = 255u8;

        if (flag & 0x40) == 0 && (flag & 0x80) != 0 {
            rgb = self.read_bl()?;
            method = ((rgb >> 24) & 0xFF) as u8;
        }
        if (flag & 0x20) != 0 {
            let alpha_raw = self.read_bl()?;
            alpha_type = ((alpha_raw >> 24) & 0xFF) as u8;
            alpha = (alpha_raw & 0xFF) as u8;
        }
        if (flag & 0x41) == 0x41 {
            let _ = self.read_tv(encoding_rs::WINDOWS_1252)?;
        }
        if (flag & 0x42) == 0x42 {
            let _ = self.read_tv(encoding_rs::WINDOWS_1252)?;
        }
        Ok(DwgColorValue {
            index,
            rgb,
            method,
            flag,
            alpha_type,
            alpha,
        })
    }
}

/// Locates the R2007+ string sub-stream `(has_string_stream, str_start_bit, str_end_bit)`
/// inside an MSB-first DWG bitstream ending at `num_bits` using pure 64-bit bit offsets.
#[must_use]
pub fn locate_r2007_string_stream_u64(
    bits: &[u8],
    num_bits: u64,
    allow_proxy_trailer: bool,
) -> (bool, u64, u64) {
    fn get_bit(buf: &[u8], pos: u64) -> u8 {
        let Ok(byte_idx) = usize::try_from(pos >> 3) else {
            return 0;
        };
        let bit_off = (pos & 7) as u8;
        buf.get(byte_idx).map_or(0, |&b| (b >> (7 - bit_off)) & 1)
    }

    fn get_u16_le(buf: &[u8], bit_pos: u64) -> u16 {
        let mut lo = 0u8;
        let mut hi = 0u8;
        for i in 0..8u64 {
            lo = (lo << 1) | get_bit(buf, bit_pos + i);
        }
        for i in 0..8u64 {
            hi = (hi << 1) | get_bit(buf, bit_pos + 8 + i);
        }
        u16::from(lo) | (u16::from(hi) << 8)
    }

    fn try_probe(buf: &[u8], flag_pos: u64) -> Option<(u64, u64)> {
        if flag_pos < 16 || get_bit(buf, flag_pos) == 0 {
            return None;
        }
        let mut size_start = flag_pos - 16;
        let lo = get_u16_le(buf, size_start);
        let mut total_bits = u64::from(lo & 0x7FFF);
        if (lo & 0x8000) != 0 {
            if size_start < 16 {
                return None;
            }
            size_start -= 16;
            let hi = get_u16_le(buf, size_start);
            total_bits |= u64::from(hi & 0x7FFF) << 15;
        }
        if total_bits == 0 || total_bits > size_start {
            return None;
        }
        Some((size_start - total_bits, size_start))
    }

    let max_bits = (bits.len() as u64).saturating_mul(8);
    if bits.is_empty() || num_bits == 0 || num_bits > max_bits {
        return (false, 0, 0);
    }
    if let Some((start, end)) = try_probe(bits, num_bits - 1) {
        return (true, start, end);
    }
    if allow_proxy_trailer && num_bits > 6 {
        if let Some((start, end)) = try_probe(bits, num_bits - 6) {
            return (true, start, end);
        }
    }
    (false, 0, 0)
}

/// Locates the R2007+ string sub-stream `(has_string_stream, str_start_bit, str_end_bit)`
/// inside an MSB-first DWG bitstream ending at `num_bits`.
#[must_use]
pub fn locate_r2007_string_stream(
    bits: &[u8],
    num_bits: u32,
    allow_proxy_trailer: bool,
) -> (bool, u32, u32) {
    let (ok, s, e) = locate_r2007_string_stream_u64(bits, u64::from(num_bits), allow_proxy_trailer);
    (ok, s as u32, e as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestBitWriter {
        buf: Vec<u8>,
        bit_len: usize,
    }

    impl TestBitWriter {
        fn new() -> Self {
            Self {
                buf: Vec::new(),
                bit_len: 0,
            }
        }
        fn push_bit(&mut self, b: u8) {
            if self.bit_len.is_multiple_of(8) {
                self.buf.push(0);
            }
            if (b & 1) != 0 {
                let idx = self.bit_len >> 3;
                let shift = 7 - (self.bit_len & 7);
                self.buf[idx] |= 1u8 << shift;
            }
            self.bit_len += 1;
        }
        fn push_bits(&mut self, val: u64, count: usize) {
            for i in (0..count).rev() {
                self.push_bit(((val >> i) & 1) as u8);
            }
        }
        fn push_bytes(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.push_bits(u64::from(b), 8);
            }
        }
    }

    #[test]
    fn release_from_magic_maps_supported_and_rejects_unsupported() {
        assert_eq!(
            DwgRelease::from_magic(b"AC1015").unwrap(),
            DwgRelease::R2000
        );
        assert_eq!(
            DwgRelease::from_magic(b"AC1018").unwrap(),
            DwgRelease::R2004
        );
        assert_eq!(
            DwgRelease::from_magic(b"AC1024").unwrap(),
            DwgRelease::R2010
        );
        assert_eq!(
            DwgRelease::from_magic(b"AC1027").unwrap(),
            DwgRelease::R2013
        );
        assert_eq!(
            DwgRelease::from_magic(b"AC1032").unwrap(),
            DwgRelease::R2018
        );

        assert!(matches!(
            DwgRelease::from_magic(b"AC1021"),
            Err(SandboxError::UnsupportedFormat(_))
        ));
        assert!(matches!(
            DwgRelease::from_magic(b"AC1014"),
            Err(SandboxError::UnsupportedFormat(_))
        ));
        assert!(matches!(
            DwgRelease::from_magic(b"AC1012"),
            Err(SandboxError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn bit_reader_decodes_bs_bl_bll_bot_bd_dd_be_bt_ms_mc_umc() {
        let mut w = TestBitWriter::new();
        // BS: 2->0, 3->256, 1+0x2A->42, 0+0x1234(LE)->0x1234
        w.push_bits(2, 2);
        w.push_bits(3, 2);
        w.push_bits(1, 2);
        w.push_bits(42, 8);
        w.push_bits(0, 2);
        w.push_bytes(&0x1234u16.to_le_bytes());

        // BL: 2->0, 1+0x7F->127, 0+0x01020304(LE)
        w.push_bits(2, 2);
        w.push_bits(1, 2);
        w.push_bits(0x7F, 8);
        w.push_bits(0, 2);
        w.push_bytes(&0x0102_0304u32.to_le_bytes());

        // BLL: len=3 (0b011) + 3 LE bytes = 0x030201
        w.push_bits(3, 3);
        w.push_bytes(&[0x01, 0x02, 0x03]);

        // BOT: 0+19 -> 19 (LINE), 1+0x10 -> 0x200 (512), 2+0x01F2(LE) -> 498 (PROXY_ENTITY)
        w.push_bits(0, 2);
        w.push_bits(19, 8);
        w.push_bits(1, 2);
        w.push_bits(0x10, 8);
        w.push_bits(2, 2);
        w.push_bytes(&498u16.to_le_bytes());

        // BD: 2->0.0, 1->1.0, 0+3.5f64
        w.push_bits(2, 2);
        w.push_bits(1, 2);
        w.push_bits(0, 2);
        w.push_bytes(&3.5f64.to_le_bytes());

        // DD: 0->default, 1->replace low 4 bytes, 2->replace bytes 4,5,0,1,2,3, 3->full RD
        let def = 100.25f64;
        w.push_bits(0, 2);
        let mod1 = f64::from_bits((def.to_bits() & 0xFFFF_FFFF_0000_0000) | 0x1122_3344);
        w.push_bits(1, 2);
        w.push_bytes(&[0x44, 0x33, 0x22, 0x11]);
        let mod2 = f64::from_bits((def.to_bits() & 0xFFFF_0000_0000_0000) | 0x0000_5566_7788_99AA);
        w.push_bits(2, 2);
        w.push_bytes(&[0x66, 0x55, 0xAA, 0x99, 0x88, 0x77]);
        w.push_bits(3, 2);
        w.push_bytes(&(-42.5f64).to_le_bytes());

        // BE: 1->[0,0,1], 0+[0,0,-5] -> normalized [0,0,-1]
        w.push_bit(1);
        w.push_bit(0);
        w.push_bits(2, 2); // 0.0
        w.push_bits(2, 2); // 0.0
        w.push_bits(0, 2);
        w.push_bytes(&(-5.0f64).to_le_bytes());

        // BT: 1->0.0, 0+2.0
        w.push_bit(1);
        w.push_bit(0);
        w.push_bits(0, 2);
        w.push_bytes(&2.0f64.to_le_bytes());

        let mut r = DwgBitReader::with_bit_range(&w.buf, 0, w.bit_len);
        assert_eq!(r.read_bs().unwrap(), 0);
        assert_eq!(r.read_bs().unwrap(), 256);
        assert_eq!(r.read_bs().unwrap(), 42);
        assert_eq!(r.read_bs().unwrap(), 0x1234);

        assert_eq!(r.read_bl().unwrap(), 0);
        assert_eq!(r.read_bl().unwrap(), 0x7F);
        assert_eq!(r.read_bl().unwrap(), 0x0102_0304);

        assert_eq!(r.read_bll().unwrap(), 0x0003_0201);

        assert_eq!(r.read_bot().unwrap(), 19);
        assert_eq!(r.read_bot().unwrap(), 512);
        assert_eq!(r.read_bot().unwrap(), 498);

        assert_eq!(r.read_bd().unwrap(), 0.0);
        assert_eq!(r.read_bd().unwrap(), 1.0);
        assert_eq!(r.read_bd().unwrap(), 3.5);

        assert_eq!(r.read_dd(def).unwrap(), def);
        assert_eq!(r.read_dd(def).unwrap().to_bits(), mod1.to_bits());
        assert_eq!(r.read_dd(def).unwrap().to_bits(), mod2.to_bits());
        assert_eq!(r.read_dd(def).unwrap(), -42.5);

        assert_eq!(r.read_be().unwrap(), [0.0, 0.0, 1.0]);
        assert_eq!(r.read_be().unwrap(), [0.0, 0.0, -1.0]);

        assert_eq!(r.read_bt().unwrap(), 0.0);
        assert_eq!(r.read_bt().unwrap(), 2.0);
    }

    #[test]
    fn modular_short_char_handles_and_lineweights_decode_accurately() {
        // MS: 0x002A (42), then 2-word MS: low=0x8001, high=0x0002 -> (2<<15)|1 = 65537
        let ms_bytes = [0x2A, 0x00, 0x01, 0x80, 0x02, 0x00];
        let mut r = DwgBitReader::new(&ms_bytes);
        assert_eq!(r.read_ms().unwrap(), 42);
        assert_eq!(r.read_ms().unwrap(), 65537);

        // MC: +5 (0x05), -5 (0x45), +200 (0xC8 -> 0x48|0x80=0xC8, 0x01)
        let mc_bytes = [0x05, 0x45, 0xC8, 0x01];
        let mut r = DwgBitReader::new(&mc_bytes);
        assert_eq!(r.read_mc().unwrap(), 5);
        assert_eq!(r.read_mc().unwrap(), -5);
        assert_eq!(r.read_mc().unwrap(), 200);

        // UMC: 0x80, 0x02 -> 256
        let umc_bytes = [0x80, 0x02];
        let mut r = DwgBitReader::new(&umc_bytes);
        assert_eq!(r.read_umc().unwrap(), 256);

        // Handles: relative +1, -1, +offset, -offset, null
        assert_eq!(
            DwgHandleRef {
                code: 6,
                size: 0,
                value: 0
            }
            .resolve(0x100),
            0x101
        );
        assert_eq!(
            DwgHandleRef {
                code: 8,
                size: 0,
                value: 0
            }
            .resolve(0x100),
            0x0FF
        );
        assert_eq!(
            DwgHandleRef {
                code: 10,
                size: 1,
                value: 0x10
            }
            .resolve(0x100),
            0x110
        );
        assert_eq!(
            DwgHandleRef {
                code: 12,
                size: 1,
                value: 0x05
            }
            .resolve(0x100),
            0x0FB
        );
        assert_eq!(
            DwgHandleRef {
                code: 4,
                size: 0,
                value: 0
            }
            .resolve(0x100),
            0
        );

        // Lineweight table: 0 -> 0.00mm, 9 -> 0.35mm (35), 29 -> ByLayer, 30 -> ByBlock, 31 -> Default
        assert_eq!(decode_dwg_lineweight(0), CadLineweight::Mm100(0));
        assert_eq!(decode_dwg_lineweight(9), CadLineweight::Mm100(35));
        assert_eq!(decode_dwg_lineweight(29), CadLineweight::ByLayer);
        assert_eq!(decode_dwg_lineweight(30), CadLineweight::ByBlock);
        assert_eq!(decode_dwg_lineweight(31), CadLineweight::Default);
    }

    #[test]
    fn enc_and_cmc_colors_and_cp936_utf16_strings_decode_cleanly() {
        let mut w = TestBitWriter::new();
        // R2004+ ENC: truecolor (flag 0x80 + 0x20 alpha), index=7, rgb=0xC2112233, alpha_raw=0x03000080
        let raw_bs: u16 = ((0x80u16 | 0x20u16) << 8) | 7u16;
        w.push_bits(0, 2);
        w.push_bytes(&raw_bs.to_le_bytes());
        w.push_bits(0, 2);
        w.push_bytes(&0xC211_2233u32.to_le_bytes());
        w.push_bits(0, 2);
        w.push_bytes(&0x0300_0080u32.to_le_bytes());

        let mut r = DwgBitReader::with_bit_range(&w.buf, 0, w.bit_len);
        let c = r.read_enc(DwgRelease::R2018).unwrap();
        assert_eq!(c.to_cad_color(), CadColor::TrueColor([0x11, 0x22, 0x33]));
        assert_eq!(c.effective_alpha(), 0x80);

        // UTF-16LE TU string: "图1" (U+56FE, U+0031)
        let mut tw = TestBitWriter::new();
        tw.push_bits(1, 2);
        tw.push_bits(2, 8);
        tw.push_bytes(&0x56FEu16.to_le_bytes());
        tw.push_bytes(&0x0031u16.to_le_bytes());
        let mut tr = DwgBitReader::with_bit_range(&tw.buf, 0, tw.bit_len);
        assert_eq!(tr.read_tu().unwrap(), "图1");

        // CP936 TV string: "图" in GBK is [0xCD, 0xBC] + trailing NUL
        let mut vw = TestBitWriter::new();
        vw.push_bits(1, 2);
        vw.push_bits(3, 8);
        vw.push_bytes(&[0xCD, 0xBC, 0x00]);
        let mut vr = DwgBitReader::with_bit_range(&vw.buf, 0, vw.bit_len);
        assert_eq!(vr.read_tv(encoding_rs::GB18030).unwrap(), "图");
    }

    #[test]
    fn read_mc_i64_supports_64bit_positive_negative_and_rejects_overflow() {
        fn encode_mc_i64(val: i64) -> Vec<u8> {
            let neg = val < 0;
            let mut mag = val.unsigned_abs();
            let mut out = Vec::new();
            loop {
                if mag < 0x40 {
                    out.push((mag as u8) | if neg { 0x40 } else { 0 });
                    break;
                }
                out.push(((mag & 0x7F) as u8) | 0x80);
                mag >>= 7;
            }
            out
        }

        for &sample in &[
            0i64,
            1,
            -1,
            63,
            -63,
            64,
            -64,
            296_187_031,
            -296_187_031,
            3_000_000_000,
            -3_000_000_000,
            (1i64 << 62) - 1,
            -((1i64 << 62) - 1),
        ] {
            let encoded = encode_mc_i64(sample);
            let mut r = DwgBitReader::new(&encoded);
            assert_eq!(
                r.read_mc_i64().unwrap(),
                sample,
                "round-trip failed for {sample}"
            );
        }

        // 10 continuation bytes must fail with MalformedInput.
        let bad = [0x81u8; 10];
        let mut r_bad = DwgBitReader::new(&bad);
        assert!(matches!(
            r_bad.read_mc_i64(),
            Err(SandboxError::MalformedInput(_))
        ));
    }

    #[test]
    fn r22_bit_reader_u64_cursor_and_r2007_string_stream_exceed_256mib_and_512mib_bits() {
        // 1. Pure 64-bit cursor arithmetic past 2^31 bits (256 MiB) and 2^32 bits (512 MiB).
        let over_2_31: u64 = (1u64 << 31) + 64;
        let over_2_32: u64 = (1u64 << 32) + 128;
        let cap_2_33: u64 = 1u64 << 33;
        assert_eq!(
            advance_bit_cursor_u64(over_2_31, cap_2_33, -1).unwrap(),
            over_2_31 - 1
        );
        assert_eq!(
            advance_bit_cursor_u64(over_2_31, cap_2_33, -16).unwrap(),
            over_2_31 - 16
        );
        assert_eq!(
            advance_bit_cursor_u64(over_2_32, cap_2_33, -32).unwrap(),
            over_2_32 - 32
        );
        assert_eq!(
            advance_bit_cursor_u64(over_2_32, cap_2_33, 64).unwrap(),
            over_2_32 + 64
        );
        assert!(matches!(
            advance_bit_cursor_u64(0, cap_2_33, -1),
            Err(SandboxError::MalformedInput(_))
        ));
        assert!(matches!(
            advance_bit_cursor_u64(10, cap_2_33, i64::MIN),
            Err(SandboxError::MalformedInput(_))
        ));
        assert!(matches!(
            advance_bit_cursor_u64(cap_2_33, cap_2_33, 1),
            Err(SandboxError::MalformedInput(_))
        ));

        // 2. Real > 256 MiB (> 2^31 bits) buffer: read + negative advance + locate_r2007_string_stream_u64.
        let base_byte: usize = 257 * 1024 * 1024;
        let mut big = vec![0u8; base_byte + 64];
        // Embed a valid R2007 string stream right at `base_byte`:
        // 16 bits of string payload (`0xA5, 0x5A`), 16-bit LE size (`16`), and 1-bit `has_strings = 1`.
        let mut tw = TestBitWriter::new();
        tw.push_bytes(&[0xA5, 0x5A]); // 16 bits of string stream
        tw.push_bytes(&16u16.to_le_bytes()); // 16-bit LE string bit-length
        tw.push_bit(1); // has_strings flag
        big[base_byte..base_byte + tw.buf.len()].copy_from_slice(&tw.buf);

        let start_bit = (base_byte as u64) * 8;
        assert!(start_bit > i32::MAX as u64, "must exceed 2^31 bits");
        let end_bit = start_bit + (tw.bit_len as u64);

        let mut reader = DwgBitReader::with_bit_range_u64(&big, start_bit, end_bit);
        assert_eq!(reader.bit_pos_u64(), start_bit);
        assert_eq!(reader.bit_end_u64(), end_bit);
        assert_eq!(reader.read_rc().unwrap(), 0xA5);
        assert_eq!(reader.read_rc().unwrap(), 0x5A);
        reader.advance_bits_i64(-16).unwrap();
        assert_eq!(reader.bit_pos_u64(), start_bit);
        assert_eq!(reader.read_rc().unwrap(), 0xA5);

        let (has_str, s_start, s_end) = locate_r2007_string_stream_u64(&big, end_bit, false);
        assert!(has_str, "must locate R2007 string stream above 2^31 bits");
        assert_eq!(s_start, start_bit);
        assert_eq!(s_end, start_bit + 16);
    }
}
