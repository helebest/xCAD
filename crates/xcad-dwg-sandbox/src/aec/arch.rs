//! Parameterized 2D geometry expansion for architectural custom entities.
//!
//! Covers walls, curtain walls, openings, corner/band windows, columns, slabs,
//! axis labels, continuous dimensions, elevation markers, section/index/cut symbols,
//! stairs, AEC text/mtext, block inserts, and multi-leaders.

use crate::aec::bitstream::{
    sanitize_f64_bits, AecBitStreamReader, AecCurveLoop2d, AecError, MAX_CURVE_LOOP_VERTS,
};
use crate::aec::cipher::{
    AecCipherCursor, AecEntityHeader, AecPolyPathHeader, AecStairHeader, AecSymbWithTextHeader,
};
use crate::aec::class_registry::AecClassKind;
use crate::ir::{
    CadColor, CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchLoop,
    CadMTextLineSpacing, CadPolylineVertex,
};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

/// Maximum nested block expansion depth enforced when resolving custom `BlockInsert` references.
pub const MAX_BLOCK_DEPTH: usize = 32;
const MAX_ARRAY_ITEMS: usize = 4_096;
const MAX_STAIR_STEPS: usize = 512;

/// Physical upper bound on decoded AEC/MEP world coordinates (rejects malformed/corrupt bitstreams).
pub(crate) const MAX_AEC_COORD: f64 = 1.0e11;
/// Physical upper bound on decoded AEC/MEP thicknesses, widths, offsets, heights, and radii.
pub(crate) const MAX_AEC_DIM: f64 = 1.0e6;
/// Physical upper bound on decoded curtain-wall mullion/glass dimensions before default fallback.
pub(crate) const MAX_AEC_CURTAIN_DIM: f64 = 1.0e5;

#[inline]
pub(crate) fn validate_aec_coord(v: f64) -> Result<f64, AecError> {
    if !v.is_finite() || v.abs() > MAX_AEC_COORD {
        Err(AecError::InvalidPayload(
            "AEC coordinate out of physical bounds",
        ))
    } else {
        Ok(v)
    }
}

#[inline]
pub(crate) fn validate_aec_pt2(p: [f64; 2]) -> Result<[f64; 2], AecError> {
    validate_aec_coord(p[0])?;
    validate_aec_coord(p[1])?;
    Ok(p)
}

#[inline]
pub(crate) fn validate_aec_pt3(p: [f64; 3]) -> Result<[f64; 3], AecError> {
    validate_aec_coord(p[0])?;
    validate_aec_coord(p[1])?;
    validate_aec_coord(p[2])?;
    Ok(p)
}

#[inline]
pub(crate) fn validate_aec_dim(v: f64) -> Result<f64, AecError> {
    if !v.is_finite() || v.abs() > MAX_AEC_DIM {
        Err(AecError::InvalidPayload(
            "AEC dimension out of physical bounds",
        ))
    } else {
        Ok(v)
    }
}

#[inline]
pub(crate) fn validate_aec_segment_bulge(
    p0: [f64; 2],
    p1: [f64; 2],
    bulge: f64,
) -> Result<f64, AecError> {
    if !bulge.is_finite() {
        return Err(AecError::InvalidPayload("AEC bulge is non-finite"));
    }
    if bulge != 0.0 {
        let chord = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
        let sagitta = 0.5 * chord * bulge.abs();
        if !sagitta.is_finite() || sagitta > MAX_AEC_DIM {
            return Err(AecError::InvalidPayload(
                "AEC arc sagitta out of physical bounds",
            ));
        }
    }
    Ok(bulge)
}

pub(crate) fn validate_curve_loop(loop_2d: &AecCurveLoop2d) -> Result<(), AecError> {
    let n = loop_2d.vertices.len();
    for v in &loop_2d.vertices {
        validate_aec_pt2(v.pt)?;
        if !v.bulge.is_finite() {
            return Err(AecError::InvalidPayload("AEC bulge is non-finite"));
        }
    }
    for i in 0..n {
        let next = if i + 1 < n {
            Some(i + 1)
        } else if loop_2d.is_closed && n >= 2 {
            Some(0)
        } else {
            None
        };
        if let Some(j) = next {
            validate_aec_segment_bulge(
                loop_2d.vertices[i].pt,
                loop_2d.vertices[j].pt,
                loop_2d.vertices[i].bulge,
            )?;
        }
    }
    Ok(())
}

/// Verifies every emitted AEC/MEP `CadEntity` stays within physical coordinate, dimension,
/// and arc-sagitta bounds so corrupt/misaligned bitstreams fail cleanly to proxy fallback.
pub(crate) fn validate_aec_entities(entities: &[CadEntity]) -> Result<(), AecError> {
    for ent in entities {
        match &ent.kind {
            CadEntityKind::Line { start, end } => {
                validate_aec_pt3(*start)?;
                validate_aec_pt3(*end)?;
            }
            CadEntityKind::LwPolyline {
                vertices,
                closed,
                elevation,
                const_width,
                ..
            } => {
                validate_aec_coord(*elevation)?;
                validate_aec_dim(*const_width)?;
                let n = vertices.len();
                for v in vertices {
                    validate_aec_pt2([v.x, v.y])?;
                    if !v.bulge.is_finite() {
                        return Err(AecError::InvalidPayload("AEC bulge is non-finite"));
                    }
                }
                for i in 0..n {
                    let next = if i + 1 < n {
                        Some(i + 1)
                    } else if *closed && n >= 2 {
                        Some(0)
                    } else {
                        None
                    };
                    if let Some(j) = next {
                        validate_aec_segment_bulge(
                            [vertices[i].x, vertices[i].y],
                            [vertices[j].x, vertices[j].y],
                            vertices[i].bulge,
                        )?;
                    }
                }
            }
            CadEntityKind::Circle { center, radius, .. } => {
                validate_aec_pt3(*center)?;
                validate_aec_dim(*radius)?;
            }
            CadEntityKind::Arc {
                center,
                radius,
                start_angle_rad,
                end_angle_rad,
                ..
            } => {
                validate_aec_pt3(*center)?;
                validate_aec_dim(*radius)?;
                if !start_angle_rad.is_finite() || !end_angle_rad.is_finite() {
                    return Err(AecError::InvalidPayload("non-finite arc angle"));
                }
            }
            CadEntityKind::Ellipse {
                center, major_axis, ..
            } => {
                validate_aec_pt3(*center)?;
                validate_aec_pt3(*major_axis)?;
            }
            CadEntityKind::Spline {
                control_points,
                fit_points,
                ..
            } => {
                for p in control_points {
                    validate_aec_pt3([p[0], p[1], p[2]])?;
                }
                for p in fit_points {
                    validate_aec_pt3(*p)?;
                }
            }
            CadEntityKind::Text {
                ins_pt,
                align_pt,
                height,
                ..
            } => {
                validate_aec_pt3(*ins_pt)?;
                validate_aec_pt2(*align_pt)?;
                validate_aec_dim(*height)?;
            }
            CadEntityKind::MText {
                ins_pt,
                height,
                rect_width,
                ..
            } => {
                validate_aec_pt3(*ins_pt)?;
                validate_aec_dim(*height)?;
                validate_aec_dim(*rect_width)?;
            }
            CadEntityKind::Insert { ins_pt, scale, .. } => {
                validate_aec_pt3(*ins_pt)?;
                for s in scale {
                    validate_aec_dim(*s)?;
                }
            }
            CadEntityKind::Hatch { loops, .. } => {
                for lp in loops {
                    let n = lp.vertices.len();
                    for v in &lp.vertices {
                        validate_aec_pt2([v.x, v.y])?;
                        if !v.bulge.is_finite() {
                            return Err(AecError::InvalidPayload("AEC bulge is non-finite"));
                        }
                    }
                    if n >= 2 {
                        for i in 0..n {
                            let j = (i + 1) % n;
                            validate_aec_segment_bulge(
                                [lp.vertices[i].x, lp.vertices[i].y],
                                [lp.vertices[j].x, lp.vertices[j].y],
                                lp.vertices[i].bulge,
                            )?;
                        }
                    }
                }
            }
            CadEntityKind::Solid { corners, .. } => {
                for c in corners {
                    validate_aec_pt2(*c)?;
                }
            }
            CadEntityKind::Point { pos } => {
                validate_aec_pt3(*pos)?;
            }
            CadEntityKind::Wipeout { boundary, .. } => {
                for b in boundary {
                    validate_aec_pt2(*b)?;
                }
            }
            CadEntityKind::RasterImage(img) => {
                validate_aec_pt3(img.ins_pt)?;
                validate_aec_pt3(img.u_vec)?;
                validate_aec_pt3(img.v_vec)?;
            }
            CadEntityKind::Viewport(_)
            | CadEntityKind::CustomProxy(_)
            | CadEntityKind::Ole2Frame(_) => {}
        }
    }
    Ok(())
}

fn default_curtain_wall_spec() -> CurtainWallSpec {
    CurtainWallSpec {
        mullion_w: 60.0,
        mullion_d: 120.0,
        glass_t: 24.0,
        glass_off: 0.0,
        n_vert_div: 4,
    }
}

fn validate_arch_parsed_item(item: &ArchParsedItem) -> Result<(), AecError> {
    match item {
        ArchParsedItem::Entities(ents) => validate_aec_entities(ents),
        ArchParsedItem::MTextWithSpacing { entities, .. } => validate_aec_entities(entities),
        ArchParsedItem::Wall(w) => {
            validate_aec_pt3(w.start_pt)?;
            validate_aec_pt3(w.end_pt)?;
            validate_aec_segment_bulge(
                [w.start_pt[0], w.start_pt[1]],
                [w.end_pt[0], w.end_pt[1]],
                w.bulge,
            )?;
            validate_aec_dim(w.left_w)?;
            validate_aec_dim(w.right_w)?;
            validate_aec_dim(w.insul_thick)?;
            if let Some(ref lp) = w.custom_loop {
                validate_curve_loop(lp)?;
            }
            if let Some(cw) = w.curtain {
                if !cw.mullion_w.is_finite()
                    || cw.mullion_w.abs() > MAX_AEC_CURTAIN_DIM
                    || !cw.mullion_d.is_finite()
                    || cw.mullion_d.abs() > MAX_AEC_CURTAIN_DIM
                    || !cw.glass_t.is_finite()
                    || cw.glass_t.abs() > MAX_AEC_CURTAIN_DIM
                    || !cw.glass_off.is_finite()
                    || cw.glass_off.abs() > MAX_AEC_CURTAIN_DIM
                {
                    return Err(AecError::InvalidPayload(
                        "curtain wall parameter out of physical bounds",
                    ));
                }
            }
            Ok(())
        }
        ArchParsedItem::Opening(o) => {
            validate_aec_pt3(o.center_pt)?;
            validate_aec_dim(o.width)?;
            validate_aec_pt3(o.dir_vec)?;
            validate_aec_dim(o.unit_scale)?;
            Ok(())
        }
        ArchParsedItem::CornerWindow(cw) => {
            validate_aec_pt3(cw.corner_pt)?;
            validate_aec_dim(cw.len1)?;
            validate_aec_dim(cw.len2)?;
            validate_aec_pt2(cw.label_pt)?;
            validate_aec_dim(cw.unit_scale)?;
            Ok(())
        }
        ArchParsedItem::Column(col) => {
            validate_aec_pt3(col.ins_pt)?;
            validate_curve_loop(&col.loop_2d)?;
            Ok(())
        }
    }
}

/// Structured wall geometry metadata retained for single-pass boolean clipping in `topology.rs`.
#[derive(Clone, Debug)]
pub struct WallDescriptor {
    pub handle: u64,
    pub common: CadEntityCommon,
    pub start_pt: [f64; 3],
    pub end_pt: [f64; 3],
    pub bulge: f64,
    pub left_w: f64,
    pub right_w: f64,
    pub mat_code: u8,
    pub insul_thick: f64,
    pub custom_loop: Option<AecCurveLoop2d>,
    pub opening_ids: Vec<u64>,
    pub curtain: Option<CurtainWallSpec>,
}

/// Curtain wall mullion & glazing parameters.
#[derive(Clone, Copy, Debug)]
pub struct CurtainWallSpec {
    pub mullion_w: f64,
    pub mullion_d: f64,
    pub glass_t: f64,
    pub glass_off: f64,
    pub n_vert_div: u8,
}

/// Structured hosted opening metadata retained for wall clipping & wall-thickness lookup.
#[derive(Clone, Debug)]
pub struct OpeningDescriptor {
    pub handle: u64,
    pub common: CadEntityCommon,
    pub center_pt: [f64; 3],
    pub width: f64,
    pub rot_or_frame: f64,
    pub dir_vec: [f64; 3],
    pub swing_mask: u8,
    pub open_type: u8,
    pub leaf_ratio: f64,
    pub label: String,
    pub block2d_name: Option<String>,
    pub label_h_paper: Option<f64>,
    pub explicit_label_rot: Option<f64>,
    pub show_label: bool,
    pub has_ext: bool,
    pub host_wall_id: u64,
    pub unit_scale: f64,
}

/// Structured corner/band window metadata retained for dual-wall clipping.
#[derive(Clone, Debug)]
pub struct CornerWindowDescriptor {
    pub handle: u64,
    pub common: CadEntityCommon,
    pub corner_pt: [f64; 3],
    pub wall1_id: u64,
    pub wall2_id: u64,
    pub len1: f64,
    pub len2: f64,
    pub label: String,
    pub label_pt: [f64; 2],
    pub unit_scale: f64,
}

/// Structured column metadata retained for linked-wall clipping.
#[derive(Clone, Debug)]
pub struct ColumnDescriptor {
    pub handle: u64,
    pub common: CadEntityCommon,
    pub ins_pt: [f64; 3],
    pub loop_2d: AecCurveLoop2d,
    pub wall_ids: Vec<u64>,
    pub mat_code: u8,
}

/// Output of parsing a single architectural custom entity.
#[derive(Clone, Debug)]
pub enum ArchParsedItem {
    Entities(Vec<CadEntity>),
    MTextWithSpacing {
        entities: Vec<CadEntity>,
        line_spacing: Option<CadMTextLineSpacing>,
    },
    Wall(WallDescriptor),
    Opening(OpeningDescriptor),
    CornerWindow(CornerWindowDescriptor),
    Column(ColumnDescriptor),
}

/// Parses and expands a single architectural custom entity from its DWG bitstream.
pub fn parse_arch_entity(
    kind: AecClassKind,
    raw: &mut AecBitStreamReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<ArchParsedItem, AecError> {
    parse_arch_entity_with_proxy(kind, raw, common, doc, false)
}

/// Parses and expands a single architectural custom entity, knowing whether valid
/// `proxy_graphics` are available as a fallback when structural curtain-wall fields fail.
pub(crate) fn parse_arch_entity_with_proxy(
    kind: AecClassKind,
    raw: &mut AecBitStreamReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
    has_proxy: bool,
) -> Result<ArchParsedItem, AecError> {
    if kind == AecClassKind::BlockInsert {
        let item = parse_block_insert(raw, common, doc).map(ArchParsedItem::Entities)?;
        validate_arch_parsed_item(&item)?;
        return Ok(item);
    }

    let header = AecEntityHeader::read(raw)?;
    let item = match kind {
        AecClassKind::Wall => {
            parse_wall(raw, &header, common, false, has_proxy).map(ArchParsedItem::Wall)
        }
        AecClassKind::CurtainWall => {
            parse_wall(raw, &header, common, true, has_proxy).map(ArchParsedItem::Wall)
        }
        AecClassKind::Opening | AecClassKind::GroupOpening => {
            parse_opening(raw, &header, common, doc).map(ArchParsedItem::Opening)
        }
        AecClassKind::CornerWindow => {
            parse_corner_window(raw, &header, common, false).map(ArchParsedItem::CornerWindow)
        }
        AecClassKind::BandWindow => {
            parse_corner_window(raw, &header, common, true).map(ArchParsedItem::CornerWindow)
        }
        AecClassKind::Column => parse_column(raw, &header, common).map(ArchParsedItem::Column),
        AecClassKind::Slab => parse_slab(raw, &header, common).map(ArchParsedItem::Entities),
        AecClassKind::Space => parse_space(raw, &header, common).map(ArchParsedItem::Entities),
        AecClassKind::AxisLabel => {
            parse_axis_label(raw, &header, common, doc).map(ArchParsedItem::Entities)
        }
        AecClassKind::Dimension2 => {
            parse_dimension(raw, &header, common, true).map(ArchParsedItem::Entities)
        }
        AecClassKind::Dimension => {
            parse_dimension(raw, &header, common, false).map(ArchParsedItem::Entities)
        }
        AecClassKind::Elevation => {
            parse_elevation(raw, &header, common, doc).map(ArchParsedItem::Entities)
        }
        AecClassKind::DrawingIndex => {
            parse_drawing_index(raw, &header, common, doc).map(ArchParsedItem::Entities)
        }
        AecClassKind::Cut => parse_cut_rupture(raw, &header, common).map(ArchParsedItem::Entities),
        AecClassKind::Rupture => parse_rupture(raw, &header, common).map(ArchParsedItem::Entities),
        AecClassKind::SymbSection => {
            parse_symb_section(raw, &header, common, doc).map(ArchParsedItem::Entities)
        }
        AecClassKind::IndexPointer => {
            parse_index_pointer(raw, &header, common, doc).map(ArchParsedItem::Entities)
        }
        AecClassKind::AutoStair => {
            parse_rect_stair(raw, &header, common, true).map(ArchParsedItem::Entities)
        }
        AecClassKind::RectStair => {
            parse_rect_stair(raw, &header, common, false).map(ArchParsedItem::Entities)
        }
        AecClassKind::ArcStair => {
            parse_arc_stair(raw, &header, common).map(ArchParsedItem::Entities)
        }
        AecClassKind::LineStair => {
            parse_line_stair(raw, &header, common).map(ArchParsedItem::Entities)
        }
        AecClassKind::MultiStair => {
            parse_multi_stair(raw, &header, common).map(ArchParsedItem::Entities)
        }
        AecClassKind::Handrail => {
            parse_handrail(raw, &header, common).map(ArchParsedItem::Entities)
        }
        AecClassKind::PathArray => {
            parse_path_array(raw, &header, common).map(ArchParsedItem::Entities)
        }
        AecClassKind::NorthThumb => {
            parse_north_thumb(raw, &header, common).map(ArchParsedItem::Entities)
        }
        AecClassKind::Apron => parse_apron(raw, &header, common).map(ArchParsedItem::Entities),
        AecClassKind::AecText => parse_aec_text(raw, &header, common, doc, false)
            .map(|(ents, _)| ArchParsedItem::Entities(ents)),
        AecClassKind::AecMText => {
            parse_aec_text(raw, &header, common, doc, true).map(|(entities, line_spacing)| {
                ArchParsedItem::MTextWithSpacing {
                    entities,
                    line_spacing,
                }
            })
        }
        AecClassKind::MultiLeader => {
            parse_multileader(raw, &header, common, doc).map(ArchParsedItem::Entities)
        }
        AecClassKind::Sheet => {
            crate::aec::sheet::parse_sheet(raw, &header, common, doc).map(ArchParsedItem::Entities)
        }
        AecClassKind::DrawingName => {
            parse_drawing_name(raw, &header, common, doc).map(ArchParsedItem::Entities)
        }
        AecClassKind::Arrow => parse_arrow(raw, &header, common, doc).map(ArchParsedItem::Entities),
        _ => Err(AecError::InvalidPayload("non-architectural class kind")),
    }?;
    validate_arch_parsed_item(&item)?;
    Ok(item)
}

/// Immediately materializes an `ArchParsedItem` without cross-entity topology clipping
/// (used for single-entity standalone expansion).
#[must_use]
pub fn materialize_arch_standalone(item: &ArchParsedItem) -> Vec<CadEntity> {
    match item {
        ArchParsedItem::Entities(ents) => ents.clone(),
        ArchParsedItem::MTextWithSpacing { entities, .. } => entities.clone(),
        ArchParsedItem::Wall(w) => emit_wall_geometry(w, &[]),
        ArchParsedItem::Opening(o) => emit_opening_geometry(o, 200.0, None),
        ArchParsedItem::CornerWindow(cw) => emit_corner_window_geometry(cw, None, None),
        ArchParsedItem::Column(col) => emit_column_geometry(col),
    }
}

fn make_line(common: &CadEntityCommon, p0: [f64; 2], p1: [f64; 2], z: f64) -> CadEntity {
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Line {
            start: [p0[0], p0[1], z],
            end: [p1[0], p1[1], z],
        },
    }
}

fn make_polyline(
    common: &CadEntityCommon,
    verts: Vec<CadPolylineVertex>,
    closed: bool,
    const_width: f64,
    elevation: f64,
) -> CadEntity {
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::LwPolyline {
            closed,
            plinegen: false,
            elevation,
            const_width,
            vertices: verts,
        },
    }
}

