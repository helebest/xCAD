//! Mixed Latin/CJK single-channel text routing (`LIN0 ⊕ TXT0`) with `skrifa` `hmtx` metrics,
//! `±85°` oblique shear clamping, `TEXT` `72/73` alignment, `MTEXT` `1..9` attachment, and `StackStyle`.

use skrifa::instance::{LocationRef, Size};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};
use std::collections::HashMap;
use std::path::Path;
use xcad_core::{
    TEXT_DECOR_BOLD, TEXT_DECOR_ITALIC, TEXT_DECOR_OVERLINE, TEXT_DECOR_STRIKETHROUGH,
    TEXT_DECOR_UNDERLINE,
};
use xcad_dwg_sandbox::{
    build_xcad_simplex_shx, decode_mtext, decode_single_line_text,
    decode_single_line_text_for_font, is_cjk_char, wrap_mtext_block_with_measure,
    CadMTextLineSpacing, DecodedTextBlock, DecodedTextSpan, InlineStyle, ParagraphFormatting,
    ShxEvalState, ShxFont, StackStyle, DEFAULT_FALLBACK_TEXT_HEIGHT,
    MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT, REBAR_ALT_PUA_BASE, REBAR_PUA_BASE,
    STEEL_SECTION_ALT_PUA_BASE, STEEL_SECTION_PUA_BASE,
};

/// Standard Chinese BigFont ASCII space (`0x20`) advance (`64 / 127 H`).
pub const BIGFONT_SPACE_ADVANCE_NORM: f64 = 64.0 / 127.0;
/// Standard Chinese BigFont (`hztxt` etc.) compact fullwidth punctuation advance (`80 / 127 H`).
pub const BIGFONT_PUNCT_ADVANCE_NORM: f64 = 80.0 / 127.0;
/// GB/T 14691 narrow Chinese BigFont (`gbcbig`/`gbhzfs`/`chineset`) horizontal ratio (`99 / 136`).
pub const GB_NARROW_CJK_RATIO: f64 = 99.0 / 136.0;
/// GB/T 14691 B-type narrow Latin SHX (`gbenor`/`gbeitc`) digit average advance (`0.5628 H`).
pub const GB_NARROW_LATIN_DIGIT_AVG: f64 = 0.5628;
/// ISO narrow Latin SHX (`isocp*`/`isoct*`) digit average advance (`0.67536 H`).
pub const ISO_NARROW_LATIN_DIGIT_AVG: f64 = 0.67536;
/// Compact `txt`/`txt.shx` ASCII digit average advance (`0.65 H`).
pub const TXT_COMPACT_LATIN_DIGIT_AVG: f64 = 0.65;
/// Nominal CAD `MTEXT` line pitch (`5 / 3 H`).
pub const MTEXT_NOMINAL_LINE_PITCH: f64 = 5.0 / 3.0;
/// TrueType CJK (`SimSun`/`FangSong`/`KaiTi` etc.) `AtLeast` glyph-envelope line pitch
/// (`(5 / 3) * (195 / 179) = 325 / 179 ≈ 1.81564 H`).
pub const MTEXT_TT_CJK_ATLEAST_PITCH: f64 = 325.0 / 179.0;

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

/// Registered Tier-1 TrueType / OpenType binary font face.
#[derive(Clone, Debug)]
struct RegisteredTtfFont {
    bytes: Vec<u8>,
    face_index: u32,
    cap_height_ratio: f64,
}

/// Height interpretation mode for TrueType fonts (`CapHeight` for standard `TEXT`/`MTEXT`/`ATTRIB`,
/// `EmHeight` = `1.0 em` for custom AEC single-line text and complex linetype symbols).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontHeightMode {
    #[default]
    CapHeight,
    EmHeight,
}

/// Complete style specification passed from the vectorizer into text layout & routing.
#[derive(Clone, Copy, Debug, Default)]
pub struct TextStyleInput<'a> {
    pub font_file: &'a str,
    pub bigfont_file: &'a str,
    pub ttf_family: &'a str,
    pub bold: bool,
    pub italic: bool,
    pub height_mode: FontHeightMode,
    pub codepage_enc: Option<&'static xcad_dwg_sandbox::Encoding>,
}

/// Three-tier font resource resolver shared across a vectorization pass:
/// - **Tier 1**: registered binary font pools (`shx_pool` / `ttf_pool`, zero double compression on
///   native narrow fonts);
/// - **Tier 2**: built-in standard CAD numeric metric profiles (`BigFont`, `GB/T 14691`, `ISOCP`,
///   `txt.shx`, TrueType `upm / capHeight`);
/// - **Tier 3**: bundled open assets (`xcad-simplex.shx` + `NotoSansSC-xCAD` metrics).
pub struct TextFontResources {
    pub shx_font: ShxFont,
    shx_ref_digit_avg: f64,
    shx_pool: HashMap<String, ShxFont>,
    ttf_pool: HashMap<String, RegisteredTtfFont>,
    cjk_ttf_bytes: Option<Vec<u8>>,
    pub cjk_font_name: String,
}

fn measure_shx_digit_average(font: &ShxFont) -> f64 {
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for d in b'0'..=b'9' {
        if let Some(g) = font.eval_glyph(u32::from(d)) {
            if g.advance.is_finite() && g.advance > 0.05 {
                sum += g.advance;
                count += 1;
            }
        }
    }
    if count > 0 {
        sum / (count as f64)
    } else {
        0.79
    }
}

fn normalize_font_stem(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let stem = base.rsplit_once('.').map(|(s, _)| s).unwrap_or(base);
    stem.trim().to_ascii_lowercase()
}

/// Normalizes a raw TrueType font filename or family name to a canonical cross-platform family.
#[must_use]
pub fn canonical_ttf_family(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    let stem = normalize_font_stem(trimmed);
    match stem.as_str() {
        "simsun" | "nsimsun" | "stsong" | "宋体" | "新宋体" => "SimSun".to_string(),
        "simhei" | "stheiti" | "黑体" => "SimHei".to_string(),
        "fangsong" | "simfang" | "fangsong_gb2312" | "stfangso" | "stfangsong" | "仿宋"
        | "仿宋_gb2312" => "FangSong".to_string(),
        "kaiti" | "simkai" | "kaiti_gb2312" | "stkaiti" | "楷体" | "楷体_gb2312" => {
            "KaiTi".to_string()
        }
        "msyhl" | "microsoft yahei light" | "microsoft yahei ui light" | "微软雅黑 light" => {
            "Microsoft YaHei Light".to_string()
        }
        "msyh"
        | "msyhbd"
        | "microsoft yahei"
        | "microsoft yahei bold"
        | "microsoft yahei ui"
        | "microsoft yahei ui bold"
        | "微软雅黑" => "Microsoft YaHei".to_string(),
        "dengl" | "dengxian light" | "等线 light" => "DengXian Light".to_string(),
        "deng" | "dengb" | "dengxian" | "dengxian bold" | "等线" => "DengXian".to_string(),
        "arialn" | "arialnb" | "arialni" | "arialnbi" | "arial narrow" => {
            "Arial Narrow".to_string()
        }
        "arial" | "arialbd" | "ariali" | "arialbi" => "Arial".to_string(),
        "times" | "timesbd" | "timesi" | "timesbi" | "times new roman" => {
            "Times New Roman".to_string()
        }
        "cour" | "courbd" | "couri" | "courbi" | "courier new" | "courier" => {
            "Courier New".to_string()
        }
        "tahoma" | "tahomabd" => "Tahoma".to_string(),
        "verdana" | "verdanab" | "verdanai" | "verdanaz" => "Verdana".to_string(),
        _ => match lower.as_str() {
            "simsun" | "nsimsun" | "stsong" | "宋体" | "新宋体" => "SimSun".to_string(),
            "simhei" | "stheiti" | "黑体" => "SimHei".to_string(),
            "fangsong" | "stfangso" | "stfangsong" | "仿宋" | "仿宋_gb2312" => {
                "FangSong".to_string()
            }
            "kaiti" | "stkaiti" | "楷体" | "楷体_gb2312" => "KaiTi".to_string(),
            "microsoft yahei light" | "microsoft yahei ui light" | "微软雅黑 light" => {
                "Microsoft YaHei Light".to_string()
            }
            "microsoft yahei"
            | "microsoft yahei bold"
            | "microsoft yahei ui"
            | "microsoft yahei ui bold"
            | "微软雅黑" => "Microsoft YaHei".to_string(),
            "dengxian light" | "等线 light" => "DengXian Light".to_string(),
            "dengxian" | "dengxian bold" | "等线" => "DengXian".to_string(),
            "arial narrow" => "Arial Narrow".to_string(),
            "noto sans sc" | "notosanssc-xcad" => "NotoSansSC-xCAD".to_string(),
            _ => {
                // Strip directory path and font file extensions (.ttf/.ttc/.otf/.woff/.woff2/.shx)
                // while preserving original family name casing.
                let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).trim();
                let cleaned = if let Some((head, ext)) = base.rsplit_once('.') {
                    if matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "ttf" | "ttc" | "otf" | "woff" | "woff2" | "shx"
                    ) && !head.trim().is_empty()
                    {
                        head.trim()
                    } else {
                        base
                    }
                } else {
                    base
                };
                cleaned.to_string()
            }
        },
    }
}

fn implied_ttf_font_flags(raw: &str) -> (bool, bool) {
    let stem = normalize_font_stem(raw);
    match stem.as_str() {
        "msyhbd"
        | "microsoft yahei bold"
        | "microsoft yahei ui bold"
        | "dengb"
        | "dengxian bold"
        | "arialbd"
        | "arialnb"
        | "arial black"
        | "ariblk"
        | "timesbd"
        | "courbd"
        | "tahomabd"
        | "verdanab"
        | "calibrib"
        | "segoeuib"
        | "gothicb" => (true, false),
        "ariali" | "arialni" | "timesi" | "couri" | "verdanai" | "calibrii" => (false, true),
        "arialbi" | "arialnbi" | "timesbi" | "courbi" | "verdanaz" | "calibriz" => (true, true),
        _ => (false, false),
    }
}

/// Built-in Tier-2 TrueType `unitsPerEm / capHeight` ratio for standard CAD TrueType families.
#[must_use]
pub fn builtin_ttf_cap_height_ratio(canonical_family: &str) -> f64 {
    match canonical_family {
        "SimSun" | "NSimSun" => 256.0 / 179.0,
        "FangSong" => 256.0 / 175.0,
        "SimHei" | "KaiTi" => 256.0 / 178.0,
        "Microsoft YaHei" | "Microsoft YaHei Light" => 2048.0 / 1549.0,
        "DengXian" | "DengXian Light" => 2048.0 / 1329.0,
        "Arial" | "Arial Narrow" | "Tahoma" | "Verdana" => 2048.0 / 1466.0,
        "Times New Roman" => 2048.0 / 1356.0,
        "Courier New" => 2048.0 / 1170.0,
        "NotoSansSC-xCAD" => 1.0,
        _ => 256.0 / 183.0,
    }
}

fn is_cjk_ttf_family(canonical_family: &str) -> bool {
    matches!(
        canonical_family,
        "SimSun"
            | "NSimSun"
            | "SimHei"
            | "FangSong"
            | "KaiTi"
            | "Microsoft YaHei"
            | "Microsoft YaHei Light"
            | "DengXian"
            | "DengXian Light"
            | "NotoSansSC-xCAD"
    )
}

fn is_fixed_halfwidth_cjk_ttf(canonical_family: &str) -> bool {
    matches!(
        canonical_family,
        "SimSun" | "NSimSun" | "SimHei" | "FangSong" | "KaiTi"
    )
}

fn is_gb_narrow_bigfont_stem(stem: &str) -> bool {
    matches!(stem, "gbcbig" | "gbhzfs" | "chineset")
}

fn is_hei_bigfont_stem(stem: &str) -> bool {
    stem.starts_with("hztxt") || stem.starts_with("tssdchn") || stem.starts_with("khz")
}

fn is_standard_chinese_bigfont_stem(stem: &str) -> bool {
    !is_gb_narrow_bigfont_stem(stem)
        && (is_hei_bigfont_stem(stem)
            || stem.starts_with("hzfs")
            || stem.starts_with("hzdx")
            || stem.starts_with("gbhz")
            || matches!(stem, "china" | "chinese"))
}

