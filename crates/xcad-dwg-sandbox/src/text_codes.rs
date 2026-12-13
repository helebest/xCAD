//! Shared CAD text escape, single-line control code (`%%`), and `MTEXT` inline format decoder.
//!
//! Shared by both the DWG WASI sandbox and the pure-Rust DXF parser.

use encoding_rs::{BIG5, EUC_KR, GB18030, SHIFT_JIS, WINDOWS_1252};

/// Private Use Area base for GB structural steel rebar symbols (`%%130..%%139`).
pub const REBAR_PUA_BASE: u32 = 0xE130;
/// Alternate PUA base used by drawings storing rebar symbols directly in `U+E530..U+E539`.
pub const REBAR_ALT_PUA_BASE: u32 = 0xE530;
/// Private Use Area base for structural steel section symbols (`U+E150..U+E158`).
pub const STEEL_SECTION_PUA_BASE: u32 = 0xE150;
/// Alternate PUA base for structural steel section symbols (`U+E550..U+E558`).
pub const STEEL_SECTION_ALT_PUA_BASE: u32 = 0xE550;
pub const REBAR_GRADE1_CHAR: char = '\u{E130}'; // %%130 HPB300 (Grade I)
pub const REBAR_GRADE2_CHAR: char = '\u{E131}'; // %%131 HRB335 (Grade II)
pub const REBAR_GRADE3_CHAR: char = '\u{E132}'; // %%132 HRB400 (Grade III)
pub const REBAR_GRADE4_CHAR: char = '\u{E133}'; // %%133 HRB500 (Grade IV)

/// Maximum `{ ... }` nesting depth in `MTEXT` scope stack.
pub const MAX_SCOPE_DEPTH: usize = 64;

/// Active inline formatting state inside an `MTEXT` or `TEXT` span.
#[derive(Clone, Debug, PartialEq)]
pub struct InlineStyle {
    pub font: Option<String>,
    /// True when the active inline font override came from uppercase `\F...;` (SHX/BigFont),
    /// false when from lowercase `\f...;` (TrueType) or unset.
    pub font_is_shx: bool,
    pub height_factor: f64,
    pub abs_height: Option<f64>,
    pub width_factor: f64,
    pub oblique_deg: f64,
    pub tracking: f64,
    /// Vertical alignment (`0` = bottom, `1` = center, `2` = top).
    pub alignment: u8,
    /// Optional ACI color override (`1..=255`).
    pub color_aci: Option<u8>,
    pub underline: bool,
    pub overline: bool,
    pub strikethrough: bool,
    /// Optional inline TrueType bold override (`\f...|b1;` / `|b0;`).
    pub bold: Option<bool>,
    /// Optional inline TrueType italic override (`\f...|i1;` / `|i0;`).
    pub italic: Option<bool>,
    /// Baseline vertical offset ratio in multiples of base text height (`+` superscript, `-` subscript).
    pub baseline_shift_ratio: f64,
    /// Circled axis number mode (`0` = none, `1` = 1-char, `2` = 2-char, `3` = 3-char).
    pub circled_chars: u8,
}

impl Default for InlineStyle {
    fn default() -> Self {
        Self {
            font: None,
            font_is_shx: false,
            height_factor: 1.0,
            abs_height: None,
            width_factor: 1.0,
            oblique_deg: 0.0,
            tracking: 1.0,
            alignment: 0,
            color_aci: None,
            underline: false,
            overline: false,
            strikethrough: false,
            bold: None,
            italic: None,
            baseline_shift_ratio: 0.0,
            circled_chars: 0,
        }
    }
}

/// Stacked fraction style in `MTEXT` (`\S...;`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackStyle {
    /// Horizontal bar (`/`).
    Horizontal,
    /// Diagonal bar (`#`).
    Diagonal,
    /// Tolerance stack without bar (`^`).
    Tolerance,
}

/// A single styled run inside a decoded paragraph line.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedTextSpan {
    pub text: String,
    pub style: InlineStyle,
    /// Optional stacked fraction payload `(numerator, denominator, style)`.
    pub stacked: Option<(String, String, StackStyle)>,
}

/// A decoded CAD text block organized into paragraphs (lines).
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedTextBlock {
    pub paragraphs: Vec<Vec<DecodedTextSpan>>,
}

impl DecodedTextBlock {
    /// Flattens all paragraphs into plain Unicode text separated by `\n`.
    #[must_use]
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for (i, para) in self.paragraphs.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            for span in para {
                if let Some((num, den, kind)) = &span.stacked {
                    out.push_str(num);
                    match kind {
                        StackStyle::Horizontal => out.push('/'),
                        StackStyle::Diagonal => out.push('/'),
                        StackStyle::Tolerance => out.push(' '),
                    }
                    out.push_str(den);
                } else {
                    out.push_str(&span.text);
                }
            }
        }
        out
    }
}

/// Decodes `\U+XXXX` and `\M+nXXXX` Unicode/MBCS escapes (used in both DWG and DXF strings).
#[must_use]
pub fn decode_unicode_and_mif_escapes(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] == b'\\' && i + 2 < len {
            // \U+XXXX or \u+XXXX
            if (bytes[i + 1] == b'U' || bytes[i + 1] == b'u')
                && bytes[i + 2] == b'+'
                && i + 7 <= len
            {
                if let Ok(hex_str) = core::str::from_utf8(&bytes[i + 3..i + 7]) {
                    if let Ok(code) = u32::from_str_radix(hex_str, 16) {
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                            i += 7;
                            continue;
                        }
                    }
                }
            }
            // \M+nXXXX (CIF / MIF multibyte escape)
            if (bytes[i + 1] == b'M' || bytes[i + 1] == b'm')
                && bytes[i + 2] == b'+'
                && i + 8 <= len
            {
                let cp_digit = bytes[i + 3];
                if let Ok(hex_str) = core::str::from_utf8(&bytes[i + 4..i + 8]) {
                    if let Ok(val) = u16::from_str_radix(hex_str, 16) {
                        if let Some(decoded) = decode_mif_code(cp_digit, val) {
                            out.push_str(&decoded);
                            i += 8;
                            continue;
                        }
                    }
                }
            }
        }
        // Advance by one UTF-8 char safely.
        let ch = input[i..].chars().next().unwrap_or('\u{FFFD}');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_mif_code(cp_digit: u8, val: u16) -> Option<String> {
    let encoding = match cp_digit {
        b'1' => SHIFT_JIS,
        b'2' => BIG5,
        b'3' | b'4' => EUC_KR,
        b'5' => GB18030,
        _ => WINDOWS_1252,
    };
    let raw = if val > 0xFF {
        vec![(val >> 8) as u8, (val & 0xFF) as u8]
    } else {
        vec![val as u8]
    };
    let (decoded, _, _) = encoding.decode(&raw);
    Some(decoded.into_owned())
}

