//! Parameterized 2D schedule table (`Sheet`) bitstream decoder and layout engine.
//!
//! Decodes multi-version schedule tables (`ver 1..=5`), strictly scoping sub-structure
//! cipher cursors to an empty stamp (`""`) while scoping the top-level table cursor to
//! `header.stamp`, stacking rows upward (`r = 0` bottom .. `r = n_rows - 1` top), breaking
//! internal grid lines across merged spans, applying 3-tier attribute inheritance
//! (`Cell -> Col -> Default`), and expanding embedded `^B{BLOCK=...}` cell symbol blocks.

use crate::aec::arch::{validate_aec_dim, validate_aec_pt3};
use crate::aec::bitstream::{AecBitStreamReader, AecError};
use crate::aec::cipher::{AecCipherCursor, AecEntityHeader};
use crate::ir::{
    CadBlock, CadColor, CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchDefLine,
    CadHatchLoop, CadPolylineVertex,
};
use crate::shx::{build_xcad_simplex_shx, ShxFont};
use crate::text_codes::{
    decode_single_line_text_for_font, is_cjk_char, is_engineering_rebar_font,
    is_truetype_font_style, REBAR_ALT_PUA_BASE, REBAR_PUA_BASE, STEEL_SECTION_ALT_PUA_BASE,
    STEEL_SECTION_PUA_BASE,
};
use std::collections::BTreeMap;
use std::sync::OnceLock;

const MAX_SHEET_COLS: usize = 256;
const MAX_SHEET_ROWS: usize = 2_048;
const MAX_SHEET_CELLS: usize = 32_768;
const MAX_SHEET_MERGES: usize = 4_096;
const MAX_SHEET_EXPANDED_ENTITIES: usize = 200_000;
const MAX_SHEET_TOTAL_VERTICES: usize = 1_000_000;
const MAX_SHEET_TOTAL_TEXT_BYTES: usize = 4 * 1024 * 1024;
const MAX_SHEET_BLOCK_DEPTH: usize = 16;
const MAX_SHEET_MINSERT_INSTANCES: usize = 256;
const MAX_SHEET_TOTAL_BLOCK_VISITS: usize = 16_384;

#[inline]
fn push_bounded(out: &mut Vec<CadEntity>, ent: CadEntity) -> Result<(), AecError> {
    if out.len() >= MAX_SHEET_EXPANDED_ENTITIES {
        return Err(AecError::InvalidPayload(
            "schedule table expanded entity count exceeds safety cap",
        ));
    }
    out.push(ent);
    Ok(())
}

#[inline]
fn reserve_vertices(total_vertices: &mut usize, count: usize) -> Result<(), AecError> {
    let next = total_vertices.saturating_add(count);
    if next > MAX_SHEET_TOTAL_VERTICES {
        return Err(AecError::InvalidPayload(
            "schedule table expanded vertex count exceeds safety cap",
        ));
    }
    *total_vertices = next;
    Ok(())
}

#[inline]
fn reserve_text_bytes(total_text_bytes: &mut usize, bytes: usize) -> Result<(), AecError> {
    let next = total_text_bytes.saturating_add(bytes);
    if next > MAX_SHEET_TOTAL_TEXT_BYTES {
        return Err(AecError::InvalidPayload(
            "schedule table expanded text byte count exceeds safety cap",
        ));
    }
    *total_text_bytes = next;
    Ok(())
}

#[inline]
fn is_layer_hidden(doc: &CadDocument, layer_name: &str) -> bool {
    doc.layers
        .iter()
        .find(|lyr| lyr.name.eq_ignore_ascii_case(layer_name))
        .is_some_and(|lyr| !lyr.visible || lyr.frozen)
}

#[derive(Clone, Debug, Default)]
struct SheetCellAttr {
    style_id: Option<u64>,
    text_color: Option<u16>,
    align_code: Option<u8>,
    margin_ratio: Option<f64>,
    text_h: Option<f64>,
    _wrap_mode: Option<u8>,
}

#[derive(Clone, Debug, Default)]
struct SheetLineStyle {
    mode: u8,
    color: Option<u16>,
    _ltype_id: u64,
    pline_w: f64,
}

impl SheetLineStyle {
    #[inline]
    fn is_hidden(&self) -> bool {
        self.mode >= 2
    }
}

#[derive(Clone, Debug)]
struct SheetCol {
    attr: SheetCellAttr,
    line_style: SheetLineStyle,
    _col_flags: u8,
    col_width: f64,
}

#[derive(Clone, Debug)]
struct SheetRow {
    line_style: SheetLineStyle,
    row_type: u8,
    row_h: f64,
    _extra: u8,
}

#[derive(Clone, Debug, Default)]
struct SheetCell {
    merge_idx_1based: u16,
    attr: SheetCellAttr,
    cell_text: String,
    block_or_field_id: u64,
}

#[derive(Clone, Debug)]
struct SheetMerge {
    cell: SheetCell,
    r0: i16,
    c0: i16,
    r1: i16,
    c1: i16,
}

#[derive(Clone, Debug)]
struct SheetTitleHeader {
    row: SheetRow,
    cell: SheetCell,
    show_title: u8,
}

#[derive(Clone, Copy, Debug)]
struct ResolvedCellStyle {
    style_id: u64,
    text_color: Option<u16>,
    align_code: u8,
    margin_ratio: f64,
    text_h_paper: f64,
}

fn read_cell_attr(raw: &mut AecBitStreamReader<'_>) -> Result<SheetCellAttr, AecError> {
    let ver = raw.read_rc()?;
    if ver > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 3, "")?;
    let mask = cur.read_u8(raw)?;
    if (mask & 0x01) != 0 {
        let _ = cur.read_u8(raw)?;
    }
    if (mask & 0x02) != 0 {
        let _ = cur.read_u8(raw)?;
    }
    let style_id = if (mask & 0x04) != 0 {
        Some(raw.pop_handle())
    } else {
        None
    };
    let text_color = if (mask & 0x08) != 0 {
        Some(cur.read_u16(raw)?)
    } else {
        None
    };
    let align_code = if (mask & 0x10) != 0 {
        Some(cur.read_u8(raw)?)
    } else {
        None
    };
    let margin_ratio = if (mask & 0x20) != 0 {
        Some(cur.read_f64(raw)?)
    } else {
        None
    };
    let text_h = if (mask & 0x40) != 0 {
        Some(cur.read_f64(raw)?)
    } else {
        None
    };
    let wrap_mode = if ver > 1 {
        Some(cur.read_u8(raw)?)
    } else {
        None
    };
    Ok(SheetCellAttr {
        style_id,
        text_color,
        align_code,
        margin_ratio,
        text_h,
        _wrap_mode: wrap_mode,
    })
}

fn read_line_style(raw: &mut AecBitStreamReader<'_>) -> Result<SheetLineStyle, AecError> {
    let ver = raw.read_rc()?;
    if ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 2, "")?;
    let mode = cur.read_u8(raw)?;
    if mode == 1 {
        let color = cur.read_u16(raw)?;
        let ltype_id = raw.pop_handle();
        let pline_w = cur.read_f64(raw)?;
        Ok(SheetLineStyle {
            mode,
            color: Some(color),
            _ltype_id: ltype_id,
            pline_w,
        })
    } else {
        Ok(SheetLineStyle {
            mode,
            color: None,
            _ltype_id: 0,
            pline_w: 0.0,
        })
    }
}

fn read_col(raw: &mut AecBitStreamReader<'_>) -> Result<SheetCol, AecError> {
    let ver = raw.read_rc()?;
    if ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 2, "")?;
    let attr = read_cell_attr(raw)?;
    let line_style = read_line_style(raw)?;
    let col_flags = cur.read_u8(raw)?;
    let col_width = cur.read_f64(raw)?;
    Ok(SheetCol {
        attr,
        line_style,
        _col_flags: col_flags,
        col_width,
    })
}

fn read_row(raw: &mut AecBitStreamReader<'_>) -> Result<SheetRow, AecError> {
    let ver = raw.read_rc()?;
    if ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    // Order critical: read LineStyle BEFORE Row's sub_ver cipher cursor!
    let line_style = read_line_style(raw)?;
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 2, "")?;
    let row_type = cur.read_u8(raw)?;
    let row_h = cur.read_f64(raw)?;
    let extra = cur.read_u8(raw)?;
    Ok(SheetRow {
        line_style,
        row_type,
        row_h,
        _extra: extra,
    })
}

fn read_cell(raw: &mut AecBitStreamReader<'_>, is_top_grid: bool) -> Result<SheetCell, AecError> {
    let ver = raw.read_rc()?;
    if ver > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 3, "")?;
    let merge_idx_1based = cur.read_u16(raw)?;
    let (attr, cell_text) = if is_top_grid && merge_idx_1based != 0 {
        (SheetCellAttr::default(), String::new())
    } else {
        let attr = read_cell_attr(raw)?;
        let text = raw.read_string()?;
        (attr, text)
    };
    let block_or_field_id = if ver > 1 { raw.pop_handle() } else { 0 };
    Ok(SheetCell {
        merge_idx_1based,
        attr,
        cell_text,
        block_or_field_id,
    })
}

fn read_merge(raw: &mut AecBitStreamReader<'_>) -> Result<SheetMerge, AecError> {
    let cell = read_cell(raw, false)?;
    let ver = raw.read_rc()?;
    if ver > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 3, "")?;
    let (r0, c0, r1, c1) = if ver < 2 {
        (
            i16::from(cur.read_u8(raw)?),
            i16::from(cur.read_u8(raw)?),
            i16::from(cur.read_u8(raw)?),
            i16::from(cur.read_u8(raw)?),
        )
    } else {
        (
            cur.read_i16(raw)?,
            cur.read_i16(raw)?,
            cur.read_i16(raw)?,
            cur.read_i16(raw)?,
        )
    };
    Ok(SheetMerge {
        cell,
        r0,
        c0,
        r1,
        c1,
    })
}

fn read_title_header(raw: &mut AecBitStreamReader<'_>) -> Result<SheetTitleHeader, AecError> {
    let row = read_row(raw)?;
    let cell = read_cell(raw, false)?;
    let ver = raw.read_rc()?;
    if ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 2, "")?;
    let show_title = cur.read_u8(raw)?;
    Ok(SheetTitleHeader {
        row,
        cell,
        show_title,
    })
}

fn resolve_cell_style(
    cell: &SheetCellAttr,
    col: Option<&SheetCellAttr>,
    default_attr: &SheetCellAttr,
) -> ResolvedCellStyle {
    let pick_handle = |a: Option<u64>| a.filter(|&h| h != 0);
    let style_id = pick_handle(cell.style_id)
        .or_else(|| col.and_then(|c| pick_handle(c.style_id)))
        .or_else(|| pick_handle(default_attr.style_id))
        .unwrap_or(0);
    let text_color = cell
        .text_color
        .or_else(|| col.and_then(|c| c.text_color))
        .or(default_attr.text_color);
    let align_code = cell
        .align_code
        .or_else(|| col.and_then(|c| c.align_code))
        .or(default_attr.align_code)
        .unwrap_or(5);
    let margin_ratio = cell
        .margin_ratio
        .or_else(|| col.and_then(|c| c.margin_ratio))
        .or(default_attr.margin_ratio)
        .unwrap_or(0.15);
    let text_h_paper = cell
        .text_h
        .or_else(|| col.and_then(|c| c.text_h))
        .or(default_attr.text_h)
        .unwrap_or(3.5);
    ResolvedCellStyle {
        style_id,
        text_color,
        align_code,
        margin_ratio,
        text_h_paper,
    }
}

fn effective_line_style<'a>(
    override_style: &'a SheetLineStyle,
    fallback_style: &'a SheetLineStyle,
) -> &'a SheetLineStyle {
    // Mode 0 (default) and mode 2 on a row/col record inherit the table-level inner grid style;
    // a grid line is hidden only when the resolved table-level style itself has mode 2.
    if override_style.mode == 0 || override_style.mode == 2 {
        fallback_style
    } else {
        override_style
    }
}

fn apply_line_style_common(base: &CadEntityCommon, style: &SheetLineStyle) -> CadEntityCommon {
    let mut c = base.clone();
    if let Some(aci) = style.color {
        if (1..=255).contains(&aci) {
            c.color = CadColor::Aci(aci as u8);
        }
    }
    c
}

fn emit_styled_segment(
    out: &mut Vec<CadEntity>,
    base_common: &CadEntityCommon,
    style: &SheetLineStyle,
    p0: [f64; 2],
    p1: [f64; 2],
    z: f64,
    scale: f64,
) -> Result<(), AecError> {
    if (p1[0] - p0[0]).hypot(p1[1] - p0[1]) <= 1.0e-6 {
        return Ok(());
    }
    let common = apply_line_style_common(base_common, style);
    let width = if style.pline_w.is_finite() && style.pline_w > 1.0e-4 {
        if style.pline_w < 50.0 {
            style.pline_w * scale
        } else {
            style.pline_w
        }
    } else {
        0.0
    };
    if width > 1.0e-4 {
        push_bounded(
            out,
            CadEntity {
                common,
                kind: CadEntityKind::LwPolyline {
                    closed: false,
                    plinegen: false,
                    elevation: z,
                    const_width: width,
                    vertices: vec![
                        CadPolylineVertex {
                            x: p0[0],
                            y: p0[1],
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: p1[0],
                            y: p1[1],
                            bulge: 0.0,
                        },
                    ],
                },
            },
        )
    } else {
        push_bounded(
            out,
            CadEntity {
                common,
                kind: CadEntityKind::Line {
                    start: [p0[0], p0[1], z],
                    end: [p1[0], p1[1], z],
                },
            },
        )
    }
}

struct TableTransform {
    origin_bl: [f64; 2],
    u_vec: [f64; 2],
    v_vec: [f64; 2],
    rot_rad: f64,
    z: f64,
}

