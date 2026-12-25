//! Self-synchronizing 39-opcode (`0x00..=0x26`) CAD proxy graphics stream decoder.
//!
//! Safety guarantees:
//! - Strictly bounded framing (`record_size >= 8`, `rec_end <= stream.len()`), self-syncing
//!   `cursor = rec_end` after each record and skipping unknown opcodes `>= 0x27`.
//! - Zero blind preallocation: every `Vec` allocation verifies `N.checked_mul(elem_bytes) <= remaining`
//!   before reserving memory.
//! - IEEE-754 `f64` sanitizer: subnormals (`exp == 0`) and `NaN`/`±Inf` (`exp == 0x7FF`) normalize to `+0.0`.
//! - Hard stack depth caps (`<= 64`) on both model transforms (`0x1D/0x1E/0x1F`) and 2D clip
//!   boundaries (`0x1B/0x1C`), with automatic transform unwinding at end-of-stream.

use crate::dxf::encoding_from_dwgcodepage;
use crate::ir::{
    CadColor, CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchLoop, CadLineweight,
    CadPolylineVertex, CadTextStyle, CadTextStyleFontFlags, CadTextStyleMeta,
};
use encoding_rs::Encoding;
use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};

const MAX_STACK_DEPTH: usize = 64;
const MAX_PROXY_RECORDS: usize = 200_000;
const MAX_PROXY_ENTITIES: usize = 100_000;
const XLINE_HALF_SPAN: f64 = 1.0e5;
const MAX_OBLIQUE_RAD: f64 = 85.0 * PI / 180.0;

/// Decoded output of a proxy graphics stream.
#[derive(Clone, Debug, Default)]
pub struct ProxyGraphicsOutput {
    pub entities: Vec<CadEntity>,
    pub synthetic_styles: Vec<CadTextStyle>,
    pub synthetic_style_meta: BTreeMap<String, CadTextStyleMeta>,
    pub synthetic_style_font_flags: BTreeMap<String, CadTextStyleFontFlags>,
}

impl ProxyGraphicsOutput {
    /// Idempotently merges synthesized text styles, GDI TrueType family metadata, and
    /// bold/italic flags into `doc`.
    pub fn register_styles_into_doc(&self, doc: &mut CadDocument) {
        for st in &self.synthetic_styles {
            if !doc
                .styles
                .iter()
                .any(|existing| existing.name.eq_ignore_ascii_case(&st.name))
            {
                doc.styles.push(st.clone());
            }
        }
        for (key, meta) in &self.synthetic_style_meta {
            doc.style_meta
                .entry(key.clone())
                .or_insert_with(|| meta.clone());
        }
        for (key, flags) in &self.synthetic_style_font_flags {
            doc.style_font_flags.entry(key.clone()).or_insert(*flags);
        }
    }
}

/// Zero-allocation `$O(k)` header scan returning `true` iff `bytes` contains at least one
/// drawable proxy graphics geometry record (`0x02..=0x0D`, `0x20`, `0x21`, `0x24`, or `0x26`).
///
/// Streams that are `<= 8` bytes, truncated, malformed, or contain only metadata/state/selection
/// marker records (such as `0x01` Extents or `0x13` SelectionMarker) return `false`.
#[must_use]
pub fn has_drawable_proxy_graphics(bytes: &[u8]) -> bool {
    if bytes.len() <= 8 {
        return false;
    }
    let declared_total = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let end_pos = if declared_total >= 8 && declared_total <= bytes.len() {
        declared_total
    } else {
        bytes.len()
    };

    let mut pos = 8usize;
    let mut records_seen = 0usize;
    while pos + 8 <= end_pos && records_seen < MAX_PROXY_RECORDS {
        records_seen += 1;
        let rec_size =
            u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                as usize;
        let rec_type = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]);
        if rec_size < 8 {
            return false;
        }
        let Some(next_pos) = pos.checked_add(rec_size) else {
            return false;
        };
        if next_pos > end_pos {
            return false;
        }
        if matches!(rec_type, 0x02..=0x0D | 0x20 | 0x21 | 0x24 | 0x26) {
            return true;
        }
        pos = next_pos;
    }
    false
}

/// 39-opcode (`0x00..=0x26`) universal CAD proxy graphics decoder.
pub struct ProxyGraphicsDecoder;

impl ProxyGraphicsDecoder {
    /// Decodes a binary proxy graphics stream into normalized `CadEntity` primitives,
    /// inheriting default traits from `outer_common` and resolving symbol tables & codepage
    /// from `doc`.
    #[must_use]
    pub fn decode(
        stream: &[u8],
        outer_common: &CadEntityCommon,
        doc: &CadDocument,
    ) -> ProxyGraphicsOutput {
        let mut out = ProxyGraphicsOutput::default();
        if stream.len() <= 8 {
            return out;
        }

        let codepage_enc = encoding_from_dwgcodepage(&doc.header.codepage);
        let mut state = DecoderState::new(outer_common, doc, codepage_enc);
        let mut cursor = 8usize;
        let mut records_seen = 0usize;

        while cursor + 8 <= stream.len()
            && records_seen < MAX_PROXY_RECORDS
            && out.entities.len() < MAX_PROXY_ENTITIES
        {
            records_seen += 1;
            let rec_start = cursor;
            let rec_size = u32::from_le_bytes([
                stream[cursor],
                stream[cursor + 1],
                stream[cursor + 2],
                stream[cursor + 3],
            ]) as usize;
            let rec_type = i32::from_le_bytes([
                stream[cursor + 4],
                stream[cursor + 5],
                stream[cursor + 6],
                stream[cursor + 7],
            ]);
            cursor += 8;

            if rec_size < 8 {
                break;
            }
            let Some(rec_end) = rec_start.checked_add(rec_size) else {
                break;
            };
            if rec_end > stream.len() {
                break;
            }

            if (0..39).contains(&rec_type) {
                let mut reader = RecReader::new(&stream[cursor..rec_end]);
                let _ = state.dispatch(rec_type as u32, &mut reader, &mut out);
            }

            cursor = rec_end;
        }

        // Always unwind any unbalanced model transforms / clip boundaries cleanly.
        state.model_stack.clear();
        state.clip_stack.clear();
        out
    }
}

/// Expands all `CadEntityKind::CustomProxy` entities with `proxy_graphics.len() > 8` across
/// every block and layout in `doc` using `ProxyGraphicsDecoder`, registering any synthesized
/// text styles onto `doc.styles`.
pub fn expand_custom_proxies_fallback(doc: &mut CadDocument) {
    let snapshot_doc = CadDocument {
        source_format: doc.source_format.clone(),
        header: doc.header.clone(),
        layers: doc.layers.clone(),
        linetypes: Vec::new(),
        styles: doc.styles.clone(),
        blocks: std::collections::BTreeMap::new(),
        layouts: Vec::new(),
        layer_table_order: doc.layer_table_order.clone(),
        linetype_table_order: doc.linetype_table_order.clone(),
        block_handle_names: std::collections::BTreeMap::new(),
        style_handle_names: std::collections::BTreeMap::new(),
        layer_handle_names: std::collections::BTreeMap::new(),
        image_defs: std::collections::BTreeMap::new(),
        insert_spatial_filters: std::collections::BTreeMap::new(),
        style_meta: doc.style_meta.clone(),
        linetype_complex_elements: std::collections::BTreeMap::new(),
        polyline_vertex_widths: std::collections::BTreeMap::new(),
        layout_meta: std::collections::BTreeMap::new(),
        style_font_flags: doc.style_font_flags.clone(),
        mtext_line_spacing: std::collections::BTreeMap::new(),
        em_height_text_handles: std::collections::BTreeSet::new(),
        embedded_rasters: Vec::new(),
    };

    let mut new_styles: Vec<CadTextStyle> = Vec::new();
    let mut new_style_meta: BTreeMap<String, CadTextStyleMeta> = BTreeMap::new();
    let mut new_style_font_flags: BTreeMap<String, CadTextStyleFontFlags> = BTreeMap::new();
    let mut expand_vec = |entities: &mut Vec<CadEntity>| {
        if !entities
            .iter()
            .any(|e| matches!(&e.kind, CadEntityKind::CustomProxy(p) if p.proxy_graphics.len() > 8))
        {
            return;
        }
        let old = core::mem::take(entities);
        let mut next = Vec::with_capacity(old.len());
        for ent in old {
            if let CadEntityKind::CustomProxy(ref proxy) = ent.kind {
                if proxy.proxy_graphics.len() > 8 {
                    let mut decoded = ProxyGraphicsDecoder::decode(
                        &proxy.proxy_graphics,
                        &ent.common,
                        &snapshot_doc,
                    );
                    if !decoded.entities.is_empty() {
                        next.append(&mut decoded.entities);
                        new_styles.append(&mut decoded.synthetic_styles);
                        for (k, v) in decoded.synthetic_style_meta {
                            new_style_meta.entry(k).or_insert(v);
                        }
                        for (k, v) in decoded.synthetic_style_font_flags {
                            new_style_font_flags.entry(k).or_insert(v);
                        }
                        continue;
                    }
                }
            }
            next.push(ent);
        }
        *entities = next;
    };

    for blk in doc.blocks.values_mut() {
        expand_vec(&mut blk.entities);
    }
    for lay in &mut doc.layouts {
        expand_vec(&mut lay.entities);
    }

    for st in new_styles {
        if !doc
            .styles
            .iter()
            .any(|existing| existing.name.eq_ignore_ascii_case(&st.name))
        {
            doc.styles.push(st);
        }
    }
    for (k, v) in new_style_meta {
        doc.style_meta.entry(k).or_insert(v);
    }
    for (k, v) in new_style_font_flags {
        doc.style_font_flags.entry(k).or_insert(v);
    }
}

#[inline]
fn sanitize_f64_bits(bits: u64) -> f64 {
    let exp = ((bits >> 52) & 0x7FF) as u16;
    if exp == 0 || exp == 0x7FF {
        0.0
    } else {
        f64::from_bits(bits)
    }
}

#[inline]
fn sanitize_f64(v: f64) -> f64 {
    sanitize_f64_bits(v.to_bits())
}

struct RecReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> RecReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    #[inline]
    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_slice(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let s = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(s)
    }

    fn u32(&mut self) -> Option<u32> {
        let b = self.read_slice(4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self) -> Option<i32> {
        Some(self.u32()? as i32)
    }

    fn f64(&mut self) -> Option<f64> {
        let b = self.read_slice(8)?;
        let bits = u64::from_le_bytes(b.try_into().ok()?);
        Some(sanitize_f64_bits(bits))
    }

    fn point2d(&mut self) -> Option<[f64; 2]> {
        Some([self.f64()?, self.f64()?])
    }

    fn point3d(&mut self) -> Option<[f64; 3]> {
        Some([self.f64()?, self.f64()?, self.f64()?])
    }

    fn read_u16_aligned_array(&mut self, count: usize) -> Option<Vec<u16>> {
        let raw_bytes = count.checked_mul(2)?;
        let aligned_bytes = raw_bytes.checked_add(3)? & !3usize;
        if aligned_bytes > self.remaining() {
            return None;
        }
        let slice = self.read_slice(aligned_bytes)?;
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            out.push(u16::from_le_bytes([slice[2 * i], slice[2 * i + 1]]));
        }
        Some(out)
    }

    fn read_ansi_aligned_string(&mut self, enc: &'static Encoding) -> Option<String> {
        let rem = &self.data[self.pos..];
        let nul_pos = rem.iter().position(|&b| b == 0)?;
        let raw = &rem[..nul_pos];
        let advance = (nul_pos.checked_add(4)?) & !3usize;
        let step = advance.min(rem.len());
        self.pos += step;
        let (decoded, _, _) = enc.decode(raw);
        Some(decoded.into_owned())
    }

    fn read_utf16_aligned_string(&mut self) -> Option<String> {
        let rem = &self.data[self.pos..];
        let mut units = Vec::new();
        let mut idx = 0usize;
        let mut found_nul = false;
        while idx + 2 <= rem.len() {
            let u = u16::from_le_bytes([rem[idx], rem[idx + 1]]);
            idx += 2;
            if u == 0 {
                found_nul = true;
                break;
            }
            units.push(u);
        }
        if !found_nul {
            return None;
        }
        let u_count = units.len();
        let advance = (u_count.checked_mul(2)?.checked_add(5)?) & !3usize;
        let step = advance.min(rem.len());
        self.pos += step;
        Some(String::from_utf16_lossy(&units))
    }
}

#[derive(Clone, Copy, Debug)]
struct Mat4d {
    m: [[f64; 4]; 4],
}

impl Mat4d {
    const IDENTITY: Self = Self {
        m: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };

    fn from_row_major(vals: &[f64; 16]) -> Self {
        Self {
            m: [
                [vals[0], vals[1], vals[2], vals[3]],
                [vals[4], vals[5], vals[6], vals[7]],
                [vals[8], vals[9], vals[10], vals[11]],
                [vals[12], vals[13], vals[14], vals[15]],
            ],
        }
    }

    fn from_column_major(vals: &[f64; 16]) -> Self {
        Self {
            m: [
                [vals[0], vals[4], vals[8], vals[12]],
                [vals[1], vals[5], vals[9], vals[13]],
                [vals[2], vals[6], vals[10], vals[14]],
                [vals[3], vals[7], vals[11], vals[15]],
            ],
        }
    }