/// Decodes a single-line CAD `TEXT` string (`\U+XXXX`, `\M+nXXXX`, and `%%` control codes).
#[must_use]
pub fn decode_single_line_text(raw: &str) -> DecodedTextBlock {
    let pre = decode_unicode_and_mif_escapes(raw);
    let mut style = InlineStyle::default();
    let mut spans = Vec::new();
    let mut cur = String::new();

    let bytes = pre.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if bytes[i] == b'%' && i + 2 < len && bytes[i + 1] == b'%' {
            let next = bytes[i + 2];
            match next {
                b'c' | b'C' => {
                    cur.push('⌀');
                    i += 3;
                    continue;
                }
                b'd' | b'D' => {
                    cur.push('°');
                    i += 3;
                    continue;
                }
                b'p' | b'P' => {
                    cur.push('±');
                    i += 3;
                    continue;
                }
                b'%' => {
                    cur.push('%');
                    i += 3;
                    continue;
                }
                b'u' | b'U' => {
                    if !cur.is_empty() {
                        spans.push(DecodedTextSpan {
                            text: core::mem::take(&mut cur),
                            style: style.clone(),
                            stacked: None,
                        });
                    }
                    style.underline = !style.underline;
                    i += 3;
                    continue;
                }
                b'o' | b'O' => {
                    if !cur.is_empty() {
                        spans.push(DecodedTextSpan {
                            text: core::mem::take(&mut cur),
                            style: style.clone(),
                            stacked: None,
                        });
                    }
                    style.overline = !style.overline;
                    i += 3;
                    continue;
                }
                b'k' | b'K' => {
                    if !cur.is_empty() {
                        spans.push(DecodedTextSpan {
                            text: core::mem::take(&mut cur),
                            style: style.clone(),
                            stacked: None,
                        });
                    }
                    style.strikethrough = !style.strikethrough;
                    i += 3;
                    continue;
                }
                b'0'..=b'9' => {
                    // Up to 3 decimal digits (`%%130..%%133` rebar symbols, or `%%nnn`).
                    let mut end = i + 2;
                    while end < len && end < i + 5 && bytes[end].is_ascii_digit() {
                        end += 1;
                    }
                    if let Ok(num_str) = core::str::from_utf8(&bytes[i + 2..end]) {
                        if let Ok(code) = num_str.parse::<u32>() {
                            if let Some(mapped) = map_percent_numeric_code(code) {
                                cur.push(mapped);
                                i = end;
                                continue;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let ch = pre[i..].chars().next().unwrap_or('\u{FFFD}');
        cur.push(ch);
        i += ch.len_utf8();
    }

    if !cur.is_empty() || spans.is_empty() {
        spans.push(DecodedTextSpan {
            text: cur,
            style,
            stacked: None,
        });
    }

    DecodedTextBlock {
        paragraphs: vec![spans],
    }
}

/// Returns `true` when `style_font` (case-insensitive filename stem) belongs to Chinese/engineering
/// structural CAD font families that interpret `%%130..%%151` as rebar & engineering modifiers.
#[must_use]
pub fn is_engineering_rebar_font(style_font: &str) -> bool {
    let trimmed = style_font.trim();
    if trimmed.is_empty() {
        return true;
    }
    let basename = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let stem = basename
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(basename)
        .trim()
        .to_ascii_lowercase();
    if stem.is_empty() {
        return true;
    }
    stem.starts_with("tssd")
        || stem.starts_with("hztxt")
        || stem.starts_with("gbcbig")
        || stem.starts_with("xcad-simplex")
        || stem.starts_with("khz")
        || stem.starts_with("gbhz")
        || stem.starts_with("chineset")
}

/// Decodes a single-byte `%%127..%%255` code under `codepage_enc`.
/// When `codepage_enc` is UTF-8 (modern R2007+ drawings), a single high byte `0x80..=0xFF`
/// is not valid UTF-8, so map `128..=159` via Windows-1252 and `127` / `160..=255` directly
/// to Unicode scalar values (Latin-1 / Windows-1252 printable range).
fn decode_percent_high_byte(
    code: u32,
    codepage_enc: &'static encoding_rs::Encoding,
    out: &mut String,
) {
    if core::ptr::eq(codepage_enc, encoding_rs::UTF_8) {
        if (128..=159).contains(&code) {
            let byte_buf = [code as u8];
            let (decoded, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(&byte_buf);
            out.push_str(&decoded);
        } else if let Some(ch) = char::from_u32(code) {
            out.push(ch);
        }
    } else {
        let byte_buf = [code as u8];
        let (decoded, _) = codepage_enc.decode_without_bom_handling(&byte_buf);
        out.push_str(&decoded);
    }
}

/// Font-aware single-line CAD `TEXT` decoder supporting engineering rebar/modifier codes
/// (`%%130..%%151`) for Chinese/structural fonts (`tssd*`, `hztxt*`, `gbcbig*`, `xcad-simplex*`,
/// or empty default) and single-byte `codepage_enc` decoding for Western fonts (`romans.shx`,
/// `arial.ttf`, `simplex.shx`).
#[must_use]
pub fn decode_single_line_text_for_font(
    raw: &str,
    style_font: &str,
    codepage_enc: &'static encoding_rs::Encoding,
) -> DecodedTextBlock {
    let eng_font = is_engineering_rebar_font(style_font);
    let pre = decode_unicode_and_mif_escapes(raw);
    let mut style = InlineStyle::default();
    let mut spans = Vec::new();
    let mut cur = String::new();
    let mut pre_script_height_factor: Option<f64> = None;

    let flush = |cur: &mut String, spans: &mut Vec<DecodedTextSpan>, style: &InlineStyle| {
        if !cur.is_empty() {
            spans.push(DecodedTextSpan {
                text: core::mem::take(cur),
                style: style.clone(),
                stacked: None,
            });
        }
    };

    let bytes = pre.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if bytes[i] == b'%' && i + 2 < len && bytes[i + 1] == b'%' {
            let next = bytes[i + 2];
            match next {
                b'c' | b'C' => {
                    cur.push('⌀');
                    i += 3;
                    continue;
                }
                b'd' | b'D' => {
                    cur.push('°');
                    i += 3;
                    continue;
                }
                b'p' | b'P' => {
                    cur.push('±');
                    i += 3;
                    continue;
                }
                b'%' => {
                    cur.push('%');
                    i += 3;
                    continue;
                }
                b'u' | b'U' => {
                    flush(&mut cur, &mut spans, &style);
                    style.underline = !style.underline;
                    i += 3;
                    continue;
                }
                b'o' | b'O' => {
                    flush(&mut cur, &mut spans, &style);
                    style.overline = !style.overline;
                    i += 3;
                    continue;
                }
                b'k' | b'K' => {
                    flush(&mut cur, &mut spans, &style);
                    style.strikethrough = !style.strikethrough;
                    i += 3;
                    continue;
                }
                b'0'..=b'9' => {
                    let mut end = i + 2;
                    while end < len && end < i + 5 && bytes[end].is_ascii_digit() {
                        end += 1;
                    }
                    if let Ok(num_str) = core::str::from_utf8(&bytes[i + 2..end]) {
                        if let Ok(code) = num_str.parse::<u32>() {
                            if eng_font {
                                match code {
                                    130..=139 => {
                                        if let Some(ch) =
                                            char::from_u32(REBAR_PUA_BASE + (code - 130))
                                        {
                                            cur.push(ch);
                                            i = end;
                                            continue;
                                        }
                                    }
                                    140 => {
                                        // Superscript ON
                                        flush(&mut cur, &mut spans, &style);
                                        if pre_script_height_factor.is_none() {
                                            pre_script_height_factor = Some(style.height_factor);
                                            style.height_factor =
                                                (style.height_factor * 0.65).clamp(0.05, 50.0);
                                        }
                                        style.baseline_shift_ratio = 0.45;
                                        i = end;
                                        continue;
                                    }
                                    141 => {
                                        // Superscript OFF
                                        flush(&mut cur, &mut spans, &style);
                                        if let Some(prev) = pre_script_height_factor.take() {
                                            style.height_factor = prev;
                                        }
                                        style.baseline_shift_ratio = 0.0;
                                        i = end;
                                        continue;
                                    }
                                    142 => {
                                        // Subscript ON
                                        flush(&mut cur, &mut spans, &style);
                                        if pre_script_height_factor.is_none() {
                                            pre_script_height_factor = Some(style.height_factor);
                                            style.height_factor =
                                                (style.height_factor * 0.65).clamp(0.05, 50.0);
                                        }
                                        style.baseline_shift_ratio = -0.25;
                                        i = end;
                                        continue;
                                    }
                                    143 => {
                                        // Subscript OFF
                                        flush(&mut cur, &mut spans, &style);
                                        if let Some(prev) = pre_script_height_factor.take() {
                                            style.height_factor = prev;
                                        }
                                        style.baseline_shift_ratio = 0.0;
                                        i = end;
                                        continue;
                                    }
                                    144 => {
                                        // Scale x1.25
                                        flush(&mut cur, &mut spans, &style);
                                        style.height_factor =
                                            (style.height_factor * 1.25).clamp(0.05, 50.0);
                                        i = end;
                                        continue;
                                    }
                                    145 => {
                                        // Scale x0.8
                                        flush(&mut cur, &mut spans, &style);
                                        style.height_factor =
                                            (style.height_factor * 0.8).clamp(0.05, 50.0);
                                        i = end;
                                        continue;
                                    }
                                    146 => {
                                        flush(&mut cur, &mut spans, &style);
                                        style.circled_chars = 1;
                                        i = end;
                                        continue;
                                    }
                                    147 | 149 | 151 => {
                                        flush(&mut cur, &mut spans, &style);
                                        style.circled_chars = 0;
                                        i = end;
                                        continue;
                                    }
                                    148 => {
                                        flush(&mut cur, &mut spans, &style);
                                        style.circled_chars = 2;
                                        i = end;
                                        continue;
                                    }
                                    150 => {
                                        flush(&mut cur, &mut spans, &style);
                                        style.circled_chars = 3;
                                        i = end;
                                        continue;
                                    }
                                    32..=126 => {
                                        if let Some(ch) = char::from_u32(code) {
                                            cur.push(ch);
                                            i = end;
                                            continue;
                                        }
                                    }
                                    127..=255 => {
                                        decode_percent_high_byte(code, codepage_enc, &mut cur);
                                        i = end;
                                        continue;
                                    }
                                    _ => {}
                                }
                            } else {
                                // Pure Western font: map %%32..126 to ASCII, %%127..255 via codepage_enc.
                                match code {
                                    32..=126 => {
                                        if let Some(ch) = char::from_u32(code) {
                                            cur.push(ch);
                                            i = end;
                                            continue;
                                        }
                                    }
                                    127..=255 => {
                                        decode_percent_high_byte(code, codepage_enc, &mut cur);
                                        i = end;
                                        continue;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let ch = pre[i..].chars().next().unwrap_or('\u{FFFD}');
        cur.push(ch);
        i += ch.len_utf8();
    }

    if !cur.is_empty() || spans.is_empty() {
        spans.push(DecodedTextSpan {
            text: cur,
            style,
            stacked: None,
        });
    }

    DecodedTextBlock {
        paragraphs: vec![spans],
    }
}

/// Maps numeric `%%nnn` codes, including GB structural steel rebar codes `%%130..%%133`.
#[must_use]
pub fn map_percent_numeric_code(code: u32) -> Option<char> {
    match code {
        130 => Some(REBAR_GRADE1_CHAR),
        131 => Some(REBAR_GRADE2_CHAR),
        132 => Some(REBAR_GRADE3_CHAR),
        133 => Some(REBAR_GRADE4_CHAR),
        32..=126 => char::from_u32(code),
        127..=255 => char::from_u32(code),
        _ => None,
    }
}

/// Decodes an `MTEXT` formatted string with `{...}` scope stack, `\P`, `\~`, `\S`,
/// `\f`, `\H`, `\W`, `\Q`, `\T`, `\A`, `\C`, `\L`, `\O`, `\U+`, `\M+`, and `%%` codes.
#[must_use]
pub fn decode_mtext(raw: &str) -> DecodedTextBlock {
    let pre = decode_unicode_and_mif_escapes(raw);
    let mut paragraphs: Vec<Vec<DecodedTextSpan>> = Vec::new();
    let mut cur_para: Vec<DecodedTextSpan> = Vec::new();
    let mut cur_text = String::new();
    let mut style = InlineStyle::default();
    let mut stack: Vec<InlineStyle> = Vec::new();

    let flush =
        |cur_text: &mut String, cur_para: &mut Vec<DecodedTextSpan>, style: &InlineStyle| {
            if !cur_text.is_empty() {
                cur_para.push(DecodedTextSpan {
                    text: core::mem::take(cur_text),
                    style: style.clone(),
                    stacked: None,
                });
            }
        };

    let bytes = pre.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        match b {
            b'{' => {
                flush(&mut cur_text, &mut cur_para, &style);
                if stack.len() < MAX_SCOPE_DEPTH {
                    stack.push(style.clone());
                }
                i += 1;
            }
            b'}' => {
                flush(&mut cur_text, &mut cur_para, &style);
                if let Some(prev) = stack.pop() {
                    style = prev;
                }
                i += 1;
            }
            b'\r' => {
                i += 1;
            }
            b'\n' => {
                flush(&mut cur_text, &mut cur_para, &style);
                paragraphs.push(core::mem::take(&mut cur_para));
                i += 1;
            }
            b'%' if i + 2 < len && bytes[i + 1] == b'%' => {
                // Handle %%c/%%d/%%p/%%%/%%130..%%133 inside MTEXT too.
                let next = bytes[i + 2];
                match next {
                    b'c' | b'C' => {
                        cur_text.push('⌀');
                        i += 3;
                    }
                    b'd' | b'D' => {
                        cur_text.push('°');
                        i += 3;
                    }
                    b'p' | b'P' => {
                        cur_text.push('±');
                        i += 3;
                    }
                    b'%' => {
                        cur_text.push('%');
                        i += 3;
                    }
                    b'0'..=b'9' => {
                        let mut end = i + 2;
                        while end < len && end < i + 5 && bytes[end].is_ascii_digit() {
                            end += 1;
                        }
                        if let Some(ch) = core::str::from_utf8(&bytes[i + 2..end])
                            .ok()
                            .and_then(|s| s.parse::<u32>().ok())
                            .and_then(map_percent_numeric_code)
                        {
                            cur_text.push(ch);
                            i = end;
                        } else {
                            cur_text.push('%');
                            i += 1;
                        }
                    }
                    _ => {
                        cur_text.push('%');
                        i += 1;
                    }
                }
            }
            b'\\' if i + 1 < len => {
                let code = bytes[i + 1];
                match code {
                    b'\\' | b'{' | b'}' => {
                        cur_text.push(code as char);
                        i += 2;
                    }
                    b'~' => {
                        cur_text.push(' ');
                        i += 2;
                    }
                    b'P' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        paragraphs.push(core::mem::take(&mut cur_para));
                        i += 2;
                    }
                    b'L' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        style.underline = true;
                        i += 2;
                    }
                    b'l' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        style.underline = false;
                        i += 2;
                    }
                    b'O' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        style.overline = true;
                        i += 2;
                    }
                    b'o' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        style.overline = false;
                        i += 2;
                    }
                    b'K' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        style.strikethrough = true;
                        i += 2;
                    }
                    b'k' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        style.strikethrough = false;
                        i += 2;
                    }
                    b'S' | b's' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        if let Some((arg, next_idx)) = read_until_semicolon(&pre, i + 2) {
                            let (num, den, kind) = parse_stacked_arg(arg);
                            cur_para.push(DecodedTextSpan {
                                text: format!("{num}/{den}"),
                                style: style.clone(),
                                stacked: Some((num, den, kind)),
                            });
                            i = next_idx;
                        } else {
                            i += 2;
                        }
                    }
                    b'f' | b'F' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        if let Some((arg, next_idx)) = read_until_semicolon(&pre, i + 2) {
                            let mut parts = arg.split('|');
                            let family = parts.next().unwrap_or("").trim();
                            if !family.is_empty() {
                                style.font = Some(family.to_string());
                                style.font_is_shx = code == b'F';
                            }
                            for part in parts {
                                let p = part.trim();
                                if let Some(rest) =
                                    p.strip_prefix('b').or_else(|| p.strip_prefix('B'))
                                {
                                    if let Ok(v) = rest.parse::<u8>() {
                                        style.bold = Some(v != 0);
                                    }
                                } else if let Some(rest) =
                                    p.strip_prefix('i').or_else(|| p.strip_prefix('I'))
                                {
                                    if let Ok(v) = rest.parse::<u8>() {
                                        style.italic = Some(v != 0);
                                    }
                                }
                            }
                            i = next_idx;
                        } else {
                            i += 2;
                        }
                    }
                    b'H' | b'h' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        if let Some((arg, next_idx)) = read_until_semicolon(&pre, i + 2) {
                            let trimmed = arg.trim();
                            if let Some(rel) = trimmed
                                .strip_suffix('x')
                                .or_else(|| trimmed.strip_suffix('X'))
                            {
                                if let Ok(v) = rel.parse::<f64>() {
                                    if v.is_finite() && v > 0.0 {
                                        style.height_factor =
                                            (style.height_factor * v).clamp(0.05, 50.0);
                                    }
                                }
                            } else if let Ok(v) = trimmed.parse::<f64>() {
                                if v.is_finite() && v > 0.0 {
                                    style.abs_height = Some(v);
                                }
                            }
                            i = next_idx;
                        } else {
                            i += 2;
                        }
                    }
                    b'W' | b'w' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        if let Some((arg, next_idx)) = read_until_semicolon(&pre, i + 2) {
                            let trimmed = arg.trim().trim_end_matches(['x', 'X']);
                            if let Ok(v) = trimmed.parse::<f64>() {
                                if v.is_finite() && v > 0.0 {
                                    style.width_factor = v.clamp(0.05, 20.0);
                                }
                            }
                            i = next_idx;
                        } else {
                            i += 2;
                        }
                    }
                    b'Q' | b'q' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        if let Some((arg, next_idx)) = read_until_semicolon(&pre, i + 2) {
                            if let Ok(v) = arg.trim().parse::<f64>() {
                                if v.is_finite() {
                                    style.oblique_deg = v.clamp(-85.0, 85.0);
                                }
                            }
                            i = next_idx;
                        } else {
                            i += 2;
                        }
                    }
                    b'T' | b't' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        if let Some((arg, next_idx)) = read_until_semicolon(&pre, i + 2) {
                            if let Ok(v) = arg.trim().parse::<f64>() {
                                if v.is_finite() && v > 0.0 {
                                    style.tracking = v.clamp(0.25, 10.0);
                                }
                            }
                            i = next_idx;
                        } else {
                            i += 2;
                        }
                    }
                    b'A' | b'a' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        if let Some((arg, next_idx)) = read_until_semicolon(&pre, i + 2) {
                            if let Ok(v) = arg.trim().parse::<u8>() {
                                style.alignment = v.min(2);
                            }
                            i = next_idx;
                        } else {
                            i += 2;
                        }
                    }
                    b'C' | b'c' => {
                        flush(&mut cur_text, &mut cur_para, &style);
                        if let Some((arg, next_idx)) = read_until_semicolon(&pre, i + 2) {
                            if let Ok(v) = arg.trim().parse::<u16>() {
                                style.color_aci = if v == 0 || v >= 256 {
                                    None
                                } else {
                                    Some(v as u8)
                                };
                            }
                            i = next_idx;
                        } else {
                            i += 2;
                        }
                    }
                    b'p' => {
                        // Paragraph properties (`\pxq...;`) - skip cleanly until semicolon.
                        if let Some((_, next_idx)) = read_until_semicolon(&pre, i + 2) {
                            i = next_idx;
                        } else {
                            i += 2;
                        }
                    }
                    _ => {
                        // Unknown escape: preserve literal character after backslash or advance safely.
                        let ch = pre[i + 1..].chars().next().unwrap_or('\u{FFFD}');
                        cur_text.push(ch);
                        i += 1 + ch.len_utf8();
                    }
                }
            }
            _ => {
                let ch = pre[i..].chars().next().unwrap_or('\u{FFFD}');
                cur_text.push(ch);
                i += ch.len_utf8();
            }
        }
    }

    flush(&mut cur_text, &mut cur_para, &style);
    if !cur_para.is_empty() || paragraphs.is_empty() {
        paragraphs.push(cur_para);
    }

    DecodedTextBlock { paragraphs }
}

