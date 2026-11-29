//! Unified CAD intermediate representation (IR) shared by the DWG WASI sandbox and DXF parser.

use std::collections::BTreeMap;
use std::fmt;

/// Structured error returned by container sniffing, DXF parsing, DWG sandbox, or SHX VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxError {
    UnsupportedFormat(String),
    MalformedInput(String),
    WasmNotFound(String),
    WasmRuntime(String),
    Timeout(String),
    MemoryLimitExceeded(String),
    Io(String),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat(m) => write!(f, "unsupported CAD format: {m}"),
            Self::MalformedInput(m) => write!(f, "malformed CAD input: {m}"),
            Self::WasmNotFound(m) => write!(f, "DWG WASI module not found: {m}"),
            Self::WasmRuntime(m) => write!(f, "DWG WASI runtime error: {m}"),
            Self::Timeout(m) => write!(f, "DWG WASI timeout: {m}"),
            Self::MemoryLimitExceeded(m) => write!(f, "DWG WASI memory limit exceeded: {m}"),
            Self::Io(m) => write!(f, "I/O error: {m}"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// Normalized CAD color representation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CadColor {
    #[default]
    ByLayer,
    ByBlock,
    Aci(u8),
    TrueColor([u8; 3]),
}

impl CadColor {
    /// Normalizes ACI index (`256` = ByLayer, `0` = ByBlock, `<0` = off layer color) and optional 24-bit RGB.
    #[must_use]
    pub fn from_cad_values(aci: i16, true_color_rgb: Option<u32>) -> Self {
        if let Some(rgb) = true_color_rgb {
            return Self::TrueColor([
                ((rgb >> 16) & 0xFF) as u8,
                ((rgb >> 8) & 0xFF) as u8,
                (rgb & 0xFF) as u8,
            ]);
        }
        let abs_aci = aci.unsigned_abs();
        match abs_aci {
            0 => Self::ByBlock,
            256 => Self::ByLayer,
            1..=255 => Self::Aci(abs_aci as u8),
            _ => Self::ByLayer,
        }
    }
}

/// Normalized CAD lineweight (`-1` ByLayer, `-2` ByBlock, `-3` Default, `>= 0` in 0.01mm).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CadLineweight {
    #[default]
    ByLayer,
    ByBlock,
    Default,
    /// Lineweight in units of `0.01 mm` (e.g., `25` = `0.25 mm`).
    Mm100(u8),
}

impl CadLineweight {
    /// Converts a DXF group 370 / DWG lineweight value (in 0.01 mm, or negative special values).
    #[must_use]
    pub fn from_dxf_370(v: i16) -> Self {
        match v {
            -1 => Self::ByLayer,
            -2 => Self::ByBlock,
            -3 => Self::Default,
            n if n >= 0 => Self::Mm100((n.min(255)) as u8),
            _ => Self::Default,
        }
    }

    /// Converts a bridge `linewt_01mm` value (where positive values are in 0.01 mm already or 0.1 mm).
    #[must_use]
    pub fn from_hundredths_mm(v: i16) -> Self {
        Self::from_dxf_370(v)
    }
}

/// Drawing-level header variables normalized from DWG or DXF `HEADER`.
#[derive(Clone, Debug, PartialEq)]
pub struct CadHeader {
    pub version: String,
    pub codepage: String,
    pub ltscale: f64,
    pub psltscale: bool,
    pub ins_units: u16,
    pub measurement: u8,
    pub extmin: [f64; 3],
    pub extmax: [f64; 3],
}

impl Default for CadHeader {
    fn default() -> Self {
        Self {
            version: "AC1015".to_string(),
            codepage: "ANSI_1252".to_string(),
            ltscale: 1.0,
            psltscale: true,
            ins_units: 4,
            measurement: 1,
            extmin: [0.0; 3],
            extmax: [0.0; 3],
        }
    }
}

/// Normalized layer table record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CadLayer {
    pub name: String,
    pub visible: bool,
    pub frozen: bool,
    pub locked: bool,
    pub plottable: bool,
    pub color: CadColor,
    pub lineweight: CadLineweight,
    pub linetype: String,
}

impl Default for CadLayer {
    fn default() -> Self {
        Self {
            name: "0".to_string(),
            visible: true,
            frozen: false,
            locked: false,
            plottable: true,
            color: CadColor::Aci(7),
            lineweight: CadLineweight::Default,
            linetype: "CONTINUOUS".to_string(),
        }
    }
}

/// Single dash/gap/dot element inside an `LTYPE` definition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CadLinetypeElement {
    /// Positive = dash, negative = gap, `0.0` = dot.
    pub length: f64,
    /// Complex element flags (`74` in DXF, non-zero indicates embedded shape or text).
    pub complex_flag: u16,
}