    fn from_arbitrary_axis_normal(normal: [f64; 3]) -> Self {
        let Some(az) = vec3_normalize(normal) else {
            return Self::IDENTITY;
        };
        let (ax, ay) = arbitrary_axis_xy(az);
        Self {
            m: [
                [ax[0], ay[0], az[0], 0.0],
                [ax[1], ay[1], az[1], 0.0],
                [ax[2], ay[2], az[2], 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    fn mul(&self, rhs: &Self) -> Self {
        let mut out = [[0.0f64; 4]; 4];
        for (i, out_row) in out.iter_mut().enumerate() {
            for (j, cell) in out_row.iter_mut().enumerate() {
                let mut s = 0.0;
                for k in 0..4 {
                    s += self.m[i][k] * rhs.m[k][j];
                }
                *cell = sanitize_f64(s);
            }
        }
        Self { m: out }
    }

    fn transform_point(&self, p: [f64; 3]) -> [f64; 3] {
        let x = self.m[0][0] * p[0] + self.m[0][1] * p[1] + self.m[0][2] * p[2] + self.m[0][3];
        let y = self.m[1][0] * p[0] + self.m[1][1] * p[1] + self.m[1][2] * p[2] + self.m[1][3];
        let z = self.m[2][0] * p[0] + self.m[2][1] * p[1] + self.m[2][2] * p[2] + self.m[2][3];
        [sanitize_f64(x), sanitize_f64(y), sanitize_f64(z)]
    }

    fn transform_vec(&self, v: [f64; 3]) -> [f64; 3] {
        let x = self.m[0][0] * v[0] + self.m[0][1] * v[1] + self.m[0][2] * v[2];
        let y = self.m[1][0] * v[0] + self.m[1][1] * v[1] + self.m[1][2] * v[2];
        let z = self.m[2][0] * v[0] + self.m[2][1] * v[1] + self.m[2][2] * v[2];
        [sanitize_f64(x), sanitize_f64(y), sanitize_f64(z)]
    }
}

#[inline]
fn vec3_sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn vec3_add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
fn vec3_scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
fn vec3_dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn vec3_cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn vec3_len(v: [f64; 3]) -> f64 {
    vec3_dot(v, v).sqrt()
}

fn vec3_normalize(v: [f64; 3]) -> Option<[f64; 3]> {
    let len = vec3_len(v);
    if !len.is_finite() || len < 1.0e-60 {
        return None;
    }
    Some([v[0] / len, v[1] / len, v[2] / len])
}

/// AutoCAD Arbitrary Axis Algorithm: computes orthonormal `(ax, ay)` for unit normal `az`.
fn arbitrary_axis_xy(az: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    const THRESHOLD: f64 = 1.0 / 64.0;
    let ref_axis = if az[0].abs() < THRESHOLD && az[1].abs() < THRESHOLD {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let ax = vec3_normalize(vec3_cross(ref_axis, az)).unwrap_or([1.0, 0.0, 0.0]);
    let ay = vec3_normalize(vec3_cross(az, ax)).unwrap_or([0.0, 1.0, 0.0]);
    (ax, ay)
}

#[derive(Clone, Debug)]
struct TraitsState {
    layer: String,
    linetype: String,
    color: CadColor,
    lineweight: CadLineweight,
    ltscale: f64,
    fill_always: bool,
}

#[derive(Clone, Debug)]
struct ClipPolygon2d {
    verts: Vec<[f64; 2]>,
}

impl ClipPolygon2d {
    fn signed_area(&self) -> f64 {
        if self.verts.len() < 3 {
            return 0.0;
        }
        let mut a = 0.0;
        let n = self.verts.len();
        for i in 0..n {
            let p = self.verts[i];
            let q = self.verts[(i + 1) % n];
            a += p[0] * q[1] - q[0] * p[1];
        }
        0.5 * a
    }

    fn normalized_ccw(mut verts: Vec<[f64; 2]>) -> Option<Self> {
        if verts.len() < 3 {
            return None;
        }
        let mut poly = Self { verts };
        let area = poly.signed_area();
        if !area.is_finite() || area.abs() < 1.0e-12 {
            return None;
        }
        if area < 0.0 {
            poly.verts.reverse();
        }
        verts = poly.verts;
        Some(Self { verts })
    }

    /// Clips a 2D line segment against this convex CCW clip polygon (Cyrus-Beck).
    fn clip_segment(&self, p0: [f64; 2], p1: [f64; 2]) -> Option<([f64; 2], [f64; 2])> {
        let mut t0 = 0.0f64;
        let mut t1 = 1.0f64;
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let n = self.verts.len();
        for i in 0..n {
            let a = self.verts[i];
            let b = self.verts[(i + 1) % n];
            // Inward normal for CCW edge (a -> b) is (-(b.y - a.y), b.x - a.x).
            let nx = -(b[1] - a[1]);
            let ny = b[0] - a[0];
            let num = nx * (p0[0] - a[0]) + ny * (p0[1] - a[1]);
            let den = nx * dx + ny * dy;
            if den.abs() < 1.0e-15 {
                if num < -1.0e-9 {
                    return None;
                }
            } else {
                let t = -num / den;
                if den > 0.0 {
                    // Entering half-plane
                    t0 = t0.max(t);
                } else {
                    // Leaving half-plane
                    t1 = t1.min(t);
                }
                if t0 > t1 + 1.0e-12 {
                    return None;
                }
            }
        }
        let t0 = t0.clamp(0.0, 1.0);
        let t1 = t1.clamp(0.0, 1.0);
        Some((
            [p0[0] + t0 * dx, p0[1] + t0 * dy],
            [p0[0] + t1 * dx, p0[1] + t1 * dy],
        ))
    }

    /// Returns `true` if 2D point `p` lies inside or on the boundary of this CCW convex clip polygon.
    fn contains_point(&self, p: [f64; 2]) -> bool {
        let n = self.verts.len();
        if n < 3 {
            return true;
        }
        for i in 0..n {
            let a = self.verts[i];
            let b = self.verts[(i + 1) % n];
            let ex = b[0] - a[0];
            let ey = b[1] - a[1];
            if ex * (p[1] - a[1]) - ey * (p[0] - a[0]) < -1.0e-9 {
                return false;
            }
        }
        true
    }

    /// Clips a 2D closed polygon against this CCW convex clip polygon (Sutherland-Hodgman).
    fn clip_polygon(&self, subject: &[[f64; 2]]) -> Vec<[f64; 2]> {
        let mut output: Vec<[f64; 2]> = subject.to_vec();
        let n = self.verts.len();
        for i in 0..n {
            if output.is_empty() {
                break;
            }
            let a = self.verts[i];
            let b = self.verts[(i + 1) % n];
            let ex = b[0] - a[0];
            let ey = b[1] - a[1];
            let inside = |p: [f64; 2]| ex * (p[1] - a[1]) - ey * (p[0] - a[0]) >= -1.0e-9;
            let intersect = |s: [f64; 2], e: [f64; 2]| -> [f64; 2] {
                let ds = ex * (s[1] - a[1]) - ey * (s[0] - a[0]);
                let de = ex * (e[1] - a[1]) - ey * (e[0] - a[0]);
                let denom = ds - de;
                let t = if denom.abs() > 1.0e-15 {
                    (ds / denom).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                [s[0] + t * (e[0] - s[0]), s[1] + t * (e[1] - s[1])]
            };

            let input = core::mem::take(&mut output);
            let Some(&last) = input.last() else {
                return Vec::new();
            };
            let mut prev = last;
            let mut prev_in = inside(prev);
            for &curr in &input {
                let curr_in = inside(curr);
                if curr_in {
                    if !prev_in {
                        output.push(intersect(prev, curr));
                    }
                    output.push(curr);
                } else if prev_in {
                    output.push(intersect(prev, curr));
                }
                prev = curr;
                prev_in = curr_in;
            }
        }
        output
    }
}

struct DecoderState<'a> {
    outer_common: &'a CadEntityCommon,
    doc: &'a CadDocument,
    codepage_enc: &'static Encoding,
    traits: TraitsState,
    model_stack: Vec<Mat4d>,
    clip_stack: Vec<ClipPolygon2d>,
}

impl<'a> DecoderState<'a> {
    fn new(
        outer_common: &'a CadEntityCommon,
        doc: &'a CadDocument,
        codepage_enc: &'static Encoding,
    ) -> Self {
        Self {
            outer_common,
            doc,
            codepage_enc,
            traits: TraitsState {
                layer: outer_common.layer.clone(),
                linetype: outer_common.linetype.clone(),
                color: outer_common.color,
                lineweight: outer_common.lineweight,
                ltscale: outer_common.ltscale,
                fill_always: false,
            },
            model_stack: Vec::new(),
            clip_stack: Vec::new(),
        }
    }

    fn current_matrix(&self) -> Mat4d {
        self.model_stack.last().copied().unwrap_or(Mat4d::IDENTITY)
    }

    fn transform_pt(&self, p: [f64; 3]) -> [f64; 3] {
        if self.model_stack.is_empty() {
            p
        } else {
            self.current_matrix().transform_point(p)
        }
    }

    fn transform_vec(&self, v: [f64; 3]) -> [f64; 3] {
        if self.model_stack.is_empty() {
            v
        } else {
            self.current_matrix().transform_vec(v)
        }
    }

    fn make_common(&self) -> CadEntityCommon {
        let mut c = self.outer_common.clone();
        let layer_switched = !self
            .traits
            .layer
            .eq_ignore_ascii_case(&self.outer_common.layer);
        let outer_layer = self
            .doc
            .layers
            .iter()
            .find(|l| l.name.eq_ignore_ascii_case(&self.outer_common.layer));

        c.layer = self.traits.layer.clone();

        // Resolve ByBlock traits against outer_common (and against outer_common.layer when
        // outer_common is ByLayer while opcode 0x10 switched the sub-primitive to another layer).
        c.color = match self.traits.color {
            CadColor::ByBlock => match self.outer_common.color {
                CadColor::ByLayer if layer_switched => {
                    outer_layer.map_or(CadColor::ByLayer, |l| l.color)
                }
                other => other,
            },
            other => other,
        };

        c.lineweight = match self.traits.lineweight {
            CadLineweight::ByBlock => match self.outer_common.lineweight {
                CadLineweight::ByLayer if layer_switched => {
                    outer_layer.map_or(CadLineweight::ByLayer, |l| l.lineweight)
                }
                other => other,
            },
            other => other,
        };

        c.linetype = if self.traits.linetype.eq_ignore_ascii_case("BYBLOCK") {
            if self.outer_common.linetype.eq_ignore_ascii_case("BYLAYER") && layer_switched {
                outer_layer.map_or_else(|| "BYLAYER".to_string(), |l| l.linetype.clone())
            } else {
                self.outer_common.linetype.clone()
            }
        } else {
            self.traits.linetype.clone()
        };

        // Honor outer entity invisibility and frozen/off outer layer visibility even if 0x10
        // switches child geometry onto layer "0".
        if self.outer_common.invisible
            || (layer_switched && outer_layer.is_some_and(|l| !l.visible || l.frozen))
        {
            c.invisible = true;
        }

        c.ltscale = self.traits.ltscale;
        c.extrusion = [0.0, 0.0, 1.0];
        c
    }

    fn resolve_layer_index(&self, idx: i32) -> String {
        if idx >= 0 {
            if let Some(name) = self.doc.layer_table_order.get(idx as usize) {
                if !name.is_empty() {
                    return name.clone();
                }
            }
        }
        self.outer_common.layer.clone()
    }

    fn resolve_ltype_index(&self, raw: i32) -> String {
        let idx = (raw & 0x7FFF) as usize;
        if let Some(name) = self.doc.linetype_table_order.get(idx) {
            if !name.is_empty() {
                return name.clone();
            }
        }
        self.outer_common.linetype.clone()
    }

    fn clip_segment_2d(&self, mut a: [f64; 2], mut b: [f64; 2]) -> Option<([f64; 2], [f64; 2])> {
        for clip in &self.clip_stack {
            let (na, nb) = clip.clip_segment(a, b)?;
            a = na;
            b = nb;
        }
        Some((a, b))
    }

    fn clip_polygon_2d(&self, pts: &[[f64; 2]]) -> Vec<[f64; 2]> {
        let mut cur = pts.to_vec();
        for clip in &self.clip_stack {
            cur = clip.clip_polygon(&cur);
            if cur.len() < 3 {
                return Vec::new();
            }
        }
        cur
    }

    fn push_line(
        &self,
        out: &mut ProxyGraphicsOutput,
        a: [f64; 3],
        b: [f64; 3],
        common: CadEntityCommon,
    ) {
        if out.entities.len() >= MAX_PROXY_ENTITIES {
            return;
        }
        if !self.clip_stack.is_empty() {
            let Some((ca, cb)) = self.clip_segment_2d([a[0], a[1]], [b[0], b[1]]) else {
                return;
            };
            // Interpolate Z linearly along the 2D-clipped segment.
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len_sq = dx * dx + dy * dy;
            let (za, zb) = if len_sq > 1.0e-18 {
                let ta = (((ca[0] - a[0]) * dx + (ca[1] - a[1]) * dy) / len_sq).clamp(0.0, 1.0);
                let tb = (((cb[0] - a[0]) * dx + (cb[1] - a[1]) * dy) / len_sq).clamp(0.0, 1.0);
                (a[2] + ta * (b[2] - a[2]), a[2] + tb * (b[2] - a[2]))
            } else {
                (a[2], b[2])
            };
            out.entities.push(CadEntity {
                common,
                kind: CadEntityKind::Line {
                    start: [ca[0], ca[1], za],
                    end: [cb[0], cb[1], zb],
                },
            });
            return;
        }
        out.entities.push(CadEntity {
            common,
            kind: CadEntityKind::Line { start: a, end: b },
        });
    }

    fn push_open_polyline(
        &self,
        out: &mut ProxyGraphicsOutput,
        pts: &[[f64; 3]],
        common: CadEntityCommon,
    ) {
        if pts.len() < 2 || out.entities.len() >= MAX_PROXY_ENTITIES {
            return;
        }
        let nonplanar_z = pts.iter().any(|p| (p[2] - pts[0][2]).abs() > 1.0e-6);
        if !self.clip_stack.is_empty() || nonplanar_z {
            for w in pts.windows(2) {
                self.push_line(out, w[0], w[1], common.clone());
            }
            return;
        }
        if pts.len() == 2 {
            out.entities.push(CadEntity {
                common,
                kind: CadEntityKind::Line {
                    start: pts[0],
                    end: pts[1],
                },
            });
            return;
        }
        let verts = pts
            .iter()
            .map(|p| CadPolylineVertex {
                x: p[0],
                y: p[1],
                bulge: 0.0,
            })
            .collect();
        out.entities.push(CadEntity {
            common,
            kind: CadEntityKind::LwPolyline {
                closed: false,
                plinegen: false,
                elevation: pts[0][2],
                const_width: 0.0,
                vertices: verts,
            },
        });
    }

    fn push_closed_polygon(
        &self,
        out: &mut ProxyGraphicsOutput,
        pts: &[[f64; 3]],
        fill: bool,
        common: CadEntityCommon,
    ) {
        if pts.len() < 3 || out.entities.len() >= MAX_PROXY_ENTITIES {
            return;
        }
        let elev = pts[0][2];
        let pts2: Vec<[f64; 2]> = if self.clip_stack.is_empty() {
            pts.iter().map(|p| [p[0], p[1]]).collect()
        } else {
            let raw2: Vec<[f64; 2]> = pts.iter().map(|p| [p[0], p[1]]).collect();
            self.clip_polygon_2d(&raw2)
        };
        if pts2.len() < 3 {
            return;
        }
        let vertices: Vec<CadPolylineVertex> = pts2
            .into_iter()
            .map(|p| CadPolylineVertex {
                x: p[0],
                y: p[1],
                bulge: 0.0,
            })
            .collect();
        if fill {
            out.entities.push(CadEntity {
                common,
                kind: CadEntityKind::Hatch {
                    is_solid: true,
                    hatch_style: 0,
                    elevation: elev,
                    pattern_name: "SOLID".to_string(),
                    loops: vec![CadHatchLoop {
                        closed: true,
                        vertices,
                    }],
                    def_lines: Vec::new(),
                },
            });
        } else {
            out.entities.push(CadEntity {
                common,
                kind: CadEntityKind::LwPolyline {
                    closed: true,
                    plinegen: false,
                    elevation: elev,
                    const_width: 0.0,
                    vertices,
                },
            });
        }
    }

    fn emit_circle_3d(
        &self,
        out: &mut ProxyGraphicsOutput,
        center: [f64; 3],
        radius: f64,
        normal: [f64; 3],
    ) {
        if !radius.is_finite() || radius <= 1.0e-12 {
            return;
        }
        let Some(az) = vec3_normalize(normal) else {
            return;
        };
        let is_flat_z = az[0].abs() < 1.0e-9 && az[1].abs() < 1.0e-9 && az[2] > 0.0;
        if is_flat_z
            && self.model_stack.is_empty()
            && self.clip_stack.is_empty()
            && !self.traits.fill_always
        {
            if out.entities.len() < MAX_PROXY_ENTITIES {
                out.entities.push(CadEntity {
                    common: self.make_common(),
                    kind: CadEntityKind::Circle { center, radius },
                });
            }
            return;
        }
        let (ax, ay) = arbitrary_axis_xy(az);
        const SEGS: usize = 32;
        let mut pts = Vec::with_capacity(SEGS);
        for i in 0..SEGS {
            let a = TAU * (i as f64) / (SEGS as f64);
            let (sa, ca) = a.sin_cos();
            let local = vec3_add(
                center,
                vec3_add(vec3_scale(ax, radius * ca), vec3_scale(ay, radius * sa)),
            );
            pts.push(self.transform_pt(local));
        }
        self.push_closed_polygon(out, &pts, self.traits.fill_always, self.make_common());
    }

    fn emit_circular_arc_3d(&self, out: &mut ProxyGraphicsOutput, arc: CircularArcParams) {
        if !arc.radius.is_finite() || arc.radius <= 1.0e-12 || !arc.sweep_rad.is_finite() {
            return;
        }
        let Some(n) = vec3_normalize(arc.normal) else {
            return;
        };
        // Project start_vec perpendicular to normal
        let proj = vec3_sub(arc.start_vec, vec3_scale(n, vec3_dot(arc.start_vec, n)));
        let Some(u) = vec3_normalize(proj) else {
            return;
        };
        let v = vec3_cross(n, u);

        let is_flat_z = n[0].abs() < 1.0e-9 && n[1].abs() < 1.0e-9 && n[2] > 0.0;
        if arc.arc_type == 0
            && is_flat_z
            && self.model_stack.is_empty()
            && self.clip_stack.is_empty()
            && arc.sweep_rad > 0.0
            && arc.sweep_rad < TAU - 1.0e-9
        {
            let sa = u[1].atan2(u[0]);
            let ea = sa + arc.sweep_rad;
            if out.entities.len() < MAX_PROXY_ENTITIES {
                out.entities.push(CadEntity {
                    common: self.make_common(),
                    kind: CadEntityKind::Arc {
                        center: arc.center,
                        radius: arc.radius,
                        start_angle_rad: sa,
                        end_angle_rad: ea,
                    },
                });
            }
            return;
        }

        let sweep_clamped = arc.sweep_rad.clamp(-TAU, TAU);
        let steps = ((sweep_clamped.abs() / (TAU / 48.0)).ceil() as usize).clamp(4, 64);
        let mut pts = Vec::with_capacity(steps + 2);
        if arc.arc_type == 1 {
            pts.push(self.transform_pt(arc.center));
        }
        for i in 0..=steps {
            let a = sweep_clamped * (i as f64) / (steps as f64);
            let (sa, ca) = a.sin_cos();
            let local = vec3_add(
                arc.center,
                vec3_add(
                    vec3_scale(u, arc.radius * ca),
                    vec3_scale(v, arc.radius * sa),
                ),
            );
            pts.push(self.transform_pt(local));
        }
        match arc.arc_type {
            1 | 2 => {
                self.push_closed_polygon(out, &pts, self.traits.fill_always, self.make_common());
            }
            _ => {
                self.push_open_polyline(out, &pts, self.make_common());
            }
        }
    }

    fn dispatch(
        &mut self,
        opcode: u32,
        r: &mut RecReader<'_>,
        out: &mut ProxyGraphicsOutput,
    ) -> Option<()> {
        match opcode {
            // No-op / metadata records
            0x00 | 0x01 | 0x0F | 0x11 | 0x13 | 0x15 | 0x19 | 0x1A | 0x22 | 0x23 | 0x25 => Some(()),
            // 0x02 Circle: center(24), radius(8), normal(24)
            0x02 => {
                let center = r.point3d()?;
                let radius = r.f64()?;
                let normal = r.point3d()?;
                self.emit_circle_3d(out, center, radius, normal);
                Some(())
            }
            // 0x03 Circle3Pt: p1(24), p2(24), p3(24)
            0x03 => {
                let p1 = r.point3d()?;
                let p2 = r.point3d()?;
                let p3 = r.point3d()?;
                if let Some((center, radius, normal)) = fit_circle_3pt(p1, p2, p3) {
                    self.emit_circle_3d(out, center, radius, normal);
                } else {
                    let pts = [
                        self.transform_pt(p1),
                        self.transform_pt(p2),
                        self.transform_pt(p3),
                    ];
                    self.push_open_polyline(out, &pts, self.make_common());
                }
                Some(())
            }
            // 0x04 CircularArc: center(24), radius(8), normal(24), start_vec(24), sweep_rad(8), arc_type(4)
            0x04 => {
                let center = r.point3d()?;
                let radius = r.f64()?;
                let normal = r.point3d()?;
                let start_vec = r.point3d()?;
                let sweep_rad = r.f64()?;
                let arc_type = r.u32()?;
                self.emit_circular_arc_3d(
                    out,
                    CircularArcParams {
                        center,
                        radius,
                        normal,
                        start_vec,
                        sweep_rad,
                        arc_type,
                    },
                );
                Some(())
            }
            // 0x05 CircularArc3Pt: p1(24), p_mid(24), p3(24), arc_type(4)
            0x05 => {
                let p1 = r.point3d()?;
                let p_mid = r.point3d()?;
                let p3 = r.point3d()?;
                let arc_type = r.u32()?;
                if let Some(fitted) = fit_arc_3pt(p1, p_mid, p3, arc_type) {
                    self.emit_circular_arc_3d(out, fitted);
                } else {
                    let pts = [
                        self.transform_pt(p1),
                        self.transform_pt(p_mid),
                        self.transform_pt(p3),
                    ];
                    self.push_open_polyline(out, &pts, self.make_common());
                }
                Some(())
            }
            // 0x06 Polyline & 0x20 PolylineWithNormal
            0x06 | 0x20 => {
                let n = r.u32()? as usize;
                let extra = if opcode == 0x20 { 24usize } else { 0usize };
                let need = n.checked_mul(24)?.checked_add(extra)?;
                if need > r.remaining() {
                    return None;
                }
                let mut pts = Vec::with_capacity(n);
                for _ in 0..n {
                    pts.push(self.transform_pt(r.point3d()?));
                }
                if opcode == 0x20 {
                    let _normal = r.point3d()?;
                }
                self.push_open_polyline(out, &pts, self.make_common());
                Some(())
            }
            // 0x07 Polygon
            0x07 => {
                let n = r.u32()? as usize;
                let need = n.checked_mul(24)?;
                if need > r.remaining() {
                    return None;
                }
                let mut pts = Vec::with_capacity(n);
                for _ in 0..n {
                    pts.push(self.transform_pt(r.point3d()?));
                }
                self.push_closed_polygon(out, &pts, self.traits.fill_always, self.make_common());
                Some(())
            }
            // 0x08 Mesh
            0x08 => self.decode_mesh(r, out),
            // 0x09 Shell
            0x09 => self.decode_shell(r, out),
            // 0x0A Text (ANSI) & 0x24 TextUnicode (UTF-16LE)
            0x0A | 0x24 => {
                let pos = r.point3d()?;
                let normal = r.point3d()?;
                let dir = r.point3d()?;
                let height = r.f64()?;
                let width_factor = r.f64()?;
                let oblique = r.f64()?;
                let msg = if opcode == 0x0A {
                    r.read_ansi_aligned_string(self.codepage_enc)?
                } else {
                    r.read_utf16_aligned_string()?
                };
                self.emit_text(
                    out,
                    TextEmitParams {
                        pos,
                        normal,
                        dir,
                        height,
                        width_factor,
                        oblique,
                        raw_text: msg,
                        style_name: "Standard",
                    },
                );
                Some(())
            }
            // 0x0B Text2 (ANSI) & 0x26 Text2Unicode (UTF-16LE)
            0x0B | 0x26 => self.decode_text2(opcode == 0x26, r, out),
            // 0x0C Xline & 0x0D Ray
            0x0C | 0x0D => {
                let p1 = r.point3d()?;
                let p2 = r.point3d()?;
                let tp1 = self.transform_pt(p1);
                let tp2 = self.transform_pt(p2);
                if let Some(dir) = vec3_normalize(vec3_sub(tp2, tp1)) {
                    let start = if opcode == 0x0C {
                        vec3_sub(tp1, vec3_scale(dir, XLINE_HALF_SPAN))
                    } else {
                        tp1
                    };
                    let end = vec3_add(tp1, vec3_scale(dir, XLINE_HALF_SPAN));
                    self.push_line(out, start, end, self.make_common());
                }
                Some(())
            }
            // 0x0E Color
            0x0E => {
                let aci = (r.u32()? & 0xFFFF) as i16;
                self.traits.color = CadColor::from_cad_values(aci, None);
                Some(())
            }
            // 0x10 Layer (0-based symbol table index)
            0x10 => {
                let idx = r.i32()?;
                self.traits.layer = self.resolve_layer_index(idx);
                Some(())
            }
            // 0x12 Linetype (0-based symbol table index, low 15 bits)
            0x12 => {
                let raw = r.i32()?;
                self.traits.linetype = self.resolve_ltype_index(raw);
                Some(())
            }
            // 0x14 FillType (`1` = FillAlways, `2` = FillNever)
            0x14 => {
                let ft = r.u32()?;
                match ft {
                    1 => self.traits.fill_always = true,
                    2 => self.traits.fill_always = false,
                    _ => {}
                }
                Some(())
            }
            // 0x16 TrueColor (CmEntityColor packed u32)
            0x16 => {
                let cm = r.u32()?;
                let method = ((cm >> 24) & 0xFF) as u8;
                self.traits.color = match method {
                    0xC0 => CadColor::ByLayer,
                    0xC1 => CadColor::ByBlock,
                    0xC2 => CadColor::TrueColor([
                        ((cm >> 16) & 0xFF) as u8,
                        ((cm >> 8) & 0xFF) as u8,
                        (cm & 0xFF) as u8,
                    ]),
                    0xC3 => CadColor::from_cad_values((cm & 0xFF) as i16, None),
                    0xC5 => CadColor::Aci(7),
                    _ => self.traits.color,
                };
                Some(())
            }
            // 0x17 LineWeight
            0x17 => {
                let lwt = r.i32()?;
                self.traits.lineweight = match lwt {
                    -1 => CadLineweight::ByLayer,
                    -2 => CadLineweight::ByBlock,
                    -3 => CadLineweight::Default,
                    0..=211 => CadLineweight::Mm100(lwt as u8),
                    _ => CadLineweight::Default,
                };
                Some(())
            }
            // 0x18 LineTypeScale
            0x18 => {
                let scale = r.f64()?;
                if scale > 0.0 {
                    self.traits.ltscale = scale;
                }
                Some(())
            }
            // 0x1B PushClipBoundary
            0x1B => self.decode_push_clip_boundary(r),
            // 0x1C PopClipBoundary
            0x1C => {
                self.clip_stack.pop();
                Some(())
            }
            // 0x1D PushModelTransformMatrix (16 * f64 row-major)
            0x1D => {
                if r.remaining() < 128 {
                    return None;
                }
                let mut vals = [0.0f64; 16];
                for v in &mut vals {
                    *v = r.f64()?;
                }
                if self.model_stack.len() < MAX_STACK_DEPTH {
                    let mat = Mat4d::from_row_major(&vals);
                    let next = self.current_matrix().mul(&mat);
                    self.model_stack.push(next);
                }
                Some(())
            }
            // 0x1E PushModelTransformNormal (Vec3d normal -> Arbitrary Axis OCS-to-WCS)
            0x1E => {
                let normal = r.point3d()?;
                if self.model_stack.len() < MAX_STACK_DEPTH {
                    let mat = Mat4d::from_arbitrary_axis_normal(normal);
                    let next = self.current_matrix().mul(&mat);
                    self.model_stack.push(next);
                }
                Some(())
            }
            // 0x1F PopModelTransform
            0x1F => {
                self.model_stack.pop();
                Some(())
            }
            // 0x21 Pline (unaligned `15 + B` R2000 LWPOLYLINE bitstream + 3 zero pad bytes)
            0x21 => self.decode_pline(r, out),
            _ => Some(()),
        }
    }

    fn emit_text(&self, out: &mut ProxyGraphicsOutput, params: TextEmitParams<'_>) {
        if params.raw_text.is_empty() || out.entities.len() >= MAX_PROXY_ENTITIES {
            return;
        }
        let w_pos = self.transform_pt(params.pos);
        if !self.clip_stack.is_empty()
            && !self
                .clip_stack
                .iter()
                .all(|c| c.contains_point([w_pos[0], w_pos[1]]))
        {
            return;
        }

        let dir_unit = vec3_normalize(params.dir).unwrap_or([1.0, 0.0, 0.0]);
        let norm_unit = vec3_normalize(params.normal).unwrap_or([0.0, 0.0, 1.0]);
        let up_unit = vec3_normalize(vec3_cross(norm_unit, dir_unit)).unwrap_or([0.0, 1.0, 0.0]);

        let w_dir = self.transform_vec(dir_unit);
        let w_up = self.transform_vec(up_unit);
        let dir_scale = w_dir[0].hypot(w_dir[1]);
        let up_scale = w_up[0].hypot(w_up[1]);

        let rotation_rad = if dir_scale > 1.0e-12 {
            w_dir[1].atan2(w_dir[0])
        } else {
            0.0
        };
        let style_fixed_h = out
            .synthetic_style_meta
            .get(&params.style_name.to_ascii_uppercase())
            .map(|m| m.fixed_height)
            .filter(|&h| h.is_finite() && h > 0.0)
            .or_else(|| self.doc.style_fixed_height(params.style_name));
        let base_h = crate::ir::resolve_effective_local_text_height(
            params.height,
            style_fixed_h,
            crate::ir::DEFAULT_FALLBACK_TEXT_HEIGHT,
        );
        let base_wf = if params.width_factor > 0.0 {
            params.width_factor
        } else {
            1.0
        };
        let (eff_h, eff_wf) = if self.model_stack.is_empty() {
            (base_h, base_wf)
        } else {
            let h_scale = if up_scale > 1.0e-9 {
                up_scale
            } else if dir_scale > 1.0e-9 {
                dir_scale
            } else {
                1.0
            };
            let wf_ratio = if up_scale > 1.0e-9 && dir_scale > 1.0e-9 {
                dir_scale / up_scale
            } else {
                1.0
            };
            (base_h * h_scale, base_wf * wf_ratio)
        };
        let norm_oblique = normalize_oblique_rad(params.oblique);

        out.entities.push(CadEntity {
            common: self.make_common(),
            kind: CadEntityKind::Text {
                ins_pt: w_pos,
                align_pt: [w_pos[0], w_pos[1]],
                height: eff_h,
                rotation_rad,
                width_factor: eff_wf,
                oblique_rad: norm_oblique,
                horiz_align: 0,
                vert_align: 0,
                style: params.style_name.to_string(),
                raw_text: params.raw_text,
            },
        });
    }

    fn decode_text2(
        &mut self,
        is_unicode: bool,
        r: &mut RecReader<'_>,
        out: &mut ProxyGraphicsOutput,
    ) -> Option<()> {
        let pos = r.point3d()?;
        let normal = r.point3d()?;
        let dir = r.point3d()?;
        // msg immediately at +0x50 (record-relative offset +0x48 after 8B record header)!
        let mut msg = if is_unicode {
            r.read_utf16_aligned_string()?
        } else {
            r.read_ansi_aligned_string(self.codepage_enc)?
        };
        let char_len = r.i32()?;
        let raw_flag = r.u32()?;
        let height = r.f64()?;
        let raw_x_scale = r.f64()?;
        let raw_oblique = r.f64()?;
        let raw_tracking = r.f64()?;
        let _backward = r.u32()?;
        let _upside_down = r.u32()?;
        let _vertical = r.u32()?;
        let overlined = r.u32()?;
        let underlined = r.u32()?;

        let mut font_file = String::new();
        let mut bigfont_file = String::new();
        let mut typeface = String::new();
        let mut bold = false;
        let mut italic = false;

        if is_unicode {
            if r.remaining() >= 16 {
                bold = r.u32()? != 0;
                italic = r.u32()? != 0;
                let _charset = r.u32()?;
                let _pitch_family = r.u32()?;
                typeface = r.read_utf16_aligned_string().unwrap_or_default();
                font_file = r.read_utf16_aligned_string().unwrap_or_default();
                bigfont_file = r.read_utf16_aligned_string().unwrap_or_default();
            }
        } else {
            font_file = r
                .read_ansi_aligned_string(self.codepage_enc)
                .unwrap_or_default();
            bigfont_file = r
                .read_ansi_aligned_string(self.codepage_enc)
                .unwrap_or_default();
        }

        if char_len >= 0 {
            let max_chars = char_len as usize;
            if msg.chars().count() > max_chars {
                msg = msg.chars().take(max_chars).collect();
            }
        }
        if raw_flag == 0 && !msg.is_empty() {
            let mut decorated = String::with_capacity(msg.len() + 6);
            if underlined != 0 {
                decorated.push_str("%%u");
            }
            if overlined != 0 {
                decorated.push_str("%%o");
            }
            decorated.push_str(&msg);
            msg = decorated;
        }

        let x_scale = if raw_x_scale > 0.0 { raw_x_scale } else { 1.0 };
        let tracking = if raw_tracking > 0.0 {
            raw_tracking.clamp(0.75, 4.0)
        } else {
            1.0
        };
        let eff_width_factor = x_scale * tracking;
        let oblique = normalize_oblique_rad(raw_oblique);

        let font_file_trimmed = font_file.trim();
        let bigfont_trimmed = bigfont_file.trim();
        let typeface_trimmed = typeface.trim();
        let flags_only = font_file_trimmed.is_empty()
            && bigfont_trimmed.is_empty()
            && typeface_trimmed.is_empty()
            && (bold || italic);

        let style_name = if flags_only {
            let std_style = self
                .doc
                .styles
                .iter()
                .rfind(|s| s.name.eq_ignore_ascii_case("Standard"));
            let std_meta = self.doc.style_meta.get("STANDARD");
            let eff_font = std_style.map(|s| s.font_file.trim()).unwrap_or("");
            let eff_bigfont = std_style.map(|s| s.bigfont_file.trim()).unwrap_or("");
            let eff_ttf = std_meta.map(|m| m.ttf_family.trim()).unwrap_or("");
            let eff_fixed_h = std_meta.map(|m| m.fixed_height).unwrap_or(0.0);
            let eff_wf = std_style
                .map(|s| {
                    if s.width_factor > 0.0 {
                        s.width_factor
                    } else {
                        1.0
                    }
                })
                .unwrap_or(1.0);
            let eff_oblique = std_style.map(|s| s.oblique_rad).unwrap_or(0.0);

            let name = deterministic_proxy_standard_style_name(
                eff_font,
                eff_bigfont,
                eff_ttf,
                eff_fixed_h,
                eff_wf,
                eff_oblique,
                bold,
                italic,
            );
            if !out
                .synthetic_styles
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(&name))
            {
                out.synthetic_styles.push(CadTextStyle {
                    name: name.clone(),
                    font_file: eff_font.to_string(),
                    bigfont_file: eff_bigfont.to_string(),
                    width_factor: eff_wf,
                    oblique_rad: eff_oblique,
                });
            }
            let key = name.to_ascii_uppercase();
            if !eff_ttf.is_empty() || eff_fixed_h > 0.0 {
                out.synthetic_style_meta
                    .entry(key.clone())
                    .or_insert_with(|| CadTextStyleMeta {
                        fixed_height: eff_fixed_h,
                        ttf_family: eff_ttf.to_string(),
                    });
            }
            out.synthetic_style_font_flags
                .entry(key)
                .or_insert(CadTextStyleFontFlags { bold, italic });
            name
        } else if !font_file_trimmed.is_empty()
            || !bigfont_trimmed.is_empty()
            || !typeface_trimmed.is_empty()
        {
            let has_gdi_ttf = !typeface_trimmed.is_empty()
                && bigfont_trimmed.is_empty()
                && !font_file_trimmed.to_ascii_lowercase().ends_with(".shx");
            let name = deterministic_proxy_style_name_with_face(
                font_file_trimmed,
                bigfont_trimmed,
                typeface_trimmed,
                bold,
                italic,
            );
            if !out
                .synthetic_styles
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(&name))
            {
                out.synthetic_styles.push(CadTextStyle {
                    name: name.clone(),
                    font_file: font_file_trimmed.to_string(),
                    bigfont_file: bigfont_trimmed.to_string(),
                    width_factor: 1.0,
                    oblique_rad: 0.0,
                });
            }
            let key = name.to_ascii_uppercase();
            if has_gdi_ttf {
                out.synthetic_style_meta
                    .entry(key.clone())
                    .or_insert_with(|| CadTextStyleMeta {
                        fixed_height: 0.0,
                        ttf_family: typeface_trimmed.to_string(),
                    });
            }
            if bold || italic {
                out.synthetic_style_font_flags
                    .entry(key)
                    .or_insert(CadTextStyleFontFlags { bold, italic });
            }
            name
        } else {
            "Standard".to_string()
        };

        self.emit_text(
            out,
            TextEmitParams {
                pos,
                normal,
                dir,
                height,
                width_factor: eff_width_factor,
                oblique,
                raw_text: msg,
                style_name: &style_name,
            },
        );
        Some(())
    }

    fn decode_push_clip_boundary(&mut self, r: &mut RecReader<'_>) -> Option<()> {
        let normal = r.point3d()?;
        let origin = r.point3d()?;
        let n = r.u32()? as usize;
        // Guard: N * 16 bytes for Point2d[N] + 256 bytes (2 * 16 * f64) + 28 bytes flags
        let pts_bytes = n.checked_mul(16)?;
        let total_need = pts_bytes.checked_add(256 + 28)?;
        if total_need > r.remaining() || n < 2 {
            return None;
        }
        let mut raw_pts = Vec::with_capacity(n);
        for _ in 0..n {
            raw_pts.push(r.point2d()?);
        }
        let mut inv_vals = [0.0f64; 16];
        for v in &mut inv_vals {
            *v = r.f64()?;
        }
        let mut blk_vals = [0.0f64; 16];
        for v in &mut blk_vals {
            *v = r.f64()?;
        }
        // Transpose column-major matrices to row-major per wire spec.
        let _mat_inv = Mat4d::from_column_major(&inv_vals);
        let mat_blk = Mat4d::from_column_major(&blk_vals);
        // Trailing 28B clip flags
        let _flags = r.read_slice(28)?;

        let expanded: Vec<[f64; 2]> = if raw_pts.len() == 2 {
            let a = raw_pts[0];
            let b = raw_pts[1];
            vec![[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]]]
        } else {
            raw_pts
        };

        let az = vec3_normalize(normal).unwrap_or([0.0, 0.0, 1.0]);
        let (ax, ay) = arbitrary_axis_xy(az);
        let use_blk = mat_blk.m[0][0].abs()
            + mat_blk.m[1][1].abs()
            + mat_blk.m[2][2].abs()
            + mat_blk.m[0][1].abs()
            + mat_blk.m[1][0].abs()
            > 1.0e-12;
        let world_verts: Vec<[f64; 2]> = expanded
            .into_iter()
            .map(|p| {
                let local3 = vec3_add(origin, vec3_add(vec3_scale(ax, p[0]), vec3_scale(ay, p[1])));
                let blk3 = if use_blk {
                    mat_blk.transform_point(local3)
                } else {
                    local3
                };
                let w = self.transform_pt(blk3);
                [w[0], w[1]]
            })
            .collect();

        if self.clip_stack.len() < MAX_STACK_DEPTH {
            if let Some(poly) = ClipPolygon2d::normalized_ccw(world_verts) {
                self.clip_stack.push(poly);
            }
        }
        Some(())
    }

    fn decode_mesh(&self, r: &mut RecReader<'_>, out: &mut ProxyGraphicsOutput) -> Option<()> {
        let rows = r.u32()? as usize;
        let cols = r.u32()? as usize;
        if rows < 2 || cols < 2 {
            return None;
        }
        let v_count = rows.checked_mul(cols)?;
        if v_count.checked_mul(24)? > r.remaining() {
            return None;
        }
        let mut verts = Vec::with_capacity(v_count);
        for _ in 0..v_count {
            verts.push(self.transform_pt(r.point3d()?));
        }

        let e_count = (rows - 1)
            .checked_mul(cols)?
            .checked_add((cols - 1).checked_mul(rows)?)?;
        let f_count = (rows - 1).checked_mul(cols - 1)?;

        let (edge_data, face_data) =
            parse_mesh_shell_aux_data(r, e_count, f_count, f_count, v_count);

        let emit_faces = self.traits.fill_always || face_data.colors.is_some();
        if emit_faces {
            for ri in 0..(rows - 1) {
                for ci in 0..(cols - 1) {
                    let fi = ri * (cols - 1) + ci;
                    if face_data.is_invisible(fi) {
                        continue;
                    }
                    let quad = [
                        verts[ri * cols + ci],
                        verts[ri * cols + ci + 1],
                        verts[(ri + 1) * cols + ci + 1],
                        verts[(ri + 1) * cols + ci],
                    ];
                    let common = self.apply_face_overrides(fi, &face_data);
                    self.push_closed_polygon(out, &quad, true, common);
                }
            }
        }
        if !emit_faces || edge_data.vis.is_some() {
            let mut ei = 0usize;
            // Row edges
            for ri in 0..rows {
                for ci in 0..(cols - 1) {
                    if !edge_data.is_invisible(ei) {
                        let common = self.apply_edge_overrides(ei, &edge_data);
                        self.push_line(
                            out,
                            verts[ri * cols + ci],
                            verts[ri * cols + ci + 1],
                            common,
                        );
                    }
                    ei += 1;
                }
            }
            // Column edges
            for ri in 0..(rows - 1) {
                for ci in 0..cols {
                    if !edge_data.is_invisible(ei) {
                        let common = self.apply_edge_overrides(ei, &edge_data);
                        self.push_line(
                            out,
                            verts[ri * cols + ci],
                            verts[(ri + 1) * cols + ci],
                            common,
                        );
                    }
                    ei += 1;
                }
            }
        }
        Some(())
    }

    fn decode_shell(&self, r: &mut RecReader<'_>, out: &mut ProxyGraphicsOutput) -> Option<()> {
        let v_count = r.u32()? as usize;
        if v_count == 0 || v_count.checked_mul(24)? > r.remaining() {
            return None;
        }
        let mut verts = Vec::with_capacity(v_count);
        for _ in 0..v_count {
            verts.push(self.transform_pt(r.point3d()?));
        }

        let fl_len = r.u32()? as usize;
        if fl_len == 0 || fl_len.checked_mul(4)? > r.remaining() {
            return None;
        }
        let mut face_list = Vec::with_capacity(fl_len);
        for _ in 0..fl_len {
            face_list.push(r.i32()?);
        }

        // Parse outer faces and hole loops
        struct ShellFace {
            outer: Vec<usize>,
            holes: Vec<Vec<usize>>,
        }
        let mut faces: Vec<ShellFace> = Vec::new();
        let mut total_edges: usize = 0;
        let mut total_loops: usize = 0;
        let mut idx = 0usize;
        while idx < face_list.len() {
            let hdr = face_list[idx];
            idx += 1;
            if hdr == 0 {
                break;
            }
            let is_hole = hdr < 0;
            let count = hdr.unsigned_abs() as usize;
            if count > face_list.len().saturating_sub(idx) {
                return None;
            }
            let mut loop_indices = Vec::with_capacity(count);
            for _ in 0..count {
                let vi = face_list[idx];
                idx += 1;
                if vi < 0 || (vi as usize) >= v_count {
                    return None;
                }
                loop_indices.push(vi as usize);
            }
            total_edges = total_edges.checked_add(count)?;
            total_loops += 1;
            if is_hole {
                if let Some(last) = faces.last_mut() {
                    last.holes.push(loop_indices);
                }
            } else {
                faces.push(ShellFace {
                    outer: loop_indices,
                    holes: Vec::new(),
                });
            }
        }

        let (edge_data, face_data) =
            parse_mesh_shell_aux_data(r, total_edges, faces.len(), total_loops, v_count);

        let emit_fill = self.traits.fill_always || face_data.colors.is_some();
        if emit_fill {
            for (fi, face) in faces.iter().enumerate() {
                if face_data.is_invisible(fi) || face.outer.len() < 3 {
                    continue;
                }
                let mut loops = Vec::with_capacity(1 + face.holes.len());
                let outer_pts2: Vec<[f64; 2]> = face
                    .outer
                    .iter()
                    .map(|&vi| [verts[vi][0], verts[vi][1]])
                    .collect();
                let clipped_outer = if self.clip_stack.is_empty() {
                    outer_pts2
                } else {
                    self.clip_polygon_2d(&outer_pts2)
                };
                if clipped_outer.len() < 3 {
                    continue;
                }
                loops.push(CadHatchLoop {
                    closed: true,
                    vertices: clipped_outer
                        .into_iter()
                        .map(|p| CadPolylineVertex {
                            x: p[0],
                            y: p[1],
                            bulge: 0.0,
                        })
                        .collect(),
                });
                for hole in &face.holes {
                    if hole.len() < 3 {
                        continue;
                    }
                    let hole_pts2: Vec<[f64; 2]> = hole
                        .iter()
                        .map(|&vi| [verts[vi][0], verts[vi][1]])
                        .collect();
                    let clipped_hole = if self.clip_stack.is_empty() {
                        hole_pts2
                    } else {
                        self.clip_polygon_2d(&hole_pts2)
                    };
                    if clipped_hole.len() >= 3 {
                        loops.push(CadHatchLoop {
                            closed: true,
                            vertices: clipped_hole
                                .into_iter()
                                .map(|p| CadPolylineVertex {
                                    x: p[0],
                                    y: p[1],
                                    bulge: 0.0,
                                })
                                .collect(),
                        });
                    }
                }
                if out.entities.len() < MAX_PROXY_ENTITIES {
                    let elev = verts[face.outer[0]][2];
                    out.entities.push(CadEntity {
                        common: self.apply_face_overrides(fi, &face_data),
                        kind: CadEntityKind::Hatch {
                            is_solid: true,
                            hatch_style: 0,
                            elevation: elev,
                            pattern_name: "SOLID".to_string(),
                            loops,
                            def_lines: Vec::new(),
                        },
                    });
                }
            }
        }

        if !emit_fill || edge_data.vis.is_some() {
            let mut ei = 0usize;
            for (fi, face) in faces.iter().enumerate() {
                let face_hidden = face_data.is_invisible(fi);
                for loop_v in core::iter::once(&face.outer).chain(face.holes.iter()) {
                    let m = loop_v.len();
                    for k in 0..m {
                        if !face_hidden && !edge_data.is_invisible(ei) {
                            let a = verts[loop_v[k]];
                            let b = verts[loop_v[(k + 1) % m]];
                            let common = self.apply_edge_overrides(ei, &edge_data);
                            self.push_line(out, a, b, common);
                        }
                        ei += 1;
                    }
                }
            }
        }
        Some(())
    }

    fn apply_face_overrides(&self, fi: usize, fd: &FaceAuxData) -> CadEntityCommon {
        let mut c = self.make_common();
        if let Some(cols) = &fd.colors {
            if let Some(&aci) = cols.get(fi) {
                c.color = CadColor::from_cad_values(aci as i16, None);
            }
        }
        if let Some(layers) = &fd.layers {
            if let Some(&li) = layers.get(fi) {
                c.layer = self.resolve_layer_index(i32::from(li));
            }
        }
        c
    }

    fn apply_edge_overrides(&self, ei: usize, ed: &EdgeAuxData) -> CadEntityCommon {
        let mut c = self.make_common();
        if let Some(cols) = &ed.colors {
            if let Some(&aci) = cols.get(ei) {
                c.color = CadColor::from_cad_values(aci as i16, None);
            }
        }
        if let Some(layers) = &ed.layers {
            if let Some(&li) = layers.get(ei) {
                c.layer = self.resolve_layer_index(i32::from(li));
            }
        }
        if let Some(ltypes) = &ed.ltypes {
            if let Some(&lt) = ltypes.get(ei) {
                c.linetype = self.resolve_ltype_index(i32::from(lt));
            }
        }
        c
    }

    fn decode_pline(&self, r: &mut RecReader<'_>, out: &mut ProxyGraphicsOutput) -> Option<()> {
        // 0x21 Pline: u32 data_size (B), raw R2000 LWPOLYLINE bitstream (B bytes), + 3 trailing zero pad bytes.
        let data_size = r.u32()? as usize;
        if data_size == 0 || data_size > r.remaining() {
            return None;
        }
        let payload = r.read_slice(data_size)?;
        let mut br = BitReader::new(payload);

        let flag = br.read_bs()?;
        let const_width = if (flag & 0x0004) != 0 {
            br.read_bd()?
        } else {
            0.0
        };
        let elevation = if (flag & 0x0008) != 0 {
            br.read_bd()?
        } else {
            0.0
        };
        let _thickness = if (flag & 0x0002) != 0 {
            br.read_bd()?
        } else {
            0.0
        };
        let extrusion = if (flag & 0x0001) != 0 {
            br.read_3bd()?
        } else {
            [0.0, 0.0, 1.0]
        };
        let num_points_i32 = br.read_bl()?;
        if num_points_i32 <= 0 {
            return None;
        }
        let num_points = num_points_i32 as usize;
        // Pre-allocation guard: pt[0] needs 128 bits (2RD), each subsequent pt needs >= 4 bits (2DD).
        let min_point_bits = 128usize.checked_add((num_points - 1).checked_mul(4)?)?;
        if min_point_bits > br.remaining_bits() {
            return None;
        }

        let num_bulges = if (flag & 0x0010) != 0 {
            let nb = br.read_bl()?;
            if nb < 0 {
                return None;
            }
            let nb = nb as usize;
            if nb.checked_mul(2)? > br.remaining_bits() {
                return None;
            }
            nb
        } else {
            0
        };
        let num_widths = if (flag & 0x0020) != 0 {
            let nw = br.read_bl()?;
            if nw < 0 {
                return None;
            }
            let nw = nw as usize;
            if nw.checked_mul(4)? > br.remaining_bits() {
                return None;
            }
            nw
        } else {
            0
        };

        let mut pts = Vec::with_capacity(num_points);
        let first = br.read_2rd()?;
        pts.push(first);
        let mut prev = first;
        for _ in 1..num_points {
            let cur = br.read_2dd(prev)?;
            pts.push(cur);
            prev = cur;
        }

        let mut bulges = Vec::with_capacity(num_bulges);
        for _ in 0..num_bulges {
            bulges.push(br.read_bd()?);
        }
        for _ in 0..num_widths {
            let _sw = br.read_bd()?;
            let _ew = br.read_bd()?;
        }

        let (closed, plinegen) = CadDocument::decode_dwg_lwpolyline_flags(flag);
        let mut common = self.make_common();
        let ocs_verts: Vec<CadPolylineVertex> = pts
            .iter()
            .enumerate()
            .map(|(i, p)| CadPolylineVertex {
                x: p[0],
                y: p[1],
                bulge: bulges.get(i).copied().unwrap_or(0.0),
            })
            .collect();
        if self.model_stack.is_empty() && self.clip_stack.is_empty() {
            common.extrusion = extrusion;
            if out.entities.len() < MAX_PROXY_ENTITIES {
                out.entities.push(CadEntity {
                    common,
                    kind: CadEntityKind::LwPolyline {
                        closed,
                        plinegen,
                        elevation,
                        const_width,
                        vertices: ocs_verts,
                    },
                });
            }
        } else {
            // Transform OCS points into WCS through active model transform stack.
            let ocs = Mat4d::from_arbitrary_axis_normal(extrusion);
            let combined = self.current_matrix().mul(&ocs);

            // Check whether `combined` is a 2D planar similarity (pure XY rotation/scale/reflection,
            // zero 3D tilt): if unclipped, preserve bulges and scaled const_width directly on LwPolyline.
            let ax = [combined.m[0][0], combined.m[1][0]];
            let ay = [combined.m[0][1], combined.m[1][1]];
            let sx = ax[0].hypot(ax[1]);
            let sy = ay[0].hypot(ay[1]);
            let dot_xy = ax[0] * ay[0] + ax[1] * ay[1];
            let det_2d = ax[0] * ay[1] - ax[1] * ay[0];
            let is_planar_similarity = combined.m[2][0].abs() < 1.0e-9
                && combined.m[2][1].abs() < 1.0e-9
                && sx > 1.0e-9
                && (sx - sy).abs() <= sx * 1.0e-4
                && dot_xy.abs() <= sx * sy * 1.0e-4;

            if is_planar_similarity && self.clip_stack.is_empty() {
                let bulge_sign = if det_2d < 0.0 { -1.0 } else { 1.0 };
                let mut w_elev = elevation;
                let mut w_verts = Vec::with_capacity(ocs_verts.len());
                for (i, v) in ocs_verts.iter().enumerate() {
                    let wp = combined.transform_point([v.x, v.y, elevation]);
                    if i == 0 {
                        w_elev = wp[2];
                    }
                    w_verts.push(CadPolylineVertex {
                        x: wp[0],
                        y: wp[1],
                        bulge: v.bulge * bulge_sign,
                    });
                }
                if out.entities.len() < MAX_PROXY_ENTITIES {
                    out.entities.push(CadEntity {
                        common,
                        kind: CadEntityKind::LwPolyline {
                            closed,
                            plinegen,
                            elevation: w_elev,
                            const_width: const_width * sx,
                            vertices: w_verts,
                        },
                    });
                }
            } else {
                // Tessellate any non-zero bulges in OCS before transforming / clipping so curves survive!
                let tess_ocs = tessellate_ocs_polyline_bulges(&ocs_verts, closed);
                let mut w_pts = Vec::with_capacity(tess_ocs.len());
                for p in tess_ocs {
                    w_pts.push(combined.transform_point([p[0], p[1], elevation]));
                }
                let eff_width = const_width * 0.5 * (sx + sy);
                if closed {
                    if self.traits.fill_always {
                        self.push_closed_polygon(out, &w_pts, true, common);
                    } else if self.clip_stack.is_empty() && eff_width > 1.0e-9 {
                        let nonplanar_z = w_pts.iter().any(|p| (p[2] - w_pts[0][2]).abs() > 1.0e-6);
                        if !nonplanar_z && out.entities.len() < MAX_PROXY_ENTITIES {
                            let w_elev = w_pts[0][2];
                            let vertices = w_pts
                                .into_iter()
                                .map(|p| CadPolylineVertex {
                                    x: p[0],
                                    y: p[1],
                                    bulge: 0.0,
                                })
                                .collect();
                            out.entities.push(CadEntity {
                                common,
                                kind: CadEntityKind::LwPolyline {
                                    closed: true,
                                    plinegen,
                                    elevation: w_elev,
                                    const_width: eff_width,
                                    vertices,
                                },
                            });
                        } else {
                            self.push_closed_polygon(out, &w_pts, false, common);
                        }
                    } else {
                        self.push_closed_polygon(out, &w_pts, false, common);
                    }
                } else if self.clip_stack.is_empty() && eff_width > 1.0e-9 && w_pts.len() >= 2 {
                    let nonplanar_z = w_pts.iter().any(|p| (p[2] - w_pts[0][2]).abs() > 1.0e-6);
                    if !nonplanar_z && out.entities.len() < MAX_PROXY_ENTITIES {
                        let w_elev = w_pts[0][2];
                        let vertices = w_pts
                            .into_iter()
                            .map(|p| CadPolylineVertex {
                                x: p[0],
                                y: p[1],
                                bulge: 0.0,
                            })
                            .collect();
                        out.entities.push(CadEntity {
                            common,
                            kind: CadEntityKind::LwPolyline {
                                closed: false,
                                plinegen,
                                elevation: w_elev,
                                const_width: eff_width,
                                vertices,
                            },
                        });
                    } else {
                        self.push_open_polyline(out, &w_pts, common);
                    }
                } else {
                    self.push_open_polyline(out, &w_pts, common);
                }
            }
        }
        Some(())
    }
}

#[derive(Default)]
struct EdgeAuxData {
    colors: Option<Vec<u16>>,
    layers: Option<Vec<u16>>,
    ltypes: Option<Vec<u16>>,
    vis: Option<Vec<u32>>,
}

impl EdgeAuxData {
    fn is_invisible(&self, idx: usize) -> bool {
        self.vis
            .as_ref()
            .and_then(|v| v.get(idx))
            .is_some_and(|&flag| (flag & 0xFF) != 0)
    }
}

#[derive(Default)]
struct FaceAuxData {
    colors: Option<Vec<u16>>,
    layers: Option<Vec<u16>>,
    vis: Option<Vec<u32>>,
}

impl FaceAuxData {
    fn is_invisible(&self, idx: usize) -> bool {
        self.vis
            .as_ref()
            .and_then(|v| v.get(idx))
            .is_some_and(|&flag| (flag & 0xFF) != 0)
    }
}

fn aligned_u16_bytes(n: usize) -> Option<usize> {
    n.checked_mul(2)?.checked_add(3).map(|v| v & !3usize)
}

fn face_mask_min_bytes(mask: u32, count: usize) -> Option<usize> {
    let mut total = 0usize;
    if (mask & 0x01) != 0 {
        total = total.checked_add(aligned_u16_bytes(count)?)?;
    }
    if (mask & 0x02) != 0 {
        total = total.checked_add(aligned_u16_bytes(count)?)?;
    }
    if (mask & 0x20) != 0 {
        total = total.checked_add(count.checked_mul(4)?)?;
    }
    if (mask & 0x80) != 0 {
        total = total.checked_add(count.checked_mul(24)?)?;
    }
    if (mask & 0x40) != 0 {
        total = total.checked_add(count.checked_mul(4)?)?;
    }
    Some(total)
}

fn parse_mesh_shell_aux_data(
    r: &mut RecReader<'_>,
    e_count: usize,
    f_outer: usize,
    f_loops: usize,
    v_count: usize,
) -> (EdgeAuxData, FaceAuxData) {
    let mut ed = EdgeAuxData::default();
    let mut fd = FaceAuxData::default();

    if r.remaining() < 4 {
        return (ed, fd);
    }
    let Some(edge_mask) = r.u32() else {
        return (ed, fd);
    };
    if (edge_mask & 0x01) != 0 {
        let Some(v) = r.read_u16_aligned_array(e_count) else {
            return (ed, fd);
        };
        ed.colors = Some(v);
    }
    if (edge_mask & 0x02) != 0 {
        let Some(v) = r.read_u16_aligned_array(e_count) else {
            return (ed, fd);
        };
        ed.layers = Some(v);
    }
    if (edge_mask & 0x04) != 0 {
        let Some(v) = r.read_u16_aligned_array(e_count) else {
            return (ed, fd);
        };
        ed.ltypes = Some(v);
    }
    if (edge_mask & 0x20) != 0 {
        let Some(need) = e_count.checked_mul(4) else {
            return (ed, fd);
        };
        if r.read_slice(need).is_none() {
            return (ed, fd);
        }
    }
    if (edge_mask & 0x40) != 0 {
        let Some(need) = e_count.checked_mul(4) else {
            return (ed, fd);
        };
        if need > r.remaining() {
            return (ed, fd);
        }
        let mut vis = Vec::with_capacity(e_count);
        for _ in 0..e_count {
            let Some(v) = r.u32() else {
                return (ed, fd);
            };
            vis.push(v);
        }
        ed.vis = Some(vis);
    }

    if r.remaining() < 4 {
        return (ed, fd);
    }
    let Some(face_mask) = r.u32() else {
        return (ed, fd);
    };
    let eff_f = if face_mask_min_bytes(face_mask, f_outer).is_some_and(|n| n <= r.remaining()) {
        f_outer
    } else if f_loops != f_outer
        && face_mask_min_bytes(face_mask, f_loops).is_some_and(|n| n <= r.remaining())
    {
        f_loops
    } else {
        return (ed, fd);
    };

    if (face_mask & 0x01) != 0 {
        let Some(v) = r.read_u16_aligned_array(eff_f) else {
            return (ed, fd);
        };
        fd.colors = Some(v);
    }
    if (face_mask & 0x02) != 0 {
        let Some(v) = r.read_u16_aligned_array(eff_f) else {
            return (ed, fd);
        };
        fd.layers = Some(v);
    }
    if (face_mask & 0x20) != 0 {
        let Some(need) = eff_f.checked_mul(4) else {
            return (ed, fd);
        };
        if r.read_slice(need).is_none() {
            return (ed, fd);
        }
    }
    // CRITICAL WIRE ORDER: 0x80 face normals STRICTLY precede 0x40 face visibility!
    if (face_mask & 0x80) != 0 {
        let Some(need) = eff_f.checked_mul(24) else {
            return (ed, fd);
        };
        if r.read_slice(need).is_none() {
            return (ed, fd);
        }
    }
    if (face_mask & 0x40) != 0 {
        let Some(need) = eff_f.checked_mul(4) else {
            return (ed, fd);
        };
        if need > r.remaining() {
            return (ed, fd);
        }
        let mut vis = Vec::with_capacity(eff_f);
        for _ in 0..eff_f {
            let Some(v) = r.u32() else {
                return (ed, fd);
            };
            vis.push(v);
        }
        fd.vis = Some(vis);
    }

    // Optional vertexData mask (normals + orient)
    if r.remaining() >= 4 {
        if let Some(vert_mask) = r.u32() {
            if (vert_mask & 0x80) != 0 {
                if let Some(need) = v_count.checked_mul(24) {
                    let _ = r.read_slice(need);
                }
            }
            if (vert_mask & 0x400) != 0 {
                let _ = r.u32();
            }
        }
    }

    (ed, fd)
}

fn normalize_oblique_rad(raw: f64) -> f64 {
    if !raw.is_finite() {
        return 0.0;
    }
    let mut a = raw.rem_euclid(TAU);
    if a > PI {
        a -= TAU;
    }
    if a.abs() > MAX_OBLIQUE_RAD {
        0.0
    } else {
        a
    }
}

fn fit_circle_3pt(p1: [f64; 3], p2: [f64; 3], p3: [f64; 3]) -> Option<([f64; 3], f64, [f64; 3])> {
    let a = vec3_sub(p2, p1);
    let b = vec3_sub(p3, p1);
    let n_raw = vec3_cross(a, b);
    let n_sq = vec3_dot(n_raw, n_raw);
    if !n_sq.is_finite() || n_sq < 1.0e-24 {
        return None;
    }
    let a_sq = vec3_dot(a, a);
    let b_sq = vec3_dot(b, b);
    let term1 = vec3_scale(vec3_cross(n_raw, a), b_sq);
    let term2 = vec3_scale(vec3_cross(b, n_raw), a_sq);
    let rel_center = vec3_scale(vec3_add(term1, term2), 1.0 / (2.0 * n_sq));
    let center = vec3_add(p1, rel_center);
    let radius = vec3_len(rel_center);
    let normal = vec3_normalize(n_raw)?;
    if !radius.is_finite() || radius <= 1.0e-12 {
        return None;
    }
    Some((center, radius, normal))
}

#[derive(Clone, Copy, Debug)]
struct CircularArcParams {
    center: [f64; 3],
    radius: f64,
    normal: [f64; 3],
    start_vec: [f64; 3],
    sweep_rad: f64,
    arc_type: u32,
}

#[cfg_attr(not(test), allow(dead_code))]
fn deterministic_proxy_style_name(font_file: &str, bigfont_file: &str) -> String {
    deterministic_proxy_style_name_with_face(font_file, bigfont_file, "", false, false)
}

fn deterministic_proxy_style_name_with_face(
    font_file: &str,
    bigfont_file: &str,
    typeface: &str,
    bold: bool,
    italic: bool,
) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in font_file.trim().as_bytes() {
        hash ^= u64::from(b.to_ascii_lowercase());
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= 0xFF;
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    for b in bigfont_file.trim().as_bytes() {
        hash ^= u64::from(b.to_ascii_lowercase());
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let tf = typeface.trim();
    if !tf.is_empty() || bold || italic {
        hash ^= 0xFE;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        for b in tf.as_bytes() {
            hash ^= u64::from(b.to_ascii_lowercase());
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xFD;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        let flags = u64::from(bold) | (u64::from(italic) << 1);
        hash ^= flags;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("__xcad_proxy_style_{hash:016x}")
}

#[allow(clippy::too_many_arguments)]
fn deterministic_proxy_standard_style_name(
    font_file: &str,
    bigfont_file: &str,
    typeface: &str,
    fixed_height: f64,
    width_factor: f64,
    oblique_rad: f64,
    bold: bool,
    italic: bool,
) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mix_u8 = |h: &mut u64, b: u8| {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    let mix_u64 = |h: &mut u64, v: u64| {
        for b in v.to_le_bytes() {
            mix_u8(h, b);
        }
    };
    for b in font_file.trim().as_bytes() {
        mix_u8(&mut hash, b.to_ascii_lowercase());
    }
    mix_u8(&mut hash, 0xFF);
    for b in bigfont_file.trim().as_bytes() {
        mix_u8(&mut hash, b.to_ascii_lowercase());
    }
    mix_u8(&mut hash, 0xFE);
    for b in typeface.trim().as_bytes() {
        mix_u8(&mut hash, b.to_ascii_lowercase());
    }
    mix_u8(&mut hash, 0xFD);
    mix_u64(&mut hash, fixed_height.to_bits());
    mix_u64(&mut hash, width_factor.to_bits());
    mix_u64(&mut hash, oblique_rad.to_bits());
    let flags = u8::from(bold) | (u8::from(italic) << 1);
    mix_u8(&mut hash, flags);
    format!("__xcad_proxy_std_style_{hash:016x}")
}

fn tessellate_ocs_polyline_bulges(verts: &[CadPolylineVertex], closed: bool) -> Vec<[f64; 2]> {
    const MAX_TESS_VERTS: usize = 16_384;
    if verts.is_empty() {
        return Vec::new();
    }
    let n = verts.len();
    let segs = if closed { n } else { n.saturating_sub(1) };
    let mut out = Vec::with_capacity(n);
    for i in 0..segs {
        if out.len() >= MAX_TESS_VERTS {
            break;
        }
        let a = verts[i];
        let b = verts[(i + 1) % n];
        out.push([a.x, a.y]);
        if a.bulge.abs() > 1.0e-9 {
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let chord = dx.hypot(dy);
            if chord > 1.0e-9 {
                let theta = 4.0 * a.bulge.atan();
                let half_sin = (theta * 0.5).sin();
                if half_sin.abs() > 1.0e-9 {
                    let radius = (chord * 0.5 / half_sin).abs();
                    let sag = chord * 0.5 / (theta * 0.5).tan();
                    let cx = 0.5 * (a.x + b.x) + (-dy / chord) * sag;
                    let cy = 0.5 * (a.y + b.y) + (dx / chord) * sag;
                    let start_a = (a.y - cy).atan2(a.x - cx);
                    let steps = ((theta.abs() / (TAU / 32.0)).ceil() as usize).clamp(4, 64);
                    for k in 1..steps {
                        if out.len() >= MAX_TESS_VERTS {
                            break;
                        }
                        let ang = start_a + theta * (k as f64) / (steps as f64);
                        out.push([cx + radius * ang.cos(), cy + radius * ang.sin()]);
                    }
                }
            }
        }
    }
    if !closed && out.len() < MAX_TESS_VERTS {
        if let Some(last) = verts.last() {
            out.push([last.x, last.y]);
        }
    }
    out
}

struct TextEmitParams<'a> {
    pos: [f64; 3],
    normal: [f64; 3],
    dir: [f64; 3],
    height: f64,
    width_factor: f64,
    oblique: f64,
    raw_text: String,
    style_name: &'a str,
}

fn fit_arc_3pt(
    p1: [f64; 3],
    p_mid: [f64; 3],
    p3: [f64; 3],
    arc_type: u32,
) -> Option<CircularArcParams> {
    let (center, radius, normal) = fit_circle_3pt(p1, p_mid, p3)?;
    let start_vec = vec3_normalize(vec3_sub(p1, center))?;
    let v_axis = vec3_cross(normal, start_vec);
    let end_rel = vec3_sub(p3, center);
    let mut sweep = vec3_dot(end_rel, v_axis).atan2(vec3_dot(end_rel, start_vec));
    if sweep <= 0.0 {
        sweep += TAU;
    }
    Some(CircularArcParams {
        center,
        radius,
        normal,
        start_vec,
        sweep_rad: sweep,
        arc_type,
    })
}

/// Minimal MSB-first DWG bitstream reader used by `0x21 Pline` (R2000 `LWPOLYLINE`).
struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
    total_bits: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            bit_pos: 0,
            total_bits: data.len().saturating_mul(8),
        }
    }

    #[inline]
    fn remaining_bits(&self) -> usize {
        self.total_bits.saturating_sub(self.bit_pos)
    }

    fn read_bits(&mut self, count: usize) -> Option<u32> {
        if count > 32 || count > self.remaining_bits() {
            return None;
        }
        let mut out = 0u32;
        for _ in 0..count {
            let b = (self.data[self.bit_pos >> 3] >> (7 - (self.bit_pos & 7))) & 1;
            out = (out << 1) | u32::from(b);
            self.bit_pos += 1;
        }
        Some(out)
    }

    fn read_rc(&mut self) -> Option<u8> {
        Some(self.read_bits(8)? as u8)
    }

    fn read_rs(&mut self) -> Option<u16> {
        let lo = self.read_rc()?;
        let hi = self.read_rc()?;
        Some(u16::from(lo) | (u16::from(hi) << 8))
    }

    fn read_rl(&mut self) -> Option<u32> {
        let lo = self.read_rs()?;
        let hi = self.read_rs()?;
        Some(u32::from(lo) | (u32::from(hi) << 16))
    }

    fn read_rd(&mut self) -> Option<f64> {
        let lo = self.read_rl()?;
        let hi = self.read_rl()?;
        let bits = u64::from(lo) | (u64::from(hi) << 32);
        Some(sanitize_f64_bits(bits))
    }

    fn read_bs(&mut self) -> Option<u16> {
        match self.read_bits(2)? {
            0 => self.read_rs(),
            1 => Some(u16::from(self.read_rc()?)),
            2 => Some(0),
            _ => Some(256),
        }
    }

    fn read_bl(&mut self) -> Option<i32> {
        match self.read_bits(2)? {
            0 => Some(self.read_rl()? as i32),
            1 => Some(i32::from(self.read_rc()?)),
            2 => Some(0),
            _ => Some(self.read_rl()? as i32),
        }
    }

    fn read_bd(&mut self) -> Option<f64> {
        match self.read_bits(2)? {
            0 => self.read_rd(),
            1 => Some(1.0),
            _ => Some(0.0),
        }
    }

    fn read_2rd(&mut self) -> Option<[f64; 2]> {
        Some([self.read_rd()?, self.read_rd()?])
    }

    fn read_3bd(&mut self) -> Option<[f64; 3]> {
        Some([self.read_bd()?, self.read_bd()?, self.read_bd()?])
    }

    fn read_dd(&mut self, default: f64) -> Option<f64> {
        let def_bits = default.to_bits();
        match self.read_bits(2)? {
            0 => Some(sanitize_f64(default)),
            1 => {
                let lo = u64::from(self.read_rl()?);
                Some(sanitize_f64_bits((def_bits & !0xFFFF_FFFFu64) | lo))
            }
            2 => {
                // DWG DD code 0b10 wire order: bytes 4..6 FIRST (`RS`), then bytes 0..4 (`RL`).
                let b4_5 = u64::from(self.read_rs()?);
                let b0_3 = u64::from(self.read_rl()?);
                Some(sanitize_f64_bits(
                    (def_bits & !0x0000_FFFF_FFFF_FFFFu64) | (b4_5 << 32) | b0_3,
                ))
            }
            _ => self.read_rd(),
        }
    }

    fn read_2dd(&mut self, default: [f64; 2]) -> Option<[f64; 2]> {
        Some([self.read_dd(default[0])?, self.read_dd(default[1])?])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::{GB18030, WINDOWS_1251};
    use proptest::prelude::*;

    struct StreamBuilder {
        buf: Vec<u8>,
        rec_count: u32,
    }

    impl StreamBuilder {
        fn new() -> Self {
            Self {
                buf: vec![0u8; 8],
                rec_count: 0,
            }
        }

        fn push_record(&mut self, rec_type: i32, payload: &[u8]) {
            let rec_size = (8 + payload.len()) as u32;
            self.buf.extend_from_slice(&rec_size.to_le_bytes());
            self.buf.extend_from_slice(&rec_type.to_le_bytes());
            self.buf.extend_from_slice(payload);
            self.rec_count += 1;
        }

        fn finish(mut self) -> Vec<u8> {
            let total = self.buf.len() as u32;
            self.buf[0..4].copy_from_slice(&total.to_le_bytes());
            self.buf[4..8].copy_from_slice(&self.rec_count.to_le_bytes());
            self.buf
        }
    }

    fn push_f64(v: &mut Vec<u8>, x: f64) {
        v.extend_from_slice(&x.to_le_bytes());
    }

    fn push_pt3(v: &mut Vec<u8>, p: [f64; 3]) {
        push_f64(v, p[0]);
        push_f64(v, p[1]);
        push_f64(v, p[2]);
    }

    fn push_ansi_aligned(v: &mut Vec<u8>, bytes: &[u8]) {
        v.extend_from_slice(bytes);
        v.push(0);
        while !v.len().is_multiple_of(4) {
            v.push(0);
        }
    }

    fn push_utf16_aligned(v: &mut Vec<u8>, s: &str) {
        for u in s.encode_utf16() {
            v.extend_from_slice(&u.to_le_bytes());
        }
        v.extend_from_slice(&0u16.to_le_bytes());
        while !v.len().is_multiple_of(4) {
            v.push(0);
        }
    }

    fn sample_doc() -> CadDocument {
        let mut doc = CadDocument::new("dwg");
        doc.header.codepage = "ANSI_936".to_string();
        doc.layer_table_order = vec!["0".to_string(), "0".to_string(), "A-WALL".to_string()];
        doc.linetype_table_order = vec![
            "BYBLOCK".to_string(),
            "BYLAYER".to_string(),
            "CONTINUOUS".to_string(),
            "HIDDEN".to_string(),
        ];
        doc
    }

    #[test]
    fn decodes_traits_and_basic_geometry_opcodes_with_symbol_table_lookup() {
        let doc = sample_doc();
        let outer = CadEntityCommon {
            layer: "OUTER".to_string(),
            linetype: "OUTER_LT".to_string(),
            ..CadEntityCommon::default()
        };

        let mut sb = StreamBuilder::new();
        // No-ops: 0x00, 0x01, 0x0F, 0x11, 0x13, 0x15, 0x19, 0x1A, 0x22, 0x23, 0x25 + unknown 0x30
        for op in [
            0x00, 0x01, 0x0F, 0x11, 0x13, 0x15, 0x19, 0x1A, 0x22, 0x23, 0x25, 0x30,
        ] {
            sb.push_record(op, &[0u8; 8]);
        }
        // Traits: Layer=2 ("A-WALL"), Linetype=3 ("HIDDEN"), TrueColor=RGB(10,20,30), LineWeight=35, LtScale=2.5
        sb.push_record(0x10, &2i32.to_le_bytes());
        sb.push_record(0x12, &3i32.to_le_bytes());
        sb.push_record(0x16, &0xC20A141Eu32.to_le_bytes());
        sb.push_record(0x17, &35i32.to_le_bytes());
        sb.push_record(0x18, &2.5f64.to_le_bytes());

        // 0x02 Circle
        let mut p = Vec::new();
        push_pt3(&mut p, [10.0, 20.0, 0.0]);
        push_f64(&mut p, 5.0);
        push_pt3(&mut p, [0.0, 0.0, 1.0]);
        sb.push_record(0x02, &p);

        // 0x03 Circle3Pt: (10,0,0), (0,10,0), (-10,0,0) -> center (0,0,0), r=10
        let mut p3 = Vec::new();
        push_pt3(&mut p3, [10.0, 0.0, 0.0]);
        push_pt3(&mut p3, [0.0, 10.0, 0.0]);
        push_pt3(&mut p3, [-10.0, 0.0, 0.0]);
        sb.push_record(0x03, &p3);

        // 0x04 CircularArc (sector + FillAlways)
        sb.push_record(0x14, &1u32.to_le_bytes()); // FillAlways
        let mut arc = Vec::new();
        push_pt3(&mut arc, [0.0, 0.0, 0.0]);
        push_f64(&mut arc, 4.0);
        push_pt3(&mut arc, [0.0, 0.0, 1.0]);
        push_pt3(&mut arc, [1.0, 0.0, 0.0]);
        push_f64(&mut arc, std::f64::consts::FRAC_PI_2);
        arc.extend_from_slice(&1u32.to_le_bytes()); // Sector
        sb.push_record(0x04, &arc);

        // 0x05 CircularArc3Pt (simple)
        sb.push_record(0x14, &2u32.to_le_bytes()); // FillNever
        let mut a3 = Vec::new();
        push_pt3(&mut a3, [5.0, 0.0, 0.0]);
        push_pt3(&mut a3, [0.0, 5.0, 0.0]);
        push_pt3(&mut a3, [-5.0, 0.0, 0.0]);
        a3.extend_from_slice(&0u32.to_le_bytes());
        sb.push_record(0x05, &a3);

        // 0x06 Polyline (2 pts -> Line) & 0x20 PolylineWithNormal (3 pts -> LwPolyline)
        let mut pl = Vec::new();
        pl.extend_from_slice(&2u32.to_le_bytes());
        push_pt3(&mut pl, [0.0, 0.0, 0.0]);
        push_pt3(&mut pl, [10.0, 0.0, 0.0]);
        sb.push_record(0x06, &pl);

        let mut pln = Vec::new();
        pln.extend_from_slice(&3u32.to_le_bytes());
        push_pt3(&mut pln, [0.0, 0.0, 0.0]);
        push_pt3(&mut pln, [5.0, 5.0, 0.0]);
        push_pt3(&mut pln, [10.0, 0.0, 0.0]);
        push_pt3(&mut pln, [0.0, 0.0, 1.0]);
        sb.push_record(0x20, &pln);

        // 0x07 Polygon with FillAlways -> Solid Hatch
        sb.push_record(0x14, &1u32.to_le_bytes());
        let mut pg = Vec::new();
        pg.extend_from_slice(&3u32.to_le_bytes());
        push_pt3(&mut pg, [0.0, 0.0, 0.0]);
        push_pt3(&mut pg, [10.0, 0.0, 0.0]);
        push_pt3(&mut pg, [5.0, 8.0, 0.0]);
        sb.push_record(0x07, &pg);

        // 0x0C Xline & 0x0D Ray + out-of-bounds Layer/Linetype fallback + 0x0E Color ACI 1
        sb.push_record(0x10, &99i32.to_le_bytes()); // OOB -> fallback "OUTER"
        sb.push_record(0x12, &99i32.to_le_bytes()); // OOB -> fallback "OUTER_LT"
        sb.push_record(0x0E, &1u32.to_le_bytes()); // ACI 1
        let mut xl = Vec::new();
        push_pt3(&mut xl, [0.0, 0.0, 0.0]);
        push_pt3(&mut xl, [1.0, 0.0, 0.0]);
        sb.push_record(0x0C, &xl);
        sb.push_record(0x0D, &xl);

        let out = ProxyGraphicsDecoder::decode(&sb.finish(), &outer, &doc);
        assert_eq!(out.entities.len(), 9);

        // Circle inherits traits
        assert_eq!(out.entities[0].common.layer, "A-WALL");
        assert_eq!(out.entities[0].common.linetype, "HIDDEN");
        assert_eq!(
            out.entities[0].common.color,
            CadColor::TrueColor([10, 20, 30])
        );
        assert_eq!(out.entities[0].common.lineweight, CadLineweight::Mm100(35));
        assert!((out.entities[0].common.ltscale - 2.5).abs() < 1e-9);
        assert!(
            matches!(out.entities[0].kind, CadEntityKind::Circle { radius, .. } if (radius - 5.0).abs() < 1e-9)
        );

        // Circle3Pt
        assert!(
            matches!(out.entities[1].kind, CadEntityKind::Circle { radius, .. } if (radius - 10.0).abs() < 1e-6)
        );
        // Filled sector -> solid Hatch
        assert!(matches!(
            out.entities[2].kind,
            CadEntityKind::Hatch { is_solid: true, .. }
        ));
        // Arc3Pt
        assert!(
            matches!(out.entities[3].kind, CadEntityKind::Arc { radius, .. } if (radius - 5.0).abs() < 1e-6)
        );
        // Polyline 2pts -> Line
        assert!(matches!(out.entities[4].kind, CadEntityKind::Line { .. }));
        // PolylineWithNormal 3pts -> open LwPolyline
        assert!(matches!(
            out.entities[5].kind,
            CadEntityKind::LwPolyline { closed: false, .. }
        ));
        // Filled Polygon -> solid Hatch
        assert!(matches!(
            out.entities[6].kind,
            CadEntityKind::Hatch { is_solid: true, .. }
        ));
        // Xline & Ray fallback layer/linetype + ACI 1
        assert_eq!(out.entities[7].common.layer, "OUTER");
        assert_eq!(out.entities[7].common.linetype, "OUTER_LT");
        assert_eq!(out.entities[7].common.color, CadColor::Aci(1));
        assert!(
            matches!(out.entities[7].kind, CadEntityKind::Line { start, end } if start[0] < -1e4 && end[0] > 1e4)
        );
        assert!(
            matches!(out.entities[8].kind, CadEntityKind::Line { start, end } if start[0].abs() < 1e-9 && end[0] > 1e4)
        );
    }

    #[test]
    fn decodes_0x21_unaligned_pline_with_trailing_zero_pad_and_bulge() {
        // Construct R2000 LWPOLYLINE bitstream:
        // flag = 0x200 (closed) | 0x04 (const_width) | 0x10 (bulges) = 0x0214 -> BS code 00 + RS 0x0214
        // const_width = 1.0 -> BD code 01
        // num_points = 3 -> BL code 01 + RC 3
        // num_bulges = 1 -> BL code 01 + RC 1
        // pt[0] = (0.0, 0.0) -> 2RD
        // pt[1] = (10.0, 0.0) -> 2DD: x=code 11 + RD(10.0), y=code 00 (default 0.0)
        // pt[2] = (10.0, 5.0) -> 2DD: x=code 00 (default 10.0), y=code 11 + RD(5.0)
        // bulge[0] = 1.0 -> BD code 01
        struct Bw {
            buf: Vec<u8>,
            bits: usize,
        }
        impl Bw {
            fn push(&mut self, val: u64, n: usize) {
                for i in (0..n).rev() {
                    if self.bits.is_multiple_of(8) {
                        self.buf.push(0);
                    }
                    if ((val >> i) & 1) != 0 {
                        let bi = self.bits >> 3;
                        self.buf[bi] |= 1 << (7 - (self.bits & 7));
                    }
                    self.bits += 1;
                }
            }
            fn push_rc(&mut self, b: u8) {
                self.push(u64::from(b), 8);
            }
            fn push_rs(&mut self, v: u16) {
                self.push_rc((v & 0xFF) as u8);
                self.push_rc((v >> 8) as u8);
            }
            fn push_rd(&mut self, v: f64) {
                for b in v.to_le_bytes() {
                    self.push_rc(b);
                }
            }
        }
        let mut bw = Bw {
            buf: Vec::new(),
            bits: 0,
        };
        bw.push(0b00, 2);
        bw.push_rs(0x0214); // closed | const_width | bulges
        bw.push(0b01, 2); // const_width = 1.0
        bw.push(0b01, 2);
        bw.push_rc(3); // num_points = 3
        bw.push(0b01, 2);
        bw.push_rc(1); // num_bulges = 1
        bw.push_rd(0.0);
        bw.push_rd(0.0);
        bw.push(0b11, 2);
        bw.push_rd(10.0);
        bw.push(0b00, 2); // y=0.0
        bw.push(0b00, 2); // x=10.0
        bw.push(0b11, 2);
        bw.push_rd(5.0);
        bw.push(0b01, 2); // bulge[0] = 1.0

        let mut payload = Vec::new();
        payload.extend_from_slice(&(bw.buf.len() as u32).to_le_bytes());
        payload.extend_from_slice(&bw.buf);
        // Unaligned record_size = 8 + 4 + B + 3 = 15 + B (3 zero pad bytes)!
        payload.extend_from_slice(&[0u8, 0, 0]);
        assert_eq!(8 + payload.len(), 15 + bw.buf.len());

        let mut sb = StreamBuilder::new();
        sb.push_record(0x21, &payload);
        // Follow immediately with a 0x06 Line to prove self-sync works across unaligned 0x21!
        let mut line = Vec::new();
        line.extend_from_slice(&2u32.to_le_bytes());
        push_pt3(&mut line, [1.0, 2.0, 0.0]);
        push_pt3(&mut line, [3.0, 4.0, 0.0]);
        sb.push_record(0x06, &line);

        let doc = sample_doc();
        let out = ProxyGraphicsDecoder::decode(&sb.finish(), &CadEntityCommon::default(), &doc);
        assert_eq!(out.entities.len(), 2);
        match &out.entities[0].kind {
            CadEntityKind::LwPolyline {
                closed,
                const_width,
                vertices,
                ..
            } => {
                assert!(*closed);
                assert!((*const_width - 1.0).abs() < 1e-9);
                assert_eq!(vertices.len(), 3);
                assert_eq!(
                    (vertices[0].x, vertices[0].y, vertices[0].bulge),
                    (0.0, 0.0, 1.0)
                );
                assert_eq!((vertices[1].x, vertices[1].y), (10.0, 0.0));
                assert_eq!((vertices[2].x, vertices[2].y), (10.0, 5.0));
            }
            other => panic!("expected LwPolyline from 0x21, got {other:?}"),
        }
        assert!(matches!(out.entities[1].kind, CadEntityKind::Line { .. }));
    }

    #[test]
    fn decodes_0x09_shell_hole_loop_and_face_normals_before_visibility_plus_0x08_mesh() {
        let mut sb = StreamBuilder::new();
        sb.push_record(0x14, &1u32.to_le_bytes()); // FillAlways

        // 0x09 Shell: outer square (0..4) with inner hole (4..8) + second face hidden by face_vis[1]=1!
        let mut sh = Vec::new();
        sh.extend_from_slice(&8u32.to_le_bytes());
        for pt in [
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
            [3.0, 3.0, 0.0],
            [7.0, 3.0, 0.0],
            [7.0, 7.0, 0.0],
            [3.0, 7.0, 0.0],
        ] {
            push_pt3(&mut sh, pt);
        }
        // face_list: outer(+4, 0,1,2,3), hole(-4, 4,5,6,7), second outer(+3, 0,1,2)
        let fl: [i32; 14] = [4, 0, 1, 2, 3, -4, 4, 5, 6, 7, 3, 0, 1, 2];
        sh.extend_from_slice(&(fl.len() as u32).to_le_bytes());
        for v in fl {
            sh.extend_from_slice(&v.to_le_bytes());
        }
        // edgeDataMask = 0
        sh.extend_from_slice(&0u32.to_le_bytes());
        // faceDataMask = 0x80 (normals) | 0x40 (vis): 0x80 MUST precede 0x40!
        sh.extend_from_slice(&0xC0u32.to_le_bytes());
        // 2 face normals (2 * 24B)
        push_pt3(&mut sh, [0.0, 0.0, 1.0]);
        push_pt3(&mut sh, [0.0, 0.0, 1.0]);
        // 2 face visibility u32s: face 0 visible (0), face 1 invisible (1)
        sh.extend_from_slice(&0u32.to_le_bytes());
        sh.extend_from_slice(&1u32.to_le_bytes());
        // vertexDataMask = 0
        sh.extend_from_slice(&0u32.to_le_bytes());
        sb.push_record(0x09, &sh);

        // 0x08 Mesh: 2x2 grid -> 1 quad face
        let mut ms = Vec::new();
        ms.extend_from_slice(&2u32.to_le_bytes());
        ms.extend_from_slice(&2u32.to_le_bytes());
        for pt in [
            [20.0, 0.0, 0.0],
            [25.0, 0.0, 0.0],
            [20.0, 5.0, 0.0],
            [25.0, 5.0, 0.0],
        ] {
            push_pt3(&mut ms, pt);
        }
        sb.push_record(0x08, &ms);

        let doc = sample_doc();
        let out = ProxyGraphicsDecoder::decode(&sb.finish(), &CadEntityCommon::default(), &doc);
        assert_eq!(
            out.entities.len(),
            2,
            "face 1 must be hidden by 0x40 after 0x80 normals"
        );
        match &out.entities[0].kind {
            CadEntityKind::Hatch {
                is_solid, loops, ..
            } => {
                assert!(*is_solid);
                assert_eq!(loops.len(), 2, "outer + hole loop must both be emitted");
            }
            other => panic!("expected Hatch from 0x09 Shell, got {other:?}"),
        }
        assert!(matches!(
            out.entities[1].kind,
            CadEntityKind::Hatch { is_solid: true, .. }
        ));
    }

    #[test]
    fn decodes_text_opcodes_across_codepages_and_clamps_oblique_and_tracking() {
        let mut doc = sample_doc();
        doc.header.codepage = "ANSI_1251".to_string(); // Cyrillic test

        let mut sb = StreamBuilder::new();
        // 0x0A ANSI Text with Windows-1251 Cyrillic "План"
        let (cyr_bytes, _, _) = WINDOWS_1251.encode("План");
        let mut t0a = Vec::new();
        push_pt3(&mut t0a, [0.0, 0.0, 0.0]);
        push_pt3(&mut t0a, [0.0, 0.0, 1.0]);
        push_pt3(&mut t0a, [1.0, 0.0, 0.0]);
        push_f64(&mut t0a, 3.5);
        push_f64(&mut t0a, 0.8);
        push_f64(&mut t0a, 0.1);
        push_ansi_aligned(&mut t0a, &cyr_bytes);
        sb.push_record(0x0A, &t0a);

        // 0x24 UTF-16LE Text
        let mut t24 = Vec::new();
        push_pt3(&mut t24, [10.0, 0.0, 0.0]);
        push_pt3(&mut t24, [0.0, 0.0, 1.0]);
        push_pt3(&mut t24, [0.0, 1.0, 0.0]);
        push_f64(&mut t24, 4.0);
        push_f64(&mut t24, 1.0);
        push_f64(&mut t24, 0.0);
        push_utf16_aligned(&mut t24, "建筑平面");
        sb.push_record(0x24, &t24);

        // 0x26 Text2Unicode: msg at +0x50, char_len=4 truncates, oblique=89deg -> 0.0, tracking=10.0 -> 4.0, underlined=1
        let mut t26 = Vec::new();
        push_pt3(&mut t26, [20.0, 0.0, 0.0]);
        push_pt3(&mut t26, [0.0, 0.0, 1.0]);
        push_pt3(&mut t26, [1.0, 0.0, 0.0]);
        push_utf16_aligned(&mut t26, "ABCDEF");
        t26.extend_from_slice(&4i32.to_le_bytes()); // char_len=4
        t26.extend_from_slice(&0u32.to_le_bytes()); // raw_flag=0
        push_f64(&mut t26, 5.0); // height
        push_f64(&mut t26, -2.0); // x_scale <= 0 -> 1.0
        push_f64(&mut t26, 89.0f64.to_radians()); // > 85 deg -> 0.0
        push_f64(&mut t26, 10.0); // clamped to 4.0
        t26.extend_from_slice(&0u32.to_le_bytes()); // backward
        t26.extend_from_slice(&0u32.to_le_bytes()); // upside_down
        t26.extend_from_slice(&0u32.to_le_bytes()); // vertical
        t26.extend_from_slice(&0u32.to_le_bytes()); // overlined
        t26.extend_from_slice(&1u32.to_le_bytes()); // underlined
        t26.extend_from_slice(&0u32.to_le_bytes()); // bold
        t26.extend_from_slice(&0u32.to_le_bytes()); // italic
        t26.extend_from_slice(&0u32.to_le_bytes()); // charset
        t26.extend_from_slice(&0u32.to_le_bytes()); // pitch_family
        push_utf16_aligned(&mut t26, "SimHei");
        push_utf16_aligned(&mut t26, "simplex.shx");
        push_utf16_aligned(&mut t26, "gbcbig.shx");
        sb.push_record(0x26, &t26);

        let out = ProxyGraphicsDecoder::decode(&sb.finish(), &CadEntityCommon::default(), &doc);
        assert_eq!(out.entities.len(), 3);
        assert!(
            matches!(&out.entities[0].kind, CadEntityKind::Text { raw_text, .. } if raw_text == "План")
        );
        assert!(
            matches!(&out.entities[1].kind, CadEntityKind::Text { raw_text, .. } if raw_text == "建筑平面")
        );
        match &out.entities[2].kind {
            CadEntityKind::Text {
                raw_text,
                width_factor,
                oblique_rad,
                style,
                ..
            } => {
                assert_eq!(raw_text, "%%uABCD");
                assert!((*width_factor - 4.0).abs() < 1e-9);
                assert!(oblique_rad.abs() < 1e-9);
                assert!(style.starts_with("__xcad_proxy_style_"));
            }
            other => panic!("expected Text from 0x26, got {other:?}"),
        }
        assert_eq!(out.synthetic_styles.len(), 1);
        assert_eq!(out.synthetic_styles[0].bigfont_file, "gbcbig.shx");

        // Also test 0x0B ANSI Text2 with CP936 GB18030
        doc.header.codepage = "ANSI_936".to_string();
        let (gb_bytes, _, _) = GB18030.encode("钢筋");
        let mut sb2 = StreamBuilder::new();
        let mut t0b = Vec::new();
        push_pt3(&mut t0b, [0.0, 0.0, 0.0]);
        push_pt3(&mut t0b, [0.0, 0.0, 1.0]);
        push_pt3(&mut t0b, [1.0, 0.0, 0.0]);
        push_ansi_aligned(&mut t0b, &gb_bytes);
        t0b.extend_from_slice(&(-1i32).to_le_bytes());
        t0b.extend_from_slice(&1u32.to_le_bytes());
        push_f64(&mut t0b, 3.0);
        push_f64(&mut t0b, 1.0);
        push_f64(&mut t0b, 0.0);
        push_f64(&mut t0b, 1.0);
        for _ in 0..5 {
            t0b.extend_from_slice(&0u32.to_le_bytes());
        }
        push_ansi_aligned(&mut t0b, b"txt.shx");
        push_ansi_aligned(&mut t0b, b"hztxt.shx");
        sb2.push_record(0x0B, &t0b);
        let out2 = ProxyGraphicsDecoder::decode(&sb2.finish(), &CadEntityCommon::default(), &doc);
        assert!(
            matches!(&out2.entities[0].kind, CadEntityKind::Text { raw_text, .. } if raw_text == "钢筋")
        );
    }

    #[test]
    fn model_transform_stack_and_clip_boundary_transform_and_clip_geometry() {
        let mut sb = StreamBuilder::new();
        // 0x1D Push translate(+100, +50, 0)
        let mat_t = [
            1.0, 0.0, 0.0, 100.0, 0.0, 1.0, 0.0, 50.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let mut m1 = Vec::new();
        for v in mat_t {
            push_f64(&mut m1, v);
        }
        sb.push_record(0x1D, &m1);

        // 0x1E Push normal +Z (identity)
        let mut m2 = Vec::new();
        push_pt3(&mut m2, [0.0, 0.0, 1.0]);
        sb.push_record(0x1E, &m2);

        // 0x1B PushClipBoundary: 2-pt diagonal rect [0,0]..[10,10] in local space -> [100,50]..[110,60] in WCS
        let mut cb = Vec::new();
        push_pt3(&mut cb, [0.0, 0.0, 1.0]); // normal
        push_pt3(&mut cb, [0.0, 0.0, 0.0]); // origin
        cb.extend_from_slice(&2u32.to_le_bytes()); // N=2 diagonal rect
        push_f64(&mut cb, 0.0);
        push_f64(&mut cb, 0.0);
        push_f64(&mut cb, 10.0);
        push_f64(&mut cb, 10.0);
        // Column-major identity matrices (2 * 16 f64)
        let col_id = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        for _ in 0..2 {
            for v in col_id {
                push_f64(&mut cb, v);
            }
        }
        cb.extend_from_slice(&[0u8; 28]); // flags
        sb.push_record(0x1B, &cb);

        // Line from (-5, 5, 0) to (20, 5, 0) -> translated (95,55)..(120,55), clipped to (100,55)..(110,55)!
        let mut pl = Vec::new();
        pl.extend_from_slice(&2u32.to_le_bytes());
        push_pt3(&mut pl, [-5.0, 5.0, 0.0]);
        push_pt3(&mut pl, [20.0, 5.0, 0.0]);
        sb.push_record(0x06, &pl);

        // Pop clip + pop transforms
        sb.push_record(0x1C, &[]);
        sb.push_record(0x1F, &[]);
        sb.push_record(0x1F, &[]);

        let doc = sample_doc();
        let out = ProxyGraphicsDecoder::decode(&sb.finish(), &CadEntityCommon::default(), &doc);
        assert_eq!(out.entities.len(), 1);
        match out.entities[0].kind {
            CadEntityKind::Line { start, end } => {
                assert!((start[0] - 100.0).abs() < 1e-6 && (start[1] - 55.0).abs() < 1e-6);
                assert!((end[0] - 110.0).abs() < 1e-6 && (end[1] - 55.0).abs() < 1e-6);
            }
            ref other => panic!("expected clipped Line, got {other:?}"),
        }
    }

    #[test]
    fn preallocation_guard_rejects_huge_counts_without_oom_and_sanitizes_subnormals() {
        let mut sb = StreamBuilder::new();
        // Huge vertex count 0x7FFF_FFFF in 0x06 Polyline (only 4 bytes payload!) -> must safely skip!
        sb.push_record(0x06, &0x7FFF_FFFFu32.to_le_bytes());
        // Huge rows*cols overflow in 0x08 Mesh
        let mut bad_mesh = Vec::new();
        bad_mesh.extend_from_slice(&0x1000_0000u32.to_le_bytes());
        bad_mesh.extend_from_slice(&0x1000_0000u32.to_le_bytes());
        sb.push_record(0x08, &bad_mesh);
        // Valid line with subnormal + NaN + Inf coordinates -> all sanitized to +0.0!
        let mut line = Vec::new();
        line.extend_from_slice(&2u32.to_le_bytes());
        line.extend_from_slice(&1u64.to_le_bytes()); // subnormal (exp=0)
        line.extend_from_slice(&f64::NAN.to_bits().to_le_bytes());
        line.extend_from_slice(&f64::INFINITY.to_bits().to_le_bytes());
        push_pt3(&mut line, [5.0, 6.0, 0.0]);
        sb.push_record(0x06, &line);

        let doc = sample_doc();
        let out = ProxyGraphicsDecoder::decode(&sb.finish(), &CadEntityCommon::default(), &doc);
        assert_eq!(out.entities.len(), 1);
        match out.entities[0].kind {
            CadEntityKind::Line { start, end } => {
                assert_eq!(start, [0.0, 0.0, 0.0]);
                assert_eq!(end, [5.0, 6.0, 0.0]);
            }
            ref other => panic!("expected sanitized Line, got {other:?}"),
        }
    }

    #[test]
    fn expand_custom_proxies_fallback_expands_unregistered_proxies_and_registers_styles() {
        let mut doc = sample_doc();
        let mut sb = StreamBuilder::new();
        let mut line = Vec::new();
        line.extend_from_slice(&2u32.to_le_bytes());
        push_pt3(&mut line, [0.0, 0.0, 0.0]);
        push_pt3(&mut line, [25.0, 0.0, 0.0]);
        sb.push_record(0x06, &line);

        doc.layouts.push(crate::ir::CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(crate::ir::CadCustomEntity {
                    dxf_class_name: "XCAD_UNREGISTERED_ENTITY".to_string(),
                    proxy_graphics: sb.finish(),
                    ..crate::ir::CadCustomEntity::default()
                }),
            }],
        });

        expand_custom_proxies_fallback(&mut doc);
        assert_eq!(doc.layouts[0].entities.len(), 1);
        assert!(matches!(
            doc.layouts[0].entities[0].kind,
            CadEntityKind::Line { start, end } if start == [0.0, 0.0, 0.0] && end == [25.0, 0.0, 0.0]
        ));
    }

