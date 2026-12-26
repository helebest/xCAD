//! Decoders for DWG object framing, EED, symbol tables, dictionaries, layouts,
//! `IMAGEDEF`, `SPATIAL_FILTER`, and `XRECORD`.

use super::bits::{
    decode_dwg_lineweight, locate_r2007_string_stream_u64, DwgBitReader, DwgColorValue, DwgRelease,
};
use super::header_classes::{dwg_crc16, DwgClassDef, HandleIndex, ParsedHeader};
use super::{check_deadline, DwgContainer};
use crate::ir::{CadLineweight, CadSpatialFilter, SandboxError};
use encoding_rs::Encoding;
use std::collections::HashMap;
use std::time::Instant;

const MAX_OBJECT_SIZE_BYTES: usize = 128 * 1024 * 1024;
const MAX_REACTORS: usize = 100_000;
const MAX_TABLE_ENTRIES: usize = 250_000;
const MAX_BLOCK_OWNED_ENTITIES: usize = 2_000_000;
const MAX_DICT_ITEMS: usize = 1_000_000;
const STREAMING_DICT_THRESHOLD: usize = 4_096;
const MAX_XRECORD_ITEMS: usize = 65_536;
const DWG_OBJECT_CRC16_SEED: u16 = 0xC0C1;

/// Normalized object/entity type resolved across fixed (`< 500`) and dynamic (`>= 500`) class codes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DwgObjectKind {
    // Graphical entities
    Text,
    Attrib,
    SeqEnd,
    Insert,
    MInsert,
    Vertex2d,
    Polyline2d,
    Arc,
    Circle,
    Line,
    Dimension(u16),
    Point,
    Face3d,
    Solid,
    Viewport,
    Ellipse,
    Spline,
    MText,
    Leader,
    LwPolyline,
    Hatch,
    Wipeout,
    Image,
    Ole2Frame,
    AcadTable,
    ProxyEntity,
    CustomEntity(String),
    // Non-graphical objects
    Dictionary,
    BlockControl,
    BlockHeader,
    LayerControl,
    Layer,
    StyleControl,
    Style,
    LtypeControl,
    Ltype,
    AppIdControl,
    AppId,
    VportControl,
    Vport,
    Xrecord,
    Layout,
    ImageDef,
    SpatialFilter,
    Other,
}

impl DwgObjectKind {
    #[must_use]
    pub const fn is_control_object(&self) -> bool {
        matches!(
            self,
            Self::BlockControl
                | Self::LayerControl
                | Self::StyleControl
                | Self::LtypeControl
                | Self::AppIdControl
                | Self::VportControl
        )
    }

    #[must_use]
    pub const fn is_entity(&self) -> bool {
        matches!(
            self,
            Self::Text
                | Self::Attrib
                | Self::SeqEnd
                | Self::Insert
                | Self::MInsert
                | Self::Vertex2d
                | Self::Polyline2d
                | Self::Arc
                | Self::Circle
                | Self::Line
                | Self::Dimension(_)
                | Self::Point
                | Self::Face3d
                | Self::Solid
                | Self::Viewport
                | Self::Ellipse
                | Self::Spline
                | Self::MText
                | Self::Leader
                | Self::LwPolyline
                | Self::Hatch
                | Self::Wipeout
                | Self::Image
                | Self::Ole2Frame
                | Self::AcadTable
                | Self::ProxyEntity
                | Self::CustomEntity(_)
        )
    }
}

/// Raw Extended Entity Data (EED) block attached to a DWG object/entity.
#[derive(Clone, Debug)]
pub struct EedBlock {
    pub app_handle: u64,
    pub raw: Vec<u8>,
}

/// Decoded framing for a single DWG object record in `AcDb:AcDbObjects`.
pub struct RawObjectFrame<'a> {
    pub raw_type: u16,
    pub kind: DwgObjectKind,
    pub handle: u64,
    pub body: &'a [u8],
    pub bitsize: usize,
    pub dat: DwgBitReader<'a>,
    pub str_dat: Option<DwgBitReader<'a>>,
    pub hdl_dat: DwgBitReader<'a>,
    pub eed: Vec<EedBlock>,
}

#[derive(Clone, Debug)]
pub struct DecodedLayer {
    pub handle: u64,
    pub name: String,
    pub off: bool,
    pub frozen: bool,
    pub locked: bool,
    pub plottable: bool,
    pub color: DwgColorValue,
    pub lineweight: CadLineweight,
    pub ltype_handle: u64,
}

#[derive(Clone, Debug)]
pub struct DecodedLtypeDash {
    pub length: f64,
    pub shape_flag: u16,
    pub complex_shapecode: u16,
    pub style_handle: u64,
    pub scale: f64,
    pub rotation_rad: f64,
    pub offset_x: f64,
    pub offset_y: f64,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct DecodedLtype {
    pub handle: u64,
    pub name: String,
    pub pattern_length: f64,
    pub dashes: Vec<DecodedLtypeDash>,
}

#[derive(Clone, Debug)]
pub struct DecodedStyle {
    pub handle: u64,
    pub name: String,
    pub font_file: String,
    pub bigfont_file: String,
    pub width_factor: f64,
    pub oblique_rad: f64,
    pub fixed_height: f64,
    pub eed: Vec<EedBlock>,
}

#[derive(Clone, Debug)]
pub struct DecodedBlockHeader {
    pub handle: u64,
    pub name: String,
    pub anonymous: bool,
    pub base_pt: [f64; 3],
    pub owned_entity_handles: Vec<u64>,
    pub first_entity: u64,
    pub last_entity: u64,
    pub layout_handle: u64,
}

#[derive(Clone, Debug)]
pub struct DecodedLayout {
    pub handle: u64,
    pub name: String,
    pub tab_order: i16,
    pub block_header_handle: u64,
    pub paper_size: Option<[f64; 2]>,
    pub plot_paper_units: Option<u8>,
    pub lim_min: Option<[f64; 2]>,
    pub lim_max: Option<[f64; 2]>,
    pub ext_min: Option<[f64; 2]>,
    pub ext_max: Option<[f64; 2]>,
}

#[derive(Clone, Debug)]
pub enum XrecordValue {
    String(String),
    Int16(i16),
    Int32(i32),
    Point3d([f64; 3]),
    Other,
}

#[derive(Clone, Debug)]
pub struct XrecordEntry {
    pub group_code: i16,
    pub value: XrecordValue,
}

#[derive(Clone, Debug)]
pub struct DecodedSpatialFilter {
    pub handle: u64,
    pub xdic_handle: u64,
    pub clip_enabled: bool,
    pub clip_verts: Vec<[f64; 2]>,
    pub inverse_transform: [f64; 12],
    pub transform: [f64; 12],
}

/// Decoded non-graphical symbol tables and dictionaries indexed by handle.
#[derive(Debug, Default)]
pub struct DwgObjectStore {
    pub layers: Vec<DecodedLayer>,
    pub layer_by_handle: HashMap<u64, usize>,
    pub layer_control_entries: Vec<u64>,

    pub ltypes: Vec<DecodedLtype>,
    pub ltype_by_handle: HashMap<u64, usize>,
    pub ltype_control_entries: Vec<u64>,

    pub styles: Vec<DecodedStyle>,
    pub style_by_handle: HashMap<u64, usize>,
    pub appids: HashMap<u64, String>,

    pub blocks: Vec<DecodedBlockHeader>,
    pub block_by_handle: HashMap<u64, usize>,

    pub layouts: HashMap<u64, DecodedLayout>,
    pub imagedefs: HashMap<u64, String>,
    pub dictionaries: HashMap<u64, Vec<(String, u64)>>,
    pub spatial_filters: HashMap<u64, DecodedSpatialFilter>,
    pub xrecords: HashMap<u64, Vec<XrecordEntry>>,
    /// `*Active` `VPORT` `$UCSICON` bits (bit 0 = visibility, bit 1 = origin) when decoded.
    pub active_vport_ucsicon: Option<u8>,
    /// Total handle entries whose object frame opened cleanly with a matching handle.
    pub recognized_object_count: usize,
}

impl DwgObjectStore {
    /// Estimates heap bytes retained by decoded non-graphical tables, dictionaries, and xrecords.
    #[must_use]
    pub fn estimated_heap_bytes(&self) -> usize {
        let mut total = 0usize;
        total = total.saturating_add(
            self.layers
                .capacity()
                .saturating_mul(std::mem::size_of::<DecodedLayer>()),
        );
        for l in &self.layers {
            total = total.saturating_add(l.name.capacity());
        }
        total = total.saturating_add(
            self.ltypes
                .capacity()
                .saturating_mul(std::mem::size_of::<DecodedLtype>()),
        );
        for lt in &self.ltypes {
            total = total.saturating_add(lt.name.capacity()).saturating_add(
                lt.dashes
                    .capacity()
                    .saturating_mul(std::mem::size_of::<DecodedLtypeDash>()),
            );
            for d in &lt.dashes {
                total = total.saturating_add(d.text.capacity());
            }
        }
        total = total.saturating_add(
            self.styles
                .capacity()
                .saturating_mul(std::mem::size_of::<DecodedStyle>()),
        );
        for st in &self.styles {
            total = total
                .saturating_add(st.name.capacity())
                .saturating_add(st.font_file.capacity())
                .saturating_add(st.bigfont_file.capacity());
            for e in &st.eed {
                total = total.saturating_add(e.raw.capacity());
            }
        }
        total = total.saturating_add(
            self.blocks
                .capacity()
                .saturating_mul(std::mem::size_of::<DecodedBlockHeader>()),
        );
        for bh in &self.blocks {
            total = total.saturating_add(bh.name.capacity()).saturating_add(
                bh.owned_entity_handles
                    .capacity()
                    .saturating_mul(std::mem::size_of::<u64>()),
            );
        }
        for (k, entries) in &self.dictionaries {
            let _ = k;
            total = total.saturating_add(
                entries
                    .capacity()
                    .saturating_mul(std::mem::size_of::<(String, u64)>()),
            );
            for (name, _) in entries {
                total = total.saturating_add(name.capacity());
            }
        }
        for sf in self.spatial_filters.values() {
            total = total.saturating_add(
                sf.clip_verts
                    .capacity()
                    .saturating_mul(std::mem::size_of::<[f64; 2]>()),
            );
        }
        for entries in self.xrecords.values() {
            total = total.saturating_add(
                entries
                    .capacity()
                    .saturating_mul(std::mem::size_of::<XrecordEntry>()),
            );
            for e in entries {
                if let XrecordValue::String(s) = &e.value {
                    total = total.saturating_add(s.capacity());
                }
            }
        }
        total
    }

    #[must_use]
    pub fn resolve_layer_name(&self, handle: u64) -> String {
        self.layer_by_handle
            .get(&handle)
            .and_then(|&idx| self.layers.get(idx))
            .map(|l| l.name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "0".to_string())
    }

    #[must_use]
    pub fn resolve_ltype_name(&self, handle: u64, ltype_flags: u8) -> String {
        match ltype_flags {
            0 => "BYLAYER".to_string(),
            1 => "BYBLOCK".to_string(),
            2 => "CONTINUOUS".to_string(),
            _ => self
                .ltype_by_handle
                .get(&handle)
                .and_then(|&idx| self.ltypes.get(idx))
                .map(|lt| lt.name.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "BYLAYER".to_string()),
        }
    }

