//! Pure-Rust `#![forbid(unsafe_code)]` bounded Microsoft `[MS-WMF]` (Windows Metafile)
//! GDI state machine (`<= 100,000` records, `<= 4,096` GDI object slots) with automatic
//! `"WMFC"` (`META_ESCAPE_ENHANCED_METAFILE`) multi-chunk EMF reassembly.

use super::dib;
use super::{
    colorref_to_rgba, decode_gdi_ansi_text, tessellate_arc_points, tessellate_ellipse_points,
    GdiBrush, GdiDcState, GdiFont, GdiObject, GdiPen, MetaDrawOutput, MetaPolygon, MetaRaster,
    MetaStroke, MetaText, MAX_GDI_OBJECTS, MAX_METAFILE_RECORDS,
};

// WMF record function constants ([MS-WMF] Section 2.1.1.1)
const META_EOF: u16 = 0x0000;
const META_SAVEDC: u16 = 0x001E;
const META_SETBKMODE: u16 = 0x0102;
const META_SETMAPMODE: u16 = 0x0103;
const META_SETPOLYFILLMODE: u16 = 0x0106;
const META_RESTOREDC: u16 = 0x0127;
const META_SELECTOBJECT: u16 = 0x012D;
const META_SETTEXTALIGN: u16 = 0x012E;
const META_DELETEOBJECT: u16 = 0x01F0;
const META_SETBKCOLOR: u16 = 0x0201;
const META_SETTEXTCOLOR: u16 = 0x0209;
const META_SETWINDOWORG: u16 = 0x020B;
const META_SETWINDOWEXT: u16 = 0x020C;
const META_SETVIEWPORTORG: u16 = 0x020D;
const META_SETVIEWPORTEXT: u16 = 0x020E;
const META_OFFSETWINDOWORG: u16 = 0x020F;
const META_OFFSETVIEWPORTORG: u16 = 0x0211;
const META_LINETO: u16 = 0x0213;
const META_MOVETO: u16 = 0x0214;
const META_CREATEPENINDIRECT: u16 = 0x02FA;
const META_CREATEFONTINDIRECT: u16 = 0x02FB;
const META_CREATEBRUSHINDIRECT: u16 = 0x02FC;
const META_POLYGON: u16 = 0x0324;
const META_POLYLINE: u16 = 0x0325;
const META_SCALEWINDOWEXT: u16 = 0x0410;
const META_SCALEVIEWPORTEXT: u16 = 0x0412;
const META_ELLIPSE: u16 = 0x0418;
const META_RECTANGLE: u16 = 0x041B;
const META_TEXTOUT: u16 = 0x0521;
const META_POLYPOLYGON: u16 = 0x0538;
const META_ROUNDRECT: u16 = 0x061C;
const META_PATBLT: u16 = 0x061D;
const META_ESCAPE: u16 = 0x0626;
const META_ARC: u16 = 0x0817;
const META_PIE: u16 = 0x081A;
const META_CHORD: u16 = 0x0830;
const META_EXTTEXTOUT: u16 = 0x0A32;
const META_DIBSTRETCHBLT: u16 = 0x0B41;
const META_STRETCHDIB: u16 = 0x0F43;

const ESCAPE_MFCOMMENT: u16 = 0x000F;
const WMFC_SIGNATURE: u32 = 0x4346_4D57; // "WMFC"
const MAX_WMFC_EMF_BYTES: usize = 32 * 1024 * 1024;
const ROP_PATCOPY: u32 = 0x00F0_0021;
const ETO_OPAQUE: u16 = 0x0002;
const ETO_CLIPPED: u16 = 0x0004;
const PS_NULL: u16 = 5;
const BS_NULL: u16 = 1;