/// Normalized `LTYPE` table entry.
#[derive(Clone, Debug, PartialEq)]
pub struct CadLinetype {
    pub name: String,
    /// Declared total pattern period (`40` in DXF / `pattern_len` in DWG).
    pub pattern_length: f64,
    pub elements: Vec<CadLinetypeElement>,
}

/// Normalized `STYLE` table entry.
#[derive(Clone, Debug, PartialEq)]
pub struct CadTextStyle {
    pub name: String,
    pub font_file: String,
    pub bigfont_file: String,
    pub width_factor: f64,
    /// Oblique angle in radians.
    pub oblique_rad: f64,
}

impl Default for CadTextStyle {
    fn default() -> Self {
        Self {
            name: "Standard".to_string(),
            font_file: "xcad-simplex.shx".to_string(),
            bigfont_file: String::new(),
            width_factor: 1.0,
            oblique_rad: 0.0,
        }
    }
}

/// Common metadata for every CAD entity.
#[derive(Clone, Debug, PartialEq)]
pub struct CadEntityCommon {
    pub handle: u64,
    pub layer: String,
    pub linetype: String,
    pub color: CadColor,
    pub alpha: u8,
    pub alpha_by_block: bool,
    pub lineweight: CadLineweight,
    pub ltscale: f64,
    pub invisible: bool,
    pub extrusion: [f64; 3],
    /// `true` when the entity lives in paper space (DXF group `67 == 1` or paper layout block).
    pub in_paper_space: bool,
    /// Optional explicit layout/block owner name (e.g. `*Model_Space`, `*Paper_Space`).
    pub owner_block: String,
    /// Optional owner block handle (DXF group `330`).
    pub owner_handle: Option<u64>,
    /// Optional explicit layout tab name (DXF group `410`).
    pub layout_name: String,
}

impl Default for CadEntityCommon {
    fn default() -> Self {
        Self {
            handle: 0,
            layer: "0".to_string(),
            linetype: "BYLAYER".to_string(),
            color: CadColor::ByLayer,
            alpha: 255,
            alpha_by_block: false,
            lineweight: CadLineweight::ByLayer,
            ltscale: 1.0,
            invisible: false,
            extrusion: [0.0, 0.0, 1.0],
            in_paper_space: false,
            owner_block: "*Model_Space".to_string(),
            owner_handle: None,
            layout_name: String::new(),
        }
    }
}

/// 2D polyline vertex with optional bulge factor (`tan(theta / 4)`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CadPolylineVertex {
    pub x: f64,
    pub y: f64,
    pub bulge: f64,
}

/// A single closed/open boundary loop inside a `HATCH` entity.
#[derive(Clone, Debug, PartialEq)]
pub struct CadHatchLoop {
    pub closed: bool,
    pub vertices: Vec<CadPolylineVertex>,
}

/// Normalized paper-space viewport entity.
#[derive(Clone, Debug, PartialEq)]
pub struct CadViewport {
    /// Viewport ID (`69` in DXF; `1` is the overall paper viewport which MUST be skipped during baking).
    pub id: i16,
    /// Active status (`on_off > 0` in DWG / group `68 > 0` in DXF).
    pub active: bool,
    pub status_flags: u32,
    pub paper_center: [f64; 2],
    pub paper_size: [f64; 2],
    pub model_target: [f64; 3],
    pub view_dir: [f64; 3],
    /// View center in DCS coordinates (`12/22` in DXF, `VIEWCTR` in DWG).
    pub view_center_dcs: [f64; 2],
    /// View height in DCS units (`45` in DXF, `VIEWSIZE` in DWG).
    pub view_height_dcs: f64,
    /// View twist angle normalized to **radians** (DXF group `51` degrees converted to radians).
    pub view_twist_rad: f64,
    /// Per-viewport frozen layer names (`331` / `341` in DXF, `frozen_layers` in DWG).
    pub frozen_layers: Vec<String>,
    /// Optional non-rectangular clip boundary vertices in paper space.
    pub clip_polygon: Vec<[f64; 2]>,
}

impl Default for CadViewport {
    fn default() -> Self {
        Self {
            id: 2,
            active: true,
            status_flags: 0,
            paper_center: [0.0, 0.0],
            paper_size: [100.0, 100.0],
            model_target: [0.0, 0.0, 0.0],
            view_dir: [0.0, 0.0, 1.0],
            view_center_dcs: [0.0, 0.0],
            view_height_dcs: 100.0,
            view_twist_rad: 0.0,
            frozen_layers: Vec::new(),
            clip_polygon: Vec::new(),
        }
    }
}

