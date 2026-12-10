//! CAD `LTYPE` pattern loader and symmetric dash/gap/dot expander.
//!
//! Honors `$LTSCALE`, `entity.ltscale`, `PSLTSCALE == 1`, and `PLINEGEN`.
//! Marks zero-length dot elements with `is_dot = true` (`LINE_FLAG_DOT_POINT`),
//! safely skips complex embedded shapes/text (`74 != 0`) while preserving total
//! pattern period `40`, and enforces a segment safety valve.

use std::collections::HashMap;
use std::path::Path;
use xcad_dwg_sandbox::ir::CadComplexLinetypeElement;
use xcad_dwg_sandbox::{CadLinetype, CadLinetypeElement};

/// Maximum number of line segments emitted by linetype expansion for a single polyline.
pub const MAX_LTYPE_SEGMENTS: usize = 2_048;
/// Whole-path dash guard: a path longer than this many effective pattern periods renders as
/// continuous segments instead of exploding into tens of thousands of micro dashes.
pub const MAX_DASH_PERIODS_PER_PATH: f64 = 2_000.0;

/// Returns `true` when the total polyline length exceeds `MAX_DASH_PERIODS_PER_PATH` periods.
fn exceeds_dash_period_cap(points: &[[f64; 2]], period: f64) -> bool {
    let total: f64 = points
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .filter(|d| d.is_finite())
        .sum();
    total / period > MAX_DASH_PERIODS_PER_PATH
}

/// Returns `true` when a whole-entity polyline of length `total_len` exceeds
/// `MAX_DASH_PERIODS_PER_PATH` effective periods under `linetype` and must fall back to continuous
/// rendering (used by per-edge `PLINEGEN = 0` polyline loops so total periods stay capped).
#[must_use]
pub fn path_exceeds_dash_period_cap(
    total_len: f64,
    linetype: Option<&CadLinetype>,
    complex_elems: Option<&[Option<CadComplexLinetypeElement>]>,
    effective_scale: f64,
) -> bool {
    let Some(lt) = linetype else {
        return false;
    };
    let Some((_, period)) = prepare_pattern_with_complex(lt, complex_elems, effective_scale) else {
        return false;
    };
    total_len.is_finite() && (total_len / period) > MAX_DASH_PERIODS_PER_PATH
}
/// Maximum number of embedded complex text placements per polyline (prevents text bombs).
pub const MAX_LTYPE_TEXTS: usize = 512;
/// Maximum UTF-8 byte length kept for a single embedded complex linetype text string.
pub const MAX_LTYPE_SINGLE_TEXT_BYTES: usize = 256;
/// Maximum cumulative UTF-8 text bytes emitted across all placements of a single polyline.
pub const MAX_LTYPE_TEXT_BYTES: usize = 65_536;

/// Per-entity cumulative budget for embedded complex-linetype text placements and UTF-8 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinetypeTextBudget {
    pub remaining_texts: usize,
    pub remaining_bytes: usize,
}

impl Default for LinetypeTextBudget {
    fn default() -> Self {
        Self {
            remaining_texts: MAX_LTYPE_TEXTS,
            remaining_bytes: MAX_LTYPE_TEXT_BYTES,
        }
    }
}

impl LinetypeTextBudget {
    #[inline]
    fn try_consume(&mut self, text_byte_len: usize) -> bool {
        if self.remaining_texts == 0 || text_byte_len > self.remaining_bytes {
            return false;
        }
        self.remaining_texts -= 1;
        self.remaining_bytes -= text_byte_len;
        true
    }
}

/// Truncates `text` to at most `max_bytes` UTF-8 bytes on a valid character boundary.
#[must_use]
pub fn truncate_ltype_text(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A single expanded line or dot segment produced by linetype expansion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyledSegment {
    pub p0: [f64; 2],
    pub p1: [f64; 2],
    /// `true` for zero-length dot elements (`LINE_FLAG_DOT_POINT`).
    pub is_dot: bool,
}

/// A single embedded complex `LTYPE` text placement evaluated at the end cursor of its element.
/// References `CadDocument::linetype_complex_elements` by `spec_idx` to avoid cloning strings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComplexTextPlacement {
    /// Cursor position `(ax, ay)` at the end of the complex element.
    pub cursor_pos: [f64; 2],
    /// Local segment tangent angle `theta_seg` in radians.
    pub seg_angle_rad: f64,
    /// Raw DXF group `74` complex flag bitmask (`0x01` abs rot, `0x02` text, `0x04` shape, `0x08` upright).
    pub complex_flag: u16,
    /// Index into `CadDocument::linetype_complex_elements` slice for this linetype.
    pub spec_idx: usize,
}

/// Combined output of linetype expansion: drawn dash/dot segments plus embedded complex text placements.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExpandedLinetype {
    pub segments: Vec<StyledSegment>,
    pub texts: Vec<ComplexTextPlacement>,
}

/// A positive dash or dot arc-length interval `[s0, s1]` along a polyline path (used for variable-width polylines).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyledSpan {
    pub s0: f64,
    pub s1: f64,
    pub is_dot: bool,
}

/// Combined output of arc-length span linetype expansion for variable-width polylines.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExpandedLinetypeSpans {
    pub spans: Vec<StyledSpan>,
    pub texts: Vec<ComplexTextPlacement>,
}

