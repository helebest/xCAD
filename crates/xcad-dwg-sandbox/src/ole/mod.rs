//! Pure-Rust `#![forbid(unsafe_code)]` offline `OLE2FRAME` compound-document (`[MS-CFB]`),
//! metafile (`[MS-WMF]` / `[MS-EMF]` / `"WMFC"`), and DIB-to-BMP rendering engine.

#![forbid(unsafe_code)]

pub mod cfb;
pub mod dib;
pub mod emf;
pub mod wmf;

use crate::ir::{
    CadColor, CadEmbeddedRaster, CadEntity, CadEntityCommon, CadEntityKind, CadHatchLoop,
    CadLineweight, CadOle2Frame, CadOleText, CadPolylineVertex, CadRasterImage,
};
use std::collections::{BTreeMap, HashMap};
use std::f64::consts::TAU;

/// Hard byte cap for a single `OLE2FRAME` binary payload (`32 MiB`).
pub const MAX_OLE2_ENTITY_BYTES: usize = 32 * 1024 * 1024;
/// Hard cumulative byte cap for all `OLE2FRAME` payloads in one drawing (`128 MiB`).
pub const MAX_OLE2_DOC_BYTES: usize = 128 * 1024 * 1024;
/// Maximum number of WMF/EMF records executed by the bounded GDI VM per `OLE2FRAME`.
pub const MAX_METAFILE_RECORDS: usize = 100_000;
/// Maximum number of GDI object slots allocated per `OLE2FRAME`.
pub const MAX_GDI_OBJECTS: usize = 4_096;
/// Maximum number of vector primitives retained per `OLE2FRAME`.
pub const MAX_OLE_VECTOR_PRIMS: usize = 100_000;
/// Maximum number of embedded rasters extracted per `OLE2FRAME`.
pub const MAX_OLE_RASTERS_PER_FRAME: usize = 32;

/// High-bit tag for deterministic synthetic `IMAGEDEF` handles belonging to embedded OLE rasters.
pub const SYNTHETIC_OLE_IMAGEDEF_BIT: u64 = 0x8000_0000_0000_0000;

#[derive(Clone, Debug)]
pub(crate) struct GdiPen {
    pub null: bool,
    pub rgba: [u8; 4],
}