fn read_until_semicolon(s: &str, start: usize) -> Option<(&str, usize)> {
    let rest = s.get(start..)?;
    let rel_end = rest.find(';')?;
    Some((&rest[..rel_end], start + rel_end + 1))
}

fn parse_stacked_arg(arg: &str) -> (String, String, StackStyle) {
    if let Some((a, b)) = arg.split_once('/') {
        (a.to_string(), b.to_string(), StackStyle::Horizontal)
    } else if let Some((a, b)) = arg.split_once('#') {
        (a.to_string(), b.to_string(), StackStyle::Diagonal)
    } else if let Some((a, b)) = arg.split_once('^') {
        (a.to_string(), b.to_string(), StackStyle::Tolerance)
    } else {
        (arg.to_string(), String::new(), StackStyle::Horizontal)
    }
}

/// Returns `true` when a `STYLE` (by primary `font_file` or `ttf_family`) resolves to a
/// TrueType / OpenType font rather than an SHX vector font.
#[must_use]
pub fn is_truetype_font_style(font_file: &str, ttf_family: &str) -> bool {
    if !ttf_family.trim().is_empty() {
        return true;
    }
    let lower = font_file.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if lower.ends_with(".ttf") || lower.ends_with(".ttc") || lower.ends_with(".otf") {
        return true;
    }
    if lower.ends_with(".shx") {
        return false;
    }
    let trimmed = font_file.trim();
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let stem = base
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(base)
        .trim()
        .to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "simhei"
            | "simsun"
            | "nsimsun"
            | "msyh"
            | "msyhbd"
            | "kaiti"
            | "simkai"
            | "kaiti_gb2312"
            | "fangsong"
            | "simfang"
            | "fangsong_gb2312"
            | "stsong"
            | "stheiti"
            | "stkaiti"
            | "stfangso"
            | "stfangsong"
            | "deng"
            | "dengb"
            | "dengl"
            | "dengxian"
            | "arial"
            | "arialbd"
            | "ariali"
            | "arialbi"
            | "times"
            | "timesbd"
            | "timesi"
            | "timesbi"
            | "times new roman"
            | "tahoma"
            | "tahomabd"
            | "verdana"
            | "verdanab"
            | "verdanai"
            | "verdanaz"
            | "courier new"
            | "cour"
            | "courbd"
            | "couri"
            | "courbi"
            | "courier"
            | "noto sans sc"
            | "notosanssc-xcad"
            | "source han sans sc"
            | "microsoft yahei"
            | "黑体"
            | "宋体"
            | "新宋体"
            | "微软雅黑"
            | "楷体"
            | "楷体_gb2312"
            | "仿宋"
            | "仿宋_gb2312"
            | "等线"
    )
}