impl TableTransform {
    #[inline]
    fn to_world(&self, lx: f64, ly: f64) -> [f64; 2] {
        [
            self.origin_bl[0] + lx * self.u_vec[0] + ly * self.v_vec[0],
            self.origin_bl[1] + lx * self.u_vec[1] + ly * self.v_vec[1],
        ]
    }
}

/// Parses and expands a schedule table (`Sheet`) custom entity into 2D grid lines, text,
/// and embedded symbol block geometry.
pub fn parse_sheet(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<Vec<CadEntity>, AecError> {
    if common.invisible {
        return Ok(Vec::new());
    }
    let sheet_ver = raw.read_rc()?;
    if sheet_ver == 0 || sheet_ver > 5 {
        return Err(AecError::UnsupportedVersion(u16::from(sheet_ver)));
    }

    let default_cell_attr = read_cell_attr(raw)?;
    let outer_border_style = read_line_style(raw)?;
    let inner_horiz_style = read_line_style(raw)?;
    let inner_vert_style = if sheet_ver > 1 {
        read_line_style(raw)?
    } else {
        inner_horiz_style.clone()
    };
    let title_header = read_title_header(raw)?;

    // Top-level cursor is the ONLY cursor keyed with `&header.stamp`!
    let top_cur = AecCipherCursor::for_segment(raw, u16::from(sheet_ver), 5, &header.stamp)?;

    let n_cols = usize::from(if sheet_ver > 2 {
        top_cur.read_u16(raw)?
    } else {
        u16::from(top_cur.read_u8(raw)?)
    });
    if n_cols == 0 || n_cols > MAX_SHEET_COLS {
        return Err(AecError::InvalidCount(n_cols));
    }
    let mut cols = Vec::with_capacity(n_cols);
    for _ in 0..n_cols {
        cols.push(read_col(raw)?);
    }

    let n_rows = usize::from(if sheet_ver > 2 {
        top_cur.read_u16(raw)?
    } else {
        u16::from(top_cur.read_u8(raw)?)
    });
    if n_rows == 0 || n_rows > MAX_SHEET_ROWS {
        return Err(AecError::InvalidCount(n_rows));
    }
    let total_cells = n_rows
        .checked_mul(n_cols)
        .ok_or(AecError::InvalidCount(n_rows))?;
    if total_cells > MAX_SHEET_CELLS {
        return Err(AecError::InvalidCount(total_cells));
    }

    let mut rows = Vec::with_capacity(n_rows);
    for _ in 0..n_rows {
        rows.push(read_row(raw)?);
    }

    let n_merged = usize::from(top_cur.read_u16(raw)?);
    if n_merged > MAX_SHEET_MERGES {
        return Err(AecError::InvalidCount(n_merged));
    }
    let mut merges = Vec::with_capacity(n_merged);
    for _ in 0..n_merged {
        merges.push(read_merge(raw)?);
    }

    let mut cells = Vec::with_capacity(total_cells);
    for _ in 0..total_cells {
        cells.push(read_cell(raw, true)?);
    }

    let default_row_h_raw = top_cur.read_f64(raw)?;
    let corner_mode = top_cur.read_u8(raw)?;
    let mut ins_pt = top_cur.read_point3d(raw)?;
    ins_pt[2] = 0.0;
    let rot_rad = top_cur.read_f64(raw)?;
    let table_auto_mode = if sheet_ver >= 4 {
        top_cur.read_u8(raw)?
    } else {
        0
    };

    validate_aec_pt3(ins_pt)?;
    let rot = if rot_rad.is_finite() { rot_rad } else { 0.0 };
    let s = header.paper_scale();
    validate_aec_dim(s)?;

    let default_row_h = if default_row_h_raw.is_finite() && default_row_h_raw > 1.0e-6 {
        default_row_h_raw
    } else {
        8.0
    };

    let mut x_off = Vec::with_capacity(n_cols + 1);
    x_off.push(0.0);
    for col in &cols {
        let w = if col.col_width.is_finite() && col.col_width > 1.0e-6 {
            col.col_width * s
        } else {
            10.0 * s
        };
        validate_aec_dim(w)?;
        x_off.push(x_off[x_off.len() - 1] + w);
    }
    let w_grid = x_off[n_cols];

    let mut y_off = Vec::with_capacity(n_rows + 1);
    y_off.push(0.0);
    for row in &rows {
        let raw_h = if (row.row_type == 4 && table_auto_mode == 0) || row.row_h <= 0.0 {
            default_row_h
        } else {
            row.row_h
        };
        let h = raw_h * s;
        validate_aec_dim(h)?;
        y_off.push(y_off[y_off.len() - 1] + h);
    }
    let h_grid = y_off[n_rows];

    let (sr, cr) = rot.sin_cos();
    let u_vec = [cr, sr];
    let v_vec = [-sr, cr];
    let p_ins = [ins_pt[0], ins_pt[1]];

    let origin_bl = match corner_mode {
        1 => [p_ins[0] - h_grid * v_vec[0], p_ins[1] - h_grid * v_vec[1]],
        3 => [
            p_ins[0] - w_grid * u_vec[0] - h_grid * v_vec[0],
            p_ins[1] - w_grid * u_vec[1] - h_grid * v_vec[1],
        ],
        5 => [
            p_ins[0] - 0.5 * w_grid * u_vec[0] - 0.5 * h_grid * v_vec[0],
            p_ins[1] - 0.5 * w_grid * u_vec[1] - 0.5 * h_grid * v_vec[1],
        ],
        9 => [p_ins[0] - w_grid * u_vec[0], p_ins[1] - w_grid * u_vec[1]],
        _ => p_ins,
    };

    let xform = TableTransform {
        origin_bl,
        u_vec,
        v_vec,
        rot_rad: rot,
        z: 0.0,
    };

    // Normalized merge spans `(r_lo, c_lo, r_hi, c_hi)` and 2D cell ownership table.
    let mut merge_spans: Vec<Option<(usize, usize, usize, usize)>> = Vec::with_capacity(n_merged);
    let mut cell_merge_owner: Vec<Option<usize>> = vec![None; total_cells];
    for (m_idx, m) in merges.iter().enumerate() {
        let r_min = m.r0.min(m.r1);
        let r_max = m.r0.max(m.r1);
        let c_min = m.c0.min(m.c1);
        let c_max = m.c0.max(m.c1);
        if r_max < 0
            || c_max < 0
            || (r_min.max(0) as usize) >= n_rows
            || (c_min.max(0) as usize) >= n_cols
        {
            merge_spans.push(None);
            continue;
        }
        let r_lo = (r_min.max(0) as usize).min(n_rows - 1);
        let r_hi = (r_max.max(0) as usize).min(n_rows - 1);
        let c_lo = (c_min.max(0) as usize).min(n_cols - 1);
        let c_hi = (c_max.max(0) as usize).min(n_cols - 1);
        merge_spans.push(Some((r_lo, c_lo, r_hi, c_hi)));
        for r in r_lo..=r_hi {
            for c in c_lo..=c_hi {
                cell_merge_owner[r * n_cols + c] = Some(m_idx);
            }
        }
    }

    let mut out = Vec::new();
    let mut total_block_visits = 0usize;
    let mut total_vertices = 0usize;
    let mut total_text_bytes = 0usize;

    // 1. Outer border rectangle
    if !outer_border_style.is_hidden() {
        let bl = xform.to_world(0.0, 0.0);
        let br = xform.to_world(w_grid, 0.0);
        let tr = xform.to_world(w_grid, h_grid);
        let tl = xform.to_world(0.0, h_grid);
        emit_styled_segment(&mut out, common, &outer_border_style, bl, br, 0.0, s)?;
        emit_styled_segment(&mut out, common, &outer_border_style, br, tr, 0.0, s)?;
        emit_styled_segment(&mut out, common, &outer_border_style, tr, tl, 0.0, s)?;
        emit_styled_segment(&mut out, common, &outer_border_style, tl, bl, 0.0, s)?;
    }

    // 2. Internal horizontal grid lines (broken across vertical merges)
    for r in 1..n_rows {
        let style = effective_line_style(&rows[r].line_style, &inner_horiz_style);
        if style.is_hidden() {
            continue;
        }
        let ly = y_off[r];
        let mut run_start: Option<usize> = None;
        for c in 0..n_cols {
            let below = cell_merge_owner[(r - 1) * n_cols + c];
            let above = cell_merge_owner[r * n_cols + c];
            let broken = below.is_some() && below == above;
            if !broken {
                if run_start.is_none() {
                    run_start = Some(c);
                }
            } else if let Some(cs) = run_start.take() {
                let p0 = xform.to_world(x_off[cs], ly);
                let p1 = xform.to_world(x_off[c], ly);
                emit_styled_segment(&mut out, common, style, p0, p1, 0.0, s)?;
            }
        }
        if let Some(cs) = run_start {
            let p0 = xform.to_world(x_off[cs], ly);
            let p1 = xform.to_world(x_off[n_cols], ly);
            emit_styled_segment(&mut out, common, style, p0, p1, 0.0, s)?;
        }
    }

    // 3. Internal vertical grid lines (broken across horizontal merges)
    for c in 1..n_cols {
        let style = effective_line_style(&cols[c].line_style, &inner_vert_style);
        if style.is_hidden() {
            continue;
        }
        let lx = x_off[c];
        let mut run_start: Option<usize> = None;
        for r in 0..n_rows {
            let left = cell_merge_owner[r * n_cols + (c - 1)];
            let right = cell_merge_owner[r * n_cols + c];
            let broken = left.is_some() && left == right;
            if !broken {
                if run_start.is_none() {
                    run_start = Some(r);
                }
            } else if let Some(rs) = run_start.take() {
                let p0 = xform.to_world(lx, y_off[rs]);
                let p1 = xform.to_world(lx, y_off[r]);
                emit_styled_segment(&mut out, common, style, p0, p1, 0.0, s)?;
            }
        }
        if let Some(rs) = run_start {
            let p0 = xform.to_world(lx, y_off[rs]);
            let p1 = xform.to_world(lx, y_off[n_rows]);
            emit_styled_segment(&mut out, common, style, p0, p1, 0.0, s)?;
        }
    }

    // 4. Optional title header above the grid (`ly in [h_grid, h_grid + title_h]`)
    if title_header.show_title != 0 {
        let div_style = effective_line_style(&title_header.row.line_style, &inner_horiz_style);
        if !div_style.is_hidden() {
            let p0 = xform.to_world(0.0, h_grid);
            let p1 = xform.to_world(w_grid, h_grid);
            emit_styled_segment(&mut out, common, div_style, p0, p1, 0.0, s)?;
        }
        let title_h_raw = if title_header.row.row_h.is_finite() && title_header.row.row_h > 1.0e-6 {
            title_header.row.row_h
        } else {
            default_row_h
        };
        let title_h = title_h_raw * s;
        validate_aec_dim(title_h)?;
        let resolved = resolve_cell_style(&title_header.cell.attr, None, &default_cell_attr);
        emit_cell_contents(
            &mut out,
            common,
            doc,
            &xform,
            &title_header.cell,
            resolved,
            [0.0, h_grid, w_grid, h_grid + title_h],
            s,
            &mut total_block_visits,
            &mut total_vertices,
            &mut total_text_bytes,
        )?;
    }

    // 5. Render non-merged grid cells
    for r in 0..n_rows {
        for c in 0..n_cols {
            let idx = r * n_cols + c;
            if cell_merge_owner[idx].is_some() || cells[idx].merge_idx_1based != 0 {
                continue;
            }
            let resolved =
                resolve_cell_style(&cells[idx].attr, Some(&cols[c].attr), &default_cell_attr);
            emit_cell_contents(
                &mut out,
                common,
                doc,
                &xform,
                &cells[idx],
                resolved,
                [x_off[c], y_off[r], x_off[c + 1], y_off[r + 1]],
                s,
                &mut total_block_visits,
                &mut total_vertices,
                &mut total_text_bytes,
            )?;
        }
    }

    // 6. Render merged cells once over their full spanned box
    for (m_idx, m) in merges.iter().enumerate() {
        let Some((r_lo, c_lo, r_hi, c_hi)) = merge_spans[m_idx] else {
            continue;
        };
        let resolved = resolve_cell_style(&m.cell.attr, Some(&cols[c_lo].attr), &default_cell_attr);
        emit_cell_contents(
            &mut out,
            common,
            doc,
            &xform,
            &m.cell,
            resolved,
            [x_off[c_lo], y_off[r_lo], x_off[c_hi + 1], y_off[r_hi + 1]],
            s,
            &mut total_block_visits,
            &mut total_vertices,
            &mut total_text_bytes,
        )?;
    }

    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn emit_cell_contents(
    out: &mut Vec<CadEntity>,
    base_common: &CadEntityCommon,
    doc: &CadDocument,
    xform: &TableTransform,
    cell: &SheetCell,
    style: ResolvedCellStyle,
    cell_box: [f64; 4],
    scale: f64,
    total_block_visits: &mut usize,
    total_vertices: &mut usize,
    total_text_bytes: &mut usize,
) -> Result<(), AecError> {
    let trimmed = cell.cell_text.trim();
    if trimmed.is_empty() && cell.block_or_field_id == 0 {
        return Ok(());
    }

    // Embedded symbol block directive `^B{BLOCK=<name>;FLAG=<int>;...}{$TEXT$=<val>;...}`
    if trimmed.starts_with("^B{") {
        return emit_embedded_block_cell(
            out,
            base_common,
            doc,
            xform,
            cell,
            style,
            cell_box,
            scale,
            total_block_visits,
            total_vertices,
            total_text_bytes,
        );
    }

    if trimmed.is_empty() {
        return Ok(());
    }

    emit_cell_text(
        out,
        base_common,
        doc,
        xform,
        trimmed,
        style,
        cell_box,
        scale,
        total_text_bytes,
    )
}

const SHEET_MIN_EXTENT_EPS: f64 = 1.0e-6;
const SHEET_BIGFONT_SPACE_NORM: f64 = 64.0 / 127.0;
const SHEET_BIGFONT_PUNCT_NORM: f64 = 80.0 / 127.0;
const SHEET_GB_NARROW_CJK_RATIO: f64 = 99.0 / 136.0;
const SHEET_MAX_OBLIQUE_DEG: f64 = 85.0;

/// Internal disjoint handle range used solely to tag handleless (`handle == 0`) `Sheet`
/// `emit_cell_text` labels for `FontHeightMode::EmHeight` without perturbing `AecText`
/// synthetic handles (`0x7FFF_...`) or exporting nonzero `ENT0.handle` values.
pub const EPHEMERAL_SHEET_EM_HANDLE_START: u64 = 0x7FFE_0000_0000_0001;
pub const EPHEMERAL_SHEET_EM_HANDLE_END: u64 = 0x7FFE_FFFF_FFFF_FFFF;

/// Returns `true` if `handle` is an internal ephemeral `Sheet` `EmHeight` marker handle
/// that the vectorizer must normalize back to `0` when emitting `ENT0`.
#[must_use]
pub const fn is_ephemeral_sheet_em_handle(handle: u64) -> bool {
    handle >= EPHEMERAL_SHEET_EM_HANDLE_START && handle <= EPHEMERAL_SHEET_EM_HANDLE_END
}

/// Compact Noto Sans SC Regular (400) per-mille horizontal advances for printable ASCII (`0x20..=0x7E`),
/// mirroring `xcad-vectorizer`'s `cjk_metrics_table::ASCII_ADVANCE_PER_MILLE` for 1:1 cell-width parity.
const SHEET_ASCII_ADVANCE_PER_MILLE: [u16; 95] = [
    220, 275, 374, 521, 521, 880, 621, 231, 299, 299, 427, 521, 231, 324, 231, 396, 521, 521, 521,
    521, 521, 521, 521, 521, 521, 521, 231, 231, 521, 521, 521, 435, 885, 574, 632, 619, 661, 562,
    518, 661, 698, 257, 503, 607, 508, 770, 696, 714, 598, 714, 589, 569, 573, 694, 532, 842, 519,
    482, 592, 299, 396, 299, 521, 550, 586, 536, 593, 492, 595, 527, 279, 530, 575, 245, 245, 499,
    254, 889, 580, 586, 595, 595, 339, 441, 334, 577, 466, 742, 434, 468, 438, 299, 243, 299, 521,
];

/// Sorted `(start_cp, end_cp, advance_per_mille)` runs mirroring `cjk_metrics_table::NON_FULLWIDTH_RUNS`.
#[rustfmt::skip]
const SHEET_NON_FULLWIDTH_RUNS: &[(u16, u16, u16)] = &[
    (0xA0, 0xA0, 220), (0xA1, 0xA1, 275), (0xA2, 0xA5, 521), (0xA6, 0xA6, 243),
    (0xA7, 0xA7, 1000), (0xA8, 0xA8, 586), (0xA9, 0xA9, 815), (0xAA, 0xAA, 368),
    (0xAB, 0xAB, 429), (0xAC, 0xAC, 521), (0xAD, 0xAD, 324), (0xAE, 0xAE, 433),
    (0xAF, 0xAF, 586), (0xB0, 0xB0, 336), (0xB1, 0xB1, 1000), (0xB2, 0xB3, 397),
    (0xB4, 0xB4, 586), (0xB5, 0xB5, 592), (0xB6, 0xB7, 1000), (0xB8, 0xB8, 586),
    (0xB9, 0xB9, 397), (0xBA, 0xBA, 395), (0xBB, 0xBB, 429), (0xBC, 0xBC, 836),
    (0xBD, 0xBD, 858), (0xBE, 0xBE, 857), (0xBF, 0xBF, 435), (0xC0, 0xC5, 574),
    (0xC6, 0xC6, 885), (0xC7, 0xC7, 619), (0xC8, 0xCB, 562), (0xCC, 0xCF, 257),
    (0xD0, 0xD0, 683), (0xD1, 0xD1, 696), (0xD2, 0xD6, 714), (0xD7, 0xD7, 1000),
    (0xD8, 0xD8, 714), (0xD9, 0xDC, 694), (0xDD, 0xDD, 482), (0xDE, 0xDE, 614),
    (0xDF, 0xDF, 586), (0xE0, 0xE5, 536), (0xE6, 0xE6, 863), (0xE7, 0xE7, 492),
    (0xE8, 0xEB, 527), (0xEC, 0xEF, 245), (0xF0, 0xF0, 586), (0xF1, 0xF1, 580),
    (0xF2, 0xF6, 586), (0xF7, 0xF7, 1000), (0xF8, 0xF8, 586), (0xF9, 0xFC, 577),
    (0xFD, 0xFD, 468), (0xFE, 0xFE, 595), (0xFF, 0xFF, 468), (0x391, 0x391, 574),
    (0x392, 0x392, 632), (0x393, 0x393, 529), (0x394, 0x394, 603), (0x395, 0x395, 562),
    (0x396, 0x396, 592), (0x397, 0x397, 698), (0x398, 0x398, 714), (0x399, 0x399, 257),
    (0x39A, 0x39A, 607), (0x39B, 0x39B, 532), (0x39C, 0x39C, 770), (0x39D, 0x39D, 696),
    (0x39E, 0x39E, 554), (0x39F, 0x39F, 714), (0x3A0, 0x3A0, 694), (0x3A1, 0x3A1, 598),
    (0x3A3, 0x3A3, 582), (0x3A4, 0x3A4, 573), (0x3A5, 0x3A5, 482), (0x3A6, 0x3A6, 757),
    (0x3A7, 0x3A7, 519), (0x3A8, 0x3A8, 724), (0x3A9, 0x3A9, 719), (0x3B1, 0x3B1, 587),
    (0x3B2, 0x3B2, 592), (0x3B3, 0x3B3, 490), (0x3B4, 0x3B4, 571), (0x3B5, 0x3B5, 474),
    (0x3B6, 0x3B6, 431), (0x3B7, 0x3B7, 577), (0x3B8, 0x3B8, 551), (0x3B9, 0x3B9, 255),
    (0x3BA, 0x3BA, 499), (0x3BB, 0x3BB, 496), (0x3BC, 0x3BC, 592), (0x3BD, 0x3BD, 479),
    (0x3BE, 0x3BE, 442), (0x3BF, 0x3BF, 573), (0x3C0, 0x3C0, 603), (0x3C1, 0x3C1, 588),
    (0x3C2, 0x3C2, 463), (0x3C3, 0x3C3, 577), (0x3C4, 0x3C4, 479), (0x3C5, 0x3C5, 542),
    (0x3C6, 0x3C6, 700), (0x3C7, 0x3C7, 490), (0x3C8, 0x3C8, 705), (0x3C9, 0x3C9, 732),
    (0x401, 0x401, 562), (0x410, 0x410, 574), (0x411, 0x411, 621), (0x412, 0x412, 632),
    (0x413, 0x413, 529), (0x414, 0x414, 675), (0x415, 0x415, 562), (0x416, 0x416, 832),
    (0x417, 0x417, 602), (0x418, 0x419, 705), (0x41A, 0x41A, 603), (0x41B, 0x41B, 670),
    (0x41C, 0x41C, 770), (0x41D, 0x41D, 698), (0x41E, 0x41E, 714), (0x41F, 0x41F, 694),
    (0x420, 0x420, 598), (0x421, 0x421, 619), (0x422, 0x422, 573), (0x423, 0x423, 532),
    (0x424, 0x424, 779), (0x425, 0x425, 519), (0x426, 0x426, 684), (0x427, 0x427, 631),
    (0x428, 0x428, 913), (0x429, 0x429, 918), (0x42A, 0x42A, 784), (0x42B, 0x42B, 832),
    (0x42C, 0x42C, 621), (0x42D, 0x42D, 619), (0x42E, 0x42E, 963), (0x42F, 0x42F, 611),
    (0x430, 0x430, 536), (0x431, 0x431, 584), (0x432, 0x432, 542), (0x433, 0x433, 434),
    (0x434, 0x434, 541), (0x435, 0x435, 527), (0x436, 0x436, 681), (0x437, 0x437, 485),
    (0x438, 0x439, 606), (0x43A, 0x43A, 508), (0x43B, 0x43B, 548), (0x43C, 0x43C, 674),
    (0x43D, 0x43D, 602), (0x43E, 0x43E, 586), (0x43F, 0x43F, 591), (0x440, 0x440, 595),
    (0x441, 0x441, 492), (0x442, 0x442, 479), (0x443, 0x443, 468), (0x444, 0x444, 770),
    (0x445, 0x445, 434), (0x446, 0x446, 576), (0x447, 0x447, 532), (0x448, 0x448, 780),
    (0x449, 0x449, 773), (0x44A, 0x44A, 632), (0x44B, 0x44B, 687), (0x44C, 0x44C, 518),
    (0x44D, 0x44D, 492), (0x44E, 0x44E, 781), (0x44F, 0x44F, 540), (0x451, 0x451, 527),
    (0x2002, 0x2002, 500), (0x2003, 0x2003, 1000), (0x2010, 0x2010, 1000), (0x2011, 0x2011, 324),
    (0x2012, 0x2013, 528), (0x2014, 0x2014, 881), (0x2015, 0x2016, 1000), (0x2018, 0x2019, 1000),
    (0x201A, 0x201A, 231), (0x201C, 0x201D, 1000), (0x201E, 0x201E, 374), (0x2020, 0x2022, 1000),
    (0x2025, 0x2027, 1000), (0x2030, 0x2030, 1000), (0x2032, 0x2032, 231), (0x2033, 0x2033, 374),
    (0x2035, 0x2035, 1000), (0x2039, 0x203A, 280), (0x203B, 0x203B, 1000), (0x203C, 0x203C, 549),
    (0x2042, 0x2042, 1000), (0x2047, 0x2047, 848), (0x2048, 0x2049, 687), (0x2051, 0x2051, 1000),
    (0x2200, 0x2200, 1000), (0x2202, 0x2203, 1000), (0x2205, 0x220B, 1000), (0x220F, 0x220F, 1000),
    (0x2211, 0x2211, 1000), (0x2212, 0x2212, 521), (0x2213, 0x2213, 1000), (0x2215, 0x2215, 1000),
    (0x221A, 0x221A, 1000), (0x221D, 0x2220, 1000), (0x2223, 0x2223, 1000), (0x2225, 0x222E, 1000),
    (0x2234, 0x2237, 1000), (0x223D, 0x223D, 1000), (0x2243, 0x2243, 1000), (0x2245, 0x2245, 1000),
    (0x2248, 0x2248, 1000), (0x224C, 0x224C, 1000), (0x2260, 0x2262, 1000), (0x2264, 0x2267, 1000),
    (0x226A, 0x226B, 1000), (0x226E, 0x226F, 1000), (0x2272, 0x2273, 1000), (0x2276, 0x2277, 1000),
    (0x2282, 0x2287, 1000), (0x228A, 0x228B, 1000), (0x2295, 0x2299, 1000), (0x22A0, 0x22A0, 1000),
    (0x22A5, 0x22A5, 1000), (0x22BF, 0x22BF, 1000), (0x22DA, 0x22DB, 1000), (0x22EF, 0x22EF, 1000),
    (0x2460, 0x24FF, 1000), (0x25A0, 0x25AB, 1000), (0x25B1, 0x25B3, 1000), (0x25B6, 0x25B7, 1000),
    (0x25BC, 0x25BD, 1000), (0x25C0, 0x25C1, 1000), (0x25C6, 0x25C7, 1000), (0x25C9, 0x25CC, 1000),
    (0x25CE, 0x25D3, 1000), (0x25E2, 0x25E6, 1000), (0x25EF, 0x25EF, 1000), (0xFF61, 0xFF9F, 500),
    (0xFFA1, 0xFFBE, 920), (0xFFC2, 0xFFC7, 920), (0xFFCA, 0xFFCF, 920), (0xFFD2, 0xFFD7, 920),
    (0xFFDA, 0xFFDC, 920), (0xFFE8, 0xFFEE, 500),
];

/// Returns the exact normalized horizontal advance (`advance / upem`) for Noto Sans SC 400,
/// mirroring `xcad-vectorizer`'s `cjk_metrics_table::lookup_cjk_advance_norm`, or `None` when
/// the caller should apply its default fallback (`1.0` for CJK, `0.62` else).
#[must_use]
pub fn lookup_cjk_advance_norm(ch: char) -> Option<f64> {
    let cp = ch as u32;
    if (0x20..=0x7E).contains(&cp) {
        return Some(f64::from(SHEET_ASCII_ADVANCE_PER_MILLE[(cp - 0x20) as usize]) / 1000.0);
    }
    if cp <= u32::from(u16::MAX) {
        let cp16 = cp as u16;
        let idx = SHEET_NON_FULLWIDTH_RUNS.partition_point(|&(_, end, _)| end < cp16);
        if let Some(&(start, end, pm)) = SHEET_NON_FULLWIDTH_RUNS.get(idx) {
            if cp16 >= start && cp16 <= end {
                return Some(f64::from(pm) / 1000.0);
            }
        }
    }
    None
}

fn sheet_ttf_char_advance(
    raw_family: &str,
    is_fixed_hw_cjk: bool,
    is_courier: bool,
    ch: char,
) -> f64 {
    let cp = ch as u32;
    if (0xFF61..=0xFFDC).contains(&cp) || (0xFFE8..=0xFFEE).contains(&cp) {
        return lookup_cjk_advance_norm(ch).unwrap_or(if is_cjk_char(ch) { 1.0 } else { 0.62 });
    }
    if is_cjk_char(ch) {
        return 1.0;
    }
    if (0x20..=0x7E).contains(&cp) {
        if let Some(norm) =
            crate::text_codes::lookup_builtin_raw_family_ascii_advance_norm(raw_family, ch)
        {
            return norm;
        }
        if is_fixed_hw_cjk {
            return 0.5;
        }
        if is_courier {
            return 0.60;
        }
    } else if cp > 0x7E && is_fixed_hw_cjk {
        return 1.0;
    }
    lookup_cjk_advance_norm(ch).unwrap_or(if is_cjk_char(ch) { 1.0 } else { 0.62 })
}

struct SheetSimplexMetrics {
    ascii_adv: [Option<f64>; 128],
    extra_adv: BTreeMap<u32, f64>,
    digit_avg: f64,
}

impl SheetSimplexMetrics {
    fn glyph_advance(&self, cp: u32) -> Option<f64> {
        if cp < 128 {
            self.ascii_adv[cp as usize]
        } else {
            self.extra_adv.get(&cp).copied()
        }
    }
}

static SHEET_SIMPLEX_METRICS: OnceLock<SheetSimplexMetrics> = OnceLock::new();

fn sheet_simplex_metrics() -> &'static SheetSimplexMetrics {
    SHEET_SIMPLEX_METRICS.get_or_init(|| {
        let font = ShxFont::parse(&build_xcad_simplex_shx()).expect("built-in simplex SHX valid");
        let mut ascii_adv = [None; 128];
        let mut extra_adv = BTreeMap::new();
        for code in font.glyph_codes() {
            if let Some(g) = font.eval_glyph(code) {
                if code < 128 {
                    ascii_adv[code as usize] = Some(g.advance);
                } else {
                    extra_adv.insert(code, g.advance);
                }
            }
        }
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for d in b'0'..=b'9' {
            if let Some(adv) = ascii_adv[usize::from(d)] {
                if adv.is_finite() && adv > 0.05 {
                    sum += adv;
                    count += 1;
                }
            }
        }
        let digit_avg = if count > 0 {
            sum / (count as f64)
        } else {
            0.79
        };
        SheetSimplexMetrics {
            ascii_adv,
            extra_adv,
            digit_avg,
        }
    })
}

fn sheet_normalize_font_stem(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let stem = base.rsplit_once('.').map(|(s, _)| s).unwrap_or(base);
    stem.trim().to_ascii_lowercase()
}

fn sheet_is_truetype_style(font_file: &str, ttf_family: &str, bigfont_file: &str) -> bool {
    bigfont_file.trim().is_empty() && is_truetype_font_style(font_file, ttf_family)
}

fn sheet_is_fixed_halfwidth_cjk_ttf(raw_family: &str) -> bool {
    let stem = sheet_normalize_font_stem(raw_family);
    matches!(
        stem.as_str(),
        "simsun"
            | "nsimsun"
            | "stsong"
            | "宋体"
            | "新宋体"
            | "simhei"
            | "stheiti"
            | "黑体"
            | "fangsong"
            | "simfang"
            | "fangsong_gb2312"
            | "stfangso"
            | "stfangsong"
            | "仿宋"
            | "仿宋_gb2312"
            | "kaiti"
            | "simkai"
            | "kaiti_gb2312"
            | "stkaiti"
            | "楷体"
            | "楷体_gb2312"
    )
}

fn sheet_is_courier_ttf(raw_family: &str) -> bool {
    let stem = sheet_normalize_font_stem(raw_family);
    matches!(
        stem.as_str(),
        "cour" | "courbd" | "couri" | "courbi" | "courier new" | "courier"
    )
}

fn sheet_is_gb_narrow_bigfont(stem: &str) -> bool {
    matches!(stem, "gbcbig" | "gbhzfs" | "chineset")
}

fn sheet_is_hei_bigfont(stem: &str) -> bool {
    stem.starts_with("hztxt") || stem.starts_with("tssdchn") || stem.starts_with("khz")
}

fn sheet_is_standard_cn_bigfont(stem: &str) -> bool {
    !sheet_is_gb_narrow_bigfont(stem)
        && (sheet_is_hei_bigfont(stem)
            || stem.starts_with("hzfs")
            || stem.starts_with("hzdx")
            || stem.starts_with("gbhz")
            || matches!(stem, "china" | "chinese"))
}

fn sheet_is_bigfont_compact_punct(ch: char) -> bool {
    matches!(
        ch,
        '、' | '。'
            | '，'
            | '．'
            | '：'
            | '；'
            | '！'
            | '？'
            | '（'
            | '）'
            | '【'
            | '】'
            | '《'
            | '》'
            | '“'
            | '”'
            | '‘'
            | '’'
    )
}

fn sheet_narrow_latin_digit_avg(stem: &str) -> Option<f64> {
    match stem {
        "gbenor" | "gbeitc" => Some(0.5628),
        "isocp" | "isocp2" | "isocp3" | "isocpeur" | "isoct" | "isoct2" | "isoct3" | "isocteur" => {
            Some(0.67536)
        }
        "txt" => Some(0.65),
        _ => None,
    }
}

fn sheet_is_engineering_pua_char(ch: char) -> bool {
    let cp = ch as u32;
    (REBAR_PUA_BASE..=REBAR_PUA_BASE + 9).contains(&cp)
        || (REBAR_ALT_PUA_BASE..=REBAR_ALT_PUA_BASE + 9).contains(&cp)
        || (STEEL_SECTION_PUA_BASE..=STEEL_SECTION_PUA_BASE + 8).contains(&cp)
        || (STEEL_SECTION_ALT_PUA_BASE..=STEEL_SECTION_ALT_PUA_BASE + 8).contains(&cp)
}

struct CellSpanMetric {
    norm_start: f64,
    norm_end: f64,
    height_factor: f64,
    has_decor: bool,
}

struct CellLineMetrics {
    total_norm_adv: f64,
    has_cjk: bool,
    spans: Vec<CellSpanMetric>,
}

/// Estimates per-span pre-`width_factor` normalized horizontal advances (`width / (height * wf)`),
/// per-span height factors (`%%144`/`%%145`), decoration flags (`%%u`/`%%o`/`%%k`), and CJK
/// presence of a single schedule cell line after `%%` / `\U+XXXX` decoding, matching
/// `xcad-vectorizer`'s `EmHeight` text metrics.
fn estimate_cell_line_metrics(
    doc: &CadDocument,
    font_file: &str,
    bigfont_file: &str,
    ttf_family: &str,
    line: &str,
) -> CellLineMetrics {
    let simplex = sheet_simplex_metrics();
    let codepage_enc = crate::encoding_from_dwgcodepage(&doc.header.codepage);
    let style_font = if !bigfont_file.trim().is_empty() && is_engineering_rebar_font(bigfont_file) {
        bigfont_file
    } else {
        font_file
    };
    let block = decode_single_line_text_for_font(line, style_font, codepage_enc);
    let Some(para) = block.paragraphs.first() else {
        return CellLineMetrics {
            total_norm_adv: 0.0,
            has_cjk: false,
            spans: Vec::new(),
        };
    };

    let is_tt = sheet_is_truetype_style(font_file, ttf_family, bigfont_file);
    let raw_tt_fam = if !ttf_family.trim().is_empty() {
        ttf_family
    } else {
        font_file
    };
    let is_fixed_hw_tt = sheet_is_fixed_halfwidth_cjk_ttf(raw_tt_fam);
    let is_courier_tt = sheet_is_courier_ttf(raw_tt_fam);

    let p_stem = sheet_normalize_font_stem(font_file);
    let b_stem = sheet_normalize_font_stem(bigfont_file);
    let latin_x_scale = sheet_narrow_latin_digit_avg(&p_stem)
        .map(|target| target / simplex.digit_avg.max(0.1))
        .unwrap_or(1.0);
    let is_gb_narrow = sheet_is_gb_narrow_bigfont(&b_stem) || sheet_is_gb_narrow_bigfont(&p_stem);
    let cjk_x_scale = if is_gb_narrow {
        SHEET_GB_NARROW_CJK_RATIO
    } else {
        1.0
    };
    let use_bigfont_space =
        !b_stem.is_empty() && !is_gb_narrow && sheet_narrow_latin_digit_avg(&p_stem).is_none();
    let use_bigfont_punct = !is_gb_narrow
        && (sheet_is_standard_cn_bigfont(&b_stem)
            || (b_stem.is_empty() && sheet_is_standard_cn_bigfont(&p_stem)));
    let is_shx_fixed_hw_cjk =
        is_gb_narrow || sheet_is_hei_bigfont(&b_stem) || sheet_is_hei_bigfont(&p_stem);

    let mut total = 0.0f64;
    let mut has_cjk = false;
    let mut spans = Vec::with_capacity(para.len());

    for span in para {
        let norm_start = total;
        let height_factor = span.style.height_factor.clamp(0.05, 50.0);
        let wf_scale = (span.style.width_factor * span.style.tracking).clamp(0.05, 20.0);
        let span_scale = height_factor * wf_scale;
        let has_decor = span.style.underline || span.style.overline || span.style.strikethrough;
        if span.style.circled_chars > 0 && !span.text.is_empty() {
            total += 1.4 * span_scale;
            spans.push(CellSpanMetric {
                norm_start,
                norm_end: total,
                height_factor,
                has_decor,
            });
            continue;
        }
        for ch in span.text.chars() {
            if ch.is_control() {
                continue;
            }
            if is_cjk_char(ch) {
                has_cjk = true;
            }
            let cp = ch as u32;
            let shx_adv = simplex.glyph_advance(cp);
            let routes_shx = if sheet_is_engineering_pua_char(ch) {
                shx_adv.is_some()
            } else if is_tt || is_cjk_char(ch) {
                false
            } else {
                shx_adv.is_some()
            };

            let adv = if routes_shx {
                if ch == ' ' && use_bigfont_space {
                    SHEET_BIGFONT_SPACE_NORM
                } else {
                    shx_adv.unwrap_or(0.6) * latin_x_scale
                }
            } else if is_tt {
                sheet_ttf_char_advance(raw_tt_fam, is_fixed_hw_tt, is_courier_tt, ch)
            } else {
                let base_adv = sheet_ttf_char_advance("", is_shx_fixed_hw_cjk, false, ch);
                let punct_scale = if use_bigfont_punct && sheet_is_bigfont_compact_punct(ch) {
                    SHEET_BIGFONT_PUNCT_NORM
                } else {
                    1.0
                };
                base_adv * cjk_x_scale * punct_scale
            };
            total += adv * span_scale;
        }
        if total > norm_start + 1.0e-9 {
            spans.push(CellSpanMetric {
                norm_start,
                norm_end: total,
                height_factor,
                has_decor,
            });
        }
    }

    CellLineMetrics {
        total_norm_adv: total,
        has_cjk,
        spans,
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_cell_text(
    out: &mut Vec<CadEntity>,
    base_common: &CadEntityCommon,
    doc: &CadDocument,
    xform: &TableTransform,
    text: &str,
    resolved: ResolvedCellStyle,
    cell_box: [f64; 4],
    scale: f64,
    total_text_bytes: &mut usize,
) -> Result<(), AecError> {
    let [x0, y0, x1, y1] = cell_box;
    let box_w = (x1 - x0).max(SHEET_MIN_EXTENT_EPS);
    let box_h = (y1 - y0).max(SHEET_MIN_EXTENT_EPS);

    let text_h = if resolved.text_h_paper.is_finite() && resolved.text_h_paper > 1.0e-4 {
        if resolved.text_h_paper < 500.0 {
            resolved.text_h_paper * scale
        } else {
            resolved.text_h_paper
        }
    } else {
        3.5 * scale
    };
    let text_h = text_h.max(SHEET_MIN_EXTENT_EPS);

    let style_name = if resolved.style_id != 0 {
        doc.style_handle_names
            .get(&resolved.style_id)
            .cloned()
            .unwrap_or_else(|| "Standard".to_string())
    } else {
        "Standard".to_string()
    };
    let style_rec = doc
        .styles
        .iter()
        .find(|st| st.name.eq_ignore_ascii_case(&style_name));
    let style_wf = style_rec
        .map(|st| st.width_factor)
        .filter(|wf| wf.is_finite() && *wf > 1.0e-4)
        .unwrap_or(0.7);
    let oblique_rad = style_rec
        .map(|st| st.oblique_rad)
        .filter(|ob| ob.is_finite())
        .unwrap_or(0.0);
    let font_file = style_rec.map(|st| st.font_file.as_str()).unwrap_or("");
    let bigfont_file = style_rec.map(|st| st.bigfont_file.as_str()).unwrap_or("");
    let ttf_family = doc
        .style_meta
        .get(&style_name.to_ascii_uppercase())
        .map(|m| m.ttf_family.as_str())
        .unwrap_or("");

    let mut text_common = base_common.clone();
    if text_common.handle == 0 {
        text_common.handle = EPHEMERAL_SHEET_EM_HANDLE_START;
    }
    if let Some(aci) = resolved.text_color {
        if (1..=255).contains(&aci) {
            text_common.color = CadColor::Aci(aci as u8);
        }
    }

    // Split multi-line cell text on `\n` or `\P` / `\p`.
    let normalized = text.replace("\\P", "\n").replace("\\p", "\n");
    let lines: Vec<&str> = normalized
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return Ok(());
    }

    let pad = (resolved.margin_ratio.clamp(0.0, 0.35) * text_h).min(box_w * 0.25);
    let avail_w = (box_w - 2.0 * pad).max(SHEET_MIN_EXTENT_EPS);
    let base_wf = style_wf.clamp(0.35, 1.0);

    let oblique_limit = SHEET_MAX_OBLIQUE_DEG.to_radians();
    let shear = oblique_rad.clamp(-oblique_limit, oblique_limit).tan();

    let horiz_align = match resolved.align_code {
        1 | 4 | 7 => 0u16,
        3 | 6 | 9 => 2u16,
        _ => 1u16,
    };
    let (vert_align, anchor_y_base) = match resolved.align_code {
        1..=3 => (3u16, y1 - pad),
        7..=9 => (1u16, y0 + pad),
        _ => (2u16, 0.5 * (y0 + y1)),
    };

    let line_step = (text_h * 1.3).min(box_h / (lines.len() as f64));
    let total_block_h = line_step * ((lines.len() - 1) as f64);

    for (idx, line) in lines.iter().enumerate() {
        reserve_text_bytes(
            total_text_bytes,
            line.len().saturating_add(style_name.len()),
        )?;
        let metrics = estimate_cell_line_metrics(doc, font_file, bigfont_file, ttf_family, line);
        let span_bounds = |wf: f64| -> (f64, f64) {
            if metrics.spans.is_empty() {
                return (0.0, 0.0);
            }
            let mut min_x = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            for sp in &metrics.spans {
                let span_h = text_h * sp.height_factor;
                let left_pad =
                    (-shear).max(0.0).max(if sp.has_decor { 0.15 } else { 0.0 }) * span_h;
                let right_pad = shear.max(0.0) * span_h;
                let x_lo = sp.norm_start * text_h * wf - left_pad;
                let x_hi = sp.norm_end * text_h * wf + right_pad;
                min_x = min_x.min(x_lo);
                max_x = max_x.max(x_hi);
            }
            (min_x, max_x)
        };
        let min_wf = if metrics.has_cjk { 0.20 } else { 0.35 };
        let (base_lo, base_hi) = span_bounds(base_wf);
        let line_wf = if (base_hi - base_lo) > avail_w && metrics.total_norm_adv > 1.0e-6 {
            let (min_lo, min_hi) = span_bounds(min_wf);
            if (min_hi - min_lo) >= avail_w {
                min_wf
            } else {
                let mut lo = min_wf;
                let mut hi = base_wf;
                for _ in 0..32 {
                    let mid = 0.5 * (lo + hi);
                    let (mlo, mhi) = span_bounds(mid);
                    if (mhi - mlo) <= avail_w {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                lo
            }
        } else {
            base_wf
        };
        let (min_rel, max_rel) = span_bounds(line_wf);
        let w_adv = metrics.total_norm_adv * text_h * line_wf;
        let line_anchor_x = match horiz_align {
            0 => (x0 + pad) - min_rel,
            2 => (x1 - pad) + w_adv - max_rel,
            _ => 0.5 * (x0 + x1) + 0.5 * w_adv - 0.5 * (min_rel + max_rel),
        };
        let ly = match vert_align {
            3 => anchor_y_base - (idx as f64) * line_step,
            1 => anchor_y_base + ((lines.len() - 1 - idx) as f64) * line_step,
            _ => anchor_y_base + 0.5 * total_block_h - (idx as f64) * line_step,
        };
        let wp = xform.to_world(line_anchor_x, ly);
        push_bounded(
            out,
            CadEntity {
                common: text_common.clone(),
                kind: CadEntityKind::Text {
                    ins_pt: [wp[0], wp[1], xform.z],
                    align_pt: wp,
                    height: text_h,
                    rotation_rad: xform.rot_rad,
                    width_factor: line_wf,
                    oblique_rad,
                    horiz_align,
                    vert_align,
                    style: style_name.clone(),
                    raw_text: (*line).to_string(),
                },
            },
        )?;
    }
    Ok(())
}

struct ParsedBlockDirective {
    block_name: Option<String>,
    flag: i32,
    text_style: Option<String>,
    overrides: BTreeMap<String, String>,
}

fn parse_block_directive(raw: &str) -> ParsedBlockDirective {
    let mut blocks: Vec<&str> = Vec::new();
    let mut rest = raw.trim();
    if let Some(after) = rest.strip_prefix("^B") {
        rest = after;
    }
    while let Some(open) = rest.find('{') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            break;
        };
        blocks.push(&after_open[..close]);
        rest = &after_open[close + 1..];
    }

    let mut block_name = None;
    let mut flag = 0i32;
    let mut text_style = None;
    let mut overrides = BTreeMap::new();

    if let Some(meta) = blocks.first() {
        for pair in meta.split(';') {
            let Some((k, v)) = pair.split_once('=') else {
                continue;
            };
            let key = k.trim().to_ascii_uppercase();
            let val = v.trim();
            if val.is_empty() {
                continue;
            }
            match key.as_str() {
                "BLOCK" => block_name = Some(val.to_string()),
                "FLAG" => flag = val.parse::<i32>().unwrap_or(0),
                _ => {}
            }
        }
    }

    for extra in blocks.iter().skip(1) {
        for pair in extra.split(';') {
            let Some((k, v)) = pair.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            if key.is_empty() {
                continue;
            }
            if key.eq_ignore_ascii_case("$TEXTSTYLE$") {
                if !val.is_empty() {
                    text_style = Some(val.to_string());
                }
            } else {
                overrides.insert(key.to_string(), val.to_string());
            }
        }
    }

    ParsedBlockDirective {
        block_name,
        flag,
        text_style,
        overrides,
    }
}

fn resolve_sheet_block<'a>(
    doc: &'a CadDocument,
    handle: u64,
    directive_name: Option<&str>,
) -> Option<&'a CadBlock> {
    if handle != 0 {
        if let Some(name) = doc.block_handle_names.get(&handle) {
            if let Some(blk) = find_block_ci(doc, name) {
                return Some(blk);
            }
        }
    }
    directive_name.and_then(|name| find_block_ci(doc, name))
}

