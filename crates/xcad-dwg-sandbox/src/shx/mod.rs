//! Safe SHX / BigFont vector font virtual machine (`shapes 1.0/1.1`, `unifont 1.0`, `bigfont 1.0`).
//!
//! Safety guarantees:
//! - Widens all `i8` displacements to `i32`/`f64` BEFORE negation (zero `i8::MIN = -128` overflow).
//! - Guards opcodes `0x03`/`0x04` against divide-by-zero / zero scale.
//! - Caps subshape recursion (`MAX_SUBSHAPE_DEPTH = 16`), stack depth (`64`), and VM steps (`4096`).

use crate::ir::SandboxError;
use crate::text_codes::{
    REBAR_ALT_PUA_BASE, REBAR_PUA_BASE, STEEL_SECTION_ALT_PUA_BASE, STEEL_SECTION_PUA_BASE,
};
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_4, PI, TAU};

/// Maximum nested subshape (`0x07`) call depth.
pub const MAX_SUBSHAPE_DEPTH: usize = 16;
/// Maximum position stack depth (`0x05`/`0x06`).
const MAX_STACK_DEPTH: usize = 64;
/// Maximum bytecode steps per glyph evaluation (guarantees finite-step termination).
const MAX_VM_STEPS: usize = 4096;

/// Detected SHX binary container variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShxFormat {
    Shapes10,
    Shapes11,
    Unifont10,
    Bigfont10,
}

/// A single 2D stroke segment produced by evaluating an SHX glyph in font-design units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShxStroke {
    pub p0: [f64; 2],
    pub p1: [f64; 2],
}

/// Evaluated SHX glyph geometry and horizontal advance width (normalized by `above` height).
#[derive(Clone, Debug, PartialEq)]
pub struct ShxGlyph {
    pub strokes: Vec<ShxStroke>,
    /// Advance width in normalized `1.0`-height coordinates.
    pub advance: f64,
}

/// Persistent cross-glyph SHX VM state carried across consecutive glyphs in a text run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShxEvalState {
    pub pen_x: f64,
    pub pen_y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
}

impl Default for ShxEvalState {
    fn default() -> Self {
        Self {
            pen_x: 0.0,
            pen_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
        }
    }
}

/// Parsed SHX font table ready for safe bytecode evaluation.
#[derive(Clone, Debug)]
pub struct ShxFont {
    pub format: ShxFormat,
    pub above: f64,
    pub below: f64,
    pub base_width: f64,
    pub modes: u8,
    pub is_extended_bigfont: bool,
    glyph_bytes: HashMap<u32, Vec<u8>>,
}

impl ShxFont {
    /// Parses an SHX binary buffer (`shapes 1.0/1.1`, `unifont 1.0`, or `bigfont 1.0`).
    /// Never panics on arbitrary or truncated bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self, SandboxError> {
        let eof_pos = bytes
            .iter()
            .take(64)
            .position(|&b| b == 0x1A)
            .ok_or_else(|| {
                SandboxError::MalformedInput("SHX header missing 0x1A sentinel".into())
            })?;
        let header_str = core::str::from_utf8(&bytes[..eof_pos])
            .unwrap_or("")
            .to_ascii_lowercase();

        let format = if header_str.contains("unifont 1.0") {
            ShxFormat::Unifont10
        } else if header_str.contains("bigfont 1.0") {
            ShxFormat::Bigfont10
        } else if header_str.contains("shapes 1.1") {
            ShxFormat::Shapes11
        } else if header_str.contains("shapes 1.0") {
            ShxFormat::Shapes10
        } else {
            return Err(SandboxError::MalformedInput(format!(
                "unrecognized SHX header: {header_str}"
            )));
        };

