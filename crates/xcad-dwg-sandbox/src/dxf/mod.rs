//! Pure-Rust zero-copy streaming DXF state machine over `&[u8]`.
//!
//! Supports ASCII DXF (UTF-8, UTF-16LE/BE, GB18030/CP936, Windows-125x) and Binary DXF
//! (both R13+ 2-byte codes and pre-R13 1-byte codes with `0xFF` escape + XDATA `1004`),
//! `MTEXT` concatenated group `3`+`1`, per-viewport `frozen_layers` and
//! `view_center_dcs`/`view_height_dcs`/angle-to-radians normalization, multi-sheet
//! paper layout ownership (`330`/`410`), and resilient skipping of malformed values (`B-14`).

use crate::dwg::locate_r2007_string_stream;
use crate::ir::{
    chain_hatch_loop_multi_cycles, finalize_user_defined_hatch_deflines, CadBlock, CadColor,
    CadComplexLinetypeElement, CadCustomEntity, CadDocument, CadEntity, CadEntityCommon,
    CadEntityKind, CadHatchDefLine, CadHatchLoop, CadLayer, CadLayout, CadLayoutMeta, CadLinetype,
    CadLinetypeElement, CadLineweight, CadPolylineVertex, CadRasterImage, CadSpatialFilter,
    CadTextStyle, CadTextStyleMeta, CadViewport, SandboxError,
};
use crate::sniff::{sniff_container, ContainerFormat, TextEncoding, BINARY_DXF_MAGIC};
use encoding_rs::{
    Encoding, BIG5, EUC_KR, GB18030, SHIFT_JIS, UTF_16BE, UTF_16LE, UTF_8, WINDOWS_1250,
    WINDOWS_1251, WINDOWS_1252, WINDOWS_1253, WINDOWS_1254, WINDOWS_1255, WINDOWS_1256,
    WINDOWS_1257, WINDOWS_1258, WINDOWS_874,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::f64::consts::TAU;

const MAX_DXF_PAIRS: usize = 5_000_000;

/// A single decoded DXF group `(code, value)`.
#[derive(Debug)]
enum DxfToken<'a> {
    Text(i32, Cow<'a, [u8]>),
    Float(i32, f64),
    Int(i32, i64),
}

impl<'a> DxfToken<'a> {
    fn code(&self) -> i32 {
        match *self {
            Self::Text(c, _) | Self::Float(c, _) | Self::Int(c, _) => c,
        }
    }

    fn as_str(&self, enc: &'static Encoding) -> String {
        match self {
            Self::Text(_, bytes) => decode_bytes(bytes, enc),
            Self::Float(_, v) => format!("{v}"),
            Self::Int(_, v) => format!("{v}"),
        }
    }

    fn as_ascii_upper(&self) -> String {
        match self {
            Self::Text(_, bytes) => String::from_utf8_lossy(bytes).trim().to_ascii_uppercase(),
            Self::Float(_, v) => format!("{v}"),
            Self::Int(_, v) => format!("{v}"),
        }
    }

    fn as_f64(&self) -> Option<f64> {
        let v = match self {
            Self::Float(_, f) => *f,
            Self::Int(_, i) => *i as f64,
            Self::Text(_, bytes) => core::str::from_utf8(bytes)
                .ok()?
                .trim()
                .parse::<f64>()
                .ok()?,
        };
        if v.is_finite() {
            Some(v)
        } else {
            None
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(_, i) => Some(*i),
            Self::Float(_, f) if f.is_finite() => Some(*f as i64),
            Self::Text(_, bytes) => {
                let s = core::str::from_utf8(bytes).ok()?.trim();
                s.parse::<i64>().ok().or_else(|| {
                    s.parse::<f64>()
                        .ok()
                        .filter(|f| f.is_finite())
                        .map(|f| f as i64)
                })
            }
            _ => None,
        }
    }

    fn as_hex_u64(&self) -> Option<u64> {
        match self {
            Self::Int(_, i) => u64::try_from(*i).ok(),
            Self::Text(_, bytes) => {
                let s = core::str::from_utf8(bytes).ok()?.trim();
                u64::from_str_radix(s, 16).ok()
            }
            Self::Float(_, _) => None,
        }
    }

    fn decode_binary_chunk(&self, is_binary_dxf: bool) -> Vec<u8> {
        let Self::Text(_, bytes) = self else {
            return Vec::new();
        };
        if is_binary_dxf {
            return bytes.to_vec();
        }
        let mut out = Vec::with_capacity(bytes.len() / 2);
        let mut hi: Option<u8> = None;
        for &b in bytes.as_ref() {
            let nibble = match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            };
            if let Some(n) = nibble {
                if let Some(h) = hi.take() {
                    out.push((h << 4) | n);
                } else {
                    hi = Some(n);
                }
            }
        }
        out
    }
}

fn decode_bytes(bytes: &[u8], enc: &'static Encoding) -> String {
    if enc == UTF_8 {
        if let Ok(s) = core::str::from_utf8(bytes) {
            return s.to_string();
        }
        // Fallback to GB18030 if an unlabeled file actually carries GBK/CP936 bytes.
        let (cow, _, _) = GB18030.decode(bytes);
        return cow.into_owned();
    }
    let (cow, _, _) = enc.decode(bytes);
    cow.into_owned()
}

/// Maps numeric DWG binary header codepage (`header.codepage`) to `encoding_rs::Encoding`.
#[must_use]
pub fn encoding_from_dwg_codepage_num(cp_num: u16) -> &'static Encoding {
    match cp_num {
        0 => UTF_8,
        22 | 38 => SHIFT_JIS,        // DOS CP932 / ANSI_932 (Japanese)
        24 | 41 => BIG5,             // BIG5 / ANSI_950 (Traditional Chinese)
        25 | 26 | 40 | 42 => EUC_KR, // CP949 / ANSI_949 / ANSI_1361 (Korean)
        28 => WINDOWS_1250,          // ANSI_1250
        29 => WINDOWS_1251,          // ANSI_1251
        30 => WINDOWS_1252,          // ANSI_1252
        31 | 39 => GB18030,          // GB2312 / ANSI_936 (Simplified Chinese CP936)
        32 => WINDOWS_1253,          // ANSI_1253
        33 => WINDOWS_1254,          // ANSI_1254
        34 => WINDOWS_1255,          // ANSI_1255
        35 => WINDOWS_1256,          // ANSI_1256
        36 => WINDOWS_1257,          // ANSI_1257
        37 => WINDOWS_874,           // ANSI_874
        44 => WINDOWS_1258,          // ANSI_1258
        _ => WINDOWS_1252,
    }
}

/// Maps CAD `$DWGCODEPAGE` names (e.g. `ANSI_936`, `GB2312`, `ANSI_1251`, `CP_29`) to `encoding_rs::Encoding`.
#[must_use]
pub fn encoding_from_dwgcodepage(codepage: &str) -> &'static Encoding {
    let upper = codepage.trim().to_ascii_uppercase();
    if let Some(num_str) = upper.strip_prefix("CP_") {
        if let Ok(cp_num) = num_str.parse::<u16>() {
            return encoding_from_dwg_codepage_num(cp_num);
        }
    }
    if upper.contains("936") || upper.contains("GB") || upper.contains("EUC-CN") {
        GB18030
    } else if upper.contains("950") || upper.contains("BIG5") {
        BIG5
    } else if upper.contains("932") || upper.contains("SJIS") || upper.contains("SHIFT") {
        SHIFT_JIS
    } else if upper.contains("949")
        || upper.contains("KSC")
        || upper.contains("EUC-KR")
        || upper.contains("1361")
    {
        EUC_KR
    } else if upper.contains("1250") {
        WINDOWS_1250
    } else if upper.contains("1251") {
        WINDOWS_1251
    } else if upper.contains("1253") {
        WINDOWS_1253
    } else if upper.contains("1254") {
        WINDOWS_1254
    } else if upper.contains("1255") {
        WINDOWS_1255
    } else if upper.contains("1256") {
        WINDOWS_1256
    } else if upper.contains("1257") {
        WINDOWS_1257
    } else if upper.contains("1258") {
        WINDOWS_1258
    } else if upper.contains("874") {
        WINDOWS_874
    } else if upper.contains("UTF-8") || upper.contains("UTF8") {
        UTF_8
    } else {
        WINDOWS_1252
    }
}

fn is_acad_r2007_or_newer(ver: &str) -> bool {
    let v = ver.trim().to_ascii_uppercase();
    if let Some(num_str) = v.strip_prefix("AC") {
        if let Ok(num) = num_str.parse::<u32>() {
            return num >= 1021;
        }
    }
    false
}

/// Zero-copy streaming iterator over ASCII DXF `&[u8]`.
struct AsciiDxfCursor<'a> {
    data: &'a [u8],
    pos: usize,
    pairs_read: usize,
    limit_exceeded: bool,
}

impl<'a> AsciiDxfCursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        let stripped = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
        Self {
            data: stripped,
            pos: 0,
            pairs_read: 0,
            limit_exceeded: false,
        }
    }

    fn next_line(&mut self) -> Option<&'a [u8]> {
        if self.pos >= self.data.len() {
            return None;
        }
        let start = self.pos;
        let rem = &self.data[start..];
        let end = match rem.iter().position(|&b| b == b'\n') {
            Some(nl) => {
                self.pos = start + nl + 1;
                start + nl
            }
            None => {
                self.pos = self.data.len();
                self.data.len()
            }
        };
        let line = &self.data[start..end];
        Some(line.strip_suffix(b"\r").unwrap_or(line))
    }

    fn next_token(&mut self) -> Option<DxfToken<'a>> {
        loop {
            if self.pairs_read >= MAX_DXF_PAIRS {
                self.limit_exceeded = true;
                return None;
            }
            let code_line = self.next_line()?;
            let trimmed = trim_ascii_ws(code_line);
            if trimmed.is_empty() {
                continue;
            }
            let val_line = self.next_line()?;
            self.pairs_read += 1;
            if let Ok(code_str) = core::str::from_utf8(trimmed) {
                if let Ok(code) = code_str.parse::<i32>() {
                    return Some(DxfToken::Text(code, Cow::Borrowed(val_line)));
                }
            }
            // Malformed group code line: skip resiliently and keep streaming (B-14).
        }
    }
}

/// Streaming cursor over Binary DXF (`AutoCAD Binary DXF\r\n\x1a\x00`), supporting both
/// R13+ 2-byte group codes and pre-R13 (R12) 1-byte group codes with `0xFF` 2-byte escape.
struct BinaryDxfCursor<'a> {
    data: &'a [u8],
    pos: usize,
    pairs_read: usize,
    is_one_byte_codes: bool,
    limit_exceeded: bool,
}

impl<'a> BinaryDxfCursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        let pos = if data.starts_with(BINARY_DXF_MAGIC) {
            BINARY_DXF_MAGIC.len()
        } else {
            0
        };
        // Detect pre-R13 1-byte binary DXF codes (`0x00 'S'` vs R13+ `0x00 0x00 'S'`).
        let is_one_byte_codes = data.get(pos..pos + 2).is_some_and(|pair| {
            pair[0] == 0x00 && pair[1] != 0x00 && pair[1].is_ascii_alphabetic()
        });
        Self {
            data,
            pos,
            pairs_read: 0,
            is_one_byte_codes,
            limit_exceeded: false,
        }
    }

    fn read_bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let slice = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    fn read_cstr(&mut self) -> Option<&'a [u8]> {
        if self.pos >= self.data.len() {
            return None;
        }
        let rem = &self.data[self.pos..];
        let nul = rem.iter().position(|&b| b == 0)?;
        let out = &rem[..nul];
        self.pos += nul + 1;
        Some(out)
    }

    fn read_group_code(&mut self) -> Option<i32> {
        if self.is_one_byte_codes {
            let b0 = self.read_bytes(1)?[0];
            if b0 == 0xFF {
                let b = self.read_bytes(2)?;
                Some(i16::from_le_bytes([b[0], b[1]]) as i32)
            } else {
                Some(i32::from(b0))
            }
        } else {
            let b = self.read_bytes(2)?;
            Some(i16::from_le_bytes([b[0], b[1]]) as i32)
        }
    }

    fn next_token(&mut self) -> Option<DxfToken<'a>> {
        if self.pairs_read >= MAX_DXF_PAIRS {
            self.limit_exceeded = true;
            return None;
        }
        if self.pos >= self.data.len() {
            return None;
        }
        let code = self.read_group_code()?;
        self.pairs_read += 1;

        match code {
            // Double-precision IEEE-754 floats
            10..=59 | 110..=149 | 210..=239 | 460..=469 | 1010..=1059 => {
                let b = self.read_bytes(8)?;
                let val = f64::from_le_bytes(b.try_into().ok()?);
                Some(DxfToken::Float(code, val))
            }
            // 16-bit integers
            60..=79 | 170..=179 | 270..=289 | 370..=389 | 400..=409 | 1060..=1070 => {
                let b = self.read_bytes(2)?;
                let val = i16::from_le_bytes([b[0], b[1]]) as i64;
                Some(DxfToken::Int(code, val))
            }
            // 32-bit integers
            90..=99 | 420..=429 | 440..=459 | 1071 => {
                let b = self.read_bytes(4)?;
                let val = i32::from_le_bytes(b.try_into().ok()?) as i64;
                Some(DxfToken::Int(code, val))
            }
            // 64-bit integers
            160..=169 => {
                let b = self.read_bytes(8)?;
                let val = i64::from_le_bytes(b.try_into().ok()?);
                Some(DxfToken::Int(code, val))
            }
            // Boolean byte
            290..=299 => {
                let b = self.read_bytes(1)?;
                Some(DxfToken::Int(code, b[0] as i64))
            }
            // Binary chunk (1-byte length prefix): groups 310..=319 AND XDATA 1004
            310..=319 | 1004 => {
                let len = self.read_bytes(1)?[0] as usize;
                let payload = self.read_bytes(len)?;
                Some(DxfToken::Text(code, Cow::Borrowed(payload)))
            }
            // NUL-terminated string
            _ => {
                let s = self.read_cstr()?;
                Some(DxfToken::Text(code, Cow::Borrowed(s)))
            }
        }
    }
}

enum DxfStream<'a> {
    Ascii(AsciiDxfCursor<'a>),
    Binary(BinaryDxfCursor<'a>),
}

impl<'a> DxfStream<'a> {
    fn next_token(&mut self) -> Option<DxfToken<'a>> {
        match self {
            Self::Ascii(c) => c.next_token(),
            Self::Binary(c) => c.next_token(),
        }
    }

    fn limit_exceeded(&self) -> bool {
        match self {
            Self::Ascii(c) => c.limit_exceeded,
            Self::Binary(c) => c.limit_exceeded,
        }
    }

    fn is_binary(&self) -> bool {
        matches!(self, Self::Binary(_))
    }
}

fn trim_ascii_ws(mut s: &[u8]) -> &[u8] {
    while let Some((&b, rest)) = s.split_first() {
        if b == b' ' || b == b'\t' {
            s = rest;
        } else {
            break;
        }
    }
    while let Some((&b, rest)) = s.split_last() {
        if b == b' ' || b == b'\t' {
            s = rest;
        } else {
            break;
        }
    }
    s
}

/// Parses an ASCII (UTF-8 / UTF-16 / GB18030) or Binary DXF byte slice into a normalized `CadDocument`.
pub fn parse_dxf_bytes(bytes: &[u8]) -> Result<CadDocument, SandboxError> {
    parse_dxf_bytes_with_options(bytes, &crate::aec::AecExpandOptions::default())
        .map(|(doc, _)| doc)
}

/// Parses an ASCII or Binary DXF byte slice with explicit custom-entity expansion options,
/// returning both the normalized [`CadDocument`] and custom-entity routing/remainder telemetry.
pub fn parse_dxf_bytes_with_options(
    bytes: &[u8],
    expand_opts: &crate::aec::AecExpandOptions,
) -> Result<(CadDocument, crate::aec::AecExpandTelemetry), SandboxError> {
    let format = sniff_container(bytes);
    match format {
        ContainerFormat::BinaryDxf => {
            let mut stream = DxfStream::Binary(BinaryDxfCursor::new(bytes));
            parse_dxf_stream(&mut stream, UTF_8, false, expand_opts)
        }
        ContainerFormat::AsciiDxf { encoding } => match encoding {
            TextEncoding::Utf16Le => {
                let body = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
                let (decoded, _, _) = UTF_16LE.decode(body);
                let mut stream = DxfStream::Ascii(AsciiDxfCursor::new(decoded.as_bytes()));
                parse_dxf_stream(&mut stream, UTF_8, true, expand_opts)
            }
            TextEncoding::Utf16Be => {
                let body = bytes.strip_prefix(&[0xFE, 0xFF]).unwrap_or(bytes);
                let (decoded, _, _) = UTF_16BE.decode(body);
                let mut stream = DxfStream::Ascii(AsciiDxfCursor::new(decoded.as_bytes()));
                parse_dxf_stream(&mut stream, UTF_8, true, expand_opts)
            }
            TextEncoding::Gb18030 => {
                let mut stream = DxfStream::Ascii(AsciiDxfCursor::new(bytes));
                parse_dxf_stream(&mut stream, GB18030, false, expand_opts)
            }
            TextEncoding::Utf8 => {
                let has_utf8_bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
                let mut stream = DxfStream::Ascii(AsciiDxfCursor::new(bytes));
                parse_dxf_stream(&mut stream, UTF_8, has_utf8_bom, expand_opts)
            }
        },
        ContainerFormat::Dwg { version } => Err(SandboxError::UnsupportedFormat(format!(
            "binary DWG ({version}) passed to DXF parser"
        ))),
        ContainerFormat::Unknown => Err(SandboxError::MalformedInput(
            "input bytes do not match ASCII or Binary DXF container".to_string(),
        )),
    }
}

#[derive(Clone, Debug, Default)]
struct PendingLayout {
    name: String,
    tab_order: i16,
    block_handle: Option<u64>,
    paper_w: Option<f64>,
    paper_h: Option<f64>,
    plot_paper_units: Option<u8>,
    lim_min_x: Option<f64>,
    lim_min_y: Option<f64>,
    lim_max_x: Option<f64>,
    lim_max_y: Option<f64>,
    ext_min_x: Option<f64>,
    ext_min_y: Option<f64>,
    ext_max_x: Option<f64>,
    ext_max_y: Option<f64>,
}

impl PendingLayout {
    fn to_meta(&self) -> CadLayoutMeta {
        let paper_size = match (self.paper_w, self.paper_h) {
            (Some(w), Some(h)) if w.is_finite() && h.is_finite() && w > 1.0e-6 && h > 1.0e-6 => {
                Some([w, h])
            }
            _ => None,
        };
        let (lim_min, lim_max) = match (
            self.lim_min_x,
            self.lim_min_y,
            self.lim_max_x,
            self.lim_max_y,
        ) {
            (Some(x0), Some(y0), Some(x1), Some(y1))
                if x0.is_finite()
                    && y0.is_finite()
                    && x1.is_finite()
                    && y1.is_finite()
                    && x1 > x0 + 1.0e-6
                    && y1 > y0 + 1.0e-6
                    && x0.abs() < 1.0e15
                    && x1.abs() < 1.0e15
                    && y0.abs() < 1.0e15
                    && y1.abs() < 1.0e15 =>
            {
                (Some([x0, y0]), Some([x1, y1]))
            }
            _ => (None, None),
        };
        let (ext_min, ext_max) = match (
            self.ext_min_x,
            self.ext_min_y,
            self.ext_max_x,
            self.ext_max_y,
        ) {
            (Some(x0), Some(y0), Some(x1), Some(y1))
                if x0.is_finite()
                    && y0.is_finite()
                    && x1.is_finite()
                    && y1.is_finite()
                    && x1 > x0 + 1.0e-6
                    && y1 > y0 + 1.0e-6
                    && x0.abs() < 1.0e15
                    && x1.abs() < 1.0e15
                    && y0.abs() < 1.0e15
                    && y1.abs() < 1.0e15 =>
            {
                (Some([x0, y0]), Some([x1, y1]))
            }
            _ => (None, None),
        };
        CadLayoutMeta {
            paper_size,
            plot_paper_units: self.plot_paper_units,
            lim_min,
            lim_max,
            ext_min,
            ext_max,
            ucsicon_off: None,
        }
    }
}

struct DxfEntityContext<'a> {
    classes_by_id: &'a HashMap<i32, String>,
    default_dwg_version_code: u16,
    is_binary: bool,
    attmode: u8,
}

const SYNTHETIC_HANDLE_BASE: u64 = 0xF000_0000_0000_0000;
const MAX_TOTAL_SPATIAL_FILTER_VERTS: usize = 250_000;

struct DxfEntitySidecar {
    entity_clip_polys: HashMap<u64, Vec<[f64; 2]>>,
    insert_ext_dicts: std::collections::BTreeMap<u64, u64>,
    polyline_vertex_widths: std::collections::BTreeMap<u64, Vec<[f64; 2]>>,
    mtext_line_spacing: std::collections::BTreeMap<u64, crate::ir::CadMTextLineSpacing>,
    embedded_rasters: Vec<crate::ir::CadEmbeddedRaster>,
    ole_image_defs: std::collections::BTreeMap<u64, String>,
    remaining_ole_bytes: usize,
    remaining_ole_vertices: usize,
    next_synthetic_handle: u64,
}

impl DxfEntitySidecar {
    fn new() -> Self {
        Self {
            entity_clip_polys: HashMap::new(),
            insert_ext_dicts: std::collections::BTreeMap::new(),
            polyline_vertex_widths: std::collections::BTreeMap::new(),
            mtext_line_spacing: std::collections::BTreeMap::new(),
            embedded_rasters: Vec::new(),
            ole_image_defs: std::collections::BTreeMap::new(),
            remaining_ole_bytes: crate::ole::MAX_OLE2_DOC_BYTES,
            remaining_ole_vertices: 2_000_000,
            next_synthetic_handle: SYNTHETIC_HANDLE_BASE,
        }
    }

    fn alloc_synthetic_handle(&mut self) -> u64 {
        let h = self.next_synthetic_handle;
        self.next_synthetic_handle = self.next_synthetic_handle.saturating_add(1);
        h
    }
}

#[derive(Clone, Debug)]
struct PendingSpatialFilter {
    filter: CadSpatialFilter,
    ext_dict_handle: Option<u64>,
}

#[derive(Clone, Debug, Default)]
struct PendingSpatialXrecord {
    saw_102_section: bool,
    has_inverted_clip_section: bool,
    in_inverted_clip_section: bool,
    section_pts: Vec<[f64; 2]>,
    first_flag: Option<i64>,
    expected_pts: Option<usize>,
    pts: Vec<[f64; 2]>,
    cur_x: Option<f64>,
}

struct DxfObjectsSidecar {
    layouts: Vec<PendingLayout>,
    dictionaries: HashMap<u64, HashMap<String, u64>>,
    spatial_filters: HashMap<u64, PendingSpatialFilter>,
    xrecords: HashMap<u64, PendingSpatialXrecord>,
}

impl DxfObjectsSidecar {
    fn new() -> Self {
        Self {
            layouts: Vec::new(),
            dictionaries: HashMap::new(),
            spatial_filters: HashMap::new(),
            xrecords: HashMap::new(),
        }
    }
}

