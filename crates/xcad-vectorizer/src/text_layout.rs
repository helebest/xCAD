//! Mixed Latin/CJK single-channel text routing (`LIN0 ⊕ TXT0`) with `ttf-parser` `hmtx` metrics,
//! `±85°` oblique shear clamping, `TEXT` `72/73` alignment, `MTEXT` `1..9` attachment, and `StackStyle`.

use std::path::Path;
use ttf_parser::Face;
use xcad_dwg_sandbox::{
    build_xcad_simplex_shx, decode_mtext, decode_single_line_text,
    decode_single_line_text_for_font, is_cjk_char, wrap_mtext_block, DecodedTextBlock,
    DecodedTextSpan, ShxEvalState, ShxFont, StackStyle,
};

/// Maximum permitted oblique shear angle in degrees (`±85°`).
pub const MAX_OBLIQUE_DEG: f64 = 85.0;

/// Per-character oriented parallelogram in local/world text coordinates (for `CHR0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoutedCharBox {
    pub origin: [f64; 2],
    pub adv_u: [f64; 2],
    pub height_v: [f64; 2],
}

/// Logical searchable paragraph run spanning both SHX and TTF characters (`1:1` with `char_boxes`).
#[derive(Clone, Debug, PartialEq)]
pub struct RoutedSearchRun {
    pub text: String,
    pub char_boxes: Vec<RoutedCharBox>,
}

/// Single-channel routed text output: every glyph goes strictly into EITHER `shx_strokes` (`LIN0`)
/// OR `ttf_runs` (`TXT0`), never both, while `search_runs` captures the unified searchable text
/// and per-character oriented parallelograms across both channels.
#[derive(Clone, Debug, Default)]
pub struct RoutedTextOutput {
    pub shx_strokes: Vec<RoutedStroke>,
    pub ttf_runs: Vec<RoutedTtfRun>,
    pub search_runs: Vec<RoutedSearchRun>,
}

/// A single SHX vector stroke in world/layout coordinates (destined for `LIN0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoutedStroke {
    pub p0: [f64; 2],
    pub p1: [f64; 2],
    pub color_aci_override: Option<u8>,
}

/// A single CJK/TTF glyph run in world/layout coordinates (destined for `TXT0`).
#[derive(Clone, Debug, PartialEq)]
pub struct RoutedTtfRun {
    pub anchor: [f64; 2],
    pub basis_u: [f64; 2],
    pub basis_v: [f64; 2],
    /// Run advance length in multiples of `basis_u` (used for accurate rotated/mirrored bounds).
    pub advance_units: f64,
    pub text: String,
    pub font_name: String,
    pub decor_flags: u8,
    pub color_aci_override: Option<u8>,
}

/// Font resources shared across a vectorization pass (open SHX + SIL OFL CJK TTF).
pub struct TextFontResources {
    pub shx_font: ShxFont,
    cjk_ttf_bytes: Option<Vec<u8>>,
    pub cjk_font_name: String,
}

impl Default for TextFontResources {
    fn default() -> Self {
        Self::load_open_assets()
    }
}

impl TextFontResources {
    /// Loads `assets/fonts-open/xcad-simplex.shx` and uses the compiled compact Noto Sans SC
    /// per-mille metrics table (`cjk_metrics_table.rs`) with graceful fallback.
    #[must_use]
    pub fn load_open_assets() -> Self {
        let shx_font = locate_open_asset("xcad-simplex.shx")
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| ShxFont::parse(&b).ok())
            .unwrap_or_else(|| {
                ShxFont::parse(&build_xcad_simplex_shx()).expect("built-in simplex SHX is valid")
            });

        Self {
            shx_font,
            cjk_ttf_bytes: None,
            cjk_font_name: "NotoSansSC-xCAD".to_string(),
        }
    }

    /// Reads the normalized horizontal advance (`hmtx` advance / `units_per_em`) of `ch`:
    /// 1. Custom uploaded TrueType font via `ttf-parser` when attached;
    /// 2. Compiled compact Noto Sans SC Regular (400) `hmtx` metrics table (`< 8 KiB`);
    /// 3. Standard fallback (`1.0 em` for CJK ideographs, `0.62 em` otherwise).
    #[must_use]
    pub fn ttf_char_advance(&self, ch: char) -> f64 {
        if let Some(bytes) = &self.cjk_ttf_bytes {
            if let Ok(face) = Face::parse(bytes, 0) {
                let upem = f64::from(face.units_per_em().max(1));
                if let Some(gid) = face.glyph_index(ch) {
                    if let Some(adv) = face.glyph_hor_advance(gid) {
                        let norm = f64::from(adv) / upem;
                        if norm.is_finite() && norm > 0.05 {
                            return norm;
                        }
                    }
                }
            }
        }
        if let Some(norm) = crate::cjk_metrics_table::lookup_cjk_advance_norm(ch) {
            return norm;
        }
        if is_cjk_char(ch) {
            1.0
        } else {
            0.62
        }
    }

    /// Returns `true` if `ch` must be routed to `LIN0` (SHX) rather than `TXT0` (TTF/CJK).
    /// This predicate enforces strict XOR (`LIN0 ⊕ TXT0`) per character.
    #[must_use]
    pub fn routes_to_shx(&self, ch: char) -> bool {
        if is_cjk_char(ch) {
            return false;
        }
        self.shx_font.has_glyph(ch as u32)
    }

    /// Style-aware XOR routing predicate: when `prefer_ttf_ascii` is `true` (TrueType CJK/TTF
    /// `STYLE`), printable ASCII (`0x20..=0x7E`) routes to `TXT0` with proportional half-width
    /// metrics instead of wide monospaced SHX strokes.
    #[must_use]
    pub fn routes_to_shx_with_mode(&self, ch: char, prefer_ttf_ascii: bool) -> bool {
        if prefer_ttf_ascii && (0x20..=0x7E).contains(&(ch as u32)) {
            return false;
        }
        self.routes_to_shx(ch)
    }

    fn measure_char_advance(&self, ch: char, prefer_ttf_ascii: bool) -> f64 {
        if self.routes_to_shx_with_mode(ch, prefer_ttf_ascii) {
            self.shx_font
                .eval_glyph(ch as u32)
                .map(|g| g.advance)
                .unwrap_or(0.6)
        } else {
            self.ttf_char_advance(ch)
        }
    }
}