        let pos = eof_pos + 1;
        match format {
            ShxFormat::Shapes10 | ShxFormat::Shapes11 => Self::parse_shapes(format, bytes, pos),
            ShxFormat::Unifont10 => Self::parse_unifont(bytes, pos),
            ShxFormat::Bigfont10 => Self::parse_bigfont(bytes, pos),
        }
    }

    fn parse_shapes(format: ShxFormat, bytes: &[u8], start: usize) -> Result<Self, SandboxError> {
        // Shapes 1.0/1.1 layout: first_code (u16), last_code (u16), count (u16),
        // followed by `count` directory entries of (code: u16, byte_len: u16), then sequential payloads.
        let hdr = bytes
            .get(start..start + 6)
            .ok_or_else(|| SandboxError::MalformedInput("truncated SHX shapes header".into()))?;
        let count = u16::from_le_bytes([hdr[4], hdr[5]]) as usize;
        let dir_start = start + 6;
        let dir_bytes = count
            .checked_mul(4)
            .ok_or_else(|| SandboxError::MalformedInput("SHX directory overflow".into()))?;
        let dir_end = dir_start
            .checked_add(dir_bytes)
            .ok_or_else(|| SandboxError::MalformedInput("SHX directory overflow".into()))?;
        let dir = bytes
            .get(dir_start..dir_end)
            .ok_or_else(|| SandboxError::MalformedInput("truncated SHX shapes directory".into()))?;

        let mut glyph_bytes = HashMap::new();
        let mut cursor = dir_end;
        let mut above = 6.0f64;
        let mut below = 2.0f64;
        let mut modes = 0u8;

        for entry in dir.as_chunks::<4>().0 {
            let code = u16::from_le_bytes([entry[0], entry[1]]) as u32;
            let len = u16::from_le_bytes([entry[2], entry[3]]) as usize;
            let Some(end) = cursor.checked_add(len) else {
                break;
            };
            let Some(payload) = bytes.get(cursor..end) else {
                break;
            };
            cursor = end;
            // Strip leading NUL-terminated shape name.
            if let Some(nul) = payload.iter().position(|&b| b == 0) {
                let def = &payload[nul + 1..];
                if code == 0 && def.len() >= 3 {
                    if def[0] > 0 {
                        above = f64::from(def[0]);
                    }
                    below = f64::from(def[1]);
                    modes = def[2];
                } else {
                    glyph_bytes.insert(code, def.to_vec());
                }
            }
        }

        let above_clamped = above.max(1.0);
        Ok(Self {
            format,
            above: above_clamped,
            below,
            base_width: above_clamped,
            modes,
            is_extended_bigfont: false,
            glyph_bytes,
        })
    }

    fn parse_unifont(bytes: &[u8], start: usize) -> Result<Self, SandboxError> {
        // Unifont 1.0 layout:
        // count: u32, info_len: u16, info_bytes[info_len] (NUL-terminated name + above, below, modes, encoding, type, 0),
        // then `count - 1` (or `count`) records of (code: u16, data_len: u16, payload[data_len]).
        let hdr = bytes
            .get(start..start + 6)
            .ok_or_else(|| SandboxError::MalformedInput("truncated SHX unifont header".into()))?;
        let count = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        let info_len = u16::from_le_bytes([hdr[4], hdr[5]]) as usize;
        let info_start = start + 6;
        let info_end = info_start
            .checked_add(info_len)
            .ok_or_else(|| SandboxError::MalformedInput("SHX unifont info overflow".into()))?;
        let info = bytes
            .get(info_start..info_end)
            .ok_or_else(|| SandboxError::MalformedInput("truncated SHX unifont info".into()))?;

        let mut above = 6.0f64;
        let mut below = 2.0f64;
        let mut modes = 0u8;
        if let Some(nul) = info.iter().position(|&b| b == 0) {
            let meta = &info[nul + 1..];
            if meta.len() >= 3 {
                if meta[0] > 0 {
                    above = f64::from(meta[0]);
                }
                below = f64::from(meta[1]);
                modes = meta[2];
            }
        }

        let mut glyph_bytes = HashMap::new();
        let mut cursor = info_end;
        let max_records = count.min(131_072);
        for _ in 0..max_records {
            let Some(rec_hdr) = bytes.get(cursor..cursor + 4) else {
                break;
            };
            let code = u16::from_le_bytes([rec_hdr[0], rec_hdr[1]]) as u32;
            let len = u16::from_le_bytes([rec_hdr[2], rec_hdr[3]]) as usize;
            cursor += 4;
            let Some(end) = cursor.checked_add(len) else {
                break;
            };
            let Some(payload) = bytes.get(cursor..end) else {
                break;
            };
            cursor = end;
            // Unifont 1.0 records contain raw bytecode directly (0x00 bytes may appear inside 0x08/0x09 displacements).
            glyph_bytes.insert(code, payload.to_vec());
        }

        let above_clamped = above.max(1.0);
        Ok(Self {
            format: ShxFormat::Unifont10,
            above: above_clamped,
            below,
            base_width: above_clamped,
            modes,
            is_extended_bigfont: false,
            glyph_bytes,
        })
    }

    fn parse_bigfont(bytes: &[u8], start: usize) -> Result<Self, SandboxError> {
        // Bigfont 1.0 layout:
        // item_count: u16, num_entries: u16, num_change_ranges: u16,
        // range pairs: [start: u16, end: u16] * num_change_ranges,
        // directory entries: [code: u16, len: u16, offset: u32] * num_entries.
        let hdr = bytes
            .get(start..start + 6)
            .ok_or_else(|| SandboxError::MalformedInput("truncated SHX bigfont header".into()))?;
        let num_entries = u16::from_le_bytes([hdr[2], hdr[3]]) as usize;
        let num_ranges = u16::from_le_bytes([hdr[4], hdr[5]]) as usize;

        let ranges_bytes = num_ranges
            .checked_mul(4)
            .ok_or_else(|| SandboxError::MalformedInput("SHX bigfont range overflow".into()))?;
        let dir_start = start
            .checked_add(6)
            .and_then(|v| v.checked_add(ranges_bytes))
            .ok_or_else(|| SandboxError::MalformedInput("SHX bigfont dir overflow".into()))?;

        let mut glyph_bytes = HashMap::new();
        let mut above = 64.0f64;
        let mut below = 0.0f64;
        let mut modes = 0u8;
        let mut is_extended = false;
        let mut declared_base_width = 0.0f64;

        let bounded_entries = num_entries.min(65536);
        for i in 0..bounded_entries {
            let off = dir_start + i * 8;
            let Some(entry) = bytes.get(off..off + 8) else {
                break;
            };
            let code = u16::from_le_bytes([entry[0], entry[1]]) as u32;
            let len = u16::from_le_bytes([entry[2], entry[3]]) as usize;
            let data_off = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]) as usize;
            if len == 0 {
                continue;
            }
            let Some(end) = data_off.checked_add(len) else {
                continue;
            };
            let Some(payload) = bytes.get(data_off..end) else {
                continue;
            };
            if code == 0 {
                if let Some(nul) = payload.iter().position(|&b| b == 0) {
                    let meta = &payload[nul + 1..];
                    if meta.len() >= 4 {
                        if meta[0] > 0 {
                            above = f64::from(meta[0]);
                        }
                        below = f64::from(meta[1]);
                        modes = meta[2];
                        // In BigFont 1.0, non-zero `meta[3]` indicates extended bigfont AND declares `base_width`.
                        if meta[3] != 0 {
                            is_extended = true;
                            declared_base_width = f64::from(meta[3]);
                        }
                    }
                }
            } else {
                // BigFont 1.0 glyph payloads contain raw bytecode directly (0x00 bytes appear
                // inside 0x07 0x00 extended subshapes and 0x08/0x09 displacements).
                glyph_bytes.insert(code, payload.to_vec());
            }
        }

        let above_clamped = above.max(1.0);
        let base_width = if is_extended {
            declared_base_width.max(1.0)
        } else {
            above_clamped
        };
        Ok(Self {
            format: ShxFormat::Bigfont10,
            above: above_clamped,
            below,
            base_width,
            modes,
            is_extended_bigfont: is_extended,
            glyph_bytes,
        })
    }

    /// Returns true if the font contains bytecode for the given glyph code.
    #[must_use]
    pub fn has_glyph(&self, code: u32) -> bool {
        self.glyph_bytes.contains_key(&code)
    }

    pub(crate) fn glyph_codes(&self) -> impl Iterator<Item = u32> + '_ {
        self.glyph_bytes.keys().copied()
    }

    /// Evaluates a glyph code into normalized strokes (unit height = `1.0`) and horizontal advance.
    #[must_use]
    pub fn eval_glyph(&self, code: u32) -> Option<ShxGlyph> {
        let mut state = ShxEvalState::default();
        self.eval_glyph_with_state(code, &mut state, None)
    }

    /// Evaluates a glyph code using persistent cross-glyph VM state and an optional paired base font.
    #[must_use]
    pub fn eval_glyph_with_state(
        &self,
        code: u32,
        state: &mut ShxEvalState,
        base_font: Option<&ShxFont>,
    ) -> Option<ShxGlyph> {
        let bytecode = self.glyph_bytes.get(&code)?;
        let start_x = state.pen_x;
        let mut vm = VmState {
            x: state.pen_x,
            y: state.pen_y,
            pen_down: true,
            scale_x: state.scale_x,
            scale_y: state.scale_y,
            stack: Vec::new(),
            strokes: Vec::new(),
            steps: 0,
            max_x: state.pen_x,
        };
        self.exec_bytecode(bytecode, &mut vm, 0, base_font);

        state.pen_x = vm.x;
        state.pen_y = vm.y;
        state.scale_x = vm.scale_x;
        state.scale_y = vm.scale_y;

        let inv_h = 1.0 / self.above.max(1.0);
        let strokes: Vec<ShxStroke> = vm
            .strokes
            .into_iter()
            .map(|s| ShxStroke {
                p0: [s.p0[0] * inv_h, s.p0[1] * inv_h],
                p1: [s.p1[0] * inv_h, s.p1[1] * inv_h],
            })
            .collect();
        let dx_pen = vm.x - start_x;
        let dx_max = vm.max_x - start_x;
        let advance = if strokes.is_empty() && dx_pen.abs() <= 1.0e-9 {
            0.0
        } else {
            let adv_raw = if dx_pen > 0.0 {
                dx_pen
            } else if dx_max > 0.0 {
                dx_max + self.above * 0.2
            } else {
                self.above * 0.6
            };
            (adv_raw * inv_h).clamp(0.1, 4.0)
        };
        Some(ShxGlyph { strokes, advance })
    }

    /// Evaluates a sequence of glyph codes in a single continuous text string, persisting
    /// `(scale_x, scale_y, pen_x, pen_y)` across glyphs while resetting `pen_down = true` per glyph.
    #[must_use]
    pub fn eval_text_codes(&self, codes: &[u32], base_font: Option<&ShxFont>) -> ShxGlyph {
        let mut state = ShxEvalState::default();
        let mut all_strokes = Vec::new();
        for &code in codes {
            if let Some(g) = self.eval_glyph_with_state(code, &mut state, base_font) {
                all_strokes.extend(g.strokes);
            }
        }
        let inv_h = 1.0 / self.above.max(1.0);
        ShxGlyph {
            strokes: all_strokes,
            advance: (state.pen_x * inv_h).max(0.0),
        }
    }

    fn exec_bytecode(
        &self,
        code: &[u8],
        vm: &mut VmState,
        depth: usize,
        base_font: Option<&ShxFont>,
    ) {
        if depth > MAX_SUBSHAPE_DEPTH {
            return;
        }
        let mut ip = 0usize;
        let len = code.len();
        let mut skip_next = false;

        while ip < len && vm.steps < MAX_VM_STEPS {
            vm.steps += 1;
            let op = code[ip];
            ip += 1;

            if op == 0x00 {
                break;
            }
            if op == 0x0E {
                // Vertical-text-only prefix: skip the next command when rendering horizontally.
                // Chained `0x0E 0x0E` keeps skipping until a non-0x0E command is consumed.
                skip_next = true;
                continue;
            }

            if op >= 0x10 {
                let dist = f64::from(op >> 4);
                let dir = (op & 0x0F) as usize;
                let (ux, uy) = POLAR_DIRS[dir];
                if !skip_next {
                    vm.move_rel(ux * dist * vm.scale_x, uy * dist * vm.scale_y);
                }
                skip_next = false;
                continue;
            }

            match op {
                0x01 => {
                    if !skip_next {
                        vm.pen_down = true;
                    }
                }
                0x02 => {
                    if !skip_next {
                        vm.pen_down = false;
                    }
                }
                0x03 => {
                    // Divide vector lengths by next byte (with divide-by-zero protection).
                    let Some(&divisor) = code.get(ip) else {
                        break;
                    };
                    ip += 1;
                    if !skip_next && divisor != 0 {
                        let d = f64::from(divisor);
                        let nx = vm.scale_x / d;
                        let ny = vm.scale_y / d;
                        if nx.is_finite() && ny.is_finite() && nx > 1.0e-6 && ny > 1.0e-6 {
                            vm.scale_x = nx;
                            vm.scale_y = ny;
                        }
                    }
                }
                0x04 => {
                    // Multiply vector lengths by next byte (with zero/overflow protection).
                    let Some(&factor) = code.get(ip) else {
                        break;
                    };
                    ip += 1;
                    if !skip_next && factor != 0 {
                        let f = f64::from(factor);
                        let nx = vm.scale_x * f;
                        let ny = vm.scale_y * f;
                        if nx.is_finite() && ny.is_finite() && nx < 1.0e6 && ny < 1.0e6 {
                            vm.scale_x = nx;
                            vm.scale_y = ny;
                        }
                    }
                }
                0x05 => {
                    if !skip_next && vm.stack.len() < MAX_STACK_DEPTH {
                        vm.stack.push([vm.x, vm.y]);
                    }
                }
                0x06 => {
                    if !skip_next {
                        if let Some([sx, sy]) = vm.stack.pop() {
                            vm.x = sx;
                            vm.y = sy;
                        }
                    }
                }
                0x07 => {
                    // Subshape invocation.
                    // Extended BigFont composite form: `0x07 0x00 hi lo ox oy subW subH` (7 operand bytes after 0x07).
                    // Strictly gated on `self.is_extended_bigfont` so non-extended BigFont 2-byte `0x07 0x00 xx`
                    // subshapes never swallow following opcodes.
                    if self.format == ShxFormat::Bigfont10
                        && self.is_extended_bigfont
                        && code.get(ip) == Some(&0x00)
                    {
                        let Some(ext) = code.get(ip..ip + 7) else {
                            break;
                        };
                        ip += 7;
                        if !skip_next {
                            let sub_code = u32::from(u16::from_be_bytes([ext[1], ext[2]]));
                            let x_off = f64::from(i32::from(ext[3] as i8));
                            let y_off = f64::from(i32::from(ext[4] as i8));
                            let sub_w = f64::from(ext[5]);
                            let sub_h = f64::from(ext[6]);

                            let saved = (vm.x, vm.y, vm.scale_x, vm.scale_y);
                            vm.x += x_off * vm.scale_x;
                            vm.y += y_off * vm.scale_y;
                            let base_w = self.base_width.max(1.0);
                            let base_h = self.above.max(1.0);
                            let sx_factor = if sub_w > 0.0 { sub_w / base_w } else { 1.0 };
                            let sy_factor = if sub_h > 0.0 { sub_h / base_h } else { 1.0 };

                            if let Some(sub_bc) = self.glyph_bytes.get(&sub_code) {
                                vm.scale_x = (vm.scale_x * sx_factor).clamp(1.0e-6, 1.0e6);
                                vm.scale_y = (vm.scale_y * sy_factor).clamp(1.0e-6, 1.0e6);
                                self.exec_bytecode(sub_bc, vm, depth + 1, base_font);
                            } else if let Some(bf) = base_font {
                                if let Some(sub_bc) = bf.glyph_bytes.get(&sub_code) {
                                    let norm = self.above / bf.above.max(1.0);
                                    vm.scale_x =
                                        (vm.scale_x * sx_factor * norm).clamp(1.0e-6, 1.0e6);
                                    vm.scale_y =
                                        (vm.scale_y * sy_factor * norm).clamp(1.0e-6, 1.0e6);
                                    bf.exec_bytecode(sub_bc, vm, depth + 1, None);
                                }
                            }

                            vm.x = saved.0;
                            vm.y = saved.1;
                            vm.scale_x = saved.2;
                            vm.scale_y = saved.3;
                        }
                    } else if self.format == ShxFormat::Unifont10
                        || self.format == ShxFormat::Bigfont10
                    {
                        let Some(b) = code.get(ip..ip + 2) else {
                            break;
                        };
                        ip += 2;
                        if !skip_next {
                            let sub_code = u32::from(u16::from_be_bytes([b[0], b[1]]));
                            if let Some(sub_bc) = self.glyph_bytes.get(&sub_code) {
                                self.exec_bytecode(sub_bc, vm, depth + 1, base_font);
                            }
                        }
                    } else {
                        let Some(&sub_code) = code.get(ip) else {
                            break;
                        };
                        ip += 1;
                        if !skip_next {
                            if let Some(sub_bc) = self.glyph_bytes.get(&u32::from(sub_code)) {
                                self.exec_bytecode(sub_bc, vm, depth + 1, base_font);
                            }
                        }
                    }
                }
                0x08 => {
                    // Single (dx, dy) signed byte displacement. Widen i8 -> i32 -> f64 before any negation!
                    let Some(pair) = code.get(ip..ip + 2) else {
                        break;
                    };
                    ip += 2;
                    if !skip_next {
                        let dx = f64::from(i32::from(pair[0] as i8)) * vm.scale_x;
                        let dy = f64::from(i32::from(pair[1] as i8)) * vm.scale_y;
                        vm.move_rel(dx, dy);
                    }
                }
                0x09 => {
                    // Poly-displacement terminated by (0, 0).
                    while vm.steps < MAX_VM_STEPS {
                        let Some(pair) = code.get(ip..ip + 2) else {
                            ip = len;
                            break;
                        };
                        ip += 2;
                        vm.steps += 1;
                        if pair[0] == 0 && pair[1] == 0 {
                            break;
                        }
                        if !skip_next {
                            let dx = f64::from(i32::from(pair[0] as i8)) * vm.scale_x;
                            let dy = f64::from(i32::from(pair[1] as i8)) * vm.scale_y;
                            vm.move_rel(dx, dy);
                        }
                    }
                }
                0x0A => {
                    // Octant arc: [r, oct], strictly sign-magnitude bitfield.
                    let Some(args) = code.get(ip..ip + 2) else {
                        break;
                    };
                    ip += 2;
                    if !skip_next {
                        vm.emit_octant_or_fract_arc(f64::from(args[0]), 0, 0, args[1]);
                    }
                }
                0x0B => {
                    // Fractional arc: [s_off, e_off, hi_r, lo_r, oct], strictly sign-magnitude bitfield.
                    let Some(args) = code.get(ip..ip + 5) else {
                        break;
                    };
                    ip += 5;
                    if !skip_next {
                        let r = f64::from(u16::from_be_bytes([args[2], args[3]]));
                        vm.emit_octant_or_fract_arc(r, args[0], args[1], args[4]);
                    }
                }
                0x0C => {
                    // Bulge-specified arc: [dx, dy, raw_bulge]. Construct in unscaled glyph coordinates
                    // before applying `(scale_x, scale_y)` so anisotropic scaling does not inflate height.
                    let Some(args) = code.get(ip..ip + 3) else {
                        break;
                    };
                    ip += 3;
                    if !skip_next {
                        let raw_dx = f64::from(i32::from(args[0] as i8));
                        let raw_dy = f64::from(i32::from(args[1] as i8));
                        let clamped = i32::from(args[2] as i8).clamp(-127, 127);
                        let bulge = f64::from(clamped) / 127.0;
                        vm.emit_bulge_arc(raw_dx, raw_dy, bulge);
                    }
                }
                0x0D => {
                    // Poly-bulge arc terminated by (0x00, 0x00) consuming ONLY 2 bytes.
                    while vm.steps < MAX_VM_STEPS {
                        let Some(pair) = code.get(ip..ip + 2) else {
                            ip = len;
                            break;
                        };
                        ip += 2;
                        vm.steps += 1;
                        if pair[0] == 0 && pair[1] == 0 {
                            break;
                        }
                        let Some(&bulge_b) = code.get(ip) else {
                            ip = len;
                            break;
                        };
                        ip += 1;
                        if !skip_next {
                            let raw_dx = f64::from(i32::from(pair[0] as i8));
                            let raw_dy = f64::from(i32::from(pair[1] as i8));
                            let clamped = i32::from(bulge_b as i8).clamp(-127, 127);
                            let bulge = f64::from(clamped) / 127.0;
                            vm.emit_bulge_arc(raw_dx, raw_dy, bulge);
                        }
                    }
                }
                _ => {
                    // Reserved opcode (0x0F): ignore safely.
                }
            }
            skip_next = false;
        }
    }
}