/// Returns true if a Unicode scalar value is a CJK ideograph or fullwidth character
/// eligible for per-character line wrapping and fullwidth CJK routing in `TEXT`/`MTEXT`.
#[must_use]
pub fn is_cjk_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x2103 // '℃' (fullwidth Celsius sign)
            | 0x25CB // '○' (fullwidth white circle used in Chinese dates)
            | 0x2E80..=0x2EFF
            | 0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x31C0..=0x31EF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2A6DF
    )
}

/// Returns true if `ch` is line-start-forbidden CJK or ASCII closing punctuation (kinsoku).
fn is_kinsoku_no_start(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '！'
            | '？'
            | '）'
            | '》'
            | '】'
            | '」'
            | '』'
            | '”'
            | '’'
            | '·'
            | '…'
            | '—'
            | ','
            | '.'
            | ';'
            | ':'
            | '!'
            | '?'
            | ')'
            | ']'
            | '}'
    )
}

/// Wraps a decoded `MTEXT` block to a fixed reference width (`group 41`), using
/// word-boundary breaks for Latin words and per-character wrapping for CJK text.
#[must_use]
pub fn wrap_mtext_block(
    block: &DecodedTextBlock,
    base_height: f64,
    rect_width: f64,
) -> DecodedTextBlock {
    wrap_mtext_block_with_measure(
        block,
        base_height,
        1.0,
        rect_width,
        |c, _style, eff_h, eff_wf| {
            let unit = if is_cjk_char(c) { 1.0 } else { 0.62 };
            eff_h * unit * eff_wf
        },
    )
}

