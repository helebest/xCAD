//! Mixed Latin/CJK single-channel text routing (`LIN0 ⊕ TXT0`) with `ttf-parser` `hmtx` metrics,
//! `±85°` oblique shear clamping, `TEXT` `72/73` alignment, `MTEXT` `1..9` attachment, and `StackStyle`.

use std::path::Path;
use ttf_parser::Face;
use xcad_dwg_sandbox::{
    build_xcad_simplex_shx, decode_mtext, decode_single_line_text, is_cjk_char, wrap_mtext_block,
    DecodedTextBlock, DecodedTextSpan, ShxFont, StackStyle,
};

/// Maximum permitted oblique shear angle in degrees (`±85°`).
pub const MAX_OBLIQUE_DEG: f64 = 85.0;

/// Single-channel routed text output: every glyph goes strictly into EITHER `shx_strokes` (`LIN0`)
/// OR `ttf_runs` (`TXT0`), never both.
#[derive(Clone, Debug, Default)]
pub struct RoutedTextOutput {
    pub shx_strokes: Vec<RoutedStroke>,
    pub ttf_runs: Vec<RoutedTtfRun>,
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
    /// Loads `assets/fonts-open/xcad-simplex.shx` and `assets/fonts-open/xcad-cjk-subset.ttf`
    /// with graceful fallback so missing font files on disk never crash.
    #[must_use]
    pub fn load_open_assets() -> Self {
        let shx_font = locate_open_asset("xcad-simplex.shx")
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| ShxFont::parse(&b).ok())
            .unwrap_or_else(|| {
                ShxFont::parse(&build_xcad_simplex_shx()).expect("built-in simplex SHX is valid")
            });

        let cjk_ttf_bytes = locate_open_asset("xcad-cjk-subset.ttf")
            .and_then(|p| std::fs::read(p).ok())
            .filter(|b| Face::parse(b, 0).is_ok());

        Self {
            shx_font,
            cjk_ttf_bytes,
            cjk_font_name: "NotoSansSC-xCAD".to_string(),
        }
    }

    /// Reads the normalized horizontal advance (`hmtx` advance / `units_per_em`) of `ch`
    /// from the open CJK TrueType font via `ttf-parser`, with graceful fallback if missing.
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

    fn measure_char_advance(&self, ch: char) -> f64 {
        if self.routes_to_shx(ch) {
            self.shx_font
                .eval_glyph(ch as u32)
                .map(|g| g.advance)
                .unwrap_or(0.6)
        } else {
            self.ttf_char_advance(ch)
        }
    }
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

fn measure_paragraph_width(
    fonts: &TextFontResources,
    para: &[DecodedTextSpan],
    h0: f64,
    wf0: f64,
) -> f64 {
    let mut w = 0.0f64;
    for span in para {
        let eff_h = span.style.abs_height.unwrap_or(h0).clamp(1.0e-4, 1.0e6)
            * span.style.height_factor.clamp(0.05, 50.0);
        let eff_wf = (wf0 * span.style.width_factor * span.style.tracking).clamp(0.05, 20.0);
        let text = format_span_text(span);
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            w += fonts.measure_char_advance(ch) * eff_h * eff_wf;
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
                .map(|p| measure_paragraph_width(fonts, p, h0, wf0))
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
        &block,
        shifted_anchor,
        eff_h,
        eff_rot,
        eff_wf,
        oblique_rad,
        1.0,
        h_align,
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
    let decoded = decode_mtext(raw_text);
    let wrapped = wrap_mtext_block(&decoded, height, rect_width);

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

    route_decoded_block(
        fonts,
        &wrapped,
        start_anchor,
        height,
        rotation_rad,
        width_factor,
        oblique_rad,
        1.45,
        h_align,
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

    for (line_idx, para) in block.paragraphs.iter().enumerate() {
        let line_w = match h_align {
            HorizAlign::Left => 0.0,
            HorizAlign::Center | HorizAlign::Right => measure_paragraph_width(fonts, para, h0, wf0),
        };
        let mut cursor_x = match h_align {
            HorizAlign::Left => 0.0,
            HorizAlign::Center => -0.5 * line_w,
            HorizAlign::Right => -line_w,
        };
        let line_y = -(line_idx as f64) * line_step;

        for span in para {
            let eff_h = span.style.abs_height.unwrap_or(h0).clamp(1.0e-4, 1.0e6)
                * span.style.height_factor.clamp(0.05, 50.0);
            let eff_wf = (wf0 * span.style.width_factor * span.style.tracking).clamp(0.05, 20.0);
            let eff_oblique =
                clamp_oblique_rad(base_oblique_rad + span.style.oblique_deg.to_radians());
            let shear = eff_oblique.tan();
            let decor_flags = u8::from(span.style.underline)
                | (u8::from(span.style.overline) << 1)
                | (u8::from(span.style.strikethrough) << 2);

            let text_str = format_span_text(span);

            let span_start_x = cursor_x;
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
                    anchor[0] + dir_u[0] * ttf_start_x + dir_v[0] * line_y,
                    anchor[1] + dir_u[1] * ttf_start_x + dir_v[1] * line_y,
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

            for ch in text_str.chars() {
                if ch.is_control() {
                    continue;
                }
                if fonts.routes_to_shx(ch) {
                    flush_ttf(&mut ttf_acc, ttf_start_x, &mut ttf_adv_units, &mut out);
                    if let Some(glyph) = fonts.shx_font.eval_glyph(ch as u32) {
                        for s in &glyph.strokes {
                            let to_world = |lx: f64, ly: f64| -> [f64; 2] {
                                let sx = cursor_x + (lx * eff_wf + ly * shear) * eff_h;
                                let sy = line_y + ly * eff_h;
                                [
                                    anchor[0] + dir_u[0] * sx + dir_v[0] * sy,
                                    anchor[1] + dir_u[1] * sx + dir_v[1] * sy,
                                ]
                            };
                            out.shx_strokes.push(RoutedStroke {
                                p0: to_world(s.p0[0], s.p0[1]),
                                p1: to_world(s.p1[0], s.p1[1]),
                                color_aci_override: span.style.color_aci,
                            });
                        }
                        cursor_x += glyph.advance * eff_h * eff_wf;
                    }
                } else {
                    if ttf_acc.is_empty() {
                        ttf_start_x = cursor_x;
                        ttf_adv_units = 0.0;
                    }
                    ttf_acc.push(ch);
                    let adv_norm = fonts.ttf_char_advance(ch);
                    ttf_adv_units += adv_norm;
                    cursor_x += adv_norm * eff_h * eff_wf;
                }
            }
            flush_ttf(&mut ttf_acc, ttf_start_x, &mut ttf_adv_units, &mut out);

            if cursor_x > span_start_x + 1.0e-9 {
                let emit_h_line = |y_off: f64, out: &mut RoutedTextOutput| {
                    let sy = line_y + y_off;
                    let p0 = [
                        anchor[0] + dir_u[0] * span_start_x + dir_v[0] * sy,
                        anchor[1] + dir_u[1] * span_start_x + dir_v[1] * sy,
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
                    emit_h_line(-0.15 * eff_h, &mut out);
                }
                if span.style.overline {
                    emit_h_line(1.15 * eff_h, &mut out);
                }
                if span.style.strikethrough {
                    emit_h_line(0.5 * eff_h, &mut out);
                }
            }
        }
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
}