struct VmState {
    x: f64,
    y: f64,
    pen_down: bool,
    scale_x: f64,
    scale_y: f64,
    stack: Vec<[f64; 2]>,
    strokes: Vec<ShxStroke>,
    steps: usize,
    max_x: f64,
}

impl VmState {
    fn move_rel(&mut self, dx: f64, dy: f64) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let nx = self.x + dx;
        let ny = self.y + dy;
        if self.pen_down && (dx != 0.0 || dy != 0.0) {
            self.strokes.push(ShxStroke {
                p0: [self.x, self.y],
                p1: [nx, ny],
            });
        }
        self.x = nx;
        self.y = ny;
        if self.x > self.max_x {
            self.max_x = self.x;
        }
    }

    fn emit_octant_or_fract_arc(&mut self, r: f64, s_off: u8, e_off: u8, oct: u8) {
        let rx = r * self.scale_x;
        let ry = r * self.scale_y;
        if !rx.is_finite() || !ry.is_finite() || (rx.abs() <= 1.0e-6 && ry.abs() <= 1.0e-6) {
            return;
        }

        // Strict sign-magnitude bitfield decoding:
        // bit 7 = direction (0 = CCW, 1 = CW); bits 6..4 = start octant s0; bits 3..0 = octant span n_raw.
        let is_ccw = oct < 0x80;
        let m = oct & 0x7F;
        let s0 = i32::from((m >> 4) & 0x07);
        let n_raw = i32::from(m & 0x0F);
        let n = if n_raw == 0 { 8 } else { n_raw };
        let n_eff = if e_off == 0 { n } else { n - 1 };

        let (theta_s, sweep) = if n_raw == 0 && s_off == 0 && e_off == 0 {
            let ts = f64::from(s0) * FRAC_PI_4;
            (ts, if is_ccw { TAU } else { -TAU })
        } else if is_ccw {
            let o_start = f64::from(s0) + f64::from(s_off) / 256.0;
            let o_end = f64::from((s0 + n_eff).rem_euclid(8)) + f64::from(e_off) / 256.0;
            let mut delta_oct = o_end - o_start;
            while delta_oct <= 0.0 {
                delta_oct += 8.0;
            }
            (o_start * FRAC_PI_4, delta_oct * FRAC_PI_4)
        } else {
            let o_start = f64::from(s0) - f64::from(s_off) / 256.0;
            let o_end = f64::from((s0 + 8 - (n_eff.rem_euclid(8))) % 8) - f64::from(e_off) / 256.0;
            let mut delta_oct = o_end - o_start;
            while delta_oct >= 0.0 {
                delta_oct -= 8.0;
            }
            (o_start * FRAC_PI_4, delta_oct * FRAC_PI_4)
        };

        if !theta_s.is_finite() || !sweep.is_finite() {
            return;
        }
        let cx = self.x - rx * theta_s.cos();
        let cy = self.y - ry * theta_s.sin();
        let segs = ((sweep.abs() / (PI / 8.0)).ceil() as usize).clamp(4, 32);
        for i in 1..=segs {
            let a = theta_s + sweep * (i as f64) / (segs as f64);
            let nx = cx + rx * a.cos();
            let ny = cy + ry * a.sin();
            if self.pen_down {
                self.strokes.push(ShxStroke {
                    p0: [self.x, self.y],
                    p1: [nx, ny],
                });
            }
            self.x = nx;
            self.y = ny;
            if self.x > self.max_x {
                self.max_x = self.x;
            }
        }
    }

    fn emit_bulge_arc(&mut self, raw_dx: f64, raw_dy: f64, bulge: f64) {
        if !raw_dx.is_finite() || !raw_dy.is_finite() || !bulge.is_finite() || bulge.abs() < 1.0e-10
        {
            self.move_rel(raw_dx * self.scale_x, raw_dy * self.scale_y);
            return;
        }
        let chord = (raw_dx * raw_dx + raw_dy * raw_dy).sqrt();
        if chord <= 1.0e-6 {
            return;
        }
        // Build circular bulge arc in unscaled local coordinates `(0, 0) -> (raw_dx, raw_dy)`,
        // then scale each sampled point by `(scale_x, scale_y)` for true anisotropic fidelity.
        let start_x = self.x;
        let start_y = self.y;
        let mid_x = raw_dx * 0.5;
        let mid_y = raw_dy * 0.5;
        let factor = (1.0 - bulge * bulge) / (4.0 * bulge);
        let cx = mid_x + factor * (-raw_dy);
        let cy = mid_y + factor * raw_dx;
        let radius = (cx * cx + cy * cy).sqrt();
        if !radius.is_finite() || radius <= 1.0e-6 {
            self.move_rel(raw_dx * self.scale_x, raw_dy * self.scale_y);
            return;
        }
        let start_angle = (-cy).atan2(-cx);
        let theta = 4.0 * bulge.atan();
        let segs = ((theta.abs() / (PI / 8.0)).ceil() as usize).clamp(4, 32);
        for i in 1..=segs {
            let (ux, uy) = if i == segs {
                (raw_dx, raw_dy)
            } else {
                let a = start_angle + theta * (i as f64) / (segs as f64);
                (cx + radius * a.cos(), cy + radius * a.sin())
            };
            let px = start_x + ux * self.scale_x;
            let py = start_y + uy * self.scale_y;
            if self.pen_down {
                self.strokes.push(ShxStroke {
                    p0: [self.x, self.y],
                    p1: [px, py],
                });
            }
            self.x = px;
            self.y = py;
            if self.x > self.max_x {
                self.max_x = self.x;
            }
        }
    }
}