fn parse_dxf_stream(
    stream: &mut DxfStream<'_>,
    initial_encoding: &'static Encoding,
    force_unicode: bool,
    expand_opts: &crate::aec::AecExpandOptions,
) -> Result<(CadDocument, crate::aec::AecExpandTelemetry), SandboxError> {
    let mut doc = CadDocument::new("dxf");
    doc.layers.clear();
    doc.styles.clear();

    let mut active_enc = initial_encoding;
    let is_binary = stream.is_binary();
    let mut classes_by_id: HashMap<i32, String> = HashMap::new();
    let mut layer_handles: HashMap<u64, String> = HashMap::new();
    let mut sidecar = DxfEntitySidecar::new();
    let mut objects_sidecar = DxfObjectsSidecar::new();
    let mut model_entities: Vec<CadEntity> = Vec::new();
    let mut paper_entities: Vec<CadEntity> = Vec::new();
    let mut block_handles: HashMap<u64, String> = HashMap::new();

    let mut lookahead: Option<DxfToken<'_>> = stream.next_token();
    while let Some(tok) = lookahead.take() {
        if tok.code() == 0 {
            let tag = tok.as_ascii_upper();
            if tag == "EOF" {
                break;
            }
            if tag == "SECTION" {
                let Some(sec_tok) = stream.next_token() else {
                    break;
                };
                if sec_tok.code() == 2 {
                    let sec_name = sec_tok.as_ascii_upper();
                    match sec_name.as_str() {
                        "HEADER" => {
                            parse_header_section(stream, &mut doc, &mut active_enc, force_unicode);
                        }
                        "CLASSES" => {
                            parse_classes_section(stream, active_enc, &mut classes_by_id);
                        }
                        "TABLES" => {
                            parse_tables_section(stream, &mut doc, active_enc, &mut layer_handles);
                        }
                        "BLOCKS" => {
                            let ctx = DxfEntityContext {
                                classes_by_id: &classes_by_id,
                                default_dwg_version_code: CadDocument::acad_version_to_dwg_code(
                                    &doc.header.version,
                                ),
                                is_binary,
                                attmode: doc.header.attmode,
                            };
                            parse_blocks_section(
                                stream,
                                &mut doc,
                                active_enc,
                                &ctx,
                                &mut block_handles,
                                &mut sidecar,
                            );
                        }
                        "ENTITIES" => {
                            let ctx = DxfEntityContext {
                                classes_by_id: &classes_by_id,
                                default_dwg_version_code: CadDocument::acad_version_to_dwg_code(
                                    &doc.header.version,
                                ),
                                is_binary,
                                attmode: doc.header.attmode,
                            };
                            let ents = parse_entities_until(
                                stream,
                                active_enc,
                                &ctx,
                                "ENDSEC",
                                &mut sidecar,
                            );
                            for ent in ents {
                                if ent.common.in_paper_space {
                                    paper_entities.push(ent);
                                } else {
                                    model_entities.push(ent);
                                }
                            }
                        }
                        "OBJECTS" => {
                            parse_objects_section(
                                stream,
                                active_enc,
                                &mut objects_sidecar,
                                &mut doc.image_defs,
                            );
                        }
                        _ => skip_until_endsec(stream),
                    }
                } else {
                    skip_until_endsec(stream);
                }
            }
        }
        lookahead = stream.next_token();
    }

    if stream.limit_exceeded() {
        return Err(SandboxError::MalformedInput(format!(
            "DXF stream exceeded maximum pair budget ({MAX_DXF_PAIRS})"
        )));
    }

    // Ensure layer "0" and style "Standard" exist.
    if !doc.layers.iter().any(|l| l.name.eq_ignore_ascii_case("0")) {
        doc.layers.insert(0, CadLayer::default());
    }
    if !doc
        .styles
        .iter()
        .any(|s| s.name.eq_ignore_ascii_case("Standard"))
    {
        doc.styles.insert(0, CadTextStyle::default());
    }
    if doc.layer_table_order.is_empty() {
        doc.layer_table_order = doc.layers.iter().map(|l| l.name.clone()).collect();
    }
    if doc.linetype_table_order.is_empty() {
        doc.linetype_table_order.push("BYBLOCK".to_string());
        doc.linetype_table_order.push("BYLAYER".to_string());
        for lt in &doc.linetypes {
            if !lt.name.eq_ignore_ascii_case("BYBLOCK") && !lt.name.eq_ignore_ascii_case("BYLAYER")
            {
                doc.linetype_table_order.push(lt.name.clone());
            }
        }
    }
    for (&h, name) in &layer_handles {
        doc.layer_handle_names.insert(h, name.clone());
    }
    for (&h, name) in &block_handles {
        doc.block_handle_names.insert(h, name.clone());
    }

    doc.polyline_vertex_widths = sidecar.polyline_vertex_widths;
    doc.mtext_line_spacing = sidecar.mtext_line_spacing;

    // Post-resolve INSERT extension dictionaries -> ACAD_FILTER -> SPATIAL -> SPATIAL_FILTER
    // (including optional ACAD_XREC_ROUNDTRIP XRECORD inverted clip override), bounded by a
    // cumulative vertex budget to prevent memory amplification across shared filters.
    let mut total_sf_verts: usize = 0;
    for (ins_handle, ext_dict_handle) in &sidecar.insert_ext_dicts {
        let Some(ext_dict) = objects_sidecar.dictionaries.get(ext_dict_handle) else {
            continue;
        };
        let Some(&filter_dict_handle) = ext_dict.get("ACAD_FILTER") else {
            continue;
        };
        let Some(filter_dict) = objects_sidecar.dictionaries.get(&filter_dict_handle) else {
            continue;
        };
        let Some(&sf_handle) = filter_dict.get("SPATIAL") else {
            continue;
        };
        let Some(pending_sf) = objects_sidecar.spatial_filters.get(&sf_handle) else {
            continue;
        };
        let mut inverted = pending_sf.filter.inverted;
        let mut boundary_slice: &[[f64; 2]] = &pending_sf.filter.boundary;
        if let Some(sf_xd_h) = pending_sf.ext_dict_handle {
            if let Some(sf_xd) = objects_sidecar.dictionaries.get(&sf_xd_h) {
                if let Some(&xrec_h) = sf_xd.get("ACAD_XREC_ROUNDTRIP") {
                    if let Some(xrec) = objects_sidecar.xrecords.get(&xrec_h) {
                        if xrec.has_inverted_clip_section {
                            inverted = true;
                            if xrec.section_pts.len() >= 2 {
                                boundary_slice = &xrec.section_pts;
                            }
                        } else if !xrec.saw_102_section && xrec.first_flag == Some(1) {
                            inverted = true;
                            if xrec.pts.len() >= 2 {
                                boundary_slice = &xrec.pts;
                            }
                        }
                    }
                }
            }
        }
        let (unwrapped_boundary, unwrapped_inverted) =
            crate::ir::unwrap_keyhole_spatial_filter(boundary_slice, inverted);
        let next_total = total_sf_verts.saturating_add(unwrapped_boundary.len());
        if next_total > MAX_TOTAL_SPATIAL_FILTER_VERTS {
            break;
        }
        total_sf_verts = next_total;
        doc.insert_spatial_filters.insert(
            *ins_handle,
            CadSpatialFilter {
                boundary: unwrapped_boundary,
                clip_enabled: pending_sf.filter.clip_enabled,
                inverted: unwrapped_inverted,
                inv_orig_blk_row12: pending_sf.filter.inv_orig_blk_row12,
                to_clip_row12: pending_sf.filter.to_clip_row12,
            },
        );
    }

    // Post-resolve viewport frozen layer handles (331/341) and clip boundaries (340).
    // Per-layout VIEWPORT(id=1) `$UCSICON` visibility markers (`#UCSICON:0`/`#UCSICON:1`) are
    // preserved until layout routing so handleless (`handle == 0`) viewports never collide.
    let resolve_vp = |entities: &mut [CadEntity]| {
        for ent in entities {
            if let CadEntityKind::Viewport(vp) = &mut ent.kind {
                let mut resolved_frozen = Vec::with_capacity(vp.frozen_layers.len());
                for item in &vp.frozen_layers {
                    if let Some(hex_str) = item.strip_prefix("#HANDLE:") {
                        if let Ok(h) = u64::from_str_radix(hex_str, 16) {
                            if let Some(layer_name) = layer_handles.get(&h) {
                                resolved_frozen.push(layer_name.clone());
                                continue;
                            }
                        }
                    } else if let Some(hex_str) = item.strip_prefix("#CLIP:") {
                        if let Ok(h) = u64::from_str_radix(hex_str, 16) {
                            if let Some(poly) = sidecar.entity_clip_polys.get(&h) {
                                vp.clip_polygon = poly.clone();
                            }
                        }
                        continue;
                    }
                    resolved_frozen.push(item.clone());
                }
                vp.frozen_layers = resolved_frozen;
            }
        }
    };
    let strip_vp1_ucsicon = |entities: &mut [CadEntity]| -> Option<bool> {
        let mut found: Option<bool> = None;
        for ent in entities {
            if let CadEntityKind::Viewport(vp) = &mut ent.kind {
                vp.frozen_layers.retain(|item| {
                    if let Some(flag_str) = item.strip_prefix("#UCSICON:") {
                        if vp.id == 1 && found.is_none() {
                            found = Some(flag_str == "0");
                        }
                        false
                    } else {
                        true
                    }
                });
            }
        }
        found
    };

    resolve_vp(&mut model_entities);
    resolve_vp(&mut paper_entities);
    for blk in doc.blocks.values_mut() {
        resolve_vp(&mut blk.entities);
    }
    let _ = strip_vp1_ucsicon(&mut model_entities);
    for (h, name) in sidecar.ole_image_defs {
        doc.image_defs.insert(h, name);
    }
    doc.embedded_rasters.extend(sidecar.embedded_rasters);

    // Assemble layouts: Model + multi-sheet Paper layouts routed by `330` owner handle / `410` layout name.
    doc.layouts.push(CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities: model_entities,
    });

    let mut pending_layouts = objects_sidecar.layouts;
    pending_layouts.sort_by_key(|l| l.tab_order);
    if let Some(model_pl) = pending_layouts
        .iter()
        .find(|pl| pl.tab_order == 0 || pl.name.eq_ignore_ascii_case("Model"))
    {
        let existing_ucsicon_off = doc
            .layout_meta
            .get("*MODEL_SPACE")
            .and_then(|m| m.ucsicon_off)
            .or_else(|| doc.layout_meta.get("MODEL").and_then(|m| m.ucsicon_off));
        let mut meta = model_pl.to_meta();
        if meta.ucsicon_off.is_none() {
            meta.ucsicon_off = existing_ucsicon_off;
        }
        doc.layout_meta
            .insert("*MODEL_SPACE".to_string(), meta.clone());
        doc.layout_meta.insert("MODEL".to_string(), meta);
    }
    let paper_defs: Vec<PendingLayout> = pending_layouts
        .into_iter()
        .filter(|pl| pl.tab_order != 0 && !pl.name.eq_ignore_ascii_case("Model"))
        .collect();

    if !paper_defs.is_empty() {
        let mut buckets: Vec<Vec<CadEntity>> = vec![Vec::new(); paper_defs.len()];
        let primary_paper_idx = paper_defs
            .iter()
            .position(|pl| {
                pl.block_handle
                    .and_then(|h| block_handles.get(&h))
                    .is_some_and(|b| b.eq_ignore_ascii_case("*Paper_Space"))
            })
            .unwrap_or(0);

        for ent in paper_entities {
            // 1. Match by explicit group `330` owner handle.
            let matched = ent
                .common
                .owner_handle
                .and_then(|oh| paper_defs.iter().position(|pl| pl.block_handle == Some(oh)))
                // 2. Match by explicit group `410` layout tab name.
                .or_else(|| {
                    if ent.common.layout_name.is_empty() {
                        None
                    } else {
                        paper_defs
                            .iter()
                            .position(|pl| pl.name.eq_ignore_ascii_case(&ent.common.layout_name))
                    }
                })
                // 3. Fallback to primary `*Paper_Space` layout.
                .unwrap_or(primary_paper_idx);
            buckets[matched].push(ent);
        }

        for (pl, mut ents) in paper_defs.into_iter().zip(buckets) {
            let mut meta = pl.to_meta();
            let resolved_blk = pl.block_handle.and_then(|h| block_handles.get(&h).cloned());
            let blk_name = resolved_blk
                .clone()
                .unwrap_or_else(|| "*Paper_Space".to_string());
            if let Some(blk) = doc.blocks.get(&blk_name) {
                if !blk.entities.is_empty() && ents.is_empty() {
                    ents = blk.entities.clone();
                }
            }
            if let Some(off) = strip_vp1_ucsicon(&mut ents) {
                meta.ucsicon_off = Some(off);
            }
            let layout_name = if pl.name.is_empty() {
                "Layout1".to_string()
            } else {
                pl.name
            };
            // Only index by block_name when the LAYOUT's block handle actually resolved so
            // multiple layouts with unresolved handles never overwrite each other under `*PAPER_SPACE`.
            if let Some(resolved) = resolved_blk {
                doc.layout_meta
                    .entry(resolved.to_ascii_uppercase())
                    .or_insert_with(|| meta.clone());
            }
            doc.layout_meta
                .entry(layout_name.to_ascii_uppercase())
                .or_insert(meta);
            doc.layouts.push(CadLayout {
                name: layout_name,
                block_name: blk_name,
                is_paper: true,
                tab_order: pl.tab_order,
                entities: ents,
            });
        }
    } else if !paper_entities.is_empty() {
        // Group paper entities by explicit `410` layout name if present, else single "Layout1".
        let mut by_name: Vec<(String, Vec<CadEntity>)> = Vec::new();
        for ent in paper_entities {
            let key = if ent.common.layout_name.is_empty() {
                "Layout1".to_string()
            } else {
                ent.common.layout_name.clone()
            };
            if let Some((_, list)) = by_name
                .iter_mut()
                .find(|(n, _)| n.eq_ignore_ascii_case(&key))
            {
                list.push(ent);
            } else {
                by_name.push((key, vec![ent]));
            }
        }
        for (idx, (name, mut ents)) in by_name.into_iter().enumerate() {
            let blk_name = if idx == 0 {
                "*Paper_Space".to_string()
            } else {
                format!("*Paper_Space{idx}")
            };
            if let Some(off) = strip_vp1_ucsicon(&mut ents) {
                doc.layout_meta
                    .entry(name.to_ascii_uppercase())
                    .or_default()
                    .ucsicon_off = Some(off);
                doc.layout_meta
                    .entry(blk_name.to_ascii_uppercase())
                    .or_default()
                    .ucsicon_off = Some(off);
            }
            doc.layouts.push(CadLayout {
                name,
                block_name: blk_name,
                is_paper: true,
                tab_order: (idx + 1) as i16,
                entities: ents,
            });
        }
    }
    for blk in doc.blocks.values_mut() {
        let _ = strip_vp1_ucsicon(&mut blk.entities);
    }

    doc.resolve_zero_text_heights();
    let telemetry = crate::aec::expand_document_custom_entities_with_options(&mut doc, expand_opts);
    doc.resolve_zero_text_heights();
    Ok((doc, telemetry))
}

fn skip_until_endsec(stream: &mut DxfStream<'_>) {
    while let Some(tok) = stream.next_token() {
        if tok.code() == 0 && (tok.as_ascii_upper() == "ENDSEC" || tok.as_ascii_upper() == "EOF") {
            break;
        }
    }
}