/// Returns `true` when a `STYLE` resolves to a TrueType / OpenType font (non-empty `ttf_family`
/// or `.ttf`/`.ttc`/`.otf` / common CJK TrueType font stem), indicating printable ASCII should
/// use proportional half-width TrueType metrics instead of SHX stroke widths.
#[must_use]
pub fn is_truetype_cjk_style(font_file: &str, ttf_family: &str) -> bool {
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
    let stem = lower.rsplit(['/', '\\']).next().unwrap_or(&lower);
    matches!(
        stem,
        "simhei"
            | "simsun"
            | "nsimsun"
            | "msyh"
            | "msyhbd"
            | "kaiti"
            | "simkai"
            | "fangsong"
            | "simfang"
            | "stsong"
            | "stheiti"
            | "stkaiti"
            | "stfangso"
            | "deng"
            | "dengb"
            | "dengl"
            | "noto sans sc"
            | "source han sans sc"
            | "microsoft yahei"
            | "黑体"
            | "宋体"
            | "新宋体"
            | "微软雅黑"
            | "楷体"
            | "仿宋"
    )
}

fn locate_open_asset(filename: &str) -> Option<std::path::PathBuf> {
    let rel = Path::new("assets").join("fonts-open").join(filename);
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
                return Some(cand);
            }
            cur = dir.parent();
        }
    }
    None
}

/// Clamps an oblique angle in radians strictly to `[-85°, +85°]` so `tan(oblique)` never blows up.
#[must_use]
pub fn clamp_oblique_rad(rad: f64) -> f64 {
    let limit = MAX_OBLIQUE_DEG.to_radians();
    if !rad.is_finite() {
        return 0.0;
    }
    rad.clamp(-limit, limit)
}

fn format_span_text(span: &DecodedTextSpan) -> String {
    if let Some((num, den, kind)) = &span.stacked {
        match kind {
            StackStyle::Horizontal | StackStyle::Diagonal => format!("{num}/{den}"),
            StackStyle::Tolerance => format!("{num} {den}"),
        }
    } else {
        span.text.clone()
    }
}

fn inline_font_prefers_ttf(font_override: Option<&str>, base_prefer_ttf: bool) -> bool {
    let Some(raw) = font_override.map(str::trim).filter(|s| !s.is_empty()) else {
        return base_prefer_ttf;
    };
    let lower = raw.to_ascii_lowercase();
    if lower.ends_with(".shx") {
        return false;
    }
    if lower.ends_with(".ttf")
        || lower.ends_with(".ttc")
        || lower.ends_with(".otf")
        || !raw.contains('.')
        || is_truetype_cjk_style(raw, "")
    {
        return true;
    }
    base_prefer_ttf
}

fn measure_paragraph_width(
    fonts: &TextFontResources,
    para: &[DecodedTextSpan],
    h0: f64,
    wf0: f64,
    prefer_ttf_ascii: bool,
) -> f64 {
    let mut w = 0.0f64;
    let inv_h = 1.0 / fonts.shx_font.above.max(1.0);
    let mut shx_state = ShxEvalState::default();
    for span in para {
        let span_prefer_ttf = inline_font_prefers_ttf(span.style.font.as_deref(), prefer_ttf_ascii);
        let eff_h = span.style.abs_height.unwrap_or(h0).clamp(1.0e-4, 1.0e6)
            * span.style.height_factor.clamp(0.05, 50.0);
        let eff_wf = (wf0 * span.style.width_factor * span.style.tracking).clamp(0.05, 20.0);
        let text = format_span_text(span);
        if span.style.circled_chars > 0 && !text.is_empty() {
            shx_state = ShxEvalState::default();
            w += 1.4 * eff_h * eff_wf;
            continue;
        }
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if fonts.routes_to_shx_with_mode(ch, span_prefer_ttf) {
                let prev_x_norm = shx_state.pen_x * inv_h;
                if let Some(g) =
                    fonts
                        .shx_font
                        .eval_glyph_with_state(ch as u32, &mut shx_state, None)
                {
                    let dx_norm = shx_state.pen_x * inv_h - prev_x_norm;
                    let adv = if dx_norm > 0.0 || g.strokes.is_empty() {
                        dx_norm.max(0.0)
                    } else {
                        g.advance
                    };
                    w += adv * eff_h * eff_wf;
                }
            } else {
                shx_state = ShxEvalState::default();
                w += fonts.ttf_char_advance(ch) * eff_h * eff_wf;
            }
        }
    }
    w
}

/// Horizontal text justification mode shared by `TEXT` (`72`) and `MTEXT` (`1..9`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HorizAlign {
    Left,
    Center,
    Right,
}

/// Estimates the total rendered horizontal advance width of a single-line CAD text string.
#[must_use]
pub fn measure_single_line_text_width(
    fonts: &TextFontResources,
    raw_text: &str,
    style_font: &str,
    prefer_ttf_ascii: bool,
    codepage_enc: &'static xcad_dwg_sandbox::Encoding,
    height: f64,
    width_factor: f64,
) -> f64 {
    let h0 = if height.is_finite() && height > 1.0e-6 {
        height
    } else {
        2.5
    };
    let wf0 = if width_factor.is_finite() && width_factor > 0.05 {
        width_factor.clamp(0.05, 20.0)
    } else {
        1.0
    };
    let block = decode_single_line_text_for_font(raw_text, style_font, codepage_enc);
    block
        .paragraphs
        .first()
        .map(|p| measure_paragraph_width(fonts, p, h0, wf0, prefer_ttf_ascii))
        .unwrap_or(0.0)
}