/// 16 standard SHX polar directions (0..=15) in `(dx, dy)` units.
const POLAR_DIRS: [(f64, f64); 16] = [
    (1.0, 0.0),
    (1.0, 0.5),
    (1.0, 1.0),
    (0.5, 1.0),
    (0.0, 1.0),
    (-0.5, 1.0),
    (-1.0, 1.0),
    (-1.0, 0.5),
    (-1.0, 0.0),
    (-1.0, -0.5),
    (-1.0, -1.0),
    (-0.5, -1.0),
    (0.0, -1.0),
    (0.5, -1.0),
    (1.0, -1.0),
    (1.0, -0.5),
];

/// Encodes a list of polylines (in `[0..=12]` grid units, cap height = `12`) into SHX bytecode.
fn encode_glyph_strokes(polylines: &[&[(i8, i8)]], advance_x: i8) -> Vec<u8> {
    let mut bc = Vec::new();
    let mut cx: i32 = 0;
    let mut cy: i32 = 0;
    for poly in polylines {
        if poly.len() < 2 {
            continue;
        }
        let (x0, y0) = (i32::from(poly[0].0), i32::from(poly[0].1));
        if x0 != cx || y0 != cy {
            bc.push(0x02); // pen up
            bc.push(0x08);
            bc.push((x0 - cx).clamp(-127, 127) as i8 as u8);
            bc.push((y0 - cy).clamp(-127, 127) as i8 as u8);
            cx = x0;
            cy = y0;
        }
        bc.push(0x01); // pen down
        for &(px, py) in &poly[1..] {
            let nx = i32::from(px);
            let ny = i32::from(py);
            bc.push(0x08);
            bc.push((nx - cx).clamp(-127, 127) as i8 as u8);
            bc.push((ny - cy).clamp(-127, 127) as i8 as u8);
            cx = nx;
            cy = ny;
        }
    }
    // Move pen up to final advance baseline position (advance_x, 0).
    let ax = i32::from(advance_x);
    if cx != ax || cy != 0 {
        bc.push(0x02);
        bc.push(0x08);
        bc.push((ax - cx).clamp(-127, 127) as i8 as u8);
        bc.push((-cy).clamp(-127, 127) as i8 as u8);
    }
    bc.push(0x00);
    bc
}