fn make_solid_hatch(
    common: &CadEntityCommon,
    verts: Vec<CadPolylineVertex>,
    elevation: f64,
) -> CadEntity {
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Hatch {
            is_solid: true,
            hatch_style: 0,
            elevation,
            pattern_name: "SOLID".to_string(),
            loops: vec![CadHatchLoop {
                closed: true,
                vertices: verts,
            }],
            def_lines: Vec::new(),
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn make_text(
    common: &CadEntityCommon,
    pos: [f64; 2],
    z: f64,
    height: f64,
    rotation_rad: f64,
    width_factor: f64,
    horiz_align: u16,
    vert_align: u16,
    style: String,
    raw_text: String,
) -> CadEntity {
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Text {
            ins_pt: [pos[0], pos[1], z],
            align_pt: pos,
            height: height.max(1.0),
            rotation_rad,
            width_factor: if width_factor > 1.0e-4 {
                width_factor
            } else {
                0.7
            },
            oblique_rad: 0.0,
            horiz_align,
            vert_align,
            style,
            raw_text,
        },
    }
}

fn resolve_style_name(doc: &CadDocument, handle: u64) -> String {
    if handle != 0 {
        if let Some(name) = doc.style_handle_names.get(&handle) {
            return name.clone();
        }
    }
    "Standard".to_string()
}

fn read_le_f64(slice: &[u8], off: usize) -> f64 {
    let bits = u64::from_le_bytes([
        slice[off],
        slice[off + 1],
        slice[off + 2],
        slice[off + 3],
        slice[off + 4],
        slice[off + 5],
        slice[off + 6],
        slice[off + 7],
    ]);
    sanitize_f64_bits(bits)
}

fn read_le_u32(slice: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([slice[off], slice[off + 1], slice[off + 2], slice[off + 3]])
}

fn parse_wall(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    is_curtain: bool,
    has_proxy: bool,
) -> Result<WallDescriptor, AecError> {
    let wall_ver = raw.read_rc()?;
    if wall_ver == 0 || wall_ver > 12 {
        return Err(AecError::UnsupportedVersion(u16::from(wall_ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(wall_ver), 12, &header.stamp)?;

    let (start_pt, end_pt, bulge, wall_flags, left_w, right_w, _height) = match wall_ver {
        7..=9 => {
            let key = raw.read_rc()?;
            let mut buf = raw.read_raw_bytes(84)?;
            for b in &mut buf {
                if wall_ver == 7 {
                    *b = b.rotate_left(4);
                }
                *b ^= key;
            }
            (
                [
                    read_le_f64(&buf, 0),
                    read_le_f64(&buf, 8),
                    read_le_f64(&buf, 16),
                ],
                [
                    read_le_f64(&buf, 24),
                    read_le_f64(&buf, 32),
                    read_le_f64(&buf, 40),
                ],
                read_le_f64(&buf, 48),
                read_le_u32(&buf, 56),
                read_le_f64(&buf, 60),
                read_le_f64(&buf, 68),
                read_le_f64(&buf, 76),
            )
        }
        10 | 11 => {
            let key = raw.read_rc()?.rotate_left(4);
            let len = if wall_ver == 10 { 84 } else { 88 };
            let mut buf = raw.read_raw_bytes(len)?;
            for b in &mut buf {
                *b = (*b ^ key).rotate_left(4);
            }
            // Swapped order: [end_pt (24B), start_pt (24B), bulge (8B), wall_flags (4B), height (8B), right_w (8B), left_w (8B)]
            (
                [
                    read_le_f64(&buf, 24),
                    read_le_f64(&buf, 32),
                    read_le_f64(&buf, 40),
                ],
                [
                    read_le_f64(&buf, 0),
                    read_le_f64(&buf, 8),
                    read_le_f64(&buf, 16),
                ],
                read_le_f64(&buf, 48),
                read_le_u32(&buf, 56),
                read_le_f64(&buf, 76),
                read_le_f64(&buf, 68),
                read_le_f64(&buf, 60),
            )
        }
        _ => {
            let sp = cur.read_point3d(raw)?;
            let ep = cur.read_point3d(raw)?;
            let bg = cur.read_f64(raw)?;
            let wf = cur.read_u32(raw)?;
            let lw = cur.read_f64(raw)?;
            let rw = cur.read_f64(raw)?;
            let h = cur.read_f64(raw)?;
            (sp, ep, bg, wf, lw, rw, h)
        }
    };

    for _ in 0..6 {
        let _ = raw.pop_handle();
    }
    let _wall_usage = cur.read_u8(raw)?;
    let custom_loop = if (wall_flags & 0x10) != 0 {
        Some(raw.read_curve_loop_2d()?)
    } else {
        None
    };

    let n_openings = usize::from(cur.read_u16(raw)?);
    if n_openings > MAX_ARRAY_ITEMS {
        return Err(AecError::InvalidCount(n_openings));
    }
    let mut opening_ids = Vec::with_capacity(n_openings);
    for _ in 0..n_openings {
        let h = raw.pop_handle();
        if h != 0 {
            opening_ids.push(h);
        }
    }

    let mat_code = if wall_ver == 1 {
        let _ = raw.pop_handle();
        0
    } else {
        cur.read_u8(raw)?
    };

    let n_nodes = usize::from(cur.read_u8(raw)?);
    for _ in 0..n_nodes {
        let _ = raw.pop_handle();
    }

    let insul_thick = if wall_ver > 2 && raw.remaining_bits() >= 2 {
        cur.read_f64(raw).unwrap_or(0.0)
    } else {
        0.0
    };

    // Consume remaining Wall base fields (`wall_ver > 3..8`) whenever trailing bits exist so
    // CurtainWall's `cw_ver` aligns strictly to the end of the inherited Wall segment.
    let wall_tail_ok = if raw.remaining_bits() >= 2 {
        match consume_wall_tail_v4_to_v9(raw, &cur, wall_ver) {
            Ok(()) => true,
            Err(e) if is_curtain && has_proxy => return Err(e),
            Err(_) => false,
        }
    } else {
        false
    };

    let curtain = if is_curtain {
        if wall_tail_ok && raw.remaining_bits() >= 8 {
            Some(read_curtain_wall_spec(raw, &header.stamp, has_proxy)?)
        } else if has_proxy {
            return Err(AecError::UnexpectedEof);
        } else {
            Some(default_curtain_wall_spec())
        }
    } else {
        None
    };

    validate_aec_pt3(start_pt)?;
    validate_aec_pt3(end_pt)?;
    validate_aec_segment_bulge([start_pt[0], start_pt[1]], [end_pt[0], end_pt[1]], bulge)?;
    validate_aec_dim(left_w)?;
    validate_aec_dim(right_w)?;
    validate_aec_dim(insul_thick)?;
    if let Some(ref lp) = custom_loop {
        validate_curve_loop(lp)?;
    }

    Ok(WallDescriptor {
        handle: common.handle,
        common: common.clone(),
        start_pt,
        end_pt,
        bulge,
        left_w: if left_w.abs() > 1.0e-6 {
            left_w.abs()
        } else {
            100.0
        },
        right_w: if right_w.abs() > 1.0e-6 {
            right_w.abs()
        } else {
            100.0
        },
        mat_code,
        insul_thick: insul_thick.max(0.0),
        custom_loop,
        opening_ids,
        curtain,
    })
}

fn consume_wall_tail_v4_to_v9(
    raw: &mut AecBitStreamReader<'_>,
    cur: &AecCipherCursor,
    wall_ver: u8,
) -> Result<(), AecError> {
    if wall_ver > 3 {
        for _ in 0..4 {
            let _ = cur.read_f64(raw)?;
        }
    }
    if wall_ver > 4 {
        for _ in 0..6 {
            let _ = raw.pop_handle();
        }
    }
    if wall_ver > 5 {
        let n_peers = usize::from(cur.read_u8(raw)?);
        if n_peers > MAX_ARRAY_ITEMS {
            return Err(AecError::InvalidCount(n_peers));
        }
        for _ in 0..n_peers {
            let _ = raw.pop_handle();
        }
        let _flag = cur.read_bool(raw)?;
        let _construct_note = raw.read_string()?;
        let _extra_d = cur.read_f64(raw)?;
    }
    if wall_ver > 8 {
        let _ = raw.pop_handle();
        let _ = raw.pop_handle();
        let n_extra = usize::from(cur.read_u8(raw)?);
        if n_extra > MAX_ARRAY_ITEMS {
            return Err(AecError::InvalidCount(n_extra));
        }
        for _ in 0..n_extra {
            let _ = raw.pop_handle();
        }
    }
    Ok(())
}

fn read_curtain_wall_spec(
    raw: &mut AecBitStreamReader<'_>,
    stamp: &str,
    has_proxy: bool,
) -> Result<CurtainWallSpec, AecError> {
    let parsed = (|| -> Result<CurtainWallSpec, AecError> {
        let cw_ver = raw.read_rc()?;
        if cw_ver > 3 {
            return Ok(default_curtain_wall_spec());
        }
        let cw_cur = AecCipherCursor::for_segment(raw, u16::from(cw_ver), 3, stamp)?;
        let _style = cw_cur.read_u8(raw)?;
        let mullion_w = cw_cur.read_f64(raw)?;
        let mullion_d = cw_cur.read_f64(raw)?;
        let transom_w = cw_cur.read_f64(raw)?;
        let transom_d = cw_cur.read_f64(raw)?;
        let glass_t = cw_cur.read_f64(raw)?;
        let glass_off = cw_cur.read_f64(raw)?;
        let n_vert_div = cw_cur.read_u8(raw)?;
        let _n_horiz_div = cw_cur.read_u8(raw)?;

        let all_sane = [
            mullion_w, mullion_d, transom_w, transom_d, glass_t, glass_off,
        ]
        .iter()
        .all(|&v| v.is_finite() && v.abs() <= MAX_AEC_CURTAIN_DIM);
        if !all_sane {
            return Ok(default_curtain_wall_spec());
        }

        Ok(CurtainWallSpec {
            mullion_w: if mullion_w > 1.0 { mullion_w } else { 60.0 },
            mullion_d: if mullion_d > 1.0 { mullion_d } else { 120.0 },
            glass_t: if glass_t > 1.0 { glass_t } else { 24.0 },
            glass_off,
            n_vert_div,
        })
    })();

    match parsed {
        Ok(spec) => Ok(spec),
        Err(e) if has_proxy => Err(e),
        Err(_) => Ok(default_curtain_wall_spec()),
    }
}

/// Clips a 2D polygon to the longitudinal strip `s0 <= dot(p - origin, t) <= s1`
/// via exact Sutherland-Hodgman half-plane clipping.
fn clip_polygon_to_axis_strip(
    poly: &[[f64; 2]],
    origin: [f64; 2],
    t: [f64; 2],
    s0: f64,
    s1: f64,
) -> Vec<[f64; 2]> {
    let clip_half_plane = |pts: &[[f64; 2]], keep_ge: bool, bound: f64| -> Vec<[f64; 2]> {
        if pts.len() < 3 {
            return Vec::new();
        }
        let proj = |p: [f64; 2]| (p[0] - origin[0]) * t[0] + (p[1] - origin[1]) * t[1];
        let inside = |p: [f64; 2]| {
            let s = proj(p);
            if keep_ge {
                s >= bound - 1.0e-7
            } else {
                s <= bound + 1.0e-7
            }
        };
        let mut out = Vec::with_capacity(pts.len() + 2);
        let Some(&last) = pts.last() else {
            return Vec::new();
        };
        let mut prev = last;
        let mut prev_s = proj(prev);
        let mut prev_in = inside(prev);
        for &curr in pts {
            let curr_s = proj(curr);
            let curr_in = inside(curr);
            if curr_in != prev_in {
                let denom = curr_s - prev_s;
                let alpha = if denom.abs() > 1.0e-12 {
                    ((bound - prev_s) / denom).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                out.push([
                    prev[0] + alpha * (curr[0] - prev[0]),
                    prev[1] + alpha * (curr[1] - prev[1]),
                ]);
            }
            if curr_in {
                out.push(curr);
            }
            prev = curr;
            prev_s = curr_s;
            prev_in = curr_in;
        }
        out
    };

    let after_lo = clip_half_plane(poly, true, s0);
    clip_half_plane(&after_lo, false, s1)
}

/// Emits 2D geometry for a wall after subtracting merged normalized cut intervals `cuts` in `[0.0, L]`.
#[must_use]
pub fn emit_wall_geometry(wall: &WallDescriptor, cuts: &[(f64, f64)]) -> Vec<CadEntity> {
    let mut out = Vec::new();
    let z = wall.start_pt[2];

    let dx = wall.end_pt[0] - wall.start_pt[0];
    let dy = wall.end_pt[1] - wall.start_pt[1];
    let len = dx.hypot(dy);

    if let Some(ref custom_loop) = wall.custom_loop {
        if custom_loop.vertices.len() >= 2 {
            if cuts.is_empty()
                || len <= 1.0e-6
                || !custom_loop.is_closed
                || custom_loop.vertices.len() < 3
            {
                let verts: Vec<CadPolylineVertex> = custom_loop
                    .vertices
                    .iter()
                    .map(|v| CadPolylineVertex {
                        x: v.pt[0],
                        y: v.pt[1],
                        bulge: v.bulge,
                    })
                    .collect();
                out.push(make_polyline(
                    &wall.common,
                    verts.clone(),
                    custom_loop.is_closed,
                    0.0,
                    z,
                ));
                if wall.mat_code == 60 && custom_loop.is_closed && verts.len() >= 3 {
                    out.push(make_solid_hatch(&wall.common, verts, z));
                }
                return out;
            }
            let tx = dx / len;
            let ty = dy / len;
            let poly: Vec<[f64; 2]> = custom_loop.vertices.iter().map(|v| v.pt).collect();
            let mut min_s = 0.0f64;
            let mut max_s = len;
            for &p in &poly {
                let s = (p[0] - wall.start_pt[0]) * tx + (p[1] - wall.start_pt[1]) * ty;
                min_s = min_s.min(s);
                max_s = max_s.max(s);
            }
            for (s0, s1) in subtract_intervals(min_s, max_s, cuts) {
                if s1 - s0 <= 1.0e-4 {
                    continue;
                }
                let clipped = clip_polygon_to_axis_strip(
                    &poly,
                    [wall.start_pt[0], wall.start_pt[1]],
                    [tx, ty],
                    s0,
                    s1,
                );
                if clipped.len() >= 3 {
                    let verts: Vec<CadPolylineVertex> = clipped
                        .into_iter()
                        .map(|p| CadPolylineVertex {
                            x: p[0],
                            y: p[1],
                            bulge: 0.0,
                        })
                        .collect();
                    out.push(make_polyline(&wall.common, verts.clone(), true, 0.0, z));
                    if wall.mat_code == 60 {
                        out.push(make_solid_hatch(&wall.common, verts, z));
                    }
                }
            }
            return out;
        }
    }

    if len <= 1.0e-6 {
        return out;
    }
    let tx = dx / len;
    let ty = dy / len;
    let nx = -ty;
    let ny = tx;

    // Subtract cut intervals from [0.0, len].
    let surviving = subtract_intervals(0.0, len, cuts);
    let lw = wall.left_w;
    let rw = wall.right_w;

    // Exact concentric circular-arc wall geometry when bulge != 0.
    if wall.bulge.abs() > 1.0e-6 {
        let theta = 4.0 * wall.bulge.atan();
        let half_sin = (theta * 0.5).sin();
        if half_sin.abs() > 1.0e-9 {
            let radius = (len * 0.5 / half_sin).abs();
            let sag = len * 0.5 / (theta * 0.5).tan();
            let mid_x = 0.5 * (wall.start_pt[0] + wall.end_pt[0]);
            let mid_y = 0.5 * (wall.start_pt[1] + wall.end_pt[1]);
            // Signed center offset: left normal (+nx, +ny) for CCW (theta > 0), right for CW (theta < 0).
            let cx = mid_x + nx * sag;
            let cy = mid_y + ny * sag;
            let a_start = (wall.start_pt[1] - cy).atan2(wall.start_pt[0] - cx);
            let sign = if theta >= 0.0 { 1.0 } else { -1.0 };
            // Left of tangent is inward for CCW (sign > 0) and outward for CW (sign < 0).
            let r_left = (radius - sign * lw).max(1.0);
            let r_right = (radius + sign * rw).max(1.0);

            for (s0, s1) in surviving {
                if s1 - s0 <= 1.0e-4 {
                    continue;
                }
                let f0 = (s0 / len).clamp(0.0, 1.0);
                let f1 = (s1 / len).clamp(0.0, 1.0);
                let sub_a0 = a_start + theta * f0;
                let sub_a1 = a_start + theta * f1;
                let sub_sweep = sub_a1 - sub_a0;
                let sub_bulge = (sub_sweep * 0.25).tan();

                let (s_a0, c_a0) = sub_a0.sin_cos();
                let (s_a1, c_a1) = sub_a1.sin_cos();
                let l0 = [cx + r_left * c_a0, cy + r_left * s_a0];
                let l1 = [cx + r_left * c_a1, cy + r_left * s_a1];
                let r0 = [cx + r_right * c_a0, cy + r_right * s_a0];
                let r1 = [cx + r_right * c_a1, cy + r_right * s_a1];

                out.push(make_polyline(
                    &wall.common,
                    vec![
                        CadPolylineVertex {
                            x: l0[0],
                            y: l0[1],
                            bulge: sub_bulge,
                        },
                        CadPolylineVertex {
                            x: l1[0],
                            y: l1[1],
                            bulge: 0.0,
                        },
                    ],
                    false,
                    0.0,
                    z,
                ));
                out.push(make_polyline(
                    &wall.common,
                    vec![
                        CadPolylineVertex {
                            x: r0[0],
                            y: r0[1],
                            bulge: sub_bulge,
                        },
                        CadPolylineVertex {
                            x: r1[0],
                            y: r1[1],
                            bulge: 0.0,
                        },
                    ],
                    false,
                    0.0,
                    z,
                ));
                // Radial jamb end-caps
                out.push(make_line(&wall.common, l0, r0, z));
                out.push(make_line(&wall.common, l1, r1, z));

                if wall.mat_code == 60 {
                    // Closed concentric arc loop: l0 --(+sub_bulge)--> l1 --(0)--> r1 --(-sub_bulge)--> r0
                    let loop_verts = vec![
                        CadPolylineVertex {
                            x: l0[0],
                            y: l0[1],
                            bulge: sub_bulge,
                        },
                        CadPolylineVertex {
                            x: l1[0],
                            y: l1[1],
                            bulge: 0.0,
                        },
                        CadPolylineVertex {
                            x: r1[0],
                            y: r1[1],
                            bulge: -sub_bulge,
                        },
                        CadPolylineVertex {
                            x: r0[0],
                            y: r0[1],
                            bulge: 0.0,
                        },
                    ];
                    out.push(make_solid_hatch(&wall.common, loop_verts, z));
                }

                if wall.insul_thick > 1.0e-4 {
                    let r_ins = (radius - sign * (lw + wall.insul_thick)).max(1.0);
                    let i0 = [cx + r_ins * c_a0, cy + r_ins * s_a0];
                    let i1 = [cx + r_ins * c_a1, cy + r_ins * s_a1];
                    out.push(make_polyline(
                        &wall.common,
                        vec![
                            CadPolylineVertex {
                                x: i0[0],
                                y: i0[1],
                                bulge: sub_bulge,
                            },
                            CadPolylineVertex {
                                x: i1[0],
                                y: i1[1],
                                bulge: 0.0,
                            },
                        ],
                        false,
                        0.0,
                        z,
                    ));
                }
            }
            return out;
        }
    }

    for (s0, s1) in surviving {
        if s1 - s0 <= 1.0e-4 {
            continue;
        }
        let p0 = [wall.start_pt[0] + tx * s0, wall.start_pt[1] + ty * s0];
        let p1 = [wall.start_pt[0] + tx * s1, wall.start_pt[1] + ty * s1];

        let l0 = [p0[0] + nx * lw, p0[1] + ny * lw];
        let l1 = [p1[0] + nx * lw, p1[1] + ny * lw];
        let r0 = [p0[0] - nx * rw, p0[1] - ny * rw];
        let r1 = [p1[0] - nx * rw, p1[1] - ny * rw];

        out.push(make_line(&wall.common, l0, l1, z));
        out.push(make_line(&wall.common, r0, r1, z));

        // End-caps (jamb caps at cut boundaries & wall ends).
        out.push(make_line(&wall.common, l0, r0, z));
        out.push(make_line(&wall.common, l1, r1, z));

        // Reinforced concrete solid hatch (mat_code == 60).
        if wall.mat_code == 60 {
            let quad = vec![
                CadPolylineVertex {
                    x: l0[0],
                    y: l0[1],
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: l1[0],
                    y: l1[1],
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: r1[0],
                    y: r1[1],
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: r0[0],
                    y: r0[1],
                    bulge: 0.0,
                },
            ];
            out.push(make_solid_hatch(&wall.common, quad, z));
        }

        // Optional outer insulation line.
        if wall.insul_thick > 1.0e-4 {
            let off = lw + wall.insul_thick;
            let i0 = [p0[0] + nx * off, p0[1] + ny * off];
            let i1 = [p1[0] + nx * off, p1[1] + ny * off];
            out.push(make_line(&wall.common, i0, i1, z));
        }

        // Curtain wall glazing lines and mullions.
        if let Some(cw) = wall.curtain {
            let g_half = (cw.glass_t * 0.5).max(4.0);
            let g_off = cw.glass_off;
            let g0_a = [p0[0] + nx * (g_off + g_half), p0[1] + ny * (g_off + g_half)];
            let g1_a = [p1[0] + nx * (g_off + g_half), p1[1] + ny * (g_off + g_half)];
            let g0_b = [p0[0] + nx * (g_off - g_half), p0[1] + ny * (g_off - g_half)];
            let g1_b = [p1[0] + nx * (g_off - g_half), p1[1] + ny * (g_off - g_half)];
            out.push(make_line(&wall.common, g0_a, g1_a, z));
            out.push(make_line(&wall.common, g0_b, g1_b, z));

            let divs = usize::from(cw.n_vert_div.max(2)).min(128);
            let mw = cw.mullion_w * 0.5;
            let md = cw.mullion_d * 0.5;
            for i in 0..=divs {
                let frac = i as f64 / divs as f64;
                let s = s0 + (s1 - s0) * frac;
                let c = [wall.start_pt[0] + tx * s, wall.start_pt[1] + ty * s];
                let rect = vec![
                    CadPolylineVertex {
                        x: c[0] - tx * mw + nx * md,
                        y: c[1] - ty * mw + ny * md,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: c[0] + tx * mw + nx * md,
                        y: c[1] + ty * mw + ny * md,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: c[0] + tx * mw - nx * md,
                        y: c[1] + ty * mw - ny * md,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: c[0] - tx * mw - nx * md,
                        y: c[1] - ty * mw - ny * md,
                        bulge: 0.0,
                    },
                ];
                out.push(make_polyline(&wall.common, rect, true, 0.0, z));
            }
        }
    }

    out
}

/// Subtracts an unsorted list of `(start, end)` cut intervals from `[min_t, max_t]`.
#[must_use]
pub fn subtract_intervals(min_t: f64, max_t: f64, cuts: &[(f64, f64)]) -> Vec<(f64, f64)> {
    if max_t <= min_t {
        return Vec::new();
    }
    let mut clipped: Vec<(f64, f64)> = cuts
        .iter()
        .filter_map(|&(a, b)| {
            let lo = a.min(b).max(min_t);
            let hi = a.max(b).min(max_t);
            if hi > lo + 1.0e-6 {
                Some((lo, hi))
            } else {
                None
            }
        })
        .collect();
    if clipped.is_empty() {
        return vec![(min_t, max_t)];
    }
    clipped.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));

    // Merge overlapping cuts.
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(clipped.len());
    for (lo, hi) in clipped {
        if let Some(last) = merged.last_mut() {
            if lo <= last.1 + 1.0e-6 {
                last.1 = last.1.max(hi);
                continue;
            }
        }
        merged.push((lo, hi));
    }

    let mut out = Vec::new();
    let mut cur = min_t;
    for (lo, hi) in merged {
        if lo > cur + 1.0e-6 {
            out.push((cur, lo));
        }
        cur = cur.max(hi);
    }
    if max_t > cur + 1.0e-6 {
        out.push((cur, max_t));
    }
    out
}

struct OpeningExt {
    label_h_paper: Option<f64>,
    explicit_label_rot: Option<f64>,
    show_label: bool,
}

fn parse_opening_ext(
    raw: &mut AecBitStreamReader<'_>,
    cur: &AecCipherCursor,
    open_ver: u8,
    open_type: u8,
) -> Option<OpeningExt> {
    if raw.remaining_bits() < 2 {
        return None;
    }
    let open_flags: u16 = if open_ver > 1 {
        cur.read_u16(raw).ok()?
    } else {
        u16::from(cur.read_u8(raw).ok()?)
    };
    if (open_flags & 1) != 0 {
        let _ = cur.read_f64(raw).ok()?;
        let _ = cur.read_f64(raw).ok()?;
    }
    let mut label_h_paper = None;
    if open_type == 4 {
        let _ = cur.read_u8(raw).ok()?;
        let _ = cur.read_f64(raw).ok()?;
        let _ = cur.read_f64(raw).ok()?;
        let _ = cur.read_f64(raw).ok()?;
    } else if open_type <= 1 {
        let h = cur.read_f64(raw).ok()?;
        if h.is_finite() && h > 1.0e-4 && h <= 100.0 {
            label_h_paper = Some(h);
        }
    } else if open_type == 6 {
        let _ = cur.read_f64(raw).ok()?;
    }
    for _ in 0..5 {
        let _ = raw.pop_handle();
    }
    let mut d4 = [0.0f64; 4];
    for slot in &mut d4 {
        *slot = cur.read_f64(raw).ok()?;
    }
    let explicit_label_rot = if d4[3].is_finite() && d4[3].abs() <= TAU + 1.0 {
        Some(d4[3])
    } else {
        None
    };
    let mut show_label = true;
    if raw.remaining_bits() >= 2 {
        if let Ok(n_segs) = cur.read_u16(raw) {
            if usize::from(n_segs) <= MAX_ARRAY_ITEMS {
                let mut segs_ok = true;
                for _ in 0..n_segs {
                    if cur.read_point2d(raw).is_err()
                        || cur.read_point2d(raw).is_err()
                        || cur.read_f64(raw).is_err()
                    {
                        segs_ok = false;
                        break;
                    }
                }
                if segs_ok
                    && open_ver > 2
                    && raw.remaining_bits() >= 2
                    && cur.read_i32(raw).is_ok()
                    && cur.read_u16(raw).is_ok()
                {
                    if let Ok(hide_label) = cur.read_bool(raw) {
                        show_label = !hide_label;
                    }
                }
            }
        }
    }
    Some(OpeningExt {
        label_h_paper,
        explicit_label_rot,
        show_label,
    })
}

fn parse_opening(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<OpeningDescriptor, AecError> {
    let open_ver = raw.read_rc()?;
    if open_ver == 0 || open_ver > 6 {
        return Err(AecError::UnsupportedVersion(u16::from(open_ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(open_ver), 6, &header.stamp)?;
    let center_pt = cur.read_point3d(raw)?;
    let width = cur.read_f64(raw)?;
    let _height = cur.read_f64(raw)?;
    let _sill_h = cur.read_f64(raw)?;
    let rot_or_frame = cur.read_f64(raw)?;
    let swing_mask = cur.read_u8(raw)?;
    let open_type = cur.read_u8(raw)?;
    let raw_leaf_ratio = cur.read_f64(raw)?;
    let label = raw.read_string()?;
    let block2d_id = raw.pop_handle();
    let _block3d_id = raw.pop_handle();
    let dir_vec = cur.read_point3d(raw)?;
    let host_wall_id = raw.pop_handle();

    let block2d_name = if block2d_id != 0 {
        doc.block_handle_names
            .get(&block2d_id)
            .filter(|name| {
                let upper = name.to_ascii_uppercase();
                if name.trim().is_empty()
                    || upper == "*MODEL_SPACE"
                    || upper.starts_with("*PAPER_SPACE")
                {
                    return false;
                }
                let blk = doc.blocks.get(name.as_str()).or_else(|| {
                    doc.blocks
                        .iter()
                        .find(|(k, b)| {
                            k.eq_ignore_ascii_case(name) || b.name.eq_ignore_ascii_case(name)
                        })
                        .map(|(_, b)| b)
                });
                blk.is_some_and(|b| {
                    b.entities
                        .iter()
                        .any(crate::aec::entity_is_drawable_block_content)
                })
            })
            .cloned()
    } else {
        None
    };

    let ext = parse_opening_ext(raw, &cur, open_ver, open_type);

    Ok(OpeningDescriptor {
        handle: common.handle,
        common: common.clone(),
        center_pt,
        width: if width > 1.0e-3 { width } else { 900.0 },
        rot_or_frame: if rot_or_frame.is_finite() {
            rot_or_frame
        } else {
            0.0
        },
        dir_vec,
        swing_mask,
        open_type,
        leaf_ratio: if raw_leaf_ratio.is_finite() {
            raw_leaf_ratio
        } else {
            0.0
        },
        label,
        block2d_name,
        label_h_paper: ext.as_ref().and_then(|e| e.label_h_paper),
        explicit_label_rot: ext.as_ref().and_then(|e| e.explicit_label_rot),
        show_label: ext.as_ref().is_none_or(|e| e.show_label),
        has_ext: ext.is_some() && open_ver >= 2,
        host_wall_id,
        unit_scale: header.paper_scale(),
    })
}

/// Emits 2D opening geometry (jambs, door leaf+arc / window glazing / sliding tracks / bay window + label).
#[must_use]
pub fn emit_opening_geometry(
    op: &OpeningDescriptor,
    wall_thickness: f64,
    wall_dir_override: Option<[f64; 2]>,
) -> Vec<CadEntity> {
    let mut out = Vec::new();
    let z = op.center_pt[2];
    let w = op.width;
    let hw = w * 0.5;
    let ht = (if wall_thickness > 1.0 {
        wall_thickness
    } else {
        200.0
    }) * 0.5;

    let dp_mag = op.dir_vec[0].hypot(op.dir_vec[1]);
    let cp_mag = op.center_pt[0].hypot(op.center_pt[1]);
    let dp_is_dir_vec =
        !op.has_ext && dp_mag > 1.0e-6 && dp_mag <= 100.0 && op.dir_vec[2].abs() <= 1.0e-3;
    let dp_is_origin_unset = !op.has_ext && dp_mag <= 1.0e-6 && cp_mag > 100.0;
    let dp_dx = op.dir_vec[0] - op.center_pt[0];
    let dp_dy = op.dir_vec[1] - op.center_pt[1];
    let dp_dist = dp_dx.hypot(dp_dy);
    let dp_min = if op.has_ext { 0.01 * w } else { 10.0 };
    let dp_max = if op.has_ext {
        25.0 * w.max(800.0)
    } else {
        20_000.0
    };
    let dp_is_anchor =
        !dp_is_dir_vec && !dp_is_origin_unset && dp_dist > dp_min && dp_dist < dp_max;

    let (tx, ty) = if let Some([dx, dy]) = wall_dir_override {
        let l = dx.hypot(dy);
        if l > 1.0e-6 {
            (dx / l, dy / l)
        } else {
            (1.0, 0.0)
        }
    } else if dp_is_dir_vec {
        (op.dir_vec[0] / dp_mag, op.dir_vec[1] / dp_mag)
    } else if op.rot_or_frame.is_finite() && (0.0..=TAU + 0.01).contains(&op.rot_or_frame) {
        let (sa, ca) = op.rot_or_frame.sin_cos();
        (ca, sa)
    } else if dp_dist > 1.0e-6 {
        (dp_dx / dp_dist, dp_dy / dp_dist)
    } else {
        (1.0, 0.0)
    };
    let nx = -ty;
    let ny = tx;
    let cx = op.center_pt[0];
    let cy = op.center_pt[1];

    let pt = |u: f64, v: f64| [cx + tx * u + nx * v, cy + ty * u + ny * v];

    // Jamb lines on left and right sides of the opening.
    out.push(make_line(&op.common, pt(-hw, -ht), pt(-hw, ht), z));
    out.push(make_line(&op.common, pt(hw, -ht), pt(hw, ht), z));

    let dot_t = dp_dx * tx + dp_dy * ty;
    let dot_n = dp_dx * nx + dp_dy * ny;
    let dot_n_thresh = if op.has_ext { 1.0e-3 * w } else { 1.0 };
    let swing_sign = if dp_is_anchor && dot_n.abs() > dot_n_thresh {
        if dot_n >= 0.0 {
            1.0
        } else {
            -1.0
        }
    } else if (op.swing_mask & 1) != 0 {
        -1.0
    } else {
        1.0
    };
    let base_angle = ty.atan2(tx);

    if let Some(ref block_name) = op.block2d_name {
        let hinge_flip = if (op.swing_mask & 2) != 0 { -1.0 } else { 1.0 };
        out.push(CadEntity {
            common: op.common.clone(),
            kind: CadEntityKind::Insert {
                block_name: block_name.clone(),
                ins_pt: [cx, cy, z],
                scale: [w * hinge_flip, swing_sign * w, 1.0],
                rotation_rad: base_angle,
                num_cols: 1,
                num_rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
                attribs: Vec::new(),
            },
        });
    } else {
        match op.open_type {
            // Swing door (0) or unequal double door (7)
            0 | 7 => {
                let is_double = if op.open_type == 7 {
                    true
                } else {
                    op.leaf_ratio.is_finite() && op.leaf_ratio > 0.1 && op.leaf_ratio < 0.9
                };
                if is_double {
                    // Double door leaves
                    let ratio = if op.leaf_ratio.is_finite()
                        && op.leaf_ratio > 0.05
                        && op.leaf_ratio < 0.95
                    {
                        op.leaf_ratio
                    } else {
                        0.5
                    };
                    let w1 = w * ratio;
                    let w2 = w - w1;
                    let hinge1 = pt(-hw, swing_sign * ht);
                    let leaf1_tip = pt(-hw, swing_sign * (ht + w1));
                    out.push(make_line(&op.common, hinge1, leaf1_tip, z));
                    let (a0, a1) = if swing_sign > 0.0 {
                        (base_angle, base_angle + FRAC_PI_2)
                    } else {
                        (base_angle - FRAC_PI_2, base_angle)
                    };
                    out.push(CadEntity {
                        common: op.common.clone(),
                        kind: CadEntityKind::Arc {
                            center: [hinge1[0], hinge1[1], z],
                            radius: w1,
                            start_angle_rad: a0,
                            end_angle_rad: a1,
                        },
                    });

                    let hinge2 = pt(hw, swing_sign * ht);
                    let leaf2_tip = pt(hw, swing_sign * (ht + w2));
                    out.push(make_line(&op.common, hinge2, leaf2_tip, z));
                    let (b0, b1) = if swing_sign > 0.0 {
                        (base_angle + FRAC_PI_2, base_angle + PI)
                    } else {
                        (base_angle - PI, base_angle - FRAC_PI_2)
                    };
                    out.push(CadEntity {
                        common: op.common.clone(),
                        kind: CadEntityKind::Arc {
                            center: [hinge2[0], hinge2[1], z],
                            radius: w2,
                            start_angle_rad: b0,
                            end_angle_rad: b1,
                        },
                    });
                } else {
                    // Single swing door leaf + 90 deg arc
                    let hinge = pt(-hw, swing_sign * ht);
                    let leaf_tip = pt(-hw, swing_sign * (ht + w));
                    out.push(make_line(&op.common, hinge, leaf_tip, z));
                    let (a0, a1) = if swing_sign > 0.0 {
                        (base_angle, base_angle + FRAC_PI_2)
                    } else {
                        (base_angle - FRAC_PI_2, base_angle)
                    };
                    out.push(CadEntity {
                        common: op.common.clone(),
                        kind: CadEntityKind::Arc {
                            center: [hinge[0], hinge[1], z],
                            radius: w,
                            start_angle_rad: a0,
                            end_angle_rad: a1,
                        },
                    });
                }
            }
            // Standard window: sill lines (±W/2) + double glass lines (±W/6)
            1 => {
                let glass_off = ht / 3.0;
                out.push(make_line(&op.common, pt(-hw, ht), pt(hw, ht), z));
                out.push(make_line(&op.common, pt(-hw, -ht), pt(hw, -ht), z));
                out.push(make_line(
                    &op.common,
                    pt(-hw, glass_off),
                    pt(hw, glass_off),
                    z,
                ));
                out.push(make_line(
                    &op.common,
                    pt(-hw, -glass_off),
                    pt(hw, -glass_off),
                    z,
                ));
            }
            // Sliding door/window: staggered 0.55 * width tracks at ±W/8
            2 => {
                let track_off = ht * 0.25;
                let leaf_w = w * 0.55;
                out.push(make_line(
                    &op.common,
                    pt(-hw, track_off),
                    pt(-hw + leaf_w, track_off),
                    z,
                ));
                out.push(make_line(
                    &op.common,
                    pt(hw - leaf_w, -track_off),
                    pt(hw, -track_off),
                    z,
                ));
            }
            // Empty hole: jambs only
            3 => {}
            // Bay window: U-shaped projection + glazing
            4 => {
                let proj = ht * 2.5;
                let outer = vec![
                    CadPolylineVertex {
                        x: pt(-hw, ht)[0],
                        y: pt(-hw, ht)[1],
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: pt(-hw, ht + proj)[0],
                        y: pt(-hw, ht + proj)[1],
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: pt(hw, ht + proj)[0],
                        y: pt(hw, ht + proj)[1],
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: pt(hw, ht)[0],
                        y: pt(hw, ht)[1],
                        bulge: 0.0,
                    },
                ];
                out.push(make_polyline(&op.common, outer, false, 0.0, z));
                out.push(make_line(&op.common, pt(-hw, -ht), pt(hw, -ht), z));
            }
            // Roller shutter / revolving door / other: sill + center line
            _ => {
                out.push(make_line(&op.common, pt(-hw, 0.0), pt(hw, 0.0), z));
                out.push(make_line(&op.common, pt(-hw, ht), pt(hw, ht), z));
                out.push(make_line(&op.common, pt(-hw, -ht), pt(hw, -ht), z));
            }
        }
    }

    if op.show_label && !op.label.trim().is_empty() {
        let text_h = op
            .label_h_paper
            .map(|lh| to_wcs_sym_size(lh, 2.5, op.unit_scale))
            .unwrap_or_else(|| (2.5 * op.unit_scale).max(120.0));
        let (label_pos, rot) = if dp_is_anchor {
            let r = if let Some(exp_rot) = op.explicit_label_rot {
                normalize_upright_angle(exp_rot)
            } else if dot_n.abs() > dot_t.abs() {
                0.0
            } else {
                normalize_upright_angle(base_angle)
            };
            ([op.dir_vec[0], op.dir_vec[1]], r)
        } else {
            (
                pt(0.0, swing_sign * (ht + text_h * 0.8)),
                normalize_upright_angle(base_angle),
            )
        };
        out.push(make_text(
            &op.common,
            label_pos,
            z,
            text_h,
            rot,
            0.7,
            1,
            2,
            "Standard".to_string(),
            op.label.clone(),
        ));
    }

    out
}

fn parse_corner_window(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    is_band: bool,
) -> Result<CornerWindowDescriptor, AecError> {
    let ver = raw.read_rc()?;
    if ver == 0 || ver > 5 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 5, &header.stamp)?;
    let _flags = cur.read_u32(raw)?;
    let corner_pt = cur.read_point3d(raw)?;
    let wall1_id = raw.pop_handle();
    let wall2_id = raw.pop_handle();
    let len1 = cur.read_f64(raw)?;
    let len2 = cur.read_f64(raw)?;
    for _ in 0..7 {
        let _ = cur.read_f64(raw)?;
    }
    let label = raw.read_string()?;
    let label_pt = cur.read_point2d(raw)?;

    if is_band && raw.remaining_bits() >= 8 {
        let band_ver = raw.read_rc()?;
        if band_ver <= 1 {
            let bcur = AecCipherCursor::for_segment(raw, u16::from(band_ver), 1, &header.stamp)?;
            let n_walls = usize::from(bcur.read_u8(raw)?);
            for _ in 0..n_walls {
                let _ = raw.pop_handle();
            }
            if raw.remaining_bits() >= 12 {
                let _ = bcur.read_point3d(raw);
                let _ = bcur.read_point3d(raw);
                let _ = raw.read_curve_loop_2d();
                let _ = raw.read_curve_loop_2d();
            }
        }
    }

    Ok(CornerWindowDescriptor {
        handle: common.handle,
        common: common.clone(),
        corner_pt,
        wall1_id,
        wall2_id,
        len1: if len1 > 1.0 { len1 } else { 1200.0 },
        len2: if len2 > 1.0 { len2 } else { 1200.0 },
        label,
        label_pt,
        unit_scale: header.paper_scale(),
    })
}

/// Emits L-mitered corner window sill, double glazing polylines, and corner mullion square.
#[must_use]
pub fn emit_corner_window_geometry(
    cw: &CornerWindowDescriptor,
    dir1: Option<([f64; 2], f64)>,
    dir2: Option<([f64; 2], f64)>,
) -> Vec<CadEntity> {
    let mut out = Vec::new();
    let z = cw.corner_pt[2];
    let c = [cw.corner_pt[0], cw.corner_pt[1]];

    let (d1, t1) = dir1.unwrap_or(([1.0, 0.0], 200.0));
    let (d2, t2) = dir2.unwrap_or(([0.0, 1.0], 200.0));
    let ht = (t1.max(t2) * 0.5).max(50.0);

    let p1 = [c[0] + d1[0] * cw.len1, c[1] + d1[1] * cw.len1];
    let p2 = [c[0] + d2[0] * cw.len2, c[1] + d2[1] * cw.len2];

    // Emit sill & double glazing lines along both legs.
    for (p_end, d) in [(p1, d1), (p2, d2)] {
        let n = [-d[1], d[0]];
        for off in [ht, -ht, ht / 3.0, -ht / 3.0] {
            let a = [c[0] + n[0] * off, c[1] + n[1] * off];
            let b = [p_end[0] + n[0] * off, p_end[1] + n[1] * off];
            out.push(make_line(&cw.common, a, b, z));
        }
        // End jamb cap
        out.push(make_line(
            &cw.common,
            [p_end[0] + n[0] * ht, p_end[1] + n[1] * ht],
            [p_end[0] - n[0] * ht, p_end[1] - n[1] * ht],
            z,
        ));
    }

    // Corner mullion square
    let m = ht * 0.5;
    let mullion = vec![
        CadPolylineVertex {
            x: c[0] - m,
            y: c[1] - m,
            bulge: 0.0,
        },
        CadPolylineVertex {
            x: c[0] + m,
            y: c[1] - m,
            bulge: 0.0,
        },
        CadPolylineVertex {
            x: c[0] + m,
            y: c[1] + m,
            bulge: 0.0,
        },
        CadPolylineVertex {
            x: c[0] - m,
            y: c[1] + m,
            bulge: 0.0,
        },
    ];
    out.push(make_polyline(&cw.common, mullion, true, 0.0, z));

    if !cw.label.trim().is_empty() {
        let text_h = (2.5 * cw.unit_scale).max(120.0);
        out.push(make_text(
            &cw.common,
            cw.label_pt,
            z,
            text_h,
            0.0,
            0.7,
            1,
            2,
            "Standard".to_string(),
            cw.label.clone(),
        ));
    }

    out
}

fn parse_column(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<ColumnDescriptor, AecError> {
    let col_ver = raw.read_rc()?;
    if col_ver == 0 || col_ver > 9 {
        return Err(AecError::UnsupportedVersion(u16::from(col_ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(col_ver), 7, &header.stamp)?;
    let ins_pt = cur.read_point3d(raw)?;
    let loop_2d = raw.read_curve_loop_2d()?;
    let _col_h = cur.read_f64(raw)?;
    let _shape_type = cur.read_u8(raw)?;
    let n_walls = usize::from(cur.read_u8(raw)?);
    let mut wall_ids = Vec::with_capacity(n_walls);
    for _ in 0..n_walls {
        let h = raw.pop_handle();
        if h != 0 {
            wall_ids.push(h);
        }
    }
    let mat_code = if col_ver > 1 { cur.read_u8(raw)? } else { 60 };

    Ok(ColumnDescriptor {
        handle: common.handle,
        common: common.clone(),
        ins_pt,
        loop_2d,
        wall_ids,
        mat_code,
    })
}

/// Emits closed column boundary polyline + solid concrete hatch.
#[must_use]
pub fn emit_column_geometry(col: &ColumnDescriptor) -> Vec<CadEntity> {
    let mut out = Vec::new();
    let z = col.ins_pt[2];
    if col.loop_2d.vertices.len() < 2 {
        return out;
    }
    let verts: Vec<CadPolylineVertex> = col
        .loop_2d
        .vertices
        .iter()
        .map(|v| CadPolylineVertex {
            x: v.pt[0],
            y: v.pt[1],
            bulge: v.bulge,
        })
        .collect();
    out.push(make_polyline(&col.common, verts.clone(), true, 0.0, z));
    if (col.mat_code == 60 || col.mat_code == 0) && verts.len() >= 3 {
        out.push(make_solid_hatch(&col.common, verts, z));
    }
    out
}

fn parse_slab(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let slab_ver = raw.read_rc()?;
    if slab_ver == 0 || slab_ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(slab_ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(slab_ver), 3, &header.stamp)?;
    let _thick = cur.read_f64(raw)?;
    let edge_vis_mask = cur.read_u32(raw)?;
    let elev_off = cur.read_f64(raw)?;
    let outer_loop = raw.read_curve_loop_2d()?;
    let n_holes = usize::from(cur.read_u16(raw)?);
    if n_holes > MAX_ARRAY_ITEMS {
        return Err(AecError::InvalidCount(n_holes));
    }

    let z = header.base_elev + elev_off;
    let mut out = Vec::new();
    let n_outer = outer_loop.vertices.len();
    if n_outer >= 2 {
        if edge_vis_mask == 0 {
            let verts = outer_loop
                .vertices
                .iter()
                .map(|v| CadPolylineVertex {
                    x: v.pt[0],
                    y: v.pt[1],
                    bulge: v.bulge,
                })
                .collect();
            out.push(make_polyline(common, verts, outer_loop.is_closed, 0.0, z));
        } else {
            let edge_count = if outer_loop.is_closed {
                n_outer
            } else {
                n_outer - 1
            };
            for i in 0..edge_count {
                let visible = if i < 32 {
                    ((edge_vis_mask >> i) & 1) != 0
                } else {
                    true
                };
                if !visible {
                    continue;
                }
                let a = outer_loop.vertices[i];
                let b = outer_loop.vertices[(i + 1) % n_outer];
                if a.bulge.abs() > 1.0e-6 {
                    out.push(make_polyline(
                        common,
                        vec![
                            CadPolylineVertex {
                                x: a.pt[0],
                                y: a.pt[1],
                                bulge: a.bulge,
                            },
                            CadPolylineVertex {
                                x: b.pt[0],
                                y: b.pt[1],
                                bulge: 0.0,
                            },
                        ],
                        false,
                        0.0,
                        z,
                    ));
                } else {
                    out.push(make_line(common, a.pt, b.pt, z));
                }
            }
        }
    }

    for _ in 0..n_holes {
        let hole = raw.read_curve_loop_2d()?;
        if hole.vertices.len() >= 2 {
            let verts = hole
                .vertices
                .iter()
                .map(|v| CadPolylineVertex {
                    x: v.pt[0],
                    y: v.pt[1],
                    bulge: v.bulge,
                })
                .collect();
            out.push(make_polyline(common, verts, hole.is_closed, 0.0, z));
        }
    }
    Ok(out)
}

fn parse_axis_label(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<Vec<CadEntity>, AecError> {
    let axis_ver = raw.read_rc()?;
    if axis_ver == 0 || axis_ver > 7 {
        return Err(AecError::UnsupportedVersion(u16::from(axis_ver)));
    }
    // CRITICAL: read raw unencrypted `set_flags` BEFORE initializing cipher cursor!
    let _set_flags = if axis_ver < 3 {
        u16::from(raw.read_rc()?)
    } else {
        raw.read_bs()?
    };
    let cur = AecCipherCursor::for_segment(raw, u16::from(axis_ver), 7, &header.stamp)?;

    let text_style_id = raw.pop_handle();
    let pt_start = cur.read_point2d(raw)?;
    let pt_end = cur.read_point2d(raw)?;
    let _bulge = cur.read_f64(raw)?;
    let n_items = usize::from(if axis_ver < 6 {
        u16::from(cur.read_u8(raw)?)
    } else {
        cur.read_u16(raw)?
    });
    if n_items > MAX_ARRAY_ITEMS {
        return Err(AecError::InvalidCount(n_items));
    }

    struct AxisItem {
        label: String,
        dist: f64,
        jog1: f64,
        ext1: f64,
    }

    let mut items = Vec::with_capacity(n_items);
    for _ in 0..n_items {
        let item_flags = if axis_ver < 3 {
            u16::from(cur.read_u8(raw)?)
        } else {
            cur.read_u16(raw)?
        };
        let label = raw.read_string()?;
        let dist = cur.read_f64(raw)?;
        let jog1 = if axis_ver >= 3 && (item_flags & 0x80) != 0 {
            cur.read_f64(raw)?
        } else {
            0.0
        };
        let _jog2 = if axis_ver >= 3 && (item_flags & 0x100) != 0 {
            cur.read_f64(raw)?
        } else {
            0.0
        };
        let ext1 = if axis_ver >= 5 && (item_flags & 0x400) != 0 {
            cur.read_f64(raw)?
        } else {
            0.0
        };
        let _ext2 = if axis_ver >= 5 && (item_flags & 0x800) != 0 {
            cur.read_f64(raw)?
        } else {
            0.0
        };
        items.push(AxisItem {
            label,
            dist,
            jog1,
            ext1,
        });
    }

    let bubble_r = cur.read_f64(raw)?;
    let lead_ext1 = cur.read_f64(raw)?;
    let _lead_ext2 = if axis_ver > 2 {
        cur.read_f64(raw)?
    } else {
        lead_ext1
    };
    let text_h = cur.read_f64(raw)?;

    let s = header.paper_scale();
    let r = if bubble_r > 1.0e-4 {
        bubble_r * s
    } else {
        4.0 * s
    };
    let th = if text_h > 1.0e-4 { text_h * s } else { 3.5 * s };
    let base_lead = if lead_ext1.abs() > 1.0e-4 {
        lead_ext1 * s
    } else {
        6.0 * s
    };
    let style = resolve_style_name(doc, text_style_id);
    let z = header.base_elev;

    let dx = pt_end[0] - pt_start[0];
    let dy = pt_end[1] - pt_start[1];
    let len = dx.hypot(dy);
    let (tx, ty) = if len > 1.0e-6 {
        (dx / len, dy / len)
    } else {
        (1.0, 0.0)
    };
    let nx = -ty;
    let ny = tx;

    let mut out = Vec::new();
    for item in items {
        let base = [pt_start[0] + tx * item.dist, pt_start[1] + ty * item.dist];
        let lead = base_lead + item.ext1 * s;
        let center = if item.jog1.abs() > 1.0e-4 {
            let jog_d = item.jog1 * s;
            let p_knee1 = [base[0] + nx * (lead * 0.4), base[1] + ny * (lead * 0.4)];
            let p_knee2 = [
                p_knee1[0] + tx * jog_d + nx * jog_d.abs(),
                p_knee1[1] + ty * jog_d + ny * jog_d.abs(),
            ];
            let p_rim = [
                p_knee2[0] + nx * (lead * 0.6),
                p_knee2[1] + ny * (lead * 0.6),
            ];
            out.push(make_line(common, base, p_knee1, z));
            out.push(make_line(common, p_knee1, p_knee2, z));
            out.push(make_line(common, p_knee2, p_rim, z));
            [p_rim[0] + nx * r, p_rim[1] + ny * r]
        } else {
            let p_rim = [base[0] + nx * lead, base[1] + ny * lead];
            out.push(make_line(common, base, p_rim, z));
            [p_rim[0] + nx * r, p_rim[1] + ny * r]
        };

        out.push(CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Circle {
                center: [center[0], center[1], z],
                radius: r,
            },
        });

        if let Some((num, den)) = item.label.split_once('/') {
            // Fractional axis label: horizontal diameter divider + upper/lower text
            out.push(make_line(
                common,
                [center[0] - r, center[1]],
                [center[0] + r, center[1]],
                z,
            ));
            out.push(make_text(
                common,
                [center[0], center[1] + r * 0.45],
                z,
                th * 0.65,
                0.0,
                0.7,
                1,
                2,
                style.clone(),
                num.trim().to_string(),
            ));
            out.push(make_text(
                common,
                [center[0], center[1] - r * 0.45],
                z,
                th * 0.65,
                0.0,
                0.7,
                1,
                2,
                style.clone(),
                den.trim().to_string(),
            ));
        } else if !item.label.trim().is_empty() {
            out.push(make_text(
                common,
                center,
                z,
                th,
                0.0,
                0.7,
                1,
                2,
                style.clone(),
                item.label,
            ));
        }
    }

    Ok(out)
}

fn parse_dimension(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    is_dim2: bool,
) -> Result<Vec<CadEntity>, AecError> {
    let dim_ver = raw.read_rc()?;
    let max_ver = if is_dim2 { 2 } else { 4 };
    if dim_ver == 0 || dim_ver > max_ver {
        return Err(AecError::UnsupportedVersion(u16::from(dim_ver)));
    }
    let cur =
        AecCipherCursor::for_segment(raw, u16::from(dim_ver), u16::from(max_ver), &header.stamp)?;

    let base_pt = cur.read_point3d(raw)?;
    let raw_angle = cur.read_f64(raw)?;
    let dim_line_dist = cur.read_f64(raw)?;
    if !is_dim2 && dim_ver < 2 {
        let _ = cur.read_f64(raw)?;
    }
    let _dim_style_id = raw.pop_handle();
    let n_intervals = usize::from(cur.read_u16(raw)?);
    if n_intervals > MAX_ARRAY_ITEMS {
        return Err(AecError::InvalidCount(n_intervals));
    }
    let mut intervals = Vec::with_capacity(n_intervals);
    for _ in 0..n_intervals {
        intervals.push(cur.read_f64(raw)?);
    }
    let dim_flags = if raw.remaining_bits() >= 2 {
        cur.read_u16(raw)?
    } else {
        0
    };

    let mut offsets: std::collections::HashMap<usize, [f64; 2]> = std::collections::HashMap::new();
    if (dim_flags & 2) != 0 && raw.remaining_bits() >= 2 {
        let m = usize::from(cur.read_u16(raw)?);
        if m > MAX_ARRAY_ITEMS {
            return Err(AecError::InvalidCount(m));
        }
        for _ in 0..m {
            if raw.remaining_bits() < 2 {
                break;
            }
            let idx = usize::from(cur.read_u16(raw)?);
            let pt = cur.read_point2d(raw)?;
            offsets.insert(idx, pt);
        }
    }

    let mut overrides: std::collections::HashMap<usize, String> = std::collections::HashMap::new();
    if (dim_flags & 4) != 0 && (is_dim2 || dim_ver > 1) && raw.remaining_bits() >= 2 {
        let k = usize::from(cur.read_u16(raw)?);
        if k > MAX_ARRAY_ITEMS {
            return Err(AecError::InvalidCount(k));
        }
        for _ in 0..k {
            if raw.remaining_bits() < 2 {
                break;
            }
            let idx = usize::from(cur.read_u16(raw)?);
            let txt = raw.read_string()?;
            overrides.insert(idx, txt);
        }
    }

    let s = header.paper_scale();
    let z = base_pt[2];
    let dim_angle = if raw_angle.is_finite() {
        raw_angle.rem_euclid(TAU)
    } else {
        0.0
    };
    let world_dim_offset = if dim_line_dist.is_finite() {
        dim_line_dist * s
    } else {
        6.0 * s
    };
    let (sa, ca) = dim_angle.sin_cos();
    let tx = ca;
    let ty = sa;
    let nx = -sa;
    let ny = ca;
    let total_len: f64 = intervals.iter().sum();

    let dim_origin = [
        base_pt[0] + nx * world_dim_offset,
        base_pt[1] + ny * world_dim_offset,
    ];
    let dim_end = [
        dim_origin[0] + tx * total_len,
        dim_origin[1] + ty * total_len,
    ];

    let dimasz = 2.0 * s;
    let dist_sign = if world_dim_offset < 0.0 { -1.0 } else { 1.0 };

    let mut out = Vec::new();
    if total_len.abs() > 1.0e-6 {
        // Continuous dimension line with architectural end overhang
        out.push(make_line(
            common,
            [dim_origin[0] - tx * dimasz, dim_origin[1] - ty * dimasz],
            [dim_end[0] + tx * dimasz, dim_end[1] + ty * dimasz],
            z,
        ));
    }

    let tick_half = dimasz * std::f64::consts::FRAC_1_SQRT_2;
    let tick_w = 0.33 * dimasz;
    let tick_angle = dim_angle + FRAC_PI_4;
    let (ts, tc) = tick_angle.sin_cos();
    let text_h = 2.5 * s;

    let mut rot = dim_angle;
    if rot > FRAC_PI_2 && rot <= PI + FRAC_PI_2 {
        rot -= PI;
    } else if rot > PI + FRAC_PI_2 {
        rot -= TAU;
    }
    let (v_up_s, v_up_c) = rot.sin_cos();
    let v_up_x = -v_up_s;
    let v_up_y = v_up_c;

    let mut acc = 0.0;
    for i in 0..=intervals.len() {
        let wp0 = [base_pt[0] + tx * acc, base_pt[1] + ty * acc];
        let wp1 = [
            dim_origin[0] + tx * acc + nx * (dist_sign * dimasz),
            dim_origin[1] + ty * acc + ny * (dist_sign * dimasz),
        ];
        // Witness line
        out.push(make_line(common, wp0, wp1, z));

        // 45 deg architectural tick
        let tp = [dim_origin[0] + tx * acc, dim_origin[1] + ty * acc];
        out.push(make_polyline(
            common,
            vec![
                CadPolylineVertex {
                    x: tp[0] - tc * tick_half,
                    y: tp[1] - ts * tick_half,
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: tp[0] + tc * tick_half,
                    y: tp[1] + ts * tick_half,
                    bulge: 0.0,
                },
            ],
            false,
            tick_w,
            z,
        ));

        if i < intervals.len() {
            let iv = intervals[i];
            let mid = acc + iv * 0.5;
            let text_pos = offsets.get(&i).copied().unwrap_or([
                dim_origin[0] + tx * mid + v_up_x * (text_h * 0.7),
                dim_origin[1] + ty * mid + v_up_y * (text_h * 0.7),
            ]);
            let default_num = format!("{}", iv.abs().round() as i64);
            let label = overrides
                .get(&i)
                .filter(|ov| !ov.is_empty())
                .map(|ov| {
                    if ov.contains("<>") {
                        ov.replace("<>", &default_num)
                    } else {
                        ov.clone()
                    }
                })
                .unwrap_or(default_num);
            out.push(make_text(
                common,
                text_pos,
                z,
                text_h,
                rot,
                0.7,
                1,
                2,
                "Standard".to_string(),
                label,
            ));
            acc += iv;
        }
    }

    Ok(out)
}

/// Converts a symbol annotation size from paper mm or world units into WCS mm,
/// preventing double-scaling when the field is already stored in world units.
fn to_wcs_sym_size(raw_h: f64, default_paper_mm: f64, s: f64) -> f64 {
    if !raw_h.is_finite() || raw_h <= 1.0e-4 {
        default_paper_mm * s
    } else if raw_h <= 25.0 {
        raw_h * s
    } else if raw_h <= 50.0 * s {
        raw_h
    } else {
        default_paper_mm * s
    }
}

/// Replaces dual-elevation `"&="` separators and numeric-bounded `'&'` separators
/// with spaces while preserving literal `'&'` in descriptive text overrides.
fn format_elevation_override(raw: &str) -> String {
    let decoded = decode_cad_unicode_escapes(raw).replace("&=", " ");
    if !decoded.contains('&') {
        return decoded;
    }
    let chars: Vec<char> = decoded.chars().collect();
    let mut out = String::with_capacity(decoded.len());
    for (i, &ch) in chars.iter().enumerate() {
        if ch == '&' {
            let prev_ok = i > 0 && chars[i - 1].is_ascii_digit();
            let next_ok = i + 1 < chars.len()
                && (chars[i + 1].is_ascii_digit()
                    || matches!(chars[i + 1], '+' | '-' | '\u{00B1}'));
            if prev_ok && next_ok {
                out.push(' ');
                continue;
            }
        }
        out.push(ch);
    }
    out
}

fn parse_elevation(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<Vec<CadEntity>, AecError> {
    let symb = AecSymbWithTextHeader::read(raw, &header.stamp)?;
    let elev_ver = raw.read_rc()?;
    if elev_ver == 0 || elev_ver > 5 {
        return Err(AecError::UnsupportedVersion(u16::from(elev_ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(elev_ver), 5, &header.stamp)?;
    let flags = cur.read_u8(raw)?;
    let base_pt = cur.read_point2d(raw)?;
    let override_str = raw.read_string()?;
    let elev_val = cur.read_f64(raw)?;
    let _unit_factor = if elev_ver > 1 && raw.remaining_bits() >= 2 {
        cur.read_f64(raw).unwrap_or(1000.0)
    } else {
        1000.0
    };
    let leader_len = if (flags & 4) != 0 && raw.remaining_bits() >= 2 {
        cur.read_f64(raw)?
    } else {
        12.0
    };
    let rot_angle = if (flags & 8) != 0 && raw.remaining_bits() >= 2 {
        let r = cur.read_f64(raw)?;
        if r.is_finite() {
            r
        } else {
            0.0
        }
    } else {
        0.0
    };

    let s = header.paper_scale();
    let text_h = to_wcs_sym_size(symb.text_height, 3.5, s);
    let h = (text_h * 0.86).clamp(1.2 * s, 12.0 * s);
    let shelf = if !leader_len.is_finite() || leader_len.abs() <= 1.0e-4 {
        12.0 * s
    } else if leader_len.abs() <= 200.0 {
        leader_len * s
    } else {
        leader_len
    };
    let style = resolve_style_name(doc, symb.text_style_id);
    let z = header.base_elev;

    let label = if !override_str.trim().is_empty() {
        format_elevation_override(&override_str)
    } else if elev_val.abs() < 5.0e-4 {
        "±0.000".to_string()
    } else {
        format!("{elev_val:.3}")
    };

    let (sr, cr) = rot_angle.sin_cos();
    let xform = |lx: f64, ly: f64| {
        [
            base_pt[0] + lx * cr - ly * sr,
            base_pt[1] + lx * sr + ly * cr,
        ]
    };

    let mut line_common = common.clone();
    line_common.linetype = "Continuous".to_string();

    let mut out = Vec::new();
    let plan_style = (flags & 0x10) != 0;
    if plan_style {
        // Planar target circle + crosshairs + label
        let r = h * 0.6;
        out.push(CadEntity {
            common: line_common.clone(),
            kind: CadEntityKind::Circle {
                center: [base_pt[0], base_pt[1], z],
                radius: r,
            },
        });
        out.push(make_line(
            &line_common,
            xform(-r * 1.4, 0.0),
            xform(r * 1.4, 0.0),
            z,
        ));
        out.push(make_line(
            &line_common,
            xform(0.0, -r * 1.4),
            xform(0.0, r * 1.4),
            z,
        ));
        out.push(make_text(
            common,
            xform(r * 1.6, 0.0),
            z,
            text_h,
            rot_angle,
            symb.width_factor,
            0,
            2,
            style,
            label,
        ));
    } else {
        // 45 deg right-isosceles triangle + horizontal shelf
        let left_top = xform(-h, h);
        let right_top = xform(h, h);
        let shelf_end = xform(h + shelf, h);
        out.push(make_line(&line_common, base_pt, left_top, z));
        out.push(make_line(&line_common, base_pt, right_top, z));
        out.push(make_line(&line_common, left_top, shelf_end, z));
        out.push(make_text(
            common,
            xform(h + shelf * 0.15, h + text_h * 0.25),
            z,
            text_h,
            rot_angle,
            symb.width_factor,
            0,
            0,
            style,
            label,
        ));
    }
    Ok(out)
}

fn parse_drawing_index(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<Vec<CadEntity>, AecError> {
    let symb = AecSymbWithTextHeader::read(raw, &header.stamp)?;
    let ver = raw.read_rc()?;
    if ver == 0 || ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 3, &header.stamp)?;
    let center_pt = cur.read_point2d(raw)?;
    let bubble_dia = cur.read_f64(raw)?;
    let rot = cur.read_f64(raw)?;
    let top_num = raw.read_string()?;
    let bot_sheet = raw.read_string()?;
    if ver >= 2 && raw.remaining_bits() >= 2 {
        let _scale_str = raw.read_string();
    }

    let s = header.paper_scale();
    let r = (if bubble_dia > 1.0e-4 {
        bubble_dia
    } else {
        10.0
    }) * 0.5
        * s;
    let th = symb.text_height * s;
    let style = resolve_style_name(doc, symb.text_style_id);
    let z = header.base_elev;
    let (sr, cr) = rot.sin_cos();

    let mut out = vec![
        CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Circle {
                center: [center_pt[0], center_pt[1], z],
                radius: r,
            },
        },
        make_line(
            common,
            [center_pt[0] - cr * r, center_pt[1] - sr * r],
            [center_pt[0] + cr * r, center_pt[1] + sr * r],
            z,
        ),
    ];

    if !top_num.trim().is_empty() {
        out.push(make_text(
            common,
            [center_pt[0] - sr * r * 0.45, center_pt[1] + cr * r * 0.45],
            z,
            th * 0.8,
            rot,
            symb.width_factor,
            1,
            2,
            style.clone(),
            top_num,
        ));
    }
    if !bot_sheet.trim().is_empty() {
        out.push(make_text(
            common,
            [center_pt[0] + sr * r * 0.45, center_pt[1] - cr * r * 0.45],
            z,
            th * 0.8,
            rot,
            symb.width_factor,
            1,
            2,
            style,
            bot_sheet,
        ));
    }
    Ok(out)
}

fn parse_cut_rupture(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let ver = raw.read_rc()?;
    if ver == 0 || ver > 2 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 2, &header.stamp)?;
    let loop_2d = raw.read_curve_loop_2d()?;
    let cut_mode = cur.read_u8(raw)?;
    let n = loop_2d.vertices.len();
    let edge_count = if loop_2d.is_closed {
        n
    } else {
        n.saturating_sub(1)
    };
    let mut edge_vis = Vec::with_capacity(edge_count);
    for _ in 0..edge_count {
        if raw.remaining_bits() >= 1 {
            edge_vis.push(cur.read_bool(raw).unwrap_or(true));
        } else {
            edge_vis.push(true);
        }
    }

    let z = header.base_elev;
    let mut out = Vec::new();
    if cut_mode != 0 && loop_2d.is_closed && n >= 3 {
        out.push(CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Wipeout {
                boundary: loop_2d.vertices.iter().map(|v| v.pt).collect(),
                elevation: z,
            },
        });
    }

    let zig_size = 2.0 * header.paper_scale();
    for (i, &vis) in edge_vis.iter().enumerate() {
        if !vis || n < 2 {
            continue;
        }
        let a = loop_2d.vertices[i].pt;
        let b = loop_2d.vertices[(i + 1) % n].pt;
        if cut_mode == 2 {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let l = dx.hypot(dy);
            if l > 1.0e-4 {
                let tx = dx / l;
                let ty = dy / l;
                let nx = -ty;
                let ny = tx;
                let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
                let z_len = (l * 0.08).min(zig_size);
                let p1 = [mid[0] - tx * z_len, mid[1] - ty * z_len];
                let p2 = [
                    mid[0] - tx * (z_len * 0.3) + nx * z_len,
                    mid[1] - ty * (z_len * 0.3) + ny * z_len,
                ];
                let p3 = [
                    mid[0] + tx * (z_len * 0.3) - nx * z_len,
                    mid[1] + ty * (z_len * 0.3) - ny * z_len,
                ];
                let p4 = [mid[0] + tx * z_len, mid[1] + ty * z_len];
                let verts = [a, p1, p2, p3, p4, b]
                    .into_iter()
                    .map(|p| CadPolylineVertex {
                        x: p[0],
                        y: p[1],
                        bulge: 0.0,
                    })
                    .collect();
                out.push(make_polyline(common, verts, false, 0.0, z));
                continue;
            }
        }
        out.push(make_line(common, a, b, z));
    }

    Ok(out)
}

fn parse_rupture(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let ver = raw.read_rc()?;
    if ver == 0 || ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    if ver == 1 {
        // Legacy v1 rupture curve-loop layout
        let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 2, &header.stamp)?;
        let loop_2d = raw.read_curve_loop_2d()?;
        let cut_mode = cur.read_u8(raw)?;
        let n = loop_2d.vertices.len();
        let edge_count = if loop_2d.is_closed {
            n
        } else {
            n.saturating_sub(1)
        };
        let mut edge_vis = Vec::with_capacity(edge_count);
        for _ in 0..edge_count {
            if raw.remaining_bits() >= 1 {
                edge_vis.push(cur.read_bool(raw).unwrap_or(true));
            } else {
                edge_vis.push(true);
            }
        }
        let z = header.base_elev;
        let zig_size = 2.0 * header.paper_scale();
        let mut out = Vec::new();
        for (i, &vis) in edge_vis.iter().enumerate() {
            if !vis || n < 2 {
                continue;
            }
            let a = loop_2d.vertices[i].pt;
            let b = loop_2d.vertices[(i + 1) % n].pt;
            emit_break_segment(common, a, b, z, cut_mode, zig_size, &mut out);
        }
        return Ok(out);
    }

    // Standard v2..=3 rupture symbol: p1 (2D), p2 (2D), cut_mode (u8)
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 2, &header.stamp)?;
    let p1 = cur.read_point2d(raw)?;
    let p2 = cur.read_point2d(raw)?;
    validate_aec_pt2(p1)?;
    validate_aec_pt2(p2)?;
    let cut_mode = if raw.remaining_bits() >= 2 {
        cur.read_u8(raw).unwrap_or(2)
    } else {
        2
    };
    let z = header.base_elev;
    let zig_size = 2.0 * header.paper_scale();
    let mut out = Vec::new();
    emit_break_segment(common, p1, p2, z, cut_mode, zig_size, &mut out);
    Ok(out)
}

fn emit_break_segment(
    common: &CadEntityCommon,
    a: [f64; 2],
    b: [f64; 2],
    z: f64,
    cut_mode: u8,
    zig_size: f64,
    out: &mut Vec<CadEntity>,
) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let l = dx.hypot(dy);
    if l <= 1.0e-4 {
        return;
    }
    if cut_mode == 2 {
        let tx = dx / l;
        let ty = dy / l;
        let nx = -ty;
        let ny = tx;
        let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        let z_len = (l * 0.08).min(zig_size);
        let p1 = [mid[0] - tx * z_len, mid[1] - ty * z_len];
        let p2 = [
            mid[0] - tx * (z_len * 0.3) + nx * z_len,
            mid[1] - ty * (z_len * 0.3) + ny * z_len,
        ];
        let p3 = [
            mid[0] + tx * (z_len * 0.3) - nx * z_len,
            mid[1] + ty * (z_len * 0.3) - ny * z_len,
        ];
        let p4 = [mid[0] + tx * z_len, mid[1] + ty * z_len];
        let verts = [a, p1, p2, p3, p4, b]
            .into_iter()
            .map(|p| CadPolylineVertex {
                x: p[0],
                y: p[1],
                bulge: 0.0,
            })
            .collect();
        out.push(make_polyline(common, verts, false, 0.0, z));
    } else {
        out.push(make_line(common, a, b, z));
    }
}

fn parse_symb_section(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<Vec<CadEntity>, AecError> {
    let symb = AecSymbWithTextHeader::read(raw, &header.stamp)?;
    let ver = raw.read_rc()?;
    if ver == 0 || ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 3, &header.stamp)?;
    let _flags = cur.read_u16(raw)?;
    let size = cur.read_f64(raw)?;
    let n_pts = usize::from(cur.read_u16(raw)?);
    if n_pts > MAX_CURVE_LOOP_VERTS {
        return Err(AecError::InvalidCount(n_pts));
    }
    let Some(req_bits) = n_pts.checked_mul(128) else {
        return Err(AecError::InvalidCount(n_pts));
    };
    if req_bits > raw.remaining_bits() {
        return Err(AecError::UnexpectedEof);
    }
    let mut pts = Vec::with_capacity(n_pts);
    for _ in 0..n_pts {
        pts.push(cur.read_point2d(raw)?);
    }
    let label1 = raw.read_string()?;
    let dir1 = cur.read_point2d(raw)?;
    let dir2 = cur.read_point2d(raw)?;

    let s = header.paper_scale();
    let bar_len = (if size > 1.0e-4 { size } else { 8.0 }) * s;
    let bar_w = 0.8 * s;
    let th = symb.text_height * s;
    let style = resolve_style_name(doc, symb.text_style_id);
    let z = header.base_elev;

    let mut out = Vec::new();
    if pts.len() >= 2 {
        let p_start = pts[0];
        let p_end = pts[pts.len() - 1];
        let dx = p_end[0] - p_start[0];
        let dy = p_end[1] - p_start[1];
        let l = dx.hypot(dy).max(1.0);
        let tx = dx / l;
        let ty = dy / l;

        // Thick section end bars
        out.push(make_polyline(
            common,
            vec![
                CadPolylineVertex {
                    x: p_start[0],
                    y: p_start[1],
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: p_start[0] + tx * bar_len,
                    y: p_start[1] + ty * bar_len,
                    bulge: 0.0,
                },
            ],
            false,
            bar_w,
            z,
        ));
        out.push(make_polyline(
            common,
            vec![
                CadPolylineVertex {
                    x: p_end[0],
                    y: p_end[1],
                    bulge: 0.0,
                },
                CadPolylineVertex {
                    x: p_end[0] - tx * bar_len,
                    y: p_end[1] - ty * bar_len,
                    bulge: 0.0,
                },
            ],
            false,
            bar_w,
            z,
        ));

        // Direction arrows + labels at both ends
        for (anchor, dir_pt) in [(p_start, dir1), (p_end, dir2)] {
            let adx = dir_pt[0] - anchor[0];
            let ady = dir_pt[1] - anchor[1];
            let al = adx.hypot(ady);
            let (ax, ay) = if al > 1.0e-4 {
                (adx / al, ady / al)
            } else {
                (-ty, tx)
            };
            let tip = [
                anchor[0] + ax * (bar_len * 0.75),
                anchor[1] + ay * (bar_len * 0.75),
            ];
            out.push(make_polyline(
                common,
                vec![
                    CadPolylineVertex {
                        x: anchor[0],
                        y: anchor[1],
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: tip[0],
                        y: tip[1],
                        bulge: 0.0,
                    },
                ],
                false,
                bar_w * 0.6,
                z,
            ));
            if !label1.trim().is_empty() {
                out.push(make_text(
                    common,
                    [tip[0] + ax * th, tip[1] + ay * th],
                    z,
                    th,
                    0.0,
                    symb.width_factor,
                    1,
                    2,
                    style.clone(),
                    label1.clone(),
                ));
            }
        }
    }

    Ok(out)
}

fn parse_index_pointer(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<Vec<CadEntity>, AecError> {
    let symb = AecSymbWithTextHeader::read(raw, &header.stamp)?;
    let ver = raw.read_rc()?;
    if ver == 0 || ver > 5 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 5, &header.stamp)?;
    let _style_code = cur.read_u8(raw)?;
    let target_pt = cur.read_point2d(raw)?;
    let bubble_pt = cur.read_point2d(raw)?;
    let bubble_dia = cur.read_f64(raw)?;
    let scope_w = cur.read_f64(raw)?;
    let scope_h = cur.read_f64(raw)?;
    let s1 = raw.read_string()?;
    let s2 = raw.read_string()?;
    let _s3 = raw.read_string()?;
    let _s4 = raw.read_string()?;

    let s = header.paper_scale();
    let r = (if bubble_dia > 1.0e-4 {
        bubble_dia
    } else {
        10.0
    }) * 0.5
        * s;
    let th = symb.text_height * s;
    let style = resolve_style_name(doc, symb.text_style_id);
    let z = header.base_elev;

    let mut out = Vec::new();
    // Scope box around target_pt
    if scope_w > 1.0e-4 && scope_h > 1.0e-4 {
        let hw = scope_w * 0.5;
        let hh = scope_h * 0.5;
        let box_verts = vec![
            CadPolylineVertex {
                x: target_pt[0] - hw,
                y: target_pt[1] - hh,
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: target_pt[0] + hw,
                y: target_pt[1] - hh,
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: target_pt[0] + hw,
                y: target_pt[1] + hh,
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: target_pt[0] - hw,
                y: target_pt[1] + hh,
                bulge: 0.0,
            },
        ];
        out.push(make_polyline(common, box_verts, true, 0.0, z));
    }

    // Leader line from target_pt to bubble rim
    let dx = bubble_pt[0] - target_pt[0];
    let dy = bubble_pt[1] - target_pt[1];
    let l = dx.hypot(dy);
    if l > r {
        let rim = [bubble_pt[0] - (dx / l) * r, bubble_pt[1] - (dy / l) * r];
        out.push(make_line(common, target_pt, rim, z));
    }

    // Bubble + horizontal divider + labels
    out.push(CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Circle {
            center: [bubble_pt[0], bubble_pt[1], z],
            radius: r,
        },
    });
    out.push(make_line(
        common,
        [bubble_pt[0] - r, bubble_pt[1]],
        [bubble_pt[0] + r, bubble_pt[1]],
        z,
    ));
    if !s1.trim().is_empty() {
        out.push(make_text(
            common,
            [bubble_pt[0], bubble_pt[1] + r * 0.45],
            z,
            th * 0.8,
            0.0,
            symb.width_factor,
            1,
            2,
            style.clone(),
            s1,
        ));
    }
    if !s2.trim().is_empty() {
        out.push(make_text(
            common,
            [bubble_pt[0], bubble_pt[1] - r * 0.45],
            z,
            th * 0.8,
            0.0,
            symb.width_factor,
            1,
            2,
            style,
            s2,
        ));
    }
    Ok(out)
}

fn parse_rect_stair(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    is_auto: bool,
) -> Result<Vec<CadEntity>, AecError> {
    let _poly_path = AecPolyPathHeader::read(raw, &header.stamp)?;
    let ver = raw.read_rc()?;
    let max_ver = if is_auto { 1 } else { 7 };
    if ver == 0 || ver > max_ver {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), u16::from(max_ver), &header.stamp)?;

    let origin = cur.read_point3d(raw)?;
    let rot_angle = cur.read_f64(raw)?;
    let _story_h = cur.read_f64(raw)?;
    let tread_w = cur.read_f64(raw)?;
    let flight_w = cur.read_f64(raw)?;
    let well_w = cur.read_f64(raw)?;
    let (steps1_raw, steps2_raw) = if ver == 1 {
        (
            usize::from(cur.read_u16(raw)?),
            usize::from(cur.read_u16(raw)?),
        )
    } else {
        (
            usize::from(cur.read_u8(raw)?),
            usize::from(cur.read_u8(raw)?),
        )
    };
    let steps1 = steps1_raw.clamp(2, 60);
    let steps2 = steps2_raw.clamp(0, 60);
    let landing1_w = if ver == 1 && raw.remaining_bits() >= 2 {
        cur.read_f64(raw).unwrap_or(0.0)
    } else {
        0.0
    };
    let landing2_w = if ver == 1 && raw.remaining_bits() >= 2 {
        cur.read_f64(raw).unwrap_or(0.0)
    } else {
        0.0
    };
    let floor_mode = if ver == 1 && raw.remaining_bits() >= 2 {
        cur.read_u8(raw).unwrap_or(1)
    } else {
        1
    };
    let _up_dir = if ver == 1 && raw.remaining_bits() >= 2 {
        cur.read_u8(raw).unwrap_or(0)
    } else {
        0
    };
    let handrail_w = if ver == 1 && raw.remaining_bits() >= 2 {
        cur.read_f64(raw).unwrap_or(60.0)
    } else {
        60.0
    };

    let tw = if tread_w.is_finite() && tread_w > 0.0 {
        tread_w.clamp(100.0, 1000.0)
    } else {
        280.0
    };
    let fw = if flight_w.is_finite() && flight_w > 0.0 {
        flight_w.clamp(300.0, 10_000.0)
    } else {
        1200.0
    };
    let ww = if well_w.is_finite() {
        well_w.clamp(0.0, 5000.0)
    } else {
        0.0
    };
    let hr = (if handrail_w > 1.0 { handrail_w } else { 60.0 }).min(fw * 0.25);
    let z = origin[2];
    let (sr, cr) = rot_angle.sin_cos();
    let xform = |lx: f64, ly: f64| [origin[0] + lx * cr - ly * sr, origin[1] + lx * sr + ly * cr];

    let mut out = Vec::new();
    let run1 = tw * (steps1 as f64);
    let run2 = tw * (steps2 as f64);
    let max_run = run1.max(run2);

    // Flight 1 treads + handrails
    for i in 0..=steps1 {
        let x = tw * (i as f64);
        out.push(make_line(common, xform(x, 0.0), xform(x, fw), z));
    }
    out.push(make_line(common, xform(0.0, 0.0), xform(run1, 0.0), z));
    out.push(make_line(common, xform(0.0, fw), xform(run1, fw), z));
    out.push(make_line(
        common,
        xform(0.0, fw - hr),
        xform(run1, fw - hr),
        z,
    ));

    // Flight 2 treads + handrails (if dual-flight)
    if steps2 > 0 {
        let y0 = fw + ww;
        let y1 = y0 + fw;
        for i in 0..=steps2 {
            let x = tw * (i as f64);
            out.push(make_line(common, xform(x, y0), xform(x, y1), z));
        }
        out.push(make_line(common, xform(0.0, y0), xform(run2, y0), z));
        out.push(make_line(common, xform(0.0, y1), xform(run2, y1), z));
        out.push(make_line(
            common,
            xform(0.0, y0 + hr),
            xform(run2, y0 + hr),
            z,
        ));

        // Landings
        if landing1_w > 10.0 {
            out.push(make_line(
                common,
                xform(max_run, 0.0),
                xform(max_run + landing1_w, 0.0),
                z,
            ));
            out.push(make_line(
                common,
                xform(max_run + landing1_w, 0.0),
                xform(max_run + landing1_w, y1),
                z,
            ));
            out.push(make_line(
                common,
                xform(max_run + landing1_w, y1),
                xform(max_run, y1),
                z,
            ));
        }
        if landing2_w > 10.0 {
            out.push(make_line(
                common,
                xform(0.0, 0.0),
                xform(-landing2_w, 0.0),
                z,
            ));
            out.push(make_line(
                common,
                xform(-landing2_w, 0.0),
                xform(-landing2_w, y1),
                z,
            ));
            out.push(make_line(common, xform(-landing2_w, y1), xform(0.0, y1), z));
        }
    }

    // Z-break line on bottom/middle floor modes
    if floor_mode == 0 || floor_mode == 1 {
        let bx = run1 * 0.5;
        let total_w = if steps2 > 0 { fw * 2.0 + ww } else { fw };
        let bp = vec![
            CadPolylineVertex {
                x: xform(bx - tw * 0.3, 0.0)[0],
                y: xform(bx - tw * 0.3, 0.0)[1],
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: xform(bx, total_w * 0.45)[0],
                y: xform(bx, total_w * 0.45)[1],
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: xform(bx + tw * 0.4, total_w * 0.55)[0],
                y: xform(bx + tw * 0.4, total_w * 0.55)[1],
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: xform(bx + tw * 0.3, total_w)[0],
                y: xform(bx + tw * 0.3, total_w)[1],
                bulge: 0.0,
            },
        ];
        out.push(make_polyline(common, bp, false, 0.0, z));
    }

    // Directional centerline arrow + "上"/"下" text
    let arr_y = fw * 0.5;
    out.push(make_line(
        common,
        xform(tw * 0.5, arr_y),
        xform(run1 - tw * 0.5, arr_y),
        z,
    ));
    let dir_txt = if floor_mode == 2 { "下" } else { "上" };
    out.push(make_text(
        common,
        xform(run1 * 0.5, arr_y),
        z,
        (3.0 * header.paper_scale()).max(180.0),
        rot_angle,
        0.7,
        1,
        2,
        "Standard".to_string(),
        dir_txt.to_string(),
    ));

    Ok(out)
}

fn parse_arc_stair(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let stair = AecStairHeader::read(raw, &header.stamp)?;
    let ver = raw.read_rc()?;
    if ver == 0 || ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 3, &header.stamp)?;
    let center = cur.read_point3d(raw)?;
    let inner_r = cur.read_f64(raw)?;
    let outer_r = cur.read_f64(raw)?;
    let start_angle = cur.read_f64(raw)?;
    let sweep_angle = cur.read_f64(raw)?;

    let r_in = inner_r.abs().max(100.0);
    let r_out = outer_r.abs().max(r_in + 600.0);
    let r_mid = (r_in + r_out) * 0.5;
    let steps = usize::from(stair.steps).clamp(2, MAX_STAIR_STEPS);
    let sweep = if sweep_angle.abs() > 1.0e-4 {
        sweep_angle
    } else {
        PI
    };
    let end_angle = start_angle + sweep;
    let (a0, a1) = if sweep >= 0.0 {
        (start_angle, end_angle)
    } else {
        (end_angle, start_angle)
    };
    let z = center[2];

    let mut out = vec![
        CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Arc {
                center,
                radius: r_in,
                start_angle_rad: a0,
                end_angle_rad: a1,
            },
        },
        CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Arc {
                center,
                radius: r_out,
                start_angle_rad: a0,
                end_angle_rad: a1,
            },
        },
        CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Arc {
                center,
                radius: r_mid,
                start_angle_rad: a0,
                end_angle_rad: a1,
            },
        },
    ];

    for i in 0..=steps {
        let ang = start_angle + sweep * (i as f64 / steps as f64);
        let (sa, ca) = ang.sin_cos();
        out.push(make_line(
            common,
            [center[0] + ca * r_in, center[1] + sa * r_in],
            [center[0] + ca * r_out, center[1] + sa * r_out],
            z,
        ));
    }

    Ok(out)
}

fn parse_line_stair(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let stair = AecStairHeader::read(raw, &header.stamp)?;
    let ver = raw.read_rc()?;
    if ver == 0 || ver > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 3, &header.stamp)?;
    let (origin, rot_angle, flight_w, run_along_y) = if ver == 1 {
        let origin = cur.read_point3d(raw)?;
        let rot_angle = cur.read_f64(raw)?;
        let flight_w = cur.read_f64(raw)?;
        (origin, rot_angle, flight_w, false)
    } else {
        let flight_w = cur.read_f64(raw)?;
        let _run_len = cur.read_f64(raw)?;
        let origin = cur.read_point3d(raw)?;
        let rot_angle = if raw.remaining_bits() >= 2 {
            cur.read_f64(raw).unwrap_or(0.0)
        } else {
            0.0
        };
        (origin, rot_angle, flight_w, true)
    };
    validate_aec_pt3(origin)?;
    let rot_angle = if rot_angle.is_finite() {
        rot_angle
    } else {
        0.0
    };

    let steps = usize::from(stair.steps).clamp(3, 60);
    let tw = if stair.tread_w.is_finite() && stair.tread_w > 0.0 {
        stair.tread_w.clamp(100.0, 1000.0)
    } else {
        280.0
    };
    let fw = if flight_w.is_finite() && flight_w > 0.0 {
        flight_w.clamp(300.0, 10_000.0)
    } else {
        1200.0
    };
    let total_run = tw * (steps as f64);
    let step_d = tw;
    let z = origin[2];
    let (sr, cr) = rot_angle.sin_cos();
    let xform = |lx: f64, ly: f64| [origin[0] + lx * cr - ly * sr, origin[1] + lx * sr + ly * cr];

    let mut out = Vec::with_capacity(steps + 5);
    if run_along_y {
        for i in 0..=steps {
            let y = step_d * (i as f64);
            out.push(make_line(common, xform(0.0, y), xform(fw, y), z));
        }
        out.push(make_line(common, xform(0.0, 0.0), xform(0.0, total_run), z));
        out.push(make_line(common, xform(fw, 0.0), xform(fw, total_run), z));
        out.push(make_line(
            common,
            xform(fw * 0.5, 0.0),
            xform(fw * 0.5, total_run),
            z,
        ));
    } else {
        for i in 0..=steps {
            let x = step_d * (i as f64);
            out.push(make_line(common, xform(x, 0.0), xform(x, fw), z));
        }
        out.push(make_line(common, xform(0.0, 0.0), xform(total_run, 0.0), z));
        out.push(make_line(common, xform(0.0, fw), xform(total_run, fw), z));
        out.push(make_line(
            common,
            xform(0.0, fw * 0.5),
            xform(total_run, fw * 0.5),
            z,
        ));
    }
    Ok(out)
}

fn parse_aec_text(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
    is_mtext: bool,
) -> Result<(Vec<CadEntity>, Option<CadMTextLineSpacing>), AecError> {
    let text_ver = raw.read_rc()?;
    if text_ver == 0 || text_ver > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(text_ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(text_ver), 3, &header.stamp)?;
    let style_id = raw.pop_handle();
    let text_str = raw.read_string()?;
    let pos = cur.read_point3d(raw)?;
    let height = cur.read_f64(raw)?;
    let rot = cur.read_f64(raw)?;
    let align_mode = cur.read_u8(raw)?;
    let mask_flags = if text_ver > 1 { cur.read_u8(raw)? } else { 0 };
    if text_ver > 3 {
        let _ = raw.pop_handle();
        let _ = raw.pop_handle();
    }

    let (ref_w, line_gap) = if is_mtext && raw.remaining_bits() >= 8 {
        let m_ver = raw.read_rc()?;
        if m_ver > 2 {
            return Err(AecError::UnsupportedVersion(u16::from(m_ver)));
        }
        let mcur = AecCipherCursor::for_segment(raw, u16::from(m_ver), 2, &header.stamp)?;
        (mcur.read_f64(raw)?, mcur.read_f64(raw)?)
    } else {
        (0.0, 0.0)
    };

    let s = header.paper_scale();
    let height_was_paper_scaled = height > 1.0e-4 && height < 500.0;
    let h = if height > 1.0e-4 {
        if height_was_paper_scaled {
            height * s
        } else {
            height
        }
    } else {
        3.5 * s
    };
    // Scale paper-unit `ref_w` and `line_gap` consistently with paper-scaled `height` so
    // multiline `AecMText` boxes never collapse to 1-character-per-row vertical streaks,
    // while leaving already-world-unit values untouched.
    let eff_ref_w = if ref_w.is_finite() && ref_w > 0.0 {
        if height_was_paper_scaled && ((s > 1.0 && ref_w < (3.0 * h).max(1200.0)) || s < 1.0) {
            ref_w * s
        } else {
            ref_w
        }
    } else {
        0.0
    };
    let eff_line_gap = if line_gap.is_finite() && line_gap > 0.0 {
        if height_was_paper_scaled
            && ((s > 1.0 && line_gap < 0.2 * h && line_gap <= 10.0 * height) || s < 1.0)
        {
            line_gap * s
        } else {
            line_gap
        }
    } else {
        0.0
    };
    let style = resolve_style_name(doc, style_id);
    let style_rec = if style_id != 0 {
        doc.style_handle_names.get(&style_id).and_then(|name| {
            doc.styles
                .iter()
                .find(|st| st.name.eq_ignore_ascii_case(name))
        })
    } else {
        None
    };
    let width_factor = style_rec
        .map(|st| st.width_factor)
        .filter(|wf| wf.is_finite() && *wf > 1.0e-4)
        .unwrap_or(0.7);
    let oblique_rad = style_rec
        .map(|st| st.oblique_rad)
        .filter(|ob| ob.is_finite())
        .unwrap_or(0.0);
    let mut out = Vec::new();
    let mut mtext_spacing: Option<CadMTextLineSpacing> = None;

    let (sr, cr) = rot.sin_cos();
    let (mtext_ins_pt, mtext_attachment) = match align_mode {
        10..=12 => {
            // Baseline Left (10), Baseline Center (11), Baseline Right (12):
            // shift anchor perpendicular +h so row 0 sits strictly on the baseline while
            // subsequent rows grow downward under Top-Left/Center/Right attachment.
            let shifted = [pos[0] - h * sr, pos[1] + h * cr, pos[2]];
            (shifted, u16::from(align_mode - 9))
        }
        _ => (pos, u16::from(align_mode.clamp(1, 9))),
    };
    let (text_h_align, text_v_align) = match align_mode {
        1 => (0, 3),
        2 => (1, 3),
        3 => (2, 3),
        4 => (0, 2),
        5 => (1, 2),
        6 => (2, 2),
        7 => (0, 1),
        8 => (1, 1),
        9 => (2, 1),
        10 => (0, 0),
        11 => (1, 0),
        12 => (2, 0),
        _ => (0, 0),
    };

    // Optional background wipeout mask aligned to resolved anchor & downward multiline growth.
    if (mask_flags & 1) != 0 {
        let max_line_chars = text_str
            .split("\\P")
            .flat_map(|p| p.split('\n'))
            .map(|l| l.chars().count())
            .max()
            .unwrap_or(1)
            .max(1) as f64;
        let est_w = if eff_ref_w > 1.0 {
            eff_ref_w
        } else {
            max_line_chars * h * width_factor.max(0.7)
        };
        let (anchor_pt, x0, x1, y0, y1) = if is_mtext {
            let line_count = text_str
                .split("\\P")
                .flat_map(|p| p.split('\n'))
                .count()
                .max(1) as f64;
            let step_y = if eff_line_gap > 0.0 {
                h + eff_line_gap
            } else {
                h * (5.0 / 3.0)
            };
            let est_h = (h + (line_count - 1.0) * step_y).max(h * 1.1);
            let (lx0, lx1) = match mtext_attachment {
                2 | 5 | 8 => (-0.5 * est_w, 0.5 * est_w),
                3 | 6 | 9 => (-est_w, 0.0),
                _ => (0.0, est_w),
            };
            let (ly0, ly1) = match mtext_attachment {
                1..=3 => (-est_h, 0.0),
                4..=6 => (-0.5 * est_h, 0.5 * est_h),
                _ => (0.0, est_h),
            };
            (mtext_ins_pt, lx0, lx1, ly0, ly1)
        } else {
            let (lx0, lx1) = match text_h_align {
                1 => (-0.5 * est_w, 0.5 * est_w),
                2 => (-est_w, 0.0),
                _ => (0.0, est_w),
            };
            let (ly0, ly1) = match text_v_align {
                3 => (-h, 0.0),
                2 => (-0.5 * h, 0.5 * h),
                _ => (0.0, h),
            };
            (pos, lx0, lx1, ly0, ly1)
        };
        let xf = |lx: f64, ly: f64| {
            [
                anchor_pt[0] + lx * cr - ly * sr,
                anchor_pt[1] + lx * sr + ly * cr,
            ]
        };
        out.push(CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Wipeout {
                boundary: vec![xf(x0, y0), xf(x1, y0), xf(x1, y1), xf(x0, y1)],
                elevation: pos[2],
            },
        });
    }

    if is_mtext {
        if eff_line_gap > 0.0 {
            mtext_spacing = Some(CadMTextLineSpacing::exact_from_gap(h, eff_line_gap));
        }
        out.push(CadEntity {
            common: common.clone(),
            kind: CadEntityKind::MText {
                ins_pt: mtext_ins_pt,
                x_axis_dir: [cr, sr, 0.0],
                height: h,
                rect_width: eff_ref_w,
                attachment: mtext_attachment,
                style,
                raw_text: text_str,
            },
        });
    } else {
        out.push(CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Text {
                ins_pt: [pos[0], pos[1], pos[2]],
                align_pt: [pos[0], pos[1]],
                height: h.max(1.0),
                rotation_rad: rot,
                width_factor,
                oblique_rad,
                horiz_align: text_h_align,
                vert_align: text_v_align,
                style,
                raw_text: text_str,
            },
        });
    }

    Ok((out, mtext_spacing))
}