fn find_block_ci<'a>(doc: &'a CadDocument, name: &str) -> Option<&'a CadBlock> {
    doc.blocks.get(name).or_else(|| {
        doc.blocks
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    })
}

#[derive(Clone, Copy, Debug)]
struct Affine2d {
    m: [[f64; 2]; 2],
    t: [f64; 2],
}

impl Affine2d {
    #[inline]
    fn identity() -> Self {
        Self {
            m: [[1.0, 0.0], [0.0, 1.0]],
            t: [0.0, 0.0],
        }
    }

    #[inline]
    fn map_pt(&self, x: f64, y: f64) -> [f64; 2] {
        [
            self.m[0][0] * x + self.m[0][1] * y + self.t[0],
            self.m[1][0] * x + self.m[1][1] * y + self.t[1],
        ]
    }

    #[inline]
    fn map_vec(&self, vx: f64, vy: f64) -> [f64; 2] {
        [
            self.m[0][0] * vx + self.m[0][1] * vy,
            self.m[1][0] * vx + self.m[1][1] * vy,
        ]
    }

    #[inline]
    fn then(&self, outer: &Self) -> Self {
        let m = [
            [
                outer.m[0][0] * self.m[0][0] + outer.m[0][1] * self.m[1][0],
                outer.m[0][0] * self.m[0][1] + outer.m[0][1] * self.m[1][1],
            ],
            [
                outer.m[1][0] * self.m[0][0] + outer.m[1][1] * self.m[1][0],
                outer.m[1][0] * self.m[0][1] + outer.m[1][1] * self.m[1][1],
            ],
        ];
        let t = outer.map_pt(self.t[0], self.t[1]);
        Self { m, t }
    }