/// Normalized geometry variants across DWG and DXF.
#[derive(Clone, Debug, PartialEq)]
pub enum CadEntityKind {
    Line {
        start: [f64; 3],
        end: [f64; 3],
    },
    LwPolyline {
        /// Normalized closed flag (DWG `flag & 0x200` and DXF `flag & 0x01` both map here).
        closed: bool,
        /// `PLINEGEN` flag (`flag & 0x80`): continuous linetype generation across vertices.
        plinegen: bool,
        elevation: f64,
        const_width: f64,
        vertices: Vec<CadPolylineVertex>,
    },
    Circle {
        center: [f64; 3],
        radius: f64,
    },
    Arc {
        center: [f64; 3],
        radius: f64,
        /// Start angle in radians.
        start_angle_rad: f64,
        /// End angle in radians.
        end_angle_rad: f64,
    },
    Ellipse {
        center: [f64; 3],
        major_axis: [f64; 3],
        axis_ratio: f64,
        start_param: f64,
        end_param: f64,
    },
    Spline {
        degree: u16,
        closed: bool,
        knots: Vec<f64>,
        control_points: Vec<[f64; 4]>,
        fit_points: Vec<[f64; 3]>,
    },
    Text {
        ins_pt: [f64; 3],
        align_pt: [f64; 2],
        height: f64,
        rotation_rad: f64,
        width_factor: f64,
        oblique_rad: f64,
        horiz_align: u16,
        vert_align: u16,
        style: String,
        raw_text: String,
    },
    MText {
        ins_pt: [f64; 3],
        x_axis_dir: [f64; 3],
        height: f64,
        rect_width: f64,
        attachment: u16,
        style: String,
        raw_text: String,
    },
    Insert {
        block_name: String,
        ins_pt: [f64; 3],
        scale: [f64; 3],
        rotation_rad: f64,
        num_cols: u16,
        num_rows: u16,
        col_spacing: f64,
        row_spacing: f64,
        attribs: Vec<CadEntity>,
    },
    Solid {
        elevation: f64,
        corners: [[f64; 2]; 4],
    },
    Hatch {
        is_solid: bool,
        elevation: f64,
        pattern_name: String,
        loops: Vec<CadHatchLoop>,
    },
    Wipeout {
        /// World/paper polygon boundary vertices.
        boundary: Vec<[f64; 2]>,
        elevation: f64,
    },
    Viewport(CadViewport),
    Point {
        pos: [f64; 3],
    },
}

/// Complete normalized CAD entity.
#[derive(Clone, Debug, PartialEq)]
pub struct CadEntity {
    pub common: CadEntityCommon,
    pub kind: CadEntityKind,
}

/// Reusable CAD block definition (`BLOCKS` section / `BLOCK_HEADER`).
#[derive(Clone, Debug, PartialEq)]
pub struct CadBlock {
    pub name: String,
    pub base_pt: [f64; 3],
    pub entities: Vec<CadEntity>,
}

/// Normalized layout (Model space or a named Paper space layout).
#[derive(Clone, Debug, PartialEq)]
pub struct CadLayout {
    pub name: String,
    pub block_name: String,
    pub is_paper: bool,
    pub tab_order: i16,
    pub entities: Vec<CadEntity>,
}

/// Unified CAD document produced by either the DXF parser or DWG WASI sandbox.
#[derive(Clone, Debug, PartialEq)]
pub struct CadDocument {
    pub source_format: String,
    pub header: CadHeader,
    pub layers: Vec<CadLayer>,
    pub linetypes: Vec<CadLinetype>,
    pub styles: Vec<CadTextStyle>,
    pub blocks: BTreeMap<String, CadBlock>,
    pub layouts: Vec<CadLayout>,
}

impl CadDocument {
    #[must_use]
    pub fn new(source_format: impl Into<String>) -> Self {
        Self {
            source_format: source_format.into(),
            header: CadHeader::default(),
            layers: vec![CadLayer::default()],
            linetypes: Vec::new(),
            styles: vec![CadTextStyle::default()],
            blocks: BTreeMap::new(),
            layouts: Vec::new(),
        }
    }

    /// Normalizes DWG `LWPOLYLINE` flag (`0x200` = closed, `0x100` = plinegen).
    #[must_use]
    pub const fn decode_dwg_lwpolyline_flags(flag: u16) -> (bool, bool) {
        ((flag & 0x0200) != 0, (flag & 0x0100) != 0)
    }

    /// Normalizes DXF `LWPOLYLINE` group 70 flag (`0x01` = closed, `0x80` = plinegen).
    #[must_use]
    pub const fn decode_dxf_lwpolyline_flags(flag: u16) -> (bool, bool) {
        ((flag & 0x0001) != 0, (flag & 0x0080) != 0)
    }
}