/// Registry of named CAD linetypes (merged from open `.lin` defaults and drawing table).
#[derive(Clone, Debug, Default)]
pub struct LinetypeTable {
    entries: HashMap<String, CadLinetype>,
}

impl LinetypeTable {
    /// Creates a table pre-populated with built-in/open standard linetypes.
    #[must_use]
    pub fn with_defaults() -> Self {
        let mut tbl = Self::default();
        if let Some(lin_text) = load_default_lin_text() {
            tbl.load_lin_str(&lin_text);
        }
        // Guarantee core patterns exist even if running outside repo working directory.
        tbl.entries
            .entry("CONTINUOUS".to_string())
            .or_insert_with(|| CadLinetype {
                name: "CONTINUOUS".to_string(),
                pattern_length: 0.0,
                elements: Vec::new(),
            });
        tbl.entries
            .entry("DASHED".to_string())
            .or_insert_with(|| CadLinetype {
                name: "DASHED".to_string(),
                pattern_length: 19.05,
                elements: vec![
                    CadLinetypeElement {
                        length: 12.7,
                        complex_flag: 0,
                    },
                    CadLinetypeElement {
                        length: -6.35,
                        complex_flag: 0,
                    },
                ],
            });
        tbl
    }

    /// Inserts or overrides linetypes from a drawing's `LTYPE` table.
    pub fn extend_from_doc(&mut self, linetypes: &[CadLinetype]) {
        for lt in linetypes {
            if !lt.name.trim().is_empty() {
                self.entries
                    .insert(lt.name.trim().to_ascii_uppercase(), lt.clone());
            }
        }
    }

    /// Parses standard `.lin` definitions into this table.
    pub fn load_lin_str(&mut self, content: &str) {
        let mut pending_name: Option<String> = None;
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            if let Some(rest) = line.strip_prefix('*') {
                let name = rest
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_uppercase();
                pending_name = if name.is_empty() { None } else { Some(name) };
            } else if let Some(name) = pending_name.take() {
                if let Some(rest) = line.strip_prefix("A,").or_else(|| line.strip_prefix("a,")) {
                    let mut elements = Vec::new();
                    let mut total_len = 0.0f64;
                    for token in rest.split(',') {
                        let t = token.trim();
                        if t.starts_with('[') || t.ends_with(']') {
                            // Complex embedded shape/text token: skip safely.
                            continue;
                        }
                        if let Ok(v) = t.parse::<f64>() {
                            if v.is_finite() {
                                total_len += v.abs();
                                elements.push(CadLinetypeElement {
                                    length: v,
                                    complex_flag: 0,
                                });
                            }
                        }
                    }
                    self.entries.insert(
                        name.clone(),
                        CadLinetype {
                            name,
                            pattern_length: total_len,
                            elements,
                        },
                    );
                }
            }
        }
    }

    /// Looks up a linetype definition by case-insensitive name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&CadLinetype> {
        let trimmed = name.trim();
        if !trimmed.bytes().any(|b| b.is_ascii_lowercase()) {
            self.entries.get(trimmed)
        } else {
            self.entries.get(&trimmed.to_ascii_uppercase())
        }
    }
}

fn load_default_lin_text() -> Option<String> {
    let rel = Path::new("assets")
        .join("patterns-open")
        .join("xcad-standard.lin");
    let mut roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    roots.push(Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf());
    for root in roots {
        let mut cur = Some(root.as_path());
        for _ in 0..5 {
            let Some(dir) = cur else {
                break;
            };
            let cand = dir.join(&rel);
            if cand.is_file() {
                if let Ok(text) = std::fs::read_to_string(&cand) {
                    return Some(text);
                }
            }
            cur = dir.parent();
        }
    }
    None
}

/// Computes the effective linetype scale factor honoring `$LTSCALE`, `entity.ltscale`,
/// and `PSLTSCALE` inside a paper-space viewport.
#[must_use]
pub fn compute_effective_ltscale(
    doc_ltscale: f64,
    entity_ltscale: f64,
    in_paper_viewport: bool,
    psltscale: bool,
    viewport_scale_f64: f64,
) -> f64 {
    let base = (if doc_ltscale.is_finite() && doc_ltscale > 0.0 {
        doc_ltscale
    } else {
        1.0
    }) * (if entity_ltscale.is_finite() && entity_ltscale > 0.0 {
        entity_ltscale
    } else {
        1.0
    });
    if in_paper_viewport {
        if psltscale {
            // PSLTSCALE == 1: pattern units stay constant in paper space, i.e. model period scaled by 1/viewport_scale.
            base
        } else {
            // PSLTSCALE == 0: pattern scales proportionally with model geometry in paper space.
            let s = if viewport_scale_f64.is_finite() && viewport_scale_f64 > 1.0e-9 {
                viewport_scale_f64
            } else {
                1.0
            };
            base * s
        }
    } else {
        base
    }
}

#[derive(Clone, Copy)]
struct PreparedElem {
    /// Positive = dash, `0.0` = dot (only when `complex_flag == 0`), negative = open gap.
    /// For `complex_flag != 0`, always `<= 0.0` so gaps are never bridged by dashes or dots.
    length: f64,
    complex_flag: u16,
    complex_idx: usize,
    text_byte_len: usize,
}