/// Layouts and routes a CAD single-line `TEXT` entity using font-aware `%%` decoding
/// (`style_font` + `codepage_enc`), honoring `horiz_align` (`72`), `vert_align` (`73`), and `align_pt`.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn route_single_line_text_for_style(
    fonts: &TextFontResources,
    raw_text: &str,
    style_font: &str,
    codepage_enc: &'static xcad_dwg_sandbox::Encoding,
    ins_pt: [f64; 2],
    align_pt: [f64; 2],
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    horiz_align: u16,
    vert_align: u16,
) -> RoutedTextOutput {
    route_single_line_text_for_style_with_ttf(
        fonts,
        raw_text,
        style_font,
        is_truetype_cjk_style(style_font, ""),
        codepage_enc,
        ins_pt,
        align_pt,
        height,
        rotation_rad,
        width_factor,
        oblique_rad,
        horiz_align,
        vert_align,
    )
}

/// Layouts and routes a CAD single-line `TEXT` entity with explicit TrueType ASCII mode control.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn route_single_line_text_for_style_with_ttf(
    fonts: &TextFontResources,
    raw_text: &str,
    style_font: &str,
    prefer_ttf_ascii: bool,
    codepage_enc: &'static xcad_dwg_sandbox::Encoding,
    ins_pt: [f64; 2],
    align_pt: [f64; 2],
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    horiz_align: u16,
    vert_align: u16,
) -> RoutedTextOutput {
    let block = decode_single_line_text_for_font(raw_text, style_font, codepage_enc);
    route_single_line_block_aligned(
        fonts,
        &block,
        ins_pt,
        align_pt,
        height,
        rotation_rad,
        width_factor,
        oblique_rad,
        horiz_align,
        vert_align,
        prefer_ttf_ascii,
    )
}

/// Layouts and routes a CAD single-line `TEXT` entity into XOR `LIN0` / `TXT0` channels,
/// honoring `horiz_align` (`72`), `vert_align` (`73`), and `align_pt` (`11/21`).
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn route_single_line_text_aligned(
    fonts: &TextFontResources,
    raw_text: &str,
    ins_pt: [f64; 2],
    align_pt: [f64; 2],
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    horiz_align: u16,
    vert_align: u16,
) -> RoutedTextOutput {
    let block = decode_single_line_text(raw_text);
    route_single_line_block_aligned(
        fonts,
        &block,
        ins_pt,
        align_pt,
        height,
        rotation_rad,
        width_factor,
        oblique_rad,
        horiz_align,
        vert_align,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn route_single_line_block_aligned(
    fonts: &TextFontResources,
    block: &DecodedTextBlock,
    ins_pt: [f64; 2],
    align_pt: [f64; 2],
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    horiz_align: u16,
    vert_align: u16,
    prefer_ttf_ascii: bool,
) -> RoutedTextOutput {
    let h0 = if height.is_finite() && height > 1.0e-6 {
        height
    } else {
        2.5
    };
    let wf0 = if width_factor.is_finite() && width_factor > 0.05 {
        width_factor.clamp(0.05, 20.0)
    } else {
        1.0
    };

    // Determine effective anchor, rotation, width factor, and alignment from DXF 72/73.
    let mut eff_rot = if rotation_rad.is_finite() {
        rotation_rad
    } else {
        0.0
    };
    let mut eff_h = h0;
    let mut eff_wf = wf0;
    let mut h_align = HorizAlign::Left;
    let mut y_shift = 0.0f64;

    let anchor = if horiz_align == 0 && vert_align == 0 {
        ins_pt
    } else if horiz_align == 3 || horiz_align == 5 {
        // Aligned (3) or Fit (5): span from ins_pt to align_pt.
        let dx = align_pt[0] - ins_pt[0];
        let dy = align_pt[1] - ins_pt[1];
        let span_len = (dx * dx + dy * dy).sqrt();
        if span_len > 1.0e-6 {
            eff_rot = dy.atan2(dx);
            let natural_w = block
                .paragraphs
                .first()
                .map(|p| measure_paragraph_width(fonts, p, h0, wf0, prefer_ttf_ascii))
                .unwrap_or(0.0);
            if natural_w > 1.0e-6 {
                let ratio = (span_len / natural_w).clamp(0.05, 20.0);
                if horiz_align == 3 {
                    eff_h *= ratio;
                } else {
                    eff_wf *= ratio;
                }
            }
        }
        ins_pt
    } else {
        h_align = match horiz_align {
            1 | 4 => HorizAlign::Center,
            2 => HorizAlign::Right,
            _ => HorizAlign::Left,
        };
        y_shift = match (horiz_align, vert_align) {
            (4, _) | (_, 2) => -0.5 * eff_h, // Middle
            (_, 3) => -eff_h,                // Top
            (_, 1) => 0.2 * eff_h,           // Bottom
            _ => 0.0,                        // Baseline
        };
        align_pt
    };

    let (sin_r, cos_r) = eff_rot.sin_cos();
    let shifted_anchor = [anchor[0] - sin_r * y_shift, anchor[1] + cos_r * y_shift];

    route_decoded_block(
        fonts,
        block,
        shifted_anchor,
        eff_h,
        eff_rot,
        eff_wf,
        oblique_rad,
        1.0,
        h_align,
        prefer_ttf_ascii,
    )
}

/// Convenience wrapper for baseline-left single-line `TEXT`.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn route_single_line_text(
    fonts: &TextFontResources,
    raw_text: &str,
    anchor: [f64; 2],
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
) -> RoutedTextOutput {
    route_single_line_text_aligned(
        fonts,
        raw_text,
        anchor,
        anchor,
        height,
        rotation_rad,
        width_factor,
        oblique_rad,
        0,
        0,
    )
}

/// Layouts and routes a CAD `MTEXT` entity (with fixed-width `41` wrapping, CJK per-char wrap,
/// and full 9-point attachment `1..=9`) into XOR `LIN0` / `TXT0` channels.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn route_mtext(
    fonts: &TextFontResources,
    raw_text: &str,
    anchor: [f64; 2],
    height: f64,
    rect_width: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    attachment: u16,
) -> RoutedTextOutput {
    route_mtext_with_ttf(
        fonts,
        raw_text,
        anchor,
        height,
        rect_width,
        rotation_rad,
        width_factor,
        oblique_rad,
        attachment,
        false,
    )
}