    #[must_use]
    pub fn resolve_style_name(&self, handle: u64) -> String {
        self.style_by_handle
            .get(&handle)
            .and_then(|&idx| self.styles.get(idx))
            .map(|st| st.name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Standard".to_string())
    }

    #[must_use]
    pub fn resolve_style_name_or_empty(&self, handle: u64) -> String {
        self.style_by_handle
            .get(&handle)
            .and_then(|&idx| self.styles.get(idx))
            .map(|st| st.name.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn resolve_style_fixed_height(&self, handle: u64) -> Option<f64> {
        self.style_by_handle
            .get(&handle)
            .and_then(|&idx| self.styles.get(idx))
            .map(|st| st.fixed_height)
            .filter(|&fh| fh.is_finite() && fh > 0.0)
    }

    /// Computes canonical block key, qualifying non-layout anonymous blocks with `#<hex_handle>`.
    #[must_use]
    pub fn canonical_block_key(&self, handle: u64) -> Option<String> {
        let idx = *self.block_by_handle.get(&handle)?;
        let bh = self.blocks.get(idx)?;
        Some(format_block_key(&bh.name, bh.anonymous, bh.handle))
    }

    #[must_use]
    pub fn dict_find(&self, dict_handle: u64, key: &str) -> Option<u64> {
        let entries = self.dictionaries.get(&dict_handle)?;
        entries
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, h)| *h)
    }

    /// Resolves `ACAD` EED TrueType family name from a `STYLE` record by walking all sequential
    /// typed EED items inside each `ACAD` EED block.
    #[must_use]
    pub fn extract_style_ttf_family(
        &self,
        style: &DecodedStyle,
        release: DwgRelease,
        legacy_enc: &'static Encoding,
    ) -> String {
        self.extract_style_ttf_info(style, release, legacy_enc).0
    }

    /// Resolves `ACAD` EED TrueType family name (`1000`) and `LOGFONT` bold/italic flags (`1071`)
    /// strictly from `"ACAD"` application EED blocks, isolating non-font apps (e.g. `AcadAnnotative`).
    #[must_use]
    pub fn extract_style_ttf_info(
        &self,
        style: &DecodedStyle,
        release: DwgRelease,
        legacy_enc: &'static Encoding,
    ) -> (String, crate::ir::CadTextStyleFontFlags) {
        let mut family = String::new();
        let mut flags = crate::ir::CadTextStyleFontFlags::default();
        for block in &style.eed {
            let Some(app_name) = self.appids.get(&block.app_handle) else {
                continue;
            };
            if !app_name.eq_ignore_ascii_case("ACAD") || block.raw.is_empty() {
                continue;
            }
            let raw = block.raw.as_slice();
            let mut pos = 0usize;
            while pos < raw.len() {
                let code = raw[pos];
                pos += 1;
                match code {
                    0 => {
                        if release.is_r2007_plus() {
                            if pos + 2 > raw.len() {
                                break;
                            }
                            let units = u16::from_le_bytes([raw[pos], raw[pos + 1]]) as usize;
                            pos += 2;
                            let byte_len = units.saturating_mul(2);
                            if units > 1024 || pos + byte_len > raw.len() {
                                break;
                            }
                            let slice = &raw[pos..pos + byte_len];
                            pos += byte_len;
                            if units > 0 && family.is_empty() {
                                let mut u16s = Vec::with_capacity(units);
                                for ch in slice.as_chunks::<2>().0 {
                                    let u = u16::from_le_bytes(*ch);
                                    if u == 0 {
                                        break;
                                    }
                                    u16s.push(u);
                                }
                                let fam = String::from_utf16_lossy(&u16s).trim().to_string();
                                if !fam.is_empty() {
                                    family = fam;
                                }
                            }
                        } else {
                            if pos + 3 > raw.len() {
                                break;
                            }
                            let len = usize::from(raw[pos]);
                            // raw[pos+1..pos+3] = RS_BE codepage
                            pos += 3;
                            if pos + len > raw.len() {
                                break;
                            }
                            let slice = &raw[pos..pos + len];
                            pos += len;
                            if len > 0 && family.is_empty() {
                                let trimmed = match slice.iter().position(|&b| b == 0) {
                                    Some(p) => &slice[..p],
                                    None => slice,
                                };
                                let (decoded, _, _) = legacy_enc.decode(trimmed);
                                let fam = decoded.trim().to_string();
                                if !fam.is_empty() {
                                    family = fam;
                                }
                            }
                        }
                    }
                    2 => {
                        // Control brace '{' / '}' (1 byte)
                        if pos + 1 > raw.len() {
                            break;
                        }
                        pos += 1;
                    }
                    3 | 5 | 40..=42 => {
                        // 8-byte layer/handle or f64 real/distance/scale
                        if pos + 8 > raw.len() {
                            break;
                        }
                        pos += 8;
                    }
                    4 => {
                        // Binary chunk: 1-byte length + payload
                        if pos >= raw.len() {
                            break;
                        }
                        let len = usize::from(raw[pos]);
                        pos += 1;
                        if pos + len > raw.len() {
                            break;
                        }
                        pos += len;
                    }
                    10..=13 => {
                        // 3D point / world / disp / dir (3 x f64 = 24 bytes)
                        if pos + 24 > raw.len() {
                            break;
                        }
                        pos += 24;
                    }
                    70 => {
                        // 16-bit integer
                        if pos + 2 > raw.len() {
                            break;
                        }
                        pos += 2;
                    }
                    71 => {
                        // 32-bit integer (group 1071: LOGFONT bold=0x02000000, italic=0x01000000)
                        if pos + 4 > raw.len() {
                            break;
                        }
                        let raw_flags = u32::from_le_bytes([
                            raw[pos],
                            raw[pos + 1],
                            raw[pos + 2],
                            raw[pos + 3],
                        ]);
                        pos += 4;
                        if (raw_flags & 0x0200_0000) != 0 {
                            flags.bold = true;
                        }
                        if (raw_flags & 0x0100_0000) != 0 {
                            flags.italic = true;
                        }
                    }
                    _ => break,
                }
            }
            if !family.is_empty() {
                break;
            }
        }
        (family, flags)
    }

    /// Resolves an `INSERT`'s `xdic_handle -> ACAD_FILTER -> SPATIAL -> SPATIAL_FILTER`
    /// plus optional `ACAD_XREC_ROUNDTRIP` / `ACAD_INVERTEDCLIP_ROUNDTRIP` override.
    #[must_use]
    pub fn resolve_insert_spatial_filter(&self, xdic_handle: u64) -> Option<CadSpatialFilter> {
        if xdic_handle == 0 {
            return None;
        }
        let filter_dict = self.dict_find(xdic_handle, "ACAD_FILTER")?;
        let sf_handle = self.dict_find(filter_dict, "SPATIAL")?;
        let sf = self.spatial_filters.get(&sf_handle)?;

        let mut inverted = false;
        let mut sec_pts: Vec<[f64; 2]> = Vec::new();
        let mut fb_pts: Vec<[f64; 2]> = Vec::new();
        let mut saw_102_section = false;
        let mut has_inv_section = false;
        let mut in_inv_section = false;

        if sf.xdic_handle != 0 {
            if let Some(xrec_handle) = self.dict_find(sf.xdic_handle, "ACAD_XREC_ROUNDTRIP") {
                if let Some(entries) = self.xrecords.get(&xrec_handle) {
                    let mut have_flag = false;
                    let mut first_flag = 0i16;
                    let mut expected_pts: i32 = -1;

                    for entry in entries {
                        match (entry.group_code, &entry.value) {
                            (102, XrecordValue::String(s)) => {
                                saw_102_section = true;
                                if s.trim().eq_ignore_ascii_case("ACAD_INVERTEDCLIP_ROUNDTRIP") {
                                    has_inv_section = true;
                                    in_inv_section = true;
                                } else {
                                    in_inv_section = false;
                                }
                            }
                            (70 | 1070, XrecordValue::Int16(v))
                                if !saw_102_section && !have_flag =>
                            {
                                have_flag = true;
                                first_flag = *v;
                            }
                            (90 | 1071, XrecordValue::Int32(v))
                                if !saw_102_section && expected_pts < 0 =>
                            {
                                expected_pts = (*v).min(65_536);
                            }
                            (10 | 1010, XrecordValue::Point3d(pt)) => {
                                if in_inv_section {
                                    if sec_pts.len() < 65_536 {
                                        sec_pts.push([pt[0], pt[1]]);
                                    }
                                } else if !saw_102_section
                                    && (expected_pts < 0 || (fb_pts.len() as i32) < expected_pts)
                                    && fb_pts.len() < 65_536
                                {
                                    fb_pts.push([pt[0], pt[1]]);
                                }
                            }
                            _ => {}
                        }
                    }
                    if has_inv_section || (!saw_102_section && have_flag && first_flag == 1) {
                        inverted = true;
                    }
                }
            }
        }

        let override_pts = if has_inv_section { sec_pts } else { fb_pts };
        let raw_boundary = if inverted && override_pts.len() >= 2 {
            override_pts
        } else {
            sf.clip_verts.clone()
        };
        let (boundary, inverted) =
            crate::ir::unwrap_keyhole_spatial_filter(&raw_boundary, inverted);

        Some(CadSpatialFilter {
            boundary,
            clip_enabled: sf.clip_enabled,
            inverted,
            inv_orig_blk_row12: sf.inverse_transform,
            to_clip_row12: sf.transform,
        })
    }
}

#[must_use]
pub fn format_block_key(name: &str, anonymous: bool, handle: u64) -> String {
    let is_layout = name.eq_ignore_ascii_case("*Model_Space")
        || name.to_ascii_uppercase().starts_with("*PAPER_SPACE");
    if !is_layout && (anonymous || name.starts_with('*')) && handle != 0 {
        format!("{name}#{handle:x}")
    } else {
        name.to_string()
    }
}

/// Resolves a numeric DWG object type code (fixed `< 500` or dynamic `>= 500`) to `DwgObjectKind`.
#[must_use]
pub fn resolve_object_kind(raw_type: u16, classes: &[DwgClassDef]) -> DwgObjectKind {
    match raw_type {
        1 => DwgObjectKind::Text,
        2 => DwgObjectKind::Attrib,
        6 => DwgObjectKind::SeqEnd,
        7 => DwgObjectKind::Insert,
        8 => DwgObjectKind::MInsert,
        10 => DwgObjectKind::Vertex2d,
        15 => DwgObjectKind::Polyline2d,
        17 => DwgObjectKind::Arc,
        18 => DwgObjectKind::Circle,
        19 => DwgObjectKind::Line,
        20..=26 => DwgObjectKind::Dimension(raw_type),
        27 => DwgObjectKind::Point,
        28 => DwgObjectKind::Face3d,
        31 => DwgObjectKind::Solid,
        34 => DwgObjectKind::Viewport,
        35 => DwgObjectKind::Ellipse,
        36 => DwgObjectKind::Spline,
        42 => DwgObjectKind::Dictionary,
        44 => DwgObjectKind::MText,
        45 => DwgObjectKind::Leader,
        48 => DwgObjectKind::BlockControl,
        49 => DwgObjectKind::BlockHeader,
        50 => DwgObjectKind::LayerControl,
        51 => DwgObjectKind::Layer,
        52 => DwgObjectKind::StyleControl,
        53 => DwgObjectKind::Style,
        56 => DwgObjectKind::LtypeControl,
        57 => DwgObjectKind::Ltype,
        64 => DwgObjectKind::VportControl,
        65 => DwgObjectKind::Vport,
        66 => DwgObjectKind::AppIdControl,
        67 => DwgObjectKind::AppId,
        74 => DwgObjectKind::Ole2Frame,
        77 => DwgObjectKind::LwPolyline,
        78 => DwgObjectKind::Hatch,
        79 => DwgObjectKind::Xrecord,
        82 => DwgObjectKind::Layout,
        498 => DwgObjectKind::ProxyEntity,
        t if t >= 500 => {
            let cls = classes
                .get(usize::from(t - 500))
                .filter(|c| c.class_num == t)
                .or_else(|| classes.iter().find(|c| c.class_num == t))
                .or_else(|| classes.get(usize::from(t - 500)));
            let Some(c) = cls else {
                return DwgObjectKind::Other;
            };
            match c.dxf_name.to_ascii_uppercase().as_str() {
                "LWPOLYLINE" => DwgObjectKind::LwPolyline,
                "HATCH" => DwgObjectKind::Hatch,
                "LAYOUT" => DwgObjectKind::Layout,
                "XRECORD" => DwgObjectKind::Xrecord,
                "WIPEOUT" => DwgObjectKind::Wipeout,
                "IMAGE" => DwgObjectKind::Image,
                "IMAGEDEF" => DwgObjectKind::ImageDef,
                "OLE2FRAME" => DwgObjectKind::Ole2Frame,
                "SPATIAL_FILTER" => DwgObjectKind::SpatialFilter,
                "ACAD_TABLE" => DwgObjectKind::AcadTable,
                "ACAD_PROXY_ENTITY" => DwgObjectKind::ProxyEntity,
                "ARC_DIMENSION" | "LARGE_RADIAL_DIMENSION" => DwgObjectKind::Dimension(t),
                _ => {
                    if c.item_class_id == 0x01F2 {
                        DwgObjectKind::CustomEntity(c.dxf_name.clone())
                    } else {
                        DwgObjectKind::Other
                    }
                }
            }
        }
        _ => DwgObjectKind::Other,
    }
}

/// Returns whether a fixed or dynamic DWG type carries an R2007+ string sub-stream.
fn raw_type_has_r2007_strings(raw_type: u16) -> bool {
    if raw_type >= 500 {
        return true;
    }
    matches!(
        raw_type,
        1 | 2 | 3 | 4 | 7 | 8 | 20
            ..=26
                | 33
                | 34
                | 42
                | 44
                | 46
                | 49
                | 51
                | 53
                | 57
                | 61
                | 63
                | 65
                | 67
                | 69
                | 71
                | 72
                | 73
                // Note: type 74 (`OLE2FRAME`) carries no `TU` string fields in its entity body and
                // terminates with `unknown: RC = 0x03` (LSB 1), so probing a string stream at
                // `bitsize - 1` would falsely truncate the binary OLE payload.
                | 78
                | 79
                | 81
                | 82
                | 498
                | 499
    )
}

enum FrameOpenError {
    CrcMismatch(SandboxError),
    Other(SandboxError),
}

impl FrameOpenError {
    fn into_sandbox(self) -> SandboxError {
        match self {
            Self::CrcMismatch(e) | Self::Other(e) => e,
        }
    }
}

impl From<SandboxError> for FrameOpenError {
    fn from(err: SandboxError) -> Self {
        Self::Other(err)
    }
}

/// Opens a single object record at `offset` inside `objects_section` and parses its framing,
/// object handle, and EED chain.
pub fn open_object_frame<'a>(
    objects_section: &'a [u8],
    offset: usize,
    release: DwgRelease,
    classes: &[DwgClassDef],
) -> Result<RawObjectFrame<'a>, SandboxError> {
    open_object_frame_with_crc(objects_section, offset, release, classes, false)
}