/// Sanitizes linetype elements, preserving complex element metadata and total period `40`.
/// Returns `None` if the linetype is effectively continuous.
fn prepare_pattern_with_complex(
    lt: &CadLinetype,
    complex_elems: Option<&[Option<CadComplexLinetypeElement>]>,
    scale: f64,
) -> Option<(Vec<PreparedElem>, f64)> {
    if !scale.is_finite() || scale <= 1.0e-9 || lt.elements.is_empty() {
        return None;
    }
    let mut elems = Vec::with_capacity(lt.elements.len());
    let mut has_gap_or_dot = false;
    let mut elem_sum = 0.0f64;

    for (idx, e) in lt.elements.iter().enumerate() {
        if !e.length.is_finite() {
            continue;
        }
        let scaled = e.length * scale;
        let spec = complex_elems
            .and_then(|v| v.get(idx))
            .and_then(|o| o.as_ref());
        if e.complex_flag != 0 {
            let gap = scaled.abs();
            let text_byte_len = spec
                .map(|s| truncate_ltype_text(&s.text, MAX_LTYPE_SINGLE_TEXT_BYTES).len())
                .unwrap_or(0);
            let has_text = (e.complex_flag & 0x02) != 0 && text_byte_len > 0;
            if gap > 1.0e-12 || has_text {
                elems.push(PreparedElem {
                    length: -gap,
                    complex_flag: e.complex_flag,
                    complex_idx: idx,
                    text_byte_len,
                });
                elem_sum += gap;
                has_gap_or_dot = true;
            }
            continue;
        }
        if scaled <= 0.0 {
            has_gap_or_dot = true;
        }
        elems.push(PreparedElem {
            length: scaled,
            complex_flag: 0,
            complex_idx: idx,
            text_byte_len: 0,
        });
        elem_sum += scaled.abs();
    }

    if !has_gap_or_dot || elems.is_empty() {
        return None;
    }

    let declared_period = if lt.pattern_length.is_finite() && lt.pattern_length > 0.0 {
        lt.pattern_length * scale
    } else {
        elem_sum
    };

    // Preserve declared total period `40` if skipped complex elements left a shortfall.
    if declared_period > elem_sum + 1.0e-9 {
        elems.push(PreparedElem {
            length: -(declared_period - elem_sum),
            complex_flag: 0,
            complex_idx: usize::MAX,
            text_byte_len: 0,
        });
    }

    let period = declared_period.max(elem_sum);
    if !period.is_finite() || period <= 1.0e-9 {
        return None;
    }
    Some((elems, period))
}

/// Returns `true` if the linetype has an active dash/gap/dot pattern at `effective_scale`.
#[must_use]
pub fn is_patterned_linetype(linetype: Option<&CadLinetype>, effective_scale: f64) -> bool {
    is_patterned_linetype_with_complex(linetype, None, effective_scale)
}

/// Returns `true` if the linetype has an active dash/gap/dot/complex-text pattern at `effective_scale`.
#[must_use]
pub fn is_patterned_linetype_with_complex(
    linetype: Option<&CadLinetype>,
    complex_elems: Option<&[Option<CadComplexLinetypeElement>]>,
    effective_scale: f64,
) -> bool {
    linetype.is_some_and(|lt| {
        prepare_pattern_with_complex(lt, complex_elems, effective_scale).is_some()
    })
}

/// Expands a 2D polyline according to a CAD linetype definition, returning only drawn segments.
///
/// - When `plinegen == true`, pattern progresses continuously across the entire polyline.
/// - When `plinegen == false`, each edge is symmetrically balanced independently.
/// - Guarantees finite segment count `<= MAX_LTYPE_SEGMENTS` and endpoint conservation.
#[must_use]
pub fn expand_linetype_polyline(
    points: &[[f64; 2]],
    linetype: Option<&CadLinetype>,
    effective_scale: f64,
    plinegen: bool,
) -> Vec<StyledSegment> {
    expand_linetype_polyline_with_complex(points, linetype, None, effective_scale, plinegen)
        .segments
}

/// Expands a 2D polyline according to a CAD linetype definition, emitting both drawn dash/dot
/// segments and embedded complex text placements while keeping negative/shape gaps open.
#[must_use]
pub fn expand_linetype_polyline_with_complex(
    points: &[[f64; 2]],
    linetype: Option<&CadLinetype>,
    complex_elems: Option<&[Option<CadComplexLinetypeElement>]>,
    effective_scale: f64,
    plinegen: bool,
) -> ExpandedLinetype {
    let mut text_budget = LinetypeTextBudget::default();
    expand_linetype_polyline_with_complex_budget(
        points,
        linetype,
        complex_elems,
        effective_scale,
        plinegen,
        &mut text_budget,
    )
}