fn is_bigfont_compact_punct(ch: char) -> bool {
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

fn is_known_shx_font_stem(stem: &str) -> bool {
    matches!(
        stem,
        "gbenor"
            | "gbeitc"
            | "gbcbig"
            | "gbhzfs"
            | "chineset"
            | "simplex"
            | "complex"
            | "txt"
            | "xcad-simplex"
    ) || stem.starts_with("hztxt")
        || stem.starts_with("tssd")
        || stem.starts_with("khz")
        || stem.starts_with("gbhz")
        || stem.starts_with("romans")
        || stem.starts_with("isocp")
        || stem.starts_with("isoct")
        || stem.starts_with("archs")
}

fn narrow_latin_target_digit_avg(stem: &str) -> Option<f64> {
    match stem {
        "gbenor" | "gbeitc" => Some(GB_NARROW_LATIN_DIGIT_AVG),
        "isocp" | "isocp2" | "isocp3" | "isocpeur" | "isoct" | "isoct2" | "isoct3" | "isocteur" => {
            Some(ISO_NARROW_LATIN_DIGIT_AVG)
        }
        "txt" => Some(TXT_COMPACT_LATIN_DIGIT_AVG),
        _ => None,
    }
}

fn is_engineering_pua_char(ch: char) -> bool {
    let cp = ch as u32;
    (REBAR_PUA_BASE..=REBAR_PUA_BASE + 9).contains(&cp)
        || (REBAR_ALT_PUA_BASE..=REBAR_ALT_PUA_BASE + 9).contains(&cp)
        || (STEEL_SECTION_PUA_BASE..=STEEL_SECTION_PUA_BASE + 8).contains(&cp)
        || (STEEL_SECTION_ALT_PUA_BASE..=STEEL_SECTION_ALT_PUA_BASE + 8).contains(&cp)
}

impl Default for TextFontResources {
    fn default() -> Self {
        Self::load_open_assets()
    }
}

impl TextFontResources {
    /// Loads `assets/fonts-open/xcad-simplex.shx` and initializes the 3-tier font resolver.
    #[must_use]
    pub fn load_open_assets() -> Self {
        let shx_font = locate_open_asset("xcad-simplex.shx")
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| ShxFont::parse(&b).ok())
            .unwrap_or_else(|| {
                ShxFont::parse(&build_xcad_simplex_shx()).expect("built-in simplex SHX is valid")
            });
        let shx_ref_digit_avg = measure_shx_digit_average(&shx_font);

        Self {
            shx_font,
            shx_ref_digit_avg,
            shx_pool: HashMap::new(),
            ttf_pool: HashMap::new(),
            cjk_ttf_bytes: None,
            cjk_font_name: "NotoSansSC-xCAD".to_string(),
        }
    }

    /// Registers a Tier-1 binary `.shx` / BigFont face by filename or stem (e.g. `"gbenor.shx"`,
    /// `"gbcbig"`). Native registered fonts bypass Tier-2 narrow scaling (zero double compression).
    pub fn register_shx_font(&mut self, name: &str, font: ShxFont) {
        let stem = normalize_font_stem(name);
        if !stem.is_empty() {
            self.shx_pool.insert(stem, font);
        }
    }

    /// Registers a Tier-1 binary `.ttf`/`.ttc`/`.otf` face by family name, measuring its exact
    /// `unitsPerEm / capHeight` ratio via `skrifa` (`'A'` -> `'M'` -> `'H'` -> `OS/2`).
    pub fn register_ttf_font(&mut self, family: &str, bytes: Vec<u8>, face_index: u32) -> bool {
        let Ok(font) = FontRef::from_index(&bytes, face_index) else {
            return false;
        };
        if font.head().is_err() || font.hhea().is_err() || font.maxp().is_err() {
            return false;
        }
        let metrics = font.metrics(Size::unscaled(), LocationRef::default());
        if !(16..=16_384).contains(&metrics.units_per_em) {
            return false;
        }
        let upem = f64::from(metrics.units_per_em);
        let charmap = font.charmap();
        let glyph_metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
        let cap_h = ['A', 'M', 'H']
            .into_iter()
            .find_map(|c| {
                charmap
                    .map(c)
                    .and_then(|gid| glyph_metrics.bounds(gid))
                    .map(|bb| f64::from(bb.y_max))
                    .filter(|&y| y > 0.0)
            })
            .or_else(|| metrics.cap_height.map(f64::from).filter(|&y| y > 0.0))
            .unwrap_or(upem);
        let cap_height_ratio = (upem / cap_h).clamp(0.5, 3.0);
        let canon = canonical_ttf_family(family);
        let key = canon.to_ascii_lowercase();
        if key.is_empty() {
            return false;
        }
        self.ttf_pool.insert(
            key,
            RegisteredTtfFont {
                bytes,
                face_index,
                cap_height_ratio,
            },
        );
        true
    }

    /// Reads the normalized horizontal advance (`hmtx` advance / `units_per_em`) of `ch` using
    /// Tier-3 / legacy default CJK metrics (`NotoSansSC-xCAD`).
    #[must_use]
    pub fn ttf_char_advance(&self, ch: char) -> f64 {
        if let Some(bytes) = &self.cjk_ttf_bytes {
            if let Ok(font) = FontRef::from_index(bytes, 0) {
                let metrics = font.metrics(Size::unscaled(), LocationRef::default());
                let upem = f64::from(metrics.units_per_em.max(1));
                if let Some(gid) = font.charmap().map(ch) {
                    let glyph_metrics =
                        font.glyph_metrics(Size::unscaled(), LocationRef::default());
                    if let Some(adv) = glyph_metrics.advance_width(gid) {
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

    /// Reads the normalized horizontal advance (`advance / em`) for `ch` under a specific canonical
    /// TrueType family (`Tier 1 ttf_pool -> Tier 2 built-in CAD profile -> Tier 3 NotoSansSC`).
    #[must_use]
    pub fn ttf_char_advance_for_family(&self, canonical_family: &str, ch: char) -> f64 {
        let key = canonical_family.to_ascii_lowercase();
        if let Some(reg) = self.ttf_pool.get(&key) {
            if let Ok(font) = FontRef::from_index(&reg.bytes, reg.face_index) {
                let metrics = font.metrics(Size::unscaled(), LocationRef::default());
                let upem = f64::from(metrics.units_per_em.max(1));
                if let Some(gid) = font.charmap().map(ch) {
                    let glyph_metrics =
                        font.glyph_metrics(Size::unscaled(), LocationRef::default());
                    if let Some(adv) = glyph_metrics.advance_width(gid) {
                        let norm = f64::from(adv) / upem;
                        if norm.is_finite() && norm > 0.05 {
                            return norm;
                        }
                    }
                }
            }
        }
        let cp = ch as u32;
        // Honour Halfwidth Katakana / Halfwidth Forms (`U+FF61..=U+FFDC`, `U+FFE8..=U+FFEE`)
        // from the metrics table BEFORE fullwidth CJK / fixed-halfwidth-family fallbacks.
        if (0xFF61..=0xFFDC).contains(&cp) || (0xFFE8..=0xFFEE).contains(&cp) {
            return self.ttf_char_advance(ch);
        }
        if is_cjk_char(ch) {
            return 1.0;
        }
        if (0x20..=0x7E).contains(&cp) {
            if let Some(norm) =
                xcad_dwg_sandbox::lookup_builtin_family_ascii_advance_norm(canonical_family, ch)
            {
                return norm;
            }
            if is_fixed_halfwidth_cjk_ttf(canonical_family) {
                return 0.5;
            }
            if canonical_family == "Courier New" {
                return 0.60;
            }
        } else if cp > 0x7E && is_fixed_halfwidth_cjk_ttf(canonical_family) {
            // GB18030 CJK TrueType families (SimSun/SimHei/FangSong/KaiTi) render non-ASCII
            // typographic symbols (° ± × ≤ ≥ — “ ” … ～) on a full 1.0 em square.
            return 1.0;
        }
        self.ttf_char_advance(ch)
    }

    /// Resolves the TrueType `upm / capHeight` scaling factor for `canonical_family` under
    /// `height_mode` (`Tier 1 ttf_pool -> Tier 2 built-in CAD profile`).
    #[must_use]
    pub fn ttf_em_scale(&self, canonical_family: &str, height_mode: FontHeightMode) -> f64 {
        if height_mode == FontHeightMode::EmHeight {
            return 1.0;
        }
        let key = canonical_family.to_ascii_lowercase();
        if let Some(reg) = self.ttf_pool.get(&key) {
            return reg.cap_height_ratio;
        }
        builtin_ttf_cap_height_ratio(canonical_family)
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
        if is_engineering_pua_char(ch) {
            return self.shx_font.has_glyph(ch as u32);
        }
        if prefer_ttf_ascii && (0x20..=0x7E).contains(&(ch as u32)) {
            return false;
        }
        self.routes_to_shx(ch)
    }
}

/// Resolved per-span typography channel & scaling parameters derived from `TextStyleInput` +
/// optional inline `\f<Family>|b|i;` override.
struct ResolvedSpanFont<'a> {
    is_truetype: bool,
    canonical_family: String,
    em_scale: f64,
    shx_primary: &'a ShxFont,
    shx_bigfont: Option<&'a ShxFont>,
    bigfont_blocks_ascii: bool,
    latin_x_scale: f64,
    cjk_x_scale: f64,
    use_bigfont_space: bool,
    use_bigfont_punct: bool,
    bold: bool,
    italic: bool,
    codepage_enc: &'static xcad_dwg_sandbox::Encoding,
}

impl<'a> ResolvedSpanFont<'a> {
    fn resolve(
        fonts: &'a TextFontResources,
        base: &TextStyleInput<'_>,
        inline: &InlineStyle,
    ) -> Self {
        let bold = inline.bold.unwrap_or(base.bold);
        let italic = inline.italic.unwrap_or(base.italic);
        let codepage_enc = base
            .codepage_enc
            .unwrap_or_else(|| xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"));

        // Determine if inline `\F...;` / `\f...;` overrides the style font.
        if let Some(ov_raw) = inline
            .font
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some((raw_primary, raw_bigfont)) = ov_raw.split_once(',') {
                let p = raw_primary.trim();
                let b = raw_bigfont.trim();
                let eff_primary = if p.is_empty() { base.font_file } else { p };
                let eff_bigfont = if b.is_empty() { base.bigfont_file } else { b };
                return Self::resolve_shx(
                    fonts,
                    eff_primary,
                    eff_bigfont,
                    bold,
                    italic,
                    codepage_enc,
                );
            }
            let ov_lower = ov_raw.to_ascii_lowercase();
            let make_truetype = |raw_family: &str| {
                let fam = canonical_ttf_family(raw_family);
                let em_scale = fonts.ttf_em_scale(&fam, base.height_mode);
                let (imp_b, imp_i) = implied_ttf_font_flags(raw_family);
                let eff_bold = inline.bold.unwrap_or(base.bold || imp_b);
                let eff_italic = inline.italic.unwrap_or(base.italic || imp_i);
                Self {
                    is_truetype: true,
                    canonical_family: fam,
                    em_scale,
                    shx_primary: &fonts.shx_font,
                    shx_bigfont: None,
                    bigfont_blocks_ascii: false,
                    latin_x_scale: 1.0,
                    cjk_x_scale: 1.0,
                    use_bigfont_space: false,
                    use_bigfont_punct: false,
                    bold: eff_bold,
                    italic: eff_italic,
                    codepage_enc,
                }
            };
            let ov_canon = canonical_ttf_family(ov_raw);
            let is_explicit_shx = ov_lower.ends_with(".shx");
            let matches_registered_ttf = !is_explicit_shx
                && !ov_canon.is_empty()
                && fonts.ttf_pool.contains_key(&ov_canon.to_ascii_lowercase());
            let base_is_tt = is_truetype_cjk_style(base.font_file, base.ttf_family)
                && base.bigfont_file.trim().is_empty();
            let base_tt_canon = if base_is_tt {
                let raw_fam = if !base.ttf_family.trim().is_empty() {
                    base.ttf_family
                } else {
                    base.font_file
                };
                canonical_ttf_family(raw_fam)
            } else {
                String::new()
            };
            let matches_base_ttf = !is_explicit_shx
                && !base_tt_canon.is_empty()
                && !ov_canon.is_empty()
                && base_tt_canon.eq_ignore_ascii_case(&ov_canon);
            let matches_canon_ttf = !is_explicit_shx
                && (is_truetype_cjk_style(&ov_canon, "") || ov_canon == "NotoSansSC-xCAD");
            if ov_lower.ends_with(".ttf")
                || ov_lower.ends_with(".ttc")
                || ov_lower.ends_with(".otf")
                || is_truetype_cjk_style(ov_raw, "")
                || matches_canon_ttf
                || matches_registered_ttf
                || matches_base_ttf
            {
                return make_truetype(ov_raw);
            }
            let ov_stem = normalize_font_stem(ov_raw);
            if inline.font_is_shx
                || is_explicit_shx
                || fonts.shx_pool.contains_key(&ov_stem)
                || is_known_shx_font_stem(&ov_stem)
            {
                return Self::resolve_shx(
                    fonts,
                    ov_raw,
                    base.bigfont_file,
                    bold,
                    italic,
                    codepage_enc,
                );
            }
            return make_truetype(ov_raw);
        }

        // Base style check: TrueType vs SHX + BigFont.
        let is_tt = is_truetype_cjk_style(base.font_file, base.ttf_family)
            && (base.bigfont_file.trim().is_empty());
        if is_tt {
            let raw_fam = if !base.ttf_family.trim().is_empty() {
                base.ttf_family
            } else {
                base.font_file
            };
            let fam = canonical_ttf_family(raw_fam);
            let em_scale = fonts.ttf_em_scale(&fam, base.height_mode);
            let (imp_b_file, imp_i_file) = implied_ttf_font_flags(base.font_file);
            let (imp_b_fam, imp_i_fam) = implied_ttf_font_flags(base.ttf_family);
            let eff_bold = inline.bold.unwrap_or(base.bold || imp_b_file || imp_b_fam);
            let eff_italic = inline
                .italic
                .unwrap_or(base.italic || imp_i_file || imp_i_fam);
            return Self {
                is_truetype: true,
                canonical_family: fam,
                em_scale,
                shx_primary: &fonts.shx_font,
                shx_bigfont: None,
                bigfont_blocks_ascii: false,
                latin_x_scale: 1.0,
                cjk_x_scale: 1.0,
                use_bigfont_space: false,
                use_bigfont_punct: false,
                bold: eff_bold,
                italic: eff_italic,
                codepage_enc,
            };
        }

        Self::resolve_shx(
            fonts,
            base.font_file,
            base.bigfont_file,
            bold,
            italic,
            codepage_enc,
        )
    }

    fn resolve_shx(
        fonts: &'a TextFontResources,
        font_file: &str,
        bigfont_file: &str,
        bold: bool,
        italic: bool,
        codepage_enc: &'static xcad_dwg_sandbox::Encoding,
    ) -> Self {
        let p_stem = normalize_font_stem(font_file);
        let b_stem = normalize_font_stem(bigfont_file);

        // Tier 1 primary SHX lookup: if native font is registered, NEVER apply Tier 2 narrow scale.
        let (shx_primary, latin_x_scale) = if let Some(native_shx) = fonts.shx_pool.get(&p_stem) {
            (native_shx, 1.0)
        } else {
            let scale = narrow_latin_target_digit_avg(&p_stem)
                .map(|target| target / fonts.shx_ref_digit_avg.max(0.1))
                .unwrap_or(1.0);
            (&fonts.shx_font, scale)
        };

        let is_gb_narrow = is_gb_narrow_bigfont_stem(&b_stem) || is_gb_narrow_bigfont_stem(&p_stem);

        // Tier 1 BigFont lookup: native registered BigFont bypasses 99/136 compression.
        let (shx_bigfont, cjk_x_scale, bigfont_blocks_ascii) = if !b_stem.is_empty() {
            if let Some(native_bf) = fonts.shx_pool.get(&b_stem) {
                (Some(native_bf), 1.0, is_gb_narrow)
            } else {
                (
                    None,
                    if is_gb_narrow {
                        GB_NARROW_CJK_RATIO
                    } else {
                        1.0
                    },
                    false,
                )
            }
        } else {
            (
                None,
                if is_gb_narrow {
                    GB_NARROW_CJK_RATIO
                } else {
                    1.0
                },
                false,
            )
        };

        let canonical_family = if is_gb_narrow {
            "FangSong".to_string()
        } else if is_hei_bigfont_stem(&b_stem) || is_hei_bigfont_stem(&p_stem) {
            "SimHei".to_string()
        } else {
            fonts.cjk_font_name.clone()
        };

        // Standard Chinese BigFont (unmounted, non-GB-narrow, non-narrow-Latin) uses 64/127 H space.
        let use_bigfont_space = shx_bigfont.is_none()
            && !b_stem.is_empty()
            && !is_gb_narrow
            && narrow_latin_target_digit_avg(&p_stem).is_none();

        // Unmounted non-GB-narrow standard Chinese BigFont (e.g. hztxt/tssdchn/khz/hzfs/hzdx/gbhz)
        // renders fullwidth CJK punctuation at a compact 80/127 H advance.
        let use_bigfont_punct = shx_bigfont.is_none()
            && !is_gb_narrow
            && (is_standard_chinese_bigfont_stem(&b_stem)
                || (b_stem.is_empty()
                    && !fonts.shx_pool.contains_key(&p_stem)
                    && is_standard_chinese_bigfont_stem(&p_stem)));

        Self {
            is_truetype: false,
            canonical_family,
            em_scale: 1.0,
            shx_primary,
            shx_bigfont,
            bigfont_blocks_ascii,
            latin_x_scale,
            cjk_x_scale,
            use_bigfont_space,
            use_bigfont_punct,
            bold,
            italic,
            codepage_enc,
        }
    }

    fn char_ttf_x_scale(&self, ch: char) -> f64 {
        if self.is_truetype {
            1.0
        } else if self.use_bigfont_punct && is_bigfont_compact_punct(ch) {
            self.cjk_x_scale * BIGFONT_PUNCT_ADVANCE_NORM
        } else {
            self.cjk_x_scale
        }
    }

    /// Resolves the glyph code inside a Tier-1 registered BigFont by first encoding `ch` with the
    /// active DBCS drawing codepage (e.g. GB18030 `'中'` -> `0xD6D0`) before falling back to
    /// direct Unicode scalar lookup for Unicode-keyed BigFonts.
    fn lookup_bigfont_code(&self, ch: char) -> Option<u32> {
        let bf = self.shx_bigfont?;
        let cp = ch as u32;
        if cp < 0x20 || (self.bigfont_blocks_ascii && cp <= 0x7E) {
            return None;
        }
        let mut utf8 = [0u8; 4];
        let s = ch.encode_utf8(&mut utf8);
        let (encoded, _, had_unmappable) = self.codepage_enc.encode(s);
        if !had_unmappable {
            let dbcs_code = match encoded.as_ref() {
                [b0, b1] => Some((u32::from(*b0) << 8) | u32::from(*b1)),
                [b0] => Some(u32::from(*b0)),
                _ => None,
            };
            if let Some(code) = dbcs_code {
                if bf.has_glyph(code) {
                    return Some(code);
                }
            }
        }
        if bf.has_glyph(cp) {
            return Some(cp);
        }
        None
    }

    fn routes_to_shx(&self, ch: char) -> bool {
        if is_engineering_pua_char(ch) {
            return self.shx_primary.has_glyph(ch as u32);
        }
        if self.is_truetype {
            return false;
        }
        if self.lookup_bigfont_code(ch).is_some() {
            return true;
        }
        if is_cjk_char(ch) {
            return false;
        }
        self.shx_primary.has_glyph(ch as u32)
    }

    fn measure_char_world_advance(
        &self,
        fonts: &TextFontResources,
        ch: char,
        eff_h: f64,
        eff_wf: f64,
    ) -> f64 {
        if ch.is_control() {
            return 0.0;
        }
        if self.routes_to_shx(ch) {
            if ch == ' ' && self.use_bigfont_space {
                return BIGFONT_SPACE_ADVANCE_NORM * eff_h * eff_wf;
            }
            if let (Some(bf), Some(bf_code)) = (self.shx_bigfont, self.lookup_bigfont_code(ch)) {
                let adv = bf.eval_glyph(bf_code).map(|g| g.advance).unwrap_or(1.0);
                return adv * eff_h * eff_wf * self.cjk_x_scale;
            }
            let adv = self
                .shx_primary
                .eval_glyph(ch as u32)
                .map(|g| g.advance)
                .unwrap_or(0.6);
            adv * eff_h * eff_wf * self.latin_x_scale
        } else if self.is_truetype {
            let adv = fonts.ttf_char_advance_for_family(&self.canonical_family, ch);
            adv * eff_h * self.em_scale * eff_wf
        } else {
            let adv = fonts.ttf_char_advance_for_family(&self.canonical_family, ch);
            adv * eff_h * eff_wf * self.char_ttf_x_scale(ch)
        }
    }
}

/// Returns `true` when a `STYLE` resolves to a TrueType / OpenType font (non-empty `ttf_family`
/// or `.ttf`/`.ttc`/`.otf` / common CJK or Latin TrueType font stem), indicating printable ASCII
/// should use proportional half-width TrueType metrics instead of SHX stroke widths.
#[must_use]
pub fn is_truetype_cjk_style(font_file: &str, ttf_family: &str) -> bool {
    xcad_dwg_sandbox::is_truetype_font_style(font_file, ttf_family)
}

/// Locates an open-source font asset (`filename`) using deterministic search roots:
/// 1. `explicit_assets_dir`: `<dir>/fonts-open/<filename>` then `<dir>/<filename>`
/// 2. `exe_dir`: walking up at most 3 levels checking `assets/fonts-open/<filename>`
/// 3. `cwd`: walking up at most 5 levels checking `assets/fonts-open/<filename>`
#[must_use]
pub fn locate_open_asset_with_roots(
    filename: &str,
    explicit_assets_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
) -> Option<std::path::PathBuf> {
    if let Some(dir) = explicit_assets_dir.filter(|p| !p.as_os_str().is_empty()) {
        let nested = dir.join("fonts-open").join(filename);
        if nested.is_file() {
            return Some(nested);
        }
        let direct = dir.join(filename);
        if direct.is_file() {
            return Some(direct);
        }
    }

    let rel = Path::new("assets").join("fonts-open").join(filename);
    if let Some(root) = exe_dir.filter(|p| !p.as_os_str().is_empty()) {
        let mut cur = Some(root);
        for _ in 0..3 {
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

    if let Some(root) = cwd.filter(|p| !p.as_os_str().is_empty()) {
        let mut cur = Some(root);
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

fn locate_open_asset(filename: &str) -> Option<std::path::PathBuf> {
    let explicit = std::env::var_os("XCAD_ASSETS_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty());
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().ok();
    locate_open_asset_with_roots(
        filename,
        explicit.as_deref(),
        exe_dir.as_deref(),
        cwd.as_deref(),
    )
    .or_else(|| {
        let rel = Path::new("assets").join("fonts-open").join(filename);
        let mut cur = Some(Path::new(env!("CARGO_MANIFEST_DIR")));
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
        None
    })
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

fn measure_paragraph_width_with_style(
    fonts: &TextFontResources,
    para: &[DecodedTextSpan],
    h0: f64,
    wf0: f64,
    style_input: &TextStyleInput<'_>,
) -> f64 {
    measure_paragraph_width_with_style_and_fmt(fonts, para, h0, wf0, style_input, 0.0, None)
}

fn measure_paragraph_width_with_style_and_fmt(
    fonts: &TextFontResources,
    para: &[DecodedTextSpan],
    h0: f64,
    wf0: f64,
    style_input: &TextStyleInput<'_>,
    start_x: f64,
    para_fmt: Option<&ParagraphFormatting>,
) -> f64 {
    let mut cursor_x = start_x;
    let mut shx_state = ShxEvalState::default();
    let mut active_shx_ptr: Option<*const ShxFont> = None;
    for span in para {
        let resolved = ResolvedSpanFont::resolve(fonts, style_input, &span.style);
        let eff_h = span
            .style
            .abs_height
            .unwrap_or(h0)
            .clamp(MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT, 1.0e6)
            * span.style.height_factor.clamp(0.05, 50.0);
        let eff_wf = (wf0 * span.style.width_factor * span.style.tracking).clamp(0.05, 20.0);
        let text = format_span_text(span);
        if span.style.circled_chars > 0 && !text.is_empty() {
            shx_state = ShxEvalState::default();
            active_shx_ptr = None;
            cursor_x += 1.4 * eff_h * eff_wf;
            continue;
        }
        let tab_eps = (h0 * 1.0e-6).max(1.0e-15);
        for ch in text.chars() {
            if ch == '\t' {
                shx_state = ShxEvalState::default();
                active_shx_ptr = None;
                let raw_next_x = para_fmt
                    .map(|f| f.next_tab_stop_world(cursor_x, h0))
                    .unwrap_or_else(|| {
                        ParagraphFormatting::default().next_tab_stop_world(cursor_x, h0)
                    });
                cursor_x = if raw_next_x > cursor_x + tab_eps {
                    raw_next_x
                } else {
                    cursor_x + 0.5 * eff_h * eff_wf
                };
                continue;
            }
            if ch.is_control() {
                continue;
            }
            if resolved.routes_to_shx(ch) {
                if ch == ' ' && resolved.use_bigfont_space {
                    shx_state = ShxEvalState::default();
                    active_shx_ptr = None;
                    cursor_x += BIGFONT_SPACE_ADVANCE_NORM * eff_h * eff_wf;
                    continue;
                }
                let (font_ref, glyph_code, x_scale) = if let (Some(bf), Some(bf_code)) =
                    (resolved.shx_bigfont, resolved.lookup_bigfont_code(ch))
                {
                    (bf, bf_code, resolved.cjk_x_scale)
                } else {
                    (resolved.shx_primary, ch as u32, resolved.latin_x_scale)
                };
                let ptr = font_ref as *const ShxFont;
                if active_shx_ptr != Some(ptr) {
                    shx_state = ShxEvalState::default();
                    active_shx_ptr = Some(ptr);
                }
                let inv_h = 1.0 / font_ref.above.max(1.0);
                let prev_x_norm = shx_state.pen_x * inv_h;
                if let Some(g) = font_ref.eval_glyph_with_state(glyph_code, &mut shx_state, None) {
                    let dx_norm = shx_state.pen_x * inv_h - prev_x_norm;
                    let adv = if dx_norm > 0.0 || g.strokes.is_empty() {
                        dx_norm.max(0.0)
                    } else {
                        g.advance
                    };
                    cursor_x += adv * eff_h * eff_wf * x_scale;
                }
            } else {
                shx_state = ShxEvalState::default();
                active_shx_ptr = None;
                cursor_x += resolved.measure_char_world_advance(fonts, ch, eff_h, eff_wf);
            }
        }
    }
    cursor_x - start_x
}

fn legacy_style_input(prefer_ttf_ascii: bool) -> TextStyleInput<'static> {
    if prefer_ttf_ascii {
        TextStyleInput {
            font_file: "",
            bigfont_file: "",
            ttf_family: "NotoSansSC-xCAD",
            bold: false,
            italic: false,
            height_mode: FontHeightMode::EmHeight,
            codepage_enc: None,
        }
    } else {
        TextStyleInput {
            font_file: "",
            bigfont_file: "",
            ttf_family: "",
            bold: false,
            italic: false,
            height_mode: FontHeightMode::EmHeight,
            codepage_enc: None,
        }
    }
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
    let style_input = legacy_style_input(prefer_ttf_ascii);
    measure_single_line_text_width_with_profile(
        fonts,
        raw_text,
        style_font,
        &style_input,
        codepage_enc,
        height,
        width_factor,
    )
}

/// Estimates the rendered horizontal advance width of a single-line CAD text string using full
/// 3-tier style metrics.
#[must_use]
pub fn measure_single_line_text_width_with_profile(
    fonts: &TextFontResources,
    raw_text: &str,
    style_font: &str,
    style_input: &TextStyleInput<'_>,
    codepage_enc: &'static xcad_dwg_sandbox::Encoding,
    height: f64,
    width_factor: f64,
) -> f64 {
    let h0 = if height.is_finite() && height >= MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT {
        height
    } else {
        DEFAULT_FALLBACK_TEXT_HEIGHT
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
        .map(|p| measure_paragraph_width_with_style(fonts, p, h0, wf0, style_input))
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
    route_single_line_text_for_style_with_ttf_search(
        fonts,
        raw_text,
        style_font,
        prefer_ttf_ascii,
        codepage_enc,
        ins_pt,
        align_pt,
        height,
        rotation_rad,
        width_factor,
        oblique_rad,
        horiz_align,
        vert_align,
        true,
    )
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn route_single_line_text_for_style_with_ttf_search(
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
    collect_search: bool,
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
        collect_search,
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
        true,
    )
}

/// Layouts and routes a CAD single-line `TEXT` entity using full 3-tier style metrics
/// (BigFont `0x20`, GB/T 14691 narrow fonts, `isocp`/`txt`, TrueType `upm/capHeight`, bold/italic).
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn route_single_line_text_with_profile(
    fonts: &TextFontResources,
    raw_text: &str,
    style_font: &str,
    style_input: &TextStyleInput<'_>,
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
    route_single_line_text_with_profile_search(
        fonts,
        raw_text,
        style_font,
        style_input,
        codepage_enc,
        ins_pt,
        align_pt,
        height,
        rotation_rad,
        width_factor,
        oblique_rad,
        horiz_align,
        vert_align,
        true,
    )
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn route_single_line_text_with_profile_search(
    fonts: &TextFontResources,
    raw_text: &str,
    style_font: &str,
    style_input: &TextStyleInput<'_>,
    codepage_enc: &'static xcad_dwg_sandbox::Encoding,
    ins_pt: [f64; 2],
    align_pt: [f64; 2],
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    horiz_align: u16,
    vert_align: u16,
    collect_search: bool,
) -> RoutedTextOutput {
    let block = decode_single_line_text_for_font(raw_text, style_font, codepage_enc);
    route_single_line_block_aligned_with_profile(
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
        style_input,
        collect_search,
    )
}

/// Routes a pre-decoded literal single-line text string (such as GDI metafile text from
/// `OLE2FRAME` `EXTTEXTOUTW`/`EXTTEXTOUTA`) without interpreting AutoCAD `%%` control codes
/// (`%%d`, `%%u`, `%%c`, etc.) or `\U+` escapes.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn route_literal_single_line_text_with_profile(
    fonts: &TextFontResources,
    literal_text: &str,
    style_input: &TextStyleInput<'_>,
    ins_pt: [f64; 2],
    align_pt: [f64; 2],
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    horiz_align: u16,
    vert_align: u16,
) -> RoutedTextOutput {
    route_literal_single_line_text_with_profile_search(
        fonts,
        literal_text,
        style_input,
        ins_pt,
        align_pt,
        height,
        rotation_rad,
        width_factor,
        oblique_rad,
        horiz_align,
        vert_align,
        true,
    )
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn route_literal_single_line_text_with_profile_search(
    fonts: &TextFontResources,
    literal_text: &str,
    style_input: &TextStyleInput<'_>,
    ins_pt: [f64; 2],
    align_pt: [f64; 2],
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    horiz_align: u16,
    vert_align: u16,
    collect_search: bool,
) -> RoutedTextOutput {
    let block = DecodedTextBlock {
        paragraphs: vec![vec![DecodedTextSpan {
            text: literal_text.to_string(),
            style: InlineStyle::default(),
            stacked: None,
        }]],
        paragraph_formats: vec![xcad_dwg_sandbox::ParagraphFormatting::default()],
        line_x_offsets: vec![0.0],
    };
    route_single_line_block_aligned_with_profile(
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
        style_input,
        collect_search,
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
    collect_search: bool,
) -> RoutedTextOutput {
    let style_input = legacy_style_input(prefer_ttf_ascii);
    route_single_line_block_aligned_with_profile(
        fonts,
        block,
        ins_pt,
        align_pt,
        height,
        rotation_rad,
        width_factor,
        oblique_rad,
        horiz_align,
        vert_align,
        &style_input,
        collect_search,
    )
}

#[allow(clippy::too_many_arguments)]
fn route_single_line_block_aligned_with_profile(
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
    style_input: &TextStyleInput<'_>,
    collect_search: bool,
) -> RoutedTextOutput {
    let h0 = if height.is_finite() && height >= MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT {
        height
    } else {
        DEFAULT_FALLBACK_TEXT_HEIGHT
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
        let fit_eps = (h0 * 1.0e-9).max(1.0e-15);
        if span_len > fit_eps {
            eff_rot = dy.atan2(dx);
            let natural_w = block
                .paragraphs
                .first()
                .map(|p| measure_paragraph_width_with_style(fonts, p, h0, wf0, style_input))
                .unwrap_or(0.0);
            if natural_w > fit_eps {
                let ratio = (span_len / natural_w).clamp(0.05, 20.0);
                if horiz_align == 3 {
                    eff_h = (eff_h * ratio).max(MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT);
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
    let line_ys = vec![0.0f64; block.paragraphs.len().max(1)];

    route_decoded_block_grouped_with_profile(
        fonts,
        block,
        None,
        &line_ys,
        shifted_anchor,
        eff_h,
        eff_rot,
        eff_wf,
        oblique_rad,
        h_align,
        style_input,
        collect_search,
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
    let style_input = legacy_style_input(prefer_ttf_ascii);
    route_mtext_with_profile(
        fonts,
        raw_text,
        &style_input,
        CadMTextLineSpacing::default(),
        anchor,
        height,
        rect_width,
        rotation_rad,
        width_factor,
        oblique_rad,
        attachment,
    )
}

/// Layouts and routes a CAD `MTEXT` entity using full 3-tier font metrics, metric-aware atomic
/// word/kinsoku wrapping (`wrap_mtext_block_with_measure`), and `Exact` (`5/3 * H * f`) /
/// `AtLeast` (TrueType CJK `970/537 * H * f`) line spacing while preserving `\P\P` blank rows.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn route_mtext_with_profile(
    fonts: &TextFontResources,
    raw_text: &str,
    style_input: &TextStyleInput<'_>,
    line_spacing: CadMTextLineSpacing,
    anchor: [f64; 2],
    height: f64,
    rect_width: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    attachment: u16,
) -> RoutedTextOutput {
    route_mtext_with_profile_search(
        fonts,
        raw_text,
        style_input,
        line_spacing,
        anchor,
        height,
        rect_width,
        rotation_rad,
        width_factor,
        oblique_rad,
        attachment,
        true,
    )
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn route_mtext_with_profile_search(
    fonts: &TextFontResources,
    raw_text: &str,
    style_input: &TextStyleInput<'_>,
    line_spacing: CadMTextLineSpacing,
    anchor: [f64; 2],
    height: f64,
    rect_width: f64,
    rotation_rad: f64,
    width_factor: f64,
    oblique_rad: f64,
    attachment: u16,
    collect_search: bool,
) -> RoutedTextOutput {
    let h0 = if height.is_finite() && height >= MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT {
        height
    } else {
        DEFAULT_FALLBACK_TEXT_HEIGHT
    };
    let wf0 = if width_factor.is_finite() && width_factor > 0.05 {
        width_factor.clamp(0.05, 20.0)
    } else {
        1.0
    };
    let is_exact = line_spacing.style == 2;
    let max_ls_factor = if is_exact { 50.0 } else { 4.0 };
    let ls_factor = if line_spacing.factor.is_finite() && line_spacing.factor > 0.0 {
        line_spacing.factor.clamp(0.25, max_ls_factor)
    } else {
        1.0
    };

    let decoded = decode_mtext(raw_text);
    let mut wrapped_paragraphs = Vec::new();
    let mut wrapped_formats = Vec::new();
    let mut wrapped_x_offsets = Vec::new();
    let mut line_para_groups = Vec::new();
    for (src_idx, para) in decoded.paragraphs.iter().enumerate() {
        let para_fmt = decoded
            .paragraph_formats
            .get(src_idx)
            .cloned()
            .unwrap_or_default();
        let single = DecodedTextBlock {
            paragraphs: vec![para.clone()],
            paragraph_formats: vec![para_fmt.clone()],
            line_x_offsets: vec![0.0],
        };
        let sub_wrapped = wrap_mtext_block_with_measure(
            &single,
            h0,
            wf0,
            rect_width,
            |ch, inline, eff_h, eff_wf| {
                let resolved = ResolvedSpanFont::resolve(fonts, style_input, inline);
                resolved.measure_char_world_advance(fonts, ch, eff_h, eff_wf)
            },
        );
        for (sub_i, line) in sub_wrapped.paragraphs.into_iter().enumerate() {
            wrapped_paragraphs.push(line);
            wrapped_formats.push(
                sub_wrapped
                    .paragraph_formats
                    .get(sub_i)
                    .cloned()
                    .unwrap_or_else(|| para_fmt.clone()),
            );
            wrapped_x_offsets.push(
                sub_wrapped
                    .line_x_offsets
                    .get(sub_i)
                    .copied()
                    .unwrap_or(0.0),
            );
            line_para_groups.push(src_idx);
        }
    }
    if wrapped_paragraphs.is_empty() {
        wrapped_paragraphs.push(Vec::new());
        wrapped_formats.push(ParagraphFormatting::default());
        wrapped_x_offsets.push(0.0);
        line_para_groups.push(0);
    }
    let wrapped = DecodedTextBlock {
        paragraphs: wrapped_paragraphs,
        paragraph_formats: wrapped_formats,
        line_x_offsets: wrapped_x_offsets,
    };

    // Compute exact per-line vertical baselines (`line_ys`) under Exact (`73=2`) or AtLeast (`73=1`).
    // Under AtLeast, each gap between row `idx` and row `idx + 1` is sized from the row being
    // placed (`idx + 1`) so tall inline spans (`\H...;`) never collide upwards into the prior row;
    // blank/empty `\P` rows on a TrueType CJK style inherit the active style's CJK glyph-envelope
    // pitch (`325/179 * H * f`), while pure Latin rows step by `5/3 * H * f`.
    let base_is_tt_cjk = {
        let r = ResolvedSpanFont::resolve(fonts, style_input, &InlineStyle::default());
        r.is_truetype && is_cjk_ttf_family(&r.canonical_family)
    };
    let row_metrics = |row: &[DecodedTextSpan]| -> (f64, bool) {
        let mut line_max_h = h0;
        let mut has_tt_cjk = false;
        let mut is_blank = true;
        for span in row {
            let sh = span
                .style
                .abs_height
                .unwrap_or(h0)
                .clamp(MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT, 1.0e6)
                * span.style.height_factor.clamp(0.05, 50.0);
            if sh > line_max_h {
                line_max_h = sh;
            }
            if !span.text.trim().is_empty() {
                is_blank = false;
            }
            let resolved = ResolvedSpanFont::resolve(fonts, style_input, &span.style);
            if resolved.is_truetype
                && is_cjk_ttf_family(&resolved.canonical_family)
                && span.text.chars().any(is_cjk_char)
            {
                has_tt_cjk = true;
            }
        }
        if is_blank && base_is_tt_cjk {
            has_tt_cjk = true;
        }
        (line_max_h, has_tt_cjk)
    };
    let row0_max_h = if is_exact {
        h0
    } else {
        row_metrics(&wrapped.paragraphs[0]).0
    };
    let mut line_ys = Vec::with_capacity(wrapped.paragraphs.len());
    let mut cur_y = 0.0f64;
    for idx in 0..wrapped.paragraphs.len() {
        line_ys.push(cur_y);
        if idx + 1 < wrapped.paragraphs.len() {
            let step = if is_exact {
                MTEXT_NOMINAL_LINE_PITCH * h0 * ls_factor
            } else {
                let (next_max_h, next_has_tt_cjk) = row_metrics(&wrapped.paragraphs[idx + 1]);
                let pitch = if next_has_tt_cjk {
                    MTEXT_TT_CJK_ATLEAST_PITCH
                } else {
                    MTEXT_NOMINAL_LINE_PITCH
                };
                pitch * next_max_h * ls_factor
            };
            cur_y -= step;
        }
    }
    let total_span = (-cur_y).max(0.0);

    let (sin_r, cos_r) = rotation_rad.sin_cos();
    let up = [-sin_r, cos_r];
    let y_shift = match attachment {
        1..=3 => -row0_max_h,                         // Top
        4..=6 => 0.5 * total_span - 0.5 * row0_max_h, // Middle
        _ => total_span,                              // Bottom
    };
    let h_align = match attachment {
        2 | 5 | 8 => HorizAlign::Center,
        3 | 6 | 9 => HorizAlign::Right,
        _ => HorizAlign::Left,
    };
    let start_anchor = [anchor[0] + up[0] * y_shift, anchor[1] + up[1] * y_shift];

    route_decoded_block_grouped_with_profile(
        fonts,
        &wrapped,
        Some(&line_para_groups),
        &line_ys,
        start_anchor,
        h0,
        rotation_rad,
        wf0,
        oblique_rad,
        h_align,
        style_input,
        collect_search,
    )
}

#[allow(clippy::too_many_arguments)]
fn route_decoded_block_grouped_with_profile(
    fonts: &TextFontResources,
    block: &DecodedTextBlock,
    line_para_groups: Option<&[usize]>,
    line_ys: &[f64],
    anchor: [f64; 2],
    base_height: f64,
    rotation_rad: f64,
    base_width_factor: f64,
    base_oblique_rad: f64,
    h_align: HorizAlign,
    style_input: &TextStyleInput<'_>,
    collect_search: bool,
) -> RoutedTextOutput {
    let mut out = RoutedTextOutput::default();
    let h0 = if base_height.is_finite() && base_height >= MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT {
        base_height
    } else {
        DEFAULT_FALLBACK_TEXT_HEIGHT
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

    let mut active_group: Option<usize> = None;
    let mut grouped_search_text = String::new();
    let mut grouped_char_boxes: Vec<RoutedCharBox> = Vec::new();

    for (line_idx, para) in block.paragraphs.iter().enumerate() {
        let group_id = line_para_groups
            .and_then(|g| g.get(line_idx).copied())
            .unwrap_or(line_idx);
        if collect_search && active_group != Some(group_id) {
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
        let line_x_off = block.line_x_offsets.get(line_idx).copied().unwrap_or(0.0);
        let para_fmt = block.paragraph_formats.get(line_idx);
        let line_w = match h_align {
            HorizAlign::Left => 0.0,
            HorizAlign::Center | HorizAlign::Right => measure_paragraph_width_with_style_and_fmt(
                fonts,
                para,
                h0,
                wf0,
                style_input,
                line_x_off,
                para_fmt,
            ),
        };
        let align_shift_x = match h_align {
            HorizAlign::Left => 0.0,
            HorizAlign::Center => -0.5 * line_w,
            HorizAlign::Right => -line_w,
        };
        let mut cursor_x = line_x_off + align_shift_x;
        let line_y = line_ys
            .get(line_idx)
            .copied()
            .unwrap_or_else(|| -(line_idx as f64) * h0 * MTEXT_NOMINAL_LINE_PITCH);
        let mut shx_state = ShxEvalState::default();
        let mut active_shx_ptr: Option<*const ShxFont> = None;
        let mut para_search_text = String::new();
        let mut para_char_boxes: Vec<RoutedCharBox> = Vec::new();

        let line_max_h = para.iter().fold(h0, |acc, sp| {
            let sh = sp
                .style
                .abs_height
                .unwrap_or(h0)
                .clamp(MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT, 1.0e6)
                * sp.style.height_factor.clamp(0.05, 50.0);
            acc.max(sh)
        });
        let align_eps = (h0 * 1.0e-6).max(1.0e-15);

        for span in para {
            let resolved = ResolvedSpanFont::resolve(fonts, style_input, &span.style);
            let eff_h = span
                .style
                .abs_height
                .unwrap_or(h0)
                .clamp(MIN_EFFECTIVE_LOCAL_TEXT_HEIGHT, 1.0e6)
                * span.style.height_factor.clamp(0.05, 50.0);
            let eff_wf = (wf0 * span.style.width_factor * span.style.tracking).clamp(0.05, 20.0);
            let eff_oblique =
                clamp_oblique_rad(base_oblique_rad + span.style.oblique_deg.to_radians());
            let shear = eff_oblique.tan();
            let decor_flags = (if span.style.underline {
                TEXT_DECOR_UNDERLINE
            } else {
                0
            }) | (if span.style.overline {
                TEXT_DECOR_OVERLINE
            } else {
                0
            }) | (if span.style.strikethrough {
                TEXT_DECOR_STRIKETHROUGH
            } else {
                0
            }) | (if resolved.bold { TEXT_DECOR_BOLD } else { 0 })
                | (if resolved.italic {
                    TEXT_DECOR_ITALIC
                } else {
                    0
                });
            let dh = line_max_h - eff_h;
            let align_dy = if dh > align_eps {
                match span.style.alignment {
                    1 => 0.5 * dh, // \A1; Center
                    2 => dh,       // \A2; Top
                    _ => 0.0,      // \A0; Bottom / Baseline
                }
            } else {
                0.0
            };
            let span_y = line_y + align_dy + span.style.baseline_shift_ratio * h0;

            let text_str = format_span_text(span);
            let span_start_x = cursor_x;

            if span.style.circled_chars > 0 && !text_str.is_empty() {
                shx_state = ShxEvalState::default();
                active_shx_ptr = None;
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
                    .map(|c| resolved.measure_char_world_advance(fonts, c, inner_h, eff_wf))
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
                    if resolved.routes_to_shx(ch) {
                        if let Some(glyph) = resolved.shx_primary.eval_glyph(ch as u32) {
                            for s in &glyph.strokes {
                                let map_inner = |gx: f64, gy: f64| -> [f64; 2] {
                                    let sx = inner_x
                                        + (gx * eff_wf * resolved.latin_x_scale + gy * shear)
                                            * inner_h;
                                    let sy = inner_y + gy * inner_h;
                                    to_world_pt(sx, sy)
                                };
                                out.shx_strokes.push(RoutedStroke {
                                    p0: map_inner(s.p0[0], s.p0[1]),
                                    p1: map_inner(s.p1[0], s.p1[1]),
                                    color_aci_override: span.style.color_aci,
                                });
                            }
                            let step = glyph.advance * inner_h * eff_wf * resolved.latin_x_scale;
                            if collect_search {
                                para_search_text.push(ch);
                                para_char_boxes.push(RoutedCharBox {
                                    origin: char_origin,
                                    adv_u: [dir_u[0] * step, dir_u[1] * step],
                                    height_v,
                                });
                            }
                            inner_x += step;
                        }
                    } else {
                        let ttf_h = inner_h * resolved.em_scale;
                        let x_scale = resolved.char_ttf_x_scale(ch);
                        let adv_norm =
                            fonts.ttf_char_advance_for_family(&resolved.canonical_family, ch);
                        let bu = [
                            dir_u[0] * ttf_h * eff_wf * x_scale,
                            dir_u[1] * ttf_h * eff_wf * x_scale,
                        ];
                        let bv = [
                            (dir_v[0] + dir_u[0] * shear) * ttf_h,
                            (dir_v[1] + dir_u[1] * shear) * ttf_h,
                        ];
                        out.ttf_runs.push(RoutedTtfRun {
                            anchor: char_origin,
                            basis_u: bu,
                            basis_v: bv,
                            advance_units: adv_norm.max(0.1),
                            text: ch.to_string(),
                            font_name: resolved.canonical_family.clone(),
                            decor_flags,
                            color_aci_override: span.style.color_aci,
                        });
                        let step = adv_norm * ttf_h * eff_wf * x_scale;
                        if collect_search {
                            para_search_text.push(ch);
                            para_char_boxes.push(RoutedCharBox {
                                origin: char_origin,
                                adv_u: [dir_u[0] * step, dir_u[1] * step],
                                height_v: bv,
                            });
                        }
                        inner_x += step;
                    }
                }
                cursor_x += 1.4 * eff_h * eff_wf;
            } else {
                let mut ttf_acc = String::new();
                let mut ttf_start_x = cursor_x;
                let mut ttf_adv_units = 0.0f64;
                let ttf_h = eff_h * resolved.em_scale;
                let mut ttf_run_x_scale = if resolved.is_truetype {
                    1.0
                } else {
                    resolved.cjk_x_scale
                };

                let flush_ttf = |ttf_acc: &mut String,
                                 ttf_start_x: f64,
                                 ttf_adv_units: &mut f64,
                                 run_x_scale: f64,
                                 out: &mut RoutedTextOutput| {
                    if ttf_acc.is_empty() {
                        return;
                    }
                    let run_anchor = [
                        anchor[0] + dir_u[0] * ttf_start_x + dir_v[0] * span_y,
                        anchor[1] + dir_u[1] * ttf_start_x + dir_v[1] * span_y,
                    ];
                    let bu = [
                        dir_u[0] * ttf_h * eff_wf * run_x_scale,
                        dir_u[1] * ttf_h * eff_wf * run_x_scale,
                    ];
                    let bv = [
                        (dir_v[0] + dir_u[0] * shear) * ttf_h,
                        (dir_v[1] + dir_u[1] * shear) * ttf_h,
                    ];
                    let adv_u = core::mem::take(ttf_adv_units);
                    out.ttf_runs.push(RoutedTtfRun {
                        anchor: run_anchor,
                        basis_u: bu,
                        basis_v: bv,
                        advance_units: adv_u.max(0.1),
                        text: core::mem::take(ttf_acc),
                        font_name: resolved.canonical_family.clone(),
                        decor_flags,
                        color_aci_override: span.style.color_aci,
                    });
                };

                let shx_height_v = [
                    (dir_v[0] + dir_u[0] * shear) * eff_h,
                    (dir_v[1] + dir_u[1] * shear) * eff_h,
                ];
                let ttf_height_v = [
                    (dir_v[0] + dir_u[0] * shear) * ttf_h,
                    (dir_v[1] + dir_u[1] * shear) * ttf_h,
                ];
                for ch in text_str.chars() {
                    if ch == '\t' {
                        flush_ttf(
                            &mut ttf_acc,
                            ttf_start_x,
                            &mut ttf_adv_units,
                            ttf_run_x_scale,
                            &mut out,
                        );
                        shx_state = ShxEvalState::default();
                        active_shx_ptr = None;
                        // Resolve tab stops in unaligned paragraph-local X coordinates so
                        // center/right-aligned lines never feed negative cursor_x into tab lookup.
                        let para_x = cursor_x - align_shift_x;
                        let raw_next_x = para_fmt
                            .map(|f| f.next_tab_stop_world(para_x, h0))
                            .unwrap_or_else(|| {
                                ParagraphFormatting::default().next_tab_stop_world(para_x, h0)
                            });
                        let tab_eps = (h0 * 1.0e-6).max(1.0e-15);
                        let step = if raw_next_x > para_x + tab_eps {
                            raw_next_x - para_x
                        } else {
                            0.5 * eff_h * eff_wf
                        };
                        if collect_search {
                            let char_origin = [
                                anchor[0] + dir_u[0] * cursor_x + dir_v[0] * span_y,
                                anchor[1] + dir_u[1] * cursor_x + dir_v[1] * span_y,
                            ];
                            para_search_text.push(' ');
                            para_char_boxes.push(RoutedCharBox {
                                origin: char_origin,
                                adv_u: [dir_u[0] * step, dir_u[1] * step],
                                height_v: if resolved.is_truetype {
                                    ttf_height_v
                                } else {
                                    shx_height_v
                                },
                            });
                        }
                        cursor_x += step;
                        continue;
                    }
                    if ch.is_control() {
                        continue;
                    }
                    if resolved.routes_to_shx(ch) {
                        flush_ttf(
                            &mut ttf_acc,
                            ttf_start_x,
                            &mut ttf_adv_units,
                            ttf_run_x_scale,
                            &mut out,
                        );
                        if ch == ' ' && resolved.use_bigfont_space {
                            shx_state = ShxEvalState::default();
                            active_shx_ptr = None;
                            let step = BIGFONT_SPACE_ADVANCE_NORM * eff_h * eff_wf;
                            if collect_search {
                                let char_origin = [
                                    anchor[0] + dir_u[0] * cursor_x + dir_v[0] * span_y,
                                    anchor[1] + dir_u[1] * cursor_x + dir_v[1] * span_y,
                                ];
                                para_search_text.push(ch);
                                para_char_boxes.push(RoutedCharBox {
                                    origin: char_origin,
                                    adv_u: [dir_u[0] * step, dir_u[1] * step],
                                    height_v: shx_height_v,
                                });
                            }
                            cursor_x += step;
                            continue;
                        }
                        let (font_ref, glyph_code, x_scale) = if let (Some(bf), Some(bf_code)) =
                            (resolved.shx_bigfont, resolved.lookup_bigfont_code(ch))
                        {
                            (bf, bf_code, resolved.cjk_x_scale)
                        } else {
                            (resolved.shx_primary, ch as u32, resolved.latin_x_scale)
                        };
                        let ptr = font_ref as *const ShxFont;
                        if active_shx_ptr != Some(ptr) {
                            shx_state = ShxEvalState::default();
                            active_shx_ptr = Some(ptr);
                        }
                        let inv_shx_h = 1.0 / font_ref.above.max(1.0);
                        let start_x_norm = shx_state.pen_x * inv_shx_h;
                        if let Some(glyph) =
                            font_ref.eval_glyph_with_state(glyph_code, &mut shx_state, None)
                        {
                            for s in &glyph.strokes {
                                let to_world = |lx: f64, ly: f64| -> [f64; 2] {
                                    let sx =
                                        cursor_x + (lx * eff_wf * x_scale + ly * shear) * eff_h;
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
                            let step = adv * eff_h * eff_wf * x_scale;
                            if collect_search {
                                let char_origin = [
                                    anchor[0] + dir_u[0] * cursor_x + dir_v[0] * span_y,
                                    anchor[1] + dir_u[1] * cursor_x + dir_v[1] * span_y,
                                ];
                                para_search_text.push(ch);
                                para_char_boxes.push(RoutedCharBox {
                                    origin: char_origin,
                                    adv_u: [dir_u[0] * step, dir_u[1] * step],
                                    height_v: shx_height_v,
                                });
                            }
                            cursor_x += step;
                        }
                    } else {
                        shx_state = ShxEvalState::default();
                        active_shx_ptr = None;
                        let ch_x_scale = resolved.char_ttf_x_scale(ch);
                        if !ttf_acc.is_empty() && (ch_x_scale - ttf_run_x_scale).abs() > 1e-9 {
                            flush_ttf(
                                &mut ttf_acc,
                                ttf_start_x,
                                &mut ttf_adv_units,
                                ttf_run_x_scale,
                                &mut out,
                            );
                        }
                        if ttf_acc.is_empty() {
                            ttf_start_x = cursor_x;
                            ttf_adv_units = 0.0;
                            ttf_run_x_scale = ch_x_scale;
                        }
                        ttf_acc.push(ch);
                        let adv_norm =
                            fonts.ttf_char_advance_for_family(&resolved.canonical_family, ch);
                        ttf_adv_units += adv_norm;
                        let step = adv_norm * ttf_h * eff_wf * ch_x_scale;
                        if collect_search {
                            let char_origin = [
                                anchor[0] + dir_u[0] * cursor_x + dir_v[0] * span_y,
                                anchor[1] + dir_u[1] * cursor_x + dir_v[1] * span_y,
                            ];
                            para_search_text.push(ch);
                            para_char_boxes.push(RoutedCharBox {
                                origin: char_origin,
                                adv_u: [dir_u[0] * step, dir_u[1] * step],
                                height_v: ttf_height_v,
                            });
                        }
                        cursor_x += step;
                    }
                }
                flush_ttf(
                    &mut ttf_acc,
                    ttf_start_x,
                    &mut ttf_adv_units,
                    ttf_run_x_scale,
                    &mut out,
                );
            }

            let decor_eps = (eff_h * 1.0e-9).max(1.0e-15);
            if cursor_x > span_start_x + decor_eps {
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

        if collect_search && !para_search_text.is_empty() {
            debug_assert_eq!(para_search_text.chars().count(), para_char_boxes.len());
            grouped_search_text.push_str(&para_search_text);
            grouped_char_boxes.extend(para_char_boxes);
        }
    }

    if collect_search && !grouped_search_text.is_empty() {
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
        let shx_font = ShxFont::parse(&raw).unwrap();
        let fonts = TextFontResources {
            shx_ref_digit_avg: measure_shx_digit_average(&shx_font),
            shx_font,
            shx_pool: HashMap::new(),
            ttf_pool: HashMap::new(),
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

    #[test]
    fn r17_three_tier_shx_and_bigfont_metrics_avoid_double_compression() {
        let mut fonts = TextFontResources::load_open_assets();

        // 1. Standard Chinese BigFont (simplex + hztxt): ASCII 0x20 = 64/127 H & SimHei family hint.
        let hz_style = TextStyleInput {
            font_file: "simplex.shx",
            bigfont_file: "hztxt.shx",
            ..TextStyleInput::default()
        };
        let space_w_hz = measure_single_line_text_width_with_profile(
            &fonts,
            "审      定",
            "simplex.shx",
            &hz_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            3.5,
            0.8,
        );
        assert!(
            (14.0..=18.0).contains(&space_w_hz),
            "BigFont 0x20 (64/127 H) must keep space-padded cell text inside 18.0 units, got {space_w_hz:.3}"
        );
        let hz_routed = route_single_line_text_with_profile(
            &fonts,
            "审      定",
            "simplex.shx",
            &hz_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            [0.0, 0.0],
            [0.0, 0.0],
            3.5,
            0.0,
            0.8,
            0.0,
            0,
            0,
        );
        assert!(
            !hz_routed.ttf_runs.is_empty()
                && hz_routed.ttf_runs.iter().all(|r| r.font_name == "SimHei"),
            "hztxt BigFont must emit SimHei family hint on TXT0 runs"
        );

        // 2. GB/T 14691 narrow BigFont + narrow Latin (gbenor + gbcbig -> 0.5628 H digits, 99/136 H CJK, FangSong hint).
        let gb_style = TextStyleInput {
            font_file: "gbenor.shx",
            bigfont_file: "gbcbig.shx",
            ..TextStyleInput::default()
        };
        let gb_cjk_w = measure_single_line_text_width_with_profile(
            &fonts,
            "消防给水系统设计",
            "gbenor.shx",
            &gb_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            100.0,
            1.0,
        );
        let expected_gb_cjk = 8.0 * 100.0 * GB_NARROW_CJK_RATIO;
        assert!(
            (gb_cjk_w - expected_gb_cjk).abs() < 1.0,
            "gbcbig narrow CJK width must equal 99/136 H ({expected_gb_cjk:.2}), got {gb_cjk_w:.2}"
        );
        let gb_routed = route_single_line_text_with_profile(
            &fonts,
            "消防27/19",
            "gbenor.shx",
            &gb_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            [0.0, 0.0],
            [0.0, 0.0],
            100.0,
            0.0,
            1.0,
            0.0,
            0,
            0,
        );
        assert!(
            gb_routed.ttf_runs.iter().all(|r| r.font_name == "FangSong"),
            "gbcbig BigFont must emit FangSong family hint"
        );
        let gb_digits_w = measure_single_line_text_width_with_profile(
            &fonts,
            "0123456789",
            "gbenor.shx",
            &gb_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            10.0,
            1.0,
        );
        assert!(
            (gb_digits_w - 10.0 * 10.0 * GB_NARROW_LATIN_DIGIT_AVG).abs() < 1.5,
            "gbenor digit average must match 0.5628 H, got {gb_digits_w:.2}"
        );

        // 3. Compact txt.shx and narrow isocp.shx Tier-2 profiles.
        let isocp_style = TextStyleInput {
            font_file: "isocp.shx",
            ..TextStyleInput::default()
        };
        let isocp_digits_w = measure_single_line_text_width_with_profile(
            &fonts,
            "0123456789",
            "isocp.shx",
            &isocp_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            10.0,
            1.0,
        );
        assert!(
            (isocp_digits_w - 10.0 * 10.0 * ISO_NARROW_LATIN_DIGIT_AVG).abs() < 1.5,
            "isocp digit average must match 0.67536 H, got {isocp_digits_w:.2}"
        );
        let txt_style = TextStyleInput {
            font_file: "txt.shx",
            ..TextStyleInput::default()
        };
        let txt_digits_w = measure_single_line_text_width_with_profile(
            &fonts,
            "0123456789",
            "txt.shx",
            &txt_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            10.0,
            1.0,
        );
        assert!(
            (txt_digits_w - 10.0 * 10.0 * TXT_COMPACT_LATIN_DIGIT_AVG).abs() < 1.5,
            "txt.shx digit average must match 0.65 H, got {txt_digits_w:.2}"
        );

        // 4. Tier-1 native registration bypasses Tier-2 narrow scale (zero double compression).
        let unmounted_w = measure_single_line_text_width_with_profile(
            &fonts,
            "0123456789",
            "gbenor.shx",
            &gb_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            10.0,
            1.0,
        );
        let native_shx = ShxFont::parse(&build_xcad_simplex_shx()).expect("valid simplex shx");
        let native_expected_w = 10.0 * 10.0 * measure_shx_digit_average(&native_shx);
        fonts.register_shx_font("gbenor.shx", native_shx);
        let mounted_w = measure_single_line_text_width_with_profile(
            &fonts,
            "0123456789",
            "gbenor.shx",
            &gb_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            10.0,
            1.0,
        );
        assert!(
            (mounted_w - native_expected_w).abs() < 1.5 && mounted_w > unmounted_w + 5.0,
            "Tier-1 registered gbenor.shx must bypass Tier-2 compression (mounted={mounted_w:.2}, native_expected={native_expected_w:.2}, unmounted={unmounted_w:.2})"
        );
    }

    #[test]
    fn r18_truetype_cap_height_inline_bold_italic_and_mtext_spacing_modes() {
        let fonts = TextFontResources::load_open_assets();

        // 1. SimHei Cap-Height (256/178) on Chinese date with '○' (U+25CB) routed fullwidth to TXT0.
        let simhei_style = TextStyleInput {
            ttf_family: "SimHei",
            bold: true,
            italic: false,
            height_mode: FontHeightMode::CapHeight,
            ..TextStyleInput::default()
        };
        let date_w = measure_single_line_text_width_with_profile(
            &fonts,
            "二○二六年一月",
            "",
            &simhei_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            282.5208,
            1.2,
        );
        let expected_date_w = 7.0 * 282.5208 * 1.2 * (256.0 / 178.0);
        assert!(
            (date_w - expected_date_w).abs() < 1.0 && (date_w - 3413.11).abs() < 1.0,
            "SimHei Cap-Height date width must close to 3413.11 mm, got {date_w:.2}"
        );
        let date_out = route_single_line_text_with_profile(
            &fonts,
            "二○二六年一月",
            "",
            &simhei_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            [0.0, 0.0],
            [0.0, 0.0],
            282.5208,
            0.0,
            1.2,
            0.0,
            0,
            0,
        );
        assert!(
            date_out.shx_strokes.is_empty(),
            "'○' and CJK date must route purely to TXT0"
        );
        assert_eq!(date_out.ttf_runs.len(), 1);
        assert_eq!(date_out.ttf_runs[0].font_name, "SimHei");
        assert_eq!(date_out.ttf_runs[0].decor_flags, TEXT_DECOR_BOLD);

        // 2. '℃' (U+2103) routes fullwidth to TXT0 under SHX style without SHX fallback.
        let shx_style = TextStyleInput {
            font_file: "gbenor.shx",
            bigfont_file: "gbcbig.shx",
            ..TextStyleInput::default()
        };
        let celsius_out = route_single_line_text_with_profile(
            &fonts,
            "℃",
            "gbenor.shx",
            &shx_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            [0.0, 0.0],
            [0.0, 0.0],
            100.0,
            0.0,
            1.0,
            0.0,
            0,
            0,
        );
        assert!(celsius_out.shx_strokes.is_empty());
        assert_eq!(celsius_out.ttf_runs.len(), 1);
        assert_eq!(celsius_out.ttf_runs[0].text, "℃");

        // 3. EmHeight mode stays at 1.0 em (no Cap-Height inflation for custom AEC single-line text).
        let em_style = TextStyleInput {
            ttf_family: "SimHei",
            height_mode: FontHeightMode::EmHeight,
            ..TextStyleInput::default()
        };
        let em_w = measure_single_line_text_width_with_profile(
            &fonts,
            "2400*5300",
            "",
            &em_style,
            xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
            400.0,
            1.0,
        );
        assert!(
            (em_w - 9.0 * 0.5 * 400.0).abs() < 1.0,
            "EmHeight mode must keep 9 halfwidth ASCII chars at 1800.0 (1.0 em), got {em_w:.2}"
        );

        // 4. MTEXT Exact (5/3 * H * f) vs AtLeast (970/537 * H * f) with \P\P blank rows & inline \f bold/italic.
        let simsun_style = TextStyleInput {
            ttf_family: "SimSun",
            height_mode: FontHeightMode::CapHeight,
            ..TextStyleInput::default()
        };
        let mtext_src = r"第一行说明\P\P{\fSimHei|b1|i1;第三行加粗斜体}";
        let exact_out = route_mtext_with_profile(
            &fonts,
            mtext_src,
            &simsun_style,
            CadMTextLineSpacing {
                style: 2,
                factor: 1.0,
            },
            [0.0, 1000.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        let atleast_out = route_mtext_with_profile(
            &fonts,
            mtext_src,
            &simsun_style,
            CadMTextLineSpacing {
                style: 1,
                factor: 1.0,
            },
            [0.0, 1000.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        assert_eq!(exact_out.ttf_runs.len(), 2);
        assert_eq!(atleast_out.ttf_runs.len(), 2);
        let exact_dy = exact_out.ttf_runs[0].anchor[1] - exact_out.ttf_runs[1].anchor[1];
        let atleast_dy = atleast_out.ttf_runs[0].anchor[1] - atleast_out.ttf_runs[1].anchor[1];
        assert!(
            (exact_dy - 2.0 * MTEXT_NOMINAL_LINE_PITCH * 100.0).abs() < 1e-3,
            "Exact spacing across 1 blank row must be 2 * (5/3) * H, got {exact_dy:.3}"
        );
        // Under AtLeast on a TrueType CJK style (SimSun), blank `\P` rows inherit the CJK envelope
        // pitch so 1 blank row + 1 CJK row step by 2 * MTEXT_TT_CJK_ATLEAST_PITCH * H.
        let expected_atleast_dy = 2.0 * MTEXT_TT_CJK_ATLEAST_PITCH * 100.0;
        assert!(
            (atleast_dy - expected_atleast_dy).abs() < 1e-3,
            "AtLeast TrueType CJK spacing across 1 blank + 1 CJK row must be 2 * MTEXT_TT_CJK_ATLEAST_PITCH * H, got {atleast_dy:.3}"
        );
        assert_eq!(atleast_out.ttf_runs[0].font_name, "SimSun");
        assert_eq!(atleast_out.ttf_runs[1].font_name, "SimHei");
        assert_eq!(
            atleast_out.ttf_runs[1].decor_flags,
            TEXT_DECOR_BOLD | TEXT_DECOR_ITALIC
        );

        // 5. AtLeast must size each gap from the NEXT row being placed (taller row 1 = \H300;),
        //    while Exact keeps base height H=100.
        let tall_next_src = r"A\P{\H300;B}";
        let tall_atleast = route_mtext_with_profile(
            &fonts,
            tall_next_src,
            &simsun_style,
            CadMTextLineSpacing {
                style: 1,
                factor: 1.0,
            },
            [0.0, 1000.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        let tall_exact = route_mtext_with_profile(
            &fonts,
            tall_next_src,
            &simsun_style,
            CadMTextLineSpacing {
                style: 2,
                factor: 1.0,
            },
            [0.0, 1000.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        let dy_tall_atleast =
            tall_atleast.ttf_runs[0].anchor[1] - tall_atleast.ttf_runs[1].anchor[1];
        let dy_tall_exact = tall_exact.ttf_runs[0].anchor[1] - tall_exact.ttf_runs[1].anchor[1];
        assert!(
            (dy_tall_atleast - MTEXT_NOMINAL_LINE_PITCH * 300.0).abs() < 1e-3,
            "AtLeast must size gap from NEXT taller row (5/3 * 300 = 500), got {dy_tall_atleast:.3}"
        );
        assert!(
            (dy_tall_exact - MTEXT_NOMINAL_LINE_PITCH * 100.0).abs() < 1e-3,
            "Exact must stay fixed at 5/3 * base H (166.67), got {dy_tall_exact:.3}"
        );

        // 6. canonical_ttf_family strips directory path and font file extensions for unknown families,
        //    and normalizes ST* cross-OS CJK aliases (matching @xcad/sdk).
        assert_eq!(
            canonical_ttf_family(r"C:\Windows\Fonts\Calibri.ttf"),
            "Calibri"
        );
        assert_eq!(canonical_ttf_family("calibri.ttf"), "calibri");
        assert_eq!(
            canonical_ttf_family("/usr/share/fonts/MySans.OTF"),
            "MySans"
        );
        assert_eq!(canonical_ttf_family("STFangsong"), "FangSong");
        assert_eq!(canonical_ttf_family("STSong"), "SimSun");
        assert_eq!(canonical_ttf_family("STHeiti"), "SimHei");
        assert_eq!(canonical_ttf_family("STKaiti"), "KaiTi");
        assert!(is_truetype_cjk_style("STFangsong", ""));

        // 7. Tier-1 DBCS BigFont keyed by GB18030 code (0xD6D0 = '中') routes to LIN0 strokes.
        let mut dbcs_shx = Vec::new();
        dbcs_shx.extend_from_slice(b"AutoCAD-86 unifont 1.0\r\n\x1a");
        dbcs_shx.extend_from_slice(&1u16.to_le_bytes()); // count = 1
        let hdr_body: &[u8] = b"DBCS\0\x0a\x00\x00\x00";
        dbcs_shx.extend_from_slice(&0u16.to_le_bytes());
        dbcs_shx.extend_from_slice(&(hdr_body.len() as u16).to_le_bytes());
        dbcs_shx.extend_from_slice(hdr_body);
        let glyph_body: &[u8] = &[0x08, 10, 0, 0x00];
        dbcs_shx.extend_from_slice(&0xD6D0u16.to_le_bytes());
        dbcs_shx.extend_from_slice(&(glyph_body.len() as u16).to_le_bytes());
        dbcs_shx.extend_from_slice(glyph_body);
        let parsed_bf = ShxFont::parse(&dbcs_shx).expect("valid synthetic DBCS BigFont");
        let mut fonts_with_bf = TextFontResources::load_open_assets();
        fonts_with_bf.register_shx_font("hztxt.shx", parsed_bf);
        let bf_style = TextStyleInput {
            font_file: "simplex.shx",
            bigfont_file: "hztxt.shx",
            codepage_enc: Some(xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936")),
            ..TextStyleInput::default()
        };
        let bf_out = route_single_line_text_with_profile(
            &fonts_with_bf,
            "中",
            "simplex.shx",
            &bf_style,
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
            !bf_out.shx_strokes.is_empty() && bf_out.ttf_runs.is_empty(),
            "Tier-1 DBCS BigFont keyed at 0xD6D0 must hit '中' in LIN0 strokes, got strokes={} ttf={}",
            bf_out.shx_strokes.len(),
            bf_out.ttf_runs.len()
        );

        // 8. Unified family advances for unmounted BigFont fallback ("±0.000中" & "é中" under
        //    gbcbig->FangSong / hztxt->SimHei) + Halfwidth Katakana (`ｱｲｳ`, U+FF71..U+FF73) = 0.5 em.
        for (bf_name, expected_fam, expected_scale) in [
            ("hztxt.shx", "SimHei", 1.0),
            ("gbcbig.shx", "FangSong", GB_NARROW_CJK_RATIO),
        ] {
            let st = TextStyleInput {
                font_file: "simplex.shx",
                bigfont_file: bf_name,
                ..TextStyleInput::default()
            };
            let out = route_single_line_text_with_profile(
                &fonts,
                "±0.000é中",
                "simplex.shx",
                &st,
                xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936"),
                [0.0, 0.0],
                [0.0, 0.0],
                100.0,
                0.0,
                1.0,
                0.0,
                0,
                0,
            );
            // Every TXT0 run's advance_units must exactly equal sum(ttf_char_advance_for_family(font_name, ch)).
            for run in &out.ttf_runs {
                assert_eq!(run.font_name, expected_fam);
                let expected_adv: f64 = run
                    .text
                    .chars()
                    .map(|c| fonts.ttf_char_advance_for_family(&run.font_name, c))
                    .sum();
                assert!(
                    (run.advance_units - expected_adv).abs() < 1e-6,
                    "TXT0 advance_units ({:.4}) must match ttf_char_advance_for_family ({:.4}) for {:?} ({})",
                    run.advance_units,
                    expected_adv,
                    run.text,
                    run.font_name
                );
            }
            // 'é' is outside SHX and routed to TXT0 under fixed-halfwidth CJK family -> 1.0 em * scale.
            let sr = &out.search_runs[0];
            let e_idx = sr
                .text
                .chars()
                .position(|c| c == 'é')
                .expect("é in search run");
            let e_adv = sr.char_boxes[e_idx].adv_u[0];
            assert!(
                (e_adv - 100.0 * expected_scale).abs() < 1e-4,
                "SRH0 char box for 'é' under {bf_name}->{expected_fam} must equal unified 1.0 em * scale ({:.2}), got {e_adv:.2}",
                100.0 * expected_scale
            );
        }

        // Halfwidth Katakana (`ｱ` U+FF71, `｡` U+FF61) and halfwidth arrow (`￩` U+FFE9) must keep 0.5 em
        // across both SimSun/SimHei and NotoSansSC-xCAD (never inflated to 1.0 em).
        for fam in ["SimSun", "SimHei", "FangSong", "NotoSansSC-xCAD"] {
            for hw in ['｡', 'ｱ', 'ﾝ', '￩'] {
                let adv = fonts.ttf_char_advance_for_family(fam, hw);
                assert!(
                    (adv - 0.5).abs() < 1e-6,
                    "halfwidth char {hw:?} (U+{:04X}) under {fam} must stay 0.5 em, got {adv}",
                    hw as u32
                );
            }
        }
    }

    #[test]
    fn inline_shx_pair_and_single_shx_overrides_resolve_without_truetype_cap_inflation() {
        let fonts = TextFontResources::load_open_assets();
        let pb_ac = TextStyleInput {
            font_file: "gbeitc.shx",
            bigfont_file: "hztxt.shx",
            height_mode: FontHeightMode::CapHeight,
            ..TextStyleInput::default()
        };
        let ls = CadMTextLineSpacing::default();

        // 1. \Fgbenor,hztxt|c134; -> SHX (em_scale = 1.0, SimHei hint, narrow Latin 0.5628 H in LIN0)
        let pair_hz = route_mtext_with_profile(
            &fonts,
            r"\A1;{\Fgbenor,hztxt|c134;0123456789暖通}",
            &pb_ac,
            ls,
            [0.0, 0.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        assert!(
            !pair_hz.shx_strokes.is_empty(),
            "ASCII digits under \\Fgbenor,hztxt; must route to SHX LIN0 strokes"
        );
        assert_eq!(pair_hz.ttf_runs.len(), 1);
        assert_eq!(pair_hz.ttf_runs[0].text, "暖通");
        assert_eq!(pair_hz.ttf_runs[0].font_name, "SimHei");
        assert!(
            (pair_hz.ttf_runs[0].basis_v[1] - 100.0).abs() < 1e-4,
            "SHX pair must keep basis_v == 1.0 * H (100.0), got {}",
            pair_hz.ttf_runs[0].basis_v[1]
        );
        assert!(
            (pair_hz.ttf_runs[0].anchor[0] - 10.0 * 100.0 * GB_NARROW_LATIN_DIGIT_AVG).abs() < 15.0,
            "10 narrow gbenor digits must advance ~562.8, got {}",
            pair_hz.ttf_runs[0].anchor[0]
        );

        // 2. \Fgbenor.shx,gbcbig.shx; -> SHX (em_scale = 1.0, FangSong hint, 99/136 H CJK, narrow Latin)
        let pair_gb = route_mtext_with_profile(
            &fonts,
            r"{\Fgbenor.shx,gbcbig.shx;0123456789消防}",
            &pb_ac,
            ls,
            [0.0, 0.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        assert!(!pair_gb.shx_strokes.is_empty());
        assert_eq!(pair_gb.ttf_runs.len(), 1);
        assert_eq!(pair_gb.ttf_runs[0].font_name, "FangSong");
        assert!(
            (pair_gb.ttf_runs[0].basis_v[1] - 100.0).abs() < 1e-4,
            "gbcbig SHX pair must keep basis_v == 1.0 * H"
        );
        assert!(
            (pair_gb.ttf_runs[0].basis_u[0] - 100.0 * GB_NARROW_CJK_RATIO).abs() < 1e-4,
            "gbcbig SHX pair must keep narrow CJK basis_u == 99/136 * H"
        );

        // 3. Single-SHX \Fgbenor; inherits base.bigfont_file ("hztxt.shx" -> SimHei, em_scale = 1.0)
        let single_shx = route_mtext_with_profile(
            &fonts,
            r"{\Fgbenor;0123456789系统}",
            &pb_ac,
            ls,
            [0.0, 0.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        assert!(!single_shx.shx_strokes.is_empty());
        assert_eq!(single_shx.ttf_runs.len(), 1);
        assert_eq!(single_shx.ttf_runs[0].font_name, "SimHei");
        assert!((single_shx.ttf_runs[0].basis_v[1] - 100.0).abs() < 1e-4);
        assert!(
            (single_shx.ttf_runs[0].anchor[0] - 10.0 * 100.0 * GB_NARROW_LATIN_DIGIT_AVG).abs()
                < 15.0
        );

        // 4. Lowercase \fSimSun|b1|i0; still resolves as TrueType CapHeight (256/179) in TXT0
        let tt_override = route_mtext_with_profile(
            &fonts,
            r"{\fSimSun|b1|i0;AB宋体}",
            &pb_ac,
            ls,
            [0.0, 0.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        assert!(
            tt_override.shx_strokes.is_empty(),
            "TrueType \\fSimSun; must route ASCII + CJK to TXT0"
        );
        assert_eq!(tt_override.ttf_runs.len(), 1);
        assert_eq!(tt_override.ttf_runs[0].font_name, "SimSun");
        assert_eq!(tt_override.ttf_runs[0].decor_flags, TEXT_DECOR_BOLD);
        assert!(
            (tt_override.ttf_runs[0].basis_v[1] - 100.0 * (256.0 / 179.0)).abs() < 1e-3,
            "TrueType \\fSimSun; must preserve CapHeight 256/179 scaling, got {}",
            tt_override.ttf_runs[0].basis_v[1]
        );
    }

    #[test]
    fn uppercase_inline_font_preserves_registered_or_base_truetype_while_routing_shx() {
        let mut fonts = TextFontResources::load_open_assets();
        let ls = CadMTextLineSpacing::default();

        // 1. Base style has ttf_family = "Calibri": uppercase \FCalibri; must stay TrueType.
        let calibri_base = TextStyleInput {
            ttf_family: "Calibri",
            height_mode: FontHeightMode::CapHeight,
            ..TextStyleInput::default()
        };
        let via_base = route_mtext_with_profile(
            &fonts,
            r"{\FCalibri;AB}",
            &calibri_base,
            ls,
            [0.0, 0.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        assert!(
            via_base.shx_strokes.is_empty(),
            "\\FCalibri; matching base.ttf_family must route ASCII to TXT0"
        );
        assert_eq!(via_base.ttf_runs.len(), 1);
        assert_eq!(via_base.ttf_runs[0].font_name, "Calibri");
        assert!(
            (via_base.ttf_runs[0].basis_v[1] - 100.0 * (256.0 / 183.0)).abs() < 1e-3,
            "\\FCalibri; matching base.ttf_family must keep CapHeight scaling, got {}",
            via_base.ttf_runs[0].basis_v[1]
        );

        // 1b. Base style has font_file = "Calibri.ttf" with empty ttf_family: \FCalibri; stays TrueType.
        let calibri_file_base = TextStyleInput {
            font_file: "Calibri.ttf",
            ttf_family: "",
            height_mode: FontHeightMode::CapHeight,
            ..TextStyleInput::default()
        };
        let via_file_base = route_mtext_with_profile(
            &fonts,
            r"{\FCalibri;AB}",
            &calibri_file_base,
            ls,
            [0.0, 0.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        assert!(
            via_file_base.shx_strokes.is_empty(),
            "\\FCalibri; matching base font_file=\"Calibri.ttf\" must route ASCII to TXT0"
        );
        assert_eq!(via_file_base.ttf_runs.len(), 1);
        assert_eq!(via_file_base.ttf_runs[0].font_name, "Calibri");

        // 1c. Canonical TrueType filename aliases (\Ftimesbd;, \Fcourbd;, \Ftahomabd;, \Fverdanab;)
        //     must route to TrueType on an SHX base style.
        let shx_base_check = TextStyleInput {
            font_file: "gbeitc.shx",
            bigfont_file: "hztxt.shx",
            height_mode: FontHeightMode::CapHeight,
            ..TextStyleInput::default()
        };
        for (raw, expected_fam) in [
            (r"{\Ftimesbd;AB}", "Times New Roman"),
            (r"{\Fcourbd;AB}", "Courier New"),
            (r"{\Ftahomabd;AB}", "Tahoma"),
            (r"{\Fverdanab;AB}", "Verdana"),
        ] {
            let out = route_mtext_with_profile(
                &fonts,
                raw,
                &shx_base_check,
                ls,
                [0.0, 0.0],
                100.0,
                0.0,
                0.0,
                1.0,
                0.0,
                1,
            );
            assert!(
                out.shx_strokes.is_empty(),
                "canonical TrueType alias {raw} must route ASCII to TXT0"
            );
            assert_eq!(out.ttf_runs.len(), 1);
            assert_eq!(out.ttf_runs[0].font_name, expected_fam);
        }

        // 2. Registered TTF in fonts.ttf_pool: uppercase \FCalibri; on an SHX base style must
        //    resolve to the registered TrueType face (cap_height_ratio = 1.5).
        fonts.ttf_pool.insert(
            "calibri".to_string(),
            RegisteredTtfFont {
                bytes: Vec::new(),
                face_index: 0,
                cap_height_ratio: 1.5,
            },
        );
        let shx_base = TextStyleInput {
            font_file: "gbeitc.shx",
            bigfont_file: "hztxt.shx",
            height_mode: FontHeightMode::CapHeight,
            ..TextStyleInput::default()
        };
        let via_pool = route_mtext_with_profile(
            &fonts,
            r"{\FCalibri;AB}",
            &shx_base,
            ls,
            [0.0, 0.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        assert!(
            via_pool.shx_strokes.is_empty(),
            "\\FCalibri; registered in ttf_pool must route ASCII to TXT0"
        );
        assert_eq!(via_pool.ttf_runs.len(), 1);
        assert_eq!(via_pool.ttf_runs[0].font_name, "Calibri");
        assert!(
            (via_pool.ttf_runs[0].basis_v[1] - 150.0).abs() < 1e-3,
            "registered Calibri must apply its 1.5 cap_height_ratio, got {}",
            via_pool.ttf_runs[0].basis_v[1]
        );

        // 3. Unregistered SHX names (\Fgbenor; and \Fcustomshx;) must still route via resolve_shx.
        for raw in [r"{\Fgbenor;AB暖}", r"{\Fcustomshx;AB暖}"] {
            let out = route_mtext_with_profile(
                &fonts,
                raw,
                &shx_base,
                ls,
                [0.0, 0.0],
                100.0,
                0.0,
                0.0,
                1.0,
                0.0,
                1,
            );
            assert!(
                !out.shx_strokes.is_empty(),
                "{raw} must route ASCII to SHX LIN0 strokes"
            );
            assert_eq!(out.ttf_runs.len(), 1);
            assert!(
                (out.ttf_runs[0].basis_v[1] - 100.0).abs() < 1e-4,
                "{raw} must keep SHX em_scale = 1.0 (100.0), got {}",
                out.ttf_runs[0].basis_v[1]
            );
        }
    }

    #[test]
    fn bigfont_compact_punct_scopes_strictly_to_standard_chinese_bigfont_stems() {
        let fonts = TextFontResources::load_open_assets();
        let enc = xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936");

        // 1. Standard Chinese BigFont (`hztxt.shx`) compresses `，` and `。` to 80/127 H.
        let hz_style = TextStyleInput {
            font_file: "gbenor.shx",
            bigfont_file: "hztxt.shx",
            ..TextStyleInput::default()
        };
        let hz_w = measure_single_line_text_width_with_profile(
            &fonts,
            "，。",
            "gbenor.shx",
            &hz_style,
            enc,
            100.0,
            1.0,
        );
        let expected_hz = 2.0 * 100.0 * BIGFONT_PUNCT_ADVANCE_NORM;
        assert!(
            (hz_w - expected_hz).abs() < 1e-3,
            "hztxt.shx must compress fullwidth punct to 80/127 H ({expected_hz:.3}), got {hz_w:.3}"
        );
        let hz_routed = route_single_line_text_with_profile(
            &fonts,
            "中，。",
            "gbenor.shx",
            &hz_style,
            enc,
            [0.0, 0.0],
            [0.0, 0.0],
            100.0,
            0.0,
            1.0,
            0.0,
            0,
            0,
        );
        assert_eq!(
            hz_routed.ttf_runs.len(),
            2,
            "TXT0 must split on char_x_scale transition between Hanzi (1.0) and compact punct (80/127)"
        );
        assert!((hz_routed.ttf_runs[0].basis_u[0] - 100.0).abs() < 1e-4);
        assert!(
            (hz_routed.ttf_runs[1].basis_u[0] - 100.0 * BIGFONT_PUNCT_ADVANCE_NORM).abs() < 1e-4
        );

        // 2. Non-Chinese BigFonts (`extfont.shx`, `bigfont.shx`, `whgtxt.shx`) must keep full 1.0 H.
        for non_cn_bf in ["extfont.shx", "bigfont.shx", "whgtxt.shx"] {
            let st = TextStyleInput {
                font_file: "simplex.shx",
                bigfont_file: non_cn_bf,
                ..TextStyleInput::default()
            };
            let w = measure_single_line_text_width_with_profile(
                &fonts,
                "，。",
                "simplex.shx",
                &st,
                enc,
                100.0,
                1.0,
            );
            assert!(
                (w - 200.0).abs() < 1e-3,
                "non-Chinese BigFont {non_cn_bf} must preserve 1.0 H punct advance (200.0), got {w:.3}"
            );
        }

        // 3. GB-narrow BigFont (`gbcbig.shx`) must keep 99/136 H without extra 80/127 compression.
        let gb_style = TextStyleInput {
            font_file: "gbenor.shx",
            bigfont_file: "gbcbig.shx",
            ..TextStyleInput::default()
        };
        let gb_w = measure_single_line_text_width_with_profile(
            &fonts,
            "，。",
            "gbenor.shx",
            &gb_style,
            enc,
            100.0,
            1.0,
        );
        assert!(
            (gb_w - 2.0 * 100.0 * GB_NARROW_CJK_RATIO).abs() < 1e-3,
            "gbcbig.shx must preserve 99/136 H punct advance, got {gb_w:.3}"
        );

        // 4. Mounted primary SHX in shx_pool (`font_file = "hztxt.shx"`, `bigfont_file = ""`)
        //    must bypass Tier-2 compact punctuation fallback.
        let mut mounted_fonts = TextFontResources::load_open_assets();
        let native_hz = ShxFont::parse(&build_xcad_simplex_shx()).expect("valid simplex shx");
        mounted_fonts.register_shx_font("hztxt.shx", native_hz);
        let primary_hz_style = TextStyleInput {
            font_file: "hztxt.shx",
            bigfont_file: "",
            ..TextStyleInput::default()
        };
        let mounted_hz_w = measure_single_line_text_width_with_profile(
            &mounted_fonts,
            "，。",
            "hztxt.shx",
            &primary_hz_style,
            enc,
            100.0,
            1.0,
        );
        assert!(
            (mounted_hz_w - 200.0).abs() < 1e-3,
            "mounted primary hztxt.shx in shx_pool must bypass Tier-2 80/127 punct scaling (200.0), got {mounted_hz_w:.3}"
        );
    }

    #[test]
    fn sheet_cjk_advance_table_matches_vectorizer_cjk_metrics_table_across_bmp() {
        for cp in 0x0000u32..=0xFFFFu32 {
            let Some(ch) = char::from_u32(cp) else {
                continue;
            };
            assert_eq!(
                xcad_dwg_sandbox::lookup_cjk_advance_norm(ch),
                crate::cjk_metrics_table::lookup_cjk_advance_norm(ch),
                "CJK advance table drift at U+{cp:04X} ({ch:?})"
            );
        }
    }

    #[test]
    fn r26_mtext_center_right_tabs_and_close_tab_stops() {
        let fonts = TextFontResources::default();
        let style_input = TextStyleInput {
            font_file: "",
            bigfont_file: "",
            ttf_family: "SimSun",
            bold: false,
            italic: false,
            height_mode: FontHeightMode::CapHeight,
            codepage_enc: None,
        };

        // 1. Right-aligned (attachment=3) tabbed MTEXT at anchor_x=0.0 must end at X <= 0.0 (never jump past right anchor!).
        let right = route_mtext_with_profile(
            &fonts,
            r"{\pxt5;1.	Body}",
            &style_input,
            CadMTextLineSpacing::default(),
            [0.0, 0.0],
            500.0,
            0.0,
            0.0,
            1.0,
            0.0,
            3, // Top-Right
        );
        assert!(right.ttf_runs.len() >= 2);
        let max_right_x = right
            .ttf_runs
            .iter()
            .map(|r| r.anchor[0] + r.basis_u[0] * r.advance_units)
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            max_right_x.abs() < 1.0,
            "right-aligned tabbed MTEXT must terminate strictly at anchor X=0.0, got {max_right_x:.3}"
        );

        // 2. Close tab stops: with width_factor=0.8, "12." ends at ~1358 (<1500, within 0.5*H*wf=200);
        //    both "1.\tA" and "12.\tB" must land on exact X=1500.0 without overshooting past 1500.
        let close = route_mtext_with_profile(
            &fonts,
            r"\pi-1000,l1500,t500;1.	A\P12.	B",
            &style_input,
            CadMTextLineSpacing::default(),
            [0.0, 0.0],
            500.0,
            0.0,
            0.0,
            0.8,
            0.0,
            1, // Top-Left
        );
        let x_a = close
            .ttf_runs
            .iter()
            .find(|r| r.text == "A")
            .expect("run A")
            .anchor[0];
        let x_b = close
            .ttf_runs
            .iter()
            .find(|r| r.text == "B")
            .expect("run B")
            .anchor[0];
        assert!(
            (x_a - 1500.0).abs() < 1e-3 && (x_b - 1500.0).abs() < 1e-3,
            "close tab stops must align both 'A' ({x_a:.3}) and 'B' ({x_b:.3}) to exact 1500.0"
        );
    }

    #[test]
    fn locate_open_asset_with_roots_follows_explicit_exe_cwd_priority() {
        let base =
            std::env::temp_dir().join(format!("xcad-text-layout-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);

        let explicit_dir = base.join("explicit_assets");
        let explicit_fonts = explicit_dir.join("fonts-open");
        let exe_root = base.join("install_root");
        let exe_bin = exe_root.join("bin");
        let exe_assets_fonts = exe_root.join("assets").join("fonts-open");
        let cwd_root = base.join("workspace_root");
        let cwd_nested = cwd_root.join("a").join("b");
        let cwd_assets_fonts = cwd_root.join("assets").join("fonts-open");

        std::fs::create_dir_all(&explicit_fonts).unwrap();
        std::fs::create_dir_all(&exe_bin).unwrap();
        std::fs::create_dir_all(&exe_assets_fonts).unwrap();
        std::fs::create_dir_all(&cwd_nested).unwrap();
        std::fs::create_dir_all(&cwd_assets_fonts).unwrap();

        let filename = "test-simplex.shx";
        let cwd_file = cwd_assets_fonts.join(filename);
        let exe_file = exe_assets_fonts.join(filename);
        let explicit_direct = explicit_dir.join(filename);
        let explicit_nested = explicit_fonts.join(filename);

        // 0. Missing everywhere -> None.
        assert_eq!(
            locate_open_asset_with_roots(
                filename,
                Some(&explicit_dir),
                Some(&exe_bin),
                Some(&cwd_nested),
            ),
            None
        );

        // 1. Only in cwd ancestor -> found via cwd walk (up 5 levels).
        std::fs::write(&cwd_file, b"cwd").unwrap();
        assert_eq!(
            locate_open_asset_with_roots(
                filename,
                Some(&explicit_dir),
                Some(&exe_bin),
                Some(&cwd_nested),
            ),
            Some(cwd_file.clone())
        );

        // 2. Added to exe_dir ancestor -> exe_dir takes priority over cwd.
        std::fs::write(&exe_file, b"exe").unwrap();
        assert_eq!(
            locate_open_asset_with_roots(
                filename,
                Some(&explicit_dir),
                Some(&exe_bin),
                Some(&cwd_nested),
            ),
            Some(exe_file.clone())
        );

        // 3. Added directly under explicit_assets_dir -> explicit beats exe_dir.
        std::fs::write(&explicit_direct, b"explicit-direct").unwrap();
        assert_eq!(
            locate_open_asset_with_roots(
                filename,
                Some(&explicit_dir),
                Some(&exe_bin),
                Some(&cwd_nested),
            ),
            Some(explicit_direct.clone())
        );

        // 4. Added under explicit_assets_dir/fonts-open -> fonts-open/<file> beats <file>.
        std::fs::write(&explicit_nested, b"explicit-nested").unwrap();
        assert_eq!(
            locate_open_asset_with_roots(
                filename,
                Some(&explicit_dir),
                Some(&exe_bin),
                Some(&cwd_nested),
            ),
            Some(explicit_nested)
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn explicit_ttf_variant_stems_preserve_implied_bold_italic_unless_inline_overrides() {
        let fonts = TextFontResources::load_open_assets();
        let enc = xcad_dwg_sandbox::encoding_from_dwgcodepage("ANSI_936");
        let cases: &[(&str, &str, bool, bool)] = &[
            ("msyhbd.ttc", "Microsoft YaHei", true, false),
            ("Microsoft YaHei Bold", "Microsoft YaHei", true, false),
            ("Microsoft YaHei UI Bold", "Microsoft YaHei", true, false),
            ("dengb.ttf", "DengXian", true, false),
            ("DengXian Bold", "DengXian", true, false),
            ("arialnb.ttf", "Arial Narrow", true, false),
            ("arialni.ttf", "Arial Narrow", false, true),
            ("arialnbi.ttf", "Arial Narrow", true, true),
            ("msyhl.ttc", "Microsoft YaHei Light", false, false),
        ];

        for &(raw_font, expected_family, exp_bold, exp_italic) in cases {
            let style = TextStyleInput {
                font_file: raw_font,
                ..TextStyleInput::default()
            };
            let out = route_single_line_text_with_profile(
                &fonts,
                "AB",
                raw_font,
                &style,
                enc,
                [0.0, 0.0],
                [0.0, 0.0],
                100.0,
                0.0,
                1.0,
                0.0,
                0,
                0,
            );
            assert_eq!(out.ttf_runs.len(), 1, "raw_font={raw_font}");
            let run = &out.ttf_runs[0];
            assert_eq!(run.font_name, expected_family, "raw_font={raw_font}");
            assert_eq!(
                (run.decor_flags & TEXT_DECOR_BOLD) != 0,
                exp_bold,
                "raw_font={raw_font} bold mismatch"
            );
            assert_eq!(
                (run.decor_flags & TEXT_DECOR_ITALIC) != 0,
                exp_italic,
                "raw_font={raw_font} italic mismatch"
            );
        }

        // Inline override `\farialnbi|b0|i0;` must explicitly disable implied bold/italic,
        // while `\farialnbi;` with no explicit `|b`/`|i` inherits implied bold+italic.
        let mtext_implied = route_mtext_with_profile(
            &fonts,
            r"\farialnbi;BoldItalicNarrow",
            &TextStyleInput::default(),
            CadMTextLineSpacing::default(),
            [0.0, 0.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        assert_eq!(mtext_implied.ttf_runs.len(), 1);
        assert_eq!(mtext_implied.ttf_runs[0].font_name, "Arial Narrow");
        assert_eq!(
            mtext_implied.ttf_runs[0].decor_flags & (TEXT_DECOR_BOLD | TEXT_DECOR_ITALIC),
            TEXT_DECOR_BOLD | TEXT_DECOR_ITALIC,
            "inline \\farialnbi; without |b/|i must preserve implied bold+italic"
        );

        let mtext_override = route_mtext_with_profile(
            &fonts,
            r"\farialnbi|b0|i0;PlainNarrow",
            &TextStyleInput::default(),
            CadMTextLineSpacing::default(),
            [0.0, 0.0],
            100.0,
            0.0,
            0.0,
            1.0,
            0.0,
            1,
        );
        assert_eq!(mtext_override.ttf_runs.len(), 1);
        let ov_run = &mtext_override.ttf_runs[0];
        assert_eq!(ov_run.font_name, "Arial Narrow");
        assert_eq!(
            ov_run.decor_flags & (TEXT_DECOR_BOLD | TEXT_DECOR_ITALIC),
            0,
            "explicit |b0|i0 inline override must disable implied bold/italic"
        );
    }
}