/// Opens a single object record at `offset` inside `objects_section`, optionally verifying the
/// trailing 2-byte little-endian DWG CRC-16 (`seed = 0xC0C1`) over `offset..body_end`.
pub fn open_object_frame_with_crc<'a>(
    objects_section: &'a [u8],
    offset: usize,
    release: DwgRelease,
    classes: &[DwgClassDef],
    verify_crc: bool,
) -> Result<RawObjectFrame<'a>, SandboxError> {
    open_object_frame_inner(objects_section, offset, release, classes, verify_crc)
        .map_err(FrameOpenError::into_sandbox)
}

fn open_object_frame_inner<'a>(
    objects_section: &'a [u8],
    offset: usize,
    release: DwgRelease,
    classes: &[DwgClassDef],
    verify_crc: bool,
) -> Result<RawObjectFrame<'a>, FrameOpenError> {
    if offset >= objects_section.len() {
        return Err(FrameOpenError::Other(SandboxError::MalformedInput(
            "DWG object offset out of bounds".into(),
        )));
    }
    // Slice frame header locally (`MS <= 4 B` + `UMC <= 10 B` <= 16 B) so cursor math stays
    // decoupled from multi-hundred-MiB `objects_section` length.
    let hdr_end = objects_section.len().min(offset.saturating_add(16));
    let mut hdr_reader = DwgBitReader::new(&objects_section[offset..hdr_end]);
    let obj_size = hdr_reader.read_ms().map_err(FrameOpenError::Other)? as usize;
    if obj_size == 0 || obj_size > MAX_OBJECT_SIZE_BYTES {
        return Err(FrameOpenError::Other(SandboxError::MalformedInput(
            format!("invalid DWG object byte size {obj_size}"),
        )));
    }
    let hdlstream_size_r2010 = if release.is_r2010_plus() {
        hdr_reader.read_umc().map_err(FrameOpenError::Other)? as usize
    } else {
        0
    };
    let body_start = offset + (hdr_reader.bit_pos() >> 3);
    let body_end = body_start.checked_add(obj_size).ok_or_else(|| {
        FrameOpenError::Other(SandboxError::MalformedInput(
            "DWG object range overflow".into(),
        ))
    })?;
    let body = objects_section.get(body_start..body_end).ok_or_else(|| {
        FrameOpenError::Other(SandboxError::MalformedInput(
            "DWG object record extends past EOF".into(),
        ))
    })?;

    if verify_crc {
        let crc_end = body_end.checked_add(2).ok_or_else(|| {
            FrameOpenError::CrcMismatch(SandboxError::MalformedInput(
                "DWG object CRC-16 offset overflow".into(),
            ))
        })?;
        if crc_end > objects_section.len() {
            return Err(FrameOpenError::CrcMismatch(SandboxError::MalformedInput(
                format!("DWG object at 0x{offset:x} missing trailing 2-byte DWG CRC-16 trailer"),
            )));
        }
        let stored_crc =
            u16::from_le_bytes([objects_section[body_end], objects_section[body_end + 1]]);
        let calc_crc = dwg_crc16(&objects_section[offset..body_end], DWG_OBJECT_CRC16_SEED);
        if stored_crc != calc_crc {
            return Err(FrameOpenError::CrcMismatch(SandboxError::MalformedInput(
                format!(
                    "DWG object at 0x{offset:x} DWG CRC-16 mismatch (stored=0x{stored_crc:04x}, computed=0x{calc_crc:04x})"
                ),
            )));
        }
    }

    let mut dat = DwgBitReader::new(body);
    let raw_type = if release.is_r2010_plus() {
        dat.read_bot().map_err(FrameOpenError::Other)?
    } else {
        dat.read_bs().map_err(FrameOpenError::Other)?
    };
    let kind = resolve_object_kind(raw_type, classes);

    let total_bits_u64 = (obj_size as u64).saturating_mul(8);
    let bitsize_u64 = if release.is_r2010_plus() {
        let hdl_bits = hdlstream_size_r2010 as u64;
        if hdl_bits > total_bits_u64 {
            return Err(FrameOpenError::Other(SandboxError::MalformedInput(
                format!(
                    "DWG R2010+ handle stream size {hdl_bits} exceeds object bits {total_bits_u64}"
                ),
            )));
        }
        total_bits_u64 - hdl_bits
    } else {
        let bs = u64::from(dat.read_rl().map_err(FrameOpenError::Other)?);
        if bs > total_bits_u64 {
            return Err(FrameOpenError::Other(SandboxError::MalformedInput(
                format!("DWG object bitsize {bs} exceeds object bits {total_bits_u64}"),
            )));
        }
        bs
    };

    let hdl_dat = DwgBitReader::with_bit_range_u64(body, bitsize_u64, total_bits_u64);

    let (str_dat, data_end_bit_u64) = if release.is_r2007_plus()
        && kind != DwgObjectKind::Ole2Frame
        && raw_type_has_r2007_strings(raw_type)
        && bitsize_u64 > 0
    {
        let (has_str, s_start, s_end) = locate_r2007_string_stream_u64(body, bitsize_u64, false);
        if has_str {
            let s_start_clamped = s_start.min(bitsize_u64);
            (
                Some(DwgBitReader::with_bit_range_u64(
                    body,
                    s_start_clamped,
                    s_end.min(bitsize_u64),
                )),
                s_start_clamped,
            )
        } else {
            (None, bitsize_u64)
        }
    } else {
        (None, bitsize_u64)
    };

    // Bound `dat` to the numeric data end so truncated payloads cannot read into
    // trailing string-stream or handle-stream bits.
    let dat_start_u64 = dat.bit_pos_u64();
    if dat_start_u64 > data_end_bit_u64 {
        return Err(FrameOpenError::Other(SandboxError::MalformedInput(format!(
            "DWG object header bit position {dat_start_u64} exceeds numeric data end {data_end_bit_u64}"
        ))));
    }
    dat = DwgBitReader::with_bit_range_u64(body, dat_start_u64, data_end_bit_u64);
    let bitsize = bitsize_u64 as usize;

    let obj_handle = dat.read_h()?.resolve(0);

    // Decode Extended Entity Data (EED) chain.
    let mut eed = Vec::new();
    for _ in 0..4096 {
        if dat.remaining_bits() < 2 {
            break;
        }
        let eed_size = usize::from(dat.read_bs()?);
        if eed_size == 0 {
            break;
        }
        if eed_size > obj_size {
            break;
        }
        let app_handle = dat.read_h()?.resolve(obj_handle);
        let raw = dat.read_bytes(eed_size)?;
        eed.push(EedBlock { app_handle, raw });
    }

    Ok(RawObjectFrame {
        raw_type,
        kind,
        handle: obj_handle,
        body,
        bitsize,
        dat,
        str_dat,
        hdl_dat,
        eed,
    })
}

struct CommonObjHeader {
    num_reactors: usize,
    is_xdic_missing: bool,
    _owner_handle: u64,
    xdic_handle: u64,
}

fn read_common_object_header(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    is_control: bool,
) -> Result<CommonObjHeader, SandboxError> {
    let num_reactors = (frame.dat.read_bl()? as usize).min(MAX_REACTORS);
    let is_xdic_missing = if release.is_r2004_plus() {
        frame.dat.read_b()?
    } else {
        false
    };
    if release.is_r2013_plus() {
        let _has_ds_data = frame.dat.read_b()?;
    }

    let mut owner_handle = 0u64;
    let mut xdic_handle = 0u64;
    if !is_control {
        owner_handle = frame.hdl_dat.read_h()?.resolve(frame.handle);
        for _ in 0..num_reactors {
            let _ = frame.hdl_dat.read_h()?;
        }
        if !is_xdic_missing {
            xdic_handle = frame.hdl_dat.read_h()?.resolve(frame.handle);
        }
    }

    Ok(CommonObjHeader {
        num_reactors,
        is_xdic_missing,
        _owner_handle: owner_handle,
        xdic_handle,
    })
}