/// Expands a 2D polyline according to a CAD linetype definition while deducting embedded complex
/// text placements and UTF-8 bytes from a caller-provided per-entity `text_budget`.
#[must_use]
pub fn expand_linetype_polyline_with_complex_budget(
    points: &[[f64; 2]],
    linetype: Option<&CadLinetype>,
    complex_elems: Option<&[Option<CadComplexLinetypeElement>]>,
    effective_scale: f64,
    plinegen: bool,
    text_budget: &mut LinetypeTextBudget,
) -> ExpandedLinetype {
    if points.len() < 2 {
        return ExpandedLinetype::default();
    }
    let continuous = || -> ExpandedLinetype {
        let segments = points
            .windows(2)
            .filter_map(|w| {
                if w[0][0].is_finite()
                    && w[0][1].is_finite()
                    && w[1][0].is_finite()
                    && w[1][1].is_finite()
                {
                    Some(StyledSegment {
                        p0: w[0],
                        p1: w[1],
                        is_dot: false,
                    })
                } else {
                    None
                }
            })
            .collect();
        ExpandedLinetype {
            segments,
            texts: Vec::new(),
        }
    };

    let Some(lt) = linetype else {
        return continuous();
    };
    let Some((elems, period)) = prepare_pattern_with_complex(lt, complex_elems, effective_scale)
    else {
        return continuous();
    };
    if exceeds_dash_period_cap(points, period) {
        return continuous();
    }

    if plinegen {
        expand_continuous_path(points, &elems, period, text_budget)
    } else {
        let mut out = ExpandedLinetype::default();
        let edge_count = points.len() - 1;
        for (edge_idx, w) in points.windows(2).enumerate() {
            let remaining_edges = edge_count - edge_idx;
            if out.segments.len() + remaining_edges >= MAX_LTYPE_SEGMENTS {
                // Safety valve: emit all remaining edges as continuous segments so the polyline
                // tail is never silently dropped.
                for tail in points[edge_idx..].windows(2) {
                    if tail[0][0].is_finite()
                        && tail[0][1].is_finite()
                        && tail[1][0].is_finite()
                        && tail[1][1].is_finite()
                    {
                        out.segments.push(StyledSegment {
                            p0: tail[0],
                            p1: tail[1],
                            is_dot: false,
                        });
                    }
                }
                break;
            }
            let budget =
                MAX_LTYPE_SEGMENTS.saturating_sub(out.segments.len() + remaining_edges - 1);
            let sub = expand_single_segment(w[0], w[1], &elems, period, budget.max(1), text_budget);
            out.segments.extend(sub.segments);
            out.texts.extend(sub.texts);
        }
        out
    }
}

/// Expands a polyline path into arc-length dash/dot intervals `[s0, s1]` plus embedded complex
/// text placements (used to split variable-width polylines across positive dashes while keeping
/// negative gaps hollow).
#[must_use]
pub fn expand_linetype_path_spans(
    points: &[[f64; 2]],
    linetype: Option<&CadLinetype>,
    complex_elems: Option<&[Option<CadComplexLinetypeElement>]>,
    effective_scale: f64,
) -> ExpandedLinetypeSpans {
    let mut text_budget = LinetypeTextBudget::default();
    expand_linetype_path_spans_with_budget(
        points,
        linetype,
        complex_elems,
        effective_scale,
        &mut text_budget,
    )
}