/// Layouts and routes a CAD `MTEXT` entity with explicit TrueType ASCII mode control.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn route_mtext_with_ttf(
    fonts: &TextFontResources,
    raw_text: &str,
    anchor: [f64; 2],
    height: f64,
    rect_width: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    attachment: u16,
    prefer_ttf_ascii: bool,
) -> RoutedTextOutput {
    let decoded = decode_mtext(raw_text);
    let mut wrapped_paragraphs = Vec::new();
    let mut line_para_groups = Vec::new();
    for (src_idx, para) in decoded.paragraphs.iter().enumerate() {
        let single = DecodedTextBlock {
            paragraphs: vec![para.clone()],
        };
        let sub_wrapped = wrap_mtext_block(&single, height, rect_width);
        for line in sub_wrapped.paragraphs {
            wrapped_paragraphs.push(line);
            line_para_groups.push(src_idx);
        }
    }
    if wrapped_paragraphs.is_empty() {
        wrapped_paragraphs.push(Vec::new());
        line_para_groups.push(0);
    }
    let wrapped = DecodedTextBlock {
        paragraphs: wrapped_paragraphs,
    };

    let line_step = height.max(0.01) * 1.45;
    let total_lines = wrapped.paragraphs.len().max(1) as f64;
    let (sin_r, cos_r) = rotation_rad.sin_cos();
    let up = [-sin_r, cos_r];
    let y_shift = match attachment {
        1..=3 => -height,                                              // Top
        4..=6 => (total_lines - 1.0) * 0.5 * line_step - height * 0.5, // Middle
        _ => (total_lines - 1.0) * line_step,                          // Bottom
    };
    let h_align = match attachment {
        2 | 5 | 8 => HorizAlign::Center,
        3 | 6 | 9 => HorizAlign::Right,
        _ => HorizAlign::Left,
    };
    let start_anchor = [anchor[0] + up[0] * y_shift, anchor[1] + up[1] * y_shift];

    route_decoded_block_grouped(
        fonts,
        &wrapped,
        Some(&line_para_groups),
        start_anchor,
        height,
        rotation_rad,
        width_factor,
        oblique_rad,
        1.45,
        h_align,
        prefer_ttf_ascii,
    )
}

#[allow(clippy::too_many_arguments)]
fn route_decoded_block(
    fonts: &TextFontResources,
    block: &DecodedTextBlock,
    anchor: [f64; 2],
    base_height: f64,
    rotation_rad: f64,
    base_width_factor: f64,
    base_oblique_rad: f64,
    line_spacing_factor: f64,
    h_align: HorizAlign,
    prefer_ttf_ascii: bool,
) -> RoutedTextOutput {
    route_decoded_block_grouped(
        fonts,
        block,
        None,
        anchor,
        base_height,
        rotation_rad,
        base_width_factor,
        base_oblique_rad,
        line_spacing_factor,
        h_align,
        prefer_ttf_ascii,
    )
}