/// Style-metric-aware `MTEXT` line wrapper: preserves atomic Latin/numeric/standard-code words
/// (e.g. `GB50242-2002`, `CJ/T164-2014`), applies CJK per-character wrapping with basic line-start
/// punctuation avoidance (kinsoku), preserves `\P\P` empty paragraph rows, and measures every
/// character with caller-provided `measure_char(ch, style, eff_h, eff_wf)`.
#[must_use]
pub fn wrap_mtext_block_with_measure<F>(
    block: &DecodedTextBlock,
    base_height: f64,
    base_width_factor: f64,
    rect_width: f64,
    mut measure_char: F,
) -> DecodedTextBlock
where
    F: FnMut(char, &InlineStyle, f64, f64) -> f64,
{
    if !rect_width.is_finite()
        || rect_width <= 0.0
        || !base_height.is_finite()
        || base_height <= 0.0
    {
        return block.clone();
    }
    let wf0 = if base_width_factor.is_finite() && base_width_factor > 0.05 {
        base_width_factor.clamp(0.05, 20.0)
    } else {
        1.0
    };

    let mut out_paragraphs: Vec<Vec<DecodedTextSpan>> = Vec::new();
    for para in &block.paragraphs {
        // Preserve explicit blank paragraphs (`\P\P`).
        if para.is_empty() {
            out_paragraphs.push(Vec::new());
            continue;
        }
        let mut cur_line: Vec<DecodedTextSpan> = Vec::new();
        let mut cur_width = 0.0f64;

        for span in para {
            let eff_h = span
                .style
                .abs_height
                .unwrap_or(base_height)
                .clamp(1.0e-4, 1.0e6)
                * span.style.height_factor.clamp(0.05, 50.0);
            let eff_wf = (wf0 * span.style.width_factor.max(0.05) * span.style.tracking.max(0.25))
                .clamp(0.05, 20.0);

            if span.stacked.is_some() {
                let sw = eff_h * 0.8 * eff_wf;
                if cur_width > 0.0 && cur_width + sw > rect_width {
                    out_paragraphs.push(core::mem::take(&mut cur_line));
                    cur_width = 0.0;
                }
                cur_line.push(span.clone());
                cur_width += sw;
                continue;
            }

            let tokens = tokenize_for_wrap(&span.text);
            let mut acc = String::new();
            for tok in tokens {
                let tok_w: f64 = tok
                    .chars()
                    .filter(|c| !c.is_control())
                    .map(|c| measure_char(c, &span.style, eff_h, eff_wf))
                    .sum();

                if cur_width > 0.0 && cur_width + tok_w > rect_width {
                    if !acc.is_empty() {
                        cur_line.push(DecodedTextSpan {
                            text: core::mem::take(&mut acc),
                            style: span.style.clone(),
                            stacked: None,
                        });
                    }
                    out_paragraphs.push(core::mem::take(&mut cur_line));
                    cur_width = 0.0;
                    // Drop leading whitespace after a soft wrap.
                    let trimmed = tok.trim_start();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let tw: f64 = trimmed
                        .chars()
                        .filter(|c| !c.is_control())
                        .map(|c| measure_char(c, &span.style, eff_h, eff_wf))
                        .sum();
                    acc.push_str(trimmed);
                    cur_width += tw;
                } else {
                    acc.push_str(&tok);
                    cur_width += tok_w;
                }
            }
            if !acc.is_empty() {
                cur_line.push(DecodedTextSpan {
                    text: acc,
                    style: span.style.clone(),
                    stacked: None,
                });
            }
        }
        out_paragraphs.push(cur_line);
    }

    if out_paragraphs.is_empty() {
        out_paragraphs.push(Vec::new());
    }
    DecodedTextBlock {
        paragraphs: out_paragraphs,
    }
}