/// Expands a polyline path into arc-length dash/dot intervals while deducting embedded complex
/// text placements and UTF-8 bytes from a caller-provided per-entity `text_budget`.
#[must_use]
pub fn expand_linetype_path_spans_with_budget(
    points: &[[f64; 2]],
    linetype: Option<&CadLinetype>,
    complex_elems: Option<&[Option<CadComplexLinetypeElement>]>,
    effective_scale: f64,
    text_budget: &mut LinetypeTextBudget,
) -> ExpandedLinetypeSpans {
    if points.len() < 2 {
        return ExpandedLinetypeSpans::default();
    }
    let mut cum_len = Vec::with_capacity(points.len());
    cum_len.push(0.0f64);
    let mut total_len = 0.0f64;
    for w in points.windows(2) {
        if !w[0][0].is_finite()
            || !w[0][1].is_finite()
            || !w[1][0].is_finite()
            || !w[1][1].is_finite()
        {
            return ExpandedLinetypeSpans::default();
        }
        let d = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
        total_len += d;
        cum_len.push(total_len);
    }
    if !total_len.is_finite() || total_len <= 1.0e-12 {
        return ExpandedLinetypeSpans::default();
    }

    let full_span = || ExpandedLinetypeSpans {
        spans: vec![StyledSpan {
            s0: 0.0,
            s1: total_len,
            is_dot: false,
        }],
        texts: Vec::new(),
    };

    let Some(lt) = linetype else {
        return full_span();
    };
    let Some((elems, period)) = prepare_pattern_with_complex(lt, complex_elems, effective_scale)
    else {
        return full_span();
    };
    if total_len / period > MAX_DASH_PERIODS_PER_PATH {
        return full_span();
    }

    let drawn_per_cycle = elems
        .iter()
        .filter(|e| e.complex_flag == 0 && e.length >= 0.0)
        .count()
        .max(1);
    let est_segs = (total_len / period).ceil() * (drawn_per_cycle as f64) + 2.0;
    if total_len < period || !est_segs.is_finite() || est_segs > (MAX_LTYPE_SEGMENTS as f64) {
        return full_span();
    }

    let first_dash = elems
        .first()
        .filter(|e| e.complex_flag == 0 && e.length > 0.0)
        .map(|e| e.length)
        .unwrap_or(0.0);
    let n_cycles = ((total_len - first_dash).max(0.0) / period).floor() as usize;
    if n_cycles == 0 {
        return full_span();
    }

    let sample_pos_and_angle = |dist: f64| -> ([f64; 2], f64) {
        let d = dist.clamp(0.0, total_len);
        let idx = match cum_len.binary_search_by(|v| v.total_cmp(&d)) {
            Ok(i) => i.min(points.len().saturating_sub(2)),
            Err(i) => i.saturating_sub(1).min(points.len().saturating_sub(2)),
        };
        let p0 = points[idx];
        let p1 = points[idx + 1];
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let seg_start = cum_len[idx];
        let seg_len = (cum_len[idx + 1] - seg_start).max(1.0e-12);
        let t = ((d - seg_start) / seg_len).clamp(0.0, 1.0);
        ([p0[0] + dx * t, p0[1] + dy * t], dy.atan2(dx))
    };

    let interior_len = (n_cycles as f64) * period + first_dash;
    let end_pad = ((total_len - interior_len) * 0.5).max(0.0);
    let mut out = ExpandedLinetypeSpans::default();
    let mut cursor = 0.0f64;

    let lead_end = (end_pad + first_dash).min(total_len);
    if lead_end > 1.0e-12 {
        out.spans.push(StyledSpan {
            s0: 0.0,
            s1: lead_end,
            is_dot: false,
        });
        cursor = lead_end;
    }

    for cycle in 0..n_cycles {
        let start_idx = if cycle == 0 && first_dash > 0.0 { 1 } else { 0 };
        for e in &elems[start_idx..] {
            if out.spans.len() >= MAX_LTYPE_SEGMENTS {
                return out;
            }
            if e.complex_flag != 0 {
                cursor = (cursor + (-e.length)).min(total_len);
                if (e.complex_flag & 0x02) != 0
                    && e.text_byte_len > 0
                    && text_budget.try_consume(e.text_byte_len)
                {
                    let (cursor_pos, seg_angle_rad) = sample_pos_and_angle(cursor);
                    out.texts.push(ComplexTextPlacement {
                        cursor_pos,
                        seg_angle_rad,
                        complex_flag: e.complex_flag,
                        spec_idx: e.complex_idx,
                    });
                }
            } else if e.length > 0.0 {
                let next = (cursor + e.length).min(total_len);
                if next > cursor + 1.0e-12 {
                    out.spans.push(StyledSpan {
                        s0: cursor,
                        s1: next,
                        is_dot: false,
                    });
                }
                cursor = next;
            } else if e.length == 0.0 {
                out.spans.push(StyledSpan {
                    s0: cursor,
                    s1: cursor,
                    is_dot: true,
                });
            } else {
                cursor = (cursor + (-e.length)).min(total_len);
            }
        }
        if cycle + 1 == n_cycles && first_dash > 0.0 {
            let tail_start = cursor.min(total_len);
            if total_len - tail_start > 1.0e-12 {
                out.spans.push(StyledSpan {
                    s0: tail_start,
                    s1: total_len,
                    is_dot: false,
                });
                cursor = total_len;
            }
        }
    }

    if total_len - cursor > 1.0e-12 && end_pad > 1.0e-12 {
        out.spans.push(StyledSpan {
            s0: cursor,
            s1: total_len,
            is_dot: false,
        });
    }
    if out.spans.is_empty() {
        return full_span();
    }
    out
}