impl Default for GdiPen {
    fn default() -> Self {
        Self {
            null: false,
            rgba: [0, 0, 0, 255],
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct GdiBrush {
    pub null: bool,
    pub rgba: [u8; 4],
}

impl Default for GdiBrush {
    fn default() -> Self {
        Self {
            null: false,
            rgba: [255, 255, 255, 255],
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct GdiFont {
    pub height: i32,
    pub escapement: i32,
    pub bold: bool,
    pub italic: bool,
    pub charset: u8,
    pub face_name: String,
}

impl Default for GdiFont {
    fn default() -> Self {
        Self {
            height: -12,
            escapement: 0,
            bold: false,
            italic: false,
            charset: 1,
            face_name: "sans-serif".to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum GdiObject {
    Pen(GdiPen),
    Brush(GdiBrush),
    Font(GdiFont),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GdiWorldXform {
    pub m11: f64,
    pub m12: f64,
    pub m21: f64,
    pub m22: f64,
    pub dx: f64,
    pub dy: f64,
}

impl GdiWorldXform {
    pub const fn identity() -> Self {
        Self {
            m11: 1.0,
            m12: 0.0,
            m21: 0.0,
            m22: 1.0,
            dx: 0.0,
            dy: 0.0,
        }
    }

    pub fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        [
            p[0] * self.m11 + p[1] * self.m21 + self.dx,
            p[0] * self.m12 + p[1] * self.m22 + self.dy,
        ]
    }

    pub fn compose(&self, rhs: &Self) -> Self {
        Self {
            m11: self.m11 * rhs.m11 + self.m12 * rhs.m21,
            m12: self.m11 * rhs.m12 + self.m12 * rhs.m22,
            m21: self.m21 * rhs.m11 + self.m22 * rhs.m21,
            m22: self.m21 * rhs.m12 + self.m22 * rhs.m22,
            dx: self.dx * rhs.m11 + self.dy * rhs.m21 + rhs.dx,
            dy: self.dx * rhs.m12 + self.dy * rhs.m22 + rhs.dy,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct GdiDcState {
    pub is_wmf: bool,
    pub map_mode: u32,
    /// Reference device resolution `[px_per_mm_x, px_per_mm_y]` from `EMR_HEADER` `szlDevice / szlMillimeters`.
    pub dev_px_per_mm: [f64; 2],
    pub win_org: [f64; 2],
    pub win_ext: [f64; 2],
    pub vp_org: [f64; 2],
    pub vp_ext: [f64; 2],
    pub has_win_ext: bool,
    pub has_vp_ext: bool,
    pub world_xform: GdiWorldXform,
    pub cur_pos: [f64; 2],
    pub pen: GdiPen,
    pub brush: GdiBrush,
    pub font: GdiFont,
    pub text_rgba: [u8; 4],
    pub bk_rgba: [u8; 4],
    pub bk_opaque: bool,
    pub text_align: u32,
    pub clip_rect: Option<[f64; 4]>,
}

impl Default for GdiDcState {
    fn default() -> Self {
        const DEFAULT_PX_PER_MM: f64 = 96.0 / 25.4;
        Self {
            is_wmf: false,
            map_mode: 1, // MM_TEXT
            dev_px_per_mm: [DEFAULT_PX_PER_MM, DEFAULT_PX_PER_MM],
            win_org: [0.0, 0.0],
            win_ext: [1.0, 1.0],
            vp_org: [0.0, 0.0],
            vp_ext: [1.0, 1.0],
            has_win_ext: false,
            has_vp_ext: false,
            world_xform: GdiWorldXform::identity(),
            cur_pos: [0.0, 0.0],
            pen: GdiPen::default(),
            brush: GdiBrush::default(),
            font: GdiFont::default(),
            text_rgba: [0, 0, 0, 255],
            bk_rgba: [255, 255, 255, 255],
            bk_opaque: false,
            text_align: 0,
            clip_rect: None,
        }
    }
}

impl GdiDcState {
    /// Returns the `[MS-EMF]` 2.1.21 page-to-device scale `[sx, sy]` for the active GDI mapping mode.
    pub fn page_scale(&self) -> [f64; 2] {
        let [px_mm_x, px_mm_y] = self.dev_px_per_mm;
        let dpi_x = px_mm_x * 25.4;
        let dpi_y = px_mm_y * 25.4;
        match self.map_mode {
            // MM_TEXT: 1 logical unit == 1 device pixel (+x right, +y down)
            1 => {
                if self.is_wmf && self.has_win_ext && self.has_vp_ext {
                    [
                        self.vp_ext[0] / self.win_ext[0],
                        self.vp_ext[1] / self.win_ext[1],
                    ]
                } else {
                    [1.0, 1.0]
                }
            }
            // MM_LOMETRIC: 0.1 mm (+y up)
            2 => [px_mm_x / 10.0, -px_mm_y / 10.0],
            // MM_HIMETRIC: 0.01 mm (+y up)
            3 => [px_mm_x / 100.0, -px_mm_y / 100.0],
            // MM_LOENGLISH: 0.01 in (+y up)
            4 => [dpi_x / 100.0, -dpi_y / 100.0],
            // MM_HIENGLISH: 0.001 in (+y up)
            5 => [dpi_x / 1000.0, -dpi_y / 1000.0],
            // MM_TWIPS: 1/1440 in (+y up)
            6 => [dpi_x / 1440.0, -dpi_y / 1440.0],
            // MM_ISOTROPIC: aspect-preserving vp_ext / win_ext
            7 => {
                if self.has_win_ext
                    && self.has_vp_ext
                    && self.win_ext[0].abs() > 1.0e-9
                    && self.win_ext[1].abs() > 1.0e-9
                {
                    let sx = self.vp_ext[0] / self.win_ext[0];
                    let sy = self.vp_ext[1] / self.win_ext[1];
                    let mag = sx.abs().min(sy.abs());
                    [sx.signum() * mag, sy.signum() * mag]
                } else {
                    [1.0, 1.0]
                }
            }
            // MM_ANISOTROPIC: independent vp_ext / win_ext
            8 if self.has_win_ext
                && self.has_vp_ext
                && self.win_ext[0].abs() > 1.0e-9
                && self.win_ext[1].abs() > 1.0e-9 =>
            {
                [
                    self.vp_ext[0] / self.win_ext[0],
                    self.vp_ext[1] / self.win_ext[1],
                ]
            }
            _ => [1.0, 1.0],
        }
    }

    /// Transitions `map_mode`, seeding `(win_ext, vp_ext)` from the previous mode's effective
    /// scale when entering `MM_ISOTROPIC (7)` or `MM_ANISOTROPIC (8)` per Windows GDI rules.
    pub fn set_map_mode(&mut self, new_mode: u32) {
        if matches!(new_mode, 7 | 8) && !matches!(self.map_mode, 7 | 8) {
            let prev = self.page_scale();
            self.win_ext = [1.0, 1.0];
            self.vp_ext = prev;
            self.has_win_ext = true;
            self.has_vp_ext = true;
        }
        self.map_mode = new_mode;
    }

    #[inline]
    pub fn allows_ext_mutation(&self) -> bool {
        self.is_wmf || matches!(self.map_mode, 7 | 8)
    }

    pub fn scale_x(&self) -> f64 {
        let [sx, _] = self.page_scale();
        sx * self.world_xform.m11.hypot(self.world_xform.m12)
    }

    pub fn scale_y(&self) -> f64 {
        let [_, sy] = self.page_scale();
        sy * self.world_xform.m21.hypot(self.world_xform.m22)
    }

    pub fn map_pt(&self, pt: [f64; 2]) -> [f64; 2] {
        let w = self.world_xform.apply(pt);
        let [sx, sy] = self.page_scale();
        [
            (w[0] - self.win_org[0]) * sx + self.vp_org[0],
            (w[1] - self.win_org[1]) * sy + self.vp_org[1],
        ]
    }

    pub fn effective_font_height_dev(&self) -> f64 {
        let raw_h = if self.font.height < 0 {
            f64::from(self.font.height.saturating_neg())
        } else if self.font.height > 0 {
            f64::from(self.font.height) * 0.85
        } else {
            12.0
        };
        (raw_h * self.scale_y().abs()).max(1.0e-3)
    }

    pub fn select_object(&mut self, handle: u32, objects: &HashMap<u32, GdiObject>) {
        // Windows GDI stock objects (`0x8000_0000 ..= 0x8000_0013`)
        if (handle & 0x8000_0000) != 0 {
            match handle & 0xFFFF {
                0 => {
                    self.brush = GdiBrush {
                        null: false,
                        rgba: [255, 255, 255, 255],
                    }
                } // WHITE_BRUSH
                1 => {
                    self.brush = GdiBrush {
                        null: false,
                        rgba: [192, 192, 192, 255],
                    }
                } // LTGRAY_BRUSH
                2 => {
                    self.brush = GdiBrush {
                        null: false,
                        rgba: [128, 128, 128, 255],
                    }
                } // GRAY_BRUSH
                3 => {
                    self.brush = GdiBrush {
                        null: false,
                        rgba: [64, 64, 64, 255],
                    }
                } // DKGRAY_BRUSH
                4 => {
                    self.brush = GdiBrush {
                        null: false,
                        rgba: [0, 0, 0, 255],
                    }
                } // BLACK_BRUSH
                5 => {
                    self.brush = GdiBrush {
                        null: true,
                        rgba: [0, 0, 0, 0],
                    }
                } // NULL_BRUSH / HOLLOW_BRUSH
                6 => {
                    self.pen = GdiPen {
                        null: false,
                        rgba: [255, 255, 255, 255],
                    }
                } // WHITE_PEN
                7 => {
                    self.pen = GdiPen {
                        null: false,
                        rgba: [0, 0, 0, 255],
                    }
                } // BLACK_PEN
                8 => {
                    self.pen = GdiPen {
                        null: true,
                        rgba: [0, 0, 0, 0],
                    }
                } // NULL_PEN
                10..=17 => {
                    self.font = GdiFont::default();
                }
                _ => {}
            }
            return;
        }
        if let Some(obj) = objects.get(&handle) {
            match obj {
                GdiObject::Pen(p) => self.pen = p.clone(),
                GdiObject::Brush(b) => self.brush = b.clone(),
                GdiObject::Font(f) => self.font = f.clone(),
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct MetaStroke {
    pub points: Vec<[f64; 2]>,
    pub rgba: [u8; 4],
    pub closed: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct MetaPolygon {
    pub points: Vec<[f64; 2]>,
    pub rgba: [u8; 4],
}

#[derive(Clone, Debug)]
pub(crate) struct MetaText {
    pub anchor_dev: [f64; 2],
    pub font_height_dev: f64,
    pub dx_width_dev: Option<f64>,
    pub escapement_tenths_deg: i32,
    pub text_align: u32,
    pub text: String,
    pub font_family: String,
    pub bold: bool,
    pub italic: bool,
    pub rgba: [u8; 4],
}

#[derive(Clone, Debug)]
pub(crate) struct MetaRaster {
    pub dev_rect: [f64; 4],
    pub raster: dib::ExtractedRaster,
}

#[derive(Clone, Debug, Default)]
pub struct MetaDrawOutput {
    pub header_bounds: Option<[f64; 4]>,
    pub(crate) strokes: Vec<MetaStroke>,
    pub(crate) polygons: Vec<MetaPolygon>,
    pub(crate) texts: Vec<MetaText>,
    pub(crate) rasters: Vec<MetaRaster>,
}

impl MetaDrawOutput {
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty()
            && self.polygons.is_empty()
            && self.texts.is_empty()
            && self.rasters.is_empty()
    }

    pub(crate) fn push_stroke(&mut self, s: MetaStroke) {
        if self.strokes.len() + self.polygons.len() < MAX_OLE_VECTOR_PRIMS {
            self.strokes.push(s);
        }
    }

    pub(crate) fn push_polygon(&mut self, p: MetaPolygon) {
        if self.strokes.len() + self.polygons.len() < MAX_OLE_VECTOR_PRIMS {
            self.polygons.push(p);
        }
    }

    pub(crate) fn push_text(&mut self, t: MetaText) {
        if self.texts.len() < MAX_OLE_VECTOR_PRIMS {
            self.texts.push(t);
        }
    }

    pub(crate) fn push_raster(&mut self, r: MetaRaster) {
        if self.rasters.len() < MAX_OLE_RASTERS_PER_FRAME {
            self.rasters.push(r);
        }
    }

    fn resolved_bounds(&self) -> Option<[f64; 4]> {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut grow = |p: [f64; 2]| {
            if p[0].is_finite() && p[1].is_finite() {
                min_x = min_x.min(p[0]);
                min_y = min_y.min(p[1]);
                max_x = max_x.max(p[0]);
                max_y = max_y.max(p[1]);
            }
        };
        for s in &self.strokes {
            for &p in &s.points {
                grow(p);
            }
        }
        for poly in &self.polygons {
            for &p in &poly.points {
                grow(p);
            }
        }
        for r in &self.rasters {
            grow([r.dev_rect[0], r.dev_rect[1]]);
            grow([r.dev_rect[2], r.dev_rect[3]]);
        }
        for t in &self.texts {
            grow(t.anchor_dev);
            grow([
                t.anchor_dev[0] + t.dx_width_dev.unwrap_or(t.font_height_dev),
                t.anchor_dev[1] + t.font_height_dev,
            ]);
        }

        if let Some(hb) = self.header_bounds {
            let hw = (hb[2] - hb[0]).abs();
            let hh = (hb[3] - hb[1]).abs();
            if hw > 1.0e-6 && hh > 1.0e-6 {
                if !min_x.is_finite() {
                    return Some(hb);
                }
                let drawn_w = max_x - min_x;
                let drawn_h = max_y - min_y;
                if drawn_w > 1.0e-6 && drawn_h > 1.0e-6 {
                    let tol_x = drawn_w * 0.05 + 2.0;
                    let tol_y = drawn_h * 0.05 + 2.0;
                    let encloses = hb[0] <= min_x + tol_x
                        && hb[2] >= max_x - tol_x
                        && hb[1] <= min_y + tol_y
                        && hb[3] >= max_y - tol_y;
                    let tight_fit = hw <= 1.18 * drawn_w && hh <= 1.18 * drawn_h;
                    if encloses && tight_fit {
                        return Some(hb);
                    }
                }
            }
        }

        if min_x.is_finite() && max_x > min_x && max_y > min_y {
            Some([min_x, min_y, max_x, max_y])
        } else {
            None
        }
    }
}

/// Converts a Windows `COLORREF` (`0x00BBGGRR`) to opaque sRGB `[R, G, B, 255]`.
#[inline]
#[must_use]
pub(crate) const fn colorref_to_rgba(colorref: u32) -> [u8; 4] {
    let r = (colorref & 0xFF) as u8;
    let g = ((colorref >> 8) & 0xFF) as u8;
    let b = ((colorref >> 16) & 0xFF) as u8;
    [r, g, b, 255]
}

pub(crate) fn decode_utf16le_trimmed(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let cu = u16::from_le_bytes(*pair);
        if cu == 0 {
            break;
        }
        units.push(cu);
    }
    String::from_utf16_lossy(&units)
}

pub(crate) fn decode_gdi_ansi_text(bytes: &[u8], charset: u8) -> String {
    let nul = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let slice = &bytes[..nul];
    if slice.is_empty() {
        return String::new();
    }
    let enc = match charset {
        134 => encoding_rs::GBK,
        136 => encoding_rs::BIG5,
        128 => encoding_rs::SHIFT_JIS,
        129 => encoding_rs::EUC_KR,
        _ => {
            // If bytes are valid UTF-8 with multibyte sequences, prefer UTF-8;
            // if non-ASCII high bytes look like GBK/CP936 and invalid UTF-8, fall back to GBK/Windows-1252.
            if let Ok(s) = std::str::from_utf8(slice) {
                return s.to_string();
            }
            encoding_rs::WINDOWS_1252
        }
    };
    enc.decode(slice).0.into_owned()
}

pub(crate) fn tessellate_ellipse_points(
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    segments: usize,
) -> Vec<[f64; 2]> {
    let cx = (left + right) * 0.5;
    let cy = (top + bottom) * 0.5;
    let rx = (right - left).abs() * 0.5;
    let ry = (bottom - top).abs() * 0.5;
    if rx <= 1.0e-6 || ry <= 1.0e-6 {
        return Vec::new();
    }
    let n = segments.clamp(8, 128);
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let a = TAU * (i as f64) / (n as f64);
        pts.push([cx + rx * a.cos(), cy + ry * a.sin()]);
    }
    pts
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn tessellate_arc_points(
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    start_x: f64,
    start_y: f64,
    end_x: f64,
    end_y: f64,
    segments: usize,
) -> Vec<[f64; 2]> {
    let cx = (left + right) * 0.5;
    let cy = (top + bottom) * 0.5;
    let rx = (right - left).abs() * 0.5;
    let ry = (bottom - top).abs() * 0.5;
    if rx <= 1.0e-6 || ry <= 1.0e-6 {
        return Vec::new();
    }
    let a0 = ((start_y - cy) / ry).atan2((start_x - cx) / rx);
    let a1 = ((end_y - cy) / ry).atan2((end_x - cx) / rx);
    let mut sweep = a1 - a0;
    if sweep <= 0.0 {
        sweep += TAU;
    }
    let n = segments.clamp(4, 128);
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let a = a0 + sweep * (i as f64) / (n as f64);
        pts.push([cx + rx * a.cos(), cy + ry * a.sin()]);
    }
    pts
}

#[inline]
fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let s = buf.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

#[inline]
fn read_f64_le(buf: &[u8], off: usize) -> Option<f64> {
    let s = buf.get(off..off + 8)?;
    Some(f64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn read_corner_quad_at(data: &[u8], start: usize) -> Option<[[f64; 3]; 4]> {
    if data.len() < start.checked_add(96)? {
        return None;
    }
    let mut corners = [[0.0f64; 3]; 4];
    for (ci, slot) in corners.iter_mut().enumerate() {
        let base = start + ci * 24;
        for (axis, coord) in slot.iter_mut().enumerate() {
            let v = read_f64_le(data, base + axis * 8)?;
            if !v.is_finite() || v.abs() > 1.0e9 || (v != 0.0 && v.abs() < 1.0e-30) {
                return None;
            }
            *coord = v;
        }
    }
    if is_valid_parallelogram(&corners) {
        Some(corners)
    } else {
        None
    }
}

/// Validates that 4 WCS corners `[UL, UR, LR, LL]` form a non-degenerate finite parallelogram.
#[must_use]
pub fn is_valid_parallelogram(corners: &[[f64; 3]; 4]) -> bool {
    for pt in corners {
        if !pt.iter().all(|v| v.is_finite() && v.abs() < 1.0e9) {
            return false;
        }
    }
    let [ul, ur, lr, ll] = *corners;
    let ux = ur[0] - ul[0];
    let uy = ur[1] - ul[1];
    let vx = ll[0] - ul[0];
    let vy = ll[1] - ul[1];
    let w = ux.hypot(uy);
    let h = vx.hypot(vy);
    if w <= 1.0e-6 || h <= 1.0e-6 {
        return false;
    }
    let area = (ux * vy - uy * vx).abs();
    if area <= 1.0e-9 {
        return false;
    }
    let diag = w.hypot(h);
    let mid_err_x = (ul[0] + lr[0]) - (ur[0] + ll[0]);
    let mid_err_y = (ul[1] + lr[1]) - (ur[1] + ll[1]);
    mid_err_x.hypot(mid_err_y) <= (diag * 1.0e-2).max(1.0e-4)
}

/// Parses the outer `128 B` `0x5580`/`0x5581` `OLE2FRAME` binary header to extract the 4 WCS
/// frame corners `[UL, UR, LR, LL]`, falling back to DXF `10/11` diagonal bounds when absent
/// or degenerate.
#[must_use]
pub fn parse_ole2_outer_corners(
    raw_data: &[u8],
    fallback_ul_lr: Option<([f64; 3], [f64; 3])>,
) -> Option<[[f64; 3]; 4]> {
    if raw_data.len() >= 98 {
        if let Some(magic) = read_u16_le(raw_data, 0) {
            if (magic & 0xFFFE) == 0x5580 {
                // Probe canonical Autodesk offset 0x02 first, then 8-byte aligned 0x10 / 0x20 / 0x04.
                for &off in &[0x02usize, 0x10, 0x20, 0x04, 0x18] {
                    if let Some(quad) = read_corner_quad_at(raw_data, off) {
                        return Some(quad);
                    }
                }
            }
        }
    }
    if let Some((ul, lr)) = fallback_ul_lr {
        let quad = [
            ul,
            [lr[0], ul[1], ul[2]],
            [lr[0], lr[1], ul[2]],
            [ul[0], lr[1], ul[2]],
        ];
        if is_valid_parallelogram(&quad) {
            return Some(quad);
        }
    }
    None
}

/// Evaluates the 4-corner affine mapping `P(s, t) = UL + s*(UR - UL) + t*(LL - UL)` in WCS.
#[inline]
#[must_use]
pub fn map_unit_to_wcs(corners: &[[f64; 3]; 4], s: f64, t: f64) -> [f64; 3] {
    let [ul, ur, _, ll] = *corners;
    [
        ul[0] + s * (ur[0] - ul[0]) + t * (ll[0] - ul[0]),
        ul[1] + s * (ur[1] - ul[1]) + t * (ll[1] - ul[1]),
        ul[2] + s * (ur[2] - ul[2]) + t * (ll[2] - ul[2]),
    ]
}

fn make_ole_common(base: &CadEntityCommon, rgba: [u8; 4]) -> CadEntityCommon {
    CadEntityCommon {
        handle: base.handle,
        layer: base.layer.clone(),
        linetype: "CONTINUOUS".to_string(),
        color: CadColor::TrueColor([rgba[0], rgba[1], rgba[2]]),
        alpha: rgba[3],
        alpha_by_block: false,
        lineweight: CadLineweight::Mm100(0),
        ltscale: 1.0,
        invisible: base.invisible,
        extrusion: [0.0, 0.0, 1.0],
        in_paper_space: base.in_paper_space,
        owner_block: base.owner_block.clone(),
        owner_handle: base.owner_handle,
        layout_name: base.layout_name.clone(),
        hatch_pattern_transform: None,
        literal_color: true,
    }
}

fn register_embedded_raster(
    _entity_handle: u64,
    _raster_idx: usize,
    raster: dib::ExtractedRaster,
    quad_corners: [[f64; 3]; 4],
    doc_embedded_rasters: &mut Vec<CadEmbeddedRaster>,
    doc_image_defs: &mut BTreeMap<u64, String>,
) -> CadRasterImage {
    // Allocate a strictly collision-free monotonic synthetic IMAGEDEF handle (never truncating
    // 64-bit synthetic DXF entity handles like `0xF000_0000_0000_0001` into low 48 bits).
    let mut synthetic_handle =
        SYNTHETIC_OLE_IMAGEDEF_BIT | ((doc_embedded_rasters.len() as u64).saturating_add(1));
    while doc_image_defs.contains_key(&synthetic_handle) {
        synthetic_handle = SYNTHETIC_OLE_IMAGEDEF_BIT
            | ((synthetic_handle & !SYNTHETIC_OLE_IMAGEDEF_BIT).wrapping_add(1));
    }
    let virtual_name = format!("ole_embed_{synthetic_handle:016x}.{}", raster.ext);
    doc_image_defs.insert(synthetic_handle, virtual_name.clone());
    doc_embedded_rasters.push(CadEmbeddedRaster {
        synthetic_imagedef_handle: synthetic_handle,
        virtual_name,
        raw_bytes: raster.raw_bytes,
    });

    // CAD RasterImage places `ins_pt` at lower-left (`LL`), `u_vec * w` toward `LR`, `v_vec * h` toward `UL`.
    let [ul, _ur, lr, ll] = quad_corners;
    let w_px = f64::from(raster.width.max(1));
    let h_px = f64::from(raster.height.max(1));
    CadRasterImage {
        ins_pt: ll,
        u_vec: [
            (lr[0] - ll[0]) / w_px,
            (lr[1] - ll[1]) / w_px,
            (lr[2] - ll[2]) / w_px,
        ],
        v_vec: [
            (ul[0] - ll[0]) / h_px,
            (ul[1] - ll[1]) / h_px,
            (ul[2] - ll[2]) / h_px,
        ],
        image_size: [w_px, h_px],
        imagedef_handle: synthetic_handle,
        display_flags: 0x03, // show image + aligned
        clipping_enabled: false,
        clip_boundary_type: 1,
        clip_inverted: false,
        fade: 0,
        clip_verts: Vec::new(),
    }
}

/// Decodes an `OLE2FRAME` raw binary payload into a `CadOle2Frame` (vector + text + embedded
/// rasters) and appends any extracted embedded rasters to `doc_embedded_rasters` / `doc_image_defs`.
#[must_use]
pub fn decode_ole2frame_payload(
    entity_handle: u64,
    base_common: &CadEntityCommon,
    raw_data: &[u8],
    fallback_ul_lr: Option<([f64; 3], [f64; 3])>,
    doc_embedded_rasters: &mut Vec<CadEmbeddedRaster>,
    doc_image_defs: &mut BTreeMap<u64, String>,
) -> Option<CadOle2Frame> {
    if raw_data.is_empty() || raw_data.len() > MAX_OLE2_ENTITY_BYTES {
        return None;
    }
    let corners = parse_ole2_outer_corners(raw_data, fallback_ul_lr)?;

    // Locate [MS-CFB] container starting at byte 0x80 first, falling back to full scan.
    let cfb_slice = cfb::find_cfb_magic(raw_data, 128)
        .or_else(|| cfb::find_cfb_magic(raw_data, 0))
        .map(|off| &raw_data[off..]);

    let mut meta_out: Option<MetaDrawOutput> = None;
    let mut direct_raster: Option<dib::ExtractedRaster> = None;

    if let Some(cfb_bytes) = cfb_slice {
        if let Some(archive) = cfb::CfbArchive::parse(cfb_bytes) {
            let candidates = archive.extract_renderable_streams();
            for cand in candidates {
                match cand.kind {
                    cfb::OleStreamKind::Emf => {
                        if let Some(out) = emf::decode_emf(&cand.bytes) {
                            meta_out = Some(out);
                            break;
                        }
                    }
                    cfb::OleStreamKind::Wmf => {
                        if let Some(out) = wmf::decode_wmf(&cand.bytes) {
                            meta_out = Some(out);
                            break;
                        }
                    }
                    cfb::OleStreamKind::Raster => {
                        if direct_raster.is_none() {
                            direct_raster = dib::extract_raster_from_bytes(&cand.bytes);
                        }
                    }
                    cfb::OleStreamKind::Unknown => {}
                }
            }
        }
    } else {
        // Non-CFB fallback: direct EMF, WMF, or raster after the 128B header (or at offset 0).
        let payload =
            if raw_data.len() > 128 && (read_u16_le(raw_data, 0).unwrap_or(0) & 0xFFFE) == 0x5580 {
                &raw_data[128..]
            } else {
                raw_data
            };
        match cfb::classify_payload(payload) {
            cfb::OleStreamKind::Emf => meta_out = emf::decode_emf(payload),
            cfb::OleStreamKind::Wmf => meta_out = wmf::decode_wmf(payload),
            cfb::OleStreamKind::Raster => direct_raster = dib::extract_raster_from_bytes(payload),
            cfb::OleStreamKind::Unknown => {}
        }
    }

    let mut vector_entities: Vec<CadEntity> = Vec::new();
    let mut ole_texts: Vec<CadOleText> = Vec::new();
    let mut raster_images: Vec<CadRasterImage> = Vec::new();

    if let Some(meta) = meta_out {
        if let Some(bounds) = meta.resolved_bounds() {
            let [bx0, by0, bx1, by1] = bounds;
            let bw = (bx1 - bx0).max(1.0e-6);
            let bh = (by1 - by0).max(1.0e-6);
            let map_dev = |p: [f64; 2]| -> [f64; 3] {
                let s = (p[0] - bx0) / bw;
                let t = (p[1] - by0) / bh;
                map_unit_to_wcs(&corners, s, t)
            };

            let u_edge = [corners[1][0] - corners[0][0], corners[1][1] - corners[0][1]];
            let v_edge = [corners[3][0] - corners[0][0], corners[3][1] - corners[0][1]];
            let frame_w = u_edge[0].hypot(u_edge[1]).max(1.0e-6);
            let frame_h = v_edge[0].hypot(v_edge[1]).max(1.0e-6);
            let base_rot = u_edge[1].atan2(u_edge[0]);

            // 1. Filled polygons (`PATCOPY` shading, filled rectangles/polygons/ellipses)
            for poly in meta.polygons {
                if poly.points.len() < 3 {
                    continue;
                }
                let verts: Vec<CadPolylineVertex> = poly
                    .points
                    .iter()
                    .map(|&p| {
                        let w = map_dev(p);
                        CadPolylineVertex {
                            x: w[0],
                            y: w[1],
                            bulge: 0.0,
                        }
                    })
                    .collect();
                vector_entities.push(CadEntity {
                    common: make_ole_common(base_common, poly.rgba),
                    kind: CadEntityKind::Hatch {
                        is_solid: true,
                        hatch_style: 0,
                        elevation: corners[0][2],
                        pattern_name: "SOLID".to_string(),
                        loops: vec![CadHatchLoop {
                            closed: true,
                            vertices: verts,
                        }],
                        def_lines: Vec::new(),
                    },
                });
            }

            // 2. Embedded raster records inside metafile (`DIBSTRETCHBLT` / `EMR_STRETCHDIBITS`)
            for r in meta.rasters {
                let s0 = (r.dev_rect[0] - bx0) / bw;
                let t0 = (r.dev_rect[1] - by0) / bh;
                let s1 = (r.dev_rect[2] - bx0) / bw;
                let t1 = (r.dev_rect[3] - by0) / bh;
                let sub_quad = [
                    map_unit_to_wcs(&corners, s0, t0),
                    map_unit_to_wcs(&corners, s1, t0),
                    map_unit_to_wcs(&corners, s1, t1),
                    map_unit_to_wcs(&corners, s0, t1),
                ];
                if is_valid_parallelogram(&sub_quad) {
                    let img = register_embedded_raster(
                        entity_handle,
                        raster_images.len(),
                        r.raster,
                        sub_quad,
                        doc_embedded_rasters,
                        doc_image_defs,
                    );
                    raster_images.push(img);
                }
            }

            // 3. Vector strokes (lines, polylines, table gridlines)
            for stroke in meta.strokes {
                if stroke.points.len() < 2 {
                    continue;
                }
                if stroke.points.len() == 2 && !stroke.closed {
                    vector_entities.push(CadEntity {
                        common: make_ole_common(base_common, stroke.rgba),
                        kind: CadEntityKind::Line {
                            start: map_dev(stroke.points[0]),
                            end: map_dev(stroke.points[1]),
                        },
                    });
                } else {
                    let verts: Vec<CadPolylineVertex> = stroke
                        .points
                        .iter()
                        .map(|&p| {
                            let w = map_dev(p);
                            CadPolylineVertex {
                                x: w[0],
                                y: w[1],
                                bulge: 0.0,
                            }
                        })
                        .collect();
                    vector_entities.push(CadEntity {
                        common: make_ole_common(base_common, stroke.rgba),
                        kind: CadEntityKind::LwPolyline {
                            closed: stroke.closed,
                            plinegen: false,
                            elevation: corners[0][2],
                            const_width: 0.0,
                            vertices: verts,
                        },
                    });
                }
            }

            // 4. Text runs (`EXTTEXTOUTW` / `EXTTEXTOUTA` / `META_TEXTOUT`)
            for t in meta.texts {
                let ins_pt = map_dev(t.anchor_dev);
                let height_wcs =
                    ((t.font_height_dev / bh) * frame_h).clamp(frame_h * 0.005, frame_h * 0.85);
                let rot = base_rot + (f64::from(t.escapement_tenths_deg) * 0.1).to_radians();
                let horiz_align = match t.text_align & 0x06 {
                    6 => 1, // TA_CENTER -> Center
                    2 => 2, // TA_RIGHT -> Right
                    _ => 0, // TA_LEFT -> Left
                };
                let vert_align = match t.text_align & 0x18 {
                    24 => 0, // TA_BASELINE -> Baseline
                    8 => 1,  // TA_BOTTOM -> Bottom
                    _ => 3,  // TA_TOP -> Top
                };
                let width_factor = if let Some(dx_w) = t.dx_width_dev {
                    let target_wcs = (dx_w / bw) * frame_w;
                    let est_chars = t
                        .text
                        .chars()
                        .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                        .sum::<f64>()
                        .max(0.5);
                    let nominal_w = est_chars * height_wcs;
                    if nominal_w > 1.0e-6 && target_wcs > 1.0e-6 {
                        (target_wcs / nominal_w).clamp(0.4, 2.0)
                    } else {
                        1.0
                    }
                } else {
                    1.0
                };
                ole_texts.push(CadOleText {
                    ins_pt,
                    height: height_wcs,
                    rotation_rad: rot,
                    width_factor,
                    horiz_align,
                    vert_align,
                    text: t.text,
                    font_family: t.font_family,
                    bold: t.bold,
                    italic: t.italic,
                    rgba: t.rgba,
                });
            }
        }
    }

    // Standalone embedded raster (e.g., CFB stream with direct 24-bit DIB/BMP/PNG/JPEG)
    if vector_entities.is_empty() && ole_texts.is_empty() && raster_images.is_empty() {
        if let Some(r) = direct_raster {
            let img = register_embedded_raster(
                entity_handle,
                0,
                r,
                corners,
                doc_embedded_rasters,
                doc_image_defs,
            );
            raster_images.push(img);
        }
    }

    let has_vector_content = !vector_entities.is_empty() || !ole_texts.is_empty();
    let decoded_ok = has_vector_content || !raster_images.is_empty();

    Some(CadOle2Frame {
        corners,
        has_vector_content,
        vector_entities,
        texts: ole_texts,
        raster_images,
        decoded_ok,
    })
}

#[cfg(test)]
pub(crate) fn build_test_ole2_blob(
    corners: [[f64; 3]; 4],
    corner_offset: usize,
    cfb_bytes: &[u8],
) -> Vec<u8> {
    let mut hdr = vec![0u8; 128];
    hdr[0..2].copy_from_slice(&0x5580u16.to_le_bytes());
    for (ci, pt) in corners.iter().enumerate() {
        let base = corner_offset + ci * 24;
        for (axis, &v) in pt.iter().enumerate() {
            hdr[base + axis * 8..base + (axis + 1) * 8].copy_from_slice(&v.to_le_bytes());
        }
    }
    hdr.extend_from_slice(cfb_bytes);
    hdr
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ole::cfb::build_test_cfb_v3;
    use crate::ole::dib::build_test_dib_24bpp;
    use crate::ole::emf::build_test_emf_table;
    use crate::ole::wmf::{build_test_aldus_wmf_table, build_test_wmfc_wrapped_emf};

    #[test]
    fn outer_128b_header_parses_canonical_0x02_and_aligned_0x10_and_fallback() {
        let corners = [
            [10.0, 60.0, 0.0],
            [110.0, 60.0, 0.0],
            [110.0, 10.0, 0.0],
            [10.0, 10.0, 0.0],
        ];
        let blob_02 = build_test_ole2_blob(corners, 0x02, &[]);
        assert_eq!(parse_ole2_outer_corners(&blob_02, None), Some(corners));

        let blob_10 = build_test_ole2_blob(corners, 0x10, &[]);
        assert_eq!(parse_ole2_outer_corners(&blob_10, None), Some(corners));

        // Missing 0x5580 magic falls back cleanly to DXF 10/11 diagonal corners.
        let got_fb =
            parse_ole2_outer_corners(&[0u8; 32], Some(([10.0, 60.0, 0.0], [110.0, 10.0, 0.0])));
        assert_eq!(got_fb, Some(corners));
    }

    #[test]
    fn ole2_end_to_end_decodes_wmfc_emf_aldus_wmf_and_24bit_dib() {
        let corners = [
            [0.0, 100.0, 0.0],
            [200.0, 100.0, 0.0],
            [200.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        ];
        let base = CadEntityCommon::default();
        let mut rasters = Vec::new();
        let mut defs = BTreeMap::new();

        // 1. WMFC-wrapped EMF inside CFB v3
        let wmfc = build_test_wmfc_wrapped_emf(&build_test_emf_table());
        let cfb_emf = build_test_cfb_v3(&[("CONTENTS", &wmfc)]);
        let blob_emf = build_test_ole2_blob(corners, 0x02, &cfb_emf);
        let frame_emf =
            decode_ole2frame_payload(0xA01, &base, &blob_emf, None, &mut rasters, &mut defs)
                .expect("WMFC EMF OLE2FRAME must decode");
        assert!(frame_emf.decoded_ok);
        assert!(frame_emf.has_vector_content);
        assert!(frame_emf
            .vector_entities
            .iter()
            .all(|e| e.common.literal_color));
        assert!(frame_emf.texts.iter().any(|t| t.text == "设备清单"));
        assert!(frame_emf.texts.iter().any(|t| t.text == "R27_EMF_OK"));

        // 2. Aldus WMF inside CFB v3
        let wmf = build_test_aldus_wmf_table();
        let cfb_wmf = build_test_cfb_v3(&[("CONTENTS", &wmf)]);
        let blob_wmf = build_test_ole2_blob(corners, 0x10, &cfb_wmf);
        let frame_wmf =
            decode_ole2frame_payload(0xA02, &base, &blob_wmf, None, &mut rasters, &mut defs)
                .expect("Aldus WMF OLE2FRAME must decode");
        assert!(frame_wmf.decoded_ok);
        assert!(frame_wmf.texts.iter().any(|t| t.text == "门窗表"));

        // 3. Headerless 24-bit DIB inside CFB v3
        let dib = build_test_dib_24bpp(32, 24, [240, 120, 20]);
        let cfb_dib = build_test_cfb_v3(&[("CONTENTS", &dib)]);
        let blob_dib = build_test_ole2_blob(corners, 0x10, &cfb_dib);
        let frame_dib =
            decode_ole2frame_payload(0xA03, &base, &blob_dib, None, &mut rasters, &mut defs)
                .expect("24-bit DIB OLE2FRAME must decode");
        assert!(frame_dib.decoded_ok);
        assert!(!frame_dib.has_vector_content);
        assert_eq!(frame_dib.raster_images.len(), 1);
        assert_eq!(rasters.len(), 1);
        assert!(rasters[0].raw_bytes.starts_with(b"BM"));
        assert_eq!(
            defs.get(&frame_dib.raster_images[0].imagedef_handle),
            Some(&rasters[0].virtual_name)
        );
    }

    #[test]
    fn ole2_synthetic_imagedef_handles_never_collide_between_handle_1_and_synthetic_handle() {
        let corners = [
            [0.0, 100.0, 0.0],
            [100.0, 100.0, 0.0],
            [100.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        ];
        let base = CadEntityCommon::default();
        let dib = build_test_dib_24bpp(16, 16, [200, 100, 50]);
        let cfb = build_test_cfb_v3(&[("CONTENTS", &dib)]);
        let blob = build_test_ole2_blob(corners, 0x10, &cfb);
        let mut rasters = Vec::new();
        let mut defs = BTreeMap::new();

        let f1 = decode_ole2frame_payload(0x1, &base, &blob, None, &mut rasters, &mut defs)
            .expect("explicit handle 0x1");
        let f2 = decode_ole2frame_payload(
            0xF000_0000_0000_0001,
            &base,
            &blob,
            None,
            &mut rasters,
            &mut defs,
        )
        .expect("synthetic DXF handle 0xF000_0000_0000_0001");
        assert_ne!(
            f1.raster_images[0].imagedef_handle,
            f2.raster_images[0].imagedef_handle,
            "synthetic IMAGEDEF handles must never collide across explicit and synthetic entity handles"
        );
        assert_eq!(defs.len(), 2);
        assert_eq!(rasters.len(), 2);
    }

    #[test]
    fn ole2_oversized_blank_page_header_bounds_tight_fits_drawn_table_to_full_frame() {
        let mut out = MetaDrawOutput {
            header_bounds: Some([0.0, 0.0, 2000.0, 1000.0]),
            ..MetaDrawOutput::default()
        };
        out.push_stroke(MetaStroke {
            points: vec![[0.0, 0.0], [400.0, 0.0], [400.0, 250.0], [0.0, 250.0]],
            rgba: [0, 0, 0, 255],
            closed: true,
        });
        assert_eq!(
            out.resolved_bounds(),
            Some([0.0, 0.0, 400.0, 250.0]),
            "huge blank page header_bounds must not shrink a 400x250 table into 20%x25% corner"
        );
    }

    #[test]
    fn ole2_rejects_oversized_and_corrupt_payloads_without_panicking() {
        let base = CadEntityCommon::default();
        let mut rasters = Vec::new();
        let mut defs = BTreeMap::new();
        assert!(decode_ole2frame_payload(1, &base, &[], None, &mut rasters, &mut defs).is_none());
        let garbage = vec![0xDEu8; 512];
        assert!(
            decode_ole2frame_payload(2, &base, &garbage, None, &mut rasters, &mut defs).is_none()
        );
    }
}