fn read_control_common_handles(
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonObjHeader,
) -> Result<(), SandboxError> {
    let _owner = frame.hdl_dat.read_h()?;
    for _ in 0..hdr.num_reactors {
        let _ = frame.hdl_dat.read_h()?;
    }
    if !hdr.is_xdic_missing {
        let _xdic = frame.hdl_dat.read_h()?;
    }
    Ok(())
}

fn read_common_table_flags(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<String, SandboxError> {
    let name = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    if !release.is_r2007_plus() {
        let _is_xref_ref = frame.dat.read_b()?;
        let _is_xref_resolved = frame.dat.read_bs()?;
        let _is_xref_dep = frame.dat.read_b()?;
    } else {
        let _is_xref_resolved = frame.dat.read_bs()?;
    }
    // `xref` handle resides in the handle stream right after common object handles.
    let _xref = frame.hdl_dat.read_h()?;
    Ok(name)
}

fn decode_layer_control(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
) -> Result<Vec<u64>, SandboxError> {
    let hdr = read_common_object_header(frame, release, true)?;
    let num_entries = (frame.dat.read_bl()? as usize).min(MAX_TABLE_ENTRIES);
    read_control_common_handles(frame, &hdr)?;
    let mut entries = Vec::with_capacity(num_entries.min(4096));
    for _ in 0..num_entries {
        if frame.hdl_dat.remaining_bits() < 8 {
            break;
        }
        entries.push(frame.hdl_dat.read_h()?.resolve(frame.handle));
    }
    Ok(entries)
}

fn decode_ltype_control(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
) -> Result<Vec<u64>, SandboxError> {
    let hdr = read_common_object_header(frame, release, true)?;
    let num_entries = usize::from(frame.dat.read_bs()?).min(MAX_TABLE_ENTRIES);
    read_control_common_handles(frame, &hdr)?;
    let mut entries = Vec::with_capacity(num_entries.min(4096));
    for _ in 0..num_entries {
        if frame.hdl_dat.remaining_bits() < 8 {
            break;
        }
        entries.push(frame.hdl_dat.read_h()?.resolve(frame.handle));
    }
    Ok(entries)
}

fn decode_layer(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<DecodedLayer, SandboxError> {
    let _hdr = read_common_object_header(frame, release, false)?;
    let name = read_common_table_flags(frame, release, legacy_enc)?;
    let flag0 = frame.dat.read_bs()?;
    let frozen = (flag0 & 1) != 0;
    let off = (flag0 & 2) != 0;
    let locked = (flag0 & 8) != 0;
    let plottable = (flag0 & 16) != 0;
    let raw_lw = ((flag0 & 0x03E0) >> 5) as u8;
    let color = frame
        .dat
        .read_cmc(release, frame.str_dat.as_mut(), legacy_enc)?;

    // Handles: plotstyle (R2000+), material (R2007+), ltype (always)
    let _plotstyle = frame.hdl_dat.read_h()?;
    if release.is_r2007_plus() {
        let _material = frame.hdl_dat.read_h()?;
    }
    let ltype_handle = frame.hdl_dat.read_h()?.resolve(frame.handle);

    Ok(DecodedLayer {
        handle: frame.handle,
        name,
        off: off || color.index < 0,
        frozen,
        locked,
        plottable,
        color,
        lineweight: decode_dwg_lineweight(raw_lw),
        ltype_handle,
    })
}

fn decode_ltype(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<DecodedLtype, SandboxError> {
    let _hdr = read_common_object_header(frame, release, false)?;
    let name = read_common_table_flags(frame, release, legacy_enc)?;
    let _description = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let pattern_length = frame.dat.read_bd()?.abs();
    let _alignment = frame.dat.read_rc()?;
    let num_dashes = usize::from(frame.dat.read_rc()?);

    let mut dashes = Vec::with_capacity(num_dashes);
    let mut has_strings_area = false;
    for _ in 0..num_dashes {
        let length = frame.dat.read_bd()?;
        let complex_shapecode = frame.dat.read_bs()?;
        let style_handle = if frame.hdl_dat.remaining_bits() >= 8 {
            frame.hdl_dat.read_h()?.resolve(frame.handle)
        } else {
            0
        };
        let offset_x = frame.dat.read_rd()?;
        let offset_y = frame.dat.read_rd()?;
        let scale = frame.dat.read_bd()?;
        let rotation_rad = frame.dat.read_bd()?;
        let shape_flag = frame.dat.read_bs()?;
        if (shape_flag & 2) != 0 {
            has_strings_area = true;
        }
        dashes.push(DecodedLtypeDash {
            length,
            shape_flag,
            complex_shapecode,
            style_handle,
            scale: if scale > 0.0 { scale } else { 1.0 },
            rotation_rad,
            offset_x,
            offset_y,
            text: String::new(),
        });
    }

    if !release.is_r2007_plus() {
        if let Ok(area) = frame.dat.read_bytes(256) {
            let mut cursor = 0usize;
            for dash in &mut dashes {
                if (dash.shape_flag & 2) != 0 && cursor < area.len() {
                    let rem = &area[cursor..];
                    let end = rem.iter().position(|&b| b == 0).unwrap_or(rem.len());
                    let (decoded, _, _) = legacy_enc.decode(&rem[..end]);
                    dash.text = decoded.into_owned();
                    cursor = cursor.saturating_add(end + 1);
                }
            }
        }
    } else if has_strings_area {
        if let Ok(mut area) = frame.dat.read_bytes(512) {
            area[510] = 0;
            area[511] = 0;
            let mut cursor = 0usize;
            for dash in &mut dashes {
                if (dash.shape_flag & 2) != 0 && cursor + 2 <= area.len() {
                    let mut u16s = Vec::new();
                    while cursor + 2 <= area.len() {
                        let u = u16::from_le_bytes([area[cursor], area[cursor + 1]]);
                        cursor += 2;
                        if u == 0 {
                            break;
                        }
                        u16s.push(u);
                    }
                    dash.text = String::from_utf16_lossy(&u16s);
                }
            }
        }
    }

    Ok(DecodedLtype {
        handle: frame.handle,
        name,
        pattern_length,
        dashes,
    })
}

fn decode_style(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<DecodedStyle, SandboxError> {
    let _hdr = read_common_object_header(frame, release, false)?;
    let name = read_common_table_flags(frame, release, legacy_enc)?;
    let _is_shape = frame.dat.read_b()?;
    let _is_vertical = frame.dat.read_b()?;
    let text_size = frame.dat.read_bd()?.max(0.0);
    let width_factor = frame.dat.read_bd()?;
    let oblique_rad = frame.dat.read_bd()?;
    let _generation = frame.dat.read_rc()?;
    let _last_height = frame.dat.read_bd()?;
    let font_file = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let bigfont_file = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;

    Ok(DecodedStyle {
        handle: frame.handle,
        name,
        font_file,
        bigfont_file,
        width_factor: if width_factor > 0.0 {
            width_factor
        } else {
            1.0
        },
        oblique_rad,
        fixed_height: text_size,
        eed: std::mem::take(&mut frame.eed),
    })
}

fn decode_appid(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<String, SandboxError> {
    let _hdr = read_common_object_header(frame, release, false)?;
    read_common_table_flags(frame, release, legacy_enc)
}

/// Decodes a DWG `VPORT` table entry (type `65`) and returns `(name, ucsicon_bits)` where bit 0 is
/// UCSICON visibility (`1` = ON, `0` = OFF) and bit 1 is UCSICON-at-origin.
fn decode_vport_ucsicon(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<(String, u8), SandboxError> {
    let _hdr = read_common_object_header(frame, release, false)?;
    let name = read_common_table_flags(frame, release, legacy_enc)?;
    let _view_height = frame.dat.read_bd()?;
    let _aspect_ratio = frame.dat.read_bd()?;
    let _view_center = frame.dat.read_2rd()?;
    let _view_target = frame.dat.read_3bd()?;
    let _view_dir = frame.dat.read_3bd()?;
    let _view_twist = frame.dat.read_bd()?;
    let _lens_len = frame.dat.read_bd()?;
    let _front_clip = frame.dat.read_bd()?;
    let _back_clip = frame.dat.read_bd()?;
    for _ in 0..4 {
        let _view_mode_bit = frame.dat.read_b()?;
    }
    let _render_mode = frame.dat.read_rc()?;
    if release.is_r2007_plus() {
        let _use_default_lights = frame.dat.read_b()?;
        let _default_lighting_type = frame.dat.read_rc()?;
        let _brightness = frame.dat.read_bd()?;
        let _contrast = frame.dat.read_bd()?;
        let _ambient_color = frame
            .dat
            .read_cmc(release, frame.str_dat.as_mut(), legacy_enc)?;
    }
    let _lower_left = frame.dat.read_2rd()?;
    let _upper_right = frame.dat.read_2rd()?;
    let _ucsfollow = frame.dat.read_b()?;
    let _circle_zoom = frame.dat.read_bs()?;
    let _fast_zoom = frame.dat.read_b()?;
    let ucsicon_vis = u8::from(frame.dat.read_b()?);
    let ucsicon_origin = u8::from(frame.dat.read_b()?);
    Ok((name, ucsicon_vis | (ucsicon_origin << 1)))
}

fn decode_block_header(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<DecodedBlockHeader, SandboxError> {
    let _hdr = read_common_object_header(frame, release, false)?;
    let name = read_common_table_flags(frame, release, legacy_enc)?;
    let anonymous = frame.dat.read_b()?;
    let _hasattrs = frame.dat.read_b()?;
    let blkisxref = frame.dat.read_b()?;
    let xrefoverlaid = frame.dat.read_b()?;
    let _xref_loaded = frame.dat.read_b()?;

    let num_owned = if release.is_r2004_plus() && !blkisxref && !xrefoverlaid {
        (frame.dat.read_bl()? as usize).min(MAX_BLOCK_OWNED_ENTITIES)
    } else {
        0
    };

    let base_pt = frame.dat.read_3bd()?;
    let _xref_pname = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;

    // `num_inserts`: sequence of non-zero RC bytes terminated by 0x00.
    let mut num_inserts = 0usize;
    while frame.dat.remaining_bits() >= 8 && num_inserts < MAX_BLOCK_OWNED_ENTITIES {
        if frame.dat.read_rc()? == 0 {
            break;
        }
        num_inserts += 1;
    }

    let _description = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let preview_size = frame.dat.read_bl()? as usize;
    if preview_size > 0 && preview_size <= 10 * 1024 * 1024 {
        let _ = frame.dat.skip_bits(preview_size.saturating_mul(8));
    }

    if release.is_r2007_plus() {
        let _insert_units = frame.dat.read_bs()?;
        let _explodable = frame.dat.read_b()?;
        let _block_scaling = frame.dat.read_rc()?;
    }

    // Handle stream: block_entity, owned entities (or first/last), endblk_entity, inserts, layout.
    let _block_entity = frame.hdl_dat.read_h()?;
    let mut first_entity = 0u64;
    let mut last_entity = 0u64;
    let mut owned_entity_handles = Vec::new();

    if !release.is_r2004_plus() {
        if !blkisxref && !xrefoverlaid {
            first_entity = frame.hdl_dat.read_h()?.resolve(frame.handle);
            last_entity = frame.hdl_dat.read_h()?.resolve(frame.handle);
        }
    } else {
        owned_entity_handles.reserve(num_owned.min(4096));
        for _ in 0..num_owned {
            if frame.hdl_dat.remaining_bits() < 8 {
                break;
            }
            owned_entity_handles.push(frame.hdl_dat.read_h()?.resolve(frame.handle));
        }
    }

    let _endblk_entity = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    for _ in 0..num_inserts {
        if frame.hdl_dat.remaining_bits() < 8 {
            break;
        }
        let _ = frame.hdl_dat.read_h()?;
    }
    let layout_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };

    Ok(DecodedBlockHeader {
        handle: frame.handle,
        name,
        anonymous,
        base_pt,
        owned_entity_handles,
        first_entity,
        last_entity,
        layout_handle,
    })
}

fn decode_layout(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<DecodedLayout, SandboxError> {
    let _hdr = read_common_object_header(frame, release, false)?;

    // AcDbPlotSettings prefix
    let _printer = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let _paper_size = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let _plot_flags = frame.dat.read_bs()?;
    let _left_margin = frame.dat.read_bd()?;
    let _bottom_margin = frame.dat.read_bd()?;
    let _right_margin = frame.dat.read_bd()?;
    let _top_margin = frame.dat.read_bd()?;
    let paper_w = frame.dat.read_bd()?;
    let paper_h = frame.dat.read_bd()?;
    let paper_size =
        if paper_w.is_finite() && paper_h.is_finite() && paper_w > 1.0e-6 && paper_h > 1.0e-6 {
            Some([paper_w, paper_h])
        } else {
            None
        };
    let _canonical_media = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let _plot_origin = frame.dat.read_2bd()?;
    let plot_paper_unit_raw = frame.dat.read_bs()?;
    let plot_paper_units = if plot_paper_unit_raw <= 2 {
        Some(plot_paper_unit_raw as u8)
    } else {
        None
    };
    let _plot_rotation_mode = frame.dat.read_bs()?;
    let _plot_type = frame.dat.read_bs()?;
    let _plot_win_ll = frame.dat.read_2bd()?;
    let _plot_win_ur = frame.dat.read_2bd()?;
    if !release.is_r2004_plus() {
        let _plotview_name = frame
            .dat
            .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    } else {
        // R2004+ stores `plotsettings.plotview` in the handle stream!
        let _plotview_h = frame.hdl_dat.read_h()?;
    }
    let _paper_units = frame.dat.read_bd()?;
    let _drawing_units = frame.dat.read_bd()?;
    let _stylesheet = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let _std_scale_type = frame.dat.read_bs()?;
    let _std_scale_factor = frame.dat.read_bd()?;
    let _paper_image_origin = frame.dat.read_2bd()?;
    if release.is_r2004_plus() {
        let _shadeplot_type = frame.dat.read_bs()?;
        let _shadeplot_reslevel = frame.dat.read_bs()?;
        let _shadeplot_customdpi = frame.dat.read_bs()?;
    }
    if release.is_r2007_plus() {
        let _shadeplot_h = frame.hdl_dat.read_h()?;
    }

    // AcDbLayout fields
    let name = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let tab_order = frame.dat.read_bs()? as i16;
    let block_header_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };

    // Optional trailing AcDbLayout geometry fields (limits & extents).
    let mut lim_min = None;
    let mut lim_max = None;
    let mut ext_min = None;
    let mut ext_max = None;
    let parse_geom = (|| -> Result<(), SandboxError> {
        let _layout_flags = frame.dat.read_bs()?;
        let _ucs_origin = frame.dat.read_3bd()?;
        let lmin = frame.dat.read_2rd()?;
        let lmax = frame.dat.read_2rd()?;
        if lmin[0].is_finite()
            && lmin[1].is_finite()
            && lmax[0].is_finite()
            && lmax[1].is_finite()
            && lmax[0] > lmin[0] + 1.0e-6
            && lmax[1] > lmin[1] + 1.0e-6
            && lmin[0].abs() < 1.0e15
            && lmax[0].abs() < 1.0e15
            && lmin[1].abs() < 1.0e15
            && lmax[1].abs() < 1.0e15
        {
            lim_min = Some(lmin);
            lim_max = Some(lmax);
        }
        let _ins_pt = frame.dat.read_3bd()?;
        let _ucs_x = frame.dat.read_3bd()?;
        let _ucs_y = frame.dat.read_3bd()?;
        let _elevation = frame.dat.read_bd()?;
        let _ucs_ortho_type = frame.dat.read_bs()?;
        let emin = frame.dat.read_3bd()?;
        let emax = frame.dat.read_3bd()?;
        if emin[0].is_finite()
            && emin[1].is_finite()
            && emax[0].is_finite()
            && emax[1].is_finite()
            && emax[0] > emin[0] + 1.0e-6
            && emax[1] > emin[1] + 1.0e-6
            && emin[0].abs() < 1.0e15
            && emax[0].abs() < 1.0e15
            && emin[1].abs() < 1.0e15
            && emax[1].abs() < 1.0e15
        {
            ext_min = Some([emin[0], emin[1]]);
            ext_max = Some([emax[0], emax[1]]);
        }
        Ok(())
    })();
    let _ = parse_geom;

    Ok(DecodedLayout {
        handle: frame.handle,
        name,
        tab_order,
        block_header_handle,
        paper_size,
        plot_paper_units,
        lim_min,
        lim_max,
        ext_min,
        ext_max,
    })
}

fn decode_imagedef(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<String, SandboxError> {
    let _hdr = read_common_object_header(frame, release, false)?;
    let class_version = frame.dat.read_bl()?;
    if class_version > 10 {
        return Err(SandboxError::MalformedInput(format!(
            "invalid IMAGEDEF class_version {class_version}"
        )));
    }
    let _image_size = frame.dat.read_2rd()?;
    frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)
}

fn is_retained_large_dict_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("ACAD_FILTER")
        || key.eq_ignore_ascii_case("SPATIAL")
        || key.eq_ignore_ascii_case("ACAD_XREC_ROUNDTRIP")
        || key.eq_ignore_ascii_case("ACAD_IMAGE_DICT")
        || key.eq_ignore_ascii_case("ACAD_LAYOUT")
}

fn decode_dictionary(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
    deadline: Option<Instant>,
) -> Result<Vec<(String, u64)>, SandboxError> {
    let _hdr = read_common_object_header(frame, release, false)?;
    let num_items = (frame.dat.read_bl()? as usize).min(MAX_DICT_ITEMS);
    let _cloning = frame.dat.read_bs()?;
    let _is_hardowner = frame.dat.read_rc()?;

    let stream_filter = num_items > STREAMING_DICT_THRESHOLD;
    let mut entries = Vec::with_capacity(if stream_filter {
        8
    } else {
        num_items.min(1024)
    });
    for idx in 0..num_items {
        if (idx & 0xFF) == 0 {
            check_deadline(deadline, "DWG dictionary decode")?;
        }
        if frame.hdl_dat.remaining_bits() < 8 {
            break;
        }
        let key = frame
            .dat
            .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
        let val_handle = frame.hdl_dat.read_h()?.resolve(frame.handle);
        if !stream_filter || is_retained_large_dict_key(&key) {
            entries.push((key, val_handle));
        }
    }
    Ok(entries)
}

fn decode_spatial_filter(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
) -> Result<DecodedSpatialFilter, SandboxError> {
    let hdr = read_common_object_header(frame, release, false)?;
    let num_pts = usize::from(frame.dat.read_bs()?).min(65_536);
    let mut clip_verts = Vec::with_capacity(num_pts.min(1024));
    for _ in 0..num_pts {
        clip_verts.push(frame.dat.read_2rd()?);
    }
    let _extrusion = frame.dat.read_3bd()?;
    let _origin = frame.dat.read_3bd()?;
    let clip_enabled = frame.dat.read_bs()? != 0;
    let front_clip_on = frame.dat.read_bs()? != 0;
    if front_clip_on {
        let _front_z = frame.dat.read_bd()?;
    }
    let back_clip_on = frame.dat.read_bs()? != 0;
    if back_clip_on {
        let _back_z = frame.dat.read_bd()?;
    }
    let mut inverse_transform = [0.0f64; 12];
    for slot in &mut inverse_transform {
        *slot = frame.dat.read_bd()?;
    }
    let mut transform = [0.0f64; 12];
    for slot in &mut transform {
        *slot = frame.dat.read_bd()?;
    }
    Ok(DecodedSpatialFilter {
        handle: frame.handle,
        xdic_handle: hdr.xdic_handle,
        clip_enabled,
        clip_verts,
        inverse_transform,
        transform,
    })
}

fn decode_xrecord(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
    deadline: Option<Instant>,
) -> Result<Vec<XrecordEntry>, SandboxError> {
    let _hdr = read_common_object_header(frame, release, false)?;
    let xdata_size = frame.dat.read_bl()? as usize;
    let max_bytes = frame.dat.remaining_bits() / 8;
    let clamped_bytes = xdata_size.min(max_bytes);
    let end_bit = frame.dat.bit_pos().saturating_add(clamped_bytes * 8);

    let mut entries = Vec::new();
    while frame.dat.bit_pos() + 16 <= end_bit && entries.len() < MAX_XRECORD_ITEMS {
        if (entries.len() & 0xFF) == 0 {
            check_deadline(deadline, "DWG XRECORD decode")?;
        }
        let code = frame.dat.read_rs()? as i16;
        if !(0..2000).contains(&code) {
            break;
        }
        let val = match code {
            // Strings (handle groups 5, 105, and 320..=329 are 8-byte handles below)
            0..=4
            | 6..=9
            | 100..=102
            | 300..=309
            | 410..=419
            | 430..=439
            | 470..=479
            | 999..=1003 => {
                if !release.is_r2007_plus() {
                    if frame.dat.bit_pos() + 24 > end_bit {
                        break;
                    }
                    let len = usize::from(frame.dat.read_rs()?);
                    let _cp = frame.dat.read_rc()?;
                    if frame.dat.bit_pos() + len * 8 > end_bit {
                        break;
                    }
                    let raw = frame.dat.read_bytes(len)?;
                    let trimmed = match raw.iter().position(|&b| b == 0) {
                        Some(p) => &raw[..p],
                        None => &raw[..],
                    };
                    let (decoded, _, _) = legacy_enc.decode(trimmed);
                    XrecordValue::String(decoded.into_owned())
                } else {
                    if frame.dat.bit_pos() + 16 > end_bit {
                        break;
                    }
                    let units = usize::from(frame.dat.read_rs()?);
                    if frame.dat.bit_pos() + units * 16 > end_bit {
                        break;
                    }
                    let raw = frame.dat.read_bytes(units * 2)?;
                    let mut u16s = Vec::with_capacity(units);
                    for ch in raw.as_chunks::<2>().0 {
                        let u = u16::from_le_bytes(*ch);
                        if u == 0 {
                            break;
                        }
                        u16s.push(u);
                    }
                    XrecordValue::String(String::from_utf16_lossy(&u16s))
                }
            }
            // 3D points
            10..=19 | 110..=119 | 210..=219 | 1010..=1019 => {
                if frame.dat.bit_pos() + 192 > end_bit {
                    break;
                }
                let pt = frame.dat.read_3rd()?;
                XrecordValue::Point3d(pt)
            }
            // Doubles / reals
            38..=59 | 140..=149 | 460..=469 | 1040..=1059 => {
                if frame.dat.bit_pos() + 64 > end_bit {
                    break;
                }
                let _ = frame.dat.read_rd()?;
                XrecordValue::Other
            }
            // 16-bit integers
            60..=79 | 170..=179 | 270..=279 | 370..=389 | 400..=409 | 1060..=1070 => {
                if frame.dat.bit_pos() + 16 > end_bit {
                    break;
                }
                XrecordValue::Int16(frame.dat.read_rs()? as i16)
            }
            // 32-bit integers
            90..=99 | 420..=429 | 440..=459 | 1071 => {
                if frame.dat.bit_pos() + 32 > end_bit {
                    break;
                }
                XrecordValue::Int32(frame.dat.read_rl()? as i32)
            }
            // 64-bit integers
            160..=169 => {
                if frame.dat.bit_pos() + 64 > end_bit {
                    break;
                }
                let _ = frame.dat.read_rll()?;
                XrecordValue::Other
            }
            // 8-bit ints / booleans
            280..=299 => {
                if frame.dat.bit_pos() + 8 > end_bit {
                    break;
                }
                let _ = frame.dat.read_rc()?;
                XrecordValue::Other
            }
            // Binary chunks
            310..=319 | 1004 => {
                if frame.dat.bit_pos() + 8 > end_bit {
                    break;
                }
                let len = usize::from(frame.dat.read_rc()?);
                if frame.dat.bit_pos() + len * 8 > end_bit {
                    break;
                }
                let _ = frame.dat.skip_bits(len * 8);
                XrecordValue::Other
            }
            // Handles / object IDs (8 bytes)
            5 | 105 | 320..=369 | 390..=399 | 480..=481 | 1005 => {
                if frame.dat.bit_pos() + 64 > end_bit {
                    break;
                }
                let _ = frame.dat.read_rll()?;
                XrecordValue::Other
            }
            _ => break,
        };
        entries.push(XrecordEntry {
            group_code: code,
            value: val,
        });
    }

    Ok(entries)
}

fn charge_store_bytes(remaining_bytes: &mut usize, bytes: usize) -> Result<(), SandboxError> {
    if bytes > *remaining_bytes {
        return Err(SandboxError::MemoryLimitExceeded(
            "DWG non-graphical object store exceeded configured memory budget".into(),
        ));
    }
    *remaining_bytes -= bytes;
    Ok(())
}

/// Pass 2: decodes all non-graphical symbol tables, blocks, layouts, image defs,
/// dictionaries, spatial filters, and xrecords from `AcDb:AcDbObjects`, charging incremental
/// heap growth against `remaining_bytes`.
pub fn decode_non_graphical_objects(
    container: &DwgContainer,
    header: &ParsedHeader,
    classes: &[DwgClassDef],
    handles: &HandleIndex,
    deadline: Option<Instant>,
    remaining_bytes: &mut usize,
) -> Result<DwgObjectStore, SandboxError> {
    decode_non_graphical_objects_with_crc(
        container,
        header,
        classes,
        handles,
        deadline,
        remaining_bytes,
        false,
    )
}

/// Pass 2 with optional Fail-Closed per-object DWG CRC-16 verification (`§5.4.4`).
pub fn decode_non_graphical_objects_with_crc(
    container: &DwgContainer,
    header: &ParsedHeader,
    classes: &[DwgClassDef],
    handles: &HandleIndex,
    deadline: Option<Instant>,
    remaining_bytes: &mut usize,
    verify_object_crc: bool,
) -> Result<DwgObjectStore, SandboxError> {
    let mut store = DwgObjectStore::default();
    let release = container.release;
    let enc = header.legacy_encoding;

    for (idx, &(map_handle, offset)) in handles.ordered.iter().enumerate() {
        if (idx & 0x3FF) == 0 {
            check_deadline(deadline, "DWG non-graphical object decode")?;
        }
        let mut frame = match open_object_frame_inner(
            &container.objects_section,
            offset,
            release,
            classes,
            verify_object_crc,
        ) {
            Ok(f) => f,
            Err(FrameOpenError::CrcMismatch(err)) => return Err(err),
            Err(FrameOpenError::Other(_)) => continue,
        };
        if frame.handle != map_handle {
            continue;
        }
        store.recognized_object_count = store.recognized_object_count.saturating_add(1);
        match frame.kind {
            DwgObjectKind::LayerControl => {
                if store.layer_control_entries.is_empty()
                    || frame.handle == header.layer_control_handle
                {
                    if let Ok(entries) = decode_layer_control(&mut frame, release) {
                        charge_store_bytes(
                            remaining_bytes,
                            entries.len().saturating_mul(std::mem::size_of::<u64>()),
                        )?;
                        store.layer_control_entries = entries;
                    }
                }
            }
            DwgObjectKind::LtypeControl => {
                if store.ltype_control_entries.is_empty()
                    || frame.handle == header.ltype_control_handle
                {
                    if let Ok(entries) = decode_ltype_control(&mut frame, release) {
                        charge_store_bytes(
                            remaining_bytes,
                            entries.len().saturating_mul(std::mem::size_of::<u64>()),
                        )?;
                        store.ltype_control_entries = entries;
                    }
                }
            }
            DwgObjectKind::Layer => {
                if let Ok(layer) = decode_layer(&mut frame, release, enc) {
                    charge_store_bytes(
                        remaining_bytes,
                        std::mem::size_of::<DecodedLayer>().saturating_add(layer.name.capacity()),
                    )?;
                    let idx = store.layers.len();
                    if layer.handle != 0 {
                        store.layer_by_handle.insert(layer.handle, idx);
                    }
                    store.layers.push(layer);
                }
            }
            DwgObjectKind::Ltype => {
                if let Ok(ltype) = decode_ltype(&mut frame, release, enc) {
                    let mut bytes = std::mem::size_of::<DecodedLtype>()
                        .saturating_add(ltype.name.capacity())
                        .saturating_add(
                            ltype
                                .dashes
                                .capacity()
                                .saturating_mul(std::mem::size_of::<DecodedLtypeDash>()),
                        );
                    for d in &ltype.dashes {
                        bytes = bytes.saturating_add(d.text.capacity());
                    }
                    charge_store_bytes(remaining_bytes, bytes)?;
                    let idx = store.ltypes.len();
                    if ltype.handle != 0 {
                        store.ltype_by_handle.insert(ltype.handle, idx);
                    }
                    store.ltypes.push(ltype);
                }
            }
            DwgObjectKind::Style => {
                if let Ok(style) = decode_style(&mut frame, release, enc) {
                    let mut bytes = std::mem::size_of::<DecodedStyle>()
                        .saturating_add(style.name.capacity())
                        .saturating_add(style.font_file.capacity())
                        .saturating_add(style.bigfont_file.capacity());
                    for e in &style.eed {
                        bytes = bytes.saturating_add(e.raw.capacity());
                    }
                    charge_store_bytes(remaining_bytes, bytes)?;
                    let idx = store.styles.len();
                    if style.handle != 0 {
                        store.style_by_handle.insert(style.handle, idx);
                    }
                    store.styles.push(style);
                }
            }
            DwgObjectKind::AppId => {
                if let Ok(name) = decode_appid(&mut frame, release, enc) {
                    if frame.handle != 0 && !name.is_empty() {
                        charge_store_bytes(
                            remaining_bytes,
                            std::mem::size_of::<(u64, String)>().saturating_add(name.capacity()),
                        )?;
                        store.appids.insert(frame.handle, name);
                    }
                }
            }
            DwgObjectKind::Vport => {
                if let Ok((name, ucsicon)) = decode_vport_ucsicon(&mut frame, release, enc) {
                    if name.eq_ignore_ascii_case("*Active") {
                        store.active_vport_ucsicon = Some(ucsicon);
                    }
                }
            }
            DwgObjectKind::BlockHeader => {
                if let Ok(bh) = decode_block_header(&mut frame, release, enc) {
                    if bh.handle != 0 && store.block_by_handle.contains_key(&bh.handle) {
                        continue;
                    }
                    let bytes = std::mem::size_of::<DecodedBlockHeader>()
                        .saturating_add(bh.name.capacity())
                        .saturating_add(
                            bh.owned_entity_handles
                                .capacity()
                                .saturating_mul(std::mem::size_of::<u64>()),
                        );
                    charge_store_bytes(remaining_bytes, bytes)?;
                    let idx = store.blocks.len();
                    if bh.handle != 0 {
                        store.block_by_handle.insert(bh.handle, idx);
                    }
                    store.blocks.push(bh);
                }
            }
            DwgObjectKind::Layout => {
                if let Ok(lay) = decode_layout(&mut frame, release, enc) {
                    if lay.handle != 0 {
                        charge_store_bytes(
                            remaining_bytes,
                            std::mem::size_of::<DecodedLayout>()
                                .saturating_add(lay.name.capacity()),
                        )?;
                        store.layouts.insert(lay.handle, lay);
                    }
                }
            }
            DwgObjectKind::ImageDef => {
                if let Ok(path) = decode_imagedef(&mut frame, release, enc) {
                    if frame.handle != 0 {
                        charge_store_bytes(
                            remaining_bytes,
                            std::mem::size_of::<(u64, String)>().saturating_add(path.capacity()),
                        )?;
                        store.imagedefs.insert(frame.handle, path);
                    }
                }
            }
            DwgObjectKind::Dictionary => {
                match decode_dictionary(&mut frame, release, enc, deadline) {
                    Ok(entries) => {
                        if frame.handle != 0 {
                            let mut bytes = entries
                                .capacity()
                                .saturating_mul(std::mem::size_of::<(String, u64)>());
                            for (k, _) in &entries {
                                bytes = bytes.saturating_add(k.capacity());
                            }
                            charge_store_bytes(remaining_bytes, bytes)?;
                            store.dictionaries.insert(frame.handle, entries);
                        }
                    }
                    Err(err @ SandboxError::Timeout(_))
                    | Err(err @ SandboxError::MemoryLimitExceeded(_)) => return Err(err),
                    Err(_) => {}
                }
            }
            DwgObjectKind::SpatialFilter => {
                if let Ok(sf) = decode_spatial_filter(&mut frame, release) {
                    if sf.handle != 0 {
                        let bytes = std::mem::size_of::<DecodedSpatialFilter>().saturating_add(
                            sf.clip_verts
                                .capacity()
                                .saturating_mul(std::mem::size_of::<[f64; 2]>()),
                        );
                        charge_store_bytes(remaining_bytes, bytes)?;
                        store.spatial_filters.insert(sf.handle, sf);
                    }
                }
            }
            DwgObjectKind::Xrecord => match decode_xrecord(&mut frame, release, enc, deadline) {
                Ok(entries) => {
                    if frame.handle != 0 {
                        let mut bytes = entries
                            .capacity()
                            .saturating_mul(std::mem::size_of::<XrecordEntry>());
                        for e in &entries {
                            if let XrecordValue::String(s) = &e.value {
                                bytes = bytes.saturating_add(s.capacity());
                            }
                        }
                        charge_store_bytes(remaining_bytes, bytes)?;
                        store.xrecords.insert(frame.handle, entries);
                    }
                }
                Err(err @ SandboxError::Timeout(_))
                | Err(err @ SandboxError::MemoryLimitExceeded(_)) => return Err(err),
                Err(_) => {}
            },
            _ => {}
        }
    }

    Ok(store)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dwg::container_r2000::unpack_r2000;
    use crate::dwg::header_classes::{decode_classes, decode_handles, decode_header};
    use std::path::Path;

    #[test]
    fn decodes_layers_ltypes_styles_and_blocks_from_r2000_fixtures() {
        let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures");
        let bytes =
            std::fs::read(fixtures_dir.join("sample_r2000_cp936.dwg")).expect("fixture exists");
        let container = unpack_r2000(&bytes, 16 * 1024 * 1024, None).expect("unpack");
        let header = decode_header(&container).expect("header");
        let classes = decode_classes(&container, header.legacy_encoding).expect("classes");
        let handles = decode_handles(&container, 100_000, None).expect("handles");

        let mut budget_bytes = 64 * 1024 * 1024;
        let store = decode_non_graphical_objects(
            &container,
            &header,
            &classes,
            &handles,
            None,
            &mut budget_bytes,
        )
        .expect("objects decode");

        assert!(
            store.layers.iter().any(|l| l.name == "0"),
            "layer 0 must exist: {:?}",
            store.layers
        );
        assert!(
            store
                .blocks
                .iter()
                .any(|b| b.name.eq_ignore_ascii_case("*Model_Space")),
            "*Model_Space block must exist: {:?}",
            store.blocks
        );
        assert!(
            !store.layer_control_entries.is_empty(),
            "layer_control_entries must be populated"
        );
    }

    #[test]
    fn spatial_filter_inverted_roundtrip_102_section_excludes_compare_points() {
        let mut store = DwgObjectStore::default();
        store
            .dictionaries
            .insert(0x100, vec![("ACAD_FILTER".into(), 0x101)]);
        store
            .dictionaries
            .insert(0x101, vec![("SPATIAL".into(), 0x102)]);
        store.spatial_filters.insert(
            0x102,
            DecodedSpatialFilter {
                handle: 0x102,
                xdic_handle: 0x103,
                clip_enabled: true,
                clip_verts: vec![[0.0, 0.0], [100.0, 100.0]],
                inverse_transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            },
        );
        store
            .dictionaries
            .insert(0x103, vec![("ACAD_XREC_ROUNDTRIP".into(), 0x104)]);
        store.xrecords.insert(
            0x104,
            vec![
                XrecordEntry {
                    group_code: 102,
                    value: XrecordValue::String("ACAD_INVERTEDCLIP_ROUNDTRIP".into()),
                },
                XrecordEntry {
                    group_code: 10,
                    value: XrecordValue::Point3d([10.0, 10.0, 0.0]),
                },
                XrecordEntry {
                    group_code: 10,
                    value: XrecordValue::Point3d([90.0, 90.0, 0.0]),
                },
                XrecordEntry {
                    group_code: 102,
                    value: XrecordValue::String("ACAD_INVERTEDCLIP_ROUNDTRIP_COMPARE".into()),
                },
                XrecordEntry {
                    group_code: 10,
                    value: XrecordValue::Point3d([999.0, 999.0, 0.0]),
                },
            ],
        );

        let sf = store
            .resolve_insert_spatial_filter(0x100)
            .expect("spatial filter");
        assert!(sf.clip_enabled);
        assert!(sf.inverted);
        assert_eq!(sf.boundary, vec![[10.0, 10.0], [90.0, 90.0]]);
    }

    struct TestBitWriter {
        buf: Vec<u8>,
        bit_pos: usize,
    }

    impl TestBitWriter {
        fn new() -> Self {
            Self {
                buf: Vec::new(),
                bit_pos: 0,
            }
        }
        fn write_bit(&mut self, b: bool) {
            let byte_idx = self.bit_pos / 8;
            let bit_off = 7 - (self.bit_pos % 8);
            if byte_idx >= self.buf.len() {
                self.buf.push(0);
            }
            if b {
                self.buf[byte_idx] |= 1 << bit_off;
            }
            self.bit_pos += 1;
        }
        fn write_bb(&mut self, v: u8) {
            self.write_bit((v & 2) != 0);
            self.write_bit((v & 1) != 0);
        }
        fn write_rc(&mut self, v: u8) {
            for i in (0..8).rev() {
                self.write_bit(((v >> i) & 1) != 0);
            }
        }
        fn write_bytes(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.write_rc(b);
            }
        }
        fn write_rs(&mut self, v: u16) {
            self.write_bytes(&v.to_le_bytes());
        }
        fn write_rl(&mut self, v: u32) {
            self.write_bytes(&v.to_le_bytes());
        }
        fn write_rd(&mut self, v: f64) {
            self.write_bytes(&v.to_le_bytes());
        }
        fn write_bs(&mut self, v: u16) {
            if v == 0 {
                self.write_bb(2);
            } else if v == 256 {
                self.write_bb(3);
            } else if v < 256 {
                self.write_bb(1);
                self.write_rc(v as u8);
            } else {
                self.write_bb(0);
                self.write_rs(v);
            }
        }
        fn write_bl(&mut self, v: u32) {
            if v == 0 {
                self.write_bb(2);
            } else if v < 256 {
                self.write_bb(1);
                self.write_rc(v as u8);
            } else {
                self.write_bb(0);
                self.write_rl(v);
            }
        }
        fn write_bd(&mut self, v: f64) {
            if v == 0.0 {
                self.write_bb(2);
            } else if v == 1.0 {
                self.write_bb(1);
            } else {
                self.write_bb(0);
                self.write_rd(v);
            }
        }
        fn write_tu(&mut self, s: &str) {
            let units: Vec<u16> = s.encode_utf16().collect();
            self.write_bs(units.len() as u16);
            for u in units {
                self.write_rs(u);
            }
        }
        fn finish(self) -> Vec<u8> {
            self.buf
        }
    }

    #[test]
    fn decode_xrecord_reads_group_320_as_8byte_handle_before_102_roundtrip() {
        // Construct R2010 XRECORD payload: common obj header + xdata_size BL +
        // group 320 (8-byte handle), group 5 (8-byte handle), group 102 string,
        // and two group 10 3D points.
        let mut xdata = Vec::new();
        // group 320 (handle) -> 8 bytes
        xdata.extend_from_slice(&320u16.to_le_bytes());
        xdata.extend_from_slice(&0x0000_0000_0000_0555u64.to_le_bytes());
        // group 5 (handle) -> 8 bytes
        xdata.extend_from_slice(&5u16.to_le_bytes());
        xdata.extend_from_slice(&0x0000_0000_0000_0104u64.to_le_bytes());
        // group 101 (embedded object marker string) -> must NOT prematurely terminate XRECORD!
        let g101: Vec<u16> = "Embedded Object".encode_utf16().collect();
        xdata.extend_from_slice(&101u16.to_le_bytes());
        xdata.extend_from_slice(&(g101.len() as u16).to_le_bytes());
        for u in g101 {
            xdata.extend_from_slice(&u.to_le_bytes());
        }
        // group 102 (UTF-16LE string in R2007+)
        let marker = "ACAD_INVERTEDCLIP_ROUNDTRIP";
        let units: Vec<u16> = marker.encode_utf16().collect();
        xdata.extend_from_slice(&102u16.to_le_bytes());
        xdata.extend_from_slice(&(units.len() as u16).to_le_bytes());
        for u in units {
            xdata.extend_from_slice(&u.to_le_bytes());
        }
        // two group 10 3D points
        for pt in [[12.0f64, 34.0, 0.0], [56.0, 78.0, 0.0]] {
            xdata.extend_from_slice(&10u16.to_le_bytes());
            for c in pt {
                xdata.extend_from_slice(&c.to_le_bytes());
            }
        }

        let mut dw = TestBitWriter::new();
        dw.write_bl(0); // num_reactors
        dw.write_bit(true); // is_xdic_missing (R2004+)
        dw.write_bl(xdata.len() as u32); // xdata_size
        dw.write_bytes(&xdata);
        let dat_bytes = dw.finish();

        // hdl_dat: owner handle (code 4, size 1, value 0x10)
        let hdl_bytes = vec![0x41u8, 0x10];
        let mut frame = RawObjectFrame {
            raw_type: 500,
            kind: DwgObjectKind::Xrecord,
            handle: 0x104,
            body: &dat_bytes,
            bitsize: dat_bytes.len() * 8,
            dat: DwgBitReader::new(&dat_bytes),
            str_dat: None,
            hdl_dat: DwgBitReader::new(&hdl_bytes),
            eed: Vec::new(),
        };

        let entries = decode_xrecord(
            &mut frame,
            DwgRelease::R2010,
            encoding_rs::WINDOWS_1252,
            None,
        )
        .expect("xrec");
        assert_eq!(entries.len(), 6);
        assert_eq!(entries[0].group_code, 320);
        assert_eq!(entries[1].group_code, 5);
        assert!(matches!(
            &entries[2],
            XrecordEntry {
                group_code: 101,
                value: XrecordValue::String(s)
            } if s == "Embedded Object"
        ));
        assert!(matches!(
            &entries[3],
            XrecordEntry {
                group_code: 102,
                value: XrecordValue::String(s)
            } if s == "ACAD_INVERTEDCLIP_ROUNDTRIP"
        ));
        assert!(matches!(
            &entries[4],
            XrecordEntry {
                group_code: 10,
                value: XrecordValue::Point3d([x, y, _])
            } if (*x - 12.0).abs() < 1e-9 && (*y - 34.0).abs() < 1e-9
        ));
        assert!(matches!(
            &entries[5],
            XrecordEntry {
                group_code: 10,
                value: XrecordValue::Point3d([x, y, _])
            } if (*x - 56.0).abs() < 1e-9 && (*y - 78.0).abs() < 1e-9
        ));
    }

    #[test]
    fn extract_style_ttf_family_walks_multi_item_acad_eed_payload() {
        // Construct an R2007+ EED raw payload starting with non-string items before the code-0 font name:
        // code 2 (brace '{'), code 70 (i16), code 71 (i32), code 40 (f64), code 0 (UTF-16LE string), code 2 ('}')
        let mut raw = Vec::new();
        raw.push(2); // brace
        raw.push(0); // '{'
        raw.push(70); // i16
        raw.extend_from_slice(&42i16.to_le_bytes());
        raw.push(71); // i32
        raw.extend_from_slice(&1000i32.to_le_bytes());
        raw.push(40); // f64
        raw.extend_from_slice(&12.5f64.to_le_bytes());
        raw.push(0); // UTF-16LE string
        let fam: Vec<u16> = "Noto Sans SC".encode_utf16().collect();
        raw.extend_from_slice(&(fam.len() as u16).to_le_bytes());
        for u in fam {
            raw.extend_from_slice(&u.to_le_bytes());
        }
        raw.push(2); // brace
        raw.push(1); // '}'

        let mut store = DwgObjectStore::default();
        store.appids.insert(0x42, "ACAD".to_string());
        let style = DecodedStyle {
            handle: 0x10,
            name: "CJK".to_string(),
            font_file: String::new(),
            bigfont_file: String::new(),
            width_factor: 1.0,
            oblique_rad: 0.0,
            fixed_height: 0.0,
            eed: vec![EedBlock {
                app_handle: 0x42,
                raw,
            }],
        };
        let family =
            store.extract_style_ttf_family(&style, DwgRelease::R2010, encoding_rs::WINDOWS_1252);
        assert_eq!(family, "Noto Sans SC");
    }

    #[test]
    fn decode_ltype_extracts_complex_strings_area_utf16le() {
        // R2010 LTYPE with 1 text dash (shape_flag = 2) and 512-byte UTF-16LE strings_area.
        let mut dw = TestBitWriter::new();
        dw.write_bl(0); // num_reactors
        dw.write_bit(true); // is_xdic_missing
        dw.write_bs(0); // is_xref_resolved (R2007+ table flags)
        dw.write_bd(10.0); // pattern_length
        dw.write_rc(b'A'); // alignment
        dw.write_rc(1); // num_dashes = 1
                        // dash 0
        dw.write_bd(-2.0); // length
        dw.write_bs(0); // complex_shapecode
        dw.write_rd(0.0); // offset_x
        dw.write_rd(-0.5); // offset_y
        dw.write_bd(1.0); // scale
        dw.write_bd(0.0); // rotation_rad
        dw.write_bs(2); // shape_flag = text
                        // 512-byte UTF-16LE strings_area with "GAS\0"
        let mut area = vec![0u8; 512];
        for (i, u) in "GAS".encode_utf16().enumerate() {
            let le = u.to_le_bytes();
            area[i * 2] = le[0];
            area[i * 2 + 1] = le[1];
        }
        dw.write_bytes(&area);
        let dat_bytes = dw.finish();

        // str_dat: entry name "GAS_LINE" + description "Gas ----GAS----"
        let mut sw = TestBitWriter::new();
        sw.write_tu("GAS_LINE");
        sw.write_tu("Gas ----GAS----");
        let str_bytes = sw.finish();

        // hdl_dat: owner handle (0x20), xref handle (0x00), dash 0 style handle (0x30)
        let hdl_bytes = vec![0x41u8, 0x20, 0x00, 0x41, 0x30];
        let mut frame = RawObjectFrame {
            raw_type: 57,
            kind: DwgObjectKind::Ltype,
            handle: 0x55,
            body: &dat_bytes,
            bitsize: dat_bytes.len() * 8,
            dat: DwgBitReader::new(&dat_bytes),
            str_dat: Some(DwgBitReader::new(&str_bytes)),
            hdl_dat: DwgBitReader::new(&hdl_bytes),
            eed: Vec::new(),
        };

        let lt = decode_ltype(&mut frame, DwgRelease::R2010, encoding_rs::WINDOWS_1252)
            .expect("decode_ltype");
        assert_eq!(lt.name, "GAS_LINE");
        assert!((lt.pattern_length - 10.0).abs() < 1e-9);
        assert_eq!(lt.dashes.len(), 1);
        assert_eq!(lt.dashes[0].text, "GAS");
        assert_eq!(lt.dashes[0].style_handle, 0x30);
    }

    fn encode_ms(val: u32, out: &mut Vec<u8>) {
        if val < 0x8000 {
            out.extend_from_slice(&(val as u16).to_le_bytes());
        } else {
            let lo = ((val & 0x7FFF) as u16) | 0x8000;
            let hi = ((val >> 15) & 0x7FFF) as u16;
            out.extend_from_slice(&lo.to_le_bytes());
            out.extend_from_slice(&hi.to_le_bytes());
        }
    }

    #[test]
    fn r22_open_object_frame_allows_over_32mib_and_verifies_dwg_crc16() {
        use crate::dwg::header_classes::dwg_crc16;

        // Build a synthetic R2010 object record exceeding the old 32 MiB cap (33 MiB)
        // with a valid 2-byte little-endian DWG CRC-16 trailer.
        let obj_size: usize = 33 * 1024 * 1024;
        let mut rec = Vec::with_capacity(obj_size + 16);
        encode_ms(obj_size as u32, &mut rec);
        rec.push(0x00); // UMC hdlstream_size = 0 bits
        let body_start = rec.len();
        rec.resize(body_start + obj_size, 0u8);
        // Write minimal R2010 DICTIONARY body at start: BOT=42 (0b00 + 42), handle 0x41 0x77, EED=0 (BS 2)
        let mut bw = TestBitWriter::new();
        bw.write_bb(0);
        bw.write_rc(42); // DICTIONARY
        bw.write_rc(0x01); // handle code=0, size=1
        bw.write_rc(0x77); // handle=0x77
        bw.write_bs(0); // EED terminator
        let prefix = bw.finish();
        rec[body_start..body_start + prefix.len()].copy_from_slice(&prefix);

        let crc = dwg_crc16(&rec, 0xC0C1);
        rec.extend_from_slice(&crc.to_le_bytes());

        // Verified CRC succeeds on > 32 MiB object.
        let frame = open_object_frame_with_crc(&rec, 0, DwgRelease::R2010, &[], true)
            .expect("33 MiB object with valid CRC-16 must open");
        assert_eq!(frame.kind, DwgObjectKind::Dictionary);
        assert_eq!(frame.handle, 0x77);

        // 1-bit flip in body fails CRC-16 check.
        let mut bad_body = rec.clone();
        bad_body[body_start + 128] ^= 0x01;
        assert!(matches!(
            open_object_frame_with_crc(&bad_body, 0, DwgRelease::R2010, &[], true),
            Err(SandboxError::MalformedInput(_))
        ));

        // 1-bit flip in CRC trailer fails CRC-16 check.
        let mut bad_crc = rec.clone();
        *bad_crc.last_mut().unwrap() ^= 0x80;
        assert!(matches!(
            open_object_frame_with_crc(&bad_crc, 0, DwgRelease::R2010, &[], true),
            Err(SandboxError::MalformedInput(_))
        ));

        // Missing 2-byte CRC trailer fails when verify_crc=true, but succeeds when verify_crc=false.
        let no_crc = &rec[..rec.len() - 2];
        assert!(matches!(
            open_object_frame_with_crc(no_crc, 0, DwgRelease::R2010, &[], true),
            Err(SandboxError::MalformedInput(_))
        ));
        assert!(open_object_frame(no_crc, 0, DwgRelease::R2010, &[]).is_ok());
    }

    #[test]
    fn r22_decode_dictionary_streams_large_bloat_dict_retaining_only_needed_keys() {
        // 1. Large dictionary (> 4,096 entries): stream-scan and retain ONLY xCAD's 5 needed keys.
        let total = 5_000usize;
        let mut dw = TestBitWriter::new();
        dw.write_bl(0); // num_reactors
        dw.write_bit(true); // is_xdic_missing
        dw.write_bl(total as u32); // num_items
        dw.write_bs(0); // cloning
        dw.write_rc(0); // is_hardowner
        let dat_bytes = dw.finish();

        let mut sw = TestBitWriter::new();
        let mut hdl_bytes = vec![0x41u8, 0x10]; // owner handle = 0x10
        for i in 0..total {
            let key = match i {
                10 => "ACAD_FILTER".to_string(),
                1000 => "spatial".to_string(),
                2500 => "ACAD_XREC_ROUNDTRIP".to_string(),
                4096 => "acad_image_dict".to_string(),
                4999 => "ACAD_LAYOUT".to_string(),
                _ => format!("BLOAT_ENTRY_{i:05}"),
            };
            sw.write_tu(&key);
            let h = (0x1000 + i) as u16;
            hdl_bytes.push(0x42); // code=4, size=2
            hdl_bytes.extend_from_slice(&h.to_be_bytes());
        }
        let str_bytes = sw.finish();

        let mut frame = RawObjectFrame {
            raw_type: 42,
            kind: DwgObjectKind::Dictionary,
            handle: 0xDA32A,
            body: &dat_bytes,
            bitsize: dat_bytes.len() * 8,
            dat: DwgBitReader::new(&dat_bytes),
            str_dat: Some(DwgBitReader::new(&str_bytes)),
            hdl_dat: DwgBitReader::new(&hdl_bytes),
            eed: Vec::new(),
        };
        let entries = decode_dictionary(
            &mut frame,
            DwgRelease::R2010,
            encoding_rs::WINDOWS_1252,
            None,
        )
        .expect("large dictionary must stream cleanly");
        assert_eq!(entries.len(), 5, "must retain only the 5 needed keys");
        assert!(entries.capacity() <= 16, "must not over-allocate bloat vec");
        assert_eq!(entries[0], ("ACAD_FILTER".to_string(), 0x1000 + 10));
        assert_eq!(entries[1], ("spatial".to_string(), 0x1000 + 1000));
        assert_eq!(
            entries[2],
            ("ACAD_XREC_ROUNDTRIP".to_string(), 0x1000 + 2500)
        );
        assert_eq!(entries[3], ("acad_image_dict".to_string(), 0x1000 + 4096));
        assert_eq!(entries[4], ("ACAD_LAYOUT".to_string(), 0x1000 + 4999));

        // 2. Expired deadline triggers Timeout during periodic check.
        let mut frame_to = RawObjectFrame {
            raw_type: 42,
            kind: DwgObjectKind::Dictionary,
            handle: 0xDA32A,
            body: &dat_bytes,
            bitsize: dat_bytes.len() * 8,
            dat: DwgBitReader::new(&dat_bytes),
            str_dat: Some(DwgBitReader::new(&str_bytes)),
            hdl_dat: DwgBitReader::new(&hdl_bytes),
            eed: Vec::new(),
        };
        let expired = Instant::now().checked_sub(std::time::Duration::from_millis(5));
        assert!(matches!(
            decode_dictionary(
                &mut frame_to,
                DwgRelease::R2010,
                encoding_rs::WINDOWS_1252,
                expired
            ),
            Err(SandboxError::Timeout(_))
        ));

        // 3. Small dictionary (<= 4,096 entries) retains 100% of custom keys.
        let mut dw_s = TestBitWriter::new();
        dw_s.write_bl(0);
        dw_s.write_bit(true);
        dw_s.write_bl(3);
        dw_s.write_bs(0);
        dw_s.write_rc(0);
        let dat_s = dw_s.finish();
        let mut sw_s = TestBitWriter::new();
        sw_s.write_tu("CUSTOM_KEY_A");
        sw_s.write_tu("CUSTOM_KEY_B");
        sw_s.write_tu("ACAD_LAYOUT");
        let str_s = sw_s.finish();
        let hdl_s = vec![0x41, 0x10, 0x41, 0x21, 0x41, 0x22, 0x41, 0x23];
        let mut frame_s = RawObjectFrame {
            raw_type: 42,
            kind: DwgObjectKind::Dictionary,
            handle: 0x99,
            body: &dat_s,
            bitsize: dat_s.len() * 8,
            dat: DwgBitReader::new(&dat_s),
            str_dat: Some(DwgBitReader::new(&str_s)),
            hdl_dat: DwgBitReader::new(&hdl_s),
            eed: Vec::new(),
        };
        let small = decode_dictionary(
            &mut frame_s,
            DwgRelease::R2010,
            encoding_rs::WINDOWS_1252,
            None,
        )
        .expect("small dictionary");
        assert_eq!(small.len(), 3);
    }
}