/// Expands a single straight segment `[p0, p1]` with AutoCAD `'A'` symmetric endpoint balance.
fn expand_single_segment(
    p0: [f64; 2],
    p1: [f64; 2],
    elems: &[PreparedElem],
    period: f64,
    budget: usize,
    text_budget: &mut LinetypeTextBudget,
) -> ExpandedLinetype {
    if !p0[0].is_finite() || !p0[1].is_finite() || !p1[0].is_finite() || !p1[1].is_finite() {
        return ExpandedLinetype::default();
    }
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let total_len = (dx * dx + dy * dy).sqrt();
    if !total_len.is_finite() || total_len <= 1.0e-12 {
        return ExpandedLinetype::default();
    }

    // If segment is shorter than one pattern period or would blow the segment safety valve,
    // emit a single continuous segment conserving exact endpoints.
    let drawn_per_cycle = elems
        .iter()
        .filter(|e| e.complex_flag == 0 && e.length >= 0.0)
        .count()
        .max(1);
    let est_cycles = (total_len / period).ceil();
    let est_segs = est_cycles * (drawn_per_cycle as f64) + 2.0;
    if total_len < period
        || !est_segs.is_finite()
        || est_segs > (budget.min(MAX_LTYPE_SEGMENTS) as f64)
    {
        return ExpandedLinetype {
            segments: vec![StyledSegment {
                p0,
                p1,
                is_dot: false,
            }],
            texts: Vec::new(),
        };
    }

    let first_dash = elems
        .first()
        .filter(|e| e.complex_flag == 0 && e.length > 0.0)
        .map(|e| e.length)
        .unwrap_or(0.0);
    // Pattern interior repeats `(n_cycles)` full periods plus a trailing first_dash;
    // split the leftover symmetrically into equal end caps so both ends match identically.
    let usable = (total_len - first_dash).max(0.0);
    let n_cycles = (usable / period).floor() as usize;
    if n_cycles == 0 {
        return ExpandedLinetype {
            segments: vec![StyledSegment {
                p0,
                p1,
                is_dot: false,
            }],
            texts: Vec::new(),
        };
    }

    let seg_angle_rad = dy.atan2(dx);
    let interior_len = (n_cycles as f64) * period + first_dash;
    let end_pad = ((total_len - interior_len) * 0.5).max(0.0);

    let sample = |t: f64| -> [f64; 2] {
        let u = (t / total_len).clamp(0.0, 1.0);
        [p0[0] + dx * u, p0[1] + dy * u]
    };

    let mut out = ExpandedLinetype::default();
    let mut cursor = 0.0f64;

    // Leading symmetric cap + first dash merged cleanly into one continuous dash if first_dash > 0.
    let lead_dash_end = (end_pad + first_dash).min(total_len);
    if lead_dash_end > 1.0e-12 {
        out.segments.push(StyledSegment {
            p0,
            p1: sample(lead_dash_end),
            is_dot: false,
        });
        cursor = lead_dash_end;
    } else if end_pad > 0.0 {
        out.segments.push(StyledSegment {
            p0,
            p1: sample(end_pad),
            is_dot: false,
        });
        cursor = end_pad;
    }

    // Emit `n_cycles` interior cycles starting from element index 1 (since index 0 was merged into lead).
    for cycle in 0..n_cycles {
        let start_idx = if cycle == 0 && first_dash > 0.0 { 1 } else { 0 };
        for e in &elems[start_idx..] {
            if out.segments.len() + 1 >= budget {
                // Safety valve: close cleanly to `p1`.
                out.segments.push(StyledSegment {
                    p0: sample(cursor),
                    p1,
                    is_dot: false,
                });
                return out;
            }
            if e.complex_flag != 0 {
                cursor = (cursor + (-e.length)).min(total_len);
                if (e.complex_flag & 0x02) != 0
                    && e.text_byte_len > 0
                    && text_budget.try_consume(e.text_byte_len)
                {
                    out.texts.push(ComplexTextPlacement {
                        cursor_pos: sample(cursor),
                        seg_angle_rad,
                        complex_flag: e.complex_flag,
                        spec_idx: e.complex_idx,
                    });
                }
            } else if e.length > 0.0 {
                let next = (cursor + e.length).min(total_len);
                out.segments.push(StyledSegment {
                    p0: sample(cursor),
                    p1: sample(next),
                    is_dot: false,
                });
                cursor = next;
            } else if e.length == 0.0 {
                let pt = sample(cursor);
                out.segments.push(StyledSegment {
                    p0: pt,
                    p1: pt,
                    is_dot: true,
                });
            } else {
                cursor = (cursor + (-e.length)).min(total_len);
            }
        }
        // On last cycle, append final dash + trailing end_pad merged cleanly to exact `p1`.
        if cycle + 1 == n_cycles && first_dash > 0.0 {
            let tail_start = cursor.min(total_len);
            if total_len - tail_start > 1.0e-12 {
                out.segments.push(StyledSegment {
                    p0: sample(tail_start),
                    p1,
                    is_dot: false,
                });
                cursor = total_len;
            }
        }
    }

    // Trailing symmetric cap when first element was not a positive dash.
    if total_len - cursor > 1.0e-12 && end_pad > 1.0e-12 {
        out.segments.push(StyledSegment {
            p0: sample(cursor),
            p1,
            is_dot: false,
        });
    }

    if out.segments.is_empty() {
        out.segments.push(StyledSegment {
            p0,
            p1,
            is_dot: false,
        });
    }
    out
}