#[inline]
fn r_u16(buf: &[u8], off: usize) -> Option<u16> {
    let s = buf.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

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

fn alloc_wmf_slot(slots: &mut Vec<Option<GdiObject>>, obj: GdiObject) {
    for slot in slots.iter_mut() {
        if slot.is_none() {
            *slot = Some(obj);
            return;
        }
    }
    if slots.len() < MAX_GDI_OBJECTS {
        slots.push(Some(obj));
    }
}

/// Scans a `[MS-WMF]` byte stream for sequential `META_ESCAPE_ENHANCED_METAFILE` (`"WMFC"`)
/// chunks and reassembles the embedded `[MS-EMF]` payload when present.
#[must_use]
pub fn extract_wmfc_embedded_emf(bytes: &[u8]) -> Option<Vec<u8>> {
    let (_aldus_bounds, start_off) = parse_wmf_header(bytes)?;
    let mut emf_buf: Vec<u8> = Vec::new();
    let mut pos = start_off;
    let mut records = 0usize;

    while pos + 6 <= bytes.len() && records < MAX_METAFILE_RECORDS {
        let size_words = r_u32(bytes, pos)? as usize;
        let func = r_u16(bytes, pos + 4)?;
        if func == META_EOF {
            break;
        }
        let rec_bytes = size_words.checked_mul(2)?;
        if rec_bytes < 6 || pos.checked_add(rec_bytes)? > bytes.len() {
            break;
        }
        let rec = &bytes[pos..pos + rec_bytes];
        pos += rec_bytes;
        records += 1;

        if func == META_ESCAPE && rec.len() >= 44 {
            let esc_func = r_u16(rec, 6).unwrap_or(0);
            let comment_id = r_u32(rec, 10).unwrap_or(0);
            let comment_type = r_u32(rec, 14).unwrap_or(0);
            if esc_func == ESCAPE_MFCOMMENT && comment_id == WMFC_SIGNATURE && comment_type == 1 {
                // [MS-WMF] 2.3.6.14:
                // offset 32..36 = CurrentRecordSize (bytes in THIS chunk)
                // offset 36..40 = RemainingBytes
                // offset 40..44 = EnhancedMetafileDataSize (TOTAL reassembled EMF byte length)
                let chunk_len = r_u32(rec, 32).unwrap_or(0) as usize;
                let remaining = r_u32(rec, 36).unwrap_or(0);
                let chunk_slice = rec.get(44..44usize.saturating_add(chunk_len)).or_else(|| {
                    // Tolerate legacy producers that mistakenly placed chunk length at 40.
                    let alt = r_u32(rec, 40).unwrap_or(0) as usize;
                    rec.get(44..44usize.saturating_add(alt))
                });
                if let Some(chunk) = chunk_slice {
                    if emf_buf.len().saturating_add(chunk.len()) <= MAX_WMFC_EMF_BYTES {
                        emf_buf.extend_from_slice(chunk);
                    } else {
                        return None;
                    }
                }
                if remaining == 0 && super::cfb::is_emf_bytes(&emf_buf) {
                    return Some(emf_buf);
                }
            }
        }
    }

    if super::cfb::is_emf_bytes(&emf_buf) {
        Some(emf_buf)
    } else {
        None
    }
}

fn parse_wmf_header(bytes: &[u8]) -> Option<(Option<[f64; 4]>, usize)> {
    let (aldus_bounds, hdr_off) = if super::cfb::is_aldus_wmf_bytes(bytes) {
        let l = f64::from(r_i16(bytes, 6)?);
        let t = f64::from(r_i16(bytes, 8)?);
        let r = f64::from(r_i16(bytes, 10)?);
        let b = f64::from(r_i16(bytes, 12)?);
        let bounds = if (r - l).abs() > 1.0e-6 && (b - t).abs() > 1.0e-6 {
            Some([l.min(r), t.min(b), l.max(r), t.max(b)])
        } else {
            None
        };
        (bounds, 22usize)
    } else {
        (None, 0usize)
    };

    if bytes.len() < hdr_off + 18 {
        return None;
    }
    let meta_type = r_u16(bytes, hdr_off)?;
    let hdr_words = r_u16(bytes, hdr_off + 2)? as usize;
    if !(meta_type == 1 || meta_type == 2) || hdr_words < 9 {
        return None;
    }
    let rec_start = hdr_off.checked_add(hdr_words * 2)?;
    if rec_start > bytes.len() {
        return None;
    }
    Some((aldus_bounds, rec_start))
}

/// Decodes a `[MS-WMF]` binary payload (preferring reassembled `"WMFC"` EMF when embedded)
/// into normalized device-space vector, text, and raster primitives.
#[must_use]
pub fn decode_wmf(bytes: &[u8]) -> Option<MetaDrawOutput> {
    if let Some(emf_bytes) = extract_wmfc_embedded_emf(bytes) {
        if let Some(emf_out) = super::emf::decode_emf(&emf_bytes) {
            return Some(emf_out);
        }
    }

    let (aldus_bounds, start_off) = parse_wmf_header(bytes)?;
    let mut out = MetaDrawOutput {
        header_bounds: aldus_bounds,
        ..MetaDrawOutput::default()
    };

    let mut dc = GdiDcState {
        is_wmf: true,
        ..GdiDcState::default()
    };
    let mut dc_stack: Vec<GdiDcState> = Vec::new();
    let mut slots: Vec<Option<GdiObject>> = Vec::new();
    let mut win_bounds: Option<[f64; 4]> = None;

    let mut pos = start_off;
    let mut records = 0usize;

    while pos + 6 <= bytes.len() && records < MAX_METAFILE_RECORDS {
        let size_words = r_u32(bytes, pos)? as usize;
        let func = r_u16(bytes, pos + 4)?;
        if func == META_EOF {
            break;
        }
        let rec_bytes = size_words.checked_mul(2)?;
        if rec_bytes < 6 || pos.checked_add(rec_bytes)? > bytes.len() {
            break;
        }
        let rec = &bytes[pos..pos + rec_bytes];
        pos += rec_bytes;
        records += 1;

        match func {
            META_SAVEDC => {
                if dc_stack.len() < 64 {
                    dc_stack.push(dc.clone());
                }
            }
            META_RESTOREDC => {
                let rel = r_i16(rec, 6).unwrap_or(-1);
                if rel < 0 {
                    for _ in 0..rel.unsigned_abs() {
                        if let Some(prev) = dc_stack.pop() {
                            dc = prev;
                        } else {
                            break;
                        }
                    }
                }
            }
            META_SETMAPMODE => {
                if let Some(m) = r_u16(rec, 6) {
                    dc.set_map_mode(u32::from(m));
                }
            }
            META_SETWINDOWORG => {
                if let (Some(y), Some(x)) = (r_i16(rec, 6), r_i16(rec, 8)) {
                    dc.win_org = [f64::from(x), f64::from(y)];
                    update_win_bounds(&dc, &mut win_bounds);
                }
            }
            META_OFFSETWINDOWORG => {
                if let (Some(y), Some(x)) = (r_i16(rec, 6), r_i16(rec, 8)) {
                    dc.win_org[0] += f64::from(x);
                    dc.win_org[1] += f64::from(y);
                    update_win_bounds(&dc, &mut win_bounds);
                }
            }
            META_SETWINDOWEXT => {
                if let (Some(y), Some(x)) = (r_i16(rec, 6), r_i16(rec, 8)) {
                    if x != 0 && y != 0 {
                        dc.win_ext = [f64::from(x), f64::from(y)];
                        dc.has_win_ext = true;
                        update_win_bounds(&dc, &mut win_bounds);
                    }
                }
            }
            META_SCALEWINDOWEXT => {
                if let (Some(yd), Some(yn), Some(xd), Some(xn)) =
                    (r_i16(rec, 6), r_i16(rec, 8), r_i16(rec, 10), r_i16(rec, 12))
                {
                    if xn != 0 && xd != 0 && yn != 0 && yd != 0 {
                        dc.win_ext[0] *= f64::from(xn) / f64::from(xd);
                        dc.win_ext[1] *= f64::from(yn) / f64::from(yd);
                        dc.has_win_ext = true;
                        update_win_bounds(&dc, &mut win_bounds);
                    }
                }
            }
            META_SETVIEWPORTORG => {
                if let (Some(y), Some(x)) = (r_i16(rec, 6), r_i16(rec, 8)) {
                    dc.vp_org = [f64::from(x), f64::from(y)];
                }
            }
            META_OFFSETVIEWPORTORG => {
                if let (Some(y), Some(x)) = (r_i16(rec, 6), r_i16(rec, 8)) {
                    dc.vp_org[0] += f64::from(x);
                    dc.vp_org[1] += f64::from(y);
                }
            }
            META_SETVIEWPORTEXT => {
                if let (Some(y), Some(x)) = (r_i16(rec, 6), r_i16(rec, 8)) {
                    if x != 0 && y != 0 {
                        dc.vp_ext = [f64::from(x), f64::from(y)];
                        dc.has_vp_ext = true;
                    }
                }
            }
            META_SCALEVIEWPORTEXT => {
                if let (Some(yd), Some(yn), Some(xd), Some(xn)) =
                    (r_i16(rec, 6), r_i16(rec, 8), r_i16(rec, 10), r_i16(rec, 12))
                {
                    if xn != 0 && xd != 0 && yn != 0 && yd != 0 {
                        dc.vp_ext[0] *= f64::from(xn) / f64::from(xd);
                        dc.vp_ext[1] *= f64::from(yn) / f64::from(yd);
                        dc.has_vp_ext = true;
                    }
                }
            }
            META_CREATEPENINDIRECT => {
                if rec.len() >= 16 {
                    let style = r_u16(rec, 6).unwrap_or(0);
                    let col = r_u32(rec, 12).unwrap_or(0);
                    alloc_wmf_slot(
                        &mut slots,
                        GdiObject::Pen(GdiPen {
                            null: (style & 0x0F) == PS_NULL,
                            rgba: colorref_to_rgba(col),
                        }),
                    );
                }
            }
            META_CREATEBRUSHINDIRECT => {
                if rec.len() >= 12 {
                    let style = r_u16(rec, 6).unwrap_or(0);
                    let col = r_u32(rec, 8).unwrap_or(0x00FF_FFFF);
                    alloc_wmf_slot(
                        &mut slots,
                        GdiObject::Brush(GdiBrush {
                            null: style == BS_NULL,
                            rgba: colorref_to_rgba(col),
                        }),
                    );
                }
            }
            META_CREATEFONTINDIRECT => {
                if rec.len() >= 24 {
                    let height = i32::from(r_i16(rec, 6).unwrap_or(-12));
                    let escapement = i32::from(r_i16(rec, 10).unwrap_or(0));
                    let weight = r_i16(rec, 14).unwrap_or(400);
                    let italic = rec.get(16).copied().unwrap_or(0) != 0;
                    let charset = rec.get(19).copied().unwrap_or(1);
                    let face_raw = rec.get(24..rec.len().min(56)).unwrap_or(&[]);
                    let nul = face_raw
                        .iter()
                        .position(|&b| b == 0)
                        .unwrap_or(face_raw.len());
                    let face = decode_gdi_ansi_text(&face_raw[..nul], charset);
                    alloc_wmf_slot(
                        &mut slots,
                        GdiObject::Font(GdiFont {
                            height,
                            escapement,
                            bold: weight >= 600,
                            italic,
                            charset,
                            face_name: if face.trim().is_empty() {
                                "sans-serif".to_string()
                            } else {
                                face
                            },
                        }),
                    );
                }
            }
            META_SELECTOBJECT => {
                if let Some(idx) = r_u16(rec, 6) {
                    if let Some(Some(obj)) = slots.get(usize::from(idx)) {
                        match obj {
                            GdiObject::Pen(p) => dc.pen = p.clone(),
                            GdiObject::Brush(b) => dc.brush = b.clone(),
                            GdiObject::Font(f) => dc.font = f.clone(),
                        }
                    }
                }
            }
            META_DELETEOBJECT => {
                if let Some(idx) = r_u16(rec, 6) {
                    if let Some(slot) = slots.get_mut(usize::from(idx)) {
                        *slot = None;
                    }
                }
            }
            META_SETTEXTCOLOR => {
                if let Some(col) = r_u32(rec, 6) {
                    dc.text_rgba = colorref_to_rgba(col);
                }
            }
            META_SETBKCOLOR => {
                if let Some(col) = r_u32(rec, 6) {
                    dc.bk_rgba = colorref_to_rgba(col);
                }
            }
            META_SETBKMODE => {
                if let Some(m) = r_u16(rec, 6) {
                    dc.bk_opaque = m == 2;
                }
            }
            META_SETTEXTALIGN => {
                if let Some(a) = r_u16(rec, 6) {
                    dc.text_align = u32::from(a);
                }
            }
            META_SETPOLYFILLMODE => {}
            META_MOVETO => {
                if let (Some(y), Some(x)) = (r_i16(rec, 6), r_i16(rec, 8)) {
                    dc.cur_pos = [f64::from(x), f64::from(y)];
                }
            }
            META_LINETO => {
                if let (Some(y), Some(x)) = (r_i16(rec, 6), r_i16(rec, 8)) {
                    let p0 = dc.map_pt(dc.cur_pos);
                    let next = [f64::from(x), f64::from(y)];
                    let p1 = dc.map_pt(next);
                    dc.cur_pos = next;
                    if !dc.pen.null {
                        out.push_stroke(MetaStroke {
                            points: vec![p0, p1],
                            rgba: dc.pen.rgba,
                            closed: false,
                        });
                    }
                }
            }
            META_POLYLINE | META_POLYGON => {
                let count = usize::from(r_u16(rec, 6).unwrap_or(0)).min(65_536);
                let mut pts = Vec::with_capacity(count.min(256));
                for i in 0..count {
                    let off = 8 + i * 4;
                    let (Some(x), Some(y)) = (r_i16(rec, off), r_i16(rec, off + 2)) else {
                        break;
                    };
                    pts.push(dc.map_pt([f64::from(x), f64::from(y)]));
                }
                let is_poly = func == META_POLYGON;
                if is_poly && pts.len() >= 3 && !dc.brush.null {
                    out.push_polygon(MetaPolygon {
                        points: pts.clone(),
                        rgba: dc.brush.rgba,
                    });
                }
                if pts.len() >= if is_poly { 3 } else { 2 } && !dc.pen.null {
                    out.push_stroke(MetaStroke {
                        points: pts,
                        rgba: dc.pen.rgba,
                        closed: is_poly,
                    });
                }
            }
            META_POLYPOLYGON => {
                let num_polys = usize::from(r_u16(rec, 6).unwrap_or(0)).min(4_096);
                let mut counts = Vec::with_capacity(num_polys);
                for i in 0..num_polys {
                    counts.push(usize::from(r_u16(rec, 8 + i * 2).unwrap_or(0)));
                }
                let mut p_off = 8 + num_polys * 2;
                for cnt in counts {
                    let mut pts = Vec::with_capacity(cnt.min(256));
                    for _ in 0..cnt {
                        let (Some(x), Some(y)) = (r_i16(rec, p_off), r_i16(rec, p_off + 2)) else {
                            break;
                        };
                        p_off += 4;
                        pts.push(dc.map_pt([f64::from(x), f64::from(y)]));
                    }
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
            META_RECTANGLE | META_ROUNDRECT => {
                // Parameter order in WMF: [RoundRect: ell_h, ell_w], bottom, right, top, left
                let base = if func == META_ROUNDRECT { 10 } else { 6 };
                if let (Some(b), Some(r), Some(t), Some(l)) = (
                    r_i16(rec, base),
                    r_i16(rec, base + 2),
                    r_i16(rec, base + 4),
                    r_i16(rec, base + 6),
                ) {
                    let quad = vec![
                        dc.map_pt([f64::from(l), f64::from(t)]),
                        dc.map_pt([f64::from(r), f64::from(t)]),
                        dc.map_pt([f64::from(r), f64::from(b)]),
                        dc.map_pt([f64::from(l), f64::from(b)]),
                    ];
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
            META_ELLIPSE => {
                if let (Some(b), Some(r), Some(t), Some(l)) =
                    (r_i16(rec, 6), r_i16(rec, 8), r_i16(rec, 10), r_i16(rec, 12))
                {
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
            META_ARC | META_PIE | META_CHORD => {
                if rec.len() >= 22 {
                    let ey = f64::from(r_i16(rec, 6).unwrap_or(0));
                    let ex = f64::from(r_i16(rec, 8).unwrap_or(0));
                    let sy = f64::from(r_i16(rec, 10).unwrap_or(0));
                    let sx = f64::from(r_i16(rec, 12).unwrap_or(0));
                    let b = f64::from(r_i16(rec, 14).unwrap_or(0));
                    let r = f64::from(r_i16(rec, 16).unwrap_or(0));
                    let t = f64::from(r_i16(rec, 18).unwrap_or(0));
                    let l = f64::from(r_i16(rec, 20).unwrap_or(0));
                    let mut pts: Vec<[f64; 2]> =
                        tessellate_arc_points(l, t, r, b, sx, sy, ex, ey, 24)
                            .into_iter()
                            .map(|p| dc.map_pt(p))
                            .collect();
                    if func == META_PIE && pts.len() >= 2 {
                        pts.push(dc.map_pt([(l + r) * 0.5, (t + b) * 0.5]));
                    }
                    let closed = func != META_ARC;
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
            META_PATBLT => {
                if rec.len() >= 18 {
                    let rop = r_u32(rec, 6).unwrap_or(0);
                    let h = f64::from(r_i16(rec, 10).unwrap_or(0));
                    let w = f64::from(r_i16(rec, 12).unwrap_or(0));
                    let y = f64::from(r_i16(rec, 14).unwrap_or(0));
                    let x = f64::from(r_i16(rec, 16).unwrap_or(0));
                    if rop == ROP_PATCOPY && !dc.brush.null && w.abs() > 0.0 && h.abs() > 0.0 {
                        out.push_polygon(MetaPolygon {
                            points: vec![
                                dc.map_pt([x, y]),
                                dc.map_pt([x + w, y]),
                                dc.map_pt([x + w, y + h]),
                                dc.map_pt([x, y + h]),
                            ],
                            rgba: dc.brush.rgba,
                        });
                    }
                }
            }
            META_TEXTOUT => {
                if rec.len() >= 12 {
                    let str_len = usize::from(r_u16(rec, 6).unwrap_or(0));
                    let padded = str_len + (str_len & 1);
                    if let (Some(s_bytes), Some(y), Some(x)) = (
                        rec.get(8..8 + str_len),
                        r_i16(rec, 8 + padded),
                        r_i16(rec, 10 + padded),
                    ) {
                        let text = decode_gdi_ansi_text(s_bytes, dc.font.charset);
                        if !text.trim().is_empty() {
                            out.push_text(MetaText {
                                anchor_dev: dc.map_pt([f64::from(x), f64::from(y)]),
                                font_height_dev: dc.effective_font_height_dev(),
                                dx_width_dev: None,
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
                }
            }
            META_EXTTEXTOUT => {
                if rec.len() >= 14 {
                    let y = f64::from(r_i16(rec, 6).unwrap_or(0));
                    let x = f64::from(r_i16(rec, 8).unwrap_or(0));
                    let str_len = usize::try_from(r_i16(rec, 10).unwrap_or(0)).unwrap_or(0);
                    let fw_opts = r_u16(rec, 12).unwrap_or(0);
                    let has_rect = (fw_opts & (ETO_OPAQUE | ETO_CLIPPED)) != 0;
                    let str_off: usize = if has_rect { 22 } else { 14 };
                    if (fw_opts & ETO_OPAQUE) != 0 && dc.bk_opaque && rec.len() >= 22 {
                        let rl = f64::from(r_i16(rec, 14).unwrap_or(0));
                        let rt = f64::from(r_i16(rec, 16).unwrap_or(0));
                        let rr = f64::from(r_i16(rec, 18).unwrap_or(0));
                        let rb = f64::from(r_i16(rec, 20).unwrap_or(0));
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
                    if let Some(s_bytes) = rec.get(str_off..str_off.saturating_add(str_len)) {
                        let text = decode_gdi_ansi_text(s_bytes, dc.font.charset);
                        if !text.trim().is_empty() {
                            let padded = str_len + (str_len & 1);
                            let dx_off = str_off + padded;
                            let dx_total = if dx_off + str_len * 2 <= rec.len() && str_len > 0 {
                                let mut sum = 0.0f64;
                                for i in 0..str_len {
                                    sum += f64::from(r_i16(rec, dx_off + i * 2).unwrap_or(0));
                                }
                                (sum > 0.0).then_some(sum * dc.scale_x().abs())
                            } else {
                                None
                            };
                            out.push_text(MetaText {
                                anchor_dev: dc.map_pt([x, y]),
                                font_height_dev: dc.effective_font_height_dev(),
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
                }
            }
            META_DIBSTRETCHBLT | META_STRETCHDIB => {
                let (dest_off, dib_off) = if func == META_STRETCHDIB {
                    // 6..10: rop, 10..12: colorUsage, 12..14: srcH, 14..16: srcW, 16..18: ySrc, 18..20: xSrc,
                    // 20..22: destH, 22..24: destW, 24..26: yDest, 26..28: xDest, 28..: DIB
                    (20usize, 28usize)
                } else {
                    // 6..10: rop, 10..12: srcH, 12..14: srcW, 14..16: ySrc, 16..18: xSrc,
                    // 18..20: destH, 20..22: destW, 22..24: yDest, 24..26: xDest, 26..: DIB
                    (18usize, 26usize)
                };
                if rec.len() > dib_off + 12 {
                    let dh = f64::from(r_i16(rec, dest_off).unwrap_or(0));
                    let dw = f64::from(r_i16(rec, dest_off + 2).unwrap_or(0));
                    let dy = f64::from(r_i16(rec, dest_off + 4).unwrap_or(0));
                    let dx = f64::from(r_i16(rec, dest_off + 6).unwrap_or(0));
                    if let Some(raster) = dib::dib_to_bmp(&rec[dib_off..]) {
                        let p0 = dc.map_pt([dx, dy]);
                        let p2 = dc.map_pt([dx + dw, dy + dh]);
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
            _ => {}
        }
    }

    // Prefer logical `win_bounds` over Aldus twip `aldus_bounds` when `META_SETWINDOWEXT`
    // was emitted without `META_SETVIEWPORTEXT`, avoiding ~4x twips-vs-logical shrinkage.
    if (win_bounds.is_some() && !dc.has_vp_ext) || out.header_bounds.is_none() {
        out.header_bounds = win_bounds;
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn update_win_bounds(dc: &GdiDcState, win_bounds: &mut Option<[f64; 4]>) {
    if dc.win_ext[0].abs() > 1.0e-6 && dc.win_ext[1].abs() > 1.0e-6 {
        let p0 = dc.map_pt(dc.win_org);
        let p1 = dc.map_pt([dc.win_org[0] + dc.win_ext[0], dc.win_org[1] + dc.win_ext[1]]);
        *win_bounds = Some([
            p0[0].min(p1[0]),
            p0[1].min(p1[1]),
            p0[0].max(p1[0]),
            p0[1].max(p1[1]),
        ]);
    }
}

#[cfg(test)]
pub(crate) fn build_test_aldus_wmf_table() -> Vec<u8> {
    let mut recs: Vec<Vec<u8>> = Vec::new();
    let push_wmf = |recs: &mut Vec<Vec<u8>>, func: u16, words: &[u16]| {
        let size_words = (3 + words.len()) as u32;
        let mut r = Vec::with_capacity(size_words as usize * 2);
        r.extend_from_slice(&size_words.to_le_bytes());
        r.extend_from_slice(&func.to_le_bytes());
        for &w in words {
            r.extend_from_slice(&w.to_le_bytes());
        }
        recs.push(r);
    };

    // WindowOrg (0,0), WindowExt (400, 200)
    push_wmf(&mut recs, META_SETWINDOWORG, &[0, 0]);
    push_wmf(&mut recs, META_SETWINDOWEXT, &[200, 400]);

    // Brush 0: light blue #E0F0FF (COLORREF 0x00FFF0E0)
    push_wmf(&mut recs, META_CREATEBRUSHINDIRECT, &[0, 0xF0E0, 0x00FF, 0]);
    push_wmf(&mut recs, META_SELECTOBJECT, &[0]);

    // Pen 1: black solid pen
    push_wmf(&mut recs, META_CREATEPENINDIRECT, &[0, 1, 0, 0, 0]);
    push_wmf(&mut recs, META_SELECTOBJECT, &[1]);

    // Rectangle (left=0, top=0, right=400, bottom=60) -> WMF order: b, r, t, l
    push_wmf(&mut recs, META_RECTANGLE, &[60, 400, 0, 0]);

    // Font 2: GBK charset 134, height -18
    let mut f_words = vec![0u16; 12];
    f_words[0] = (-18i16) as u16;
    f_words[4] = 400u16;
    f_words[6] = 134u16 << 8; // byte 19 (offset 13 in params -> high byte of word 6)
    push_wmf(&mut recs, META_CREATEFONTINDIRECT, &f_words);
    push_wmf(&mut recs, META_SELECTOBJECT, &[2]);
    push_wmf(&mut recs, META_SETTEXTCOLOR, &[0, 0]);

    // META_TEXTOUT with GBK bytes for "门窗表"
    let (gbk_bytes, _, _) = encoding_rs::GBK.encode("门窗表");
    let mut t_words = vec![gbk_bytes.len() as u16];
    let mut padded = gbk_bytes.into_owned();
    if padded.len() % 2 == 1 {
        padded.push(0);
    }
    for pair in padded.as_chunks::<2>().0 {
        t_words.push(u16::from_le_bytes(*pair));
    }
    t_words.push(20u16); // y
    t_words.push(16u16); // x
    push_wmf(&mut recs, META_TEXTOUT, &t_words);

    // EOF
    push_wmf(&mut recs, META_EOF, &[]);

    let body_bytes: usize = recs.iter().map(Vec::len).sum();
    let total_words = (18 + body_bytes) / 2;
    let max_rec_words = recs.iter().map(|r| r.len() / 2).max().unwrap_or(3) as u32;

    // 22-byte Aldus Placeable header
    let mut out = Vec::with_capacity(22 + 18 + body_bytes);
    out.extend_from_slice(&0x9AC6_CDD7u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // hmf
    out.extend_from_slice(&0i16.to_le_bytes()); // left
    out.extend_from_slice(&0i16.to_le_bytes()); // top
    out.extend_from_slice(&400i16.to_le_bytes()); // right
    out.extend_from_slice(&200i16.to_le_bytes()); // bottom
    out.extend_from_slice(&96u16.to_le_bytes()); // inch
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved
    out.extend_from_slice(&0u16.to_le_bytes()); // checksum

    // 18-byte META_HEADER
    out.extend_from_slice(&1u16.to_le_bytes()); // memory metafile
    out.extend_from_slice(&9u16.to_le_bytes()); // header size in words
    out.extend_from_slice(&0x0300u16.to_le_bytes());
    out.extend_from_slice(&(total_words as u32).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes()); // numObjects
    out.extend_from_slice(&max_rec_words.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    for r in recs {
        out.extend_from_slice(&r);
    }
    out
}

#[cfg(test)]
pub(crate) fn build_test_wmfc_wrapped_emf(emf: &[u8]) -> Vec<u8> {
    // Splits `emf` across 3 sequential [MS-WMF] 2.3.6.14 META_ESCAPE_ENHANCED_METAFILE ("WMFC")
    // records with CurrentRecordSize at offset 32 and TOTAL EnhancedMetafileDataSize at offset 40.
    let c1 = emf.len() / 3;
    let c2 = (emf.len() * 2) / 3;
    let chunks = [&emf[..c1], &emf[c1..c2], &emf[c2..]];
    let mut recs: Vec<Vec<u8>> = Vec::new();
    let mut consumed = 0usize;
    for chunk in chunks {
        consumed += chunk.len();
        let remaining = emf.len().saturating_sub(consumed);
        let padded_chunk = chunk.len() + (chunk.len() & 1);
        let rec_bytes = 44 + padded_chunk;
        let mut r = vec![0u8; rec_bytes];
        r[0..4].copy_from_slice(&((rec_bytes / 2) as u32).to_le_bytes());
        r[4..6].copy_from_slice(&META_ESCAPE.to_le_bytes());
        r[6..8].copy_from_slice(&ESCAPE_MFCOMMENT.to_le_bytes());
        r[8..10].copy_from_slice(&((34 + chunk.len()) as u16).to_le_bytes());
        r[10..14].copy_from_slice(&WMFC_SIGNATURE.to_le_bytes());
        r[14..18].copy_from_slice(&1u32.to_le_bytes());
        r[18..22].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        r[28..32].copy_from_slice(&(chunks.len() as u32).to_le_bytes());
        r[32..36].copy_from_slice(&(chunk.len() as u32).to_le_bytes()); // CurrentRecordSize
        r[36..40].copy_from_slice(&(remaining as u32).to_le_bytes()); // RemainingBytes
        r[40..44].copy_from_slice(&(emf.len() as u32).to_le_bytes()); // EnhancedMetafileDataSize (TOTAL)
        r[44..44 + chunk.len()].copy_from_slice(chunk);
        recs.push(r);
    }
    recs.push(vec![3, 0, 0, 0, 0, 0]); // META_EOF

    let body_bytes: usize = recs.iter().map(Vec::len).sum();
    let total_words = (18 + body_bytes) / 2;
    let mut out = Vec::with_capacity(18 + body_bytes);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&9u16.to_le_bytes());
    out.extend_from_slice(&0x0300u16.to_le_bytes());
    out.extend_from_slice(&(total_words as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(total_words as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    for r in recs {
        out.extend_from_slice(&r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ole::emf::build_test_emf_table;

    #[test]
    fn aldus_wmf_table_decodes_rect_and_gbk_text() {
        let wmf = build_test_aldus_wmf_table();
        let decoded = decode_wmf(&wmf).expect("Aldus WMF table must decode");
        assert_eq!(decoded.header_bounds, Some([0.0, 0.0, 400.0, 200.0]));
        assert_eq!(decoded.polygons.len(), 1);
        assert_eq!(decoded.polygons[0].rgba, [0xE0, 0xF0, 0xFF, 255]);
        assert!(decoded.texts.iter().any(|t| t.text == "门窗表"));
    }

    #[test]
    fn wmfc_multi_chunk_reassembles_embedded_emf_seamlessly() {
        let emf = build_test_emf_table();
        let wrapped = build_test_wmfc_wrapped_emf(&emf);
        let reassembled = extract_wmfc_embedded_emf(&wrapped).expect("WMFC must reassemble EMF");
        assert_eq!(reassembled, emf);

        let decoded = decode_wmf(&wrapped).expect("WMFC-wrapped EMF must decode via EMF VM");
        assert!(decoded.texts.iter().any(|t| t.text == "设备清单"));
        assert!(decoded.texts.iter().any(|t| t.text == "R27_EMF_OK"));
    }
}