#[allow(clippy::too_many_arguments)]
fn route_decoded_block_grouped(
    fonts: &TextFontResources,
    block: &DecodedTextBlock,
    line_para_groups: Option<&[usize]>,
    anchor: [f64; 2],
    base_height: f64,
    rotation_rad: f64,
    base_width_factor: f64,
    base_oblique_rad: f64,
    line_spacing_factor: f64,
    h_align: HorizAlign,
    prefer_ttf_ascii: bool,
) -> RoutedTextOutput {
    let mut out = RoutedTextOutput::default();
    let h0 = if base_height.is_finite() && base_height > 1.0e-6 {
        base_height
    } else {
        2.5
    };
    let wf0 = if base_width_factor.is_finite() && base_width_factor > 0.05 {
        base_width_factor.clamp(0.05, 20.0)
    } else {
        1.0
    };
    let rot = if rotation_rad.is_finite() {
        rotation_rad
    } else {
        0.0
    };
    let (sin_r, cos_r) = rot.sin_cos();
    let dir_u = [cos_r, sin_r];
    let dir_v = [-sin_r, cos_r];

    let line_step = h0 * line_spacing_factor;

    let mut active_group: Option<usize> = None;
    let mut grouped_search_text = String::new();
    let mut grouped_char_boxes: Vec<RoutedCharBox> = Vec::new();

    for (line_idx, para) in block.paragraphs.iter().enumerate() {
        let group_id = line_para_groups
            .and_then(|g| g.get(line_idx).copied())
            .unwrap_or(line_idx);
        if active_group != Some(group_id) {
            if !grouped_search_text.is_empty() {
                debug_assert_eq!(
                    grouped_search_text.chars().count(),
                    grouped_char_boxes.len()
                );
                out.search_runs.push(RoutedSearchRun {
                    text: core::mem::take(&mut grouped_search_text),
                    char_boxes: core::mem::take(&mut grouped_char_boxes),
                });
            }
            active_group = Some(group_id);
        }
        let line_w = match h_align {
            HorizAlign::Left => 0.0,
            HorizAlign::Center | HorizAlign::Right => {
                measure_paragraph_width(fonts, para, h0, wf0, prefer_ttf_ascii)
            }
        };
        let mut cursor_x = match h_align {
            HorizAlign::Left => 0.0,
            HorizAlign::Center => -0.5 * line_w,
            HorizAlign::Right => -line_w,
        };
        let line_y = -(line_idx as f64) * line_step;
        let inv_shx_h = 1.0 / fonts.shx_font.above.max(1.0);
        let mut shx_state = ShxEvalState::default();
        let mut para_search_text = String::new();
        let mut para_char_boxes: Vec<RoutedCharBox> = Vec::new();

        for span in para {
            let span_prefer_ttf =
                inline_font_prefers_ttf(span.style.font.as_deref(), prefer_ttf_ascii);
            let eff_h = span.style.abs_height.unwrap_or(h0).clamp(1.0e-4, 1.0e6)
                * span.style.height_factor.clamp(0.05, 50.0);
            let eff_wf = (wf0 * span.style.width_factor * span.style.tracking).clamp(0.05, 20.0);
            let eff_oblique =
                clamp_oblique_rad(base_oblique_rad + span.style.oblique_deg.to_radians());
            let shear = eff_oblique.tan();
            let decor_flags = u8::from(span.style.underline)
                | (u8::from(span.style.overline) << 1)
                | (u8::from(span.style.strikethrough) << 2);
            let span_y = line_y + span.style.baseline_shift_ratio * h0;

            let text_str = format_span_text(span);
            let span_start_x = cursor_x;

            if span.style.circled_chars > 0 && !text_str.is_empty() {
                shx_state = ShxEvalState::default();
                // Circled axis number (`%%146..%%151`): emit enclosing circle + centered scaled text.
                let radius = 0.6 * eff_h;
                let cx = cursor_x + radius * eff_wf + 0.1 * eff_h * eff_wf;
                let cy = span_y + 0.5 * eff_h;
                let to_world_pt = |lx: f64, ly: f64| -> [f64; 2] {
                    [
                        anchor[0] + dir_u[0] * lx + dir_v[0] * ly,
                        anchor[1] + dir_u[1] * lx + dir_v[1] * ly,
                    ]
                };
                const CIRCLE_SEGS: usize = 24;
                for seg_i in 0..CIRCLE_SEGS {
                    let a0 = core::f64::consts::TAU * (seg_i as f64) / (CIRCLE_SEGS as f64);
                    let a1 = core::f64::consts::TAU * ((seg_i + 1) as f64) / (CIRCLE_SEGS as f64);
                    let p0 = to_world_pt(cx + radius * eff_wf * a0.cos(), cy + radius * a0.sin());
                    let p1 = to_world_pt(cx + radius * eff_wf * a1.cos(), cy + radius * a1.sin());
                    out.shx_strokes.push(RoutedStroke {
                        p0,
                        p1,
                        color_aci_override: span.style.color_aci,
                    });
                }

                let inner_scale = match span.style.circled_chars {
                    1 => 0.78,
                    2 => 0.58,
                    _ => 0.44,
                };
                let inner_h = eff_h * inner_scale;
                let inner_w: f64 = text_str
                    .chars()
                    .filter(|c| !c.is_control())
                    .map(|c| fonts.measure_char_advance(c, span_prefer_ttf) * inner_h * eff_wf)
                    .sum();
                let mut inner_x = cx - 0.5 * inner_w;
                let inner_y = cy - 0.5 * inner_h;

                for ch in text_str.chars() {
                    if ch.is_control() {
                        continue;
                    }
                    let char_origin = to_world_pt(inner_x, inner_y);
                    let height_v = [
                        (dir_v[0] + dir_u[0] * shear) * inner_h,
                        (dir_v[1] + dir_u[1] * shear) * inner_h,
                    ];
                    if fonts.routes_to_shx_with_mode(ch, span_prefer_ttf) {
                        if let Some(glyph) = fonts.shx_font.eval_glyph(ch as u32) {
                            for s in &glyph.strokes {
                                let map_inner = |gx: f64, gy: f64| -> [f64; 2] {
                                    let sx = inner_x + (gx * eff_wf + gy * shear) * inner_h;
                                    let sy = inner_y + gy * inner_h;
                                    to_world_pt(sx, sy)
                                };
                                out.shx_strokes.push(RoutedStroke {
                                    p0: map_inner(s.p0[0], s.p0[1]),
                                    p1: map_inner(s.p1[0], s.p1[1]),
                                    color_aci_override: span.style.color_aci,
                                });
                            }
                            let step = glyph.advance * inner_h * eff_wf;
                            para_search_text.push(ch);
                            para_char_boxes.push(RoutedCharBox {
                                origin: char_origin,
                                adv_u: [dir_u[0] * step, dir_u[1] * step],
                                height_v,
                            });
                            inner_x += step;
                        }
                    } else {
                        let adv_norm = fonts.ttf_char_advance(ch);
                        let run_anchor = char_origin;
                        let bu = [dir_u[0] * inner_h * eff_wf, dir_u[1] * inner_h * eff_wf];
                        out.ttf_runs.push(RoutedTtfRun {
                            anchor: run_anchor,
                            basis_u: bu,
                            basis_v: height_v,
                            advance_units: adv_norm.max(0.1),
                            text: ch.to_string(),
                            font_name: span
                                .style
                                .font
                                .clone()
                                .unwrap_or_else(|| fonts.cjk_font_name.clone()),
                            decor_flags,
                            color_aci_override: span.style.color_aci,
                        });
                        let step = adv_norm * inner_h * eff_wf;
                        para_search_text.push(ch);
                        para_char_boxes.push(RoutedCharBox {
                            origin: char_origin,
                            adv_u: [dir_u[0] * step, dir_u[1] * step],
                            height_v,
                        });
                        inner_x += step;
                    }
                }
                cursor_x += 1.4 * eff_h * eff_wf;
            } else {
                let mut ttf_acc = String::new();
                let mut ttf_start_x = cursor_x;
                let mut ttf_adv_units = 0.0f64;

                let flush_ttf = |ttf_acc: &mut String,
                                 ttf_start_x: f64,
                                 ttf_adv_units: &mut f64,
                                 out: &mut RoutedTextOutput| {
                    if ttf_acc.is_empty() {
                        return;
                    }
                    let run_anchor = [
                        anchor[0] + dir_u[0] * ttf_start_x + dir_v[0] * span_y,
                        anchor[1] + dir_u[1] * ttf_start_x + dir_v[1] * span_y,
                    ];
                    let bu = [dir_u[0] * eff_h * eff_wf, dir_u[1] * eff_h * eff_wf];
                    let bv = [
                        (dir_v[0] + dir_u[0] * shear) * eff_h,
                        (dir_v[1] + dir_u[1] * shear) * eff_h,
                    ];
                    let adv_u = core::mem::take(ttf_adv_units);
                    out.ttf_runs.push(RoutedTtfRun {
                        anchor: run_anchor,
                        basis_u: bu,
                        basis_v: bv,
                        advance_units: adv_u.max(0.1),
                        text: core::mem::take(ttf_acc),
                        font_name: span
                            .style
                            .font
                            .clone()
                            .unwrap_or_else(|| fonts.cjk_font_name.clone()),
                        decor_flags,
                        color_aci_override: span.style.color_aci,
                    });
                };

                let height_v = [
                    (dir_v[0] + dir_u[0] * shear) * eff_h,
                    (dir_v[1] + dir_u[1] * shear) * eff_h,
                ];
                for ch in text_str.chars() {
                    if ch.is_control() {
                        continue;
                    }
                    let char_origin = [
                        anchor[0] + dir_u[0] * cursor_x + dir_v[0] * span_y,
                        anchor[1] + dir_u[1] * cursor_x + dir_v[1] * span_y,
                    ];
                    if fonts.routes_to_shx_with_mode(ch, span_prefer_ttf) {
                        flush_ttf(&mut ttf_acc, ttf_start_x, &mut ttf_adv_units, &mut out);
                        let start_x_norm = shx_state.pen_x * inv_shx_h;
                        if let Some(glyph) =
                            fonts
                                .shx_font
                                .eval_glyph_with_state(ch as u32, &mut shx_state, None)
                        {
                            for s in &glyph.strokes {
                                let to_world = |lx: f64, ly: f64| -> [f64; 2] {
                                    let sx = cursor_x + (lx * eff_wf + ly * shear) * eff_h;
                                    let sy = span_y + ly * eff_h;
                                    [
                                        anchor[0] + dir_u[0] * sx + dir_v[0] * sy,
                                        anchor[1] + dir_u[1] * sx + dir_v[1] * sy,
                                    ]
                                };
                                out.shx_strokes.push(RoutedStroke {
                                    p0: to_world(s.p0[0] - start_x_norm, s.p0[1]),
                                    p1: to_world(s.p1[0] - start_x_norm, s.p1[1]),
                                    color_aci_override: span.style.color_aci,
                                });
                            }
                            let dx_norm = shx_state.pen_x * inv_shx_h - start_x_norm;
                            let adv = if dx_norm > 0.0 || glyph.strokes.is_empty() {
                                dx_norm.max(0.0)
                            } else {
                                glyph.advance
                            };
                            let step = adv * eff_h * eff_wf;
                            para_search_text.push(ch);
                            para_char_boxes.push(RoutedCharBox {
                                origin: char_origin,
                                adv_u: [dir_u[0] * step, dir_u[1] * step],
                                height_v,
                            });
                            cursor_x += step;
                        }
                    } else {
                        shx_state = ShxEvalState::default();
                        if ttf_acc.is_empty() {
                            ttf_start_x = cursor_x;
                            ttf_adv_units = 0.0;
                        }
                        ttf_acc.push(ch);
                        let adv_norm = fonts.ttf_char_advance(ch);
                        ttf_adv_units += adv_norm;
                        let step = adv_norm * eff_h * eff_wf;
                        para_search_text.push(ch);
                        para_char_boxes.push(RoutedCharBox {
                            origin: char_origin,
                            adv_u: [dir_u[0] * step, dir_u[1] * step],
                            height_v,
                        });
                        cursor_x += step;
                    }
                }
                flush_ttf(&mut ttf_acc, ttf_start_x, &mut ttf_adv_units, &mut out);
            }

            if cursor_x > span_start_x + 1.0e-9 {
                let left_x = span_start_x - 0.15 * eff_h;
                let emit_h_line = |y_off: f64, out: &mut RoutedTextOutput| {
                    let sy = span_y + y_off;
                    let p0 = [
                        anchor[0] + dir_u[0] * left_x + dir_v[0] * sy,
                        anchor[1] + dir_u[1] * left_x + dir_v[1] * sy,
                    ];
                    let p1 = [
                        anchor[0] + dir_u[0] * cursor_x + dir_v[0] * sy,
                        anchor[1] + dir_u[1] * cursor_x + dir_v[1] * sy,
                    ];
                    out.shx_strokes.push(RoutedStroke {
                        p0,
                        p1,
                        color_aci_override: span.style.color_aci,
                    });
                };
                if span.style.underline {
                    emit_h_line(-0.2 * eff_h, &mut out);
                }
                if span.style.overline {
                    emit_h_line(1.2 * eff_h, &mut out);
                }
                if span.style.strikethrough {
                    emit_h_line(0.5 * eff_h, &mut out);
                }
            }
        }

        if !para_search_text.is_empty() {
            debug_assert_eq!(para_search_text.chars().count(), para_char_boxes.len());
            grouped_search_text.push_str(&para_search_text);
            grouped_char_boxes.extend(para_char_boxes);
        }
    }

    if !grouped_search_text.is_empty() {
        debug_assert_eq!(
            grouped_search_text.chars().count(),
            grouped_char_boxes.len()
        );
        out.search_runs.push(RoutedSearchRun {
            text: grouped_search_text,
            char_boxes: grouped_char_boxes,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn mixed_latin_cjk_uses_hmtx_and_strict_xor_routing() {
        let fonts = TextFontResources::load_open_assets();
        let adv_han = fonts.ttf_char_advance('建');
        assert!(
            adv_han > 0.5 && adv_han <= 1.2,
            "unexpected CJK hmtx advance: {adv_han}"
        );

        let out =
            route_single_line_text(&fonts, "A1%%c25建筑平面图", [0.0, 0.0], 10.0, 0.0, 1.0, 0.0);
        assert!(!out.shx_strokes.is_empty());
        assert_eq!(out.ttf_runs.len(), 1);
        assert_eq!(out.ttf_runs[0].text, "建筑平面图");
        assert!(
            out.ttf_runs[0].anchor[0] > 10.0,
            "CJK run must start after Latin advance"
        );
    }

    #[test]
    fn cjk_chars_outside_subset_ttf_route_to_txt0_with_fullwidth_advance() {
        let fonts = TextFontResources::load_open_assets();
        // Rare / non-subset CJK ideographs must still route strictly to TXT0 (never SHX tofu box)
        // and fall back to standard 1.0 em fullwidth advance for layout.
        let sample = "渝师责";
        for ch in sample.chars() {
            assert!(
                !fonts.routes_to_shx(ch),
                "CJK char {ch:?} must route to TXT0, not SHX"
            );
            let adv = fonts.ttf_char_advance(ch);
            assert!(
                (adv - 1.0).abs() < 1e-6,
                "missing subset CJK char {ch:?} must fall back to 1.0 em advance, got {adv}"
            );
        }
        let out = route_single_line_text(&fonts, sample, [0.0, 0.0], 10.0, 0.0, 1.0, 0.0);
        assert!(
            out.shx_strokes.is_empty(),
            "pure CJK text must emit zero SHX strokes (strict LIN0 XOR TXT0)"
        );
        assert_eq!(out.ttf_runs.len(), 1);
        assert_eq!(out.ttf_runs[0].text, sample);
        assert!((out.ttf_runs[0].advance_units - 3.0).abs() < 1e-6);
    }

    #[test]
    fn honors_text_alignment_mtext_horiz_attachment_and_tolerance_stack() {
        let fonts = TextFontResources::load_open_assets();
        // Right-aligned TEXT at align_pt = (100, 50) must end near x = 100 (start < 100).
        let right_txt = route_single_line_text_aligned(
            &fonts,
            "建筑",
            [0.0, 0.0],
            [100.0, 50.0],
            10.0,
            0.0,
            1.0,
            0.0,
            2, // Right
            0,
        );
        assert_eq!(right_txt.ttf_runs.len(), 1);
        assert!(
            right_txt.ttf_runs[0].anchor[0] < 90.0,
            "right-aligned text must start left of align_pt.x=100, got {}",
            right_txt.ttf_runs[0].anchor[0]
        );

        // Top-center MTEXT (attachment = 2) with tolerance stack (\S+0.5^-0.2;) uses space separator.
        let center_mt = route_mtext(
            &fonts,
            r"建筑\P\S+0.5^-0.2;",
            [100.0, 100.0],
            10.0,
            0.0,
            0.0,
            1.0,
            0.0,
            2, // Top-Center
        );
        assert_eq!(center_mt.ttf_runs.len(), 1);
        assert!(
            center_mt.ttf_runs[0].anchor[0] < 100.0,
            "center-attached MTEXT must shift left of anchor x=100"
        );
        // Tolerance stack renders "+0.5 -0.2" (space separator, not '/') via SHX strokes.
        assert!(!center_mt.shx_strokes.is_empty());
    }

    #[test]
    fn text_aligned3_fit5_decorations_and_font_aware_circled_axis_behavior() {
        let fonts = TextFontResources::load_open_assets();

        // 1. Aligned (3): scales BOTH height and width proportionally to span (0,0) -> (40,0).
        let base_out = route_single_line_text(&fonts, "AB", [0.0, 0.0], 10.0, 0.0, 1.0, 0.0);
        let base_max_y = base_out
            .shx_strokes
            .iter()
            .map(|s| s.p0[1].max(s.p1[1]))
            .fold(0.0f64, f64::max);

        let aligned_out = route_single_line_text_aligned(
            &fonts,
            "AB",
            [0.0, 0.0],
            [40.0, 0.0],
            10.0,
            0.0,
            1.0,
            0.0,
            3, // Aligned
            0,
        );
        let aligned_max_y = aligned_out
            .shx_strokes
            .iter()
            .map(|s| s.p0[1].max(s.p1[1]))
            .fold(0.0f64, f64::max);
        assert!(
            aligned_max_y > base_max_y * 1.5,
            "Aligned(3) must scale height proportionally: base_y={base_max_y}, aligned_y={aligned_max_y}"
        );

        // 2. Fit (5): preserves fixed height (10.0), scales width_factor to span (0,0) -> (40,0).
        let fit_out = route_single_line_text_aligned(
            &fonts,
            "AB",
            [0.0, 0.0],
            [40.0, 0.0],
            10.0,
            0.0,
            1.0,
            0.0,
            5, // Fit
            0,
        );
        let fit_max_y = fit_out
            .shx_strokes
            .iter()
            .map(|s| s.p0[1].max(s.p1[1]))
            .fold(0.0f64, f64::max);
        let fit_max_x = fit_out
            .shx_strokes
            .iter()
            .map(|s| s.p0[0].max(s.p1[0]))
            .fold(0.0f64, f64::max);
        assert!(
            (fit_max_y - base_max_y).abs() < 1e-4,
            "Fit(5) must keep height fixed: base_y={base_max_y}, fit_y={fit_max_y}"
        );
        assert!(
            fit_max_x > 30.0 && fit_max_x <= 40.5,
            "Fit(5) must stretch horizontally to align_pt.x=40: fit_max_x={fit_max_x}"
        );

        // 3. Decoration strokes: underline (-0.2*H = -2.0), overline (+1.2*H = +12.0),
        //    strikethrough (+0.5*H = +5.0), with left overhang -0.15*H = -1.5.
        let deco = route_single_line_text(&fonts, "%%u%%o%%kAB", [0.0, 0.0], 10.0, 0.0, 1.0, 0.0);
        let has_line_at = |y_target: f64| {
            deco.shx_strokes.iter().any(|s| {
                (s.p0[1] - y_target).abs() < 1e-4
                    && (s.p1[1] - y_target).abs() < 1e-4
                    && (s.p0[0] - (-1.5)).abs() < 1e-4
                    && s.p1[0] > 10.0
            })
        };
        assert!(
            has_line_at(-2.0),
            "underline must be at y=-0.2*H with -0.15*H left overhang"
        );
        assert!(
            has_line_at(12.0),
            "overline must be at y=+1.2*H with -0.15*H left overhang"
        );
        assert!(
            has_line_at(5.0),
            "strikethrough must be at y=+0.5*H with -0.15*H left overhang"
        );

        // 4. Font-aware circled axis number (`%%146A%%147`) on engineering font emits enclosing circle
        //    strokes (> 20 segments) + inner glyph, while Western font `romans.shx` decodes `%%134` as '†'.
        let eng_axis = route_single_line_text_for_style(
            &fonts,
            "%%1461%%147",
            "tssdeng.shx",
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            [0.0, 0.0],
            [0.0, 0.0],
            10.0,
            0.0,
            1.0,
            0.0,
            0,
            0,
        );
        assert!(
            eng_axis.shx_strokes.len() >= 24,
            "circled axis number must emit enclosing circle + inner strokes, got {}",
            eng_axis.shx_strokes.len()
        );

        let west = route_single_line_text_for_style(
            &fonts,
            "%%134",
            "romans.shx",
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_1252"),
            [0.0, 0.0],
            [0.0, 0.0],
            10.0,
            0.0,
            1.0,
            0.0,
            0,
            0,
        );
        assert_eq!(west.ttf_runs.len(), 1);
        assert_eq!(west.ttf_runs[0].text, "†");
    }

    #[test]
    fn text_layout_persists_shx_vm_state_across_contiguous_glyphs() {
        // Build a synthetic Unifont (above=10) where glyph 'M' divides scale by 2 and lifts pen_y by +4 (scaled => +2),
        // and glyph 'X' draws horizontal (4, 0) using persisted scale_x=0.5, pen_y=2 -> stroke y = 0.2 * H = 2.0, width = 0.2 * H = 2.0.
        let mut raw = Vec::new();
        raw.extend_from_slice(b"AutoCAD-86 unifont 1.0\r\n\x1a");
        raw.extend_from_slice(&2u32.to_le_bytes());
        let info = b"Stateful\0\x0a\x00\x00\x00\x00\x00";
        raw.extend_from_slice(&(info.len() as u16).to_le_bytes());
        raw.extend_from_slice(info);
        let mod_bc: &[u8] = &[0x03, 0x02, 0x02, 0x08, 0, 4, 0x00];
        let x_bc: &[u8] = &[0x08, 4, 0, 0x00];
        for (code, bc) in [(b'M' as u16, mod_bc), (b'X' as u16, x_bc)] {
            raw.extend_from_slice(&code.to_le_bytes());
            raw.extend_from_slice(&(bc.len() as u16).to_le_bytes());
            raw.extend_from_slice(bc);
        }
        let fonts = TextFontResources {
            shx_font: ShxFont::parse(&raw).unwrap(),
            cjk_ttf_bytes: None,
            cjk_font_name: "Test".to_string(),
        };

        let out = route_single_line_text(&fonts, "MX", [0.0, 0.0], 10.0, 0.0, 1.0, 0.0);
        assert_eq!(out.shx_strokes.len(), 1);
        let s = out.shx_strokes[0];
        assert!(
            (s.p0[1] - 2.0).abs() < 1e-5 && (s.p1[1] - 2.0).abs() < 1e-5,
            "persisted pen_y from modifier glyph 'M' must elevate 'X' to y=2.0, got {s:?}"
        );
        assert!(
            ((s.p1[0] - s.p0[0]) - 2.0).abs() < 1e-5,
            "persisted scale=0.5 from modifier glyph 'M' must scale 'X' width to 2.0, got {s:?}"
        );
    }

    // P-05: Mixed Latin/CJK oblique ±85° clamp & strict `LIN0 ⊕ TXT0` single-channel routing.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p05_mixed_latin_cjk_oblique_clamp_and_strict_xor_routing(
            latin in "[A-Za-z0-9]{0,12}",
            cjk in prop::collection::vec(prop::sample::select(vec!['建', '筑', '平', '面', '图', '钢', '筋', '梁', '柱', '墙']), 0..8),
            oblique_deg in -360.0f64..360.0f64,
            height in 1.0f64..200.0f64,
            rotation_rad in -core::f64::consts::TAU..core::f64::consts::TAU,
        ) {
            let fonts = TextFontResources::load_open_assets();
            let cjk_str: String = cjk.into_iter().collect();
            let mixed = format!("{latin}{cjk_str}");

            let out = route_single_line_text(
                &fonts,
                &mixed,
                [0.0, 0.0],
                height,
                rotation_rad,
                1.0,
                oblique_deg.to_radians(),
            );

            let max_basis_v_len = height * (1.0 + MAX_OBLIQUE_DEG.to_radians().tan().powi(2)).sqrt() + 1e-3;
            for run in &out.ttf_runs {
                let bv_len = (run.basis_v[0].powi(2) + run.basis_v[1].powi(2)).sqrt();
                prop_assert!(bv_len.is_finite());
                prop_assert!(
                    bv_len <= max_basis_v_len,
                    "basis_v exceeded ±85° oblique clamp: len={bv_len}, max={max_basis_v_len}"
                );
                for ch in run.text.chars() {
                    prop_assert!(!fonts.routes_to_shx(ch), "char {ch:?} leaked into TXT0 despite SHX routing");
                }
            }

            let txt0_chars: usize = out.ttf_runs.iter().map(|r| r.text.chars().count()).sum();
            let expected_txt0: usize = mixed.chars().filter(|&c| !c.is_control() && !fonts.routes_to_shx(c)).count();
            let expected_shx: usize = mixed.chars().filter(|&c| !c.is_control() && fonts.routes_to_shx(c)).count();
            prop_assert_eq!(txt0_chars, expected_txt0);
            if expected_shx == 0 {
                prop_assert!(out.shx_strokes.is_empty());
            } else {
                prop_assert!(!out.shx_strokes.is_empty());
            }
        }
    }

    #[test]
    fn mtext_soft_wrap_preserves_logical_paragraph_search_run_and_non_cjk_1em_metrics() {
        let fonts = TextFontResources::load_open_assets();
        // Enclosed alphanumerics and geometric shapes outside is_cjk_char must preserve 1.0 em width.
        assert!((fonts.ttf_char_advance('①') - 1.0).abs() < 1e-6);
        assert!((fonts.ttf_char_advance('□') - 1.0).abs() < 1e-6);

        // Two explicit paragraphs (`\P`) where paragraph 1 soft-wraps across multiple visual lines.
        let routed = route_mtext(
            &fonts,
            r"建筑平面设计说明\P第二段",
            [0.0, 0.0],
            10.0,
            32.0, // Forces soft wrap every ~3 CJK chars
            0.0,
            1.0,
            0.0,
            1,
        );
        assert_eq!(
            routed.search_runs.len(),
            2,
            "soft-wrapped MTEXT must emit 1 logical search run per source paragraph"
        );
        assert_eq!(routed.search_runs[0].text, "建筑平面设计说明");
        assert_eq!(routed.search_runs[0].char_boxes.len(), 8);
        // Wrapped characters must span multiple distinct Y rows.
        let y0 = routed.search_runs[0].char_boxes[0].origin[1];
        let y_last = routed.search_runs[0].char_boxes[7].origin[1];
        assert!(y_last < y0 - 5.0);
        assert_eq!(routed.search_runs[1].text, "第二段");
        assert_eq!(routed.search_runs[1].char_boxes.len(), 3);
    }
}
