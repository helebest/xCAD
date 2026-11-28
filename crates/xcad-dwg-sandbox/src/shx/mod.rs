//! Safe SHX / BigFont vector font virtual machine (`shapes 1.0/1.1`, `unifont 1.0`, `bigfont 1.0`).
//!
//! Safety guarantees:
//! - Widens all `i8` displacements to `i32`/`f64` BEFORE negation (zero `i8::MIN = -128` overflow).
//! - Guards opcodes `0x03`/`0x04` against divide-by-zero / zero scale.
//! - Caps subshape recursion (`MAX_SUBSHAPE_DEPTH = 16`), stack depth (`64`), and VM steps (`4096`).

use crate::ir::SandboxError;
use crate::text_codes::{
    REBAR_GRADE1_CHAR, REBAR_GRADE2_CHAR, REBAR_GRADE3_CHAR, REBAR_GRADE4_CHAR,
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

/// Parsed SHX font table ready for safe bytecode evaluation.
#[derive(Clone, Debug)]
pub struct ShxFont {
    pub format: ShxFormat,
    pub above: f64,
    pub below: f64,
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

        Ok(Self {
            format,
            above: above.max(1.0),
            below,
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

        Ok(Self {
            format: ShxFormat::Unifont10,
            above: above.max(1.0),
            below,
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
                        // Extended bigfont flag in header byte 3 (`1` = extended bigfont with 8-byte 0x07 0x00 subshape).
                        if meta[3] != 0 {
                            is_extended = true;
                        }
                    }
                }
            } else {
                let def = if let Some(nul) = payload.iter().position(|&b| b == 0) {
                    if nul + 1 < payload.len() {
                        &payload[nul + 1..]
                    } else {
                        payload
                    }
                } else {
                    payload
                };
                glyph_bytes.insert(code, def.to_vec());
            }
        }

        Ok(Self {
            format: ShxFormat::Bigfont10,
            above: above.max(1.0),
            below,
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

    /// Evaluates a glyph code into normalized strokes (unit height = `1.0`) and horizontal advance.
    #[must_use]
    pub fn eval_glyph(&self, code: u32) -> Option<ShxGlyph> {
        let bytecode = self.glyph_bytes.get(&code)?;
        let mut vm = VmState {
            x: 0.0,
            y: 0.0,
            pen_down: true,
            scale: 1.0,
            stack: Vec::new(),
            strokes: Vec::new(),
            steps: 0,
            max_x: 0.0,
        };
        self.exec_bytecode(bytecode, &mut vm, 0);

        let inv_h = 1.0 / self.above.max(1.0);
        let strokes = vm
            .strokes
            .into_iter()
            .map(|s| ShxStroke {
                p0: [s.p0[0] * inv_h, s.p0[1] * inv_h],
                p1: [s.p1[0] * inv_h, s.p1[1] * inv_h],
            })
            .collect();
        let adv_raw = if vm.x > 0.0 {
            vm.x
        } else if vm.max_x > 0.0 {
            vm.max_x + self.above * 0.2
        } else {
            self.above * 0.6
        };
        Some(ShxGlyph {
            strokes,
            advance: (adv_raw * inv_h).clamp(0.1, 4.0),
        })
    }

    fn exec_bytecode(&self, code: &[u8], vm: &mut VmState, depth: usize) {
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
                skip_next = true;
                continue;
            }

            if op >= 0x10 {
                let dist = f64::from(op >> 4);
                let dir = (op & 0x0F) as usize;
                let (ux, uy) = POLAR_DIRS[dir];
                if !skip_next {
                    vm.move_rel(ux * dist * vm.scale, uy * dist * vm.scale);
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
                        let next_scale = vm.scale / f64::from(divisor);
                        if next_scale.is_finite() && next_scale > 1.0e-6 {
                            vm.scale = next_scale;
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
                        let next_scale = vm.scale * f64::from(factor);
                        if next_scale.is_finite() && next_scale < 1.0e6 {
                            vm.scale = next_scale;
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
                    // Subshape invocation (with extended bigfont `0x07 0x00` 8-byte form & recursion cap 16).
                    if self.format == ShxFormat::Bigfont10
                        && self.is_extended_bigfont
                        && code.get(ip) == Some(&0x00)
                    {
                        // Extended bigfont subshape: [0x00, code_hi, code_lo, x_off, y_off, w, h]
                        let Some(ext) = code.get(ip..ip + 7) else {
                            break;
                        };
                        ip += 7;
                        if !skip_next {
                            let sub_code = u32::from(u16::from_be_bytes([ext[1], ext[2]]));
                            let x_off = f64::from(i32::from(ext[3] as i8));
                            let y_off = f64::from(i32::from(ext[4] as i8));
                            let w = f64::from(ext[5]);
                            let h = f64::from(ext[6]);
                            if let Some(sub_bc) = self.glyph_bytes.get(&sub_code) {
                                let saved = (vm.x, vm.y, vm.scale);
                                vm.x += x_off * vm.scale;
                                vm.y += y_off * vm.scale;
                                let s_factor = if w > 0.0 && h > 0.0 {
                                    (w.min(h) / self.above.max(1.0)).clamp(0.05, 4.0)
                                } else {
                                    1.0
                                };
                                vm.scale *= s_factor;
                                self.exec_bytecode(sub_bc, vm, depth + 1);
                                vm.x = saved.0;
                                vm.y = saved.1;
                                vm.scale = saved.2;
                            }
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
                                self.exec_bytecode(sub_bc, vm, depth + 1);
                            }
                        }
                    } else {
                        let Some(&sub_code) = code.get(ip) else {
                            break;
                        };
                        ip += 1;
                        if !skip_next {
                            if let Some(sub_bc) = self.glyph_bytes.get(&u32::from(sub_code)) {
                                self.exec_bytecode(sub_bc, vm, depth + 1);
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
                        let dx = f64::from(i32::from(pair[0] as i8)) * vm.scale;
                        let dy = f64::from(i32::from(pair[1] as i8)) * vm.scale;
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
                            let dx = f64::from(i32::from(pair[0] as i8)) * vm.scale;
                            let dy = f64::from(i32::from(pair[1] as i8)) * vm.scale;
                            vm.move_rel(dx, dy);
                        }
                    }
                }
                0x0A => {
                    // Octant arc: [radius, sc] where sc = signed (start_octant << 4 | num_octants).
                    let Some(args) = code.get(ip..ip + 2) else {
                        break;
                    };
                    ip += 2;
                    if !skip_next {
                        let radius = f64::from(args[0]) * vm.scale;
                        // Widen i8 -> i32 BEFORE negating! Prevents i8::MIN (-128) overflow!
                        let sc_i32 = i32::from(args[1] as i8);
                        let ccw = sc_i32 >= 0;
                        let abs_sc = sc_i32.unsigned_abs();
                        let start_oct = ((abs_sc >> 4) & 0x07) as i32;
                        let count_oct = (abs_sc & 0x07) as i32;
                        let oct_span = if count_oct == 0 { 8 } else { count_oct };
                        let start_angle = f64::from(start_oct) * FRAC_PI_4;
                        let sweep = f64::from(oct_span) * FRAC_PI_4 * if ccw { 1.0 } else { -1.0 };
                        vm.emit_arc(radius, start_angle, sweep);
                    }
                }
                0x0B => {
                    // Fractional arc: [start_off, end_off, high_r, low_r, sc].
                    let Some(args) = code.get(ip..ip + 5) else {
                        break;
                    };
                    ip += 5;
                    if !skip_next {
                        let start_off = f64::from(args[0]) / 256.0 * FRAC_PI_4;
                        let end_off = f64::from(args[1]) / 256.0 * FRAC_PI_4;
                        let radius = f64::from(u16::from_be_bytes([args[2], args[3]])) * vm.scale;
                        let sc_i32 = i32::from(args[4] as i8);
                        let ccw = sc_i32 >= 0;
                        let abs_sc = sc_i32.unsigned_abs();
                        let start_oct = ((abs_sc >> 4) & 0x07) as i32;
                        let count_oct = (abs_sc & 0x07) as i32;
                        let oct_span = if count_oct == 0 { 8 } else { count_oct };
                        let sign = if ccw { 1.0 } else { -1.0 };
                        let start_angle = f64::from(start_oct) * FRAC_PI_4 + sign * start_off;
                        let mut sweep = f64::from(oct_span) * FRAC_PI_4;
                        if end_off > 0.0 {
                            sweep = (sweep - FRAC_PI_4).max(0.0) + end_off;
                        }
                        sweep = (sweep - start_off).max(0.01) * sign;
                        vm.emit_arc(radius, start_angle, sweep);
                    }
                }
                0x0C => {
                    // Bulge-specified arc: [dx, dy, bulge]. Widen i8 -> i32 -> f64 before negation!
                    let Some(args) = code.get(ip..ip + 3) else {
                        break;
                    };
                    ip += 3;
                    if !skip_next {
                        let dx = f64::from(i32::from(args[0] as i8)) * vm.scale;
                        let dy = f64::from(i32::from(args[1] as i8)) * vm.scale;
                        let bulge = f64::from(i32::from(args[2] as i8)) / 127.0;
                        vm.emit_bulge_arc(dx, dy, bulge);
                    }
                }
                0x0D => {
                    // Poly-bulge arc terminated by (0, 0).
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
                            let dx = f64::from(i32::from(pair[0] as i8)) * vm.scale;
                            let dy = f64::from(i32::from(pair[1] as i8)) * vm.scale;
                            let bulge = f64::from(i32::from(bulge_b as i8)) / 127.0;
                            vm.emit_bulge_arc(dx, dy, bulge);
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
    scale: f64,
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

    fn emit_arc(&mut self, radius: f64, start_angle: f64, sweep: f64) {
        if !radius.is_finite() || radius <= 1.0e-6 || !sweep.is_finite() {
            return;
        }
        let cx = self.x - radius * start_angle.cos();
        let cy = self.y - radius * start_angle.sin();
        let segs = ((sweep.abs() / (PI / 8.0)).ceil() as usize).clamp(4, 32);
        for i in 1..=segs {
            let a = start_angle + sweep * (i as f64) / (segs as f64);
            let nx = cx + radius * a.cos();
            let ny = cy + radius * a.sin();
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

    fn emit_bulge_arc(&mut self, dx: f64, dy: f64, bulge: f64) {
        if !dx.is_finite() || !dy.is_finite() || !bulge.is_finite() || bulge.abs() < 1.0e-4 {
            self.move_rel(dx, dy);
            return;
        }
        let chord = (dx * dx + dy * dy).sqrt();
        if chord <= 1.0e-6 {
            return;
        }
        let theta = 4.0 * bulge.atan();
        let half_sin = (theta * 0.5).sin();
        if half_sin.abs() <= 1.0e-6 {
            self.move_rel(dx, dy);
            return;
        }
        let radius = (chord * 0.5 / half_sin).abs();
        let mid_x = self.x + dx * 0.5;
        let mid_y = self.y + dy * 0.5;
        let sagitta_offset = chord * 0.5 / (theta * 0.5).tan();
        let nx_unit = -dy / chord;
        let ny_unit = dx / chord;
        let cx = mid_x + nx_unit * sagitta_offset;
        let cy = mid_y + ny_unit * sagitta_offset;
        let start_angle = (self.y - cy).atan2(self.x - cx);
        let segs = ((theta.abs() / (PI / 8.0)).ceil() as usize).clamp(4, 32);
        for i in 1..=segs {
            let a = start_angle + theta * (i as f64) / (segs as f64);
            let px = cx + radius * a.cos();
            let py = cy + radius * a.sin();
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

    // GB Structural Steel Rebar symbols: %%130..%%133 (mapped to both 130..=133 and PUA U+E130..U+E133)
    let rebar_ring = circle_poly(5.0, 6.0, 3.5);
    let r1_bc = encode_glyph_strokes(&[&rebar_ring, &[(5, 1), (5, 11)]], 11);
    let r2_bc = encode_glyph_strokes(&[&rebar_ring, &[(5, 1), (5, 11)], &[(2, 1), (8, 1)]], 11);
    let r3_bc = encode_glyph_strokes(
        &[
            &rebar_ring,
            &[(4, 1), (4, 11)],
            &[(6, 1), (6, 11)],
            &[(2, 1), (8, 1)],
        ],
        11,
    );
    let r4_bc = encode_glyph_strokes(
        &[
            &rebar_ring,
            &[(4, 1), (4, 11)],
            &[(6, 1), (6, 11)],
            &[(2, 1), (8, 1)],
            &[(2, 11), (8, 11)],
        ],
        11,
    );
    for (legacy, pua, bc) in [
        (130u16, REBAR_GRADE1_CHAR as u16, r1_bc),
        (131u16, REBAR_GRADE2_CHAR as u16, r2_bc),
        (132u16, REBAR_GRADE3_CHAR as u16, r3_bc),
        (133u16, REBAR_GRADE4_CHAR as u16, r4_bc),
    ] {
        records.push((legacy, bc.clone()));
        records.push((pua, bc));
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
}