/// Expands a multi-vertex polyline continuously (`PLINEGEN == 1`) with symmetric endpoint balance.
fn expand_continuous_path(
    points: &[[f64; 2]],
    elems: &[PreparedElem],
    period: f64,
    text_budget: &mut LinetypeTextBudget,
) -> ExpandedLinetype {
    let mut cum_len = Vec::with_capacity(points.len());
    cum_len.push(0.0f64);
    let mut total_len = 0.0f64;
    for w in points.windows(2) {
        if !w[0][0].is_finite()
            || !w[0][1].is_finite()
            || !w[1][0].is_finite()
            || !w[1][1].is_finite()
        {
            return ExpandedLinetype::default();
        }
        let d = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
        total_len += d;
        cum_len.push(total_len);
    }
    if !total_len.is_finite() || total_len <= 1.0e-12 {
        return ExpandedLinetype::default();
    }

    let continuous = || ExpandedLinetype {
        segments: points
            .windows(2)
            .map(|w| StyledSegment {
                p0: w[0],
                p1: w[1],
                is_dot: false,
            })
            .collect(),
        texts: Vec::new(),
    };

    let drawn_per_cycle = elems
        .iter()
        .filter(|e| e.complex_flag == 0 && e.length >= 0.0)
        .count()
        .max(1);
    let est_segs = (total_len / period).ceil() * (drawn_per_cycle as f64) + (points.len() as f64);
    if total_len < period || !est_segs.is_finite() || est_segs > (MAX_LTYPE_SEGMENTS as f64) {
        return continuous();
    }

    let sample_at = |dist: f64| -> [f64; 2] {
        let d = dist.clamp(0.0, total_len);
        let idx = match cum_len.binary_search_by(|v| v.total_cmp(&d)) {
            Ok(i) => i.min(points.len() - 1),
            Err(i) => i.saturating_sub(1).min(points.len() - 2),
        };
        if idx + 1 >= points.len() {
            return points[points.len() - 1];
        }
        let seg_start = cum_len[idx];
        let seg_len = (cum_len[idx + 1] - seg_start).max(1.0e-12);
        let t = ((d - seg_start) / seg_len).clamp(0.0, 1.0);
        [
            points[idx][0] + (points[idx + 1][0] - points[idx][0]) * t,
            points[idx][1] + (points[idx + 1][1] - points[idx][1]) * t,
        ]
    };

    let sample_angle_at = |dist: f64| -> f64 {
        let d = dist.clamp(0.0, total_len);
        let idx = match cum_len.binary_search_by(|v| v.total_cmp(&d)) {
            Ok(i) => i.min(points.len().saturating_sub(2)),
            Err(i) => i.saturating_sub(1).min(points.len().saturating_sub(2)),
        };
        let dx = points[idx + 1][0] - points[idx][0];
        let dy = points[idx + 1][1] - points[idx][1];
        dy.atan2(dx)
    };

    let emit_span = |out: &mut Vec<StyledSegment>, s0: f64, s1: f64| {
        if s1 <= s0 + 1.0e-12 {
            return;
        }
        let mut cur = s0;
        for idx in 0..points.len() - 1 {
            let e0 = cum_len[idx];
            let e1 = cum_len[idx + 1];
            if e1 <= cur + 1.0e-12 {
                continue;
            }
            if e0 >= s1 - 1.0e-12 {
                break;
            }
            let a = cur.max(e0);
            let b = s1.min(e1);
            if b > a + 1.0e-12 && out.len() < MAX_LTYPE_SEGMENTS {
                out.push(StyledSegment {
                    p0: sample_at(a),
                    p1: sample_at(b),
                    is_dot: false,
                });
            }
            cur = b;
            if cur >= s1 - 1.0e-12 {
                break;
            }
        }
    };

    let first_dash = elems
        .first()
        .filter(|e| e.complex_flag == 0 && e.length > 0.0)
        .map(|e| e.length)
        .unwrap_or(0.0);
    let n_cycles = ((total_len - first_dash).max(0.0) / period).floor() as usize;
    if n_cycles == 0 {
        return continuous();
    }
    let interior_len = (n_cycles as f64) * period + first_dash;
    let end_pad = ((total_len - interior_len) * 0.5).max(0.0);

    let mut out = ExpandedLinetype::default();
    let mut cursor = 0.0f64;

    let lead_end = (end_pad + first_dash).min(total_len);
    if lead_end > 1.0e-12 {
        emit_span(&mut out.segments, 0.0, lead_end);
        cursor = lead_end;
    }

    for cycle in 0..n_cycles {
        let start_idx = if cycle == 0 && first_dash > 0.0 { 1 } else { 0 };
        for e in &elems[start_idx..] {
            if out.segments.len() >= MAX_LTYPE_SEGMENTS {
                return out;
            }
            if e.complex_flag != 0 {
                cursor = (cursor + (-e.length)).min(total_len);
                if (e.complex_flag & 0x02) != 0
                    && e.text_byte_len > 0
                    && text_budget.try_consume(e.text_byte_len)
                {
                    out.texts.push(ComplexTextPlacement {
                        cursor_pos: sample_at(cursor),
                        seg_angle_rad: sample_angle_at(cursor),
                        complex_flag: e.complex_flag,
                        spec_idx: e.complex_idx,
                    });
                }
            } else if e.length > 0.0 {
                let next = (cursor + e.length).min(total_len);
                emit_span(&mut out.segments, cursor, next);
                cursor = next;
            } else if e.length == 0.0 {
                let pt = sample_at(cursor);
                out.segments.push(StyledSegment {
                    p0: pt,
                    p1: pt,
                    is_dot: true,
                });
            } else {
                cursor = (cursor + (-e.length)).min(total_len);
            }
        }
        if cycle + 1 == n_cycles && first_dash > 0.0 {
            emit_span(&mut out.segments, cursor, total_len);
            cursor = total_len;
        }
    }

    if total_len - cursor > 1.0e-12 && end_pad > 1.0e-12 {
        emit_span(&mut out.segments, cursor, total_len);
    }

    if out.segments.is_empty() {
        return continuous();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn loads_standard_lin_and_expands_dots_and_complex_elements() {
        let tbl = LinetypeTable::with_defaults();
        let dashdot = tbl.get("DASHDOT").expect("DASHDOT must be loaded");
        let segs = expand_linetype_polyline(&[[0.0, 0.0], [100.0, 0.0]], Some(dashdot), 1.0, false);
        assert!(
            segs.iter().any(|s| s.is_dot),
            "DASHDOT must emit dot segments"
        );
        assert!((segs.first().unwrap().p0[0] - 0.0).abs() < 1e-9);
        assert!((segs.last().unwrap().p1[0] - 100.0).abs() < 1e-9);

        // Complex linetype element (74 != 0) skipped while preserving total pattern period 40.
        let complex_lt = CadLinetype {
            name: "GAS_LINE".to_string(),
            pattern_length: 20.0,
            elements: vec![
                CadLinetypeElement {
                    length: 10.0,
                    complex_flag: 0,
                },
                CadLinetypeElement {
                    length: -5.0,
                    complex_flag: 2, // embedded text (74 = 2)
                },
                CadLinetypeElement {
                    length: -5.0,
                    complex_flag: 0,
                },
            ],
        };
        let csegs =
            expand_linetype_polyline(&[[0.0, 0.0], [100.0, 0.0]], Some(&complex_lt), 1.0, false);
        assert!(csegs.len() >= 4);
        assert!((csegs.first().unwrap().p0[0] - 0.0).abs() < 1e-9);
        assert!((csegs.last().unwrap().p1[0] - 100.0).abs() < 1e-9);
    }

    #[test]
    fn r20_path_longer_than_2000_periods_falls_back_to_continuous() {
        let lt = CadLinetype {
            name: "R20_DASH".to_string(),
            pattern_length: 1.0,
            elements: vec![
                CadLinetypeElement {
                    length: 0.6,
                    complex_flag: 0,
                },
                CadLinetypeElement {
                    length: -0.4,
                    complex_flag: 0,
                },
            ],
        };
        // 300 edges x 10 units = 3,000 periods (> 2,000): whole path emits continuous edges.
        let long: Vec<[f64; 2]> = (0..=300).map(|i| [f64::from(i) * 10.0, 0.0]).collect();
        let segs = expand_linetype_polyline(&long, Some(&lt), 1.0, false);
        assert_eq!(
            segs.len(),
            300,
            "3,000-period path must fall back to continuous"
        );
        for (s, w) in segs.iter().zip(long.windows(2)) {
            assert!(!s.is_dot && s.p0 == w[0] && s.p1 == w[1]);
        }
        let spans = expand_linetype_path_spans(&long, Some(&lt), None, 1.0);
        assert_eq!(
            spans.spans.len(),
            1,
            "3,000-period span path must be one full span"
        );

        // 100 edges x 10 units = 1,000 periods (<= 2,000): still dashed.
        let short: Vec<[f64; 2]> = (0..=100).map(|i| [f64::from(i) * 10.0, 0.0]).collect();
        assert!(expand_linetype_polyline(&short, Some(&lt), 1.0, false).len() > 100);
    }

    #[test]
    fn long_dashed_grid_line_remains_dashed_under_segment_cap() {
        let tbl = LinetypeTable::with_defaults();
        let dashed = tbl.get("DASHED").expect("DASHED must be loaded");
        // 10,000-unit grid line with DASHED period 19.05 (~525 dashes) must NOT collapse to solid.
        let segs =
            expand_linetype_polyline(&[[0.0, 0.0], [10_000.0, 0.0]], Some(dashed), 1.0, false);
        assert!(
            segs.len() > 400 && segs.len() <= MAX_LTYPE_SEGMENTS,
            "expected ~525 dashes, got {}",
            segs.len()
        );
        let segs_cont =
            expand_linetype_polyline(&[[0.0, 0.0], [10_000.0, 0.0]], Some(dashed), 1.0, true);
        assert!(
            segs_cont.len() > 400 && segs_cont.len() <= MAX_LTYPE_SEGMENTS,
            "expected ~525 dashes in PLINEGEN mode, got {}",
            segs_cont.len()
        );
    }

    // P-04: LTYPE symmetry, endpoint conservation, and segment safety valve.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p04_linetype_symmetry_endpoint_conservation_and_safety_valve(
            len in 0.1f64..100_000.0f64,
            dash in 0.5f64..50.0f64,
            gap in 0.5f64..50.0f64,
            scale in 0.001f64..100.0f64,
            with_dot in any::<bool>(),
            plinegen in any::<bool>(),
        ) {
            let mut elems = vec![
                CadLinetypeElement { length: dash, complex_flag: 0 },
                CadLinetypeElement { length: -gap, complex_flag: 0 },
            ];
            let mut period = dash + gap;
            if with_dot {
                elems.push(CadLinetypeElement { length: 0.0, complex_flag: 0 });
                elems.push(CadLinetypeElement { length: -gap, complex_flag: 0 });
                period += gap;
            }
            let lt = CadLinetype {
                name: "PROP_TEST".to_string(),
                pattern_length: period,
                elements: elems,
            };
            let segs = expand_linetype_polyline(&[[0.0, 0.0], [len, 0.0]], Some(&lt), scale, plinegen);
            prop_assert!(!segs.is_empty());
            prop_assert!(segs.len() <= MAX_LTYPE_SEGMENTS);

            // Endpoint conservation: first segment starts at 0.0, last ends at len.
            let first = segs.first().unwrap();
            let last = segs.last().unwrap();
            prop_assert!((first.p0[0] - 0.0).abs() < 1e-6);
            prop_assert!((last.p1[0] - len).abs() < 1e-6);

            // Symmetry check: leading and trailing dash lengths match within tolerance.
            let lead_len = (first.p1[0] - first.p0[0]).abs();
            let trail_len = (last.p1[0] - last.p0[0]).abs();
            prop_assert!(
                (lead_len - trail_len).abs() <= 1e-4 * len.max(1.0),
                "asymmetric end caps: lead={lead_len}, trail={trail_len}, len={len}"
            );

            for s in &segs {
                prop_assert!(s.p0[0].is_finite() && s.p0[1].is_finite());
                prop_assert!(s.p1[0].is_finite() && s.p1[1].is_finite());
            }
        }
    }
}
