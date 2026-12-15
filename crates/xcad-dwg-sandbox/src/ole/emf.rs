//! Pure-Rust `#![forbid(unsafe_code)]` bounded Microsoft `[MS-EMF]` (Enhanced Metafile)
//! GDI state machine (`<= 100,000` records, `<= 4,096` GDI object slots).

use super::dib;
use super::{
    colorref_to_rgba, decode_gdi_ansi_text, decode_utf16le_trimmed, tessellate_arc_points,
    tessellate_ellipse_points, GdiBrush, GdiDcState, GdiFont, GdiObject, GdiPen, GdiWorldXform,
    MetaDrawOutput, MetaPolygon, MetaRaster, MetaStroke, MetaText, MAX_GDI_OBJECTS,
    MAX_METAFILE_RECORDS,
};
use std::collections::HashMap;

// EMF record type constants ([MS-EMF] Section 2.1.1)
const EMR_HEADER: u32 = 1;
const EMR_POLYBEZIER: u32 = 2;
const EMR_POLYGON: u32 = 3;
const EMR_POLYLINE: u32 = 4;
const EMR_POLYBEZIERTO: u32 = 5;
const EMR_POLYLINETO: u32 = 6;
const EMR_POLYPOLYLINE: u32 = 7;
const EMR_POLYPOLYGON: u32 = 8;
const EMR_SETWINDOWEXTEX: u32 = 9;
const EMR_SETWINDOWORGEX: u32 = 10;
const EMR_SETVIEWPORTEXTEX: u32 = 11;
const EMR_SETVIEWPORTORGEX: u32 = 12;
const EMR_EOF: u32 = 14;
const EMR_SETMAPMODE: u32 = 17;
const EMR_SETBKMODE: u32 = 18;
const EMR_SETPOLYFILLMODE: u32 = 19;
const EMR_SETTEXTALIGN: u32 = 22;
const EMR_SETTEXTCOLOR: u32 = 24;
const EMR_SETBKCOLOR: u32 = 25;
const EMR_MOVETOEX: u32 = 27;
const EMR_EXCLUDECLIPRECT: u32 = 29;
const EMR_INTERSECTCLIPRECT: u32 = 30;
const EMR_SCALEVIEWPORTEXTEX: u32 = 31;
const EMR_SCALEWINDOWEXTEX: u32 = 32;
const EMR_SAVEDC: u32 = 33;
const EMR_RESTOREDC: u32 = 34;
const EMR_SETWORLDTRANSFORM: u32 = 35;
const EMR_MODIFYWORLDTRANSFORM: u32 = 36;
const EMR_SELECTOBJECT: u32 = 37;
const EMR_CREATEPEN: u32 = 38;
const EMR_CREATEBRUSHINDIRECT: u32 = 39;
const EMR_DELETEOBJECT: u32 = 40;
const EMR_ELLIPSE: u32 = 42;
const EMR_RECTANGLE: u32 = 43;
const EMR_ROUNDRECT: u32 = 44;
const EMR_ARC: u32 = 45;
const EMR_CHORD: u32 = 46;
const EMR_PIE: u32 = 47;
const EMR_LINETO: u32 = 54;
const EMR_BEGINPATH: u32 = 59;
const EMR_ENDPATH: u32 = 60;
const EMR_CLOSEFIGURE: u32 = 61;
const EMR_FILLPATH: u32 = 62;
const EMR_STROKEANDFILLPATH: u32 = 63;
const EMR_STROKEPATH: u32 = 64;
const EMR_EXTSELECTCLIPRGN: u32 = 75;
const EMR_BITBLT: u32 = 76;
const EMR_STRETCHBLT: u32 = 77;
const EMR_STRETCHDIBITS: u32 = 81;
const EMR_EXTCREATEFONTINDIRECTW: u32 = 82;
const EMR_EXTTEXTOUTA: u32 = 83;
const EMR_EXTTEXTOUTW: u32 = 84;
const EMR_POLYBEZIER16: u32 = 85;
const EMR_POLYGON16: u32 = 86;
const EMR_POLYLINE16: u32 = 87;
const EMR_POLYBEZIERTO16: u32 = 88;
const EMR_POLYLINETO16: u32 = 89;
const EMR_POLYPOLYLINE16: u32 = 90;
const EMR_POLYPOLYGON16: u32 = 91;
const EMR_EXTCREATEPEN: u32 = 95;

const ROP_PATCOPY: u32 = 0x00F0_0021;
const ROP_WHITENESS: u32 = 0x00FF_0062;
const ROP_BLACKNESS: u32 = 0x0000_0042;
const ETO_OPAQUE: u32 = 0x0002;
const ETO_PDY: u32 = 0x2000;
const TA_UPDATECP: u32 = 0x0001;
const PS_NULL: u32 = 5;
const BS_NULL: u32 = 1;

#[inline]
fn r_i16(buf: &[u8], off: usize) -> Option<i16> {
    let s = buf.get(off..off + 2)?;
    Some(i16::from_le_bytes([s[0], s[1]]))
}