/// Builds the original Apache-2.0 `xcad-simplex.shx` (`AutoCAD-86 unifont 1.0`) binary font
/// covering printable ASCII (`0x20..=0x7E`), engineering symbols (`°`, `±`, `⌀`, `Ø`),
/// and GB structural steel rebar symbols (`%%130..%%133` / PUA `U+E130..U+E133`).
#[must_use]
pub fn build_xcad_simplex_shx() -> Vec<u8> {
    let mut records: Vec<(u16, Vec<u8>)> = Vec::new();

    // Helper for circle polyline centered at (cx, cy) with radius r.
    let circle_poly = |cx: f64, cy: f64, r: f64| -> Vec<(i8, i8)> {
        (0..=12)
            .map(|i| {
                let a = TAU * (i as f64) / 12.0;
                (
                    (cx + r * a.cos()).round() as i8,
                    (cy + r * a.sin()).round() as i8,
                )
            })
            .collect()
    };

    // Space
    records.push((0x20, encode_glyph_strokes(&[], 8)));

    type GlyphDef = (u16, &'static [&'static [(i8, i8)]], i8);
    // Core uppercase/lowercase/digits/punctuation vector strokes on 8x12 grid (above=12, below=3).
    let basic_glyphs: &[GlyphDef] = &[
        (b'!' as u16, &[&[(3, 12), (3, 4)], &[(3, 1), (3, 0)]], 6),
        (b'"' as u16, &[&[(2, 12), (2, 9)], &[(5, 12), (5, 9)]], 7),
        (
            b'#' as u16,
            &[
                &[(2, 0), (4, 12)],
                &[(6, 0), (8, 12)],
                &[(1, 4), (9, 4)],
                &[(1, 8), (9, 8)],
            ],
            10,
        ),
        (
            b'%' as u16,
            &[
                &[(1, 0), (9, 12)],
                &[(2, 10), (3, 10), (3, 9), (2, 9), (2, 10)],
                &[(7, 2), (8, 2), (8, 1), (7, 1), (7, 2)],
            ],
            11,
        ),
        (
            b'(' as u16,
            &[&[(5, 12), (3, 9), (2, 6), (3, 3), (5, 0)]],
            7,
        ),
        (
            b')' as u16,
            &[&[(2, 12), (4, 9), (5, 6), (4, 3), (2, 0)]],
            7,
        ),
        (
            b'*' as u16,
            &[&[(4, 3), (4, 9)], &[(1, 4), (7, 8)], &[(1, 8), (7, 4)]],
            9,
        ),
        (b'+' as u16, &[&[(4, 2), (4, 10)], &[(0, 6), (8, 6)]], 10),
        (b',' as u16, &[&[(3, 1), (2, -2)]], 6),
        (b'-' as u16, &[&[(1, 6), (7, 6)]], 9),
        (b'.' as u16, &[&[(2, 0), (3, 0), (3, 1), (2, 1), (2, 0)]], 6),
        (b'/' as u16, &[&[(1, 0), (7, 12)]], 9),
        (
            b'0' as u16,
            &[
                &[
                    (2, 0),
                    (6, 0),
                    (8, 2),
                    (8, 10),
                    (6, 12),
                    (2, 12),
                    (0, 10),
                    (0, 2),
                    (2, 0),
                ],
                &[(1, 2), (7, 10)],
            ],
            10,
        ),
        (
            b'1' as u16,
            &[&[(2, 10), (4, 12), (4, 0)], &[(2, 0), (6, 0)]],
            9,
        ),
        (
            b'2' as u16,
            &[&[(0, 9), (2, 12), (6, 12), (8, 9), (8, 7), (0, 0), (8, 0)]],
            10,
        ),
        (
            b'3' as u16,
            &[
                &[(0, 10), (2, 12), (6, 12), (8, 10), (8, 8), (6, 6), (3, 6)],
                &[(6, 6), (8, 4), (8, 2), (6, 0), (2, 0), (0, 2)],
            ],
            10,
        ),
        (b'4' as u16, &[&[(6, 0), (6, 12), (0, 4), (8, 4)]], 10),
        (
            b'5' as u16,
            &[&[
                (8, 12),
                (0, 12),
                (0, 7),
                (6, 7),
                (8, 5),
                (8, 2),
                (6, 0),
                (2, 0),
                (0, 2),
            ]],
            10,
        ),
        (
            b'6' as u16,
            &[&[
                (7, 12),
                (2, 12),
                (0, 9),
                (0, 2),
                (2, 0),
                (6, 0),
                (8, 2),
                (8, 5),
                (6, 7),
                (0, 7),
            ]],
            10,
        ),
        (b'7' as u16, &[&[(0, 12), (8, 12), (3, 0)]], 10),
        (
            b'8' as u16,
            &[&[
                (2, 6),
                (0, 8),
                (0, 10),
                (2, 12),
                (6, 12),
                (8, 10),
                (8, 8),
                (6, 6),
                (2, 6),
                (0, 4),
                (0, 2),
                (2, 0),
                (6, 0),
                (8, 2),
                (8, 4),
                (6, 6),
            ]],
            10,
        ),
        (
            b'9' as u16,
            &[&[
                (8, 5),
                (2, 5),
                (0, 7),
                (0, 10),
                (2, 12),
                (6, 12),
                (8, 10),
                (8, 3),
                (6, 0),
                (1, 0),
            ]],
            10,
        ),
        (
            b':' as u16,
            &[
                &[(2, 8), (3, 8), (3, 9), (2, 9), (2, 8)],
                &[(2, 1), (3, 1), (3, 2), (2, 2), (2, 1)],
            ],
            6,
        ),
        (
            b';' as u16,
            &[
                &[(2, 8), (3, 8), (3, 9), (2, 9), (2, 8)],
                &[(3, 2), (2, -2)],
            ],
            6,
        ),
        (b'<' as u16, &[&[(7, 10), (1, 6), (7, 2)]], 9),
        (b'=' as u16, &[&[(1, 8), (7, 8)], &[(1, 4), (7, 4)]], 9),
        (b'>' as u16, &[&[(1, 10), (7, 6), (1, 2)]], 9),
        (
            b'?' as u16,
            &[
                &[(1, 9), (3, 12), (6, 12), (8, 10), (8, 8), (4, 5), (4, 3)],
                &[(4, 1), (4, 0)],
            ],
            10,
        ),
        (
            b'@' as u16,
            &[&[
                (6, 4),
                (4, 4),
                (3, 5),
                (3, 7),
                (4, 8),
                (6, 8),
                (6, 4),
                (8, 4),
                (8, 9),
                (6, 11),
                (2, 11),
                (0, 9),
                (0, 3),
                (2, 1),
                (7, 1),
            ]],
            10,
        ),
        (
            b'A' as u16,
            &[&[(0, 0), (4, 12), (8, 0)], &[(2, 4), (6, 4)]],
            10,
        ),
        (
            b'B' as u16,
            &[
                &[(0, 0), (0, 12), (6, 12), (8, 10), (8, 8), (6, 6), (0, 6)],
                &[(6, 6), (8, 4), (8, 2), (6, 0), (0, 0)],
            ],
            10,
        ),
        (
            b'C' as u16,
            &[&[
                (8, 10),
                (6, 12),
                (2, 12),
                (0, 10),
                (0, 2),
                (2, 0),
                (6, 0),
                (8, 2),
            ]],
            10,
        ),
        (
            b'D' as u16,
            &[&[(0, 0), (0, 12), (5, 12), (8, 9), (8, 3), (5, 0), (0, 0)]],
            10,
        ),
        (
            b'E' as u16,
            &[&[(8, 12), (0, 12), (0, 0), (8, 0)], &[(0, 6), (6, 6)]],
            10,
        ),
        (
            b'F' as u16,
            &[&[(0, 0), (0, 12), (8, 12)], &[(0, 6), (6, 6)]],
            10,
        ),
        (
            b'G' as u16,
            &[&[
                (8, 10),
                (6, 12),
                (2, 12),
                (0, 10),
                (0, 2),
                (2, 0),
                (6, 0),
                (8, 2),
                (8, 6),
                (4, 6),
            ]],
            10,
        ),
        (
            b'H' as u16,
            &[&[(0, 0), (0, 12)], &[(8, 0), (8, 12)], &[(0, 6), (8, 6)]],
            10,
        ),
        (
            b'I' as u16,
            &[&[(2, 12), (6, 12)], &[(4, 12), (4, 0)], &[(2, 0), (6, 0)]],
            8,
        ),
        (
            b'J' as u16,
            &[&[(7, 12), (7, 2), (5, 0), (2, 0), (0, 2)]],
            9,
        ),
        (
            b'K' as u16,
            &[&[(0, 0), (0, 12)], &[(8, 12), (0, 5)], &[(3, 7), (8, 0)]],
            10,
        ),
        (b'L' as u16, &[&[(0, 12), (0, 0), (8, 0)]], 10),
        (
            b'M' as u16,
            &[&[(0, 0), (0, 12), (4, 5), (8, 12), (8, 0)]],
            10,
        ),
        (b'N' as u16, &[&[(0, 0), (0, 12), (8, 0), (8, 12)]], 10),
        (
            b'O' as u16,
            &[&[
                (2, 0),
                (6, 0),
                (8, 2),
                (8, 10),
                (6, 12),
                (2, 12),
                (0, 10),
                (0, 2),
                (2, 0),
            ]],
            10,
        ),
        (
            b'P' as u16,
            &[&[(0, 0), (0, 12), (6, 12), (8, 10), (8, 8), (6, 6), (0, 6)]],
            10,
        ),
        (
            b'Q' as u16,
            &[
                &[
                    (2, 0),
                    (6, 0),
                    (8, 2),
                    (8, 10),
                    (6, 12),
                    (2, 12),
                    (0, 10),
                    (0, 2),
                    (2, 0),
                ],
                &[(5, 3), (8, 0)],
            ],
            10,
        ),
        (
            b'R' as u16,
            &[
                &[(0, 0), (0, 12), (6, 12), (8, 10), (8, 8), (6, 6), (0, 6)],
                &[(4, 6), (8, 0)],
            ],
            10,
        ),
        (
            b'S' as u16,
            &[&[
                (8, 10),
                (6, 12),
                (2, 12),
                (0, 10),
                (0, 8),
                (2, 6),
                (6, 6),
                (8, 4),
                (8, 2),
                (6, 0),
                (2, 0),
                (0, 2),
            ]],
            10,
        ),
        (b'T' as u16, &[&[(0, 12), (8, 12)], &[(4, 12), (4, 0)]], 10),
        (
            b'U' as u16,
            &[&[(0, 12), (0, 2), (2, 0), (6, 0), (8, 2), (8, 12)]],
            10,
        ),
        (b'V' as u16, &[&[(0, 12), (4, 0), (8, 12)]], 10),
        (
            b'W' as u16,
            &[&[(0, 12), (2, 0), (4, 7), (6, 0), (8, 12)]],
            10,
        ),
        (b'X' as u16, &[&[(0, 12), (8, 0)], &[(8, 12), (0, 0)]], 10),
        (
            b'Y' as u16,
            &[&[(0, 12), (4, 6), (8, 12)], &[(4, 6), (4, 0)]],
            10,
        ),
        (b'Z' as u16, &[&[(0, 12), (8, 12), (0, 0), (8, 0)]], 10),
        (b'[' as u16, &[&[(5, 12), (2, 12), (2, 0), (5, 0)]], 7),
        (b'\\' as u16, &[&[(1, 12), (7, 0)]], 9),
        (b']' as u16, &[&[(2, 12), (5, 12), (5, 0), (2, 0)]], 7),
        (b'^' as u16, &[&[(1, 8), (4, 12), (7, 8)]], 9),
        (b'_' as u16, &[&[(0, -1), (8, -1)]], 10),
        (
            b'{' as u16,
            &[&[(6, 12), (4, 11), (4, 7), (2, 6), (4, 5), (4, 1), (6, 0)]],
            8,
        ),
        (b'|' as u16, &[&[(4, 12), (4, 0)]], 8),
        (
            b'}' as u16,
            &[&[(2, 12), (4, 11), (4, 7), (6, 6), (4, 5), (4, 1), (2, 0)]],
            8,
        ),
        (b'~' as u16, &[&[(0, 6), (2, 8), (6, 4), (8, 6)]], 10),
    ];

    for &(code, strokes, adv) in basic_glyphs {
        records.push((code, encode_glyph_strokes(strokes, adv)));
    }
    // Lowercase a..=z: compact x-height strokes derived cleanly.
    for ch in b'a'..=b'z' {
        let upper = ch.to_ascii_uppercase() as u16;
        if let Some((_, strokes, adv)) = basic_glyphs.iter().find(|&&(c, _, _)| c == upper) {
            let scaled_polys: Vec<Vec<(i8, i8)>> = strokes
                .iter()
                .map(|poly| {
                    poly.iter()
                        .map(|&(x, y)| {
                            (
                                ((i32::from(x) * 3) / 4) as i8,
                                ((i32::from(y) * 2) / 3) as i8,
                            )
                        })
                        .collect()
                })
                .collect();
            let refs: Vec<&[(i8, i8)]> = scaled_polys.iter().map(Vec::as_slice).collect();
            records.push((
                u16::from(ch),
                encode_glyph_strokes(&refs, ((*adv as i32 * 4) / 5) as i8),
            ));
        }
    }

    // Engineering symbols: ° (0x00B0), ± (0x00B1), Ø (0x00D8), ⌀ (0x2300)
    let deg_ring = circle_poly(3.0, 9.5, 2.0);
    records.push((0x00B0, encode_glyph_strokes(&[&deg_ring], 7)));
    records.push((
        0x00B1,
        encode_glyph_strokes(
            &[&[(4, 4), (4, 11)], &[(1, 7), (7, 7)], &[(1, 2), (7, 2)]],
            9,
        ),
    ));
    let diam_ring = circle_poly(4.5, 6.0, 4.0);
    let diam_slash: &[(i8, i8)] = &[(1, 1), (8, 11)];
    let diam_bc = encode_glyph_strokes(&[&diam_ring, diam_slash], 10);
    records.push((0x00D8, diam_bc.clone()));
    records.push((0x2300, diam_bc));

    // GB Structural Steel Rebar symbols (`%%130..%%139`) mapped identically to legacy `130..=139`,
    // primary PUA `U+E130..U+E139`, and alternate PUA `U+E530..U+E539`.
    let rebar_ring = circle_poly(5.0, 6.0, 3.5);
    let sup_f_v: &[(i8, i8)] = &[(9, 6), (9, 12), (12, 12)];
    let sup_f_mid: &[(i8, i8)] = &[(9, 9), (11, 9)];
    let sup_r_loop: &[(i8, i8)] = &[
        (9, 6),
        (9, 12),
        (11, 12),
        (12, 11),
        (12, 10),
        (11, 9),
        (9, 9),
    ];
    let sup_r_leg: &[(i8, i8)] = &[(10, 9), (12, 6)];

    let r0_bc = encode_glyph_strokes(&[&rebar_ring, &[(5, 1), (5, 11)]], 11);
    let r1_bc = encode_glyph_strokes(&[&rebar_ring, &[(5, 1), (5, 11)], &[(2, 1), (8, 1)]], 11);
    let r2_bc = encode_glyph_strokes(
        &[
            &rebar_ring,
            &[(4, 1), (4, 11)],
            &[(6, 1), (6, 11)],
            &[(2, 1), (8, 1)],
        ],
        11,
    );
    let r3_bc = encode_glyph_strokes(
        &[
            &rebar_ring,
            &[(4, 1), (4, 11)],
            &[(6, 1), (6, 11)],
            &[(2, 1), (8, 1)],
            &[(2, 11), (8, 11)],
        ],
        11,
    );
    // E134/E534 (%%134): E131 + superscript 'F' (HRBF335)
    let r4_bc = encode_glyph_strokes(
        &[
            &rebar_ring,
            &[(5, 1), (5, 11)],
            &[(2, 1), (8, 1)],
            sup_f_v,
            sup_f_mid,
        ],
        14,
    );
    // E135/E535 (%%135): E132 + superscript 'F' (HRBF400)
    let r5_bc = encode_glyph_strokes(
        &[
            &rebar_ring,
            &[(4, 1), (4, 11)],
            &[(6, 1), (6, 11)],
            &[(2, 1), (8, 1)],
            sup_f_v,
            sup_f_mid,
        ],
        14,
    );
    // E136/E536 (%%136): E133 + superscript 'F' (HRBF500)
    let r6_bc = encode_glyph_strokes(
        &[
            &rebar_ring,
            &[(4, 1), (4, 11)],
            &[(6, 1), (6, 11)],
            &[(2, 1), (8, 1)],
            &[(2, 11), (8, 11)],
            sup_f_v,
            sup_f_mid,
        ],
        14,
    );
    // E137/E537 (%%137): E132 + superscript 'R' (CRB550)
    let r7_bc = encode_glyph_strokes(
        &[
            &rebar_ring,
            &[(4, 1), (4, 11)],
            &[(6, 1), (6, 11)],
            &[(2, 1), (8, 1)],
            sup_r_loop,
            sup_r_leg,
        ],
        14,
    );
    // E138/E538 (%%138): E133 + superscript 'R' (CRB600H)
    let r8_bc = encode_glyph_strokes(
        &[
            &rebar_ring,
            &[(4, 1), (4, 11)],
            &[(6, 1), (6, 11)],
            &[(2, 1), (8, 1)],
            &[(2, 11), (8, 11)],
            sup_r_loop,
            sup_r_leg,
        ],
        14,
    );
    // E139/E539 (%%139): E130 + superscript 'R' (cold-rolled plain rebar)
    let r9_bc = encode_glyph_strokes(
        &[&rebar_ring, &[(5, 1), (5, 11)], sup_r_loop, sup_r_leg],
        14,
    );

    let rebar_bcs = [
        r0_bc, r1_bc, r2_bc, r3_bc, r4_bc, r5_bc, r6_bc, r7_bc, r8_bc, r9_bc,
    ];
    for (idx, bc) in rebar_bcs.into_iter().enumerate() {
        let off = idx as u16;
        records.push((130 + off, bc.clone()));
        records.push((REBAR_PUA_BASE as u16 + off, bc.clone()));
        records.push((REBAR_ALT_PUA_BASE as u16 + off, bc));
    }

    // Structural steel section symbols (`U+E150..U+E158` and `U+E550..U+E558`):
    // 0: equal angle, 1: unequal angle, 2: channel, 3: I-beam, 4: H-beam,
    // 5: round tube, 6: square tube, 7: C-purlin, 8: Z-purlin.
    let tube_outer = circle_poly(5.0, 6.0, 4.5);
    let tube_inner = circle_poly(5.0, 6.0, 2.5);
    let section_bcs = [
        // E150/E550: Equal angle
        encode_glyph_strokes(&[&[(1, 11), (1, 1), (11, 1)]], 12),
        // E151/E551: Unequal angle
        encode_glyph_strokes(&[&[(2, 12), (2, 1), (8, 1)]], 10),
        // E152/E552: Channel section
        encode_glyph_strokes(&[&[(8, 11), (2, 11), (2, 1), (8, 1)]], 10),
        // E153/E553: I-beam (narrow flanges)
        encode_glyph_strokes(
            &[&[(2, 11), (8, 11)], &[(5, 11), (5, 1)], &[(2, 1), (8, 1)]],
            10,
        ),
        // E154/E554: H-beam (wide flanges)
        encode_glyph_strokes(
            &[&[(0, 11), (10, 11)], &[(5, 11), (5, 1)], &[(0, 1), (10, 1)]],
            12,
        ),
        // E155/E555: Round hollow tube
        encode_glyph_strokes(&[&tube_outer, &tube_inner], 11),
        // E156/E556: Square hollow tube
        encode_glyph_strokes(
            &[
                &[(1, 1), (10, 1), (10, 10), (1, 10), (1, 1)],
                &[(3, 3), (8, 3), (8, 8), (3, 8), (3, 3)],
            ],
            12,
        ),
        // E157/E557: C-purlin (lipped channel)
        encode_glyph_strokes(&[&[(8, 9), (8, 11), (2, 11), (2, 1), (8, 1), (8, 3)]], 10),
        // E158/E558: Z-purlin (lipped Z-section)
        encode_glyph_strokes(&[&[(1, 9), (1, 11), (5, 11), (5, 1), (9, 1), (9, 3)]], 11),
    ];
    for (idx, bc) in section_bcs.into_iter().enumerate() {
        let off = idx as u16;
        records.push((STEEL_SECTION_PUA_BASE as u16 + off, bc.clone()));
        records.push((STEEL_SECTION_ALT_PUA_BASE as u16 + off, bc));
    }

    // Serialize as `AutoCAD-86 unifont 1.0\r\n\x1a`
    let mut out = Vec::new();
    out.extend_from_slice(b"AutoCAD-86 unifont 1.0\r\n\x1a");
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    let info = b"xCAD Simplex Apache-2.0\0\x0c\x03\x00\x00\x00\x00";
    out.extend_from_slice(&(info.len() as u16).to_le_bytes());
    out.extend_from_slice(info);
    for (code, bc) in records {
        out.extend_from_slice(&code.to_le_bytes());
        out.extend_from_slice(&(bc.len() as u16).to_le_bytes());
        out.extend_from_slice(&bc);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_codes::{REBAR_GRADE1_CHAR, REBAR_GRADE4_CHAR};

    #[test]
    fn simplex_shx_roundtrips_and_renders_ascii_and_rebar() {
        let bytes = build_xcad_simplex_shx();
        let font = ShxFont::parse(&bytes).unwrap();
        assert_eq!(font.format, ShxFormat::Unifont10);
        for ch in [
            'A',
            'Z',
            '0',
            '9',
            '⌀',
            '°',
            '±',
            REBAR_GRADE1_CHAR,
            REBAR_GRADE4_CHAR,
        ] {
            let g = font.eval_glyph(ch as u32).expect("glyph must exist");
            assert!(!g.strokes.is_empty(), "glyph {ch:?} must emit strokes");
            assert!(g.advance > 0.0);
        }
    }

    #[test]
    fn handles_i8_min_div_by_zero_and_subshape_recursion_cap() {
        // Build a malicious unifont testing:
        // - opcode 0x03 0x00 (divide by zero)
        // - opcode 0x04 0x00 (multiply by zero)
        // - opcode 0x08 0x80 0x80 (i8::MIN = -128 displacement)
        // - opcode 0x0A 0x08 0x80 (i8::MIN = -128 octant arc sc)
        // - opcode 0x0C 0x80 0x80 0x80 (i8::MIN = -128 bulge arc)
        // - opcode 0x07 0x00 0x41 (infinite self-recursion on glyph 0x41)
        let mut out = Vec::new();
        out.extend_from_slice(b"AutoCAD-86 unifont 1.0\r\n\x1a");
        out.extend_from_slice(&1u32.to_le_bytes());
        let info = b"Torture\0\x06\x02\x00\x00\x00\x00";
        out.extend_from_slice(&(info.len() as u16).to_le_bytes());
        out.extend_from_slice(info);
        let evil_bc: &[u8] = &[
            0x03, 0x00, 0x04, 0x00, 0x08, 0x80, 0x80, 0x0A, 0x08, 0x80, 0x0C, 0x80, 0x80, 0x80,
            0x07, 0x00, 0x41, 0x00,
        ];
        out.extend_from_slice(&0x0041u16.to_le_bytes());
        out.extend_from_slice(&(evil_bc.len() as u16).to_le_bytes());
        out.extend_from_slice(evil_bc);

        let font = ShxFont::parse(&out).unwrap();
        let g = font.eval_glyph(0x41).unwrap();
        assert!(!g.strokes.is_empty());
        assert!(g.advance.is_finite());
    }

    #[test]
    fn parses_extended_bigfont_subshape_07_00() {
        // Minimal Bigfont 1.0 with extended flag = 1, glyph 0x1001 invoking 0x07 0x00 0x10 0x02 ...
        let mut out = Vec::new();
        out.extend_from_slice(b"AutoCAD-86 bigfont 1.0\r\n\x1a");
        out.extend_from_slice(&3u16.to_le_bytes()); // item_count
        out.extend_from_slice(&3u16.to_le_bytes()); // num_entries
        out.extend_from_slice(&0u16.to_le_bytes()); // num_ranges
        let dir_start = out.len();
        out.resize(dir_start + 3 * 8, 0);

        let write_entry = |buf: &mut Vec<u8>, idx: usize, code: u16, payload: &[u8]| {
            let offset = buf.len() as u32;
            buf.extend_from_slice(payload);
            let pos = dir_start + idx * 8;
            buf[pos..pos + 2].copy_from_slice(&code.to_le_bytes());
            buf[pos + 2..pos + 4].copy_from_slice(&(payload.len() as u16).to_le_bytes());
            buf[pos + 4..pos + 8].copy_from_slice(&offset.to_le_bytes());
        };

        // Entry 0: header metadata (above=16, below=0, modes=0, extended=1)
        write_entry(&mut out, 0, 0, b"ExtBig\0\x10\x00\x00\x01");
        // Entry 1: subshape 0x1002 draws a single horizontal stroke
        write_entry(&mut out, 1, 0x1002, &[0x01, 0x08, 0x08, 0x00, 0x00]);
        // Entry 2: glyph 0x1001 invokes extended 8-byte subshape 0x07 0x00 0x10 0x02 (x=2, y=2, w=16, h=16)
        write_entry(
            &mut out,
            2,
            0x1001,
            &[0x07, 0x00, 0x10, 0x02, 0x02, 0x02, 0x10, 0x10, 0x00],
        );

        let font = ShxFont::parse(&out).unwrap();
        assert_eq!(font.format, ShxFormat::Bigfont10);
        assert!(font.is_extended_bigfont);
        let g = font.eval_glyph(0x1001).unwrap();
        assert_eq!(g.strokes.len(), 1);
    }

    fn build_unifont_with_glyphs(above: u8, glyphs: &[(u16, &[u8])]) -> ShxFont {
        let mut out = Vec::new();
        out.extend_from_slice(b"AutoCAD-86 unifont 1.0\r\n\x1a");
        out.extend_from_slice(&(glyphs.len() as u32).to_le_bytes());
        let mut info = b"TestUni\0".to_vec();
        info.extend_from_slice(&[above, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&(info.len() as u16).to_le_bytes());
        out.extend_from_slice(&info);
        for &(code, bc) in glyphs {
            out.extend_from_slice(&code.to_le_bytes());
            out.extend_from_slice(&(bc.len() as u16).to_le_bytes());
            out.extend_from_slice(bc);
        }
        ShxFont::parse(&out).unwrap()
    }

    #[test]
    fn decodes_0a_and_0b_arcs_using_sign_magnitude_octant_bitfield() {
        // 0xC3 = sign bit 1 (CW), m = 0x43 => s0 = 4 (180°), n = 3 octants CW => ends at octant 1 (45°).
        // With above = 10, R = 10, pen starts at (0, 0) which is at theta_s = 180° on the circle,
        // so Center = (0 - 10*cos(pi), 0 - 10*sin(pi)) = (10, 0),
        // End = (10 + 10*cos(45°), 0 + 10*sin(45°)) = (10 + 7.0710678, 7.0710678).
        // Normalized by above=10 => (1.70710678, 0.70710678).
        let font = build_unifont_with_glyphs(
            10,
            &[
                (0x41, &[0x0A, 10, 0xC3, 0x00]),
                // 0x0B fractional arc: s_off=128 (0.5 oct), e_off=128 (0.5 oct), R=10, oct=0x02 (CCW, s0=0, n=2 => n_eff=1)
                // o_start = 0.5 (22.5°), o_end = 1.5 (67.5°), sweep = +45°
                (0x42, &[0x0B, 128, 128, 0, 10, 0x02, 0x00]),
            ],
        );

        let g_a = font.eval_glyph(0x41).unwrap();
        let last_a = g_a.strokes.last().unwrap().p1;
        let exp_x = 1.0 + core::f64::consts::FRAC_1_SQRT_2;
        let exp_y = core::f64::consts::FRAC_1_SQRT_2;
        assert!(
            (last_a[0] - exp_x).abs() < 1e-6 && (last_a[1] - exp_y).abs() < 1e-6,
            "0x0A oct=0xC3 must decode as CW s0=4 n=3 -> ({exp_x:.6}, {exp_y:.6}), got {last_a:?}"
        );

        let g_b = font.eval_glyph(0x42).unwrap();
        let last_b = g_b.strokes.last().unwrap().p1;
        let ts = 0.5 * FRAC_PI_4;
        let te = 1.5 * FRAC_PI_4;
        let exp_bx = -ts.cos() + te.cos();
        let exp_by = -ts.sin() + te.sin();
        assert!(
            (last_b[0] - exp_bx).abs() < 1e-6 && (last_b[1] - exp_by).abs() < 1e-6,
            "0x0B fractional arc expected ({exp_bx:.6}, {exp_by:.6}), got {last_b:?}"
        );
    }

    #[test]
    fn poly_bulge_0d_consumes_only_two_zero_terminator_bytes_and_clamps_i8_min() {
        // 0x0D with one semicircle segment (dx=10, dy=0, bulge=-128 clamped to -127 => b=-1.0 CW above chord),
        // terminated by 0x00 0x00 (ONLY 2 bytes!), followed IMMEDIATELY by 0x08 (dx=0, dy=5) and 0x00.
        let bc: &[u8] = &[0x0D, 10, 0, 0x80, 0x00, 0x00, 0x08, 0, 5, 0x00];
        let font = build_unifont_with_glyphs(10, &[(0x41, bc)]);
        let g = font.eval_glyph(0x41).unwrap();
        // Semicircle ends at (1.0, 0.0), then 0x08 draws vertically to (1.0, 0.5).
        let last = g.strokes.last().unwrap().p1;
        assert!(
            (last[0] - 1.0).abs() < 1e-6 && (last[1] - 0.5).abs() < 1e-6,
            "0x0D terminator must consume only 2 bytes so trailing 0x08 runs, got end {last:?}"
        );
        // Check midpoint of CW semicircle (b=-1.0) went above chord (y ≈ +0.5).
        let max_y = g
            .strokes
            .iter()
            .map(|s| s.p0[1].max(s.p1[1]))
            .fold(0.0f64, f64::max);
        assert!(
            (max_y - 0.5).abs() < 1e-4,
            "clamped bulge=-127 must produce exact radius 0.5 semicircle, got max_y={max_y}"
        );
    }

    #[test]
    fn vert_only_0e_skips_7byte_extended_subshape_and_chained_0e_and_persists_state() {
        // Build a BigFont 1.0 (above=16) with:
        // - glyph 0x2001: 0x0E 0x07 0x00 0x10 0x02 0x01 0x01 0x08 0x08 (skipped in horizontal mode: 7 operand bytes!)
        //   followed by chained 0x0E 0x0E 0x08 0x05 0x05 (skipped!),
        //   followed by real stroke 0x08 0x08 0x00 (draws from 0 -> 8 in x).
        // - glyph 0x2002: executes 0x07 0x00 0x00 0x41 (ox=2, oy=4, subW=8, subH=16) referencing paired base_font glyph 0x41!
        let mut out = Vec::new();
        out.extend_from_slice(b"AutoCAD-86 bigfont 1.0\r\n\x1a");
        out.extend_from_slice(&3u16.to_le_bytes());
        out.extend_from_slice(&3u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        let dir_start = out.len();
        out.resize(dir_start + 3 * 8, 0);

        let write_entry = |buf: &mut Vec<u8>, idx: usize, code: u16, payload: &[u8]| {
            let offset = buf.len() as u32;
            buf.extend_from_slice(payload);
            let pos = dir_start + idx * 8;
            buf[pos..pos + 2].copy_from_slice(&code.to_le_bytes());
            buf[pos + 2..pos + 4].copy_from_slice(&(payload.len() as u16).to_le_bytes());
            buf[pos + 4..pos + 8].copy_from_slice(&offset.to_le_bytes());
        };
        write_entry(&mut out, 0, 0, b"ExtBig2\0\x10\x00\x00\x10");
        write_entry(
            &mut out,
            1,
            0x2001,
            &[
                0x0E, 0x07, 0x00, 0x10, 0x02, 0x01, 0x01, 0x08, 0x08, 0x0E, 0x0E, 0x08, 0x05, 0x05,
                0x08, 0x08, 0x00, 0x00,
            ],
        );
        // 0x2002: extended subshape calling base_font 0x0041 at offset (2, 4) with subW=8, subH=16
        write_entry(
            &mut out,
            2,
            0x2002,
            &[0x07, 0x00, 0x00, 0x41, 0x02, 0x04, 0x08, 0x10, 0x00],
        );
        let big_font = ShxFont::parse(&out).unwrap();
        let g1 = big_font.eval_glyph(0x2001).unwrap();
        assert_eq!(g1.strokes.len(), 1);
        assert!((g1.strokes[0].p0[0]).abs() < 1e-6 && (g1.strokes[0].p1[0] - 0.5).abs() < 1e-6);

        // Paired base font (above=8) with glyph 0x41 drawing (0,0)->(8,8):
        // Normalized into big_font (above=16) with subW=8/16=0.5, subH=16/16=1.0, base norm=16/8=2.0:
        // dx = 8 * (0.5 * 2.0) = 8, dy = 8 * (1.0 * 2.0) = 16; offset (2, 4) -> (2,4)..(10,20) / 16 = (0.125,0.25)..(0.625,1.25).
        let base_font = build_unifont_with_glyphs(8, &[(0x41, &[0x08, 8, 8, 0x00])]);
        let mut st = ShxEvalState::default();
        let g2 = big_font
            .eval_glyph_with_state(0x2002, &mut st, Some(&base_font))
            .unwrap();
        assert_eq!(g2.strokes.len(), 1);
        assert!((g2.strokes[0].p0[0] - 0.125).abs() < 1e-6);
        assert!((g2.strokes[0].p0[1] - 0.25).abs() < 1e-6);
        assert!((g2.strokes[0].p1[0] - 0.625).abs() < 1e-6);
        assert!((g2.strokes[0].p1[1] - 1.25).abs() < 1e-6);
        // Saved state must be restored after 0x07 0x00!
        assert!((st.pen_x).abs() < 1e-6 && (st.pen_y).abs() < 1e-6);
        assert!((st.scale_x - 1.0).abs() < 1e-6 && (st.scale_y - 1.0).abs() < 1e-6);

        // Cross-glyph state persistence: glyph 1 divides scale by 2, lifts pen, moves up +4 (scaled => +2);
        // glyph 2 draws (0,0)+(4,0) with persisted scale=0.5, y=2, and reset pen_down=true => (0, 0.2)..(0.2, 0.2).
        let stateful = build_unifont_with_glyphs(
            10,
            &[
                (0x140, &[0x03, 0x02, 0x02, 0x08, 0, 4, 0x00]),
                (0x41, &[0x08, 4, 0, 0x00]),
            ],
        );
        let run = stateful.eval_text_codes(&[0x140, 0x41], None);
        assert_eq!(run.strokes.len(), 1);
        assert!((run.strokes[0].p0[0] - 0.0).abs() < 1e-6);
        assert!((run.strokes[0].p0[1] - 0.2).abs() < 1e-6);
        assert!((run.strokes[0].p1[0] - 0.2).abs() < 1e-6);
        assert!((run.strokes[0].p1[1] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn simplex_shx_provides_identical_dual_pua_rebar_and_section_glyphs() {
        let bytes = build_xcad_simplex_shx();
        let font = ShxFont::parse(&bytes).unwrap();

        for offset in 0u32..=9u32 {
            let g_e1 = font
                .eval_glyph(0xE130 + offset)
                .unwrap_or_else(|| panic!("missing U+{:04X}", 0xE130 + offset));
            let g_e5 = font
                .eval_glyph(0xE530 + offset)
                .unwrap_or_else(|| panic!("missing U+{:04X}", 0xE530 + offset));
            assert!(!g_e1.strokes.is_empty());
            assert_eq!(
                g_e1,
                g_e5,
                "dual PUA rebar glyphs U+{:04X} and U+{:04X} must match identically",
                0xE130 + offset,
                0xE530 + offset
            );
        }

        for offset in 0u32..=8u32 {
            let g_e1 = font
                .eval_glyph(0xE150 + offset)
                .unwrap_or_else(|| panic!("missing U+{:04X}", 0xE150 + offset));
            let g_e5 = font
                .eval_glyph(0xE550 + offset)
                .unwrap_or_else(|| panic!("missing U+{:04X}", 0xE550 + offset));
            assert!(!g_e1.strokes.is_empty());
            assert_eq!(
                g_e1,
                g_e5,
                "dual PUA steel section glyphs U+{:04X} and U+{:04X} must match identically",
                0xE150 + offset,
                0xE550 + offset
            );
        }
    }

    #[test]
    fn non_extended_bigfont_uses_2byte_07_extended_uses_meta3_width_and_bulge_is_anisotropic() {
        let write_ent = |buf: &mut Vec<u8>, dir: usize, idx: usize, code: u16, payload: &[u8]| {
            let off = buf.len() as u32;
            buf.extend_from_slice(payload);
            let p = dir + idx * 8;
            buf[p..p + 2].copy_from_slice(&code.to_le_bytes());
            buf[p + 2..p + 4].copy_from_slice(&(payload.len() as u16).to_le_bytes());
            buf[p + 4..p + 8].copy_from_slice(&off.to_le_bytes());
        };

        // 1. Non-extended BigFont (`meta[3] == 0`): `0x07 0x00 0x41` must consume ONLY 2 operand bytes!
        let mut non_ext = Vec::new();
        non_ext.extend_from_slice(b"AutoCAD-86 bigfont 1.0\r\n\x1a");
        non_ext.extend_from_slice(&3u16.to_le_bytes());
        non_ext.extend_from_slice(&3u16.to_le_bytes());
        non_ext.extend_from_slice(&0u16.to_le_bytes());
        let dir0 = non_ext.len();
        non_ext.resize(dir0 + 3 * 8, 0);
        write_ent(&mut non_ext, dir0, 0, 0, b"StdBig\0\x10\x00\x00\x00");
        write_ent(&mut non_ext, dir0, 1, 0x0041, &[0x08, 0x04, 0x00, 0x00]);
        write_ent(
            &mut non_ext,
            dir0,
            2,
            0x2001,
            &[0x07, 0x00, 0x41, 0x08, 0x04, 0x00, 0x08, 0x04, 0x00, 0x00],
        );
        let std_big = ShxFont::parse(&non_ext).unwrap();
        assert!(!std_big.is_extended_bigfont);
        let g_std = std_big.eval_glyph(0x2001).unwrap();
        assert_eq!(
            g_std.strokes.len(),
            3,
            "non-extended bigfont 0x07 0x00 0x41 must consume only 2 bytes, got {}",
            g_std.strokes.len()
        );

        // 2. Extended BigFont (`meta[3] = 8` declared base_width, `above = 16`):
        //    `0x07 0x00` with subW=16, subH=16 stretches X by 2.0 and Y by 1.0.
        //    CW semicircle bulge arc `(dx=4, dy=0, bulge=-127)` must span X=8/16=0.5 with apex Y=2/16=0.125 (NOT 0.25!).
        let mut ext = Vec::new();
        ext.extend_from_slice(b"AutoCAD-86 bigfont 1.0\r\n\x1a");
        ext.extend_from_slice(&3u16.to_le_bytes());
        ext.extend_from_slice(&3u16.to_le_bytes());
        ext.extend_from_slice(&0u16.to_le_bytes());
        let dir1 = ext.len();
        ext.resize(dir1 + 3 * 8, 0);
        write_ent(&mut ext, dir1, 0, 0, b"ExtW8\0\x10\x00\x00\x08");
        write_ent(&mut ext, dir1, 1, 0x1002, &[0x0C, 4, 0, 0x81, 0x00]);
        write_ent(
            &mut ext,
            dir1,
            2,
            0x2002,
            &[0x07, 0x00, 0x10, 0x02, 0, 0, 16, 16, 0x00],
        );
        let ext_big = ShxFont::parse(&ext).unwrap();
        assert!(ext_big.is_extended_bigfont);
        assert!((ext_big.base_width - 8.0).abs() < 1e-9);
        let g_ext = ext_big.eval_glyph(0x2002).unwrap();
        let end_x = g_ext.strokes.last().unwrap().p1[0];
        let max_y = g_ext
            .strokes
            .iter()
            .map(|s| s.p0[1].max(s.p1[1]))
            .fold(0.0f64, f64::max);
        assert!(
            (end_x - 0.5).abs() < 1e-5,
            "extended meta[3]=8 base_width with subW=16 must scale X to 0.5, got {end_x}"
        );
        assert!(
            (max_y - 0.125).abs() < 1e-4,
            "anisotropic bulge arc (sx=2, sy=1) must keep Y apex at 0.125 (not 0.25), got {max_y}"
        );
    }
}