    #[inline]
    fn det(&self) -> f64 {
        self.m[0][0] * self.m[1][1] - self.m[0][1] * self.m[1][0]
    }

    #[inline]
    fn uniform_scale(&self) -> f64 {
        let sx = self.m[0][0].hypot(self.m[1][0]);
        let sy = self.m[0][1].hypot(self.m[1][1]);
        0.5 * (sx + sy)
    }

    #[inline]
    fn is_similarity(&self) -> bool {
        let lu_sq = self.m[0][0] * self.m[0][0] + self.m[1][0] * self.m[1][0];
        let lv_sq = self.m[0][1] * self.m[0][1] + self.m[1][1] * self.m[1][1];
        let dot = self.m[0][0] * self.m[0][1] + self.m[1][0] * self.m[1][1];
        let tol = 1.0e-6 * (lu_sq + lv_sq).max(1.0e-12);
        (lu_sq - lv_sq).abs() <= tol && dot.abs() <= tol
    }

    #[inline]
    fn from_insert(
        base_pt: [f64; 3],
        ins_pt: [f64; 3],
        scale: [f64; 3],
        rot_rad: f64,
        col_off: f64,
        row_off: f64,
    ) -> Self {
        let rot = if rot_rad.is_finite() { rot_rad } else { 0.0 };
        let (sr, cr) = rot.sin_cos();
        let sx = if scale[0].is_finite() && scale[0].abs() > 1.0e-9 {
            scale[0]
        } else {
            1.0
        };
        let sy = if scale[1].is_finite() && scale[1].abs() > 1.0e-9 {
            scale[1]
        } else {
            1.0
        };
        let bx = if base_pt[0].is_finite() {
            base_pt[0]
        } else {
            0.0
        };
        let by = if base_pt[1].is_finite() {
            base_pt[1]
        } else {
            0.0
        };
        let ix = if ins_pt[0].is_finite() {
            ins_pt[0]
        } else {
            0.0
        };
        let iy = if ins_pt[1].is_finite() {
            ins_pt[1]
        } else {
            0.0
        };
        let ox = -bx * sx + col_off;
        let oy = -by * sy + row_off;
        Self {
            m: [[cr * sx, -sr * sy], [sr * sx, cr * sy]],
            t: [ix + cr * ox - sr * oy, iy + sr * ox + cr * oy],
        }
    }
}