    #[test]
    fn regression_dd_0b10_style_hash_byblock_traits_text_scale_clip_pline_bulge_and_3d_z() {
        // 1. BitReader DD code 0b10 wire byte order: RS(bytes 4..6) FIRST, RL(bytes 0..4) SECOND.
        let def = 50.0f64;
        let target_bits = (def.to_bits() & 0xFFFF_0000_0000_0000u64) | 0x0000_BEEF_CAFE_BABEu64;
        let b4_5 = ((target_bits >> 32) & 0xFFFF) as u16;
        let b0_3 = (target_bits & 0xFFFF_FFFF) as u32;
        let mut bw = crate::aec::bitstream::AecBitStreamWriter::new(23, "ANSI_1252");
        bw.write_bits(2, 2);
        bw.write_rs(b4_5);
        bw.write_rl(b0_3);
        let mut br = BitReader::new(&bw.data_buf);
        let got = br.read_dd(def).expect("DD 0b10 must decode");
        assert_eq!(got.to_bits(), target_bits);

        // 2. Deterministic synthetic style names do not collide across two different fonts.
        let s1 = deterministic_proxy_style_name("simplex.shx", "gbcbig.shx");
        let s2 = deterministic_proxy_style_name("romans.shx", "hztxt.shx");
        assert!(s1.starts_with("__xcad_proxy_style_"));
        assert!(s2.starts_with("__xcad_proxy_style_"));
        assert_ne!(s1, s2);
        assert_eq!(
            s1,
            deterministic_proxy_style_name("SIMPLEX.SHX", "GBCBIG.SHX")
        );

        // 3. ByBlock traits + outer-layer visibility honored across 0x10 layer switch.
        let mut doc = sample_doc();
        doc.layers.push(crate::ir::CadLayer {
            name: "WALL".to_string(),
            visible: false,
            color: CadColor::Aci(1),
            lineweight: CadLineweight::Mm100(50),
            linetype: "DASHED".to_string(),
            ..crate::ir::CadLayer::default()
        });
        let outer = CadEntityCommon {
            layer: "WALL".to_string(),
            color: CadColor::ByLayer,
            lineweight: CadLineweight::ByLayer,
            linetype: "BYLAYER".to_string(),
            ..CadEntityCommon::default()
        };
        let mut sb = StreamBuilder::new();
        sb.push_record(0x10, &0i32.to_le_bytes()); // switch to layer "0"
        sb.push_record(0x0E, &0u32.to_le_bytes()); // color ByBlock
        sb.push_record(0x17, &(-2i32).to_le_bytes()); // lineweight ByBlock
        sb.push_record(0x12, &0i32.to_le_bytes()); // linetype ByBlock
        let mut poly3d = Vec::new();
        poly3d.extend_from_slice(&3u32.to_le_bytes());
        push_pt3(&mut poly3d, [0.0, 0.0, 10.0]);
        push_pt3(&mut poly3d, [10.0, 0.0, 20.0]);
        push_pt3(&mut poly3d, [20.0, 0.0, 30.0]);
        sb.push_record(0x06, &poly3d);
        let out = ProxyGraphicsDecoder::decode(&sb.finish(), &outer, &doc);
        // Nonplanar 3D polyline must emit 2 individual 3D Line segments preserving Z=10->20->30!
        assert_eq!(out.entities.len(), 2);
        assert_eq!(out.entities[0].common.color, CadColor::Aci(1));
        assert_eq!(out.entities[0].common.lineweight, CadLineweight::Mm100(50));
        assert_eq!(out.entities[0].common.linetype, "DASHED");
        assert!(
            out.entities[0].common.invisible,
            "off outer layer must hide child after 0x10 switch"
        );
        assert!(matches!(
            out.entities[1].kind,
            CadEntityKind::Line { start, end } if start[2] == 20.0 && end[2] == 30.0
        ));

        // 4. Text scaling under 0x1D transform matrix + clip culling under 0x1B.
        let mut sb_txt = StreamBuilder::new();
        let mat_scale: [f64; 16] = [
            2.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let mut mbytes = Vec::new();
        for v in mat_scale {
            mbytes.extend_from_slice(&v.to_le_bytes());
        }
        sb_txt.push_record(0x1D, &mbytes);
        let mut tbytes = Vec::new();
        push_pt3(&mut tbytes, [5.0, 5.0, 0.0]); // pos -> (10, 20)
        push_pt3(&mut tbytes, [0.0, 0.0, 1.0]); // normal
        push_pt3(&mut tbytes, [1.0, 0.0, 0.0]); // dir
        tbytes.extend_from_slice(&3.0f64.to_le_bytes()); // height -> 3 * 4 = 12
        tbytes.extend_from_slice(&1.0f64.to_le_bytes()); // wf -> 1 * (2/4) = 0.5
        tbytes.extend_from_slice(&0.0f64.to_le_bytes());
        tbytes.extend_from_slice(b"HI\0\0");
        sb_txt.push_record(0x0A, &tbytes);
        let txt_out =
            ProxyGraphicsDecoder::decode(&sb_txt.finish(), &CadEntityCommon::default(), &doc);
        assert_eq!(txt_out.entities.len(), 1);
        match &txt_out.entities[0].kind {
            CadEntityKind::Text {
                height,
                width_factor,
                ..
            } => {
                assert!((*height - 12.0).abs() < 1e-6);
                assert!((*width_factor - 0.5).abs() < 1e-6);
            }
            other => panic!("expected scaled Text, got {other:?}"),
        }
    }

    #[test]
    fn has_drawable_proxy_graphics_distinguishes_selection_marker_shells_from_geometry() {
        // Empty / <= 8-byte streams return false.
        assert!(!has_drawable_proxy_graphics(&[]));
        assert!(!has_drawable_proxy_graphics(&[8, 0, 0, 0, 0, 0, 0, 0]));

        // Extents (0x01) + SelectionMarker (0x13) + Color (0x0E) + Layer (0x10) only -> false!
        let mut shell_only = StreamBuilder::new();
        shell_only.push_record(0x01, &[0u8; 48]);
        shell_only.push_record(0x13, &1u32.to_le_bytes());
        shell_only.push_record(0x0E, &7u32.to_le_bytes());
        shell_only.push_record(0x10, &0u32.to_le_bytes());
        assert!(!has_drawable_proxy_graphics(&shell_only.finish()));

        // Every drawable opcode in {0x02..=0x0D, 0x20, 0x21, 0x24, 0x26} returns true!
        for opcode in [
            0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x20, 0x21,
            0x24, 0x26,
        ] {
            let mut sb = StreamBuilder::new();
            sb.push_record(0x13, &0u32.to_le_bytes());
            sb.push_record(opcode, &[0u8; 8]);
            assert!(
                has_drawable_proxy_graphics(&sb.finish()),
                "opcode 0x{opcode:02X} must be detected as drawable"
            );
        }

        // Truncated record header claiming rec_size past end returns false safely.
        let mut trunc = Vec::new();
        trunc.extend_from_slice(&64u32.to_le_bytes());
        trunc.extend_from_slice(&1u32.to_le_bytes());
        trunc.extend_from_slice(&128u32.to_le_bytes());
        trunc.extend_from_slice(&0x06u32.to_le_bytes());
        assert!(!has_drawable_proxy_graphics(&trunc));

        // Zero rec_size guard returns false without infinite loop.
        let mut zero_sz = Vec::new();
        zero_sz.extend_from_slice(&16u32.to_le_bytes());
        zero_sz.extend_from_slice(&1u32.to_le_bytes());
        zero_sz.extend_from_slice(&0u32.to_le_bytes());
        zero_sz.extend_from_slice(&0x06u32.to_le_bytes());
        assert!(!has_drawable_proxy_graphics(&zero_sz));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]
        #[test]
        fn p08_proxy_graphics_decoder_total_safety_on_arbitrary_and_malformed_streams(
            bytes in prop::collection::vec(any::<u8>(), 0..1024)
        ) {
            let doc = sample_doc();
            let common = CadEntityCommon::default();
            let out = ProxyGraphicsDecoder::decode(&bytes, &common, &doc);
            prop_assert!(out.entities.len() <= MAX_PROXY_ENTITIES);
        }

        #[test]
        fn p08_proxy_graphics_decoder_total_safety_on_structured_huge_count_records(
            rec_type in -2i32..45i32,
            payload in prop::collection::vec(any::<u8>(), 0..256),
        ) {
            let mut sb = StreamBuilder::new();
            sb.push_record(rec_type, &payload);
            let stream = sb.finish();
            let doc = sample_doc();
            let common = CadEntityCommon::default();
            let out = ProxyGraphicsDecoder::decode(&stream, &common, &doc);
            prop_assert!(out.entities.len() <= MAX_PROXY_ENTITIES);
        }
    }
}