fn parse_header_section(
    stream: &mut DxfStream<'_>,
    doc: &mut CadDocument,
    active_enc: &mut &'static Encoding,
    force_unicode: bool,
) {
    let mut current_var = String::new();
    let mut seen_codepage: Option<String> = None;
    let mut seen_version: Option<String> = None;
    let mut pextmin_raw: Option<[f64; 3]> = None;
    let mut pextmax_raw: Option<[f64; 3]> = None;

    while let Some(tok) = stream.next_token() {
        let code = tok.code();
        if code == 0 {
            let tag = tok.as_ascii_upper();
            if tag == "ENDSEC" || tag == "EOF" {
                break;
            }
            continue;
        }
        if code == 9 {
            current_var = tok.as_ascii_upper();
            continue;
        }
        match current_var.as_str() {
            "$ACADVER" if code == 1 => {
                let ver = tok.as_ascii_upper();
                doc.header.version = ver.clone();
                seen_version = Some(ver);
            }
            "$DWGCODEPAGE" if code == 3 => {
                let cp = tok.as_ascii_upper();
                doc.header.codepage = cp.clone();
                seen_codepage = Some(cp);
            }
            "$LTSCALE" if code == 40 => {
                if let Some(v) = tok.as_f64() {
                    if v > 0.0 {
                        doc.header.ltscale = v;
                    }
                }
            }
            "$PSLTSCALE" if code == 70 => {
                if let Some(v) = tok.as_i64() {
                    doc.header.psltscale = v != 0;
                }
            }
            "$INSUNITS" if code == 70 => {
                if let Some(v) = tok.as_i64() {
                    doc.header.ins_units = v.clamp(0, u16::MAX as i64) as u16;
                }
            }
            "$MEASUREMENT" if code == 70 => {
                if let Some(v) = tok.as_i64() {
                    doc.header.measurement = if v == 0 { 0 } else { 1 };
                }
            }
            "$XCLIPFRAME" if matches!(code, 280 | 70 | 290) => {
                if let Some(v) = tok.as_i64() {
                    doc.header.xclipframe = v.clamp(0, u8::MAX as i64) as u8;
                }
            }
            "$MIRRTEXT" if matches!(code, 70 | 280 | 290) => {
                if let Some(v) = tok.as_i64() {
                    doc.header.mirrtext = if v != 0 { 1 } else { 0 };
                }
            }
            "$ATTMODE" if code == 70 => {
                if let Some(v) = tok.as_i64() {
                    doc.header.attmode = v.clamp(0, 2) as u8;
                }
            }
            "$TILEMODE" if matches!(code, 70 | 280 | 290) => {
                if let Some(v) = tok.as_i64() {
                    doc.header.tilemode = if v != 0 { 1 } else { 0 };
                }
            }
            "$UCSICON" if matches!(code, 70 | 280 | 290) => {
                if let Some(v) = tok.as_i64() {
                    doc.header.ucsicon = (v & 0xFF) as u8;
                }
            }
            "$PEXTMIN" => match code {
                10 => {
                    if let Some(v) = tok.as_f64() {
                        pextmin_raw.get_or_insert([0.0; 3])[0] = v;
                    }
                }
                20 => {
                    if let Some(v) = tok.as_f64() {
                        pextmin_raw.get_or_insert([0.0; 3])[1] = v;
                    }
                }
                30 => {
                    if let Some(v) = tok.as_f64() {
                        pextmin_raw.get_or_insert([0.0; 3])[2] = v;
                    }
                }
                _ => {}
            },
            "$PEXTMAX" => match code {
                10 => {
                    if let Some(v) = tok.as_f64() {
                        pextmax_raw.get_or_insert([0.0; 3])[0] = v;
                    }
                }
                20 => {
                    if let Some(v) = tok.as_f64() {
                        pextmax_raw.get_or_insert([0.0; 3])[1] = v;
                    }
                }
                30 => {
                    if let Some(v) = tok.as_f64() {
                        pextmax_raw.get_or_insert([0.0; 3])[2] = v;
                    }
                }
                _ => {}
            },
            "$EXTMIN" => match code {
                10 => {
                    if let Some(v) = tok.as_f64() {
                        doc.header.extmin[0] = v;
                    }
                }
                20 => {
                    if let Some(v) = tok.as_f64() {
                        doc.header.extmin[1] = v;
                    }
                }
                30 => {
                    if let Some(v) = tok.as_f64() {
                        doc.header.extmin[2] = v;
                    }
                }
                _ => {}
            },
            "$EXTMAX" => match code {
                10 => {
                    if let Some(v) = tok.as_f64() {
                        doc.header.extmax[0] = v;
                    }
                }
                20 => {
                    if let Some(v) = tok.as_f64() {
                        doc.header.extmax[1] = v;
                    }
                }
                30 => {
                    if let Some(v) = tok.as_f64() {
                        doc.header.extmax[2] = v;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    if let (Some(pmin), Some(pmax)) = (pextmin_raw, pextmax_raw) {
        if pmin.iter().all(|v| v.is_finite())
            && pmax.iter().all(|v| v.is_finite())
            && pmax[0] > pmin[0] + 1.0e-6
            && pmax[1] > pmin[1] + 1.0e-6
            && pmax[2] >= pmin[2]
        {
            doc.header.pextmin = Some(pmin);
            doc.header.pextmax = Some(pmax);
        }
    }

    // R2007+ (`$ACADVER >= AC1021`), UTF-8 BOM, and UTF-16 transcoded streams are strictly UTF-8
    // even when `$DWGCODEPAGE` says `ANSI_936`. Legacy pre-R2007 8-bit DXFs honor `$DWGCODEPAGE`.
    if force_unicode || seen_version.as_deref().is_some_and(is_acad_r2007_or_newer) {
        *active_enc = UTF_8;
    } else if let Some(cp) = seen_codepage {
        *active_enc = encoding_from_dwgcodepage(&cp);
    }
}

fn parse_classes_section(
    stream: &mut DxfStream<'_>,
    enc: &'static Encoding,
    classes_by_id: &mut HashMap<i32, String>,
) {
    let mut in_class = false;
    let mut class_idx: i32 = 0;
    let mut cur_dxf_name = String::new();

    while let Some(tok) = stream.next_token() {
        let code = tok.code();
        if code == 0 {
            if in_class {
                // DXF class IDs are strictly sequential `500 + k` (group 91 is instance count).
                if !cur_dxf_name.is_empty() {
                    classes_by_id.insert(500 + class_idx, cur_dxf_name.clone());
                }
                class_idx = class_idx.saturating_add(1);
                cur_dxf_name.clear();
            }
            let tag = tok.as_ascii_upper();
            if tag == "ENDSEC" || tag == "EOF" {
                return;
            }
            in_class = tag == "CLASS";
            continue;
        }
        if in_class && code == 1 {
            cur_dxf_name = tok.as_str(enc).trim().to_string();
        }
    }
    if in_class && !cur_dxf_name.is_empty() {
        classes_by_id.insert(500 + class_idx, cur_dxf_name);
    }
}

fn parse_tables_section(
    stream: &mut DxfStream<'_>,
    doc: &mut CadDocument,
    enc: &'static Encoding,
    layer_handles: &mut HashMap<u64, String>,
) {
    type PendingComplexElem = (CadComplexLinetypeElement, Option<u64>);

    let mut current_record: Option<String> = None;
    let mut cur_layer: Option<(Option<u64>, CadLayer, Option<u32>)> = None;
    let mut cur_ltype: Option<(CadLinetype, Vec<Option<PendingComplexElem>>)> = None;
    let mut cur_style: Option<(
        Option<u64>,
        CadTextStyle,
        CadTextStyleMeta,
        crate::ir::CadTextStyleFontFlags,
        bool,
    )> = None;
    let mut cur_vport: Option<(String, Option<i64>)> = None;
    let mut pending_complex_ltypes: Vec<(String, Vec<Option<PendingComplexElem>>)> = Vec::new();
    let mut ltype_record_idx: usize = 0;
    doc.linetype_table_order.clear();
    doc.linetype_table_order.push("BYBLOCK".to_string());
    doc.linetype_table_order.push("BYLAYER".to_string());

    let flush_record =
        |doc: &mut CadDocument,
         layer_handles: &mut HashMap<u64, String>,
         pending_complex_ltypes: &mut Vec<(String, Vec<Option<PendingComplexElem>>)>,
         ltype_record_idx: &mut usize,
         cur_layer: &mut Option<(Option<u64>, CadLayer, Option<u32>)>,
         cur_ltype: &mut Option<(CadLinetype, Vec<Option<PendingComplexElem>>)>,
         cur_style: &mut Option<(
            Option<u64>,
            CadTextStyle,
            CadTextStyleMeta,
            crate::ir::CadTextStyleFontFlags,
            bool,
        )>,
         cur_vport: &mut Option<(String, Option<i64>)>| {
            if let Some((handle, mut layer, true_rgb)) = cur_layer.take() {
                if let Some(rgb) = true_rgb {
                    layer.color = CadColor::from_cad_values(7, Some(rgb));
                }
                if !layer.name.is_empty() {
                    if let Some(h) = handle {
                        layer_handles.insert(h, layer.name.clone());
                    }
                    doc.layer_table_order.push(layer.name.clone());
                    doc.layers.push(layer);
                }
            }
            if let Some((lt, complex_elems)) = cur_ltype.take() {
                if !lt.name.is_empty() {
                    let dup_head = *ltype_record_idx < 2
                        && (lt.name.eq_ignore_ascii_case("BYBLOCK")
                            || lt.name.eq_ignore_ascii_case("BYLAYER"));
                    if !dup_head {
                        doc.linetype_table_order.push(lt.name.clone());
                    }
                    *ltype_record_idx += 1;
                    if complex_elems.iter().any(Option::is_some) {
                        pending_complex_ltypes.push((lt.name.to_ascii_uppercase(), complex_elems));
                    }
                    doc.linetypes.push(lt);
                }
            }
            if let Some((handle, st, meta, font_flags, _)) = cur_style.take() {
                if !st.name.is_empty() {
                    if let Some(h) = handle {
                        if h != 0 {
                            doc.style_handle_names.insert(h, st.name.clone());
                        }
                    }
                    let style_upper = st.name.to_ascii_uppercase();
                    if meta.fixed_height > 0.0 || !meta.ttf_family.is_empty() {
                        doc.style_meta.insert(style_upper.clone(), meta);
                    }
                    if font_flags.bold || font_flags.italic {
                        doc.style_font_flags.insert(style_upper, font_flags);
                    }
                    doc.styles.push(st);
                }
            }
            if let Some((vp_name, Some(ucs74))) = cur_vport.take() {
                if vp_name.eq_ignore_ascii_case("*Active") {
                    let off = (ucs74 & 1) == 0;
                    doc.layout_meta
                        .entry("MODEL".to_string())
                        .or_default()
                        .ucsicon_off = Some(off);
                    doc.layout_meta
                        .entry("*MODEL_SPACE".to_string())
                        .or_default()
                        .ucsicon_off = Some(off);
                }
            }
        };

    while let Some(tok) = stream.next_token() {
        let code = tok.code();
        if code == 0 {
            flush_record(
                doc,
                layer_handles,
                &mut pending_complex_ltypes,
                &mut ltype_record_idx,
                &mut cur_layer,
                &mut cur_ltype,
                &mut cur_style,
                &mut cur_vport,
            );
            let tag = tok.as_ascii_upper();
            if tag == "ENDSEC" || tag == "EOF" {
                break;
            }
            match tag.as_str() {
                "LAYER" => {
                    current_record = Some("LAYER".to_string());
                    cur_layer = Some((None, CadLayer::default(), None));
                }
                "LTYPE" => {
                    current_record = Some("LTYPE".to_string());
                    cur_ltype = Some((
                        CadLinetype {
                            name: String::new(),
                            pattern_length: 0.0,
                            elements: Vec::new(),
                        },
                        Vec::new(),
                    ));
                }
                "STYLE" => {
                    current_record = Some("STYLE".to_string());
                    cur_style = Some((
                        None,
                        CadTextStyle::default(),
                        CadTextStyleMeta::default(),
                        crate::ir::CadTextStyleFontFlags::default(),
                        false,
                    ));
                }
                "VPORT" => {
                    current_record = Some("VPORT".to_string());
                    cur_vport = Some((String::new(), None));
                }
                _ => {
                    current_record = None;
                }
            }
            continue;
        }

        match current_record.as_deref() {
            Some("LAYER") => {
                if let Some((handle, layer, true_rgb)) = &mut cur_layer {
                    match code {
                        5 => *handle = tok.as_hex_u64(),
                        2 => layer.name = tok.as_str(enc).trim().to_string(),
                        6 => layer.linetype = tok.as_str(enc).trim().to_string(),
                        62 => {
                            if let Some(c) = tok.as_i64() {
                                if c < 0 {
                                    layer.visible = false;
                                }
                                let aci = c.unsigned_abs().clamp(1, 255) as u8;
                                layer.color = CadColor::Aci(aci);
                            }
                        }
                        420 => {
                            if let Some(v) = tok.as_i64() {
                                *true_rgb = Some((v as u32) & 0x00FF_FFFF);
                            }
                        }
                        70 => {
                            if let Some(f) = tok.as_i64() {
                                layer.frozen = (f & 1) != 0;
                                layer.locked = (f & 4) != 0;
                            }
                        }
                        290 => {
                            if let Some(p) = tok.as_i64() {
                                layer.plottable = p != 0;
                            }
                        }
                        370 => {
                            if let Some(lw) = tok.as_i64() {
                                layer.lineweight = CadLineweight::from_dxf_370(lw as i16);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some("LTYPE") => {
                if let Some((lt, complex_elems)) = &mut cur_ltype {
                    match code {
                        2 => lt.name = tok.as_str(enc).trim().to_string(),
                        40 => {
                            if let Some(v) = tok.as_f64() {
                                lt.pattern_length = v.abs();
                            }
                        }
                        49 => {
                            if let Some(v) = tok.as_f64() {
                                lt.elements.push(CadLinetypeElement {
                                    length: v,
                                    complex_flag: 0,
                                });
                                complex_elems.push(None);
                            }
                        }
                        74 => {
                            if let Some(f) = tok.as_i64() {
                                let flag = f.clamp(0, u16::MAX as i64) as u16;
                                if let Some(last) = lt.elements.last_mut() {
                                    last.complex_flag = flag;
                                }
                                if (flag & 0x06) != 0 {
                                    if let Some(slot) = complex_elems.last_mut() {
                                        slot.get_or_insert_with(|| {
                                            (CadComplexLinetypeElement::default(), None)
                                        });
                                    }
                                }
                            }
                        }
                        75 => {
                            if let Some(v) = tok.as_i64() {
                                if let Some(slot) = complex_elems.last_mut() {
                                    let (elem, _) = slot.get_or_insert_with(|| {
                                        (CadComplexLinetypeElement::default(), None)
                                    });
                                    elem.shape_number = v.clamp(0, u16::MAX as i64) as u16;
                                }
                            }
                        }
                        340 => {
                            if let Some(h) = tok.as_hex_u64().filter(|&v| v != 0) {
                                if let Some(slot) = complex_elems.last_mut() {
                                    let (_, sh) = slot.get_or_insert_with(|| {
                                        (CadComplexLinetypeElement::default(), None)
                                    });
                                    *sh = Some(h);
                                }
                            }
                        }
                        46 => {
                            if let Some(v) = tok.as_f64() {
                                if let Some(slot) = complex_elems.last_mut() {
                                    let (elem, _) = slot.get_or_insert_with(|| {
                                        (CadComplexLinetypeElement::default(), None)
                                    });
                                    elem.scale = v;
                                }
                            }
                        }
                        50 => {
                            if let Some(v) = tok.as_f64() {
                                if let Some(slot) = complex_elems.last_mut() {
                                    let (elem, _) = slot.get_or_insert_with(|| {
                                        (CadComplexLinetypeElement::default(), None)
                                    });
                                    elem.rotation_rad = v.to_radians();
                                }
                            }
                        }
                        44 => {
                            if let Some(v) = tok.as_f64() {
                                if let Some(slot) = complex_elems.last_mut() {
                                    let (elem, _) = slot.get_or_insert_with(|| {
                                        (CadComplexLinetypeElement::default(), None)
                                    });
                                    elem.offset_x = v;
                                }
                            }
                        }
                        45 => {
                            if let Some(v) = tok.as_f64() {
                                if let Some(slot) = complex_elems.last_mut() {
                                    let (elem, _) = slot.get_or_insert_with(|| {
                                        (CadComplexLinetypeElement::default(), None)
                                    });
                                    elem.offset_y = v;
                                }
                            }
                        }
                        9 => {
                            if let Some(slot) = complex_elems.last_mut() {
                                let (elem, _) = slot.get_or_insert_with(|| {
                                    (CadComplexLinetypeElement::default(), None)
                                });
                                elem.text = tok.as_str(enc);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some("STYLE") => {
                if let Some((handle, st, meta, font_flags, in_acad_xdata)) = &mut cur_style {
                    match code {
                        5 => *handle = tok.as_hex_u64(),
                        2 => st.name = tok.as_str(enc).trim().to_string(),
                        3 => st.font_file = tok.as_str(enc).trim().to_string(),
                        4 => st.bigfont_file = tok.as_str(enc).trim().to_string(),
                        40 => {
                            if let Some(v) = tok.as_f64() {
                                if v >= 0.0 {
                                    meta.fixed_height = v;
                                }
                            }
                        }
                        41 => {
                            if let Some(v) = tok.as_f64() {
                                if v > 0.0 {
                                    st.width_factor = v;
                                }
                            }
                        }
                        50 => {
                            if let Some(v) = tok.as_f64() {
                                st.oblique_rad = v.to_radians();
                            }
                        }
                        1001 => {
                            *in_acad_xdata = tok.as_ascii_upper() == "ACAD";
                        }
                        1000 if *in_acad_xdata && meta.ttf_family.is_empty() => {
                            meta.ttf_family = tok.as_str(enc).trim().to_string();
                        }
                        1071 if *in_acad_xdata => {
                            if let Some(raw_flags) = tok.as_i64() {
                                let bits = raw_flags as u32;
                                if (bits & 0x0200_0000) != 0 {
                                    font_flags.bold = true;
                                }
                                if (bits & 0x0100_0000) != 0 {
                                    font_flags.italic = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some("VPORT") => {
                if let Some((vp_name, ucs74)) = &mut cur_vport {
                    match code {
                        2 => *vp_name = tok.as_str(enc).trim().to_string(),
                        74 => {
                            if let Some(v) = tok.as_i64() {
                                *ucs74 = Some(v);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    flush_record(
        doc,
        layer_handles,
        &mut pending_complex_ltypes,
        &mut ltype_record_idx,
        &mut cur_layer,
        &mut cur_ltype,
        &mut cur_style,
        &mut cur_vport,
    );

    // Resolve complex LTYPE style handles (340) now that the STYLE table has been parsed.
    for (ltype_upper, items) in pending_complex_ltypes {
        let resolved: Vec<Option<CadComplexLinetypeElement>> = items
            .into_iter()
            .map(|opt| {
                opt.map(|(mut elem, style_handle)| {
                    if let Some(h) = style_handle {
                        if let Some(name) = doc.style_handle_names.get(&h) {
                            elem.style_name = name.clone();
                        }
                    }
                    elem
                })
            })
            .collect();
        doc.linetype_complex_elements.insert(ltype_upper, resolved);
    }
}

fn parse_blocks_section(
    stream: &mut DxfStream<'_>,
    doc: &mut CadDocument,
    enc: &'static Encoding,
    ctx: &DxfEntityContext<'_>,
    block_handles: &mut HashMap<u64, String>,
    sidecar: &mut DxfEntitySidecar,
) {
    while let Some(tok) = stream.next_token() {
        if tok.code() != 0 {
            continue;
        }
        let tag = tok.as_ascii_upper();
        if tag == "ENDSEC" || tag == "EOF" {
            break;
        }
        if tag == "BLOCK" {
            let mut blk = CadBlock {
                name: String::new(),
                base_pt: [0.0; 3],
                entities: Vec::new(),
            };
            let mut block_entity_handle: Option<u64> = None;
            let mut owner_handle: Option<u64> = None;
            let mut first_entity_tag: Option<String> = None;

            while let Some(bt) = stream.next_token() {
                let code = bt.code();
                if code == 0 {
                    let next_tag = bt.as_ascii_upper();
                    if next_tag != "ENDBLK" && next_tag != "ENDSEC" && next_tag != "EOF" {
                        first_entity_tag = Some(next_tag);
                    }
                    break;
                }
                match code {
                    2 | 3 if blk.name.is_empty() => blk.name = bt.as_str(enc).trim().to_string(),
                    5 => block_entity_handle = bt.as_hex_u64(),
                    330 => owner_handle = bt.as_hex_u64(),
                    10 => {
                        if let Some(v) = bt.as_f64() {
                            blk.base_pt[0] = v;
                        }
                    }
                    20 => {
                        if let Some(v) = bt.as_f64() {
                            blk.base_pt[1] = v;
                        }
                    }
                    30 => {
                        if let Some(v) = bt.as_f64() {
                            blk.base_pt[2] = v;
                        }
                    }
                    _ => {}
                }
            }

            if let Some(first_tag) = first_entity_tag {
                blk.entities =
                    parse_entities_starting_with(stream, enc, ctx, first_tag, "ENDBLK", sidecar);
            }

            if !blk.name.is_empty() {
                if let Some(h) = owner_handle.filter(|&v| v != 0) {
                    block_handles.insert(h, blk.name.clone());
                }
                if let Some(h) = block_entity_handle.filter(|&v| v != 0) {
                    block_handles.entry(h).or_insert_with(|| blk.name.clone());
                }
                doc.blocks.insert(blk.name.clone(), blk);
            }
        }
    }
}

fn parse_objects_section(
    stream: &mut DxfStream<'_>,
    enc: &'static Encoding,
    out: &mut DxfObjectsSidecar,
    image_defs: &mut std::collections::BTreeMap<u64, String>,
) {
    let mut active_obj = String::new();
    let mut cur = PendingLayout::default();
    let mut in_acdb_layout = false;
    let mut cur_imagedef_handle: Option<u64> = None;
    let mut cur_imagedef_path = String::new();

    // DICTIONARY state
    let mut cur_dict_handle: Option<u64> = None;
    let mut in_acdb_dict = false;
    let mut cur_dict_key: Option<String> = None;
    let mut cur_dict_entries: HashMap<String, u64> = HashMap::new();

    // SPATIAL_FILTER state
    let mut cur_sf_handle: Option<u64> = None;
    let mut cur_sf_in_xdict = false;
    let mut cur_sf_ext_dict: Option<u64> = None;
    let mut in_acdb_sf = false;
    let mut cur_sf = CadSpatialFilter::default();
    let mut cur_sf_num_pts: Option<usize> = None;
    let mut cur_sf_x: Option<f64> = None;
    let mut cur_sf_skip_front_clip_40 = false;
    let mut cur_sf_has_back_clip = false;
    let mut cur_sf_saw_back_clip_41 = false;
    let mut cur_sf_mat_40s: Vec<f64> = Vec::new();

    // XRECORD state (for ACAD_XREC_ROUNDTRIP inverted clip override)
    let mut cur_xrec_handle: Option<u64> = None;
    let mut in_acdb_xrec = false;
    let mut cur_xrec = PendingSpatialXrecord::default();

    let flush_obj = |active_obj: &str,
                     cur: &PendingLayout,
                     cur_imagedef_handle: Option<u64>,
                     cur_imagedef_path: &str,
                     cur_dict_handle: Option<u64>,
                     cur_dict_entries: &mut HashMap<String, u64>,
                     cur_sf_handle: Option<u64>,
                     cur_sf_ext_dict: Option<u64>,
                     cur_sf: &mut CadSpatialFilter,
                     cur_sf_has_back_clip: bool,
                     cur_sf_saw_back_clip_41: bool,
                     cur_sf_mat_40s: &mut Vec<f64>,
                     cur_xrec_handle: Option<u64>,
                     cur_xrec: &mut PendingSpatialXrecord,
                     out: &mut DxfObjectsSidecar,
                     image_defs: &mut std::collections::BTreeMap<u64, String>| {
        match active_obj {
            "LAYOUT" if !cur.name.is_empty() => {
                out.layouts.push(cur.clone());
            }
            "IMAGEDEF" => {
                if let Some(h) = cur_imagedef_handle.filter(|&v| v != 0) {
                    image_defs.insert(h, cur_imagedef_path.to_string());
                }
            }
            "DICTIONARY" => {
                if let Some(h) = cur_dict_handle.filter(|&v| v != 0) {
                    if !cur_dict_entries.is_empty() {
                        out.dictionaries
                            .insert(h, core::mem::take(cur_dict_entries));
                    }
                }
            }
            "SPATIAL_FILTER" => {
                if let Some(h) = cur_sf_handle.filter(|&v| v != 0) {
                    let mut sf = core::mem::take(cur_sf);
                    let mat_slice: &[f64] = if cur_sf_has_back_clip
                        && !cur_sf_saw_back_clip_41
                        && matches!(cur_sf_mat_40s.len(), 13 | 25)
                    {
                        &cur_sf_mat_40s[1..]
                    } else if cur_sf_mat_40s.len() > 24 {
                        &cur_sf_mat_40s[cur_sf_mat_40s.len() - 24..]
                    } else {
                        &cur_sf_mat_40s[..]
                    };
                    if mat_slice.len() >= 12 {
                        sf.inv_orig_blk_row12.copy_from_slice(&mat_slice[0..12]);
                    }
                    if mat_slice.len() >= 24 {
                        sf.to_clip_row12.copy_from_slice(&mat_slice[12..24]);
                    }
                    out.spatial_filters.insert(
                        h,
                        PendingSpatialFilter {
                            filter: sf,
                            ext_dict_handle: cur_sf_ext_dict,
                        },
                    );
                }
            }
            "XRECORD" => {
                if let Some(h) = cur_xrec_handle.filter(|&v| v != 0) {
                    let xr = core::mem::take(cur_xrec);
                    if xr.has_inverted_clip_section || xr.first_flag.is_some() || !xr.pts.is_empty()
                    {
                        out.xrecords.insert(h, xr);
                    }
                }
            }
            _ => {}
        }
    };

    while let Some(tok) = stream.next_token() {
        let code = tok.code();
        if code == 0 {
            flush_obj(
                &active_obj,
                &cur,
                cur_imagedef_handle,
                &cur_imagedef_path,
                cur_dict_handle,
                &mut cur_dict_entries,
                cur_sf_handle,
                cur_sf_ext_dict,
                &mut cur_sf,
                cur_sf_has_back_clip,
                cur_sf_saw_back_clip_41,
                &mut cur_sf_mat_40s,
                cur_xrec_handle,
                &mut cur_xrec,
                out,
                image_defs,
            );
            let tag = tok.as_ascii_upper();
            if tag == "ENDSEC" || tag == "EOF" {
                return;
            }
            active_obj = tag;
            in_acdb_layout = false;
            cur = PendingLayout::default();
            cur_imagedef_handle = None;
            cur_imagedef_path.clear();
            cur_dict_handle = None;
            in_acdb_dict = false;
            cur_dict_key = None;
            cur_dict_entries.clear();
            cur_sf_handle = None;
            cur_sf_in_xdict = false;
            cur_sf_ext_dict = None;
            in_acdb_sf = false;
            cur_sf = CadSpatialFilter::default();
            cur_sf_num_pts = None;
            cur_sf_x = None;
            cur_sf_skip_front_clip_40 = false;
            cur_sf_has_back_clip = false;
            cur_sf_saw_back_clip_41 = false;
            cur_sf_mat_40s.clear();
            cur_xrec_handle = None;
            in_acdb_xrec = false;
            cur_xrec = PendingSpatialXrecord::default();
            continue;
        }
        match active_obj.as_str() {
            "LAYOUT" => match code {
                100 => {
                    if tok.as_ascii_upper() == "ACDBLAYOUT" {
                        in_acdb_layout = true;
                    }
                }
                44 if !in_acdb_layout => {
                    cur.paper_w = tok.as_f64();
                }
                45 if !in_acdb_layout => {
                    cur.paper_h = tok.as_f64();
                }
                72 if !in_acdb_layout => {
                    if let Some(v) = tok.as_i64() {
                        if (0..=2).contains(&v) {
                            cur.plot_paper_units = Some(v as u8);
                        }
                    }
                }
                1 if in_acdb_layout || cur.name.is_empty() => {
                    cur.name = tok.as_str(enc).trim().to_string();
                }
                10 if in_acdb_layout => {
                    cur.lim_min_x = tok.as_f64();
                }
                20 if in_acdb_layout => {
                    cur.lim_min_y = tok.as_f64();
                }
                11 if in_acdb_layout => {
                    cur.lim_max_x = tok.as_f64();
                }
                21 if in_acdb_layout => {
                    cur.lim_max_y = tok.as_f64();
                }
                14 if in_acdb_layout => {
                    cur.ext_min_x = tok.as_f64();
                }
                24 if in_acdb_layout => {
                    cur.ext_min_y = tok.as_f64();
                }
                15 if in_acdb_layout => {
                    cur.ext_max_x = tok.as_f64();
                }
                25 if in_acdb_layout => {
                    cur.ext_max_y = tok.as_f64();
                }
                71 if in_acdb_layout => {
                    if let Some(v) = tok.as_i64() {
                        cur.tab_order = v.clamp(i16::MIN as i64, i16::MAX as i64) as i16;
                    }
                }
                330 if in_acdb_layout => {
                    cur.block_handle = tok.as_hex_u64();
                }
                _ => {}
            },
            "IMAGEDEF" => match code {
                5 => cur_imagedef_handle = tok.as_hex_u64(),
                1 => cur_imagedef_path = tok.as_str(enc).trim().to_string(),
                _ => {}
            },
            "DICTIONARY" => match code {
                5 => cur_dict_handle = tok.as_hex_u64(),
                100 => {
                    if tok.as_ascii_upper() == "ACDBDICTIONARY" {
                        in_acdb_dict = true;
                    }
                }
                3 if in_acdb_dict => {
                    cur_dict_key = Some(tok.as_str(enc).trim().to_ascii_uppercase());
                }
                350 | 360 if in_acdb_dict => {
                    if let (Some(k), Some(h)) = (cur_dict_key.take(), tok.as_hex_u64()) {
                        if h != 0 && !k.is_empty() {
                            cur_dict_entries.insert(k, h);
                        }
                    }
                }
                _ => {}
            },
            "SPATIAL_FILTER" => match code {
                5 => cur_sf_handle = tok.as_hex_u64(),
                102 => {
                    let s = tok.as_ascii_upper();
                    if s == "{ACAD_XDICTIONARY" {
                        cur_sf_in_xdict = true;
                    } else if s == "}" {
                        cur_sf_in_xdict = false;
                    }
                }
                360 if cur_sf_in_xdict => {
                    cur_sf_ext_dict = tok.as_hex_u64().filter(|&v| v != 0);
                }
                100 => {
                    if tok.as_ascii_upper() == "ACDBSPATIALFILTER" {
                        in_acdb_sf = true;
                        cur_sf_in_xdict = false;
                    }
                }
                70 if in_acdb_sf && cur_sf_num_pts.is_none() => {
                    if let Some(n) = tok.as_i64() {
                        cur_sf_num_pts = Some(n.clamp(0, 65_536) as usize);
                    }
                }
                10 if in_acdb_sf => {
                    cur_sf_x = tok.as_f64();
                }
                20 if in_acdb_sf => {
                    if let (Some(x), Some(y)) = (cur_sf_x.take(), tok.as_f64()) {
                        if cur_sf_num_pts.is_none_or(|n| cur_sf.boundary.len() < n) {
                            cur_sf.boundary.push([x, y]);
                        }
                    }
                }
                71 if in_acdb_sf => {
                    if let Some(v) = tok.as_i64() {
                        cur_sf.clip_enabled = v != 0;
                    }
                }
                72 if in_acdb_sf => {
                    if let Some(v) = tok.as_i64() {
                        if v != 0 {
                            cur_sf_skip_front_clip_40 = true;
                        }
                    }
                }
                73 if in_acdb_sf => {
                    if let Some(v) = tok.as_i64() {
                        if v != 0 {
                            cur_sf_has_back_clip = true;
                        }
                    }
                }
                41 if in_acdb_sf => {
                    cur_sf_saw_back_clip_41 = true;
                }
                40 if in_acdb_sf => {
                    if cur_sf_skip_front_clip_40 {
                        cur_sf_skip_front_clip_40 = false;
                    } else if let Some(v) = tok.as_f64() {
                        if cur_sf_mat_40s.len() < 32 {
                            cur_sf_mat_40s.push(v);
                        }
                    }
                }
                290 if in_acdb_sf => {
                    if let Some(v) = tok.as_i64() {
                        cur_sf.inverted = v != 0;
                    }
                }
                _ => {}
            },
            "XRECORD" => match code {
                5 => cur_xrec_handle = tok.as_hex_u64(),
                100 => {
                    if tok.as_ascii_upper() == "ACDBXRECORD" {
                        in_acdb_xrec = true;
                    }
                }
                102 if in_acdb_xrec => {
                    cur_xrec.saw_102_section = true;
                    cur_xrec.cur_x = None;
                    let marker = tok.as_ascii_upper();
                    if marker == "ACAD_INVERTEDCLIP_ROUNDTRIP" {
                        cur_xrec.has_inverted_clip_section = true;
                        cur_xrec.in_inverted_clip_section = true;
                    } else {
                        cur_xrec.in_inverted_clip_section = false;
                    }
                }
                70 | 1070
                    if in_acdb_xrec
                        && !cur_xrec.saw_102_section
                        && cur_xrec.first_flag.is_none() =>
                {
                    cur_xrec.first_flag = tok.as_i64();
                }
                90 | 1071
                    if in_acdb_xrec
                        && !cur_xrec.saw_102_section
                        && cur_xrec.expected_pts.is_none() =>
                {
                    if let Some(n) = tok.as_i64() {
                        cur_xrec.expected_pts = Some(n.clamp(0, 65_536) as usize);
                    }
                }
                10 | 1010 if in_acdb_xrec => {
                    if cur_xrec.in_inverted_clip_section || !cur_xrec.saw_102_section {
                        cur_xrec.cur_x = tok.as_f64();
                    }
                }
                20 | 1020 if in_acdb_xrec => {
                    if let (Some(x), Some(y)) = (cur_xrec.cur_x.take(), tok.as_f64()) {
                        if cur_xrec.in_inverted_clip_section {
                            if cur_xrec.section_pts.len() < 65_536 {
                                cur_xrec.section_pts.push([x, y]);
                            }
                        } else if !cur_xrec.saw_102_section
                            && cur_xrec.expected_pts.is_none_or(|n| cur_xrec.pts.len() < n)
                        {
                            cur_xrec.pts.push([x, y]);
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    flush_obj(
        &active_obj,
        &cur,
        cur_imagedef_handle,
        &cur_imagedef_path,
        cur_dict_handle,
        &mut cur_dict_entries,
        cur_sf_handle,
        cur_sf_ext_dict,
        &mut cur_sf,
        cur_sf_has_back_clip,
        cur_sf_saw_back_clip_41,
        &mut cur_sf_mat_40s,
        cur_xrec_handle,
        &mut cur_xrec,
        out,
        image_defs,
    );
}

fn parse_entities_until(
    stream: &mut DxfStream<'_>,
    enc: &'static Encoding,
    ctx: &DxfEntityContext<'_>,
    stop_tag: &str,
    sidecar: &mut DxfEntitySidecar,
) -> Vec<CadEntity> {
    let mut entities = Vec::new();
    while let Some(tok) = stream.next_token() {
        if tok.code() != 0 {
            continue;
        }
        let tag = tok.as_ascii_upper();
        if tag == stop_tag || tag == "ENDSEC" || tag == "EOF" {
            break;
        }
        let mut batch = parse_entities_starting_with(stream, enc, ctx, tag, stop_tag, sidecar);
        entities.append(&mut batch);
        break;
    }
    entities
}

#[derive(Default)]
struct HatchEdgeAcc {
    edge_type: i64,
    p10: [f64; 2],
    p11: [f64; 2],
    has_p10: bool,
    has_p11: bool,
    d40: f64,
    d50: f64,
    d51: f64,
    ccw: bool,
    spline_pts: Vec<[f64; 2]>,
    cur_sx: Option<f64>,
}

/// Computes `(start_angle_rad, signed_sweep_rad)` for a DXF `HATCH` circular or elliptical arc
/// edge (`edge_type` 2 or 3).
///
/// Per the DXF `HATCH` boundary specification, when `ccw == false` (`group 73 == 0`, clockwise),
/// `start_deg` (`50`) and `end_deg` (`51`) are stored as mirrored clockwise angles (`360° - θ`),
/// so the actual geometric angles are `2π - start_rad` sweeping clockwise (`sweep < 0`) to
/// `2π - end_rad`.
fn compute_hatch_arc_sweep(start_deg: f64, end_deg: f64, ccw: bool) -> Option<(f64, f64)> {
    if !start_deg.is_finite() || !end_deg.is_finite() {
        return None;
    }
    let sa = start_deg.to_radians();
    let ea = end_deg.to_radians();
    if ccw {
        let raw = ea - sa;
        let sweep = if raw > 0.0 && raw <= TAU + 1.0e-9 {
            raw
        } else {
            let r = raw.rem_euclid(TAU);
            if r <= 1.0e-12 {
                TAU
            } else {
                r
            }
        };
        Some((sa, sweep))
    } else {
        let start_cw = TAU - sa;
        let raw = sa - ea;
        let sweep = if (-TAU - 1.0e-9..0.0).contains(&raw) {
            raw
        } else {
            let r = (-raw).rem_euclid(TAU);
            if r <= 1.0e-12 {
                -TAU
            } else {
                -r
            }
        };
        Some((start_cw, sweep))
    }
}

impl HatchEdgeAcc {
    fn reset(&mut self, edge_type: i64) {
        *self = Self {
            edge_type,
            ccw: true,
            ..Self::default()
        };
    }

    fn flush_into(&mut self, out: &mut Vec<CadPolylineVertex>) {
        if self.edge_type == 0 {
            return;
        }
        match self.edge_type {
            1 => {
                // Line edge: `(10,20) -> (11,21)`
                if self.has_p10 {
                    out.push(CadPolylineVertex {
                        x: self.p10[0],
                        y: self.p10[1],
                        bulge: 0.0,
                    });
                }
                if self.has_p11 {
                    out.push(CadPolylineVertex {
                        x: self.p11[0],
                        y: self.p11[1],
                        bulge: 0.0,
                    });
                }
            }
            2 => {
                // Circular arc edge: center (10,20), radius 40, start 50 deg, end 51 deg, ccw 73.
                if self.has_p10 && self.d40.is_finite() && self.d40.abs() > 1.0e-9 {
                    if let Some((start_a, sweep)) =
                        compute_hatch_arc_sweep(self.d50, self.d51, self.ccw)
                    {
                        let r = self.d40.abs();
                        let steps = ((sweep.abs() / (TAU / 48.0)).ceil() as usize).clamp(4, 64);
                        for i in 0..=steps {
                            let a = start_a + sweep * (i as f64) / (steps as f64);
                            out.push(CadPolylineVertex {
                                x: self.p10[0] + r * a.cos(),
                                y: self.p10[1] + r * a.sin(),
                                bulge: 0.0,
                            });
                        }
                    }
                }
            }
            3 => {
                // Elliptical arc edge: center (10,20), major axis vector (11,21), minor/major
                // ratio 40, polar start/end angles 50/51 deg relative to major axis, ccw 73.
                if self.has_p10 && self.has_p11 && self.d40.is_finite() {
                    let a_len = (self.p11[0].powi(2) + self.p11[1].powi(2)).sqrt();
                    if a_len > 1.0e-9 {
                        if let Some((start_polar, sweep_polar)) =
                            compute_hatch_arc_sweep(self.d50, self.d51, self.ccw)
                        {
                            let ratio = self.d40.abs().max(1.0e-6);
                            let b_len = a_len * ratio;
                            let rot = self.p11[1].atan2(self.p11[0]);
                            let (sr, cr) = rot.sin_cos();
                            // Convert polar angles to eccentric anomaly `t = atan2(sin(phi), ratio * cos(phi))`
                            // so endpoints match exact polar rays while uniform steps in `t` concentrate
                            // vertices around high-curvature major-axis tips on eccentric ellipses.
                            let t_start = start_polar.sin().atan2(ratio * start_polar.cos());
                            let t_sweep = if sweep_polar.abs() >= TAU - 1.0e-12 {
                                if sweep_polar >= 0.0 {
                                    TAU
                                } else {
                                    -TAU
                                }
                            } else {
                                let end_polar = start_polar + sweep_polar;
                                let t_end = end_polar.sin().atan2(ratio * end_polar.cos());
                                let mut dt = t_end - t_start;
                                if sweep_polar > 0.0 {
                                    if dt <= 0.0 {
                                        dt += TAU;
                                    }
                                    if dt > TAU {
                                        dt -= TAU;
                                    }
                                } else {
                                    if dt >= 0.0 {
                                        dt -= TAU;
                                    }
                                    if dt < -TAU {
                                        dt += TAU;
                                    }
                                }
                                dt
                            };
                            let steps =
                                ((t_sweep.abs() / (TAU / 48.0)).ceil() as usize).clamp(4, 64);
                            for i in 0..=steps {
                                let t = t_start + t_sweep * (i as f64) / (steps as f64);
                                let lx = a_len * t.cos();
                                let ly = b_len * t.sin();
                                out.push(CadPolylineVertex {
                                    x: self.p10[0] + lx * cr - ly * sr,
                                    y: self.p10[1] + lx * sr + ly * cr,
                                    bulge: 0.0,
                                });
                            }
                        }
                    }
                }
            }
            4 => {
                for p in &self.spline_pts {
                    out.push(CadPolylineVertex {
                        x: p[0],
                        y: p[1],
                        bulge: 0.0,
                    });
                }
            }
            _ => {}
        }
        self.edge_type = 0;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ProxyParsePhase {
    #[default]
    BeforeSubclass,
    Header,
    ProxyGraphics,
    EntityBits,
    LinkedHandles,
    FinishedHandles,
}

#[derive(Default)]
struct RawEntityAcc {
    kind_name: String,
    common: CadEntityCommon,
    aci_color: i16,
    true_color_rgb: Option<u32>,
    // Common coordinate & scalar slots
    p10: [f64; 3],
    p11: [f64; 3],
    p12: [f64; 3],
    p13: [f64; 3],
    p14: [f64; 2],
    p16: [f64; 3],
    p17: [f64; 3],
    has_p11: bool,
    has_p13: bool,
    has_p16: bool,
    d38: f64,
    d40: f64,
    d41: Option<f64>,
    d42: Option<f64>,
    d43: Option<f64>,
    d44: f64,
    d45: f64,
    d50: f64,
    d51: f64,
    d54: f64,
    i68: i16,
    i69: i16,
    i70: i64,
    i71: i64,
    i72: i64,
    i73: i64,
    i74: Option<i64>,
    i90: i64,
    has_i68: bool,
    has_i90: bool,
    has_attribs_follow: bool,
    in_acad_xdictionary: bool,
    ext_dict_handle: Option<u64>,
    subclass: String,
    str1: String,
    str2: String,
    str3_parts: String,
    str7: String,
    // Polyline / Hatch / Spline / Wipeout / Viewport / Leader collections
    poly_verts: Vec<CadPolylineVertex>,
    poly_vert_widths: Vec<[f64; 2]>,
    leader_pts: Vec<[f64; 3]>,
    cur_vx: Option<f64>,
    cur_vy: Option<f64>,
    cur_bulge: f64,
    cur_start_width: Option<f64>,
    cur_end_width: Option<f64>,
    knots: Vec<f64>,
    ctrl_pts: Vec<[f64; 4]>,
    spline_weights: Vec<f64>,
    fit_pts: Vec<[f64; 3]>,
    wipeout_verts: Vec<[f64; 2]>,
    cur_wx: Option<f64>,
    frozen_layers: Vec<String>,
    clip_handle: Option<u64>,
    // IMAGE entity fields
    image_clipping: bool,
    image_clip_inverted: bool,
    image_fade: u8,
    // OLE2FRAME binary chunks (group 310)
    ole_data: Vec<u8>,
    ole_data_overflow: bool,
    // ACAD_PROXY_ENTITY strict section-gated state machine
    proxy_phase: ProxyParsePhase,
    proxy_class_id: i32,
    proxy_version_code: u16,
    proxy_original_data_format: u8,
    proxy_graphics: Vec<u8>,
    proxy_graphics_overflow: bool,
    proxy_entity_bits: Vec<u8>,
    proxy_entity_bits_overflow: bool,
    proxy_num_entity_bits: u32,
    proxy_linked_handles: Vec<u64>,
    // Structured HATCH loop & pattern defline parser state (polyline vs edge paths + 93/78 counts)
    hatch_loops: Vec<CadHatchLoop>,
    hatch_in_loop: bool,
    hatch_loop_is_poly: bool,
    hatch_loop_closed: bool,
    hatch_loop_flags: i32,
    hatch_expected_items: Option<usize>,
    hatch_poly_count: usize,
    hatch_edge_count: usize,
    hatch_cur_verts: Vec<CadPolylineVertex>,
    hatch_cur_edges: Vec<Vec<CadPolylineVertex>>,
    hatch_edge: HatchEdgeAcc,
    hatch_def_lines: Vec<CadHatchDefLine>,
    hatch_in_deflines: bool,
    hatch_expected_deflines: Option<usize>,
    hatch_cur_defline: Option<CadHatchDefLine>,
    hatch_style: u8,
    hatch_pattern_type: u8,
    hatch_double: bool,
    hatch_pattern_angle_deg: f64,
}

/// Tessellates a closed `LWPOLYLINE` clip boundary honoring per-vertex bulges (`tan(theta/4)`).
fn tessellate_clip_polyline(verts: &[CadPolylineVertex]) -> Vec<[f64; 2]> {
    const MAX_CLIP_VERTS: usize = 4096;
    if verts.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(verts.len());
    let n = verts.len();
    for i in 0..n {
        if out.len() >= MAX_CLIP_VERTS {
            break;
        }
        let a = verts[i];
        let b = verts[(i + 1) % n];
        out.push([a.x, a.y]);
        if a.bulge.is_finite() && a.bulge.abs() > 1.0e-5 {
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let chord = (dx * dx + dy * dy).sqrt();
            if chord > 1.0e-9 {
                let theta = 4.0 * a.bulge.atan();
                let half_sin = (theta * 0.5).sin();
                if half_sin.abs() > 1.0e-9 {
                    let radius = (chord * 0.5 / half_sin).abs();
                    let mid_x = 0.5 * (a.x + b.x);
                    let mid_y = 0.5 * (a.y + b.y);
                    let sag = chord * 0.5 / (theta * 0.5).tan();
                    let cx = mid_x + (-dy / chord) * sag;
                    let cy = mid_y + (dx / chord) * sag;
                    let start_a = (a.y - cy).atan2(a.x - cx);
                    let steps = ((theta.abs() / (TAU / 32.0)).ceil() as usize).clamp(4, 64);
                    for k in 1..steps {
                        if out.len() >= MAX_CLIP_VERTS {
                            break;
                        }
                        let ang = start_a + theta * (k as f64) / (steps as f64);
                        out.push([cx + radius * ang.cos(), cy + radius * ang.sin()]);
                    }
                }
            }
        }
    }
    out
}

impl RawEntityAcc {
    fn new(kind_name: String) -> Self {
        Self {
            kind_name,
            common: CadEntityCommon::default(),
            aci_color: 256,
            i68: 1,
            i69: 2,
            hatch_pattern_type: 1,
            ..Self::default()
        }
    }

    fn in_acad_table_body(&self) -> bool {
        self.kind_name == "ACAD_TABLE" && self.subclass.eq_ignore_ascii_case("AcDbTable")
    }

    fn flush_poly_vertex(&mut self) {
        if let (Some(x), Some(y)) = (self.cur_vx.take(), self.cur_vy.take()) {
            let v = CadPolylineVertex {
                x,
                y,
                bulge: self.cur_bulge,
            };
            if self.kind_name == "HATCH" && self.hatch_in_loop && self.hatch_loop_is_poly {
                if self
                    .hatch_expected_items
                    .is_none_or(|max| self.hatch_poly_count < max)
                {
                    self.hatch_cur_verts.push(v);
                    self.hatch_poly_count += 1;
                }
            } else {
                self.poly_verts.push(v);
                self.poly_vert_widths.push([
                    self.cur_start_width.unwrap_or(0.0),
                    self.cur_end_width.unwrap_or(0.0),
                ]);
            }
            self.cur_bulge = 0.0;
            self.cur_start_width = None;
            self.cur_end_width = None;
        }
    }

    fn flush_hatch_edge(&mut self) {
        let mut edge_pts = Vec::new();
        self.hatch_edge.flush_into(&mut edge_pts);
        if !edge_pts.is_empty() {
            self.hatch_cur_edges.push(edge_pts);
        }
    }

    fn flush_hatch_defline(&mut self) {
        if let Some(dl) = self.hatch_cur_defline.take() {
            self.hatch_def_lines.push(dl);
        }
    }

    fn flush_hatch_loop(&mut self) {
        if self.hatch_loop_is_poly {
            self.flush_poly_vertex();
            let vertices = core::mem::take(&mut self.hatch_cur_verts);
            if !vertices.is_empty() {
                self.hatch_loops.push(CadHatchLoop {
                    closed: self.hatch_loop_closed,
                    vertices,
                });
            }
        } else {
            self.flush_hatch_edge();
            let cycles = chain_hatch_loop_multi_cycles(
                core::mem::take(&mut self.hatch_cur_edges),
                self.hatch_loop_flags,
            );
            for vertices in cycles {
                if !vertices.is_empty() {
                    self.hatch_loops.push(CadHatchLoop {
                        closed: self.hatch_loop_closed,
                        vertices,
                    });
                }
            }
        }
        self.hatch_in_loop = false;
        self.hatch_loop_flags = 0;
        self.hatch_expected_items = None;
        self.hatch_poly_count = 0;
        self.hatch_edge_count = 0;
    }

    fn feed(&mut self, tok: &DxfToken<'_>, enc: &'static Encoding, ctx: &DxfEntityContext<'_>) {
        let code = tok.code();

        if self.kind_name == "OLE2FRAME" && code == 310 {
            if !self.ole_data_overflow {
                let chunk = tok.decode_binary_chunk(ctx.is_binary);
                if self.ole_data.len().saturating_add(chunk.len())
                    <= crate::ole::MAX_OLE2_ENTITY_BYTES
                {
                    self.ole_data.extend_from_slice(&chunk);
                } else {
                    self.ole_data_overflow = true;
                    self.ole_data.clear();
                }
            }
            return;
        }

        // Dedicated ACAD_PROXY_ENTITY strict section-gated state machine:
        //   - Before `100: AcDbProxyEntity`: `330` goes ONLY to `common.owner_handle`.
        //   - After `100: AcDbProxyEntity`: parse 91/95/70, `92|160` + `310*` -> proxy_graphics,
        //     `93|161` + `310*` -> entity_bits + num_entity_bits, and STRICTLY AFTER `93|161`
        //     collect `330..=360` -> linked_handles (preserving `0`) until `94: 0`.
        if self.kind_name == "ACAD_PROXY_ENTITY" {
            if code == 100 {
                let sc = tok.as_str(enc).trim().to_string();
                if sc.eq_ignore_ascii_case("AcDbProxyEntity") {
                    self.proxy_phase = ProxyParsePhase::Header;
                }
                self.subclass = sc;
                return;
            }
            if self.proxy_phase != ProxyParsePhase::BeforeSubclass {
                const MAX_PROXY_BYTES: usize = 4 * 1024 * 1024;
                match code {
                    // AutoCAD DXF may emit 95 and 70 AFTER `94: 0`; accept 91/95/70 in any
                    // AcDbProxyEntity phase.
                    91 => {
                        if let Some(v) = tok.as_i64() {
                            self.proxy_class_id = v.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                        }
                        return;
                    }
                    95 => {
                        // Group 95 packs `(maint_version << 16) | dwg_version` or
                        // `(maint_version << 8) | dwg_version` (e.g. `0x0117` -> R2000 `23`).
                        if let Some(v) = tok.as_i64() {
                            let low16 = ((v as u64) & 0xFFFF) as u16;
                            self.proxy_version_code =
                                if low16 <= 255 { low16 } else { low16 & 0x00FF };
                        }
                        return;
                    }
                    70 => {
                        if let Some(v) = tok.as_i64() {
                            self.proxy_original_data_format = if v != 0 { 1 } else { 0 };
                        }
                        return;
                    }
                    92 | 160
                        if matches!(
                            self.proxy_phase,
                            ProxyParsePhase::Header | ProxyParsePhase::ProxyGraphics
                        ) =>
                    {
                        self.proxy_phase = ProxyParsePhase::ProxyGraphics;
                        return;
                    }
                    93 | 161
                        if matches!(
                            self.proxy_phase,
                            ProxyParsePhase::Header
                                | ProxyParsePhase::ProxyGraphics
                                | ProxyParsePhase::EntityBits
                        ) =>
                    {
                        if let Some(v) = tok.as_i64() {
                            self.proxy_num_entity_bits = v.clamp(0, u32::MAX as i64) as u32;
                        }
                        self.proxy_phase = ProxyParsePhase::EntityBits;
                        return;
                    }
                    310 => {
                        let chunk = tok.decode_binary_chunk(ctx.is_binary);
                        match self.proxy_phase {
                            ProxyParsePhase::ProxyGraphics if !self.proxy_graphics_overflow => {
                                if self.proxy_graphics.len().saturating_add(chunk.len())
                                    <= MAX_PROXY_BYTES
                                {
                                    self.proxy_graphics.extend_from_slice(&chunk);
                                } else {
                                    self.proxy_graphics_overflow = true;
                                    self.proxy_graphics.clear();
                                }
                            }
                            ProxyParsePhase::EntityBits if !self.proxy_entity_bits_overflow => {
                                if self.proxy_entity_bits.len().saturating_add(chunk.len())
                                    <= MAX_PROXY_BYTES
                                {
                                    self.proxy_entity_bits.extend_from_slice(&chunk);
                                } else {
                                    self.proxy_entity_bits_overflow = true;
                                    self.proxy_entity_bits.clear();
                                    self.proxy_num_entity_bits = 0;
                                }
                            }
                            _ => {}
                        }
                        return;
                    }
                    330 | 340 | 350 | 360 => {
                        if matches!(
                            self.proxy_phase,
                            ProxyParsePhase::EntityBits | ProxyParsePhase::LinkedHandles
                        ) {
                            self.proxy_phase = ProxyParsePhase::LinkedHandles;
                            if self.proxy_linked_handles.len() < 65_536 {
                                self.proxy_linked_handles
                                    .push(tok.as_hex_u64().unwrap_or(0));
                            }
                        }
                        return;
                    }
                    94 => {
                        if matches!(
                            self.proxy_phase,
                            ProxyParsePhase::EntityBits | ProxyParsePhase::LinkedHandles
                        ) {
                            self.proxy_phase = ProxyParsePhase::FinishedHandles;
                        }
                        return;
                    }
                    // Ignore any trailing subclass metadata inside AcDbProxyEntity so it never mutates AcDbEntity fields.
                    _ => return,
                }
            }
        }

        // Dedicated HATCH boundary loop state machine so seed points (after 98/75/76) and arc
        // centers are never misinterpreted as polyline vertices.
        if self.kind_name == "HATCH" && self.hatch_in_loop {
            match code {
                92 => {
                    self.flush_hatch_loop();
                    if let Some(flag) = tok.as_i64() {
                        self.hatch_in_loop = true;
                        self.hatch_loop_is_poly = (flag & 2) != 0;
                        self.hatch_loop_closed = true;
                        self.hatch_loop_flags = flag.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                        self.hatch_edge.edge_type = 0;
                    }
                    return;
                }
                75 | 76 | 97 | 98 | 78 | 52 | 41 => {
                    self.flush_hatch_loop();
                    // Fall through for non-loop HATCH header/trailer fields.
                }
                93 => {
                    if let Some(n) = tok.as_i64() {
                        self.hatch_expected_items = Some(n.clamp(0, 100_000) as usize);
                    }
                    return;
                }
                72 if !self.hatch_loop_is_poly => {
                    self.flush_hatch_edge();
                    if let Some(et) = tok.as_i64() {
                        if self
                            .hatch_expected_items
                            .is_none_or(|max| self.hatch_edge_count < max)
                        {
                            self.hatch_edge.reset(et);
                            self.hatch_edge_count += 1;
                        }
                    }
                    return;
                }
                73 => {
                    if self.hatch_loop_is_poly {
                        if let Some(v) = tok.as_i64() {
                            self.hatch_loop_closed = v != 0;
                        }
                    } else if let Some(v) = tok.as_i64() {
                        self.hatch_edge.ccw = v != 0;
                    }
                    return;
                }
                10 => {
                    if let Some(v) = tok.as_f64() {
                        if self.hatch_loop_is_poly {
                            self.flush_poly_vertex();
                            self.cur_vx = Some(v);
                        } else if self.hatch_edge.edge_type == 4 {
                            self.hatch_edge.cur_sx = Some(v);
                        } else {
                            self.hatch_edge.p10[0] = v;
                            self.hatch_edge.has_p10 = true;
                        }
                    }
                    return;
                }
                20 => {
                    if let Some(v) = tok.as_f64() {
                        if self.hatch_loop_is_poly {
                            self.cur_vy = Some(v);
                        } else if self.hatch_edge.edge_type == 4 {
                            if let Some(sx) = self.hatch_edge.cur_sx.take() {
                                self.hatch_edge.spline_pts.push([sx, v]);
                            }
                        } else {
                            self.hatch_edge.p10[1] = v;
                        }
                    }
                    return;
                }
                11 if !self.hatch_loop_is_poly => {
                    if let Some(v) = tok.as_f64() {
                        self.hatch_edge.p11[0] = v;
                        self.hatch_edge.has_p11 = true;
                    }
                    return;
                }
                21 if !self.hatch_loop_is_poly => {
                    if let Some(v) = tok.as_f64() {
                        self.hatch_edge.p11[1] = v;
                    }
                    return;
                }
                40 if !self.hatch_loop_is_poly => {
                    if let Some(v) = tok.as_f64() {
                        self.hatch_edge.d40 = v;
                    }
                    return;
                }
                42 if self.hatch_loop_is_poly => {
                    if let Some(v) = tok.as_f64() {
                        self.cur_bulge = v;
                    }
                    return;
                }
                50 if !self.hatch_loop_is_poly => {
                    if let Some(v) = tok.as_f64() {
                        self.hatch_edge.d50 = v;
                    }
                    return;
                }
                51 if !self.hatch_loop_is_poly => {
                    if let Some(v) = tok.as_f64() {
                        self.hatch_edge.d51 = v;
                    }
                    return;
                }
                _ => {
                    // Ignore auxiliary boundary tags (e.g. 72 has_bulge for polyline, 330 source handles).
                    if matches!(code, 72 | 330 | 94 | 95 | 96) {
                        return;
                    }
                }
            }
        }

        // Dedicated HATCH embedded pattern definition line state machine (`78` -> `53/43/44/45/46/79/49`).
        if self.kind_name == "HATCH" && self.hatch_in_deflines {
            match code {
                53 => {
                    self.flush_hatch_defline();
                    let under_cap = self
                        .hatch_expected_deflines
                        .is_none_or(|max| self.hatch_def_lines.len() < max);
                    if under_cap {
                        if let Some(deg) = tok.as_f64() {
                            self.hatch_cur_defline = Some(CadHatchDefLine {
                                angle_rad: deg.to_radians(),
                                base_pt: [0.0, 0.0],
                                offset: [0.0, 0.0],
                                dashes: Vec::new(),
                            });
                        }
                    }
                    return;
                }
                43 => {
                    if let (Some(dl), Some(v)) = (self.hatch_cur_defline.as_mut(), tok.as_f64()) {
                        dl.base_pt[0] = v;
                    }
                    return;
                }
                44 => {
                    if let (Some(dl), Some(v)) = (self.hatch_cur_defline.as_mut(), tok.as_f64()) {
                        dl.base_pt[1] = v;
                    }
                    return;
                }
                45 => {
                    if let (Some(dl), Some(v)) = (self.hatch_cur_defline.as_mut(), tok.as_f64()) {
                        dl.offset[0] = v;
                    }
                    return;
                }
                46 => {
                    if let (Some(dl), Some(v)) = (self.hatch_cur_defline.as_mut(), tok.as_f64()) {
                        dl.offset[1] = v;
                    }
                    return;
                }
                79 => {
                    return;
                }
                49 => {
                    if let (Some(dl), Some(v)) = (self.hatch_cur_defline.as_mut(), tok.as_f64()) {
                        if dl.dashes.len() < 64 {
                            dl.dashes.push(v);
                        }
                    }
                    return;
                }
                _ => {
                    self.flush_hatch_defline();
                    self.hatch_in_deflines = false;
                }
            }
        }

        if self.kind_name == "HATCH" && code == 78 {
            self.flush_hatch_defline();
            if let Some(n) = tok.as_i64() {
                self.hatch_expected_deflines = Some(n.clamp(0, 256) as usize);
                self.hatch_in_deflines = n > 0;
            }
            return;
        }

        match code {
            5 => {
                if let Some(h) = tok.as_hex_u64() {
                    self.common.handle = h;
                }
            }
            6 => self.common.linetype = tok.as_str(enc).trim().to_string(),
            8 => self.common.layer = tok.as_str(enc).trim().to_string(),
            48 => {
                if let Some(v) = tok.as_f64() {
                    if v > 0.0 {
                        self.common.ltscale = v;
                    }
                }
            }
            60 => {
                if let Some(v) = tok.as_i64() {
                    self.common.invisible = v != 0;
                }
            }
            62 => {
                if let Some(v) = tok.as_i64() {
                    self.aci_color = v.clamp(i16::MIN as i64, i16::MAX as i64) as i16;
                }
            }
            67 => {
                if let Some(v) = tok.as_i64() {
                    self.common.in_paper_space = v != 0;
                }
            }
            330 => {
                self.common.owner_handle = tok.as_hex_u64();
            }
            370 => {
                if let Some(v) = tok.as_i64() {
                    self.common.lineweight = CadLineweight::from_dxf_370(v as i16);
                }
            }
            410 => {
                self.common.layout_name = tok.as_str(enc).trim().to_string();
            }
            420 => {
                if let Some(v) = tok.as_i64() {
                    self.true_color_rgb = Some((v as u32) & 0x00FF_FFFF);
                }
            }
            440 => {
                // DXF group 440: 0x0200_0000 = explicit alpha (low byte), 0x0100_0000 = ByBlock,
                // 0x0000_0000 = ByLayer (opaque default 255).
                if let Some(v) = tok.as_i64() {
                    let raw = v as u32;
                    let kind = raw & 0xFF00_0000;
                    if kind == 0x0200_0000 {
                        self.common.alpha = (raw & 0xFF) as u8;
                        self.common.alpha_by_block = false;
                    } else if kind == 0x0100_0000 {
                        self.common.alpha_by_block = true;
                        self.common.alpha = 255;
                    } else {
                        self.common.alpha = 255;
                        self.common.alpha_by_block = false;
                    }
                }
            }
            210 => {
                if let Some(v) = tok.as_f64() {
                    self.common.extrusion[0] = v;
                }
            }
            220 => {
                if let Some(v) = tok.as_f64() {
                    self.common.extrusion[1] = v;
                }
            }
            230 => {
                if let Some(v) = tok.as_f64() {
                    self.common.extrusion[2] = v;
                }
            }
            100 => self.subclass = tok.as_str(enc).trim().to_string(),
            102 => {
                let s = tok.as_ascii_upper();
                if s == "{ACAD_XDICTIONARY" {
                    self.in_acad_xdictionary = true;
                } else if s == "}" {
                    self.in_acad_xdictionary = false;
                }
            }
            360 if self.in_acad_xdictionary => {
                self.ext_dict_handle = tok.as_hex_u64().filter(|&h| h != 0);
            }
            66 => {
                if let Some(v) = tok.as_i64() {
                    self.has_attribs_follow = v != 0;
                }
            }
            1 => self.str1.push_str(&tok.as_str(enc)),
            2 => {
                if !self.in_acad_table_body() {
                    self.str2 = tok.as_str(enc).trim().to_string();
                }
            }
            3 => self.str3_parts.push_str(&tok.as_str(enc)),
            7 => self.str7 = tok.as_str(enc).trim().to_string(),
            10 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "LWPOLYLINE" {
                        self.flush_poly_vertex();
                        self.cur_vx = Some(v);
                    } else if self.kind_name == "LEADER" {
                        self.leader_pts.push([v, 0.0, 0.0]);
                    } else if self.kind_name == "SPLINE" {
                        self.ctrl_pts.push([v, 0.0, 0.0, 1.0]);
                    } else if !self.in_acad_table_body() {
                        self.p10[0] = v;
                    }
                }
            }
            20 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "LWPOLYLINE" {
                        self.cur_vy = Some(v);
                    } else if self.kind_name == "LEADER" {
                        if let Some(last) = self.leader_pts.last_mut() {
                            last[1] = v;
                        }
                    } else if self.kind_name == "SPLINE" {
                        if let Some(last) = self.ctrl_pts.last_mut() {
                            last[1] = v;
                        }
                    } else if !self.in_acad_table_body() {
                        self.p10[1] = v;
                    }
                }
            }
            30 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "LEADER" {
                        if let Some(last) = self.leader_pts.last_mut() {
                            last[2] = v;
                        }
                    } else if self.kind_name == "SPLINE" {
                        if let Some(last) = self.ctrl_pts.last_mut() {
                            last[2] = v;
                        }
                    } else if !self.in_acad_table_body() {
                        self.p10[2] = v;
                    }
                }
            }
            11 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "SPLINE" {
                        self.fit_pts.push([v, 0.0, 0.0]);
                    } else {
                        self.p11[0] = v;
                        self.has_p11 = true;
                    }
                }
            }
            21 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "SPLINE" {
                        if let Some(last) = self.fit_pts.last_mut() {
                            last[1] = v;
                        }
                    } else {
                        self.p11[1] = v;
                        self.has_p11 = true;
                    }
                }
            }
            31 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "SPLINE" {
                        if let Some(last) = self.fit_pts.last_mut() {
                            last[2] = v;
                        }
                    } else {
                        self.p11[2] = v;
                    }
                }
            }
            12 => {
                if let Some(v) = tok.as_f64() {
                    self.p12[0] = v;
                }
            }
            22 => {
                if let Some(v) = tok.as_f64() {
                    self.p12[1] = v;
                }
            }
            32 => {
                if let Some(v) = tok.as_f64() {
                    self.p12[2] = v;
                }
            }
            13 => {
                if let Some(v) = tok.as_f64() {
                    self.p13[0] = v;
                    self.has_p13 = true;
                }
            }
            23 => {
                if let Some(v) = tok.as_f64() {
                    self.p13[1] = v;
                    self.has_p13 = true;
                }
            }
            33 => {
                if let Some(v) = tok.as_f64() {
                    self.p13[2] = v;
                }
            }
            14 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "WIPEOUT" || self.kind_name == "IMAGE" {
                        self.cur_wx = Some(v);
                    } else {
                        self.p14[0] = v;
                    }
                }
            }
            24 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "WIPEOUT" || self.kind_name == "IMAGE" {
                        if let Some(wx) = self.cur_wx.take() {
                            self.wipeout_verts.push([wx, v]);
                        }
                    } else {
                        self.p14[1] = v;
                    }
                }
            }
            16 => {
                if let Some(v) = tok.as_f64() {
                    self.p16[0] = v;
                    self.has_p16 = true;
                }
            }
            26 => {
                if let Some(v) = tok.as_f64() {
                    self.p16[1] = v;
                    self.has_p16 = true;
                }
            }
            36 => {
                if let Some(v) = tok.as_f64() {
                    self.p16[2] = v;
                    self.has_p16 = true;
                }
            }
            17 => {
                if let Some(v) = tok.as_f64() {
                    self.p17[0] = v;
                }
            }
            27 => {
                if let Some(v) = tok.as_f64() {
                    self.p17[1] = v;
                }
            }
            37 => {
                if let Some(v) = tok.as_f64() {
                    self.p17[2] = v;
                }
            }
            38 => {
                if let Some(v) = tok.as_f64() {
                    self.d38 = v;
                }
            }
            40 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "SPLINE" {
                        self.knots.push(v);
                    } else if self.kind_name == "LWPOLYLINE" || self.kind_name == "VERTEX" {
                        self.cur_start_width = Some(v.max(0.0));
                    } else {
                        self.d40 = v;
                    }
                }
            }
            41 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "SPLINE" {
                        self.spline_weights.push(v);
                    } else if self.kind_name == "LWPOLYLINE" || self.kind_name == "VERTEX" {
                        self.cur_end_width = Some(v.max(0.0));
                    } else if !self.in_acad_table_body() {
                        self.d41 = Some(v);
                    }
                }
            }
            42 => {
                if let Some(v) = tok.as_f64() {
                    if self.kind_name == "LWPOLYLINE" || self.kind_name == "VERTEX" {
                        self.cur_bulge = v;
                    } else if !self.in_acad_table_body() {
                        self.d42 = Some(v);
                    }
                }
            }
            43 => {
                if let Some(v) = tok.as_f64() {
                    if !self.in_acad_table_body() {
                        self.d43 = Some(v);
                    }
                }
            }
            44 => {
                if let Some(v) = tok.as_f64() {
                    self.d44 = v;
                }
            }
            45 => {
                if let Some(v) = tok.as_f64() {
                    self.d45 = v;
                }
            }
            50 => {
                if let Some(v) = tok.as_f64() {
                    if !self.in_acad_table_body() {
                        self.d50 = v;
                    }
                }
            }
            51 => {
                if let Some(v) = tok.as_f64() {
                    self.d51 = v;
                }
            }
            54 => {
                if let Some(v) = tok.as_f64() {
                    self.d54 = v;
                }
            }
            52 if self.kind_name == "HATCH" => {
                if let Some(v) = tok.as_f64() {
                    self.hatch_pattern_angle_deg = v;
                }
            }
            75 if self.kind_name == "HATCH" => {
                if let Some(v) = tok.as_i64() {
                    self.hatch_style = match v {
                        1 => 1,
                        2 => 2,
                        _ => 0,
                    };
                }
            }
            76 if self.kind_name == "HATCH" => {
                if let Some(v) = tok.as_i64() {
                    self.hatch_pattern_type = v.clamp(0, 2) as u8;
                }
            }
            77 if self.kind_name == "HATCH" => {
                if let Some(v) = tok.as_i64() {
                    self.hatch_double = v != 0;
                }
            }
            68 => {
                if let Some(v) = tok.as_i64() {
                    self.i68 = v.clamp(i16::MIN as i64, i16::MAX as i64) as i16;
                    self.has_i68 = true;
                }
            }
            69 => {
                if let Some(v) = tok.as_i64() {
                    self.i69 = v.clamp(i16::MIN as i64, i16::MAX as i64) as i16;
                }
            }
            70 => {
                if let Some(v) = tok.as_i64() {
                    self.i70 = v;
                }
            }
            71 => {
                if let Some(v) = tok.as_i64() {
                    self.i71 = v;
                }
            }
            72 => {
                if let Some(v) = tok.as_i64() {
                    self.i72 = v;
                }
            }
            73 => {
                if self.kind_name != "ATTRIB" {
                    if let Some(v) = tok.as_i64() {
                        self.i73 = v;
                    }
                }
            }
            74 if self.kind_name == "ATTRIB" => {
                if let Some(v) = tok.as_i64() {
                    self.i73 = v;
                }
            }
            74 if self.kind_name == "VIEWPORT" => {
                if let Some(v) = tok.as_i64() {
                    self.i74 = Some(v);
                }
            }
            90 => {
                if let Some(v) = tok.as_i64() {
                    self.i90 = v;
                    self.has_i90 = true;
                }
            }
            92 if self.kind_name == "HATCH" => {
                self.flush_hatch_loop();
                if let Some(flag) = tok.as_i64() {
                    self.hatch_in_loop = true;
                    self.hatch_loop_is_poly = (flag & 2) != 0;
                    self.hatch_loop_closed = true;
                    self.hatch_loop_flags = flag.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                    self.hatch_edge.edge_type = 0;
                }
            }
            331 | 341 if self.kind_name == "VIEWPORT" => {
                let s = tok.as_str(enc).trim().to_string();
                if !s.is_empty() {
                    if code == 331 && s.chars().all(|c| c.is_ascii_hexdigit()) {
                        self.frozen_layers.push(format!("#HANDLE:{s}"));
                    } else {
                        self.frozen_layers.push(s);
                    }
                }
            }
            280 if self.kind_name == "IMAGE" => {
                if let Some(v) = tok.as_i64() {
                    self.image_clipping = v != 0;
                }
            }
            283 if self.kind_name == "IMAGE" => {
                if let Some(v) = tok.as_i64() {
                    self.image_fade = v.clamp(0, 100) as u8;
                }
            }
            290 if self.kind_name == "IMAGE" => {
                if let Some(v) = tok.as_i64() {
                    self.image_clip_inverted = v != 0;
                }
            }
            340 if self.kind_name == "VIEWPORT" || self.kind_name == "IMAGE" => {
                self.clip_handle = tok.as_hex_u64();
            }
            _ => {}
        }
    }

    fn finish(
        mut self,
        ctx: &DxfEntityContext<'_>,
        sidecar: &mut DxfEntitySidecar,
    ) -> Option<CadEntity> {
        self.common.color = CadColor::from_cad_values(self.aci_color, self.true_color_rgb);
        let handle = self.common.handle;

        let kind = match self.kind_name.as_str() {
            "LINE" => CadEntityKind::Line {
                start: self.p10,
                end: self.p11,
            },
            "LWPOLYLINE" => {
                self.flush_poly_vertex();
                if self.poly_verts.is_empty() {
                    return None;
                }
                if handle != 0 {
                    let poly = tessellate_clip_polyline(&self.poly_verts);
                    sidecar.entity_clip_polys.insert(handle, poly);
                }
                if self
                    .poly_vert_widths
                    .iter()
                    .any(|w| w[0] > 0.0 || w[1] > 0.0)
                {
                    if self.common.handle == 0 {
                        self.common.handle = sidecar.alloc_synthetic_handle();
                    }
                    sidecar
                        .polyline_vertex_widths
                        .insert(self.common.handle, self.poly_vert_widths);
                }
                let (closed, plinegen) = CadDocument::decode_dxf_lwpolyline_flags(self.i70 as u16);
                CadEntityKind::LwPolyline {
                    closed,
                    plinegen,
                    elevation: self.d38,
                    const_width: self.d43.unwrap_or(0.0),
                    vertices: self.poly_verts,
                }
            }
            "CIRCLE" => {
                if handle != 0 && self.d40 > 0.0 {
                    let mut poly = Vec::with_capacity(32);
                    for i in 0..32 {
                        let a = TAU * (i as f64) / 32.0;
                        poly.push([
                            self.p10[0] + self.d40 * a.cos(),
                            self.p10[1] + self.d40 * a.sin(),
                        ]);
                    }
                    sidecar.entity_clip_polys.insert(handle, poly);
                }
                CadEntityKind::Circle {
                    center: self.p10,
                    radius: self.d40.abs(),
                }
            }
            "ARC" => CadEntityKind::Arc {
                center: self.p10,
                radius: self.d40.abs(),
                start_angle_rad: self.d50.to_radians(),
                end_angle_rad: self.d51.to_radians(),
            },
            "ELLIPSE" => CadEntityKind::Ellipse {
                center: self.p10,
                major_axis: self.p11,
                axis_ratio: if self.d40 > 0.0 { self.d40 } else { 1.0 },
                start_param: self.d41.unwrap_or(0.0),
                end_param: self.d42.filter(|&v| v != 0.0).unwrap_or(TAU),
            },
            "SPLINE" => {
                // Apply group `41` weights by index regardless of whether they appeared before or after `10`.
                for (pt, &w) in self.ctrl_pts.iter_mut().zip(self.spline_weights.iter()) {
                    if w.is_finite() && w > 0.0 {
                        pt[3] = w;
                    }
                }
                CadEntityKind::Spline {
                    degree: self.i71.clamp(1, 10) as u16,
                    closed: (self.i70 & 1) != 0,
                    knots: self.knots,
                    control_points: self.ctrl_pts,
                    fit_points: self.fit_pts,
                }
            }
            "TEXT" => CadEntityKind::Text {
                ins_pt: self.p10,
                align_pt: [self.p11[0], self.p11[1]],
                height: if self.d40.is_finite() && self.d40 > 0.0 {
                    self.d40.max(crate::ir::MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT)
                } else {
                    0.0
                },
                rotation_rad: self.d50.to_radians(),
                width_factor: self.d41.filter(|&v| v > 0.0).unwrap_or(1.0),
                oblique_rad: self.d51.to_radians(),
                horiz_align: self.i72.clamp(0, 5) as u16,
                vert_align: self.i73.clamp(0, 3) as u16,
                style: if self.str7.is_empty() {
                    "Standard".to_string()
                } else {
                    self.str7
                },
                raw_text: self.str1,
            },
            "ATTRIB" => {
                let suppressed = match ctx.attmode {
                    0 => true,
                    1 => (self.i70 & 1) != 0,
                    _ => false,
                };
                if suppressed || self.str1.is_empty() {
                    return None;
                }
                CadEntityKind::Text {
                    ins_pt: self.p10,
                    align_pt: [self.p11[0], self.p11[1]],
                    height: if self.d40.is_finite() && self.d40 > 0.0 {
                        self.d40.max(crate::ir::MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT)
                    } else {
                        0.0
                    },
                    rotation_rad: self.d50.to_radians(),
                    width_factor: self.d41.filter(|&v| v > 0.0).unwrap_or(1.0),
                    oblique_rad: self.d51.to_radians(),
                    horiz_align: self.i72.clamp(0, 5) as u16,
                    vert_align: self.i73.clamp(0, 3) as u16,
                    style: if self.str7.is_empty() {
                        "Standard".to_string()
                    } else {
                        self.str7
                    },
                    raw_text: self.str1,
                }
            }
            "MTEXT" => {
                // Concatenate DXF group `3` chunks followed by final group `1`.
                let mut full_text = self.str3_parts;
                full_text.push_str(&self.str1);
                let x_axis_dir = if self.has_p11 {
                    self.p11
                } else {
                    let rad = self.d50.to_radians();
                    [rad.cos(), rad.sin(), 0.0]
                };
                let ls_style: u16 = if self.i73 == 2 { 2 } else { 1 };
                let ls_factor = if self.d44.is_finite() && self.d44 > 0.0 {
                    self.d44.clamp(0.25, 4.0)
                } else {
                    1.0
                };
                if ls_style != 1 || (ls_factor - 1.0).abs() > 1.0e-6 {
                    if self.common.handle == 0 {
                        self.common.handle = sidecar.alloc_synthetic_handle();
                    }
                    sidecar.mtext_line_spacing.insert(
                        self.common.handle,
                        crate::ir::CadMTextLineSpacing {
                            style: ls_style,
                            factor: ls_factor,
                        },
                    );
                }
                CadEntityKind::MText {
                    ins_pt: self.p10,
                    x_axis_dir,
                    height: if self.d40.is_finite() && self.d40 > 0.0 {
                        self.d40.max(crate::ir::MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT)
                    } else {
                        0.0
                    },
                    rect_width: self.d41.unwrap_or(0.0).max(0.0),
                    attachment: self.i71.clamp(1, 9) as u16,
                    style: if self.str7.is_empty() {
                        "Standard".to_string()
                    } else {
                        self.str7
                    },
                    raw_text: full_text,
                }
            }
            "INSERT" => {
                if self.common.handle == 0 {
                    self.common.handle = sidecar.alloc_synthetic_handle();
                }
                if let Some(xd) = self.ext_dict_handle {
                    sidecar.insert_ext_dicts.insert(self.common.handle, xd);
                }
                CadEntityKind::Insert {
                    block_name: self.str2,
                    ins_pt: self.p10,
                    scale: [
                        self.d41.unwrap_or(1.0),
                        self.d42.unwrap_or(1.0),
                        self.d43.unwrap_or(1.0),
                    ],
                    rotation_rad: self.d50.to_radians(),
                    num_cols: self.i70.clamp(1, 1000) as u16,
                    num_rows: self.i71.clamp(1, 1000) as u16,
                    col_spacing: self.d44,
                    row_spacing: self.d45,
                    attribs: Vec::new(),
                }
            }
            "SOLID" | "TRACE" => {
                let c3 = [self.p12[0], self.p12[1]];
                let c4 = if self.has_p13 {
                    [self.p13[0], self.p13[1]]
                } else {
                    c3
                };
                CadEntityKind::Solid {
                    elevation: self.p10[2],
                    corners: [
                        [self.p10[0], self.p10[1]],
                        [self.p11[0], self.p11[1]],
                        c3,
                        c4,
                    ],
                }
            }
            "HATCH" => {
                self.flush_hatch_loop();
                self.flush_hatch_defline();
                let is_solid = self.i70 != 0;
                let pat_angle_rad = self.hatch_pattern_angle_deg.to_radians();
                let pat_scale = self.d41.unwrap_or(1.0);
                finalize_user_defined_hatch_deflines(
                    is_solid,
                    self.hatch_pattern_type,
                    self.hatch_double,
                    pat_angle_rad,
                    self.d41.unwrap_or(0.0),
                    &mut self.hatch_def_lines,
                );
                if !is_solid && self.hatch_def_lines.is_empty() {
                    self.common.hatch_pattern_transform = Some((pat_scale, pat_angle_rad));
                }
                CadEntityKind::Hatch {
                    is_solid,
                    hatch_style: self.hatch_style,
                    elevation: self.p10[2],
                    pattern_name: self.str2,
                    loops: self.hatch_loops,
                    def_lines: self.hatch_def_lines,
                }
            }
            "WIPEOUT" => {
                // Transform canonical clip vertices `[cx, cy]` in `[-0.5, 0.5]` to world coordinates.
                let mut boundary = Vec::new();
                if self.wipeout_verts.len() >= 2 {
                    let verts = if self.i71 == 1 && self.wipeout_verts.len() == 2 {
                        let a = self.wipeout_verts[0];
                        let b = self.wipeout_verts[1];
                        vec![[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]]]
                    } else {
                        self.wipeout_verts
                    };
                    for cv in verts {
                        let ux = cv[0] + 0.5;
                        let vy = 0.5 - cv[1];
                        let wx = self.p10[0] + ux * self.p11[0] + vy * self.p12[0];
                        let wy = self.p10[1] + ux * self.p11[1] + vy * self.p12[1];
                        boundary.push([wx, wy]);
                    }
                }
                CadEntityKind::Wipeout {
                    boundary,
                    elevation: self.p10[2],
                }
            }
            "VIEWPORT" => {
                let mut frozen = self.frozen_layers;
                if let Some(ch) = self.clip_handle {
                    frozen.push(format!("#CLIP:{ch:x}"));
                }
                if self.i69 == 1 {
                    // On AcDbViewport, group 90 bit 0x20 is the authoritative UCSICON visibility
                    // bit; group 74 is "display UCS icon at origin" (only used as fallback when
                    // group 90 is absent in minimal/legacy DXF fixtures).
                    if self.has_i90 {
                        frozen.push(if (self.i90 & 0x20) == 0 {
                            "#UCSICON:0".to_string()
                        } else {
                            "#UCSICON:1".to_string()
                        });
                    } else if let Some(u74) = self.i74 {
                        frozen.push(if (u74 & 1) == 0 {
                            "#UCSICON:0".to_string()
                        } else {
                            "#UCSICON:1".to_string()
                        });
                    }
                }
                let view_dir = if self.has_p16 {
                    self.p16
                } else {
                    [0.0, 0.0, 1.0]
                };
                // Per DXF spec, group 68 == 0 is OFF, -1 is ON (off-screen / beyond $MAXACTVP),
                // and > 0 is ON and active. Bit 0x20000 in status_flags (90) also indicates OFF.
                let active = if self.has_i68 {
                    self.i68 != 0 && (self.i90 & 0x20000) == 0
                } else {
                    (self.i90 & 0x20000) == 0
                };
                let paper_h = self.d41.unwrap_or(0.0).abs();
                CadEntityKind::Viewport(CadViewport {
                    id: self.i69,
                    active,
                    status_flags: self.i90.max(0) as u32,
                    paper_center: [self.p10[0], self.p10[1]],
                    paper_size: [self.d40.abs(), paper_h],
                    model_target: self.p17,
                    view_dir,
                    view_center_dcs: [self.p12[0], self.p12[1]],
                    view_height_dcs: if self.d45 > 0.0 {
                        self.d45
                    } else {
                        paper_h.max(1.0)
                    },
                    // DXF group 51 is in degrees; normalize strictly to radians!
                    view_twist_rad: self.d51.to_radians(),
                    frozen_layers: frozen,
                    clip_polygon: Vec::new(),
                })
            }
            "DIMENSION" => {
                if self.str2.is_empty() {
                    return None;
                }
                let ext = self.common.extrusion;
                if !(ext.iter().all(|v| v.is_finite())
                    && (ext[0].abs() > 1e-12 || ext[1].abs() > 1e-12 || ext[2].abs() > 1e-12))
                {
                    self.common.extrusion = [0.0, 0.0, 1.0];
                }
                let ins_pt = [
                    if self.p12[0].is_finite() {
                        self.p12[0]
                    } else {
                        0.0
                    },
                    if self.p12[1].is_finite() {
                        self.p12[1]
                    } else {
                        0.0
                    },
                    if self.p12[2].is_finite() {
                        self.p12[2]
                    } else {
                        0.0
                    },
                ];
                let rotation_rad = if self.d54.is_finite() {
                    self.d54.to_radians()
                } else {
                    0.0
                };
                // Per DXF AcDbDimension spec, groups 41/42 are line-spacing factor and actual
                // measurement (not block scale); keep uniform [1, 1, 1] scale.
                CadEntityKind::Insert {
                    block_name: self.str2,
                    ins_pt,
                    scale: [1.0, 1.0, 1.0],
                    rotation_rad,
                    num_cols: 1,
                    num_rows: 1,
                    col_spacing: 0.0,
                    row_spacing: 0.0,
                    attribs: Vec::new(),
                }
            }
            "ACAD_TABLE" => {
                if self.str2.is_empty() {
                    return None;
                }
                CadEntityKind::Insert {
                    block_name: self.str2,
                    ins_pt: self.p10,
                    scale: [
                        self.d41.unwrap_or(1.0),
                        self.d42.unwrap_or(1.0),
                        self.d43.unwrap_or(1.0),
                    ],
                    rotation_rad: self.d50.to_radians(),
                    num_cols: 1,
                    num_rows: 1,
                    col_spacing: 0.0,
                    row_spacing: 0.0,
                    attribs: Vec::new(),
                }
            }
            "POINT" => CadEntityKind::Point { pos: self.p10 },
            "ACAD_PROXY_ENTITY" => {
                let dxf_class_name = ctx
                    .classes_by_id
                    .get(&self.proxy_class_id)
                    .cloned()
                    .unwrap_or_default();
                let dwg_version_code = if self.proxy_version_code != 0 {
                    self.proxy_version_code
                } else {
                    ctx.default_dwg_version_code
                };
                let is_std_aec =
                    crate::aec::StandardAecClassKind::from_dxf_name(&dxf_class_name).is_some();
                let (has_string_stream, str_start_bit, str_end_bit) = if dwg_version_code >= 27
                    && (self.proxy_original_data_format == 0 || is_std_aec)
                    && self.proxy_num_entity_bits > 0
                    && !self.proxy_entity_bits.is_empty()
                {
                    locate_r2007_string_stream(
                        &self.proxy_entity_bits,
                        self.proxy_num_entity_bits,
                        true,
                    )
                } else {
                    (false, 0, 0)
                };
                CadEntityKind::CustomProxy(CadCustomEntity {
                    dxf_class_name,
                    dwg_version_code,
                    original_data_format: self.proxy_original_data_format,
                    proxy_graphics: self.proxy_graphics,
                    entity_bits: self.proxy_entity_bits,
                    num_entity_bits: self.proxy_num_entity_bits,
                    has_string_stream,
                    str_start_bit,
                    str_end_bit,
                    linked_handles: self.proxy_linked_handles,
                })
            }
            "IMAGE" => CadEntityKind::RasterImage(CadRasterImage {
                ins_pt: self.p10,
                u_vec: self.p11,
                v_vec: self.p12,
                image_size: [self.p13[0], self.p13[1]],
                imagedef_handle: self.clip_handle.unwrap_or(0),
                display_flags: self.i70.clamp(0, u16::MAX as i64) as u16,
                clipping_enabled: self.image_clipping,
                clip_boundary_type: self.i71.clamp(0, u8::MAX as i64) as u8,
                clip_inverted: self.image_clip_inverted,
                fade: self.image_fade,
                clip_verts: self.wipeout_verts,
            }),
            "OLE2FRAME" => {
                if self.ole_data_overflow || self.ole_data.is_empty() {
                    return None;
                }
                if self.ole_data.len() > sidecar.remaining_ole_bytes {
                    return None;
                }
                sidecar.remaining_ole_bytes -= self.ole_data.len();
                let ent_handle = if self.common.handle != 0 {
                    self.common.handle
                } else {
                    sidecar.alloc_synthetic_handle()
                };
                let fallback_ul_lr = if self.has_p11 {
                    Some((self.p10, self.p11))
                } else {
                    None
                };
                let rasters_before = sidecar.embedded_rasters.len();
                let ole_frame = crate::ole::decode_ole2frame_payload(
                    ent_handle,
                    &self.common,
                    &self.ole_data,
                    fallback_ul_lr,
                    &mut sidecar.embedded_rasters,
                    &mut sidecar.ole_image_defs,
                )?;
                let ole_verts: usize = ole_frame
                    .vector_entities
                    .iter()
                    .map(|e| match &e.kind {
                        CadEntityKind::LwPolyline { vertices, .. } => vertices.len(),
                        CadEntityKind::Hatch { loops, .. } => {
                            loops.iter().map(|l| l.vertices.len()).sum()
                        }
                        CadEntityKind::Line { .. } => 2,
                        _ => 0,
                    })
                    .fold(0usize, usize::saturating_add);
                let new_raster_bytes: usize = sidecar.embedded_rasters[rasters_before..]
                    .iter()
                    .map(|r| r.raw_bytes.len())
                    .fold(0usize, usize::saturating_add);
                if ole_verts > sidecar.remaining_ole_vertices
                    || new_raster_bytes > sidecar.remaining_ole_bytes
                {
                    for r in &sidecar.embedded_rasters[rasters_before..] {
                        sidecar.ole_image_defs.remove(&r.synthetic_imagedef_handle);
                    }
                    sidecar.embedded_rasters.truncate(rasters_before);
                    return None;
                }
                sidecar.remaining_ole_vertices -= ole_verts;
                sidecar.remaining_ole_bytes -= new_raster_bytes;
                CadEntityKind::Ole2Frame(ole_frame)
            }
            _ => return None,
        };

        Some(CadEntity {
            common: self.common,
            kind,
        })
    }
}

struct PendingLegacyPolyline {
    common: CadEntityCommon,
    flag: u16,
    elevation: f64,
    default_widths: [f64; 2],
    vertices: Vec<CadPolylineVertex>,
    widths: Vec<[f64; 2]>,
}

fn parse_entities_starting_with(
    stream: &mut DxfStream<'_>,
    enc: &'static Encoding,
    ctx: &DxfEntityContext<'_>,
    first_tag: String,
    stop_tag: &str,
    sidecar: &mut DxfEntitySidecar,
) -> Vec<CadEntity> {
    let mut entities = Vec::new();
    let mut cur = RawEntityAcc::new(first_tag);
    // Track legacy POLYLINE + VERTEX .. SEQEND sequences and INSERT/ACAD_TABLE + ATTRIB .. SEQEND.
    let mut active_polyline: Option<PendingLegacyPolyline> = None;
    let mut active_insert_idx: Option<usize> = None;

    let finalize_one = |acc: RawEntityAcc,
                        entities: &mut Vec<CadEntity>,
                        active_polyline: &mut Option<PendingLegacyPolyline>,
                        active_insert_idx: &mut Option<usize>,
                        sidecar: &mut DxfEntitySidecar| {
        match acc.kind_name.as_str() {
            "POLYLINE" => {
                *active_insert_idx = None;
                let mut common = acc.common;
                common.color = CadColor::from_cad_values(acc.aci_color, acc.true_color_rgb);
                *active_polyline = Some(PendingLegacyPolyline {
                    common,
                    flag: acc.i70 as u16,
                    elevation: acc.p10[2],
                    default_widths: [acc.d40.max(0.0), acc.d41.unwrap_or(0.0).max(0.0)],
                    vertices: Vec::new(),
                    widths: Vec::new(),
                });
            }
            "VERTEX" => {
                if let Some(pl) = active_polyline.as_mut() {
                    pl.vertices.push(CadPolylineVertex {
                        x: acc.p10[0],
                        y: acc.p10[1],
                        bulge: acc.cur_bulge,
                    });
                    pl.widths.push([
                        acc.cur_start_width.unwrap_or(pl.default_widths[0]).max(0.0),
                        acc.cur_end_width.unwrap_or(pl.default_widths[1]).max(0.0),
                    ]);
                }
            }
            "ATTRIB" => {
                if let Some(attr) = acc.finish(ctx, sidecar) {
                    if let Some(ins_idx) = *active_insert_idx {
                        if let Some(CadEntity {
                            kind: CadEntityKind::Insert { attribs, .. },
                            ..
                        }) = entities.get_mut(ins_idx)
                        {
                            attribs.push(attr);
                            return;
                        }
                    }
                    entities.push(attr);
                }
            }
            "SEQEND" => {
                *active_insert_idx = None;
                if let Some(mut pl) = active_polyline.take() {
                    if !pl.vertices.is_empty() {
                        if pl.common.handle != 0 {
                            sidecar
                                .entity_clip_polys
                                .insert(pl.common.handle, tessellate_clip_polyline(&pl.vertices));
                        }
                        if pl.widths.iter().any(|w| w[0] > 0.0 || w[1] > 0.0) {
                            if pl.common.handle == 0 {
                                pl.common.handle = sidecar.alloc_synthetic_handle();
                            }
                            sidecar
                                .polyline_vertex_widths
                                .insert(pl.common.handle, pl.widths);
                        }
                        let (closed, plinegen) = CadDocument::decode_dxf_lwpolyline_flags(pl.flag);
                        entities.push(CadEntity {
                            common: pl.common,
                            kind: CadEntityKind::LwPolyline {
                                closed,
                                plinegen,
                                elevation: pl.elevation,
                                const_width: 0.0,
                                vertices: pl.vertices,
                            },
                        });
                    }
                }
            }
            "LEADER" => {
                *active_insert_idx = None;
                if acc.leader_pts.len() >= 2 {
                    let mut common = acc.common;
                    common.color = CadColor::from_cad_values(acc.aci_color, acc.true_color_rgb);
                    common.extrusion = [0.0, 0.0, 1.0];
                    for w in acc.leader_pts.windows(2) {
                        entities.push(CadEntity {
                            common: common.clone(),
                            kind: CadEntityKind::Line {
                                start: w[0],
                                end: w[1],
                            },
                        });
                    }
                }
            }
            "3DFACE" => {
                *active_insert_idx = None;
                let mut common = acc.common;
                common.color = CadColor::from_cad_values(acc.aci_color, acc.true_color_rgb);
                common.extrusion = [0.0, 0.0, 1.0];
                let pts = [acc.p10, acc.p11, acc.p12, acc.p13];
                let has4 = acc.has_p13
                    && ((acc.p13[0] - acc.p12[0]).abs() > 1e-9
                        || (acc.p13[1] - acc.p12[1]).abs() > 1e-9
                        || (acc.p13[2] - acc.p12[2]).abs() > 1e-9);
                let edge_count = if has4 { 4usize } else { 3usize };
                let invis_flags = acc.i70.max(0) as u32;
                for ei in 0..edge_count {
                    if (invis_flags & (1u32 << ei)) != 0 {
                        continue;
                    }
                    let a = pts[ei];
                    let b = pts[(ei + 1) % edge_count];
                    if (b[0] - a[0]).abs() <= 1e-12
                        && (b[1] - a[1]).abs() <= 1e-12
                        && (b[2] - a[2]).abs() <= 1e-12
                    {
                        continue;
                    }
                    entities.push(CadEntity {
                        common: common.clone(),
                        kind: CadEntityKind::Line { start: a, end: b },
                    });
                }
            }
            _ => {
                *active_insert_idx = None;
                let expects_attribs = acc.has_attribs_follow
                    && matches!(acc.kind_name.as_str(), "INSERT" | "ACAD_TABLE");
                if let Some(ent) = acc.finish(ctx, sidecar) {
                    entities.push(ent);
                    if expects_attribs {
                        *active_insert_idx = Some(entities.len() - 1);
                    }
                }
            }
        }
    };

    while let Some(tok) = stream.next_token() {
        if tok.code() == 0 {
            let next_tag = tok.as_ascii_upper();
            finalize_one(
                cur,
                &mut entities,
                &mut active_polyline,
                &mut active_insert_idx,
                sidecar,
            );
            if next_tag == stop_tag || next_tag == "ENDSEC" || next_tag == "EOF" {
                return entities;
            }
            cur = RawEntityAcc::new(next_tag);
        } else {
            cur.feed(&tok, enc, ctx);
        }
    }

    finalize_one(
        cur,
        &mut entities,
        &mut active_polyline,
        &mut active_insert_idx,
        sidecar,
    );
    entities
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ascii_dxf_with_mtext_concat_viewport_and_malformed_numbers() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$LTSCALE\r\n40\r\n2.5\r\n9\r\n$PSLTSCALE\r\n70\r\n1\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nTABLES\r\n0\r\nTABLE\r\n2\r\nLAYER\r\n\
0\r\nLAYER\r\n5\r\n1A\r\n2\r\nA-WALL\r\n62\r\n1\r\n70\r\n0\r\n\
0\r\nLAYER\r\n5\r\n1B\r\n2\r\nA-HIDE\r\n62\r\n3\r\n70\r\n0\r\n\
0\r\nENDTAB\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLWPOLYLINE\r\n8\r\nA-WALL\r\n70\r\n129\r\n10\r\n0.0\r\n20\r\n0.0\r\n10\r\n100.0\r\n20\r\nNaN_BAD\r\n10\r\n100.0\r\n20\r\n50.0\r\n\
0\r\nMTEXT\r\n8\r\nA-WALL\r\n10\r\n10.0\r\n20\r\n20.0\r\n40\r\n5.0\r\n41\r\n80.0\r\n3\r\nPart1 \r\n3\r\nPart2 \r\n1\r\nPart3\r\n\
0\r\nVIEWPORT\r\n67\r\n1\r\n68\r\n2\r\n69\r\n2\r\n10\r\n150.0\r\n20\r\n100.0\r\n40\r\n200.0\r\n41\r\n120.0\r\n12\r\n50.0\r\n22\r\n25.0\r\n45\r\n600.0\r\n51\r\n90.0\r\n331\r\n1B\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        assert!((doc.header.ltscale - 2.5).abs() < 1e-9);
        assert_eq!(doc.layouts.len(), 2);
        let model = &doc.layouts[0];
        assert_eq!(model.entities.len(), 2);
        if let CadEntityKind::LwPolyline {
            closed,
            plinegen,
            const_width,
            ..
        } = &model.entities[0].kind
        {
            assert!(*closed);
            assert!(*plinegen);
            assert!((*const_width - 0.0).abs() < 1e-9);
        } else {
            panic!("expected LwPolyline");
        }
        if let CadEntityKind::MText {
            raw_text,
            rect_width,
            ..
        } = &model.entities[1].kind
        {
            assert_eq!(raw_text, "Part1 Part2 Part3");
            assert!((rect_width - 80.0).abs() < 1e-9);
        } else {
            panic!("expected MText");
        }

        let paper = &doc.layouts[1];
        assert!(paper.is_paper);
        if let CadEntityKind::Viewport(vp) = &paper.entities[0].kind {
            assert_eq!(vp.id, 2);
            assert!(vp.active);
            assert_eq!(vp.view_center_dcs, [50.0, 25.0]);
            assert!((vp.view_height_dcs - 600.0).abs() < 1e-9);
            assert!((vp.view_twist_rad - core::f64::consts::FRAC_PI_2).abs() < 1e-9);
            assert_eq!(vp.frozen_layers, vec!["A-HIDE".to_string()]);
        } else {
            panic!("expected Viewport");
        }
    }

    #[test]
    fn r2007_utf8_dxf_ignores_ansi_936_codepage_while_r2000_honors_it() {
        // R2007+ (AC1021) UTF-8 DXF with $DWGCODEPAGE=ANSI_936 must remain UTF-8 (no garbling!).
        let r2007_dxf = "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n9\r\n$DWGCODEPAGE\r\n3\r\nANSI_936\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nTEXT\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n40\r\n10\r\n1\r\n建筑平面图\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
        let doc = parse_dxf_bytes(r2007_dxf.as_bytes()).unwrap();
        if let CadEntityKind::Text { raw_text, .. } = &doc.layouts[0].entities[0].kind {
            assert_eq!(raw_text, "建筑平面图");
        } else {
            panic!("expected TEXT");
        }

        // R2000 (AC1015) ANSI_1251 (Cyrillic) without BOM must decode via WINDOWS_1251!
        let mut r2000_ru = b"0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1015\r\n9\r\n$DWGCODEPAGE\r\n3\r\nANSI_1251\r\n0\r\nENDSEC\r\n0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nTEXT\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n40\r\n10\r\n1\r\n".to_vec();
        // "План" in Windows-1251: 0xCF 0xEB 0xE0 0xED
        r2000_ru.extend_from_slice(&[0xCF, 0xEB, 0xE0, 0xED]);
        r2000_ru.extend_from_slice(b"\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n");
        let doc_ru = parse_dxf_bytes(&r2000_ru).unwrap();
        if let CadEntityKind::Text { raw_text, .. } = &doc_ru.layouts[0].entities[0].kind {
            assert_eq!(raw_text, "План");
        } else {
            panic!("expected Cyrillic TEXT");
        }
    }

    #[test]
    fn dxf_defaults_440_solid_origin_spline_weights_hatch_seeds_and_multi_sheet() {
        // Tests:
        // - MTEXT without group 41 defaults rect_width to 0.0 (not 1.0)
        // - Group 440 ByBlock (0x01000000) does NOT produce alpha=0
        // - SOLID with 4th corner at (0.0, 0.0) preserves (0.0, 0.0)
        // - SPLINE weights (41) appearing before control points (10) are preserved
        // - HATCH with seed points after 98 does NOT append seed points to loop vertices
        // - Multi-sheet paper entities routed via group 410 layout name
        let dxf = "\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nMTEXT\r\n8\r\n0\r\n440\r\n16777216\r\n10\r\n0\r\n20\r\n0\r\n40\r\n10\r\n1\r\nHello World\r\n\
0\r\nSOLID\r\n8\r\n0\r\n10\r\n10\r\n20\r\n0\r\n11\r\n10\r\n21\r\n10\r\n12\r\n0\r\n22\r\n10\r\n13\r\n0\r\n23\r\n0\r\n\
0\r\nSPLINE\r\n8\r\n0\r\n71\r\n2\r\n41\r\n2.5\r\n41\r\n1.5\r\n41\r\n3.0\r\n10\r\n0\r\n20\r\n0\r\n10\r\n5\r\n20\r\n10\r\n10\r\n10\r\n20\r\n0\r\n\
0\r\nHATCH\r\n8\r\n0\r\n70\r\n1\r\n91\r\n1\r\n92\r\n2\r\n73\r\n1\r\n93\r\n3\r\n10\r\n0\r\n20\r\n0\r\n10\r\n10\r\n20\r\n0\r\n10\r\n5\r\n20\r\n10\r\n98\r\n1\r\n10\r\n999\r\n20\r\n999\r\n\
0\r\nLINE\r\n67\r\n1\r\n410\r\nSheetA\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n10\r\n21\r\n0\r\n\
0\r\nLINE\r\n67\r\n1\r\n410\r\nSheetB\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n20\r\n21\r\n0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        let m = &doc.layouts[0].entities;
        assert_eq!(m[0].common.alpha, 255);
        assert!(m[0].common.alpha_by_block);
        if let CadEntityKind::MText { rect_width, .. } = &m[0].kind {
            assert_eq!(*rect_width, 0.0);
        } else {
            panic!("expected MTEXT");
        }
        if let CadEntityKind::Solid { corners, .. } = &m[1].kind {
            assert_eq!(corners[3], [0.0, 0.0]);
        } else {
            panic!("expected SOLID");
        }
        if let CadEntityKind::Spline { control_points, .. } = &m[2].kind {
            assert!((control_points[0][3] - 2.5).abs() < 1e-9);
            assert!((control_points[2][3] - 3.0).abs() < 1e-9);
        } else {
            panic!("expected SPLINE");
        }
        if let CadEntityKind::Hatch { loops, .. } = &m[3].kind {
            assert_eq!(loops.len(), 1);
            assert_eq!(
                loops[0].vertices.len(),
                3,
                "seed point (999,999) must not enter loop"
            );
        } else {
            panic!("expected HATCH");
        }
        // Multi-sheet paper layouts SheetA and SheetB separated cleanly!
        assert_eq!(doc.layouts.len(), 3);
        assert_eq!(doc.layouts[1].name, "SheetA");
        assert_eq!(doc.layouts[2].name, "SheetB");
    }

    #[test]
    fn parses_binary_dxf_line_with_xdata_1004_and_r12_1byte_codes() {
        // 1. R13+ 2-byte Binary DXF with XDATA group 1004 binary chunk.
        let mut buf = BINARY_DXF_MAGIC.to_vec();
        let push_str = |b: &mut Vec<u8>, code: i16, s: &str| {
            b.extend_from_slice(&code.to_le_bytes());
            b.extend_from_slice(s.as_bytes());
            b.push(0);
        };
        let push_f64 = |b: &mut Vec<u8>, code: i16, v: f64| {
            b.extend_from_slice(&code.to_le_bytes());
            b.extend_from_slice(&v.to_le_bytes());
        };
        push_str(&mut buf, 0, "SECTION");
        push_str(&mut buf, 2, "ENTITIES");
        push_str(&mut buf, 0, "LINE");
        push_str(&mut buf, 8, "0");
        push_f64(&mut buf, 10, 1.5);
        push_f64(&mut buf, 20, 2.5);
        push_f64(&mut buf, 11, 10.5);
        push_f64(&mut buf, 21, 20.5);
        // XDATA 1004 binary chunk (length=3, payload=[0xAA, 0xBB, 0xCC])
        buf.extend_from_slice(&1004i16.to_le_bytes());
        buf.push(3);
        buf.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
        push_str(&mut buf, 0, "ENDSEC");
        push_str(&mut buf, 0, "EOF");

        let doc = parse_dxf_bytes(&buf).unwrap();
        assert_eq!(doc.layouts[0].entities.len(), 1);
        assert_eq!(
            doc.layouts[0].entities[0].kind,
            CadEntityKind::Line {
                start: [1.5, 2.5, 0.0],
                end: [10.5, 20.5, 0.0]
            }
        );

        // 2. Pre-R13 (R12) 1-byte Binary DXF with `0xFF` 2-byte escape.
        let mut r12 = BINARY_DXF_MAGIC.to_vec();
        let p1_str = |b: &mut Vec<u8>, code: u8, s: &str| {
            b.push(code);
            b.extend_from_slice(s.as_bytes());
            b.push(0);
        };
        let p1_f64 = |b: &mut Vec<u8>, code: u8, v: f64| {
            b.push(code);
            b.extend_from_slice(&v.to_le_bytes());
        };
        p1_str(&mut r12, 0, "SECTION");
        p1_str(&mut r12, 2, "ENTITIES");
        p1_str(&mut r12, 0, "LINE");
        p1_str(&mut r12, 8, "0");
        p1_f64(&mut r12, 10, 3.0);
        p1_f64(&mut r12, 20, 4.0);
        p1_f64(&mut r12, 11, 30.0);
        p1_f64(&mut r12, 21, 40.0);
        // 0xFF escape for 16-bit code 1004 (XDATA binary chunk)
        r12.push(0xFF);
        r12.extend_from_slice(&1004i16.to_le_bytes());
        r12.push(2);
        r12.extend_from_slice(&[0x01, 0x02]);
        p1_str(&mut r12, 0, "ENDSEC");
        p1_str(&mut r12, 0, "EOF");

        let doc_r12 = parse_dxf_bytes(&r12).unwrap();
        assert_eq!(doc_r12.layouts[0].entities.len(), 1);
        assert_eq!(
            doc_r12.layouts[0].entities[0].kind,
            CadEntityKind::Line {
                start: [3.0, 4.0, 0.0],
                end: [30.0, 40.0, 0.0]
            }
        );
    }

    #[test]
    fn parses_viewport_group68_minus_one_and_attrib_dimension_leader_3dface() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nATTRIB\r\n8\r\n0\r\n10\r\n10.0\r\n20\r\n20.0\r\n40\r\n5.0\r\n1\r\nA-01\r\n70\r\n0\r\n72\r\n1\r\n74\r\n2\r\n\
0\r\nATTRIB\r\n8\r\n0\r\n10\r\n10.0\r\n20\r\n20.0\r\n40\r\n5.0\r\n1\r\nHIDDEN\r\n70\r\n1\r\n\
0\r\nDIMENSION\r\n8\r\n0\r\n2\r\n*D1\r\n12\r\n999.0\r\n22\r\n888.0\r\n210\r\n0.0\r\n220\r\n0.0\r\n230\r\n-1.0\r\n\
0\r\nLEADER\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n1.0\r\n10\r\n10.0\r\n20\r\n5.0\r\n30\r\n2.0\r\n10\r\n20.0\r\n20\r\n5.0\r\n30\r\n3.0\r\n\
0\r\n3DFACE\r\n8\r\n0\r\n70\r\n5\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n1.0\r\n11\r\n10.0\r\n21\r\n0.0\r\n31\r\n2.0\r\n12\r\n10.0\r\n22\r\n10.0\r\n32\r\n3.0\r\n13\r\n0.0\r\n23\r\n10.0\r\n33\r\n4.0\r\n\
0\r\nVIEWPORT\r\n67\r\n1\r\n68\r\n-1\r\n69\r\n5\r\n90\r\n835680\r\n10\r\n100.0\r\n20\r\n100.0\r\n40\r\n200.0\r\n41\r\n100.0\r\n45\r\n500.0\r\n\
0\r\nVIEWPORT\r\n67\r\n1\r\n68\r\n0\r\n69\r\n6\r\n90\r\n835680\r\n10\r\n100.0\r\n20\r\n100.0\r\n40\r\n200.0\r\n41\r\n100.0\r\n45\r\n500.0\r\n\
0\r\nVIEWPORT\r\n67\r\n1\r\n68\r\n-1\r\n69\r\n7\r\n90\r\n131072\r\n10\r\n100.0\r\n20\r\n100.0\r\n40\r\n200.0\r\n41\r\n100.0\r\n45\r\n500.0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        let model = &doc.layouts[0].entities;
        // 1 standalone ATTRIB + 1 DIMENSION + 2 3D LEADER Line segments + 2 visible 3DFACE edges (invis_flags=5 hides edges 0 and 2) = 6
        assert_eq!(model.len(), 6);
        match &model[0].kind {
            CadEntityKind::Text {
                raw_text,
                horiz_align,
                vert_align,
                ..
            } => {
                assert_eq!(raw_text, "A-01");
                assert_eq!(*horiz_align, 1);
                assert_eq!(*vert_align, 2);
            }
            other => panic!("expected Text from ATTRIB, got {other:?}"),
        }
        assert_eq!(model[1].common.extrusion, [0.0, 0.0, -1.0]);
        match &model[1].kind {
            CadEntityKind::Insert {
                block_name, ins_pt, ..
            } => {
                assert_eq!(block_name, "*D1");
                assert_eq!(*ins_pt, [999.0, 888.0, 0.0]);
            }
            other => panic!("expected Insert from DIMENSION, got {other:?}"),
        }
        assert_eq!(
            model[2].kind,
            CadEntityKind::Line {
                start: [0.0, 0.0, 1.0],
                end: [10.0, 5.0, 2.0],
            }
        );
        assert_eq!(
            model[3].kind,
            CadEntityKind::Line {
                start: [10.0, 5.0, 2.0],
                end: [20.0, 5.0, 3.0],
            }
        );
        // 3DFACE with invis_flags=5 (bits 1 and 4 set) keeps only edge 1 (p11->p12) and edge 3 (p13->p10).
        assert_eq!(
            model[4].kind,
            CadEntityKind::Line {
                start: [10.0, 0.0, 2.0],
                end: [10.0, 10.0, 3.0],
            }
        );
        assert_eq!(
            model[5].kind,
            CadEntityKind::Line {
                start: [0.0, 10.0, 4.0],
                end: [0.0, 0.0, 1.0],
            }
        );

        let paper = &doc.layouts[1].entities;
        assert_eq!(paper.len(), 3);
        let vp_states: Vec<(i16, bool)> = paper
            .iter()
            .filter_map(|e| match &e.kind {
                CadEntityKind::Viewport(v) => Some((v.id, v.active)),
                _ => None,
            })
            .collect();
        // 68=-1 with 0x20000 clear => active; 68=0 => inactive; 0x20000 set => inactive.
        assert_eq!(vp_states, vec![(5, true), (6, false), (7, false)]);
    }

    #[test]
    fn acad_table_ignores_acdbtable_41_42_43_and_insert_owns_attrib_sequence() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nACAD_TABLE\r\n8\r\n0\r\n100\r\nAcDbBlockReference\r\n2\r\n*T1\r\n10\r\n50.0\r\n20\r\n60.0\r\n30\r\n0.0\r\n41\r\n2.0\r\n42\r\n3.0\r\n43\r\n1.0\r\n50\r\n0.0\r\n\
100\r\nAcDbTable\r\n10\r\n999.0\r\n20\r\n999.0\r\n41\r\n140.0\r\n42\r\n120.0\r\n43\r\n18.0\r\n50\r\n45.0\r\n\
0\r\nINSERT\r\n67\r\n1\r\n410\r\nSheet1\r\n8\r\nTITLE\r\n66\r\n1\r\n2\r\nTB_BLK\r\n10\r\n10.0\r\n20\r\n20.0\r\n\
0\r\nATTRIB\r\n8\r\n0\r\n62\r\n0\r\n10\r\n15.0\r\n20\r\n25.0\r\n40\r\n3.5\r\n1\r\nREV-A\r\n70\r\n0\r\n\
0\r\nSEQEND\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        // Model space has only the ACAD_TABLE (Paper INSERT's ATTRIB did NOT leak into Model!).
        let model = &doc.layouts[0].entities;
        assert_eq!(model.len(), 1);
        match &model[0].kind {
            CadEntityKind::Insert {
                block_name,
                ins_pt,
                scale,
                rotation_rad,
                ..
            } => {
                assert_eq!(block_name, "*T1");
                assert_eq!(*ins_pt, [50.0, 60.0, 0.0]);
                assert_eq!(*scale, [2.0, 3.0, 1.0]);
                assert!((*rotation_rad - 0.0).abs() < 1e-9);
            }
            other => panic!("expected Insert from ACAD_TABLE, got {other:?}"),
        }

        // Paper space Sheet1 holds the INSERT with its owned ATTRIB attached inside `attribs`.
        assert_eq!(doc.layouts.len(), 2);
        let paper = &doc.layouts[1].entities;
        assert_eq!(paper.len(), 1);
        match &paper[0].kind {
            CadEntityKind::Insert {
                block_name,
                attribs,
                ..
            } => {
                assert_eq!(block_name, "TB_BLK");
                assert_eq!(attribs.len(), 1);
                match &attribs[0].kind {
                    CadEntityKind::Text { raw_text, .. } => assert_eq!(raw_text, "REV-A"),
                    other => panic!("expected Text in Insert.attribs, got {other:?}"),
                }
            }
            other => panic!("expected Paper Insert with owned attribs, got {other:?}"),
        }
    }

    #[test]
    fn viewport_bulged_lwpolyline_clip_boundary_tessellates_arcs() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLWPOLYLINE\r\n5\r\nC1\r\n67\r\n1\r\n8\r\n0\r\n70\r\n1\r\n\
10\r\n0.0\r\n20\r\n50.0\r\n42\r\n1.0\r\n\
10\r\n100.0\r\n20\r\n50.0\r\n42\r\n1.0\r\n\
0\r\nVIEWPORT\r\n5\r\nC2\r\n67\r\n1\r\n68\r\n2\r\n69\r\n2\r\n10\r\n50.0\r\n20\r\n50.0\r\n40\r\n100.0\r\n41\r\n100.0\r\n45\r\n100.0\r\n340\r\nC1\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        let paper = &doc.layouts[1].entities;
        let vp = paper
            .iter()
            .find_map(|e| match &e.kind {
                CadEntityKind::Viewport(v) => Some(v),
                _ => None,
            })
            .expect("viewport entity");
        assert!(
            vp.clip_polygon.len() >= 16,
            "2-vertex bulged circular clip polyline must tessellate into >= 16 vertices, got {}",
            vp.clip_polygon.len()
        );
        // Circle centered at (50, 50) radius 50: all vertices should lie on radius ~50.
        for pt in &vp.clip_polygon {
            let r = ((pt[0] - 50.0).powi(2) + (pt[1] - 50.0).powi(2)).sqrt();
            assert!(
                (r - 50.0).abs() < 1e-3,
                "clip point {pt:?} off circle r={r}"
            );
        }
    }

    #[test]
    fn hatch_cw_circular_and_elliptical_arcs_mirror_angles_and_honor_polar_ratio() {
        // Synthetic DXF with 3 HATCH entities exercising:
        // 1. Circular arc edge (`72=2`) with `ccw=0` (`73=0`): `50=180`, `51=270` -> sweeps CW
        //    from `(-10, 0)` through `(0, +10)` (NOT `(0, -10)` and NOT a 270° reflex arc!).
        // 2. Large-radius CW elliptical arc (`72=3`, `a=50`, `ratio=1`, `50=78`, `51=79`, `73=0`):
        //    must sweep a tiny 1° arc near `-78°..-79°` rather than exploding into a 359° circle!
        // 3. Non-unit-ratio elliptical arc (`72=3`, `a=10`, `ratio=0.5`, `50=45`, `51=135`, `73=1`):
        //    endpoints must lie on the exact polar rays `45°` and `135°` on `(x/10)^2 + (y/5)^2 = 1`.
        let dxf = "\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nHATCH\r\n8\r\n0\r\n70\r\n1\r\n91\r\n1\r\n92\r\n1\r\n93\r\n1\r\n\
72\r\n2\r\n10\r\n0.0\r\n20\r\n0.0\r\n40\r\n10.0\r\n50\r\n180.0\r\n51\r\n270.0\r\n73\r\n0\r\n97\r\n0\r\n\
0\r\nHATCH\r\n8\r\n0\r\n70\r\n1\r\n91\r\n1\r\n92\r\n1\r\n93\r\n1\r\n\
72\r\n3\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n50.0\r\n21\r\n0.0\r\n40\r\n1.0\r\n50\r\n78.0\r\n51\r\n79.0\r\n73\r\n0\r\n97\r\n0\r\n\
0\r\nHATCH\r\n8\r\n0\r\n70\r\n1\r\n91\r\n1\r\n92\r\n1\r\n93\r\n1\r\n\
72\r\n3\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n10.0\r\n21\r\n0.0\r\n40\r\n0.5\r\n50\r\n45.0\r\n51\r\n135.0\r\n73\r\n1\r\n97\r\n0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        let ents = &doc.layouts[0].entities;
        assert_eq!(ents.len(), 3);

        // 1. CW circular arc 180 -> 270 (mirrored to 180° -> 90° CW): y >= -1e-6, starts (-10,0), ends (0,10).
        if let CadEntityKind::Hatch { loops, .. } = &ents[0].kind {
            let v = &loops[0].vertices;
            assert!(v.len() >= 5);
            assert!((v[0].x + 10.0).abs() < 1e-6 && v[0].y.abs() < 1e-6);
            let last = v.last().unwrap();
            assert!(last.x.abs() < 1e-6 && (last.y - 10.0).abs() < 1e-6);
            assert!(
                v.iter().all(|p| p.y >= -1e-6 && p.x <= 1e-6),
                "CW arc 180->270 must stay in Q2 (x<=0, y>=0), got {v:?}"
            );
        } else {
            panic!("expected Hatch 0");
        }

        // 2. Tiny 1° CW elliptical arc (a=50, 78° -> 79° CW = -78° -> -79°): total bbox span < 2.0.
        if let CadEntityKind::Hatch { loops, .. } = &ents[1].kind {
            let v = &loops[0].vertices;
            let min_x = v.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
            let max_x = v.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
            let min_y = v.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
            let max_y = v.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
            assert!(
                (max_x - min_x) < 2.0 && (max_y - min_y) < 2.0,
                "1-degree CW elliptical arc must not explode into a full circle: x=[{min_x}..{max_x}], y=[{min_y}..{max_y}]"
            );
            // Starts near (50*cos(-78°), 50*sin(-78°)) ≈ (10.396, -48.907).
            assert!((v[0].x - 50.0 * (-78.0f64).to_radians().cos()).abs() < 1e-4);
            assert!((v[0].y - 50.0 * (-78.0f64).to_radians().sin()).abs() < 1e-4);
        } else {
            panic!("expected Hatch 1");
        }

        // 3. Polar-angle elliptical arc (a=10, b=5, phi=45° -> 135°): endpoints satisfy atan2(y, x) == phi
        //    and (x/10)^2 + (y/5)^2 == 1.
        if let CadEntityKind::Hatch { loops, .. } = &ents[2].kind {
            let v = &loops[0].vertices;
            let start = v.first().unwrap();
            let end = v.last().unwrap();
            let start_ang = start.y.atan2(start.x).to_degrees();
            let end_ang = end.y.atan2(end.x).to_degrees();
            assert!((start_ang - 45.0).abs() < 1e-6, "start_ang={start_ang}");
            assert!((end_ang - 135.0).abs() < 1e-6, "end_ang={end_ang}");
            for p in v {
                let eq = (p.x / 10.0).powi(2) + (p.y / 5.0).powi(2);
                assert!((eq - 1.0).abs() < 1e-9, "point {p:?} off ellipse eq={eq}");
            }
        } else {
            panic!("expected Hatch 2");
        }
    }

    #[test]
    fn hatch_chains_unchained_line_edges_and_parses_embedded_deflines() {
        // Synthetic DXF HATCH with 4 unchained/out-of-order LINE edges (similar to
        // non-polyline boundary loops where horizontal edges slightly overhang vertical edges)
        // plus 2 embedded pattern definition lines (`78=2`: one DOTS and one 45-deg dashed).
        let dxf = "\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nHATCH\r\n8\r\n0\r\n2\r\nDOTS\r\n70\r\n0\r\n91\r\n1\r\n92\r\n33\r\n93\r\n4\r\n\
72\r\n1\r\n10\r\n0.5\r\n20\r\n4.0\r\n11\r\n0.5\r\n21\r\n0.0\r\n\
72\r\n1\r\n10\r\n0.0\r\n20\r\n4.0\r\n11\r\n20.0\r\n21\r\n4.0\r\n\
72\r\n1\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n20.0\r\n21\r\n0.0\r\n\
72\r\n1\r\n10\r\n19.5\r\n20\r\n4.0\r\n11\r\n19.5\r\n21\r\n0.0\r\n\
97\r\n0\r\n75\r\n0\r\n76\r\n1\r\n52\r\n0.0\r\n41\r\n0.2\r\n77\r\n0\r\n78\r\n2\r\n\
53\r\n0.0\r\n43\r\n0.0\r\n44\r\n0.0\r\n45\r\n0.5\r\n46\r\n1.0\r\n79\r\n2\r\n49\r\n0.0\r\n49\r\n-1.0\r\n\
53\r\n45.0\r\n43\r\n1.0\r\n44\r\n2.0\r\n45\r\n-1.0\r\n46\r\n1.0\r\n79\r\n2\r\n49\r\n2.0\r\n49\r\n-1.0\r\n\
98\r\n1\r\n10\r\n5.0\r\n20\r\n2.0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        assert_eq!(doc.layouts[0].entities.len(), 1);
        if let CadEntityKind::Hatch {
            is_solid,
            loops,
            def_lines,
            ..
        } = &doc.layouts[0].entities[0].kind
        {
            assert!(!*is_solid);
            assert_eq!(loops.len(), 1);
            // Verify chained loop has NO diagonal bowtie edge crossing y=2 (only x=0.5 and x=19.5).
            let v = &loops[0].vertices;
            let mut crossings = Vec::new();
            for i in 0..v.len() {
                let a = v[i];
                let b = v[(i + 1) % v.len()];
                if (a.y > 2.0) != (b.y > 2.0) {
                    let t = (2.0 - a.y) / (b.y - a.y);
                    crossings.push(a.x + t * (b.x - a.x));
                }
            }
            crossings.sort_by(f64::total_cmp);
            assert_eq!(
                crossings.len(),
                2,
                "chained loop must cross y=2 exactly twice (no bowtie): {crossings:?}"
            );
            assert!((crossings[0] - 0.5).abs() < 1e-6);
            assert!((crossings[1] - 19.5).abs() < 1e-6);

            assert_eq!(def_lines.len(), 2);
            assert!((def_lines[0].angle_rad - 0.0).abs() < 1e-9);
            assert_eq!(def_lines[0].offset, [0.5, 1.0]);
            assert_eq!(def_lines[0].dashes, vec![0.0, -1.0]);
            assert!((def_lines[1].angle_rad - std::f64::consts::FRAC_PI_4).abs() < 1e-9);
            assert_eq!(def_lines[1].base_pt, [1.0, 2.0]);
            assert_eq!(def_lines[1].offset, [-1.0, 1.0]);
            assert_eq!(def_lines[1].dashes, vec![2.0, -1.0]);
        } else {
            panic!("expected Hatch");
        }
    }

    #[test]
    fn hatch_eccentric_ellipse_subdivides_tips_and_user_defined_double_and_style75() {
        // 1. Highly eccentric ellipse (`a=100, ratio=0.01 -> b=1`) from polar `-45°` to `+45°`:
        //    eccentric anomaly covers `atan2(-sin45, 0.01*cos45) = -89.4°` to `+89.4°` (~179° in t),
        //    so uniform t-subdivision places dense vertices around the high-curvature tip `(100, 0)`.
        // 2. User-defined double HATCH (`76=0`, `77=1`, `75=1` Outer) with 1 explicit defline must
        //    automatically append the perpendicular `+90°` defline and carry `hatch_style == 1`.
        let dxf = "\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nHATCH\r\n8\r\n0\r\n70\r\n1\r\n91\r\n1\r\n92\r\n1\r\n93\r\n1\r\n\
72\r\n3\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n100.0\r\n21\r\n0.0\r\n40\r\n0.01\r\n50\r\n315.0\r\n51\r\n45.0\r\n73\r\n1\r\n97\r\n0\r\n\
0\r\nHATCH\r\n8\r\n0\r\n2\r\n_USER\r\n70\r\n0\r\n91\r\n1\r\n92\r\n2\r\n73\r\n1\r\n93\r\n4\r\n\
10\r\n0.0\r\n20\r\n0.0\r\n10\r\n10.0\r\n20\r\n0.0\r\n10\r\n10.0\r\n20\r\n10.0\r\n10\r\n0.0\r\n20\r\n10.0\r\n\
97\r\n0\r\n75\r\n1\r\n76\r\n0\r\n52\r\n0.0\r\n41\r\n2.0\r\n77\r\n1\r\n78\r\n1\r\n\
53\r\n0.0\r\n43\r\n0.0\r\n44\r\n0.0\r\n45\r\n0.0\r\n46\r\n2.0\r\n79\r\n0\r\n98\r\n0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).unwrap();
        assert_eq!(doc.layouts[0].entities.len(), 2);

        if let CadEntityKind::Hatch { loops, .. } = &doc.layouts[0].entities[0].kind {
            let v = &loops[0].vertices;
            // ~179° eccentric sweep at TAU/48 step yields >= 24 segments around the major-axis tip.
            assert!(
                v.len() >= 20,
                "eccentric ellipse must subdivide densely in eccentric parameter t, got {}",
                v.len()
            );
            let max_x = v.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
            assert!(
                (max_x - 100.0).abs() < 0.2,
                "tip vertex near (100, 0) must be captured, max_x={max_x}"
            );
            for p in v {
                let eq = (p.x / 100.0).powi(2) + (p.y / 1.0).powi(2);
                assert!((eq - 1.0).abs() < 1e-6, "point {p:?} off ellipse eq={eq}");
            }
        } else {
            panic!("expected eccentric ellipse Hatch");
        }

        if let CadEntityKind::Hatch {
            hatch_style,
            def_lines,
            ..
        } = &doc.layouts[0].entities[1].kind
        {
            assert_eq!(*hatch_style, 1, "group 75=1 must map to Outer style");
            assert_eq!(
                def_lines.len(),
                2,
                "user-defined double hatch (76=0, 77=1) must expand perpendicular family"
            );
            assert!((def_lines[1].angle_rad - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
            assert_eq!(def_lines[1].offset, [-2.0, 0.0]);
        } else {
            panic!("expected user-defined double Hatch");
        }

        // Verify O(N) ordered fast path and >2048 unordered cap in chain_hatch_loop_edges.
        let ordered_edges: Vec<Vec<CadPolylineVertex>> = (0..3000)
            .map(|i| {
                vec![
                    CadPolylineVertex {
                        x: f64::from(i),
                        y: 0.0,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: f64::from(i + 1),
                        y: 0.0,
                        bulge: 0.0,
                    },
                ]
            })
            .collect();
        let chained = crate::ir::chain_hatch_loop_edges(ordered_edges);
        assert_eq!(chained.len(), 3001);
    }

    #[test]
    fn dxf_classes_proxy_state_machine_isolates_owner_330_and_parses_image_and_imagedef() {
        // Tests:
        // 1. CLASSES assigns sequential class IDs 500, 501 (ignoring group 91 instance counts 42, 7!).
        // 2. ACAD_PROXY_ENTITY #1 (70=0 DWG bitstream, 92+310 proxy graphics, 93+310 entity bits,
        //    330 owner handle in AcDbEntity isolated from 330/340/350/360 linked_handles preserving 0).
        // 3. ACAD_PROXY_ENTITY #2 (70=1 DXF payload, 160+310 proxy graphics, 161+310 entity bits).
        // 4. IMAGE + IMAGEDEF + handle maps (layer_handle_names, style_handle_names, block_handle_names).
        let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1024\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nCLASSES\r\n\
0\r\nCLASS\r\n1\r\nXCAD_PROXY_ALPHA\r\n91\r\n42\r\n\
0\r\nCLASS\r\n1\r\nXCAD_PROXY_BETA\r\n91\r\n7\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nTABLES\r\n\
0\r\nTABLE\r\n2\r\nLAYER\r\n\
0\r\nLAYER\r\n5\r\n1A\r\n2\r\n0\r\n62\r\n7\r\n\
0\r\nLAYER\r\n5\r\n1B\r\n2\r\nA-WALL\r\n62\r\n1\r\n\
0\r\nENDTAB\r\n\
0\r\nTABLE\r\n2\r\nLTYPE\r\n\
0\r\nLTYPE\r\n2\r\nBYBLOCK\r\n40\r\n0.0\r\n\
0\r\nLTYPE\r\n2\r\nBYLAYER\r\n40\r\n0.0\r\n\
0\r\nLTYPE\r\n2\r\nDASHED\r\n40\r\n1.0\r\n\
0\r\nENDTAB\r\n\
0\r\nTABLE\r\n2\r\nSTYLE\r\n\
0\r\nSTYLE\r\n5\r\n2C\r\n2\r\nEngText\r\n3\r\nsimplex.shx\r\n\
0\r\nENDTAB\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n5\r\n3D\r\n330\r\n3E\r\n2\r\nDoorLeaf\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
0\r\nENDBLK\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nACAD_PROXY_ENTITY\r\n5\r\nAA\r\n330\r\n1F\r\n100\r\nAcDbEntity\r\n8\r\nA-WALL\r\n\
100\r\nAcDbProxyEntity\r\n90\r\n498\r\n91\r\n501\r\n95\r\n29\r\n70\r\n0\r\n\
92\r\n16\r\n310\r\n1000000001000000\r\n310\r\n0800000000000000\r\n\
93\r\n16\r\n310\r\nCAFE\r\n\
330\r\n201\r\n340\r\n0\r\n350\r\n203\r\n360\r\n204\r\n94\r\n0\r\n\
0\r\nACAD_PROXY_ENTITY\r\n5\r\nAB\r\n330\r\n1F\r\n100\r\nAcDbEntity\r\n8\r\n0\r\n\
100\r\nAcDbProxyEntity\r\n90\r\n498\r\n91\r\n500\r\n95\r\n0\r\n70\r\n1\r\n\
160\r\n8\r\n310\r\n0800000000000000\r\n\
161\r\n8\r\n310\r\n42\r\n94\r\n0\r\n\
0\r\nIMAGE\r\n5\r\nAC\r\n8\r\n0\r\n\
10\r\n100.0\r\n20\r\n200.0\r\n30\r\n0.0\r\n\
11\r\n2.0\r\n21\r\n0.0\r\n31\r\n0.0\r\n\
12\r\n0.0\r\n22\r\n2.0\r\n32\r\n0.0\r\n\
13\r\n640.0\r\n23\r\n480.0\r\n\
340\r\n777\r\n70\r\n12\r\n280\r\n1\r\n283\r\n25\r\n290\r\n1\r\n71\r\n1\r\n91\r\n2\r\n\
14\r\n0.0\r\n24\r\n0.0\r\n14\r\n640.0\r\n24\r\n480.0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
0\r\nIMAGEDEF\r\n5\r\n777\r\n1\r\nassets/site.png\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
        assert_eq!(doc.layer_table_order, vec!["0", "A-WALL"]);
        assert_eq!(
            doc.linetype_table_order,
            vec!["BYBLOCK", "BYLAYER", "DASHED"]
        );
        assert_eq!(
            doc.layer_handle_names.get(&0x1B).map(String::as_str),
            Some("A-WALL")
        );
        assert_eq!(
            doc.style_handle_names.get(&0x2C).map(String::as_str),
            Some("EngText")
        );
        assert_eq!(
            doc.block_handle_names.get(&0x3E).map(String::as_str),
            Some("DoorLeaf")
        );
        assert_eq!(
            doc.image_defs.get(&0x777).map(String::as_str),
            Some("assets/site.png")
        );

        let ents = &doc.layouts[0].entities;
        assert_eq!(ents.len(), 3);

        // Proxy #1: AcDbEntity 330 (0x1F) stayed in owner_handle ONLY and did NOT shift linked_handles!
        assert_eq!(ents[0].common.owner_handle, Some(0x1F));
        match &ents[0].kind {
            CadEntityKind::CustomProxy(p) => {
                assert_eq!(p.dxf_class_name, "XCAD_PROXY_BETA"); // sequential 501, NOT group 91=7!
                assert_eq!(p.dwg_version_code, 29);
                assert_eq!(p.original_data_format, 0);
                assert_eq!(p.proxy_graphics.len(), 16);
                assert_eq!(p.num_entity_bits, 16);
                assert_eq!(p.entity_bits, vec![0xCA, 0xFE]);
                assert_eq!(p.linked_handles, vec![0x201, 0, 0x203, 0x204]);
            }
            other => panic!("expected CustomProxy #1, got {other:?}"),
        }

        // Proxy #2: group 70 == 1 (DXF format), 95 == 0 falls back to $ACADVER AC1024 -> 29, 160/161 tags work!
        match &ents[1].kind {
            CadEntityKind::CustomProxy(p) => {
                assert_eq!(p.dxf_class_name, "XCAD_PROXY_ALPHA");
                assert_eq!(p.dwg_version_code, 29);
                assert_eq!(p.original_data_format, 1);
                assert_eq!(p.proxy_graphics.len(), 8);
                assert_eq!(p.num_entity_bits, 8);
                assert_eq!(p.entity_bits, vec![0x42]);
                assert!(p.linked_handles.is_empty());
            }
            other => panic!("expected CustomProxy #2, got {other:?}"),
        }

        // IMAGE entity
        match &ents[2].kind {
            CadEntityKind::RasterImage(img) => {
                assert_eq!(img.ins_pt, [100.0, 200.0, 0.0]);
                assert_eq!(img.u_vec, [2.0, 0.0, 0.0]);
                assert_eq!(img.v_vec, [0.0, 2.0, 0.0]);
                assert_eq!(img.image_size, [640.0, 480.0]);
                assert_eq!(img.imagedef_handle, 0x777);
                assert_eq!(img.display_flags, 12);
                assert!(img.clipping_enabled);
                assert_eq!(img.fade, 25);
                assert!(img.clip_inverted);
                assert_eq!(img.clip_boundary_type, 1);
                assert_eq!(img.clip_verts, vec![[0.0, 0.0], [640.0, 480.0]]);
            }
            other => panic!("expected RasterImage, got {other:?}"),
        }
    }

    #[test]
    fn dxf_proxy_accepts_post_94_group_95_masked_low_byte_and_group_70() {
        // AutoCAD DXF often emits group 95 (packed `(maint << 8) | dwg_ver`, e.g. `0x0117 = 279` -> R2000 `23`)
        // and group 70 (`1` = DXF format) AFTER `94: 0`!
        let dxf = "\
0\r\nSECTION\r\n2\r\nCLASSES\r\n\
0\r\nCLASS\r\n1\r\nXCAD_POST94_PROXY\r\n91\r\n1\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nACAD_PROXY_ENTITY\r\n5\r\nD1\r\n100\r\nAcDbEntity\r\n8\r\n0\r\n\
100\r\nAcDbProxyEntity\r\n90\r\n498\r\n91\r\n500\r\n\
93\r\n8\r\n310\r\n42\r\n\
330\r\n10\r\n94\r\n0\r\n\
95\r\n279\r\n70\r\n1\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
        assert_eq!(doc.layouts[0].entities.len(), 1);
        match &doc.layouts[0].entities[0].kind {
            CadEntityKind::CustomProxy(p) => {
                assert_eq!(p.dxf_class_name, "XCAD_POST94_PROXY");
                assert_eq!(
                    p.dwg_version_code, 23,
                    "0x0117 must mask to low byte R2000 (23)"
                );
                assert_eq!(
                    p.original_data_format, 1,
                    "post-94 group 70=1 must be parsed"
                );
                assert_eq!(p.linked_handles, vec![0x10]);
            }
            other => panic!("expected CustomProxy, got {other:?}"),
        }
    }

    #[test]
    fn r15_dxf_dimension_preserves_clone_ins_pt_ocs_rotation_and_extrusion() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n8\r\n0\r\n2\r\n*D63\r\n70\r\n1\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n7550.648538\r\n20\r\n-9702.406035\r\n11\r\n10550.648538\r\n21\r\n-9702.406035\r\n\
0\r\nENDBLK\r\n8\r\n0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nDIMENSION\r\n5\r\n439\r\n8\r\n0\r\n2\r\n*D63\r\n\
10\r\n-6300.0\r\n20\r\n2500.0\r\n30\r\n0.0\r\n\
12\r\n-16850.648538\r\n22\r\n12202.406535\r\n32\r\n0.0\r\n\
41\r\n1.0\r\n42\r\n3000.0\r\n\
51\r\n45.0\r\n53\r\n30.0\r\n54\r\n90.0\r\n\
210\r\n0.0\r\n220\r\n0.0\r\n230\r\n-1.0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF DIMENSION parse must succeed");
        let model = doc.layouts.iter().find(|l| !l.is_paper).expect("Model");
        assert_eq!(model.entities.len(), 1);
        let ent = &model.entities[0];
        assert_eq!(ent.common.extrusion, [0.0, 0.0, -1.0]);
        match &ent.kind {
            CadEntityKind::Insert {
                block_name,
                ins_pt,
                scale,
                rotation_rad,
                ..
            } => {
                assert_eq!(block_name, "*D63");
                assert!((ins_pt[0] - (-16850.648538)).abs() < 1e-6);
                assert!((ins_pt[1] - 12202.406535).abs() < 1e-6);
                assert_eq!(
                    *scale,
                    [1.0, 1.0, 1.0],
                    "DXF group 42 actual_measurement must not distort scale"
                );
                assert!((rotation_rad - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
            }
            other => panic!("expected Insert, got {other:?}"),
        }
    }

    #[test]
    fn r16_dxf_parses_tilemode_strict_pext_and_layout_plot_limits_extents() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n\
9\r\n$TILEMODE\r\n70\r\n0\r\n\
9\r\n$PEXTMIN\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
9\r\n$PEXTMAX\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n5\r\n70\r\n330\r\n71\r\n8\r\n0\r\n2\r\n*Paper_Space\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
0\r\nENDBLK\r\n8\r\n0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
0\r\nLAYOUT\r\n5\r\n80\r\n\
100\r\nAcDbPlotSettings\r\n\
44\r\n297.0\r\n45\r\n210.0\r\n72\r\n0\r\n\
100\r\nAcDbLayout\r\n\
1\r\nLayout1\r\n71\r\n1\r\n\
10\r\n0.0\r\n20\r\n0.0\r\n11\r\n12.0\r\n21\r\n9.0\r\n\
14\r\n1.0\r\n24\r\n1.0\r\n15\r\n11.0\r\n25\r\n8.0\r\n\
330\r\n71\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
        assert_eq!(doc.header.tilemode, 0, "$TILEMODE=0 must be parsed");
        assert_eq!(
            doc.header.pextmin, None,
            "zero-span $PEXTMIN/$PEXTMAX [0,0,0] must normalize to None"
        );
        assert_eq!(doc.header.pextmax, None);
        let meta = doc
            .layout_meta
            .get("*PAPER_SPACE")
            .expect("LAYOUT metadata must be recorded for *Paper_Space");
        assert_eq!(meta.paper_size, Some([297.0, 210.0]));
        assert_eq!(meta.plot_paper_units, Some(0));
        assert_eq!(meta.lim_min, Some([0.0, 0.0]));
        assert_eq!(meta.lim_max, Some([12.0, 9.0]));
        assert_eq!(meta.ext_min, Some([1.0, 1.0]));
        assert_eq!(meta.ext_max, Some([11.0, 8.0]));
    }

    #[test]
    fn r16_dxf_unresolved_paper_layouts_do_not_clobber_each_other_meta() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
0\r\nLAYOUT\r\n5\r\n80\r\n\
100\r\nAcDbPlotSettings\r\n\
44\r\n420.0\r\n45\r\n297.0\r\n72\r\n1\r\n\
100\r\nAcDbLayout\r\n\
1\r\nLayoutA\r\n71\r\n1\r\n\
10\r\n0.0\r\n20\r\n0.0\r\n11\r\n420.0\r\n21\r\n297.0\r\n\
330\r\nAAA1\r\n\
0\r\nLAYOUT\r\n5\r\n81\r\n\
100\r\nAcDbPlotSettings\r\n\
44\r\n841.0\r\n45\r\n594.0\r\n72\r\n1\r\n\
100\r\nAcDbLayout\r\n\
1\r\nLayoutB\r\n71\r\n2\r\n\
10\r\n0.0\r\n20\r\n0.0\r\n11\r\n841.0\r\n21\r\n594.0\r\n\
330\r\nBBB2\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
        assert!(
            !doc.layout_meta.contains_key("*PAPER_SPACE"),
            "unresolved layout block handles must not write under shared *PAPER_SPACE fallback key"
        );
        let meta_a = doc
            .layout_meta
            .get("LAYOUTA")
            .expect("LayoutA metadata must be preserved");
        let meta_b = doc
            .layout_meta
            .get("LAYOUTB")
            .expect("LayoutB metadata must be preserved");
        assert_eq!(meta_a.lim_max, Some([420.0, 297.0]));
        assert_eq!(meta_b.lim_max, Some([841.0, 594.0]));
    }

    #[test]
    fn r18_dxf_style_acad_xdata_isolates_annotative_and_parses_1071_and_mtext_spacing() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nTABLES\r\n\
0\r\nTABLE\r\n2\r\nSTYLE\r\n\
0\r\nSTYLE\r\n2\r\nBoldSong\r\n3\r\nsimsun.ttc\r\n4\r\n\r\n40\r\n0.0\r\n41\r\n1.0\r\n50\r\n0.0\r\n\
1001\r\nAcadAnnotative\r\n1000\r\nAnnotativeData\r\n1071\r\n50331648\r\n\
1001\r\nACAD\r\n1000\r\nSimSun\r\n1071\r\n33554432\r\n\
0\r\nENDTAB\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nMTEXT\r\n5\r\n12A\r\n8\r\n0\r\n7\r\nBoldSong\r\n\
10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n40\r\n100.0\r\n41\r\n500.0\r\n\
71\r\n1\r\n73\r\n2\r\n44\r\n1.25\r\n1\r\nLine1\\PLine2\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
        let meta = doc
            .style_meta
            .get("BOLDSONG")
            .expect("ACAD 1000 ttf_family must be parsed");
        assert_eq!(
            meta.ttf_family, "SimSun",
            "AcadAnnotative 1000 must be ignored"
        );
        let flags = doc
            .style_font_flags
            .get("BOLDSONG")
            .expect("ACAD 1071 bold flag must be parsed");
        assert!(flags.bold);
        assert!(
            !flags.italic,
            "AcadAnnotative 1071 italic bit must be ignored"
        );
        let ls = doc
            .mtext_line_spacing
            .get(&0x12A)
            .expect("MTEXT 73/44 line spacing must be recorded");
        assert_eq!(ls.style, 2);
        assert!((ls.factor - 1.25).abs() < 1e-6);
    }

    #[test]
    fn r19_dxf_parses_ucsicon_header_vport_74_and_paper_viewport_id1() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n\
9\r\n$UCSICON\r\n70\r\n0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nTABLES\r\n\
0\r\nTABLE\r\n2\r\nVPORT\r\n\
0\r\nVPORT\r\n2\r\n*Active\r\n74\r\n3\r\n\
0\r\nENDTAB\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n10\r\n21\r\n0\r\n\
0\r\nVIEWPORT\r\n5\r\n55\r\n67\r\n1\r\n410\r\nSheetOff\r\n68\r\n1\r\n69\r\n1\r\n74\r\n0\r\n10\r\n100\r\n20\r\n100\r\n40\r\n200\r\n41\r\n150\r\n45\r\n150\r\n\
0\r\nVIEWPORT\r\n5\r\n56\r\n67\r\n1\r\n410\r\nSheetOn\r\n68\r\n1\r\n69\r\n1\r\n90\r\n32\r\n10\r\n100\r\n20\r\n100\r\n40\r\n200\r\n41\r\n150\r\n45\r\n150\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
        assert_eq!(doc.header.ucsicon, 0, "$UCSICON=0 must be parsed");
        assert_eq!(
            doc.layout_meta
                .get("*MODEL_SPACE")
                .and_then(|m| m.ucsicon_off),
            Some(false),
            "*Active VPORT 74=3 must override Model ucsicon_off=false"
        );
        assert_eq!(
            doc.layout_meta.get("SHEETOFF").and_then(|m| m.ucsicon_off),
            Some(true),
            "Paper VIEWPORT(id=1) 74=0 must set ucsicon_off=true"
        );
        assert_eq!(
            doc.layout_meta.get("SHEETON").and_then(|m| m.ucsicon_off),
            Some(false),
            "Paper VIEWPORT(id=1) 90=0x20 must set ucsicon_off=false"
        );
    }

    #[test]
    fn r19_dxf_preserves_vport_ucsicon_with_model_layout_and_handleless_paper_viewports() {
        let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n\
9\r\n$UCSICON\r\n70\r\n1\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nTABLES\r\n\
0\r\nTABLE\r\n2\r\nVPORT\r\n\
0\r\nVPORT\r\n2\r\n*Active\r\n74\r\n0\r\n\
0\r\nENDTAB\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n10\r\n21\r\n0\r\n\
0\r\nVIEWPORT\r\n67\r\n1\r\n410\r\nSheetOff\r\n68\r\n1\r\n69\r\n1\r\n74\r\n0\r\n10\r\n100\r\n20\r\n100\r\n40\r\n200\r\n41\r\n150\r\n45\r\n150\r\n\
0\r\nVIEWPORT\r\n67\r\n1\r\n410\r\nSheetOn\r\n68\r\n1\r\n69\r\n1\r\n90\r\n32\r\n10\r\n100\r\n20\r\n100\r\n40\r\n200\r\n41\r\n150\r\n45\r\n150\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
0\r\nLAYOUT\r\n5\r\n200\r\n100\r\nAcDbPlotSettings\r\n44\r\n420.0\r\n45\r\n297.0\r\n72\r\n1\r\n100\r\nAcDbLayout\r\n1\r\nModel\r\n71\r\n0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
        assert_eq!(doc.header.ucsicon, 1);
        assert_eq!(
            doc.layout_meta
                .get("*MODEL_SPACE")
                .and_then(|m| m.ucsicon_off),
            Some(true),
            "OBJECTS -> LAYOUT(Model) must preserve *Active VPORT 74=0 ucsicon_off=true"
        );
        assert_eq!(
            doc.layout_meta.get("MODEL").and_then(|m| m.ucsicon_off),
            Some(true),
            "MODEL layout_meta must preserve *Active VPORT 74=0 ucsicon_off=true"
        );
        assert_eq!(
            doc.layout_meta.get("SHEETOFF").and_then(|m| m.ucsicon_off),
            Some(true),
            "handleless Paper VIEWPORT(id=1) 74=0 must not collide with second handleless viewport"
        );
        assert_eq!(
            doc.layout_meta.get("SHEETON").and_then(|m| m.ucsicon_off),
            Some(false),
            "handleless Paper VIEWPORT(id=1) 90=0x20 must preserve ucsicon_off=false"
        );
        for layout in &doc.layouts {
            for ent in &layout.entities {
                if let CadEntityKind::Viewport(vp) = &ent.kind {
                    assert!(
                        !vp.frozen_layers.iter().any(|s| s.starts_with("#UCSICON:")),
                        "internal #UCSICON marker must be stripped from frozen_layers"
                    );
                }
            }
        }
    }

    #[test]
    fn r19_dxf_paper_viewport_status_flags_90_takes_precedence_over_74() {
        // Real AutoCAD DXF AcDbViewport(69=1) writes 90=819232 (0xC8020, bit 0x20 = UCSICON ON)
        // alongside 74=0 ("display UCS icon at origin" = false). Group 90 bit 0x20 MUST win over 74.
        let dxf = "\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n10\r\n21\r\n0\r\n\
0\r\nVIEWPORT\r\n5\r\n60\r\n67\r\n1\r\n410\r\nRealAcadOn\r\n68\r\n1\r\n69\r\n1\r\n90\r\n819232\r\n74\r\n0\r\n10\r\n100\r\n20\r\n100\r\n40\r\n200\r\n41\r\n150\r\n45\r\n150\r\n\
0\r\nVIEWPORT\r\n5\r\n61\r\n67\r\n1\r\n410\r\nRealAcadOff\r\n68\r\n1\r\n69\r\n1\r\n90\r\n819200\r\n74\r\n1\r\n10\r\n100\r\n20\r\n100\r\n40\r\n200\r\n41\r\n150\r\n45\r\n150\r\n\
0\r\nVIEWPORT\r\n5\r\n62\r\n67\r\n1\r\n410\r\nLegacyFallbackOff\r\n68\r\n1\r\n69\r\n1\r\n74\r\n0\r\n10\r\n100\r\n20\r\n100\r\n40\r\n200\r\n41\r\n150\r\n45\r\n150\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

        let doc = parse_dxf_bytes(dxf.as_bytes()).expect("DXF parse must succeed");
        assert_eq!(
            doc.layout_meta
                .get("REALACADON")
                .and_then(|m| m.ucsicon_off),
            Some(false),
            "VIEWPORT(69=1, 90=819232, 74=0) must resolve ucsicon_off=false via group 90 bit 0x20"
        );
        assert_eq!(
            doc.layout_meta
                .get("REALACADOFF")
                .and_then(|m| m.ucsicon_off),
            Some(true),
            "VIEWPORT(69=1, 90=819200, 74=1) must resolve ucsicon_off=true via group 90 bit 0x20"
        );
        assert_eq!(
            doc.layout_meta
                .get("LEGACYFALLBACKOFF")
                .and_then(|m| m.ucsicon_off),
            Some(true),
            "VIEWPORT(69=1, 74=0) without group 90 must still fall back to group 74"
        );
    }
}