fn parse_block_insert(
    raw: &mut AecBitStreamReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<Vec<CadEntity>, AecError> {
    let ins_pt = raw.read_3bd()?;
    let scale_flag = raw.read_bits(2)?;
    let scale = match scale_flag {
        3 => [1.0, 1.0, 1.0],
        1 => [1.0, raw.read_dd(1.0)?, raw.read_dd(1.0)?],
        2 => {
            let x = raw.read_rd()?;
            [x, x, x]
        }
        0 => {
            let x = raw.read_rd()?;
            [x, raw.read_dd(x)?, raw.read_dd(x)?]
        }
        _ => unreachable!(),
    };
    let rotation_rad = raw.read_bd()?;
    let extrusion = raw.read_be()?;
    let block_handle = raw.pop_handle();

    let Some(block_name) = doc.block_handle_names.get(&block_handle) else {
        return Err(AecError::InvalidPayload(
            "unresolved BlockInsert target handle",
        ));
    };

    let mut ent_common = common.clone();
    ent_common.extrusion = extrusion;
    Ok(vec![CadEntity {
        common: ent_common,
        kind: CadEntityKind::Insert {
            block_name: block_name.clone(),
            ins_pt,
            scale,
            rotation_rad,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    }])
}

/// Maximum number of stacked text lines emitted for a single MultiLeader top or bottom label.
const MAX_MULTILEADER_LINES: usize = 32;

/// Decodes CAD `\U+XXXX` (4-hex-digit BMP Unicode scalar) escape sequences.
fn decode_cad_unicode_escapes(input: &str) -> String {
    if !input.contains("\\U+") && !input.contains("\\u+") {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    while i < len {
        if bytes[i] == b'\\'
            && i + 7 <= len
            && (bytes[i + 1] == b'U' || bytes[i + 1] == b'u')
            && bytes[i + 2] == b'+'
        {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 3..i + 7]) {
                if hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    if let Some(ch) = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                        out.push(ch);
                        i += 7;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Splits a MultiLeader string on `\r\n`, `\n`, `\r`, and CAD `\P` paragraph breaks,
/// decoding `\U+XXXX` escapes and capping to `MAX_MULTILEADER_LINES`.
fn split_multileader_lines(raw: &str) -> Vec<String> {
    let decoded = decode_cad_unicode_escapes(raw);
    let normalized = decoded
        .replace("\r\n", "\n")
        .replace("\\P", "\n")
        .replace('\r', "\n");
    let mut lines: Vec<String> = normalized
        .split('\n')
        .take(MAX_MULTILEADER_LINES)
        .map(ToString::to_string)
        .collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    lines
}

fn parse_multileader(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<Vec<CadEntity>, AecError> {
    let symb = AecSymbWithTextHeader::read(raw, &header.stamp)?;
    let ml_ver = raw.read_rc()?;
    if ml_ver == 0 || ml_ver > 5 {
        return Err(AecError::UnsupportedVersion(u16::from(ml_ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ml_ver), 5, &header.stamp)?;
    let _ml_flags = cur.read_u8(raw)?;
    let shelf_pt = cur.read_point2d(raw)?;
    let shelf_len_paper = cur.read_f64(raw)?;
    let pre_arrow_type = cur.read_u8(raw)?;
    let top_str = raw.read_string()?;
    let bottom_str = raw.read_string()?;
    let n_pts = usize::from(cur.read_u8(raw)?);
    if n_pts > 32 {
        return Err(AecError::InvalidCount(n_pts));
    }
    let Some(req_bits) = n_pts.checked_mul(128) else {
        return Err(AecError::InvalidCount(n_pts));
    };
    if req_bits > raw.remaining_bits() {
        return Err(AecError::UnexpectedEof);
    }
    let mut target_pts = Vec::with_capacity(n_pts);
    for _ in 0..n_pts {
        target_pts.push(cur.read_point2d(raw)?);
    }
    let arrow_size_paper = if raw.remaining_bits() >= 2 {
        match cur.read_f64(raw) {
            Ok(v) if v.is_finite() && (0.1..=20.0).contains(&v) => v,
            _ => 1.5,
        }
    } else {
        1.5
    };
    let (arrow_type, legacy_gap_paper) = if pre_arrow_type == 0 && raw.remaining_bits() >= 2 {
        match cur.read_f64(raw) {
            Ok(g) if g.is_finite() && (0.0..=20.0).contains(&g) => {
                let tail_arrow = if raw.remaining_bits() >= 2 {
                    match cur.read_u8(raw) {
                        Ok(t) if (1..=4).contains(&t) => t,
                        _ => 0,
                    }
                } else {
                    0
                };
                (tail_arrow, Some(g))
            }
            _ => (pre_arrow_type, None),
        }
    } else {
        (pre_arrow_type, None)
    };

    let top_lines = split_multileader_lines(&top_str);
    let bottom_lines = split_multileader_lines(&bottom_str);

    let s = header.paper_scale();
    let text_h = symb.text_height * s;
    let bot_h = 0.9 * text_h;
    let max_chars = top_lines
        .iter()
        .chain(bottom_lines.iter())
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(2)
        .max(2);
    let has_explicit_shelf = shelf_len_paper.is_finite() && shelf_len_paper.abs() > 1.0e-6;
    let shelf_len = if !has_explicit_shelf {
        (max_chars as f64) * 0.85 * text_h
    } else if shelf_len_paper.abs() < 500.0 {
        shelf_len_paper * s
    } else {
        shelf_len_paper
    };
    let arrow_r = arrow_size_paper.abs() * s * 0.5;
    let style = resolve_style_name(doc, symb.text_style_id);
    let base_wf = if symb.width_factor.is_finite() && symb.width_factor > 1.0e-4 {
        symb.width_factor
    } else if symb.text_style_id != 0 {
        doc.style_handle_names
            .get(&symb.text_style_id)
            .and_then(|name| {
                doc.styles
                    .iter()
                    .find(|st| st.name.eq_ignore_ascii_case(name))
            })
            .map(|st| st.width_factor)
            .filter(|wf| wf.is_finite() && *wf > 1.0e-4)
            .unwrap_or(0.7)
    } else {
        0.7
    };
    let gap_wcs = legacy_gap_paper.map_or(0.0, |g| g * s);
    let avail = if legacy_gap_paper.is_some() && shelf_len.abs() > 2.0 * gap_wcs + text_h {
        (shelf_len.abs() - 2.0 * gap_wcs).max(text_h)
    } else {
        (shelf_len.abs() * 0.96).max(text_h)
    };
    let fit_wf = |text: &str, h: f64| -> f64 {
        if !has_explicit_shelf {
            return base_wf;
        }
        let chars = text.chars().count().max(1) as f64;
        let est_w = chars * 0.75 * h * base_wf;
        if est_w > avail && est_w > 1.0e-6 {
            if base_wf <= 0.40 {
                base_wf
            } else {
                (base_wf * (avail / est_w)).clamp(0.40, base_wf)
            }
        } else {
            base_wf
        }
    };
    let z = header.base_elev;

    let mut line_common = common.clone();
    line_common.linetype = "Continuous".to_string();

    let mut out = Vec::new();
    let shelf_end = [shelf_pt[0] + shelf_len, shelf_pt[1]];

    // Leader segments + optional dot/tick arrow
    for tp in &target_pts {
        out.push(make_line(&line_common, *tp, shelf_pt, z));
        if arrow_r > 1.0e-4 && arrow_type != 0 {
            if arrow_type == 1 {
                out.push(CadEntity {
                    common: line_common.clone(),
                    kind: CadEntityKind::Circle {
                        center: [tp[0], tp[1], z],
                        radius: arrow_r,
                    },
                });
            } else {
                let d = arrow_r;
                out.push(make_line(
                    &line_common,
                    [tp[0] - d, tp[1] - d],
                    [tp[0] + d, tp[1] + d],
                    z,
                ));
            }
        }
    }

    // Horizontal shelf
    out.push(make_line(&line_common, shelf_pt, shelf_end, z));

    let text_x = shelf_pt[0].min(shelf_end[0]) + gap_wcs;
    let mut text_common = common.clone();
    if (1..=255).contains(&symb.text_color) {
        text_common.color = CadColor::Aci(symb.text_color as u8);
    }

    let n_top = top_lines.len();
    for (idx, line) in top_lines.into_iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let wf = fit_wf(&line, text_h);
        let y = shelf_pt[1] + 0.2 * text_h + ((n_top - 1 - idx) as f64) * 1.25 * text_h;
        out.push(make_text(
            &text_common,
            [text_x, y],
            z,
            text_h,
            0.0,
            wf,
            0,
            0,
            style.clone(),
            line,
        ));
    }
    for (idx, line) in bottom_lines.into_iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let wf = fit_wf(&line, bot_h);
        let y = shelf_pt[1] - 1.15 * bot_h - (idx as f64) * 1.25 * bot_h;
        out.push(make_text(
            &text_common,
            [text_x, y],
            z,
            bot_h,
            0.0,
            wf,
            0,
            0,
            style.clone(),
            line,
        ));
    }

    Ok(out)
}

fn parse_drawing_name(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<Vec<CadEntity>, AecError> {
    let dn_ver = raw.read_bs()? as i16;
    if !(0..=4).contains(&dn_ver) {
        return Err(AecError::UnsupportedVersion(dn_ver as u16));
    }
    let cur = AecCipherCursor::for_segment(raw, dn_ver as u16, 4, &header.stamp)?;

    let legacy_pt = cur.read_point3d(raw)?;
    let title_str = raw.read_string()?;
    let scale_str = raw.read_string()?;
    let rot_rad = cur.read_f64(raw)?;
    let title_h_raw = cur.read_f64(raw)?;
    let scale_h_raw = cur.read_f64(raw)?;
    let title_wf_raw = cur.read_f64(raw)?;
    let scale_wf_raw = cur.read_f64(raw)?;
    let title_style_id = raw.pop_handle();
    let scale_style_id = raw.pop_handle();
    let show_scale = cur.read_bool(raw)?;
    let align_flags = cur.read_u16(raw)?;
    let color_idx = cur.read_u16(raw)?;
    let insert_pt2 = if dn_ver > 1 && raw.remaining_bits() >= 6 {
        cur.read_point3d(raw).ok()
    } else {
        None
    };

    let anchor = if let Some(pt2) = insert_pt2 {
        if pt2[0].is_finite()
            && pt2[1].is_finite()
            && (pt2[0].abs() > 1.0e-6 || pt2[1].abs() > 1.0e-6)
        {
            pt2
        } else {
            legacy_pt
        }
    } else {
        legacy_pt
    };
    validate_aec_pt3(anchor)?;

    let s = header.paper_scale();
    let title_h = if title_h_raw.is_finite() && title_h_raw > 1.0e-4 {
        if title_h_raw < 500.0 {
            title_h_raw * s
        } else {
            title_h_raw
        }
    } else {
        5.0 * s
    };
    let scale_h = if scale_h_raw.is_finite() && scale_h_raw > 1.0e-4 {
        if scale_h_raw < 500.0 {
            scale_h_raw * s
        } else {
            scale_h_raw
        }
    } else {
        3.5 * s
    };
    validate_aec_dim(title_h)?;
    validate_aec_dim(scale_h)?;

    let title_style = resolve_style_name(doc, title_style_id);
    let scale_style = resolve_style_name(doc, scale_style_id);
    let style_wf = |handle: u64, raw_wf: f64| -> f64 {
        if raw_wf.is_finite() && raw_wf > 1.0e-4 {
            raw_wf
        } else if handle != 0 {
            doc.style_handle_names
                .get(&handle)
                .and_then(|name| {
                    doc.styles
                        .iter()
                        .find(|st| st.name.eq_ignore_ascii_case(name))
                })
                .map(|st| st.width_factor)
                .filter(|wf| wf.is_finite() && *wf > 1.0e-4)
                .unwrap_or(0.7)
        } else {
            0.7
        }
    };
    let title_wf = style_wf(title_style_id, title_wf_raw);
    let scale_wf = style_wf(scale_style_id, scale_wf_raw);

    let mut draw_common = common.clone();
    if (1..=255).contains(&color_idx) {
        draw_common.color = CadColor::Aci(color_idx as u8);
    }

    let rot = if rot_rad.is_finite() { rot_rad } else { 0.0 };
    let (sin_r, cos_r) = rot.sin_cos();
    let to_world = |lx: f64, ly: f64| -> [f64; 2] {
        [
            anchor[0] + lx * cos_r - ly * sin_r,
            anchor[1] + lx * sin_r + ly * cos_r,
        ]
    };
    let z = if anchor[2].is_finite() && anchor[2].abs() > 1.0e-6 {
        anchor[2]
    } else {
        header.base_elev
    };

    let title_trimmed = title_str.trim();
    let scale_trimmed = scale_str.trim();
    let title_chars = title_trimmed.chars().count().max(2) as f64;
    let scale_chars = if show_scale && !scale_trimmed.is_empty() {
        scale_trimmed.chars().count() as f64
    } else {
        0.0
    };
    let est_title_w = title_chars * 0.85 * title_h * title_wf;
    let est_scale_w = scale_chars * 0.85 * scale_h * scale_wf;
    let line_len = est_title_w.max(est_scale_w).max(4.0 * title_h);
    let (horiz_align, x0, x1) = match align_flags {
        1 => (1u16, -0.5 * line_len, 0.5 * line_len),
        2 => (2u16, -line_len, 0.0),
        _ => (0u16, 0.0, line_len),
    };
    let gap = (0.25 * title_h).max(0.5 * s);
    let line_sep = (0.20 * title_h).max(0.4 * s);
    let heavy_w = (0.12 * title_h).max(0.35 * s);

    let mut out = Vec::with_capacity(4);
    if !title_trimmed.is_empty() {
        out.push(make_text(
            &draw_common,
            to_world(0.0, gap),
            z,
            title_h,
            rot,
            title_wf,
            horiz_align,
            1,
            title_style,
            title_str,
        ));
    }

    let u0 = to_world(x0, 0.0);
    let u1 = to_world(x1, 0.0);
    out.push(make_polyline(
        &draw_common,
        vec![
            CadPolylineVertex {
                x: u0[0],
                y: u0[1],
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: u1[0],
                y: u1[1],
                bulge: 0.0,
            },
        ],
        false,
        heavy_w,
        z,
    ));
    out.push(make_line(
        &draw_common,
        to_world(x0, -line_sep),
        to_world(x1, -line_sep),
        z,
    ));

    if show_scale && !scale_trimmed.is_empty() {
        out.push(make_text(
            &draw_common,
            to_world(0.0, -line_sep - gap - scale_h),
            z,
            scale_h,
            rot,
            scale_wf,
            horiz_align,
            0,
            scale_style,
            scale_str,
        ));
    }

    Ok(out)
}

/// Normalizes a text rotation angle into `(-FRAC_PI_2, FRAC_PI_2]` so vertical
/// annotations (`±90°`) always read upright at `+FRAC_PI_2`.
fn normalize_upright_angle(angle_rad: f64) -> f64 {
    if !angle_rad.is_finite() {
        return 0.0;
    }
    let mut a = angle_rad.rem_euclid(TAU);
    if a > PI {
        a -= TAU;
    }
    if a > FRAC_PI_2 + 1.0e-6 {
        a -= PI;
    } else if a <= -FRAC_PI_2 + 1.0e-6 {
        a += PI;
    }
    a
}

fn parse_arrow(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<Vec<CadEntity>, AecError> {
    let symb = AecSymbWithTextHeader::read(raw, &header.stamp)?;
    let ar_ver = raw.read_rc()?;
    if ar_ver == 0 || ar_ver > 6 {
        return Err(AecError::UnsupportedVersion(u16::from(ar_ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ar_ver), 6, &header.stamp)?;

    let _style_code = cur.read_u8(raw)?;
    let label_str = raw.read_string()?;
    let text_pos = cur.read_point3d(raw)?;
    let loop_2d = raw.read_curve_loop_2d()?;
    let arrow_size_raw = if ar_ver > 1 && raw.remaining_bits() >= 2 {
        cur.read_f64(raw)?
    } else {
        3.0
    };
    let _sub_style = if ar_ver > 2 && raw.remaining_bits() >= 2 {
        cur.read_u8(raw)?
    } else {
        0
    };
    let (_slope, has_bottom, bottom_str, bottom_pos) = if ar_ver > 3 && raw.remaining_bits() >= 8 {
        let slope = cur.read_f64(raw)?;
        let has_b = cur.read_bool(raw)?;
        let b_str = raw.read_string()?;
        let b_pos = cur.read_point3d(raw)?;
        (slope, has_b, b_str, b_pos)
    } else {
        (0.0, false, String::new(), [0.0; 3])
    };

    if loop_2d.vertices.len() < 2 {
        return Ok(Vec::new());
    }
    validate_curve_loop(&loop_2d)?;

    let s = header.paper_scale();
    let z = header.base_elev;
    let mut out = Vec::with_capacity(4);

    let mut line_common = common.clone();
    line_common.linetype = "Continuous".to_string();

    let verts: Vec<CadPolylineVertex> = loop_2d
        .vertices
        .iter()
        .map(|v| CadPolylineVertex {
            x: v.pt[0],
            y: v.pt[1],
            bulge: v.bulge,
        })
        .collect();
    out.push(make_polyline(
        &line_common,
        verts,
        loop_2d.is_closed,
        0.0,
        z,
    ));

    let n = loop_2d.vertices.len();
    let start_pt = loop_2d.vertices[0].pt;
    let prev = &loop_2d.vertices[n - 2];
    let tip = loop_2d.vertices[n - 1].pt;
    let dx = tip[0] - prev.pt[0];
    let dy = tip[1] - prev.pt[1];
    if dx.hypot(dy) > 1.0e-6 {
        let chord_ang = dy.atan2(dx);
        let arr_ang = if prev.bulge.is_finite() && prev.bulge.abs() > 1.0e-9 {
            chord_ang + 2.0 * prev.bulge.atan()
        } else {
            chord_ang
        };
        let (sin_a, cos_a) = arr_ang.sin_cos();
        let dir = [cos_a, sin_a];
        let nrm = [-sin_a, cos_a];

        let raw_sz = if arrow_size_raw.is_finite() && arrow_size_raw > 1.0e-4 {
            arrow_size_raw
        } else {
            3.0
        };
        let len = if raw_sz < 500.0 { raw_sz * s } else { raw_sz };
        let half_w = (2.0 / 15.0) * len;
        let base = [tip[0] - len * dir[0], tip[1] - len * dir[1]];
        let p1 = [base[0] + half_w * nrm[0], base[1] + half_w * nrm[1]];
        let p2 = [base[0] - half_w * nrm[0], base[1] - half_w * nrm[1]];
        out.push(CadEntity {
            common: line_common,
            kind: CadEntityKind::Solid {
                elevation: z,
                corners: [tip, p1, p2, p2],
            },
        });
    }

    let (dir_dx, dir_dy) = {
        let odx = tip[0] - start_pt[0];
        let ody = tip[1] - start_pt[1];
        if odx.hypot(ody) > 1.0e-6 {
            (odx, ody)
        } else {
            (dx, dy)
        }
    };
    let label_rot = if dir_dx.hypot(dir_dy) > 1.0e-6 {
        normalize_upright_angle(dir_dy.atan2(dir_dx))
    } else {
        0.0
    };
    let (sin_l, cos_l) = label_rot.sin_cos();
    let l_nrm = [-sin_l, cos_l];

    let text_h = to_wcs_sym_size(symb.text_height, 3.0, s);
    let style = resolve_style_name(doc, symb.text_style_id);
    let wf = if symb.width_factor.is_finite() && symb.width_factor > 1.0e-4 {
        symb.width_factor
    } else {
        0.7
    };
    let mut text_common = common.clone();
    if (1..=255).contains(&symb.text_color) {
        text_common.color = CadColor::Aci(symb.text_color as u8);
    }

    let min_vertex_hypot = loop_2d
        .vertices
        .iter()
        .map(|v| v.pt[0].hypot(v.pt[1]))
        .fold(f64::INFINITY, f64::min);
    let all_verts_far_from_origin = min_vertex_hypot > 1000.0_f64.max(5.0 * text_h);
    let mid = [0.5 * (start_pt[0] + tip[0]), 0.5 * (start_pt[1] + tip[1])];
    let has_top = !label_str.trim().is_empty();
    let emit_bottom = has_bottom && !bottom_str.trim().is_empty();

    let mut top_xy = [text_pos[0], text_pos[1]];
    if has_top {
        validate_aec_pt3(text_pos)?;
        if all_verts_far_from_origin && top_xy[0].hypot(top_xy[1]) < 1.0e-6 {
            top_xy = [
                mid[0] + l_nrm[0] * (0.8 * text_h),
                mid[1] + l_nrm[1] * (0.8 * text_h),
            ];
        }
        out.push(make_text(
            &text_common,
            top_xy,
            z,
            text_h,
            label_rot,
            wf,
            1,
            2,
            style.clone(),
            label_str,
        ));
    }
    if emit_bottom {
        validate_aec_pt3(bottom_pos)?;
        let mut bot_xy = [bottom_pos[0], bottom_pos[1]];
        if all_verts_far_from_origin && bot_xy[0].hypot(bot_xy[1]) < 1.0e-6 {
            bot_xy = [
                mid[0] - l_nrm[0] * (0.8 * text_h),
                mid[1] - l_nrm[1] * (0.8 * text_h),
            ];
        }
        if has_top && (bot_xy[0] - top_xy[0]).hypot(bot_xy[1] - top_xy[1]) < 0.5 * text_h {
            bot_xy = [
                top_xy[0] - l_nrm[0] * (1.2 * text_h),
                top_xy[1] - l_nrm[1] * (1.2 * text_h),
            ];
        }
        out.push(make_text(
            &text_common,
            bot_xy,
            z,
            text_h,
            label_rot,
            wf,
            1,
            2,
            style,
            bottom_str,
        ));
    }

    Ok(out)
}

fn parse_space(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let sp_ver = raw.read_rc()?;
    if sp_ver == 0 || sp_ver > 8 {
        return Err(AecError::UnsupportedVersion(u16::from(sp_ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(sp_ver), 7, &header.stamp)?;
    let _space_flags = cur.read_u16(raw)?;
    let label_pt = cur.read_point3d(raw)?;
    let room_name = raw.read_string()?;
    let room_num = raw.read_string()?;
    for _ in 0..10 {
        if raw.remaining_bits() < 2 {
            break;
        }
        let _ = cur.read_f64(raw)?;
    }
    let outer_loop = if raw.remaining_bits() >= 16 {
        raw.read_curve_loop_2d().ok()
    } else {
        None
    };

    let s = header.paper_scale();
    let text_h = 3.5 * s;
    let z = if label_pt[2].is_finite() && label_pt[2].abs() > 1.0e-6 {
        label_pt[2]
    } else {
        header.base_elev
    };

    let mut out = Vec::new();
    let has_name = !room_name.trim().is_empty();
    let has_num = !room_num.trim().is_empty();
    if has_name || has_num {
        validate_aec_pt3(label_pt)?;
    }
    if has_name {
        out.push(make_text(
            common,
            [label_pt[0], label_pt[1]],
            z,
            text_h,
            0.0,
            0.7,
            1,
            2,
            "Standard".to_string(),
            room_name,
        ));
    }
    if has_num {
        out.push(make_text(
            common,
            [label_pt[0], label_pt[1] - 1.25 * text_h],
            z,
            0.8 * text_h,
            0.0,
            0.7,
            1,
            2,
            "Standard".to_string(),
            room_num,
        ));
    }

    if !has_name {
        if let Some(lp) = outer_loop {
            if lp.vertices.len() >= 3 && validate_curve_loop(&lp).is_ok() {
                let verts: Vec<CadPolylineVertex> = lp
                    .vertices
                    .iter()
                    .map(|v| CadPolylineVertex {
                        x: v.pt[0],
                        y: v.pt[1],
                        bulge: v.bulge,
                    })
                    .collect();
                out.push(make_polyline(common, verts, true, 0.0, z));
            }
        }
    }

    Ok(out)
}

type PolyCurve3dPath = (Vec<([f64; 3], f64)>, bool);

fn read_polycurve_3d_path(raw: &mut AecBitStreamReader<'_>) -> Result<PolyCurve3dPath, AecError> {
    let pc_ver = raw.read_rc()?;
    if pc_ver > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(pc_ver)));
    }
    let n_i32 = raw.read_bl()?;
    if n_i32 < 0 {
        return Err(AecError::InvalidCount(0));
    }
    let n = n_i32 as usize;
    if n > MAX_CURVE_LOOP_VERTS {
        return Err(AecError::InvalidCount(n));
    }
    let Some(min_bits) = n.checked_mul(8) else {
        return Err(AecError::InvalidCount(n));
    };
    if min_bits > raw.remaining_bits() {
        return Err(AecError::UnexpectedEof);
    }
    let mut verts = Vec::with_capacity(n);
    for _ in 0..n {
        let pt = raw.read_3bd()?;
        validate_aec_pt3(pt)?;
        let bulge = raw.read_bd()?;
        if !bulge.is_finite() {
            return Err(AecError::InvalidPayload("non-finite polycurve bulge"));
        }
        verts.push((pt, bulge));
    }
    let is_closed = if raw.remaining_bits() >= 1 {
        raw.read_bit()? != 0
    } else {
        false
    };
    Ok((verts, is_closed))
}

fn emit_polycurve_3d_path(
    common: &CadEntityCommon,
    header: &AecEntityHeader,
    verts: &[([f64; 3], f64)],
    is_closed: bool,
) -> Vec<CadEntity> {
    if verts.len() < 2 {
        return Vec::new();
    }
    let z0 = if verts[0].0[2].is_finite() {
        verts[0].0[2]
    } else {
        header.base_elev
    };
    let is_const_z = verts
        .iter()
        .all(|&(pt, _)| pt[2].is_finite() && (pt[2] - z0).abs() <= 1.0e-3);
    if is_const_z {
        let z = if z0.abs() > 1.0e-6 {
            z0
        } else {
            header.base_elev
        };
        let pl_verts: Vec<CadPolylineVertex> = verts
            .iter()
            .map(|&(pt, bulge)| CadPolylineVertex {
                x: pt[0],
                y: pt[1],
                bulge,
            })
            .collect();
        return vec![make_polyline(common, pl_verts, is_closed, 0.0, z)];
    }

    // Mixed-Z path: decide per segment so constant-Z bulged landings retain exact arc bulges
    // while sloped segments emit 3D Lines preserving per-vertex elevations.
    let seg_count = if is_closed {
        verts.len()
    } else {
        verts.len() - 1
    };
    let mut out = Vec::with_capacity(seg_count);
    for i in 0..seg_count {
        let (a, bulge) = verts[i];
        let b = verts[(i + 1) % verts.len()].0;
        let level_seg = (a[2] - b[2]).abs() <= 1.0e-3;
        if level_seg && bulge.is_finite() && bulge.abs() > 1.0e-6 {
            out.push(make_polyline(
                common,
                vec![
                    CadPolylineVertex {
                        x: a[0],
                        y: a[1],
                        bulge,
                    },
                    CadPolylineVertex {
                        x: b[0],
                        y: b[1],
                        bulge: 0.0,
                    },
                ],
                false,
                0.0,
                a[2],
            ));
        } else {
            out.push(CadEntity {
                common: common.clone(),
                kind: CadEntityKind::Line { start: a, end: b },
            });
        }
    }
    out
}

fn parse_handrail(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let hr_ver = raw.read_rc()?;
    if hr_ver > 8 {
        return Err(AecError::UnsupportedVersion(u16::from(hr_ver)));
    }
    let _style_flag = raw.read_rc()?;
    let _post_flag = raw.read_rc()?;
    let (verts, is_closed) = read_polycurve_3d_path(raw)?;
    Ok(emit_polycurve_3d_path(common, header, &verts, is_closed))
}

fn parse_path_array(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let (verts, is_closed) = read_polycurve_3d_path(raw)?;
    Ok(emit_polycurve_3d_path(common, header, &verts, is_closed))
}

fn parse_apron(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let (verts, is_closed) = read_polycurve_3d_path(raw)?;
    Ok(emit_polycurve_3d_path(common, header, &verts, is_closed))
}

fn parse_north_thumb(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let ver = raw.read_rc()?;
    if ver == 0 || ver > 5 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 5, &header.stamp)?;
    let center = cur.read_point2d(raw)?;
    validate_aec_pt2(center)?;
    let raw_r = if raw.remaining_bits() >= 2 {
        cur.read_f64(raw).unwrap_or(12.0)
    } else {
        12.0
    };
    let raw_angle = if raw.remaining_bits() >= 2 {
        cur.read_f64(raw).unwrap_or(FRAC_PI_2)
    } else {
        FRAC_PI_2
    };

    let s = header.paper_scale();
    let r = if raw_r.is_finite() && raw_r > 1.0e-4 {
        if raw_r < 500.0 {
            raw_r * s
        } else {
            raw_r
        }
    } else {
        12.0 * s
    };
    validate_aec_dim(r)?;
    let angle = if raw_angle.is_finite() {
        raw_angle
    } else {
        FRAC_PI_2
    };
    let (sa, ca) = angle.sin_cos();
    let dir = [ca, sa];
    let nrm = [-sa, ca];
    let z = header.base_elev;

    let tip = [
        center[0] + dir[0] * (1.15 * r),
        center[1] + dir[1] * (1.15 * r),
    ];
    let tail_l = [
        center[0] - dir[0] * (0.75 * r) + nrm[0] * (0.35 * r),
        center[1] - dir[1] * (0.75 * r) + nrm[1] * (0.35 * r),
    ];
    let tail_r = [
        center[0] - dir[0] * (0.75 * r) - nrm[0] * (0.35 * r),
        center[1] - dir[1] * (0.75 * r) - nrm[1] * (0.35 * r),
    ];
    let notch = [
        center[0] - dir[0] * (0.3 * r),
        center[1] - dir[1] * (0.3 * r),
    ];

    let mut out = Vec::with_capacity(4);
    out.push(CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Circle {
            center: [center[0], center[1], z],
            radius: r,
        },
    });
    out.push(CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Solid {
            elevation: z,
            corners: [tip, tail_l, notch, tail_r],
        },
    });
    out.push(make_text(
        common,
        [
            center[0] + dir[0] * (1.45 * r),
            center[1] + dir[1] * (1.45 * r),
        ],
        z,
        (0.55 * r).max(1.0),
        angle - FRAC_PI_2,
        0.7,
        1,
        2,
        "Standard".to_string(),
        "N".to_string(),
    ));
    Ok(out)
}

fn parse_multi_stair(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    parse_rect_stair(raw, header, common, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aec::bitstream::AecBitStreamWriter;
    use crate::aec::cipher::{derive_key_schedule, encode_enc_scalar_string};

    fn write_minimal_header(w: &mut AecBitStreamWriter, unit_scale: f64) {
        // kernel_ver = 2 (no cipher, no assoc/table/map)
        w.write_rc(2);
        w.write_bd(unit_scale);
    }

    #[test]
    fn wall_v7_v10_v12_and_curtain_wall_expand_exact_geometry() {
        let doc = CadDocument::new("dxf");
        let common = CadEntityCommon {
            handle: 0x100,
            ..CadEntityCommon::default()
        };

        // 1. Wall v10: nibble-swap key & payload + swapped field order [end, start, bulge, flags, height, right_w, left_w]
        let mut w10 = AecBitStreamWriter::new(23, "ANSI_1252");
        write_minimal_header(&mut w10, 100.0);
        w10.write_rc(10); // wall_ver = 10 (< 12 so sub_ver = 0)
        let raw_key: u8 = 0x3A;
        let eff_key = raw_key.rotate_left(4);
        w10.write_rc(raw_key);
        let mut plain = [0u8; 84];
        // end_pt = (1000, 0, 0), start_pt = (0, 0, 0), bulge = 0, flags = 0, height = 3000, right_w = 120, left_w = 120
        plain[0..8].copy_from_slice(&1000.0f64.to_le_bytes());
        plain[60..68].copy_from_slice(&3000.0f64.to_le_bytes());
        plain[68..76].copy_from_slice(&120.0f64.to_le_bytes());
        plain[76..84].copy_from_slice(&120.0f64.to_le_bytes());
        // Inverse of `b = (b ^ eff_key).rotate_left(4)` is `b.rotate_right(4) ^ eff_key`
        let enc: Vec<u8> = plain.iter().map(|&b| b.rotate_right(4) ^ eff_key).collect();
        w10.write_raw_bytes(&enc);
        w10.write_rc(0); // wall_usage
        w10.write_bs(0); // n_openings
        w10.write_rc(60); // mat_code = 60 (reinforced concrete!)
        w10.write_rc(0); // n_nodes
        w10.write_bd(50.0); // insul_thick

        let ent10 = w10.finish(AecClassKind::Wall.canonical_dxf_name());
        let mut r10 = AecBitStreamReader::from_custom_entity(&ent10, "ANSI_1252");
        let parsed = parse_arch_entity(AecClassKind::Wall, &mut r10, &common, &doc)
            .expect("wall v10 must decode");
        let ArchParsedItem::Wall(desc) = parsed else {
            panic!("expected WallDescriptor");
        };
        assert_eq!(desc.start_pt, [0.0, 0.0, 0.0]);
        assert_eq!(desc.end_pt, [1000.0, 0.0, 0.0]);
        assert_eq!(desc.left_w, 120.0);
        assert_eq!(desc.right_w, 120.0);
        assert_eq!(desc.mat_code, 60);
        assert_eq!(desc.insul_thick, 50.0);

        let geom = emit_wall_geometry(&desc, &[]);
        // Expect 2 sidelines + 2 end-caps + 1 concrete solid hatch + 1 insulation line = 6 entities
        assert_eq!(geom.len(), 6);
        assert!(geom
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Hatch { is_solid: true, .. })));

        // 2. Wall v7: nibble-swap payload first, then XOR key, normal order [start, end, ...]
        let mut w7 = AecBitStreamWriter::new(23, "ANSI_1252");
        write_minimal_header(&mut w7, 100.0);
        w7.write_rc(7);
        let key7: u8 = 0x5C;
        w7.write_rc(key7);
        let mut plain7 = [0u8; 84];
        plain7[24..32].copy_from_slice(&500.0f64.to_le_bytes()); // end_pt.x = 500
        plain7[60..68].copy_from_slice(&100.0f64.to_le_bytes()); // left_w
        plain7[68..76].copy_from_slice(&100.0f64.to_le_bytes()); // right_w
                                                                 // Decode does: swap then xor -> encode does: xor then swap
        let enc7: Vec<u8> = plain7.iter().map(|&b| (b ^ key7).rotate_left(4)).collect();
        w7.write_raw_bytes(&enc7);
        w7.write_rc(0);
        w7.write_bs(0);
        w7.write_rc(1);
        w7.write_rc(0);
        w7.write_bd(0.0);
        let ent7 = w7.finish(AecClassKind::Wall.canonical_dxf_name());
        let mut r7 = AecBitStreamReader::from_custom_entity(&ent7, "ANSI_1252");
        let ArchParsedItem::Wall(desc7) =
            parse_arch_entity(AecClassKind::Wall, &mut r7, &common, &doc).unwrap()
        else {
            panic!("expected WallDescriptor");
        };
        assert_eq!(desc7.end_pt[0], 500.0);
    }

    #[test]
    fn axis_label_reads_pre_cipher_set_flags_before_sub_ver_and_splits_fraction() {
        let doc = CadDocument::new("dxf");
        let common = CadEntityCommon::default();
        let mut stamp_chars = vec!['z'; 40];
        stamp_chars[4] = '0';
        stamp_chars[16] = '0';
        stamp_chars[30] = '3';
        let stamp: String = stamp_chars.into_iter().collect();
        let (kb, kx) = derive_key_schedule(17, 3);

        let mut w = AecBitStreamWriter::new(29, "ANSI_1252");
        // Header kernel_ver=10, sub_ver=17
        w.write_rc(10);
        w.write_rc(17);
        w.write_string(&stamp);
        w.write_string(&encode_enc_scalar_string("100.0", 17, kb, kx)); // unit_scale
        w.write_string(&encode_enc_scalar_string("0.0", 17, kb, kx)); // base_elev
        w.write_string(&encode_enc_scalar_string("0", 17, kb, kx)); // assoc_mask
        w.write_bl(0); // prop_table count
        w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
        w.write_string("TDBXDATAMAP_BLOCK_END_");
        w.write_string("AXIS"); // category
        w.write_string(&encode_enc_scalar_string("0", 17, kb, kx)); // ext_flags

        // AxisLabel ver = 7: raw unencrypted BS set_flags BEFORE sub_ver!
        w.write_rc(7);
        w.write_bs(0x0003); // set_flags (unencrypted!)
        w.write_rc(17); // sub_ver = 17 (coordinates permuted (y, x)!)
        w.push_handle(0);
        w.write_2rd([0.0, 0.0]); // pt_start (y, x)
        w.write_2rd([0.0, 6000.0]); // pt_end (y=0, x=6000) -> un-permuted [6000, 0]
        w.write_string(&encode_enc_scalar_string("0.0", 17, kb, kx)); // bulge
        w.write_string(&encode_enc_scalar_string("1", 17, kb, kx)); // n_items = 1
        w.write_string(&encode_enc_scalar_string("0", 17, kb, kx)); // item_flags
        w.write_string("1/A"); // fractional label
        w.write_string(&encode_enc_scalar_string("3000.0", 17, kb, kx)); // dist
        w.write_string(&encode_enc_scalar_string("4.0", 17, kb, kx)); // bubble_r
        w.write_string(&encode_enc_scalar_string("5.0", 17, kb, kx)); // lead_ext1
        w.write_string(&encode_enc_scalar_string("5.0", 17, kb, kx)); // lead_ext2
        w.write_string(&encode_enc_scalar_string("3.5", 17, kb, kx)); // text_h

        let ent = w.finish(AecClassKind::AxisLabel.canonical_dxf_name());
        let mut r = AecBitStreamReader::from_custom_entity(&ent, "ANSI_1252");
        let ArchParsedItem::Entities(ents) =
            parse_arch_entity(AecClassKind::AxisLabel, &mut r, &common, &doc)
                .expect("AxisLabel v7 must decode")
        else {
            panic!("expected Entities");
        };
        // Expect: leader line + circle + horizontal divider + 2 texts ("1" and "A")
        assert_eq!(ents.len(), 5);
        let texts: Vec<&str> = ents
            .iter()
            .filter_map(|e| match &e.kind {
                CadEntityKind::Text { raw_text, .. } => Some(raw_text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["1", "A"]);
    }

    #[test]
    fn block_insert_dimension2_elevation_and_multileader_expand_cleanly() {
        let mut doc = CadDocument::new("dxf");
        doc.block_handle_names
            .insert(0x400, "FurnChair".to_string());
        doc.style_handle_names
            .insert(0x500, "ArchStyle".to_string());
        let common = CadEntityCommon::default();

        // 1. BlockInsert
        let mut w_ins = AecBitStreamWriter::new(29, "ANSI_1252");
        w_ins.write_3bd([100.0, 200.0, 0.0]);
        w_ins.write_bits(3, 2); // scale = [1, 1, 1]
        w_ins.write_bd(FRAC_PI_2);
        w_ins.write_be([0.0, 0.0, 1.0]);
        w_ins.push_handle(0x400);
        let ent_ins = w_ins.finish(AecClassKind::BlockInsert.canonical_dxf_name());
        let mut r_ins = AecBitStreamReader::from_custom_entity(&ent_ins, "ANSI_1252");
        let ArchParsedItem::Entities(ins_ents) =
            parse_arch_entity(AecClassKind::BlockInsert, &mut r_ins, &common, &doc).unwrap()
        else {
            panic!("expected Insert entity");
        };
        assert_eq!(ins_ents.len(), 1);
        match &ins_ents[0].kind {
            CadEntityKind::Insert {
                block_name,
                ins_pt,
                scale,
                rotation_rad,
                ..
            } => {
                assert_eq!(block_name, "FurnChair");
                assert_eq!(*ins_pt, [100.0, 200.0, 0.0]);
                assert_eq!(*scale, [1.0, 1.0, 1.0]);
                assert!((*rotation_rad - FRAC_PI_2).abs() < 1e-12);
            }
            other => panic!("expected Insert, got {other:?}"),
        }

        // 2. Dimension2 (2 intervals: 2400, 3600)
        let mut w_dim = AecBitStreamWriter::new(23, "ANSI_1252");
        write_minimal_header(&mut w_dim, 100.0);
        w_dim.write_rc(1); // dim_ver = 1 (< 2)
        w_dim.write_3bd([0.0, 0.0, 0.0]);
        w_dim.write_bd(500.0);
        w_dim.write_bd(0.0);
        w_dim.push_handle(0);
        w_dim.write_bs(2);
        w_dim.write_bd(2400.0);
        w_dim.write_bd(3600.0);
        w_dim.write_bs(0); // dim_flags
        let ent_dim = w_dim.finish(AecClassKind::Dimension2.canonical_dxf_name());
        let mut r_dim = AecBitStreamReader::from_custom_entity(&ent_dim, "ANSI_1252");
        let ArchParsedItem::Entities(dim_ents) =
            parse_arch_entity(AecClassKind::Dimension2, &mut r_dim, &common, &doc).unwrap()
        else {
            panic!("expected Dimension2 entities");
        };
        let dim_texts: Vec<&str> = dim_ents
            .iter()
            .filter_map(|e| match &e.kind {
                CadEntityKind::Text { raw_text, .. } => Some(raw_text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(dim_texts, vec!["2400", "3600"]);

        // 3. Elevation (±0.000 formatting)
        let mut w_el = AecBitStreamWriter::new(23, "ANSI_1252");
        write_minimal_header(&mut w_el, 100.0);
        w_el.write_rc(1); // SymbWithText ver=1
        w_el.push_handle(0x500);
        w_el.write_bd(3.0);
        w_el.write_rc(1); // elev_ver = 1
        w_el.write_rc(0); // flags
        w_el.write_2rd([500.0, 500.0]);
        w_el.write_string("");
        w_el.write_bd(0.0);
        let ent_el = w_el.finish(AecClassKind::Elevation.canonical_dxf_name());
        let mut r_el = AecBitStreamReader::from_custom_entity(&ent_el, "ANSI_1252");
        let ArchParsedItem::Entities(el_ents) =
            parse_arch_entity(AecClassKind::Elevation, &mut r_el, &common, &doc).unwrap()
        else {
            panic!("expected Elevation entities");
        };
        assert!(el_ents.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Text { raw_text, style, .. } if raw_text == "±0.000" && style == "ArchStyle"
        )));

        // 4. MultiLeader (2 targets + top & bottom text)
        let mut w_ml = AecBitStreamWriter::new(23, "ANSI_1252");
        write_minimal_header(&mut w_ml, 100.0);
        w_ml.write_rc(1); // SymbWithText ver=1
        w_ml.push_handle(0x500);
        w_ml.write_bd(3.5);
        w_ml.write_rc(1); // ml_ver=1
        w_ml.write_rc(0); // ml_flags
        w_ml.write_2rd([1000.0, 1000.0]); // shelf_pt
        w_ml.write_bd(20.0); // shelf_len_paper
        w_ml.write_rc(0); // align_or_rot
        w_ml.write_string("YJV-4x25");
        w_ml.write_string("SC50-WC");
        w_ml.write_rc(2); // 2 target pts
        w_ml.write_2rd([200.0, 200.0]);
        w_ml.write_2rd([400.0, 300.0]);
        w_ml.write_bd(1.5);
        w_ml.write_bd(1.0);
        w_ml.write_rc(1);
        let ent_ml = w_ml.finish(AecClassKind::MultiLeader.canonical_dxf_name());
        let mut r_ml = AecBitStreamReader::from_custom_entity(&ent_ml, "ANSI_1252");
        let ArchParsedItem::Entities(ml_ents) =
            parse_arch_entity(AecClassKind::MultiLeader, &mut r_ml, &common, &doc).unwrap()
        else {
            panic!("expected MultiLeader entities");
        };
        let ml_texts: Vec<&str> = ml_ents
            .iter()
            .filter_map(|e| match &e.kind {
                CadEntityKind::Text { raw_text, .. } => Some(raw_text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ml_texts, vec!["YJV-4x25", "SC50-WC"]);
    }

    #[test]
    fn curtain_wall_v10_consumes_wall_tail_v4_to_v9_and_bounds_corrupt_1e216_payloads() {
        let doc = CadDocument::new("dxf");
        let common = CadEntityCommon {
            handle: 0x526B,
            ..CadEntityCommon::default()
        };

        // 1. Valid CurtainWall with wall_ver = 10 containing full wall_ver > 3..8 fields before cw_ver = 1.
        let mut w = AecBitStreamWriter::new(23, "ANSI_1252");
        write_minimal_header(&mut w, 100.0);
        w.write_rc(10); // wall_ver = 10
        let raw_key: u8 = 0x2B;
        let eff_key = raw_key.rotate_left(4);
        w.write_rc(raw_key);
        let mut plain = [0u8; 84];
        // end_pt = (2400, 0, 0), start_pt = (0, 0, 0), bulge = 0, flags = 0x80, height = 3600, right_w = 100, left_w = 100
        plain[0..8].copy_from_slice(&2400.0f64.to_le_bytes());
        plain[56..60].copy_from_slice(&0x80u32.to_le_bytes());
        plain[60..68].copy_from_slice(&3600.0f64.to_le_bytes());
        plain[68..76].copy_from_slice(&100.0f64.to_le_bytes());
        plain[76..84].copy_from_slice(&100.0f64.to_le_bytes());
        let enc: Vec<u8> = plain.iter().map(|&b| b.rotate_right(4) ^ eff_key).collect();
        w.write_raw_bytes(&enc);
        for _ in 0..6 {
            w.push_handle(0);
        }
        w.write_rc(0); // wall_usage
        w.write_bs(0); // n_openings
        w.write_rc(1); // mat_code
        w.write_rc(0); // n_nodes
        w.write_bd(0.0); // wall_ver > 2: insul_thick
                         // wall_ver > 3: 4x f64 (finish thicknesses & base elevation offsets)
        w.write_bd(15.0);
        w.write_bd(15.0);
        w.write_bd(0.0);
        w.write_bd(0.0);
        // wall_ver > 4: 6x handles
        for _ in 0..6 {
            w.push_handle(0);
        }
        // wall_ver > 5: n_peers(1) + handle + flag(bool) + construct_note(string) + extra_d(f64)
        w.write_rc(1);
        w.push_handle(0x900);
        w.write_bit(0); // flag = false
        w.write_string("CW-NOTE");
        w.write_bd(0.0);
        // wall_ver > 8: 2x handles + n_extra(1) + 1x handle
        w.push_handle(0);
        w.push_handle(0);
        w.write_rc(1);
        w.push_handle(0x901);

        // Now CurtainWall segment: cw_ver = 1 (< 3 so sub_ver = 0)
        w.write_rc(1); // cw_ver = 1
        w.write_rc(2); // style
        w.write_bd(80.0); // mullion_w
        w.write_bd(150.0); // mullion_d
        w.write_bd(50.0); // transom_w
        w.write_bd(100.0); // transom_d
        w.write_bd(28.0); // glass_t
        w.write_bd(12.0); // glass_off
        w.write_rc(6); // n_vert_div
        w.write_rc(2); // n_horiz_div

        let ent = w.finish(AecClassKind::CurtainWall.canonical_dxf_name());
        let mut r = AecBitStreamReader::from_custom_entity(&ent, "ANSI_1252");
        let ArchParsedItem::Wall(desc) =
            parse_arch_entity(AecClassKind::CurtainWall, &mut r, &common, &doc)
                .expect("CurtainWall v10 must decode cleanly")
        else {
            panic!("expected WallDescriptor");
        };
        let cw = desc.curtain.expect("must contain CurtainWallSpec");
        assert!((cw.mullion_w - 80.0).abs() < 1e-9);
        assert!((cw.mullion_d - 150.0).abs() < 1e-9);
        assert!((cw.glass_t - 28.0).abs() < 1e-9);
        assert!((cw.glass_off - 12.0).abs() < 1e-9);
        assert_eq!(cw.n_vert_div, 6);

        // 2. Corrupted CurtainWall parameters (~6.38e+216) must fall back to safe default CurtainWallSpec.
        let mut w_bad_cw = AecBitStreamWriter::new(23, "ANSI_1252");
        write_minimal_header(&mut w_bad_cw, 100.0);
        w_bad_cw.write_rc(3); // wall_ver = 3 (no v4..v9 tail)
        w_bad_cw.write_3bd([0.0, 0.0, 0.0]);
        w_bad_cw.write_3bd([1000.0, 0.0, 0.0]);
        w_bad_cw.write_bd(0.0);
        w_bad_cw.write_bl(0);
        w_bad_cw.write_bd(100.0);
        w_bad_cw.write_bd(100.0);
        w_bad_cw.write_bd(3000.0);
        w_bad_cw.write_rc(0);
        w_bad_cw.write_bs(0);
        w_bad_cw.write_rc(1);
        w_bad_cw.write_rc(0);
        w_bad_cw.write_bd(0.0);
        w_bad_cw.write_rc(2); // cw_ver = 2
        w_bad_cw.write_rc(0);
        w_bad_cw.write_bd(6.378_485_032_782_385e216); // corrupt mullion_w
        w_bad_cw.write_bd(120.0);
        w_bad_cw.write_bd(60.0);
        w_bad_cw.write_bd(120.0);
        w_bad_cw.write_bd(24.0);
        w_bad_cw.write_bd(6.378_485_032_782_385e216); // corrupt glass_off
        w_bad_cw.write_rc(4);
        w_bad_cw.write_rc(1);
        let ent_bad_cw = w_bad_cw.finish(AecClassKind::CurtainWall.canonical_dxf_name());
        let mut r_bad_cw = AecBitStreamReader::from_custom_entity(&ent_bad_cw, "ANSI_1252");
        let ArchParsedItem::Wall(desc_bad_cw) =
            parse_arch_entity(AecClassKind::CurtainWall, &mut r_bad_cw, &common, &doc)
                .expect("corrupt cw params must fall back to default CurtainWallSpec")
        else {
            panic!("expected WallDescriptor");
        };
        let cw_fb = desc_bad_cw.curtain.expect("fallback CurtainWallSpec");
        assert_eq!(cw_fb.mullion_w, 60.0);
        assert_eq!(cw_fb.mullion_d, 120.0);
        assert_eq!(cw_fb.glass_t, 24.0);
        assert_eq!(cw_fb.glass_off, 0.0);
        assert_eq!(cw_fb.n_vert_div, 4);

        // 3. Corrupted wall endpoint coordinate (1e216) must return Err so caller falls back cleanly.
        let mut w_bad_pt = AecBitStreamWriter::new(23, "ANSI_1252");
        write_minimal_header(&mut w_bad_pt, 100.0);
        w_bad_pt.write_rc(2);
        w_bad_pt.write_3bd([0.0, 0.0, 0.0]);
        w_bad_pt.write_3bd([1.0e216, 0.0, 0.0]);
        w_bad_pt.write_bd(0.0);
        w_bad_pt.write_bl(0);
        w_bad_pt.write_bd(100.0);
        w_bad_pt.write_bd(100.0);
        w_bad_pt.write_bd(3000.0);
        w_bad_pt.write_rc(0);
        w_bad_pt.write_bs(0);
        w_bad_pt.write_rc(1);
        w_bad_pt.write_rc(0);
        let ent_bad_pt = w_bad_pt.finish(AecClassKind::Wall.canonical_dxf_name());
        let mut r_bad_pt = AecBitStreamReader::from_custom_entity(&ent_bad_pt, "ANSI_1252");
        assert!(parse_arch_entity(AecClassKind::Wall, &mut r_bad_pt, &common, &doc).is_err());

        // 4. Structural CurtainWall truncation with `has_proxy == true` must propagate Err so
        //    `expand_custom_entity` falls back to accurate proxy_graphics, while `has_proxy == false`
        //    falls back to default CurtainWallSpec.
        let mut w_trunc_cw = AecBitStreamWriter::new(23, "ANSI_1252");
        write_minimal_header(&mut w_trunc_cw, 100.0);
        w_trunc_cw.write_rc(3);
        w_trunc_cw.write_3bd([0.0, 0.0, 0.0]);
        w_trunc_cw.write_3bd([2000.0, 0.0, 0.0]);
        w_trunc_cw.write_bd(0.0);
        w_trunc_cw.write_bl(0);
        w_trunc_cw.write_bd(100.0);
        w_trunc_cw.write_bd(100.0);
        w_trunc_cw.write_bd(3000.0);
        w_trunc_cw.write_rc(0);
        w_trunc_cw.write_bs(0);
        w_trunc_cw.write_rc(1);
        w_trunc_cw.write_rc(0);
        w_trunc_cw.write_bd(0.0);
        // Truncate right after insul_thick (missing cw_ver segment).
        let ent_trunc_cw = w_trunc_cw.finish(AecClassKind::CurtainWall.canonical_dxf_name());
        let mut r_trunc_proxy = AecBitStreamReader::from_custom_entity(&ent_trunc_cw, "ANSI_1252");
        assert!(
            parse_arch_entity_with_proxy(
                AecClassKind::CurtainWall,
                &mut r_trunc_proxy,
                &common,
                &doc,
                true,
            )
            .is_err(),
            "truncated CurtainWall with proxy must return Err for ProxyGraphicsDecoder fallback"
        );
        let mut r_trunc_no_proxy =
            AecBitStreamReader::from_custom_entity(&ent_trunc_cw, "ANSI_1252");
        assert!(
            parse_arch_entity_with_proxy(
                AecClassKind::CurtainWall,
                &mut r_trunc_no_proxy,
                &common,
                &doc,
                false,
            )
            .is_ok(),
            "truncated CurtainWall without proxy must fall back to default CurtainWallSpec"
        );
    }

    #[test]
    fn sagitta_bulge_and_lwpolyline_elevation_const_width_guards() {
        let common = CadEntityCommon::default();
        // Valid near-360° arc: R = 500 mm, sweep = 359.9° -> bulge ≈ 2291.83 (> 1000) but sagitta ≈ 1000 mm <= MAX_AEC_DIM.
        let sweep = 359.9_f64.to_radians();
        let r = 500.0_f64;
        let chord = 2.0 * r * (0.5 * sweep).sin();
        let bulge = (0.25 * sweep).tan();
        assert!(bulge > 2000.0);
        let valid_arc_pl = CadEntity {
            common: common.clone(),
            kind: CadEntityKind::LwPolyline {
                vertices: vec![
                    CadPolylineVertex {
                        x: 0.0,
                        y: 0.0,
                        bulge,
                    },
                    CadPolylineVertex {
                        x: chord,
                        y: 0.0,
                        bulge: 0.0,
                    },
                ],
                closed: false,
                elevation: 0.0,
                const_width: 0.0,
                plinegen: false,
            },
        };
        assert!(
            validate_aec_entities(&[valid_arc_pl]).is_ok(),
            "valid near-360 deg arc with small sagitta must pass"
        );

        // Corrupt huge bulge on 1000 mm chord -> sagitta >> MAX_AEC_DIM must be rejected.
        let bad_bulge_pl = CadEntity {
            common: common.clone(),
            kind: CadEntityKind::LwPolyline {
                vertices: vec![
                    CadPolylineVertex {
                        x: 0.0,
                        y: 0.0,
                        bulge: 1.0e12,
                    },
                    CadPolylineVertex {
                        x: 1000.0,
                        y: 0.0,
                        bulge: 0.0,
                    },
                ],
                closed: false,
                elevation: 0.0,
                const_width: 0.0,
                plinegen: false,
            },
        };
        assert!(validate_aec_entities(&[bad_bulge_pl]).is_err());

        // Corrupt LwPolyline elevation or const_width must be rejected.
        let bad_elev_pl = CadEntity {
            common: common.clone(),
            kind: CadEntityKind::LwPolyline {
                vertices: vec![
                    CadPolylineVertex {
                        x: 0.0,
                        y: 0.0,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: 100.0,
                        y: 0.0,
                        bulge: 0.0,
                    },
                ],
                closed: false,
                elevation: 1.0e200,
                const_width: 0.0,
                plinegen: false,
            },
        };
        assert!(validate_aec_entities(&[bad_elev_pl]).is_err());

        let bad_width_pl = CadEntity {
            common,
            kind: CadEntityKind::LwPolyline {
                vertices: vec![
                    CadPolylineVertex {
                        x: 0.0,
                        y: 0.0,
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: 100.0,
                        y: 0.0,
                        bulge: 0.0,
                    },
                ],
                closed: false,
                elevation: 0.0,
                const_width: 1.0e200,
                plinegen: false,
            },
        };
        assert!(validate_aec_entities(&[bad_width_pl]).is_err());
    }
}