fn tokenize_for_wrap(text: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if is_kinsoku_no_start(ch) {
            if !cur.is_empty() {
                cur.push(ch);
            } else if let Some(prev) = tokens.last_mut() {
                if !prev.chars().all(char::is_whitespace) {
                    prev.push(ch);
                } else {
                    tokens.push(ch.to_string());
                }
            } else {
                tokens.push(ch.to_string());
            }
        } else if is_cjk_char(ch) || ch.is_whitespace() {
            if !cur.is_empty() {
                tokens.push(core::mem::take(&mut cur));
            }
            tokens.push(ch.to_string());
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_single_line_control_and_rebar_codes() {
        let block = decode_single_line_text("%%c25 %%p0.5 45%%d 100%%% %%130%%131%%132%%133");
        let plain = block.plain_text();
        assert_eq!(
            plain,
            format!(
                "⌀25 ±0.5 45° 100% {}{}{}{}",
                REBAR_GRADE1_CHAR, REBAR_GRADE2_CHAR, REBAR_GRADE3_CHAR, REBAR_GRADE4_CHAR
            )
        );
    }

    #[test]
    fn decodes_unicode_and_mif_gb18030_escapes() {
        // \U+4E2D = '中', \M+5CEC4 = GB18030 0xCE 0xC4 = '文'
        let decoded = decode_unicode_and_mif_escapes(r"\U+4E2D\M+5CEC4");
        assert_eq!(decoded, "中文");
    }

    #[test]
    fn decodes_mtext_scope_stack_and_formatting_codes() {
        let mtext = r"{\fSimSun|b0;{\H2x;\Q15;\C1;\L建筑\l}\~平面}\P{\S+0.5^-0.2;}";
        let block = decode_mtext(mtext);
        assert_eq!(block.paragraphs.len(), 2);
        assert_eq!(block.paragraphs[0][0].text, "建筑");
        assert!(block.paragraphs[0][0].style.underline);
        assert_eq!(block.paragraphs[0][0].style.color_aci, Some(1));
        assert!((block.paragraphs[0][0].style.oblique_deg - 15.0).abs() < 1e-9);
        assert!((block.paragraphs[0][0].style.height_factor - 2.0).abs() < 1e-9);
        // After closing inner brace, color & oblique reset to outer scope.
        assert_eq!(block.paragraphs[0][1].text, " 平面");
        assert_eq!(block.paragraphs[0][1].style.color_aci, None);
        assert!((block.paragraphs[0][1].style.oblique_deg - 0.0).abs() < 1e-9);
        assert_eq!(
            block.paragraphs[1][0].stacked,
            Some((
                "+0.5".to_string(),
                "-0.2".to_string(),
                StackStyle::Tolerance
            ))
        );
    }

    #[test]
    fn wraps_cjk_per_character_for_fixed_width() {
        let block = decode_mtext("钢筋混凝土结构平面图");
        let wrapped = wrap_mtext_block(&block, 10.0, 35.0);
        assert!(wrapped.paragraphs.len() >= 3);
    }

    #[test]
    fn decodes_font_aware_engineering_rebar_and_western_codepage_codes() {
        // Engineering font (tssdeng.shx): %%130..%%139 -> U+E130..U+E139,
        // %%140/141 sup, %%142/143 sub, %%144/145 scale 1.25/0.8, %%146..151 circled axis.
        let eng = decode_single_line_text_for_font(
            "%%130%%134%%139 A%%1402%%141 B%%1423%%143 %%144BIG%%145 %%1461%%147 %%14812%%149 %%150101%%151",
            "tssdeng.shx",
            encoding_rs::GB18030,
        );
        let plain = eng.plain_text();
        assert!(plain.contains('\u{E130}'));
        assert!(plain.contains('\u{E134}'));
        assert!(plain.contains('\u{E139}'));
        let spans = &eng.paragraphs[0];
        assert!(spans
            .iter()
            .any(|s| s.text == "2" && s.style.baseline_shift_ratio > 0.2));
        assert!(spans
            .iter()
            .any(|s| s.text == "3" && s.style.baseline_shift_ratio < -0.1));
        assert!(spans
            .iter()
            .any(|s| s.text == "BIG" && (s.style.height_factor - 1.25).abs() < 1e-6));
        assert!(spans
            .iter()
            .any(|s| s.text == "1" && s.style.circled_chars == 1));
        assert!(spans
            .iter()
            .any(|s| s.text == "12" && s.style.circled_chars == 2));
        assert!(spans
            .iter()
            .any(|s| s.text == "101" && s.style.circled_chars == 3));

        // Pure Western font (romans.shx / arial.ttf / simplex.shx): %%134 -> Windows-1252 0x86 ('†').
        let west = decode_single_line_text_for_font(
            "%%134 %%130",
            "romans.shx",
            encoding_rs::WINDOWS_1252,
        );
        assert_eq!(west.plain_text(), "† ‚");

        // UTF-8 codepage (`R2007+` / `CP_0`): %%128..159 via WINDOWS_1252, %%160..255 via Unicode scalar (never U+FFFD!).
        let utf8_west =
            decode_single_line_text_for_font("%%176 %%134 %%216", "romans.shx", encoding_rs::UTF_8);
        assert_eq!(utf8_west.plain_text(), "° † Ø");
        assert!(!utf8_west.plain_text().contains('\u{FFFD}'));

        // Binary DWG numeric codepage `CP_<num>` strings must resolve via shared numeric table.
        assert_eq!(
            crate::encoding_from_dwgcodepage("CP_29"),
            encoding_rs::WINDOWS_1251
        );
        assert_eq!(
            crate::encoding_from_dwgcodepage("CP_31"),
            encoding_rs::GB18030
        );
        assert_eq!(crate::encoding_from_dwgcodepage("CP_0"), encoding_rs::UTF_8);
    }

    #[test]
    fn r17_r18_fullwidth_circle_celsius_inline_bold_italic_and_metric_aware_wrapping() {
        assert!(is_cjk_char('○'), "U+25CB must route as fullwidth CJK");
        assert!(is_cjk_char('℃'), "U+2103 must route as fullwidth CJK");

        let styled = decode_mtext(r"{\fSimHei|b1|i1;二○二六年一月}\P\P符合GB50242-2002，要求。");
        assert_eq!(styled.paragraphs.len(), 3, "\\P\\P must preserve blank row");
        assert!(
            styled.paragraphs[1].is_empty(),
            "middle blank row must be empty"
        );
        assert_eq!(
            styled.paragraphs[0][0].style.font.as_deref(),
            Some("SimHei")
        );
        assert_eq!(styled.paragraphs[0][0].style.bold, Some(true));
        assert_eq!(styled.paragraphs[0][0].style.italic, Some(true));

        let wrapped = wrap_mtext_block_with_measure(&styled, 10.0, 1.0, 95.0, |ch, _st, eh, wf| {
            eh * wf * if is_cjk_char(ch) { 1.0 } else { 0.55 }
        });
        assert!(wrapped.paragraphs.len() >= 4);
        assert!(
            wrapped.paragraphs[1].is_empty(),
            "blank row preserved after wrap"
        );
        let joined: Vec<String> = wrapped
            .paragraphs
            .iter()
            .map(|p| p.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect();
        // Atomic standard code must not split mid-token, and leading comma must not start a line.
        assert!(joined.iter().any(|l| l.contains("GB50242-2002")));
        assert!(
            joined
                .iter()
                .all(|l| !l.starts_with('，') && !l.starts_with('。')),
            "kinsoku must prevent leading CJK punctuation: {joined:?}"
        );
    }

    #[test]
    fn decodes_uppercase_shx_font_and_lowercase_truetype_font_with_scope_restore() {
        let mtext = r"\A1;{\Fgbenor,hztxt|c134;\C7;暖通设计说明{\fSimSun|b1|i0|c134|p2;宋体加粗}恢复SHX}{\Fsimplex;A}默认";
        let block = decode_mtext(mtext);
        assert_eq!(block.paragraphs.len(), 1);
        let spans = &block.paragraphs[0];
        assert_eq!(spans.len(), 5);

        // Outer uppercase \F with comma SHX pair and |c134 ignored
        assert_eq!(spans[0].text, "暖通设计说明");
        assert_eq!(spans[0].style.font.as_deref(), Some("gbenor,hztxt"));
        assert!(spans[0].style.font_is_shx);
        assert_eq!(spans[0].style.color_aci, Some(7));
        assert_eq!(spans[0].style.bold, None);
        assert_eq!(spans[0].style.italic, None);

        // Nested lowercase \f TrueType override preserves |b1|i0 and ignores |c134|p2
        assert_eq!(spans[1].text, "宋体加粗");
        assert_eq!(spans[1].style.font.as_deref(), Some("SimSun"));
        assert!(!spans[1].style.font_is_shx);
        assert_eq!(spans[1].style.bold, Some(true));
        assert_eq!(spans[1].style.italic, Some(false));

        // Exiting inner scope restores font, font_is_shx = true, bold/italic = None
        assert_eq!(spans[2].text, "恢复SHX");
        assert_eq!(spans[2].style.font.as_deref(), Some("gbenor,hztxt"));
        assert!(spans[2].style.font_is_shx);
        assert_eq!(spans[2].style.bold, None);
        assert_eq!(spans[2].style.italic, None);

        // Sibling single SHX \Fsimplex;
        assert_eq!(spans[3].text, "A");
        assert_eq!(spans[3].style.font.as_deref(), Some("simplex"));
        assert!(spans[3].style.font_is_shx);

        // Outside all braces restores default (font = None, font_is_shx = false)
        assert_eq!(spans[4].text, "默认");
        assert_eq!(spans[4].style.font, None);
        assert!(!spans[4].style.font_is_shx);
    }

    #[test]
    fn flag_only_font_escapes_preserve_active_font_is_shx() {
        let block = decode_mtext(r"{\Fcustomshx;A{\f|b1;B}}{\fCalibri;C{\F|i1;D}}");
        assert_eq!(block.paragraphs.len(), 1);
        let spans = &block.paragraphs[0];
        assert_eq!(spans.len(), 4);

        assert_eq!(spans[0].text, "A");
        assert_eq!(spans[0].style.font.as_deref(), Some("customshx"));
        assert!(spans[0].style.font_is_shx);
        assert_eq!(spans[0].style.bold, None);

        // Flag-only \f|b1; must keep active SHX font_is_shx = true while enabling bold.
        assert_eq!(spans[1].text, "B");
        assert_eq!(spans[1].style.font.as_deref(), Some("customshx"));
        assert!(spans[1].style.font_is_shx);
        assert_eq!(spans[1].style.bold, Some(true));

        assert_eq!(spans[2].text, "C");
        assert_eq!(spans[2].style.font.as_deref(), Some("Calibri"));
        assert!(!spans[2].style.font_is_shx);
        assert_eq!(spans[2].style.italic, None);

        // Flag-only \F|i1; must keep active TrueType font_is_shx = false while enabling italic.
        assert_eq!(spans[3].text, "D");
        assert_eq!(spans[3].style.font.as_deref(), Some("Calibri"));
        assert!(!spans[3].style.font_is_shx);
        assert_eq!(spans[3].style.italic, Some(true));
    }
}