#[inline]
fn r_u32(buf: &[u8], off: usize) -> Option<u32> {
    let s = buf.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[inline]
fn r_i32(buf: &[u8], off: usize) -> Option<i32> {
    let s = buf.get(off..off + 4)?;
    Some(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[inline]
fn r_f32(buf: &[u8], off: usize) -> Option<f32> {
    let s = buf.get(off..off + 4)?;
    Some(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_points32(rec: &[u8], start: usize, count: usize) -> Vec<[f64; 2]> {
    let cap = count.min(65_536);
    let mut pts = Vec::with_capacity(cap.min(256));
    for i in 0..cap {
        let off = start + i * 8;
        let (Some(x), Some(y)) = (r_i32(rec, off), r_i32(rec, off + 4)) else {
            break;
        };
        pts.push([f64::from(x), f64::from(y)]);
    }
    pts
}

fn read_points16(rec: &[u8], start: usize, count: usize) -> Vec<[f64; 2]> {
    let cap = count.min(65_536);
    let mut pts = Vec::with_capacity(cap.min(256));
    for i in 0..cap {
        let off = start + i * 4;
        let (Some(x), Some(y)) = (r_i16(rec, off), r_i16(rec, off + 2)) else {
            break;
        };
        pts.push([f64::from(x), f64::from(y)]);
    }
    pts
}

fn tessellate_cubic_bezier(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    out: &mut Vec<[f64; 2]>,
) {
    const STEPS: usize = 8;
    for s in 1..=STEPS {
        let t = s as f64 / STEPS as f64;
        let u = 1.0 - t;
        let x = u * u * u * p0[0]
            + 3.0 * u * u * t * p1[0]
            + 3.0 * u * t * t * p2[0]
            + t * t * t * p3[0];
        let y = u * u * u * p0[1]
            + 3.0 * u * u * t * p1[1]
            + 3.0 * u * t * t * p2[1]
            + t * t * t * p3[1];
        out.push([x, y]);
    }
}

/// Decodes a `[MS-EMF]` binary payload into normalized device-space vector, text, and raster
/// primitives under strict record (`<= 100,000`) and GDI object (`<= 4,096`) budgets.
#[must_use]
pub fn decode_emf(bytes: &[u8]) -> Option<MetaDrawOutput> {
    if !super::cfb::is_emf_bytes(bytes) {
        return None;
    }

    let mut out = MetaDrawOutput::default();
    let mut dc = GdiDcState::default();
    let mut dc_stack: Vec<GdiDcState> = Vec::new();
    let mut objects: HashMap<u32, GdiObject> = HashMap::new();
    let mut in_path = false;
    let mut path_contours: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut cur_contour: Vec<[f64; 2]> = Vec::new();

    let mut pos = 0usize;
    let mut records = 0usize;

    while pos + 8 <= bytes.len() && records < MAX_METAFILE_RECORDS {
        let rec_type = r_u32(bytes, pos)?;
        let rec_size = r_u32(bytes, pos + 4)? as usize;
        if rec_size < 8 || !rec_size.is_multiple_of(4) || pos.checked_add(rec_size)? > bytes.len() {
            break;
        }
        let rec = &bytes[pos..pos + rec_size];
        pos += rec_size;
        records += 1;

        match rec_type {
            EMR_HEADER => {
                if rec.len() >= 88 {
                    let dev_w = r_i32(rec, 72).unwrap_or(0) as f64;
                    let dev_h = r_i32(rec, 76).unwrap_or(0) as f64;
                    let mm_w = r_i32(rec, 80).unwrap_or(0) as f64;
                    let mm_h = r_i32(rec, 84).unwrap_or(0) as f64;
                    if dev_w > 0.0 && dev_h > 0.0 && mm_w > 0.0 && mm_h > 0.0 {
                        dc.dev_px_per_mm = [dev_w / mm_w, dev_h / mm_h];
                    }
                    let b_l = r_i32(rec, 8).unwrap_or(0) as f64;
                    let b_t = r_i32(rec, 12).unwrap_or(0) as f64;
                    let b_r = r_i32(rec, 16).unwrap_or(0) as f64;
                    let b_b = r_i32(rec, 20).unwrap_or(0) as f64;
                    if b_r > b_l && b_b > b_t {
                        out.header_bounds = Some([b_l, b_t, b_r, b_b]);
                    } else {
                        // Convert rclFrame (0.01 mm HIMETRIC) to device pixels via szlDevice / szlMillimeters
                        // rather than mixing raw 0.01 mm units into device-pixel space.
                        let f_l = r_i32(rec, 24).unwrap_or(0) as f64;
                        let f_t = r_i32(rec, 28).unwrap_or(0) as f64;
                        let f_r = r_i32(rec, 32).unwrap_or(0) as f64;
                        let f_b = r_i32(rec, 36).unwrap_or(0) as f64;
                        if f_r > f_l
                            && f_b > f_t
                            && dev_w > 0.0
                            && dev_h > 0.0
                            && mm_w > 0.0
                            && mm_h > 0.0
                        {
                            let sx = dev_w / (mm_w * 100.0);
                            let sy = dev_h / (mm_h * 100.0);
                            out.header_bounds = Some([f_l * sx, f_t * sy, f_r * sx, f_b * sy]);
                        }
                    }
                }
            }
            EMR_EOF => break,
            EMR_SAVEDC => {
                if dc_stack.len() < 64 {
                    dc_stack.push(dc.clone());
                }
            }
            EMR_RESTOREDC => {
                let rel = r_i32(rec, 8).unwrap_or(-1);
                if rel < 0 {
                    let pops = rel.unsigned_abs() as usize;
                    for _ in 0..pops {
                        if let Some(prev) = dc_stack.pop() {
                            dc = prev;
                        } else {
                            break;
                        }
                    }
                } else if rel > 0 {
                    let idx = (rel as usize).saturating_sub(1);
                    if idx < dc_stack.len() {
                        dc = dc_stack[idx].clone();
                        dc_stack.truncate(idx);
                    }
                }
            }
            EMR_SETMAPMODE => {
                if let Some(m) = r_u32(rec, 8) {
                    dc.set_map_mode(m);
                }
            }
            EMR_SETWINDOWORGEX => {
                if let (Some(x), Some(y)) = (r_i32(rec, 8), r_i32(rec, 12)) {
                    dc.win_org = [f64::from(x), f64::from(y)];
                }
            }
            EMR_SETWINDOWEXTEX => {
                if dc.allows_ext_mutation() {
                    if let (Some(x), Some(y)) = (r_i32(rec, 8), r_i32(rec, 12)) {
                        if x != 0 && y != 0 {
                            dc.win_ext = [f64::from(x), f64::from(y)];
                            dc.has_win_ext = true;
                        }
                    }
                }
            }
            EMR_SETVIEWPORTORGEX => {
                if let (Some(x), Some(y)) = (r_i32(rec, 8), r_i32(rec, 12)) {
                    dc.vp_org = [f64::from(x), f64::from(y)];
                }
            }
            EMR_SETVIEWPORTEXTEX => {
                if dc.allows_ext_mutation() {
                    if let (Some(x), Some(y)) = (r_i32(rec, 8), r_i32(rec, 12)) {
                        if x != 0 && y != 0 {
                            dc.vp_ext = [f64::from(x), f64::from(y)];
                            dc.has_vp_ext = true;
                        }
                    }
                }
            }
            EMR_SCALEWINDOWEXTEX => {
                if dc.allows_ext_mutation() {
                    if let (Some(xn), Some(xd), Some(yn), Some(yd)) = (
                        r_i32(rec, 8),
                        r_i32(rec, 12),
                        r_i32(rec, 16),
                        r_i32(rec, 20),
                    ) {
                        if xn != 0 && xd != 0 && yn != 0 && yd != 0 {
                            dc.win_ext[0] *= f64::from(xn) / f64::from(xd);
                            dc.win_ext[1] *= f64::from(yn) / f64::from(yd);
                            dc.has_win_ext = true;
                        }
                    }
                }
            }
            EMR_SCALEVIEWPORTEXTEX => {
                if dc.allows_ext_mutation() {
                    if let (Some(xn), Some(xd), Some(yn), Some(yd)) = (
                        r_i32(rec, 8),
                        r_i32(rec, 12),
                        r_i32(rec, 16),
                        r_i32(rec, 20),
                    ) {
                        if xn != 0 && xd != 0 && yn != 0 && yd != 0 {
                            dc.vp_ext[0] *= f64::from(xn) / f64::from(xd);
                            dc.vp_ext[1] *= f64::from(yn) / f64::from(yd);
                            dc.has_vp_ext = true;
                        }
                    }
                }
            }
            EMR_SETWORLDTRANSFORM => {
                if let Some(xf) = read_xform(rec, 8) {
                    dc.world_xform = xf;
                }
            }
            EMR_MODIFYWORLDTRANSFORM => {
                let mode = r_u32(rec, 32).unwrap_or(1);
                match mode {
                    1 => dc.world_xform = GdiWorldXform::identity(), // MWT_IDENTITY
                    2 => {
                        if let Some(xf) = read_xform(rec, 8) {
                            dc.world_xform = xf.compose(&dc.world_xform); // MWT_LEFTMULTIPLY
                        }
                    }
                    3 => {
                        if let Some(xf) = read_xform(rec, 8) {
                            dc.world_xform = dc.world_xform.compose(&xf); // MWT_RIGHTMULTIPLY
                        }
                    }
                    4 => {
                        if let Some(xf) = read_xform(rec, 8) {
                            dc.world_xform = xf; // MWT_SET
                        }
                    }
                    _ => {}
                }
            }
            EMR_CREATEPEN => {
                if objects.len() < MAX_GDI_OBJECTS {
                    if let (Some(ih), Some(style), Some(col)) =
                        (r_u32(rec, 8), r_u32(rec, 12), r_u32(rec, 24))
                    {
                        objects.insert(
                            ih,
                            GdiObject::Pen(GdiPen {
                                null: (style & 0x0F) == PS_NULL,
                                rgba: colorref_to_rgba(col),
                            }),
                        );
                    }
                }
            }
            EMR_EXTCREATEPEN => {
                if objects.len() < MAX_GDI_OBJECTS && rec.len() >= 44 {
                    if let (Some(ih), Some(style), Some(col)) =
                        (r_u32(rec, 8), r_u32(rec, 28), r_u32(rec, 40))
                    {
                        objects.insert(
                            ih,
                            GdiObject::Pen(GdiPen {
                                null: (style & 0x0F) == PS_NULL,
                                rgba: colorref_to_rgba(col),
                            }),
                        );
                    }
                }
            }
            EMR_CREATEBRUSHINDIRECT => {
                if objects.len() < MAX_GDI_OBJECTS {
                    if let (Some(ih), Some(style), Some(col)) =
                        (r_u32(rec, 8), r_u32(rec, 12), r_u32(rec, 16))
                    {
                        objects.insert(
                            ih,
                            GdiObject::Brush(GdiBrush {
                                null: style == BS_NULL,
                                rgba: colorref_to_rgba(col),
                            }),
                        );
                    }
                }
            }
            EMR_EXTCREATEFONTINDIRECTW => {
                if objects.len() < MAX_GDI_OBJECTS && rec.len() >= 104 {
                    if let Some(ih) = r_u32(rec, 8) {
                        let height = r_i32(rec, 12).unwrap_or(-12);
                        let escapement = r_i32(rec, 20).unwrap_or(0);
                        let weight = r_i32(rec, 28).unwrap_or(400);
                        let italic = rec.get(32).copied().unwrap_or(0) != 0;
                        let charset = rec.get(35).copied().unwrap_or(1);
                        let face = decode_utf16le_trimmed(rec.get(40..104).unwrap_or(&[]));
                        objects.insert(
                            ih,
                            GdiObject::Font(GdiFont {
                                height,
                                escapement,
                                bold: weight >= 600,
                                italic,
                                charset,
                                face_name: if face.is_empty() {
                                    "sans-serif".to_string()
                                } else {
                                    face
                                },
                            }),
                        );
                    }
                }
            }
            EMR_SELECTOBJECT => {
                if let Some(ih) = r_u32(rec, 8) {
                    dc.select_object(ih, &objects);
                }
            }
            EMR_DELETEOBJECT => {
                if let Some(ih) = r_u32(rec, 8) {
                    objects.remove(&ih);
                }
            }
            EMR_SETTEXTCOLOR => {
                if let Some(col) = r_u32(rec, 8) {
                    dc.text_rgba = colorref_to_rgba(col);
                }
            }
            EMR_SETBKCOLOR => {
                if let Some(col) = r_u32(rec, 8) {
                    dc.bk_rgba = colorref_to_rgba(col);
                }
            }
            EMR_SETBKMODE => {
                if let Some(mode) = r_u32(rec, 8) {
                    dc.bk_opaque = mode == 2;
                }
            }
            EMR_SETTEXTALIGN => {
                if let Some(align) = r_u32(rec, 8) {
                    dc.text_align = align;
                }
            }
            EMR_SETPOLYFILLMODE => {
                // Recorded for state completeness
            }
            EMR_INTERSECTCLIPRECT => {
                if let (Some(l), Some(t), Some(r), Some(b)) = (
                    r_i32(rec, 8),
                    r_i32(rec, 12),
                    r_i32(rec, 16),
                    r_i32(rec, 20),
                ) {
                    let p0 = dc.map_pt([f64::from(l), f64::from(t)]);
                    let p1 = dc.map_pt([f64::from(r), f64::from(b)]);
                    let rect = [
                        p0[0].min(p1[0]),
                        p0[1].min(p1[1]),
                        p0[0].max(p1[0]),
                        p0[1].max(p1[1]),
                    ];
                    dc.clip_rect = Some(match dc.clip_rect {
                        Some(prev) => [
                            prev[0].max(rect[0]),
                            prev[1].max(rect[1]),
                            prev[2].min(rect[2]),
                            prev[3].min(rect[3]),
                        ],
                        None => rect,
                    });
                }
            }
            EMR_EXCLUDECLIPRECT => {}
            EMR_EXTSELECTCLIPRGN => {
                let cb_rgn = r_u32(rec, 8).unwrap_or(0);
                let mode = r_u32(rec, 12).unwrap_or(5);
                if cb_rgn == 0 && mode == 5 {
                    dc.clip_rect = None;
                }
            }
            EMR_MOVETOEX => {
                if let (Some(x), Some(y)) = (r_i32(rec, 8), r_i32(rec, 12)) {
                    let pt = [f64::from(x), f64::from(y)];
                    dc.cur_pos = pt;
                    if in_path {
                        if cur_contour.len() >= 2 {
                            path_contours.push(std::mem::take(&mut cur_contour));
                        } else {
                            cur_contour.clear();
                        }
                        cur_contour.push(dc.map_pt(pt));
                    }
                }
            }
            EMR_LINETO => {
                if let (Some(x), Some(y)) = (r_i32(rec, 8), r_i32(rec, 12)) {
                    let p0 = dc.map_pt(dc.cur_pos);
                    let next = [f64::from(x), f64::from(y)];
                    let p1 = dc.map_pt(next);
                    dc.cur_pos = next;
                    if in_path {
                        if cur_contour.is_empty() {
                            cur_contour.push(p0);
                        }
                        cur_contour.push(p1);
                    } else if !dc.pen.null {
                        out.push_stroke(MetaStroke {
                            points: vec![p0, p1],
                            rgba: dc.pen.rgba,
                            closed: false,
                        });
                    }
                }
            }
            EMR_POLYLINE | EMR_POLYLINE16 => {
                let count = r_u32(rec, 24).unwrap_or(0) as usize;
                let raw = if rec_type == EMR_POLYLINE {
                    read_points32(rec, 28, count)
                } else {
                    read_points16(rec, 28, count)
                };
                if raw.len() >= 2 {
                    let pts: Vec<[f64; 2]> = raw.into_iter().map(|p| dc.map_pt(p)).collect();
                    if in_path {
                        if cur_contour.len() >= 2 {
                            path_contours.push(std::mem::take(&mut cur_contour));
                        }
                        cur_contour = pts;
                    } else if !dc.pen.null {
                        out.push_stroke(MetaStroke {
                            points: pts,
                            rgba: dc.pen.rgba,
                            closed: false,
                        });
                    }
                }
            }
            EMR_POLYLINETO | EMR_POLYLINETO16 => {
                let count = r_u32(rec, 24).unwrap_or(0) as usize;
                let raw = if rec_type == EMR_POLYLINETO {
                    read_points32(rec, 28, count)
                } else {
                    read_points16(rec, 28, count)
                };
                if !raw.is_empty() {
                    let mut pts = Vec::with_capacity(raw.len() + 1);
                    pts.push(dc.map_pt(dc.cur_pos));
                    for p in &raw {
                        pts.push(dc.map_pt(*p));
                    }
                    dc.cur_pos = *raw.last().unwrap_or(&dc.cur_pos);
                    if in_path {
                        if cur_contour.is_empty() {
                            cur_contour.extend(pts);
                        } else {
                            cur_contour.extend(pts.into_iter().skip(1));
                        }
                    } else if !dc.pen.null {
                        out.push_stroke(MetaStroke {
                            points: pts,
                            rgba: dc.pen.rgba,
                            closed: false,
                        });
                    }
                }
            }
            EMR_POLYBEZIER | EMR_POLYBEZIER16 | EMR_POLYBEZIERTO | EMR_POLYBEZIERTO16 => {
                let count = r_u32(rec, 24).unwrap_or(0) as usize;
                let is_16 = matches!(rec_type, EMR_POLYBEZIER16 | EMR_POLYBEZIERTO16);
                let is_to = matches!(rec_type, EMR_POLYBEZIERTO | EMR_POLYBEZIERTO16);
                let raw = if is_16 {
                    read_points16(rec, 28, count)
                } else {
                    read_points32(rec, 28, count)
                };
                let mut ctrl = Vec::with_capacity(raw.len() + 1);
                if is_to {
                    ctrl.push(dc.map_pt(dc.cur_pos));
                }
                for p in &raw {
                    ctrl.push(dc.map_pt(*p));
                }
                if is_to {
                    if let Some(&last) = raw.last() {
                        dc.cur_pos = last;
                    }
                }
                if ctrl.len() >= 4 {
                    let mut poly = vec![ctrl[0]];
                    let mut i = 0;
                    while i + 3 < ctrl.len() {
                        tessellate_cubic_bezier(
                            ctrl[i],
                            ctrl[i + 1],
                            ctrl[i + 2],
                            ctrl[i + 3],
                            &mut poly,
                        );
                        i += 3;
                    }
                    if in_path {
                        if is_to && !cur_contour.is_empty() {
                            cur_contour.extend(poly.into_iter().skip(1));
                        } else {
                            if cur_contour.len() >= 2 {
                                path_contours.push(std::mem::take(&mut cur_contour));
                            }
                            cur_contour = poly;
                        }
                    } else if !dc.pen.null {
                        out.push_stroke(MetaStroke {
                            points: poly,
                            rgba: dc.pen.rgba,
                            closed: false,
                        });
                    }
                }
            }
            EMR_POLYGON | EMR_POLYGON16 => {
                let count = r_u32(rec, 24).unwrap_or(0) as usize;
                let raw = if rec_type == EMR_POLYGON {
                    read_points32(rec, 28, count)
                } else {
                    read_points16(rec, 28, count)
                };
                if raw.len() >= 3 {
                    let pts: Vec<[f64; 2]> = raw.into_iter().map(|p| dc.map_pt(p)).collect();
                    if in_path {
                        path_contours.push(pts);
                    } else {
                        if !dc.brush.null {
                            out.push_polygon(MetaPolygon {
                                points: pts.clone(),
                                rgba: dc.brush.rgba,
                            });
                        }
                        if !dc.pen.null {
                            out.push_stroke(MetaStroke {
                                points: pts,
                                rgba: dc.pen.rgba,
                                closed: true,
                            });
                        }
                    }
                }
            }
            EMR_POLYPOLYLINE | EMR_POLYPOLYLINE16 | EMR_POLYPOLYGON | EMR_POLYPOLYGON16 => {
                let num_polys = r_u32(rec, 24).unwrap_or(0).min(4_096) as usize;
                let total_pts = r_u32(rec, 28).unwrap_or(0).min(65_536) as usize;
                let counts_start = 32usize;
                let pts_start = counts_start + num_polys * 4;
                if pts_start <= rec.len() {
                    let mut counts = Vec::with_capacity(num_polys);
                    for i in 0..num_polys {
                        counts.push(r_u32(rec, counts_start + i * 4).unwrap_or(0) as usize);
                    }
                    let is_16 = matches!(rec_type, EMR_POLYPOLYLINE16 | EMR_POLYPOLYGON16);
                    let is_poly = matches!(rec_type, EMR_POLYPOLYGON | EMR_POLYPOLYGON16);
                    let all_raw = if is_16 {
                        read_points16(rec, pts_start, total_pts)
                    } else {
                        read_points32(rec, pts_start, total_pts)
                    };
                    let mut cursor = 0usize;
                    for cnt in counts {
                        if cursor + cnt > all_raw.len() {
                            break;
                        }
                        let slice = &all_raw[cursor..cursor + cnt];
                        cursor += cnt;
                        if slice.len() >= if is_poly { 3 } else { 2 } {
                            let pts: Vec<[f64; 2]> = slice.iter().map(|&p| dc.map_pt(p)).collect();
                            if in_path {
                                path_contours.push(pts);
                            } else {
                                if is_poly && !dc.brush.null {
                                    out.push_polygon(MetaPolygon {
                                        points: pts.clone(),
                                        rgba: dc.brush.rgba,
                                    });
                                }
                                if !dc.pen.null {
                                    out.push_stroke(MetaStroke {
                                        points: pts,
                                        rgba: dc.pen.rgba,
                                        closed: is_poly,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            EMR_RECTANGLE | EMR_ROUNDRECT => {
                if let (Some(l), Some(t), Some(r), Some(b)) = (
                    r_i32(rec, 8),
                    r_i32(rec, 12),
                    r_i32(rec, 16),
                    r_i32(rec, 20),
                ) {
                    let quad = vec![
                        dc.map_pt([f64::from(l), f64::from(t)]),
                        dc.map_pt([f64::from(r), f64::from(t)]),
                        dc.map_pt([f64::from(r), f64::from(b)]),
                        dc.map_pt([f64::from(l), f64::from(b)]),
                    ];
                    if in_path {
                        path_contours.push(quad);
                    } else {
                        if !dc.brush.null {
                            out.push_polygon(MetaPolygon {
                                points: quad.clone(),
                                rgba: dc.brush.rgba,
                            });
                        }
                        if !dc.pen.null {
                            out.push_stroke(MetaStroke {
                                points: quad,
                                rgba: dc.pen.rgba,
                                closed: true,
                            });
                        }
                    }
                }
            }
            EMR_ELLIPSE => {
                if let (Some(l), Some(t), Some(r), Some(b)) = (
                    r_i32(rec, 8),
                    r_i32(rec, 12),
                    r_i32(rec, 16),
                    r_i32(rec, 20),
                ) {
                    let pts: Vec<[f64; 2]> = tessellate_ellipse_points(
                        f64::from(l),
                        f64::from(t),
                        f64::from(r),
                        f64::from(b),
                        32,
                    )
                    .into_iter()
                    .map(|p| dc.map_pt(p))
                    .collect();
                    if pts.len() >= 3 {
                        if !dc.brush.null {
                            out.push_polygon(MetaPolygon {
                                points: pts.clone(),
                                rgba: dc.brush.rgba,
                            });
                        }
                        if !dc.pen.null {
                            out.push_stroke(MetaStroke {
                                points: pts,
                                rgba: dc.pen.rgba,
                                closed: true,
                            });
                        }
                    }
                }
            }
            EMR_ARC | EMR_CHORD | EMR_PIE => {
                if rec.len() >= 40 {
                    let l = f64::from(r_i32(rec, 8).unwrap_or(0));
                    let t = f64::from(r_i32(rec, 12).unwrap_or(0));
                    let r = f64::from(r_i32(rec, 16).unwrap_or(0));
                    let b = f64::from(r_i32(rec, 20).unwrap_or(0));
                    let sx = f64::from(r_i32(rec, 24).unwrap_or(0));
                    let sy = f64::from(r_i32(rec, 28).unwrap_or(0));
                    let ex = f64::from(r_i32(rec, 32).unwrap_or(0));
                    let ey = f64::from(r_i32(rec, 36).unwrap_or(0));
                    let mut pts: Vec<[f64; 2]> =
                        tessellate_arc_points(l, t, r, b, sx, sy, ex, ey, 24)
                            .into_iter()
                            .map(|p| dc.map_pt(p))
                            .collect();
                    if rec_type == EMR_PIE && pts.len() >= 2 {
                        pts.push(dc.map_pt([(l + r) * 0.5, (t + b) * 0.5]));
                    }
                    let closed = rec_type != EMR_ARC;
                    if closed && pts.len() >= 3 && !dc.brush.null {
                        out.push_polygon(MetaPolygon {
                            points: pts.clone(),
                            rgba: dc.brush.rgba,
                        });
                    }
                    if pts.len() >= 2 && !dc.pen.null {
                        out.push_stroke(MetaStroke {
                            points: pts,
                            rgba: dc.pen.rgba,
                            closed,
                        });
                    }
                }
            }
            EMR_BEGINPATH => {
                in_path = true;
                path_contours.clear();
                cur_contour.clear();
            }
            EMR_CLOSEFIGURE => {
                if cur_contour.len() >= 2 {
                    path_contours.push(std::mem::take(&mut cur_contour));
                }
            }
            EMR_ENDPATH => {
                if cur_contour.len() >= 2 {
                    path_contours.push(std::mem::take(&mut cur_contour));
                }
                in_path = false;
            }
            EMR_FILLPATH | EMR_STROKEPATH | EMR_STROKEANDFILLPATH => {
                let do_fill = matches!(rec_type, EMR_FILLPATH | EMR_STROKEANDFILLPATH);
                let do_stroke = matches!(rec_type, EMR_STROKEPATH | EMR_STROKEANDFILLPATH);
                for contour in path_contours.drain(..) {
                    if do_fill && contour.len() >= 3 && !dc.brush.null {
                        out.push_polygon(MetaPolygon {
                            points: contour.clone(),
                            rgba: dc.brush.rgba,
                        });
                    }
                    if do_stroke && contour.len() >= 2 && !dc.pen.null {
                        out.push_stroke(MetaStroke {
                            points: contour,
                            rgba: dc.pen.rgba,
                            closed: do_fill,
                        });
                    }
                }
            }
            EMR_BITBLT | EMR_STRETCHBLT => {
                if rec.len() >= 100 {
                    let x_dest = f64::from(r_i32(rec, 24).unwrap_or(0));
                    let y_dest = f64::from(r_i32(rec, 28).unwrap_or(0));
                    let cx_dest = f64::from(r_i32(rec, 32).unwrap_or(0));
                    let cy_dest = f64::from(r_i32(rec, 36).unwrap_or(0));
                    let rop = r_u32(rec, 40).unwrap_or(0);
                    let off_bmi = r_u32(rec, 84).unwrap_or(0) as usize;
                    let cb_bmi = r_u32(rec, 88).unwrap_or(0) as usize;
                    let off_bits = r_u32(rec, 92).unwrap_or(0) as usize;
                    let cb_bits = r_u32(rec, 96).unwrap_or(0) as usize;

                    let p0 = dc.map_pt([x_dest, y_dest]);
                    let p1 = dc.map_pt([x_dest + cx_dest, y_dest]);
                    let p2 = dc.map_pt([x_dest + cx_dest, y_dest + cy_dest]);
                    let p3 = dc.map_pt([x_dest, y_dest + cy_dest]);

                    if rop == ROP_PATCOPY || rop == ROP_WHITENESS || rop == ROP_BLACKNESS {
                        let fill_rgba = match rop {
                            ROP_WHITENESS => Some([255, 255, 255, 255]),
                            ROP_BLACKNESS => Some([0, 0, 0, 255]),
                            _ => (!dc.brush.null).then_some(dc.brush.rgba),
                        };
                        if let Some(rgba) = fill_rgba {
                            let dx = cx_dest.abs();
                            let dy = cy_dest.abs();
                            if dx <= 1.5 && dy > 1.5 {
                                // 1-px vertical hairline cell border -> emit crisp stroke + fill
                                let mid_x = x_dest + cx_dest * 0.5;
                                out.push_stroke(MetaStroke {
                                    points: vec![
                                        dc.map_pt([mid_x, y_dest]),
                                        dc.map_pt([mid_x, y_dest + cy_dest]),
                                    ],
                                    rgba,
                                    closed: false,
                                });
                            } else if dy <= 1.5 && dx > 1.5 {
                                // 1-px horizontal hairline cell border -> emit crisp stroke
                                let mid_y = y_dest + cy_dest * 0.5;
                                out.push_stroke(MetaStroke {
                                    points: vec![
                                        dc.map_pt([x_dest, mid_y]),
                                        dc.map_pt([x_dest + cx_dest, mid_y]),
                                    ],
                                    rgba,
                                    closed: false,
                                });
                            } else if dx > 0.0 && dy > 0.0 {
                                out.push_polygon(MetaPolygon {
                                    points: vec![p0, p1, p2, p3],
                                    rgba,
                                });
                            }
                        }
                    } else if cb_bmi >= 12
                        && cb_bits > 0
                        && off_bmi.checked_add(cb_bmi).is_some_and(|e| e <= rec.len())
                        && off_bits
                            .checked_add(cb_bits)
                            .is_some_and(|e| e <= rec.len())
                    {
                        if let Some(raster) = dib::dib_parts_to_bmp(
                            &rec[off_bmi..off_bmi + cb_bmi],
                            &rec[off_bits..off_bits + cb_bits],
                        ) {
                            out.push_raster(MetaRaster {
                                dev_rect: [
                                    p0[0].min(p2[0]),
                                    p0[1].min(p2[1]),
                                    p0[0].max(p2[0]),
                                    p0[1].max(p2[1]),
                                ],
                                raster,
                            });
                        }
                    }
                }
            }
            EMR_STRETCHDIBITS => {
                if rec.len() >= 80 {
                    let x_dest = f64::from(r_i32(rec, 24).unwrap_or(0));
                    let y_dest = f64::from(r_i32(rec, 28).unwrap_or(0));
                    let off_bmi = r_u32(rec, 48).unwrap_or(0) as usize;
                    let cb_bmi = r_u32(rec, 52).unwrap_or(0) as usize;
                    let off_bits = r_u32(rec, 56).unwrap_or(0) as usize;
                    let cb_bits = r_u32(rec, 60).unwrap_or(0) as usize;
                    let cx_dest = f64::from(r_i32(rec, 72).unwrap_or(0));
                    let cy_dest = f64::from(r_i32(rec, 76).unwrap_or(0));
                    if cb_bmi >= 12
                        && cb_bits > 0
                        && off_bmi.checked_add(cb_bmi).is_some_and(|e| e <= rec.len())
                        && off_bits
                            .checked_add(cb_bits)
                            .is_some_and(|e| e <= rec.len())
                    {
                        if let Some(raster) = dib::dib_parts_to_bmp(
                            &rec[off_bmi..off_bmi + cb_bmi],
                            &rec[off_bits..off_bits + cb_bits],
                        ) {
                            let p0 = dc.map_pt([x_dest, y_dest]);
                            let p2 = dc.map_pt([x_dest + cx_dest, y_dest + cy_dest]);
                            out.push_raster(MetaRaster {
                                dev_rect: [
                                    p0[0].min(p2[0]),
                                    p0[1].min(p2[1]),
                                    p0[0].max(p2[0]),
                                    p0[1].max(p2[1]),
                                ],
                                raster,
                            });
                        }
                    }
                }
            }
            EMR_EXTTEXTOUTW | EMR_EXTTEXTOUTA if rec.len() >= 76 => {
                let ref_x = f64::from(r_i32(rec, 36).unwrap_or(0));
                let ref_y = f64::from(r_i32(rec, 40).unwrap_or(0));
                let n_chars = r_u32(rec, 44).unwrap_or(0).min(16_384) as usize;
                let off_str = r_u32(rec, 48).unwrap_or(0) as usize;
                let f_opts = r_u32(rec, 52).unwrap_or(0);
                let off_dx = r_u32(rec, 72).unwrap_or(0) as usize;

                if (f_opts & ETO_OPAQUE) != 0 && dc.bk_opaque {
                    let rl = f64::from(r_i32(rec, 56).unwrap_or(0));
                    let rt = f64::from(r_i32(rec, 60).unwrap_or(0));
                    let rr = f64::from(r_i32(rec, 64).unwrap_or(0));
                    let rb = f64::from(r_i32(rec, 68).unwrap_or(0));
                    if rr > rl && rb > rt {
                        out.push_polygon(MetaPolygon {
                            points: vec![
                                dc.map_pt([rl, rt]),
                                dc.map_pt([rr, rt]),
                                dc.map_pt([rr, rb]),
                                dc.map_pt([rl, rb]),
                            ],
                            rgba: dc.bk_rgba,
                        });
                    }
                }

                let text = if n_chars > 0 {
                    if rec_type == EMR_EXTTEXTOUTW {
                        let byte_len = n_chars.saturating_mul(2);
                        rec.get(off_str..off_str.saturating_add(byte_len))
                            .map(decode_utf16le_trimmed)
                            .unwrap_or_default()
                    } else {
                        rec.get(off_str..off_str.saturating_add(n_chars))
                            .map(|b| decode_gdi_ansi_text(b, dc.font.charset))
                            .unwrap_or_default()
                    }
                } else {
                    String::new()
                };

                let dx_total = if off_dx > 0 && n_chars > 0 {
                    // [MS-EMF] 2.2.5: when ETO_PDY (0x2000) is set, each entry is an (i32 dx, i32 dy) pair (8 bytes).
                    let stride = if (f_opts & ETO_PDY) != 0 {
                        8usize
                    } else {
                        4usize
                    };
                    let dx_end = off_dx.saturating_add(n_chars.saturating_mul(stride));
                    if dx_end <= rec.len() {
                        let mut sum = 0.0f64;
                        for i in 0..n_chars {
                            sum += f64::from(r_i32(rec, off_dx + i * stride).unwrap_or(0));
                        }
                        if sum > 0.0 {
                            Some(sum * dc.scale_x().abs())
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };

                let anchor_log = if (dc.text_align & TA_UPDATECP) != 0 {
                    dc.cur_pos
                } else {
                    [ref_x, ref_y]
                };
                let anchor_dev = dc.map_pt(anchor_log);
                let font_h_dev = dc.effective_font_height_dev();

                if !text.trim().is_empty() {
                    out.push_text(MetaText {
                        anchor_dev,
                        font_height_dev: font_h_dev,
                        dx_width_dev: dx_total,
                        escapement_tenths_deg: dc.font.escapement,
                        text_align: dc.text_align,
                        text,
                        font_family: dc.font.face_name.clone(),
                        bold: dc.font.bold,
                        italic: dc.font.italic,
                        rgba: dc.text_rgba,
                    });
                }
            }
            _ => {}
        }
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn read_xform(rec: &[u8], off: usize) -> Option<GdiWorldXform> {
    let m11 = f64::from(r_f32(rec, off)?);
    let m12 = f64::from(r_f32(rec, off + 4)?);
    let m21 = f64::from(r_f32(rec, off + 8)?);
    let m22 = f64::from(r_f32(rec, off + 12)?);
    let dx = f64::from(r_f32(rec, off + 16)?);
    let dy = f64::from(r_f32(rec, off + 20)?);
    if [m11, m12, m21, m22, dx, dy].iter().all(|v| v.is_finite()) {
        Some(GdiWorldXform {
            m11,
            m12,
            m21,
            m22,
            dx,
            dy,
        })
    } else {
        None
    }
}

#[cfg(test)]
pub(crate) fn build_test_emf_table() -> Vec<u8> {
    // Builds a valid [MS-EMF] spreadsheet table (400 x 200 device units):
    // - PATCOPY header shading (#DCE6F1) on (0,0)-(400,50)
    // - Black (#000000) outer rectangle & grid strokes
    // - UTF-16LE CJK + ASCII text via EMR_EXTTEXTOUTW ("设备清单" and "R27_EMF_OK")
    let mut recs: Vec<Vec<u8>> = Vec::new();
    let push_rec = |recs: &mut Vec<Vec<u8>>, rtype: u32, payload: &[u8]| {
        let padded = (8 + payload.len()).div_ceil(4) * 4;
        let mut r = vec![0u8; padded];
        r[0..4].copy_from_slice(&rtype.to_le_bytes());
        r[4..8].copy_from_slice(&(padded as u32).to_le_bytes());
        r[8..8 + payload.len()].copy_from_slice(payload);
        recs.push(r);
    };

    // 1. Create header brush (#DCE6F1 -> COLORREF 0x00F1E6DC) at handle 1
    let mut b_pay = Vec::new();
    b_pay.extend_from_slice(&1u32.to_le_bytes());
    b_pay.extend_from_slice(&0u32.to_le_bytes()); // BS_SOLID
    b_pay.extend_from_slice(&0x00F1_E6DCu32.to_le_bytes());
    b_pay.extend_from_slice(&0u32.to_le_bytes());
    push_rec(&mut recs, EMR_CREATEBRUSHINDIRECT, &b_pay);
    push_rec(&mut recs, EMR_SELECTOBJECT, &1u32.to_le_bytes());

    // 2. EMR_BITBLT PATCOPY header row (0, 0, 400, 50)
    let mut blt = vec![0u8; 92]; // total 100 bytes with 8B header
    blt[16..20].copy_from_slice(&0i32.to_le_bytes()); // xDest
    blt[20..24].copy_from_slice(&0i32.to_le_bytes()); // yDest
    blt[24..28].copy_from_slice(&400i32.to_le_bytes()); // cxDest
    blt[28..32].copy_from_slice(&50i32.to_le_bytes()); // cyDest
    blt[32..36].copy_from_slice(&ROP_PATCOPY.to_le_bytes());
    push_rec(&mut recs, EMR_BITBLT, &blt);

    // 3. Create black pen at handle 2 & NULL brush (stock 0x80000005)
    let mut p_pay = Vec::new();
    p_pay.extend_from_slice(&2u32.to_le_bytes());
    p_pay.extend_from_slice(&0u32.to_le_bytes()); // PS_SOLID
    p_pay.extend_from_slice(&1i32.to_le_bytes());
    p_pay.extend_from_slice(&0i32.to_le_bytes());
    p_pay.extend_from_slice(&0x0000_0000u32.to_le_bytes()); // black
    push_rec(&mut recs, EMR_CREATEPEN, &p_pay);
    push_rec(&mut recs, EMR_SELECTOBJECT, &2u32.to_le_bytes());
    push_rec(&mut recs, EMR_SELECTOBJECT, &0x8000_0005u32.to_le_bytes()); // NULL_BRUSH

    // 4. Outer border rectangle (0, 0, 400, 200)
    let mut r_pay = Vec::new();
    for v in [0i32, 0, 400, 200] {
        r_pay.extend_from_slice(&v.to_le_bytes());
    }
    push_rec(&mut recs, EMR_RECTANGLE, &r_pay);

    // 5. Horizontal gridline (0, 50) -> (400, 50)
    let mut m_pay = Vec::new();
    m_pay.extend_from_slice(&0i32.to_le_bytes());
    m_pay.extend_from_slice(&50i32.to_le_bytes());
    push_rec(&mut recs, EMR_MOVETOEX, &m_pay);
    let mut l_pay = Vec::new();
    l_pay.extend_from_slice(&400i32.to_le_bytes());
    l_pay.extend_from_slice(&50i32.to_le_bytes());
    push_rec(&mut recs, EMR_LINETO, &l_pay);

    // 6. Font at handle 3 (height -20, SimSun)
    let mut f_pay = vec![0u8; 96];
    f_pay[0..4].copy_from_slice(&3u32.to_le_bytes());
    f_pay[4..8].copy_from_slice(&(-20i32).to_le_bytes());
    f_pay[20..24].copy_from_slice(&400i32.to_le_bytes());
    f_pay[27] = 134; // GB2312_CHARSET
    for (i, cu) in "SimSun".encode_utf16().enumerate() {
        f_pay[32 + i * 2..32 + (i + 1) * 2].copy_from_slice(&cu.to_le_bytes());
    }
    push_rec(&mut recs, EMR_EXTCREATEFONTINDIRECTW, &f_pay);
    push_rec(&mut recs, EMR_SELECTOBJECT, &3u32.to_le_bytes());
    push_rec(&mut recs, EMR_SETTEXTCOLOR, &0x0000_0000u32.to_le_bytes());

    // 7. Two EMR_EXTTEXTOUTW records ("设备清单" and "R27_EMF_OK")
    let add_text_w = |recs: &mut Vec<Vec<u8>>, x: i32, y: i32, s: &str| {
        let units: Vec<u16> = s.encode_utf16().collect();
        let off_str = 76u32; // 8B header + 68B fixed fields
        let mut pay = vec![0u8; 68 + units.len() * 2];
        pay[28..32].copy_from_slice(&x.to_le_bytes());
        pay[32..36].copy_from_slice(&y.to_le_bytes());
        pay[36..40].copy_from_slice(&(units.len() as u32).to_le_bytes());
        pay[40..44].copy_from_slice(&off_str.to_le_bytes());
        for (i, cu) in units.iter().enumerate() {
            pay[68 + i * 2..68 + (i + 1) * 2].copy_from_slice(&cu.to_le_bytes());
        }
        push_rec(recs, EMR_EXTTEXTOUTW, &pay);
    };
    add_text_w(&mut recs, 20, 12, "设备清单");
    add_text_w(&mut recs, 20, 80, "R27_EMF_OK");

    // 8. EOF record (20 bytes)
    let mut eof_pay = vec![0u8; 12];
    eof_pay[8..12].copy_from_slice(&20u32.to_le_bytes());
    push_rec(&mut recs, EMR_EOF, &eof_pay);

    // 9. Assemble EMR_HEADER (88 bytes)
    let body_len: usize = recs.iter().map(Vec::len).sum();
    let total_bytes = 88 + body_len;
    let total_recs = 1 + recs.len();
    let mut hdr = vec![0u8; 88];
    hdr[0..4].copy_from_slice(&EMR_HEADER.to_le_bytes());
    hdr[4..8].copy_from_slice(&88u32.to_le_bytes());
    // rclBounds: (0, 0, 400, 200)
    hdr[8..12].copy_from_slice(&0i32.to_le_bytes());
    hdr[12..16].copy_from_slice(&0i32.to_le_bytes());
    hdr[16..20].copy_from_slice(&400i32.to_le_bytes());
    hdr[20..24].copy_from_slice(&200i32.to_le_bytes());
    // rclFrame: (0, 0, 10000, 5000)
    hdr[32..36].copy_from_slice(&10000i32.to_le_bytes());
    hdr[36..40].copy_from_slice(&5000i32.to_le_bytes());
    hdr[40..44].copy_from_slice(&0x464D_4520u32.to_le_bytes()); // " EMF"
    hdr[44..48].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    hdr[48..52].copy_from_slice(&(total_bytes as u32).to_le_bytes());
    hdr[52..56].copy_from_slice(&(total_recs as u32).to_le_bytes());
    hdr[56..58].copy_from_slice(&8u16.to_le_bytes()); // nHandles

    let mut out = Vec::with_capacity(total_bytes);
    out.extend_from_slice(&hdr);
    for r in recs {
        out.extend_from_slice(&r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emf_table_decodes_patcopy_shading_grid_and_cjk_text() {
        let emf = build_test_emf_table();
        let decoded = decode_emf(&emf).expect("synthetic EMF table must decode");
        assert_eq!(decoded.header_bounds, Some([0.0, 0.0, 400.0, 200.0]));
        assert!(
            decoded
                .polygons
                .iter()
                .any(|p| p.rgba == [0xDC, 0xE6, 0xF1, 255]),
            "PATCOPY header shading polygon must be emitted with exact literal RGB"
        );
        assert!(
            decoded.strokes.len() >= 2,
            "outer rectangle and inner gridline strokes must be emitted"
        );
        let texts: Vec<&str> = decoded.texts.iter().map(|t| t.text.as_str()).collect();
        assert!(texts.contains(&"设备清单"), "CJK UTF-16LE text must decode");
        assert!(
            texts.contains(&"R27_EMF_OK"),
            "ASCII UTF-16LE text must decode"
        );
    }

    #[test]
    fn emf_mixed_mm_twips_grid_scale_ext_mwt_set_and_eto_pdy_stay_coregistered() {
        let mut recs: Vec<Vec<u8>> = Vec::new();
        let push_rec = |recs: &mut Vec<Vec<u8>>, rtype: u32, payload: &[u8]| {
            let padded = (8 + payload.len()).div_ceil(4) * 4;
            let mut r = vec![0u8; padded];
            r[0..4].copy_from_slice(&rtype.to_le_bytes());
            r[4..8].copy_from_slice(&(padded as u32).to_le_bytes());
            r[8..8 + payload.len()].copy_from_slice(payload);
            recs.push(r);
        };

        // 1. Draw outer grid in MM_TWIPS (mode 6, 96 DPI -> 15 twips/px):
        //    logical (0, 0) to (6000, -3000) twips -> device (0, 0) to (400, 200) px.
        push_rec(&mut recs, EMR_SETMAPMODE, &6u32.to_le_bytes());
        let mut rect_twips = Vec::new();
        for v in [0i32, 0, 6000, -3000] {
            rect_twips.extend_from_slice(&v.to_le_bytes());
        }
        push_rec(&mut recs, EMR_RECTANGLE, &rect_twips);

        // 2. Switch to MM_ANISOTROPIC (8), scale viewport 2x via EMR_SCALEVIEWPORTEXTEX,
        //    then reset WorldTransform via MWT_SET (mode 4) and switch back to MM_TEXT (1).
        push_rec(&mut recs, EMR_SETMAPMODE, &8u32.to_le_bytes());
        let mut scale_vp = Vec::new();
        for v in [2i32, 1, 2, 1] {
            scale_vp.extend_from_slice(&v.to_le_bytes());
        }
        push_rec(&mut recs, EMR_SCALEVIEWPORTEXTEX, &scale_vp);
        // Line from (0, -750) to (3000, -750) under 2 * (1/15) = 2/15 -> (0, 100) to (400, 100) px!
        let mut mv = Vec::new();
        mv.extend_from_slice(&0i32.to_le_bytes());
        mv.extend_from_slice(&(-750i32).to_le_bytes());
        push_rec(&mut recs, EMR_MOVETOEX, &mv);
        let mut ln = Vec::new();
        ln.extend_from_slice(&3000i32.to_le_bytes());
        ln.extend_from_slice(&(-750i32).to_le_bytes());
        push_rec(&mut recs, EMR_LINETO, &ln);

        // 3. Switch to MM_TEXT (1) + MWT_SET (mode 4, translation +200, +100) and emit ETO_PDY text!
        push_rec(&mut recs, EMR_SETMAPMODE, &1u32.to_le_bytes());
        let mut mwt = Vec::new();
        for f in [1.0f32, 0.0, 0.0, 1.0, 200.0, 100.0] {
            mwt.extend_from_slice(&f.to_le_bytes());
        }
        mwt.extend_from_slice(&4u32.to_le_bytes()); // MWT_SET
        push_rec(&mut recs, EMR_MODIFYWORLDTRANSFORM, &mwt);

        // Font height -24 in MM_TEXT
        let mut f_pay = vec![0u8; 96];
        f_pay[0..4].copy_from_slice(&3u32.to_le_bytes());
        f_pay[4..8].copy_from_slice(&(-24i32).to_le_bytes());
        f_pay[20..24].copy_from_slice(&400i32.to_le_bytes());
        push_rec(&mut recs, EMR_EXTCREATEFONTINDIRECTW, &f_pay);
        push_rec(&mut recs, EMR_SELECTOBJECT, &3u32.to_le_bytes());

        // ETO_PDY (0x2000) text "AB" at logical (10, 20) -> device (210, 120) with (dx=40, dy=0), (dx=50, dy=0)
        let units: Vec<u16> = "AB".encode_utf16().collect();
        let off_str = 76u32;
        let off_dx = 80u32; // 76 + 4 bytes of UTF-16LE
        let mut tp = vec![0u8; 68 + 4 + 16]; // 2 * (dx, dy) = 16 bytes
        tp[28..32].copy_from_slice(&10i32.to_le_bytes());
        tp[32..36].copy_from_slice(&20i32.to_le_bytes());
        tp[36..40].copy_from_slice(&2u32.to_le_bytes());
        tp[40..44].copy_from_slice(&off_str.to_le_bytes());
        tp[44..48].copy_from_slice(&ETO_PDY.to_le_bytes());
        tp[64..68].copy_from_slice(&off_dx.to_le_bytes());
        for (i, cu) in units.iter().enumerate() {
            tp[68 + i * 2..68 + (i + 1) * 2].copy_from_slice(&cu.to_le_bytes());
        }
        // (dx=40, dy=999), (dx=50, dy=999) — if stride were 4 instead of 8, sum would read dy=999!
        tp[72..76].copy_from_slice(&40i32.to_le_bytes());
        tp[76..80].copy_from_slice(&999i32.to_le_bytes());
        tp[80..84].copy_from_slice(&50i32.to_le_bytes());
        tp[84..88].copy_from_slice(&999i32.to_le_bytes());
        push_rec(&mut recs, EMR_EXTTEXTOUTW, &tp);

        let mut eof_pay = vec![0u8; 12];
        eof_pay[8..12].copy_from_slice(&20u32.to_le_bytes());
        push_rec(&mut recs, EMR_EOF, &eof_pay);

        let body_len: usize = recs.iter().map(Vec::len).sum();
        let mut hdr = vec![0u8; 88];
        hdr[0..4].copy_from_slice(&EMR_HEADER.to_le_bytes());
        hdr[4..8].copy_from_slice(&88u32.to_le_bytes());
        hdr[16..20].copy_from_slice(&400i32.to_le_bytes());
        hdr[20..24].copy_from_slice(&200i32.to_le_bytes());
        hdr[40..44].copy_from_slice(&0x464D_4520u32.to_le_bytes());
        hdr[44..48].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        hdr[48..52].copy_from_slice(&((88 + body_len) as u32).to_le_bytes());
        hdr[52..56].copy_from_slice(&((1 + recs.len()) as u32).to_le_bytes());
        // Exact 96 DPI reference device: 960 px over 254 mm -> 96 DPI
        hdr[72..76].copy_from_slice(&960i32.to_le_bytes());
        hdr[76..80].copy_from_slice(&960i32.to_le_bytes());
        hdr[80..84].copy_from_slice(&254i32.to_le_bytes());
        hdr[84..88].copy_from_slice(&254i32.to_le_bytes());
        let mut emf = Vec::with_capacity(88 + body_len);
        emf.extend_from_slice(&hdr);
        for r in recs {
            emf.extend_from_slice(&r);
        }

        let decoded = decode_emf(&emf).expect("mixed map-mode EMF must decode");
        // Verify MM_TWIPS rectangle mapped cleanly to [0..400, 0..200] px
        let rect_pts = &decoded.strokes[0].points;
        assert!((rect_pts[2][0] - 400.0).abs() < 1e-3, "got {:?}", rect_pts);
        assert!((rect_pts[2][1] - 200.0).abs() < 1e-3, "got {:?}", rect_pts);
        // Verify SCALEVIEWPORTEXTEX line mapped to (0,100)-(400,100) px
        let mid_line = &decoded.strokes[1].points;
        assert!((mid_line[1][0] - 400.0).abs() < 1e-3, "got {:?}", mid_line);
        assert!((mid_line[1][1] - 100.0).abs() < 1e-3, "got {:?}", mid_line);
        // Verify MWT_SET + MM_TEXT + ETO_PDY text sits at (210, 120) with dx_width = 40+50 = 90 (NOT 40+999!)
        let txt = &decoded.texts[0];
        assert!(
            (txt.anchor_dev[0] - 210.0).abs() < 1e-3,
            "got {:?}",
            txt.anchor_dev
        );
        assert!(
            (txt.anchor_dev[1] - 120.0).abs() < 1e-3,
            "got {:?}",
            txt.anchor_dev
        );
        assert!((txt.font_height_dev - 24.0).abs() < 1e-3);
        assert!(
            (txt.dx_width_dev.unwrap_or(0.0) - 90.0).abs() < 1e-3,
            "ETO_PDY must stride 8 bytes per (dx, dy) pair -> 40+50=90, got {:?}",
            txt.dx_width_dev
        );
    }
}