struct BBox2d {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl BBox2d {
    fn new() -> Self {
        Self {
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    #[inline]
    fn include(&mut self, p: [f64; 2]) {
        if p[0].is_finite() && p[1].is_finite() {
            self.min_x = self.min_x.min(p[0]);
            self.min_y = self.min_y.min(p[1]);
            self.max_x = self.max_x.max(p[0]);
            self.max_y = self.max_y.max(p[1]);
        }
    }

    #[inline]
    fn include_padded(&mut self, p: [f64; 2], pad_r: [f64; 2]) {
        if pad_r[0] > 0.0 || pad_r[1] > 0.0 {
            self.include([p[0] - pad_r[0], p[1] - pad_r[1]]);
            self.include([p[0] + pad_r[0], p[1] + pad_r[1]]);
        } else {
            self.include(p);
        }
    }

    fn include_bulge_segment(
        &mut self,
        xf: &Affine2d,
        p0: [f64; 2],
        p1: [f64; 2],
        bulge: f64,
        pad_r: [f64; 2],
    ) {
        if !bulge.is_finite() || bulge.abs() <= 1.0e-9 {
            return;
        }
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let chord = dx.hypot(dy);
        if !chord.is_finite() || chord <= 1.0e-9 {
            return;
        }
        let theta = 4.0 * bulge.atan();
        let sin_half = (0.5 * theta).sin();
        if sin_half.abs() <= 1.0e-9 {
            return;
        }
        let r = (0.5 * chord / sin_half).abs();
        let h = 0.5 * chord * (1.0 - bulge * bulge) / (2.0 * bulge);
        let cx = 0.5 * (p0[0] + p1[0]) + (-dy / chord) * h;
        let cy = 0.5 * (p0[1] + p1[1]) + (dx / chord) * h;
        let a0 = (p0[1] - cy).atan2(p0[0] - cx);

        // Always include arc midpoint
        let a_mid = a0 + 0.5 * theta;
        let (sm, cm) = a_mid.sin_cos();
        self.include_padded(xf.map_pt(cx + r * cm, cy + r * sm), pad_r);

        // Exact X/Y extrema of transformed ellipse `P(t) = c + u cos(t) + v sin(t)`
        let u = xf.map_vec(r, 0.0);
        let v = xf.map_vec(0.0, r);
        let tx = v[0].atan2(u[0]);
        let ty = v[1].atan2(u[1]);
        let tau = std::f64::consts::TAU;
        let abs_theta = theta.abs();
        for cand in [tx, tx + std::f64::consts::PI, ty, ty + std::f64::consts::PI] {
            let delta = if theta > 0.0 {
                (cand - a0).rem_euclid(tau)
            } else {
                (a0 - cand).rem_euclid(tau)
            };
            if delta <= abs_theta + 1.0e-9 {
                let (sc, cc) = cand.sin_cos();
                self.include_padded(xf.map_pt(cx + r * cc, cy + r * sc), pad_r);
            }
        }
    }

    #[inline]
    fn include_local_rect(
        &mut self,
        xf: &Affine2d,
        anchor: [f64; 2],
        rot_rad: f64,
        rect: [f64; 4],
    ) {
        let [lx0, ly0, lx1, ly1] = rect;
        let (sr, cr) = if rot_rad.is_finite() {
            rot_rad.sin_cos()
        } else {
            (0.0, 1.0)
        };
        for (lx, ly) in [(lx0, ly0), (lx1, ly0), (lx1, ly1), (lx0, ly1)] {
            let rx = anchor[0] + lx * cr - ly * sr;
            let ry = anchor[1] + lx * sr + ly * cr;
            self.include(xf.map_pt(rx, ry));
        }
    }

    fn finish(self) -> Option<[f64; 4]> {
        if self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
        {
            Some([self.min_x, self.min_y, self.max_x, self.max_y])
        } else {
            None
        }
    }
}

/// Computes the exact 2D bounding box of a transformed parametric circular/elliptical arc
/// `P(t) = c + a * cos(t) + b * sin(t)` over `t in [start, end]` (CCW sweep), including
/// endpoints and only those X/Y analytical extrema that lie inside the sweep.
fn include_conic_arc_bbox(
    bbox: &mut BBox2d,
    c: [f64; 2],
    a: [f64; 2],
    b: [f64; 2],
    start: f64,
    end: f64,
    is_full: bool,
) {
    if is_full {
        let rx = a[0].hypot(b[0]);
        let ry = a[1].hypot(b[1]);
        bbox.include([c[0] - rx, c[1] - ry]);
        bbox.include([c[0] + rx, c[1] + ry]);
        return;
    }
    let tau = std::f64::consts::TAU;
    let sweep = {
        let raw = end - start;
        if raw < 0.0 {
            raw.rem_euclid(tau)
        } else {
            raw
        }
    };
    if sweep >= tau - 1.0e-6 {
        let rx = a[0].hypot(b[0]);
        let ry = a[1].hypot(b[1]);
        bbox.include([c[0] - rx, c[1] - ry]);
        bbox.include([c[0] + rx, c[1] + ry]);
        return;
    }
    let eval = |t: f64| -> [f64; 2] {
        let (st, ct) = t.sin_cos();
        [c[0] + a[0] * ct + b[0] * st, c[1] + a[1] * ct + b[1] * st]
    };
    bbox.include(eval(start));
    bbox.include(eval(start + sweep));

    let tx = b[0].atan2(a[0]);
    let ty = b[1].atan2(a[1]);
    for cand in [tx, tx + std::f64::consts::PI, ty, ty + std::f64::consts::PI] {
        let delta = (cand - start).rem_euclid(tau);
        if delta <= sweep + 1.0e-9 {
            bbox.include(eval(cand));
        }
    }
}

fn compute_block_bbox_2d(
    block: &CadBlock,
    doc: &CadDocument,
    total_block_visits: &mut usize,
) -> Result<Option<[f64; 4]>, AecError> {
    let mut bbox = BBox2d::new();
    let mut active_blocks = vec![block.name.clone()];
    accumulate_block_bbox_2d(
        &block.entities,
        doc,
        &Affine2d::identity(),
        0,
        &mut bbox,
        total_block_visits,
        &mut active_blocks,
    )?;
    Ok(bbox.finish())
}

fn accumulate_block_bbox_2d(
    entities: &[CadEntity],
    doc: &CadDocument,
    xf: &Affine2d,
    depth: usize,
    bbox: &mut BBox2d,
    total_block_visits: &mut usize,
    active_blocks: &mut Vec<String>,
) -> Result<(), AecError> {
    if depth > MAX_SHEET_BLOCK_DEPTH {
        return Ok(());
    }

    for ent in entities {
        if ent.common.invisible
            || (ent.common.layer != "0" && is_layer_hidden(doc, &ent.common.layer))
        {
            continue;
        }
        match &ent.kind {
            CadEntityKind::Line { start, end } => {
                bbox.include(xf.map_pt(start[0], start[1]));
                bbox.include(xf.map_pt(end[0], end[1]));
            }
            CadEntityKind::LwPolyline {
                closed,
                const_width,
                vertices,
                ..
            } => {
                let pad_r = if const_width.is_finite() && const_width.abs() > 1.0e-9 {
                    let hw = 0.5 * const_width.abs();
                    let ax = xf.map_vec(hw, 0.0);
                    let ay = xf.map_vec(0.0, hw);
                    [ax[0].hypot(ay[0]), ax[1].hypot(ay[1])]
                } else {
                    [0.0, 0.0]
                };
                for v in vertices {
                    bbox.include_padded(xf.map_pt(v.x, v.y), pad_r);
                }
                let n = vertices.len();
                for i in 0..n {
                    let next = if i + 1 < n {
                        Some(i + 1)
                    } else if *closed && n >= 2 {
                        Some(0)
                    } else {
                        None
                    };
                    if let Some(j) = next {
                        bbox.include_bulge_segment(
                            xf,
                            [vertices[i].x, vertices[i].y],
                            [vertices[j].x, vertices[j].y],
                            vertices[i].bulge,
                            pad_r,
                        );
                    }
                }
            }
            CadEntityKind::Circle { center, radius } => {
                let r = radius.abs();
                let c = xf.map_pt(center[0], center[1]);
                let ax = xf.map_vec(r, 0.0);
                let ay = xf.map_vec(0.0, r);
                include_conic_arc_bbox(bbox, c, ax, ay, 0.0, std::f64::consts::TAU, true);
            }
            CadEntityKind::Arc {
                center,
                radius,
                start_angle_rad,
                end_angle_rad,
            } => {
                let r = radius.abs();
                let c = xf.map_pt(center[0], center[1]);
                let ax = xf.map_vec(r, 0.0);
                let ay = xf.map_vec(0.0, r);
                let is_full = !start_angle_rad.is_finite()
                    || !end_angle_rad.is_finite()
                    || (end_angle_rad - start_angle_rad).abs() >= std::f64::consts::TAU - 1.0e-6;
                include_conic_arc_bbox(bbox, c, ax, ay, *start_angle_rad, *end_angle_rad, is_full);
            }
            CadEntityKind::Ellipse {
                center,
                major_axis,
                axis_ratio,
                start_param,
                end_param,
            } => {
                let ratio = if axis_ratio.is_finite() && *axis_ratio > 0.0 {
                    axis_ratio.min(1.0)
                } else {
                    1.0
                };
                let c = xf.map_pt(center[0], center[1]);
                let a = xf.map_vec(major_axis[0], major_axis[1]);
                let b = xf.map_vec(-major_axis[1] * ratio, major_axis[0] * ratio);
                let is_full = !start_param.is_finite()
                    || !end_param.is_finite()
                    || (end_param - start_param).abs() >= std::f64::consts::TAU - 1.0e-6;
                include_conic_arc_bbox(bbox, c, a, b, *start_param, *end_param, is_full);
            }
            CadEntityKind::Solid { corners, .. } => {
                for c in corners {
                    bbox.include(xf.map_pt(c[0], c[1]));
                }
            }
            CadEntityKind::Hatch { loops, .. } => {
                for lp in loops {
                    for v in &lp.vertices {
                        bbox.include(xf.map_pt(v.x, v.y));
                    }
                    let n = lp.vertices.len();
                    for i in 0..n {
                        let next = if i + 1 < n {
                            Some(i + 1)
                        } else if lp.closed && n >= 2 {
                            Some(0)
                        } else {
                            None
                        };
                        if let Some(j) = next {
                            bbox.include_bulge_segment(
                                xf,
                                [lp.vertices[i].x, lp.vertices[i].y],
                                [lp.vertices[j].x, lp.vertices[j].y],
                                lp.vertices[i].bulge,
                                [0.0, 0.0],
                            );
                        }
                    }
                }
            }
            CadEntityKind::Wipeout { boundary, .. } => {
                for pt in boundary {
                    bbox.include(xf.map_pt(pt[0], pt[1]));
                }
            }
            CadEntityKind::Text {
                ins_pt,
                align_pt,
                height,
                rotation_rad,
                width_factor,
                horiz_align,
                vert_align,
                raw_text,
                ..
            } => {
                let h = if height.is_finite() && *height > 1.0e-4 {
                    *height
                } else {
                    2.5
                };
                let wf = if width_factor.is_finite() && *width_factor > 1.0e-4 {
                    *width_factor
                } else {
                    0.7
                };
                let chars = raw_text.trim().chars().count().max(1) as f64;
                let w = (chars * 0.75 * h * wf).max(h * 0.5);
                if *horiz_align == 3 || *horiz_align == 5 {
                    let dx = align_pt[0] - ins_pt[0];
                    let dy = align_pt[1] - ins_pt[1];
                    let span = dx.hypot(dy).max(w);
                    let ang = if dx.hypot(dy) > 1.0e-9 {
                        dy.atan2(dx)
                    } else {
                        *rotation_rad
                    };
                    bbox.include_local_rect(xf, [ins_pt[0], ins_pt[1]], ang, [0.0, 0.0, span, h]);
                } else {
                    let use_align = *horiz_align != 0 || *vert_align != 0;
                    let anchor = if use_align {
                        *align_pt
                    } else {
                        [ins_pt[0], ins_pt[1]]
                    };
                    let (lx0, lx1) = match *horiz_align {
                        1 | 4 => (-0.5 * w, 0.5 * w),
                        2 => (-w, 0.0),
                        _ => (0.0, w),
                    };
                    let (ly0, ly1) = match *vert_align {
                        2 => (-0.5 * h, 0.5 * h),
                        3 => (-h, 0.0),
                        _ => (0.0, h),
                    };
                    bbox.include_local_rect(xf, anchor, *rotation_rad, [lx0, ly0, lx1, ly1]);
                    bbox.include(xf.map_pt(ins_pt[0], ins_pt[1]));
                    if use_align {
                        bbox.include(xf.map_pt(align_pt[0], align_pt[1]));
                    }
                }
            }
            CadEntityKind::MText {
                ins_pt,
                x_axis_dir,
                height,
                rect_width,
                attachment,
                raw_text,
                ..
            } => {
                let h = if height.is_finite() && *height > 1.0e-4 {
                    *height
                } else {
                    2.5
                };
                let normalized = raw_text.replace("\\P", "\n").replace("\\p", "\n");
                let mut n_lines = 0usize;
                let mut max_chars = 1usize;
                for line in normalized.split('\n') {
                    n_lines += 1;
                    max_chars = max_chars.max(line.trim().chars().count());
                }
                let n_lines = n_lines.max(1) as f64;
                let est_line_w = (max_chars as f64) * 0.75 * h;
                let (w, total_h) = if rect_width.is_finite() && *rect_width > 1.0e-4 {
                    let wrap_lines = (est_line_w / *rect_width).ceil().max(1.0);
                    let eff_lines = (n_lines * wrap_lines).min(64.0);
                    let eff_w = est_line_w.min(*rect_width).max(h * 0.5);
                    (eff_w, (eff_lines * h * 1.25).max(h))
                } else {
                    (est_line_w.max(h * 0.5), (n_lines * h * 1.25).max(h))
                };
                let rot = if x_axis_dir[0].is_finite()
                    && x_axis_dir[1].is_finite()
                    && x_axis_dir[0].hypot(x_axis_dir[1]) > 1.0e-9
                {
                    x_axis_dir[1].atan2(x_axis_dir[0])
                } else {
                    0.0
                };
                let (lx0, lx1) = match *attachment {
                    2 | 5 | 8 => (-0.5 * w, 0.5 * w),
                    3 | 6 | 9 => (-w, 0.0),
                    _ => (0.0, w),
                };
                let (ly0, ly1) = match *attachment {
                    4..=6 => (-0.5 * total_h, 0.5 * total_h),
                    7..=9 => (0.0, total_h),
                    _ => (-total_h, 0.0),
                };
                bbox.include_local_rect(xf, [ins_pt[0], ins_pt[1]], rot, [lx0, ly0, lx1, ly1]);
            }
            CadEntityKind::Point { pos } => bbox.include(xf.map_pt(pos[0], pos[1])),
            CadEntityKind::Spline {
                control_points,
                fit_points,
                ..
            } => {
                for p in control_points {
                    bbox.include(xf.map_pt(p[0], p[1]));
                }
                for p in fit_points {
                    bbox.include(xf.map_pt(p[0], p[1]));
                }
            }
            CadEntityKind::Insert {
                block_name,
                ins_pt,
                scale,
                rotation_rad,
                num_cols,
                num_rows,
                col_spacing,
                row_spacing,
                attribs,
            } if depth < MAX_SHEET_BLOCK_DEPTH => {
                if let Some(child_blk) = find_block_ci(doc, block_name) {
                    let is_cycle = active_blocks
                        .iter()
                        .any(|anc| anc.eq_ignore_ascii_case(&child_blk.name));
                    if !is_cycle {
                        let cols = (*num_cols).clamp(1, 32) as usize;
                        let rows = (*num_rows).clamp(1, 32) as usize;
                        let cs = if col_spacing.is_finite() {
                            *col_spacing
                        } else {
                            0.0
                        };
                        let rs = if row_spacing.is_finite() {
                            *row_spacing
                        } else {
                            0.0
                        };
                        active_blocks.push(child_blk.name.clone());
                        let mut emitted = 0usize;
                        let mut grid_res: Result<(), AecError> = Ok(());
                        'grid: for r in 0..rows {
                            for c in 0..cols {
                                if emitted >= MAX_SHEET_MINSERT_INSTANCES {
                                    break 'grid;
                                }
                                if *total_block_visits >= MAX_SHEET_TOTAL_BLOCK_VISITS {
                                    grid_res = Err(AecError::InvalidPayload(
                                        "schedule table nested block visit budget exceeded",
                                    ));
                                    break 'grid;
                                }
                                *total_block_visits += 1;
                                emitted += 1;
                                let child_local = Affine2d::from_insert(
                                    child_blk.base_pt,
                                    *ins_pt,
                                    *scale,
                                    *rotation_rad,
                                    (c as f64) * cs,
                                    (r as f64) * rs,
                                );
                                let child_xf = child_local.then(xf);
                                if let Err(e) = accumulate_block_bbox_2d(
                                    &child_blk.entities,
                                    doc,
                                    &child_xf,
                                    depth + 1,
                                    bbox,
                                    total_block_visits,
                                    active_blocks,
                                ) {
                                    grid_res = Err(e);
                                    break 'grid;
                                }
                            }
                        }
                        active_blocks.pop();
                        grid_res?;
                    }
                }
                if !attribs.is_empty() {
                    accumulate_block_bbox_2d(
                        attribs,
                        doc,
                        xf,
                        depth + 1,
                        bbox,
                        total_block_visits,
                        active_blocks,
                    )?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_embedded_block_cell(
    out: &mut Vec<CadEntity>,
    base_common: &CadEntityCommon,
    doc: &CadDocument,
    xform: &TableTransform,
    cell: &SheetCell,
    resolved: ResolvedCellStyle,
    cell_box: [f64; 4],
    scale: f64,
    total_block_visits: &mut usize,
    total_vertices: &mut usize,
    total_text_bytes: &mut usize,
) -> Result<(), AecError> {
    let dir = parse_block_directive(&cell.cell_text);
    let Some(block) = resolve_sheet_block(doc, cell.block_or_field_id, dir.block_name.as_deref())
    else {
        // Block not in document: never emit raw `^B{...}`; emit `$TEXT$` / override value if present.
        if let Some(fallback_txt) = dir
            .overrides
            .get("$TEXT$")
            .or_else(|| dir.overrides.values().find(|v| !v.is_empty()))
        {
            if !fallback_txt.is_empty() {
                emit_cell_text(
                    out,
                    base_common,
                    doc,
                    xform,
                    fallback_txt,
                    resolved,
                    cell_box,
                    scale,
                    total_text_bytes,
                )?;
            }
        }
        return Ok(());
    };

    let Some([min_x, min_y, max_x, max_y]) = compute_block_bbox_2d(block, doc, total_block_visits)?
    else {
        return Ok(());
    };

    let [x0, y0, x1, y1] = cell_box;
    let box_w = (x1 - x0).max(SHEET_MIN_EXTENT_EPS);
    let box_h = (y1 - y0).max(SHEET_MIN_EXTENT_EPS);
    let pad = box_w.min(box_h) * 0.08;
    let inner_w = (box_w - 2.0 * pad).max(SHEET_MIN_EXTENT_EPS);
    let inner_h = (box_h - 2.0 * pad).max(SHEET_MIN_EXTENT_EPS);

    let bw = (max_x - min_x).max(1.0e-6);
    let bh = (max_y - min_y).max(1.0e-6);
    // Bit 0 (`flag & 1`) requests auto-fit to the cell (including scaling up normalized ~1x1
    // equipment symbols into millimeter cells), while bits 1/4 preserve uniform aspect ratio.
    let _ = dir.flag;
    let _ = &dir.text_style;
    let uniform_scale = (inner_w / bw).min(inner_h / bh);

    let bcx = 0.5 * (min_x + max_x);
    let bcy = 0.5 * (min_y + max_y);
    let ccx = 0.5 * (x0 + x1);
    let ccy = 0.5 * (y0 + y1);

    let top_xf = Affine2d {
        m: [
            [
                xform.u_vec[0] * uniform_scale,
                xform.v_vec[0] * uniform_scale,
            ],
            [
                xform.u_vec[1] * uniform_scale,
                xform.v_vec[1] * uniform_scale,
            ],
        ],
        t: xform.to_world(ccx - bcx * uniform_scale, ccy - bcy * uniform_scale),
    };

    let mut matched_override = false;
    let mut active_blocks = vec![block.name.clone()];
    emit_block_entities_recursive(
        out,
        &block.entities,
        base_common,
        doc,
        &top_xf,
        xform.z,
        &dir,
        &mut matched_override,
        0,
        total_block_visits,
        total_vertices,
        total_text_bytes,
        &mut active_blocks,
    )?;

    if !matched_override {
        if let Some(val) = dir
            .overrides
            .get("$TEXT$")
            .or_else(|| dir.overrides.values().find(|v| !v.is_empty()))
        {
            if !val.is_empty() {
                let mut sym_style = resolved;
                // Keep fallback attribute label inside the framed symbol box
                let max_h_paper = if scale > SHEET_MIN_EXTENT_EPS {
                    (0.45 * inner_h) / scale
                } else {
                    resolved.text_h_paper
                };
                if sym_style.text_h_paper > max_h_paper && max_h_paper > 1.0e-4 {
                    sym_style.text_h_paper = max_h_paper;
                }
                emit_cell_text(
                    out,
                    base_common,
                    doc,
                    xform,
                    val,
                    sym_style,
                    cell_box,
                    scale,
                    total_text_bytes,
                )?;
            }
        }
    }
    Ok(())
}

fn transform_conic_to_ellipse(
    c: [f64; 2],
    z: f64,
    u: [f64; 2],
    v: [f64; 2],
    start_param: f64,
    end_param: f64,
    is_full: bool,
) -> Option<CadEntityKind> {
    let lu_sq = u[0] * u[0] + u[1] * u[1];
    let lv_sq = v[0] * v[0] + v[1] * v[1];
    let dot = u[0] * v[0] + u[1] * v[1];
    let phi = 0.5 * (2.0 * dot).atan2(lu_sq - lv_sq);
    let (sp, cp) = phi.sin_cos();
    let a_vec = [u[0] * cp + v[0] * sp, u[1] * cp + v[1] * sp];
    let b_vec = [-u[0] * sp + v[0] * cp, -u[1] * sp + v[1] * cp];
    let a_len = a_vec[0].hypot(a_vec[1]);
    let b_len = b_vec[0].hypot(b_vec[1]);
    if !a_len.is_finite() || a_len <= 1.0e-9 {
        return None;
    }
    let axis_ratio = (b_len / a_len).clamp(1.0e-4, 1.0);
    let cross = a_vec[0] * b_vec[1] - a_vec[1] * b_vec[0];
    let (out_sp, out_ep) = if is_full {
        (0.0, std::f64::consts::TAU)
    } else if cross < 0.0 {
        (-(end_param - phi), -(start_param - phi))
    } else {
        (start_param - phi, end_param - phi)
    };
    Some(CadEntityKind::Ellipse {
        center: [c[0], c[1], z],
        major_axis: [a_vec[0], a_vec[1], 0.0],
        axis_ratio,
        start_param: out_sp,
        end_param: out_ep,
    })
}

fn bulge_arc_steps(
    p0: [f64; 2],
    p1: [f64; 2],
    bulge: f64,
) -> Option<([f64; 2], f64, f64, f64, usize)> {
    if !bulge.is_finite() || bulge.abs() <= 1.0e-9 {
        return None;
    }
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let chord = dx.hypot(dy);
    if !chord.is_finite() || chord <= 1.0e-9 {
        return None;
    }
    let theta = 4.0 * bulge.atan();
    let sin_half = (0.5 * theta).sin();
    if sin_half.abs() <= 1.0e-9 {
        return None;
    }
    let r = (0.5 * chord / sin_half).abs();
    let h = 0.5 * chord * (1.0 - bulge * bulge) / (2.0 * bulge);
    let cx = 0.5 * (p0[0] + p1[0]) + (-dy / chord) * h;
    let cy = 0.5 * (p0[1] + p1[1]) + (dx / chord) * h;
    let a0 = (p0[1] - cy).atan2(p0[0] - cx);
    let steps = ((theta.abs() / (std::f64::consts::PI / 16.0)).ceil() as usize).clamp(4, 64);
    Some(([cx, cy], r, a0, theta, steps))
}

fn map_polyline_vertices(
    vertices: &[CadPolylineVertex],
    closed: bool,
    xf: &Affine2d,
    mirrored: bool,
    total_vertices: &mut usize,
) -> Result<Vec<CadPolylineVertex>, AecError> {
    let has_bulge = vertices
        .iter()
        .any(|v| v.bulge.is_finite() && v.bulge.abs() > 1.0e-9);
    if xf.is_similarity() || !has_bulge || vertices.len() < 2 {
        reserve_vertices(total_vertices, vertices.len())?;
        return Ok(vertices
            .iter()
            .map(|v| {
                let p = xf.map_pt(v.x, v.y);
                CadPolylineVertex {
                    x: p[0],
                    y: p[1],
                    bulge: if mirrored { -v.bulge } else { v.bulge },
                }
            })
            .collect());
    }

    // Non-uniform scale or shear with bulged segments: tessellate in block space before `xf`.
    let n = vertices.len();
    let mut out_len = 0usize;
    for i in 0..n {
        out_len = out_len.saturating_add(1);
        let next = if i + 1 < n {
            Some(i + 1)
        } else if closed {
            Some(0)
        } else {
            None
        };
        if let Some(j) = next {
            if let Some((_, _, _, _, steps)) = bulge_arc_steps(
                [vertices[i].x, vertices[i].y],
                [vertices[j].x, vertices[j].y],
                vertices[i].bulge,
            ) {
                out_len = out_len.saturating_add(steps - 1);
            }
        }
    }
    reserve_vertices(total_vertices, out_len)?;

    let mut mapped = Vec::with_capacity(out_len);
    for i in 0..n {
        let p0 = xf.map_pt(vertices[i].x, vertices[i].y);
        mapped.push(CadPolylineVertex {
            x: p0[0],
            y: p0[1],
            bulge: 0.0,
        });
        let next = if i + 1 < n {
            Some(i + 1)
        } else if closed {
            Some(0)
        } else {
            None
        };
        if let Some(j) = next {
            if let Some(([cx, cy], r, a0, theta, steps)) = bulge_arc_steps(
                [vertices[i].x, vertices[i].y],
                [vertices[j].x, vertices[j].y],
                vertices[i].bulge,
            ) {
                for k in 1..steps {
                    let ang = a0 + theta * (k as f64) / (steps as f64);
                    let (sa, ca) = ang.sin_cos();
                    let pt = xf.map_pt(cx + r * ca, cy + r * sa);
                    mapped.push(CadPolylineVertex {
                        x: pt[0],
                        y: pt[1],
                        bulge: 0.0,
                    });
                }
            }
        }
    }
    Ok(mapped)
}

#[allow(clippy::too_many_arguments)]
fn emit_block_entities_recursive(
    out: &mut Vec<CadEntity>,
    entities: &[CadEntity],
    base_common: &CadEntityCommon,
    doc: &CadDocument,
    xf: &Affine2d,
    z: f64,
    dir: &ParsedBlockDirective,
    matched_override: &mut bool,
    depth: usize,
    total_block_visits: &mut usize,
    total_vertices: &mut usize,
    total_text_bytes: &mut usize,
    active_blocks: &mut Vec<String>,
) -> Result<(), AecError> {
    if depth > MAX_SHEET_BLOCK_DEPTH {
        return Ok(());
    }

    let s_eff = xf.uniform_scale();
    let mirrored = xf.det() < 0.0;
    let map_angle = |ang: f64| -> f64 {
        let v = xf.map_vec(ang.cos(), ang.sin());
        if v[0].hypot(v[1]) > 1.0e-12 {
            v[1].atan2(v[0])
        } else {
            ang
        }
    };

    for ent in entities {
        if ent.common.invisible
            || (ent.common.layer != "0" && is_layer_hidden(doc, &ent.common.layer))
        {
            continue;
        }
        let mut ent_common = ent.common.clone();
        ent_common.handle = 0;
        if ent_common.layer == "0" {
            ent_common.layer = base_common.layer.clone();
        }
        if matches!(ent_common.color, CadColor::ByBlock) {
            ent_common.color = base_common.color;
        }
        match &ent.kind {
            CadEntityKind::Line { start, end } => {
                let p0 = xf.map_pt(start[0], start[1]);
                let p1 = xf.map_pt(end[0], end[1]);
                push_bounded(
                    out,
                    CadEntity {
                        common: ent_common,
                        kind: CadEntityKind::Line {
                            start: [p0[0], p0[1], z],
                            end: [p1[0], p1[1], z],
                        },
                    },
                )?;
            }
            CadEntityKind::LwPolyline {
                closed,
                plinegen,
                const_width,
                vertices,
                ..
            } => {
                let mapped =
                    map_polyline_vertices(vertices, *closed, xf, mirrored, total_vertices)?;
                push_bounded(
                    out,
                    CadEntity {
                        common: ent_common,
                        kind: CadEntityKind::LwPolyline {
                            closed: *closed,
                            plinegen: *plinegen,
                            elevation: z,
                            const_width: (const_width * s_eff).abs(),
                            vertices: mapped,
                        },
                    },
                )?;
            }
            CadEntityKind::Circle { center, radius } => {
                let c = xf.map_pt(center[0], center[1]);
                let r = radius.abs();
                if xf.is_similarity() {
                    push_bounded(
                        out,
                        CadEntity {
                            common: ent_common,
                            kind: CadEntityKind::Circle {
                                center: [c[0], c[1], z],
                                radius: r * s_eff,
                            },
                        },
                    )?;
                } else if let Some(kind) = transform_conic_to_ellipse(
                    c,
                    z,
                    xf.map_vec(r, 0.0),
                    xf.map_vec(0.0, r),
                    0.0,
                    std::f64::consts::TAU,
                    true,
                ) {
                    push_bounded(
                        out,
                        CadEntity {
                            common: ent_common,
                            kind,
                        },
                    )?;
                }
            }
            CadEntityKind::Arc {
                center,
                radius,
                start_angle_rad,
                end_angle_rad,
            } => {
                let c = xf.map_pt(center[0], center[1]);
                let r = radius.abs();
                if xf.is_similarity() {
                    let a0 = map_angle(*start_angle_rad);
                    let a1 = map_angle(*end_angle_rad);
                    let (sa, ea) = if mirrored { (a1, a0) } else { (a0, a1) };
                    push_bounded(
                        out,
                        CadEntity {
                            common: ent_common,
                            kind: CadEntityKind::Arc {
                                center: [c[0], c[1], z],
                                radius: r * s_eff,
                                start_angle_rad: sa,
                                end_angle_rad: ea,
                            },
                        },
                    )?;
                } else {
                    let ea_ccw = if *end_angle_rad < *start_angle_rad {
                        *end_angle_rad + std::f64::consts::TAU
                    } else {
                        *end_angle_rad
                    };
                    if let Some(kind) = transform_conic_to_ellipse(
                        c,
                        z,
                        xf.map_vec(r, 0.0),
                        xf.map_vec(0.0, r),
                        *start_angle_rad,
                        ea_ccw,
                        false,
                    ) {
                        push_bounded(
                            out,
                            CadEntity {
                                common: ent_common,
                                kind,
                            },
                        )?;
                    }
                }
            }
            CadEntityKind::Ellipse {
                center,
                major_axis,
                axis_ratio,
                start_param,
                end_param,
            } => {
                let c = xf.map_pt(center[0], center[1]);
                let ratio = if axis_ratio.is_finite() && *axis_ratio > 0.0 {
                    axis_ratio.min(1.0)
                } else {
                    1.0
                };
                let u = xf.map_vec(major_axis[0], major_axis[1]);
                let v = xf.map_vec(-major_axis[1] * ratio, major_axis[0] * ratio);
                let is_full = (end_param - start_param).abs() >= std::f64::consts::TAU - 1.0e-6;
                if let Some(kind) =
                    transform_conic_to_ellipse(c, z, u, v, *start_param, *end_param, is_full)
                {
                    push_bounded(
                        out,
                        CadEntity {
                            common: ent_common,
                            kind,
                        },
                    )?;
                }
            }
            CadEntityKind::Spline {
                degree,
                closed,
                knots,
                control_points,
                fit_points,
            } => {
                let spline_cost = knots
                    .len()
                    .saturating_add(control_points.len())
                    .saturating_add(fit_points.len());
                reserve_vertices(total_vertices, spline_cost)?;
                let mapped_ctrl: Vec<[f64; 4]> = control_points
                    .iter()
                    .map(|p| {
                        let mp = xf.map_pt(p[0], p[1]);
                        [mp[0], mp[1], z, p[3]]
                    })
                    .collect();
                let mapped_fit: Vec<[f64; 3]> = fit_points
                    .iter()
                    .map(|p| {
                        let mp = xf.map_pt(p[0], p[1]);
                        [mp[0], mp[1], z]
                    })
                    .collect();
                push_bounded(
                    out,
                    CadEntity {
                        common: ent_common,
                        kind: CadEntityKind::Spline {
                            degree: *degree,
                            closed: *closed,
                            knots: knots.clone(),
                            control_points: mapped_ctrl,
                            fit_points: mapped_fit,
                        },
                    },
                )?;
            }
            CadEntityKind::Solid { corners, .. } => {
                let mut mapped = [[0.0; 2]; 4];
                for (i, c) in corners.iter().enumerate() {
                    mapped[i] = xf.map_pt(c[0], c[1]);
                }
                push_bounded(
                    out,
                    CadEntity {
                        common: ent_common,
                        kind: CadEntityKind::Solid {
                            elevation: z,
                            corners: mapped,
                        },
                    },
                )?;
            }
            CadEntityKind::Hatch {
                is_solid,
                hatch_style,
                pattern_name,
                loops,
                def_lines,
                ..
            } => {
                let mut mapped_loops = Vec::with_capacity(loops.len());
                for lp in loops {
                    let verts = map_polyline_vertices(
                        &lp.vertices,
                        lp.closed,
                        xf,
                        mirrored,
                        total_vertices,
                    )?;
                    mapped_loops.push(CadHatchLoop {
                        closed: lp.closed,
                        vertices: verts,
                    });
                }
                let def_line_cost: usize = def_lines
                    .iter()
                    .map(|dl| dl.dashes.len().saturating_add(1))
                    .sum();
                reserve_vertices(total_vertices, def_line_cost)?;
                let mapped_def_lines: Vec<CadHatchDefLine> = def_lines
                    .iter()
                    .map(|dl| CadHatchDefLine {
                        angle_rad: map_angle(dl.angle_rad),
                        base_pt: xf.map_pt(dl.base_pt[0], dl.base_pt[1]),
                        offset: xf.map_vec(dl.offset[0], dl.offset[1]),
                        dashes: dl.dashes.iter().map(|d| d * s_eff).collect(),
                    })
                    .collect();
                push_bounded(
                    out,
                    CadEntity {
                        common: ent_common,
                        kind: CadEntityKind::Hatch {
                            is_solid: *is_solid,
                            hatch_style: *hatch_style,
                            elevation: z,
                            pattern_name: pattern_name.clone(),
                            loops: mapped_loops,
                            def_lines: mapped_def_lines,
                        },
                    },
                )?;
            }
            CadEntityKind::Wipeout { boundary, .. } => {
                reserve_vertices(total_vertices, boundary.len())?;
                let mapped: Vec<[f64; 2]> =
                    boundary.iter().map(|p| xf.map_pt(p[0], p[1])).collect();
                push_bounded(
                    out,
                    CadEntity {
                        common: ent_common,
                        kind: CadEntityKind::Wipeout {
                            boundary: mapped,
                            elevation: z,
                        },
                    },
                )?;
            }
            CadEntityKind::Point { pos } => {
                let p = xf.map_pt(pos[0], pos[1]);
                push_bounded(
                    out,
                    CadEntity {
                        common: ent_common,
                        kind: CadEntityKind::Point {
                            pos: [p[0], p[1], z],
                        },
                    },
                )?;
            }
            CadEntityKind::Text {
                ins_pt,
                align_pt,
                height,
                rotation_rad,
                width_factor,
                oblique_rad,
                horiz_align,
                vert_align,
                style,
                raw_text,
            } => {
                let trimmed_raw = raw_text.trim();
                let substituted = dir.overrides.get(trimmed_raw).or_else(|| {
                    dir.overrides
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(trimmed_raw))
                        .map(|(_, v)| v)
                });
                let final_ref: &str = if let Some(val) = substituted {
                    *matched_override = true;
                    val.as_str()
                } else {
                    raw_text.as_str()
                };
                if final_ref.trim().is_empty() {
                    continue;
                }
                reserve_text_bytes(
                    total_text_bytes,
                    final_ref.len().saturating_add(style.len()),
                )?;
                let p_ins = xf.map_pt(ins_pt[0], ins_pt[1]);
                let p_align = xf.map_pt(align_pt[0], align_pt[1]);
                push_bounded(
                    out,
                    CadEntity {
                        common: ent_common,
                        kind: CadEntityKind::Text {
                            ins_pt: [p_ins[0], p_ins[1], z],
                            align_pt: p_align,
                            height: (height * s_eff).max(SHEET_MIN_EXTENT_EPS),
                            rotation_rad: map_angle(*rotation_rad),
                            width_factor: *width_factor,
                            oblique_rad: *oblique_rad,
                            horiz_align: *horiz_align,
                            vert_align: *vert_align,
                            style: style.clone(),
                            raw_text: final_ref.to_string(),
                        },
                    },
                )?;
            }
            CadEntityKind::MText {
                ins_pt,
                x_axis_dir,
                height,
                rect_width,
                attachment,
                style,
                raw_text,
            } => {
                let trimmed_raw = raw_text.trim();
                let substituted = dir.overrides.get(trimmed_raw).or_else(|| {
                    dir.overrides
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(trimmed_raw))
                        .map(|(_, v)| v)
                });
                let final_ref: &str = if let Some(val) = substituted {
                    *matched_override = true;
                    val.as_str()
                } else {
                    raw_text.as_str()
                };
                if final_ref.trim().is_empty() {
                    continue;
                }
                reserve_text_bytes(
                    total_text_bytes,
                    final_ref.len().saturating_add(style.len()),
                )?;
                let p = xf.map_pt(ins_pt[0], ins_pt[1]);
                let dir_in = if x_axis_dir[0].is_finite()
                    && x_axis_dir[1].is_finite()
                    && x_axis_dir[0].hypot(x_axis_dir[1]) > 1.0e-9
                {
                    [x_axis_dir[0], x_axis_dir[1]]
                } else {
                    [1.0, 0.0]
                };
                let mapped_dir = xf.map_vec(dir_in[0], dir_in[1]);
                let dir_len = mapped_dir[0].hypot(mapped_dir[1]);
                let norm_dir = if dir_len > 1.0e-9 {
                    [mapped_dir[0] / dir_len, mapped_dir[1] / dir_len, 0.0]
                } else {
                    [1.0, 0.0, 0.0]
                };
                push_bounded(
                    out,
                    CadEntity {
                        common: ent_common,
                        kind: CadEntityKind::MText {
                            ins_pt: [p[0], p[1], z],
                            x_axis_dir: norm_dir,
                            height: (height * s_eff).max(SHEET_MIN_EXTENT_EPS),
                            rect_width: (rect_width * s_eff).abs(),
                            attachment: *attachment,
                            style: style.clone(),
                            raw_text: final_ref.to_string(),
                        },
                    },
                )?;
            }
            CadEntityKind::Insert {
                block_name,
                ins_pt,
                scale,
                rotation_rad,
                num_cols,
                num_rows,
                col_spacing,
                row_spacing,
                attribs,
            } if depth < MAX_SHEET_BLOCK_DEPTH => {
                if let Some(child_blk) = find_block_ci(doc, block_name) {
                    let is_cycle = active_blocks
                        .iter()
                        .any(|anc| anc.eq_ignore_ascii_case(&child_blk.name));
                    if !is_cycle {
                        let cols = (*num_cols).clamp(1, 32) as usize;
                        let rows = (*num_rows).clamp(1, 32) as usize;
                        let cs = if col_spacing.is_finite() {
                            *col_spacing
                        } else {
                            0.0
                        };
                        let rs = if row_spacing.is_finite() {
                            *row_spacing
                        } else {
                            0.0
                        };
                        active_blocks.push(child_blk.name.clone());
                        let mut emitted = 0usize;
                        let mut grid_res: Result<(), AecError> = Ok(());
                        'grid: for r in 0..rows {
                            for c in 0..cols {
                                if emitted >= MAX_SHEET_MINSERT_INSTANCES {
                                    break 'grid;
                                }
                                if *total_block_visits >= MAX_SHEET_TOTAL_BLOCK_VISITS {
                                    grid_res = Err(AecError::InvalidPayload(
                                        "schedule table nested block visit budget exceeded",
                                    ));
                                    break 'grid;
                                }
                                *total_block_visits += 1;
                                emitted += 1;
                                let child_local = Affine2d::from_insert(
                                    child_blk.base_pt,
                                    *ins_pt,
                                    *scale,
                                    *rotation_rad,
                                    (c as f64) * cs,
                                    (r as f64) * rs,
                                );
                                let child_xf = child_local.then(xf);
                                if let Err(e) = emit_block_entities_recursive(
                                    out,
                                    &child_blk.entities,
                                    &ent_common,
                                    doc,
                                    &child_xf,
                                    z,
                                    dir,
                                    matched_override,
                                    depth + 1,
                                    total_block_visits,
                                    total_vertices,
                                    total_text_bytes,
                                    active_blocks,
                                ) {
                                    grid_res = Err(e);
                                    break 'grid;
                                }
                            }
                        }
                        active_blocks.pop();
                        grid_res?;
                    }
                }
                if !attribs.is_empty() {
                    emit_block_entities_recursive(
                        out,
                        attribs,
                        &ent_common,
                        doc,
                        xf,
                        z,
                        dir,
                        matched_override,
                        depth + 1,
                        total_block_visits,
                        total_vertices,
                        total_text_bytes,
                        active_blocks,
                    )?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_ttf_cell_metrics_use_per_family_ascii_tables_matching_vectorizer() {
        let doc = CadDocument::new("dwg");

        // Microsoft YaHei: 'A' = 0.704, 'M' = 0.977 -> 1.681 (NOT Noto Sans SC 0.574 + 0.770 = 1.344).
        let yahei = estimate_cell_line_metrics(&doc, "", "", "Microsoft YaHei", "AM");
        assert!(
            (yahei.total_norm_adv - 1.681).abs() < 1.0e-6,
            "Microsoft YaHei 'AM' must measure 1.681 em (matching vectorizer), got {:.6}",
            yahei.total_norm_adv
        );

        // Extensionless / filename aliases must resolve identically ("msyh.ttc" -> Microsoft YaHei).
        let yahei_alias = estimate_cell_line_metrics(&doc, "msyh.ttc", "", "", "AM");
        assert!(
            (yahei_alias.total_norm_adv - 1.681).abs() < 1.0e-6,
            "msyh.ttc 'AM' must measure 1.681 em, got {:.6}",
            yahei_alias.total_norm_adv
        );

        // Microsoft YaHei Light: "6F(" = 0.556 + 0.502 + 0.305 = 1.363.
        let yahei_light = estimate_cell_line_metrics(&doc, "msyhl", "", "", "6F(");
        assert!(
            (yahei_light.total_norm_adv - 1.363).abs() < 1.0e-6,
            "Microsoft YaHei Light '6F(' must measure 1.363 em, got {:.6}",
            yahei_light.total_norm_adv
        );

        // DengXian: "AM" = 0.636 + 0.865 = 1.501.
        let deng = estimate_cell_line_metrics(&doc, "", "", "DengXian", "AM");
        assert!(
            (deng.total_norm_adv - 1.501).abs() < 1.0e-6,
            "DengXian 'AM' must measure 1.501 em, got {:.6}",
            deng.total_norm_adv
        );

        // DengXian Light: "AM" = 0.629 + 0.833 = 1.462.
        let deng_light = estimate_cell_line_metrics(&doc, "dengl", "", "", "AM");
        assert!(
            (deng_light.total_norm_adv - 1.462).abs() < 1.0e-6,
            "DengXian Light 'AM' must measure 1.462 em, got {:.6}",
            deng_light.total_norm_adv
        );

        // Arial Narrow: "AM" = 0.547 + 0.683 = 1.230.
        let arial_n = estimate_cell_line_metrics(&doc, "arialn", "", "", "AM");
        assert!(
            (arial_n.total_norm_adv - 1.230).abs() < 1.0e-6,
            "Arial Narrow 'AM' must measure 1.230 em, got {:.6}",
            arial_n.total_norm_adv
        );
    }
}
