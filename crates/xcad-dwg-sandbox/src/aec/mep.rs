//! Parameterized 2D geometry expansion for MEP custom entities
//! (HVAC ducts, ventilation pipes, fittings/elbows/transitions, single/double pipes, cable trays).

use crate::aec::arch::{
    subtract_intervals, validate_aec_dim, validate_aec_entities, validate_aec_pt3,
};
use crate::aec::bitstream::{AecBitStreamReader, AecError};
use crate::aec::cipher::{
    AecCipherCursor, AecEntityHeader, AecFittingBaseHeader, AecPipeBaseHeader, AecPipeProtoHeader,
    AecPropValue, AecPropertyMap, AecPropertyTable,
};
use crate::aec::class_registry::AecClassKind;
use crate::ir::{
    CadColor, CadCustomEntity, CadDocument, CadEntity, CadEntityCommon, CadEntityKind,
    CadPolylineVertex, CadTextStyle, CadTextStyleFontFlags, CadTextStyleMeta,
};
use crate::proxy_graphics::ProxyGraphicsDecoder;
use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// Kind of MEP linear segment for R-Tree crossing classification and tie-breaking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MepSystemKind {
    SinglePipe = 0,
    DoublePipe = 1,
    HvacDuct = 2,
    CableTray = 3,
    CableTrayOpenStart = 4,
    CableTrayOpenEnd = 5,
    CableTrayOpenBoth = 6,
}

impl MepSystemKind {
    #[inline]
    #[must_use]
    pub const fn is_cable_tray(self) -> bool {
        matches!(
            self,
            Self::CableTray
                | Self::CableTrayOpenStart
                | Self::CableTrayOpenEnd
                | Self::CableTrayOpenBoth
        )
    }

    #[inline]
    #[must_use]
    pub const fn suppress_start_cap(self) -> bool {
        matches!(self, Self::CableTrayOpenStart | Self::CableTrayOpenBoth)
    }

    #[inline]
    #[must_use]
    pub const fn suppress_end_cap(self) -> bool {
        matches!(self, Self::CableTrayOpenEnd | Self::CableTrayOpenBoth)
    }
}

/// Structured MEP segment retained for single-pass `rstar` R-Tree crossing resolution in `topology.rs`.
#[derive(Clone, Debug)]
pub struct MepSegmentDescriptor {
    pub handle: u64,
    pub common: CadEntityCommon,
    pub system_kind: MepSystemKind,
    pub start_pt: [f64; 3],
    pub end_pt: [f64; 3],
    pub mid_pt: Option<[f64; 3]>,
    pub width: f64,
    pub is_double_line: bool,
    pub show_centerline: bool,
    pub show_rungs: bool,
    pub rung_spacing: f64,
    pub edge_line_width: f64,
    pub label_top: String,
    pub label_bottom: String,
    pub unit_scale: f64,
}

impl MepSegmentDescriptor {
    /// Mean elevation `Z` of the segment for `|dZ| > 1e-3` under-crossing comparisons.
    #[inline]
    #[must_use]
    pub fn elevation_z(&self) -> f64 {
        0.5 * (self.start_pt[2] + self.end_pt[2])
    }

    /// Half-width used when computing crossing clearance envelopes.
    #[inline]
    #[must_use]
    pub fn half_width(&self) -> f64 {
        if self.is_double_line {
            (self.width * 0.5).max(25.0)
        } else {
            (self.width * 0.5).max(40.0)
        }
    }
}

/// Output of parsing a single MEP custom entity.
#[derive(Clone, Debug)]
pub enum MepParsedItem {
    Entities {
        entities: Vec<CadEntity>,
        synthetic_styles: Vec<CadTextStyle>,
        synthetic_style_meta: BTreeMap<String, CadTextStyleMeta>,
        synthetic_style_font_flags: BTreeMap<String, CadTextStyleFontFlags>,
        used_proxy_fallback: bool,
    },
    Segment(Box<MepSegmentDescriptor>),
}

/// Parses and expands a single MEP custom entity.
pub fn parse_mep_entity(
    kind: AecClassKind,
    custom: &CadCustomEntity,
    raw: &mut AecBitStreamReader<'_>,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<MepParsedItem, AecError> {
    // Fittings prefer ProxyGraphicsDecoder whenever proxy graphics are present (> 8 bytes)
    // and decode into physically sane entities; corrupt proxies fall through to native parsing.
    if matches!(
        kind,
        AecClassKind::DuctElbow
            | AecClassKind::DuctTapered
            | AecClassKind::HvacFitting
            | AecClassKind::PipeFitting
    ) && custom.proxy_graphics.len() > 8
    {
        let decoded = ProxyGraphicsDecoder::decode(&custom.proxy_graphics, common, doc);
        if !decoded.entities.is_empty() && validate_aec_entities(&decoded.entities).is_ok() {
            return Ok(MepParsedItem::Entities {
                entities: decoded.entities,
                synthetic_styles: decoded.synthetic_styles,
                synthetic_style_meta: decoded.synthetic_style_meta,
                synthetic_style_font_flags: decoded.synthetic_style_font_flags,
                used_proxy_fallback: true,
            });
        }
    }

    let header = AecEntityHeader::read(raw)?;
    let item = match kind {
        AecClassKind::HvacDuct => {
            parse_hvac_duct(raw, &header, common).map(|s| MepParsedItem::Segment(Box::new(s)))
        }
        AecClassKind::VentPipe => {
            parse_vent_pipe(raw, &header, common).map(|s| MepParsedItem::Segment(Box::new(s)))
        }
        AecClassKind::DuctElbow | AecClassKind::DuctTapered | AecClassKind::HvacFitting => {
            parse_fitting(kind, raw, &header, common).map(|entities| MepParsedItem::Entities {
                entities,
                synthetic_styles: Vec::new(),
                synthetic_style_meta: BTreeMap::new(),
                synthetic_style_font_flags: BTreeMap::new(),
                used_proxy_fallback: false,
            })
        }
        AecClassKind::Pipe => parse_pipe(raw, &header, common, false),
        AecClassKind::DoubleLinePipe => parse_pipe(raw, &header, common, true),
        AecClassKind::PipeFitting => {
            parse_pipe_fitting(raw, &header, common).map(|entities| MepParsedItem::Entities {
                entities,
                synthetic_styles: Vec::new(),
                synthetic_style_meta: BTreeMap::new(),
                synthetic_style_font_flags: BTreeMap::new(),
                used_proxy_fallback: false,
            })
        }
        AecClassKind::PipeValve => parse_pipe_valve(custom, raw, &header, common, doc),
        AecClassKind::Equipment => parse_equipment(custom, raw, &header, common, doc),
        AecClassKind::CableTray => {
            parse_cable_tray(raw, &header, common).map(|s| MepParsedItem::Segment(Box::new(s)))
        }
        AecClassKind::EFitting => {
            parse_efitting(raw, &header, common).map(|entities| MepParsedItem::Entities {
                entities,
                synthetic_styles: Vec::new(),
                synthetic_style_meta: BTreeMap::new(),
                synthetic_style_font_flags: BTreeMap::new(),
                used_proxy_fallback: false,
            })
        }
        _ => Err(AecError::InvalidPayload("non-MEP class kind")),
    }?;
    validate_mep_parsed_item(&item)?;
    Ok(item)
}

fn validate_mep_parsed_item(item: &MepParsedItem) -> Result<(), AecError> {
    match item {
        MepParsedItem::Entities { entities, .. } => validate_aec_entities(entities),
        MepParsedItem::Segment(seg) => {
            validate_aec_pt3(seg.start_pt)?;
            validate_aec_pt3(seg.end_pt)?;
            if let Some(mid) = seg.mid_pt {
                validate_aec_pt3(mid)?;
            }
            validate_aec_dim(seg.width)?;
            validate_aec_dim(seg.rung_spacing)?;
            validate_aec_dim(seg.edge_line_width)?;
            validate_aec_dim(seg.unit_scale)?;
            Ok(())
        }
    }
}

/// Immediately materializes an `MepParsedItem` without crossing splits.
#[must_use]
pub fn materialize_mep_standalone(item: &MepParsedItem) -> crate::aec::AecExpandOutput {
    match item {
        MepParsedItem::Entities {
            entities,
            synthetic_styles,
            synthetic_style_meta,
            synthetic_style_font_flags,
            used_proxy_fallback,
        } => crate::aec::AecExpandOutput {
            entities: entities.clone(),
            synthetic_styles: synthetic_styles.clone(),
            synthetic_style_meta: synthetic_style_meta.clone(),
            synthetic_style_font_flags: synthetic_style_font_flags.clone(),
            used_proxy_fallback: *used_proxy_fallback,
        },
        MepParsedItem::Segment(seg) => {
            let (entities, _needs_hidden) = emit_mep_segment_geometry(seg, &[]);
            crate::aec::AecExpandOutput {
                entities,
                ..crate::aec::AecExpandOutput::default()
            }
        }
    }
}

fn prop_f64(primary: &AecPropertyMap, secondary: &AecPropertyMap, key: &str) -> Option<f64> {
    primary.get_f64(key).or_else(|| secondary.get_f64(key))
}

fn prop_i32(primary: &AecPropertyMap, secondary: &AecPropertyMap, key: &str) -> Option<i32> {
    primary.get_i32(key).or_else(|| secondary.get_i32(key))
}

fn prop_pt3(primary: &AecPropertyMap, secondary: &AecPropertyMap, key: &str) -> Option<[f64; 3]> {
    primary
        .get_point3d(key)
        .or_else(|| secondary.get_point3d(key))
}

fn prop_pt3_any(
    primary: &AecPropertyMap,
    secondary: &AecPropertyMap,
    table: &AecPropertyTable,
    key: &str,
) -> Option<[f64; 3]> {
    prop_pt3(primary, secondary, key).or_else(|| match table.entries.get(key)? {
        AecPropValue::Point3d(p) => Some(*p),
        AecPropValue::Point2d(p) => Some([p[0], p[1], 0.0]),
        _ => None,
    })
}

fn prop_f64_any(
    primary: &AecPropertyMap,
    secondary: &AecPropertyMap,
    table: &AecPropertyTable,
    key: &str,
) -> Option<f64> {
    prop_f64(primary, secondary, key).or_else(|| match table.entries.get(key)? {
        AecPropValue::Float(v) => Some(*v),
        AecPropValue::Int(v) => Some(f64::from(*v)),
        AecPropValue::String(s) => s.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
        _ => None,
    })
}

fn has_connected_end_id(primary: &AecPropertyMap, secondary: &AecPropertyMap, key: &str) -> bool {
    let check = |map: &AecPropertyMap| -> Option<bool> {
        let v = map.entries.get(key)?;
        Some(match v {
            AecPropValue::String(s) => {
                let t = s.trim();
                !t.is_empty() && t != "0"
            }
            AecPropValue::Handle(h) => *h != 0,
            AecPropValue::Int(i) => *i != 0,
            AecPropValue::Float(f) => f.is_finite() && f.abs() > 1.0e-6,
            AecPropValue::Bool(b) => *b,
            _ => false,
        })
    };
    check(primary).or_else(|| check(secondary)).unwrap_or(false)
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

fn make_hidden_common(base: &CadEntityCommon) -> CadEntityCommon {
    let mut c = base.clone();
    c.color = CadColor::Aci(9);
    c.linetype = "HIDDEN".to_string();
    c
}

fn make_text(
    common: &CadEntityCommon,
    pos: [f64; 2],
    z: f64,
    height: f64,
    rotation_rad: f64,
    text: String,
) -> CadEntity {
    CadEntity {
        common: common.clone(),
        kind: CadEntityKind::Text {
            ins_pt: [pos[0], pos[1], z],
            align_pt: pos,
            height: height.max(1.0),
            rotation_rad,
            width_factor: 0.7,
            oblique_rad: 0.0,
            horiz_align: 1,
            vert_align: 2,
            style: "Standard".to_string(),
            raw_text: text,
        },
    }
}

fn parse_hvac_duct(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<MepSegmentDescriptor, AecError> {
    let base_res = AecPipeBaseHeader::read(raw, header);
    let base_ok = base_res.is_ok();
    let (extra_map, base_start, base_end) = match &base_res {
        Ok(b) => (&b.extra_prop_map, b.pt_start, b.pt_end),
        Err(err) => {
            // If `header.prop_map` already carries full geometry (Start & End), allow fallback.
            if header.prop_map.get_point3d("Start").is_some()
                && header.prop_map.get_point3d("End").is_some()
            {
                (&header.prop_map, None, None)
            } else {
                return Err(err.clone());
            }
        }
    };

    let mut seq_start: Option<[f64; 3]> = None;
    let mut seq_end: Option<[f64; 3]> = None;
    let mut seq_w: Option<f64> = None;

    if base_ok && raw.remaining_bits() >= 2 {
        if let Ok(duct_ver) = raw.read_bs() {
            if duct_ver > 3 {
                return Err(AecError::UnsupportedVersion(duct_ver));
            }
            if duct_ver == 3 && raw.remaining_bits() >= 16 {
                if let Ok(cur) = AecCipherCursor::for_segment(raw, duct_ver, 3, &header.stamp) {
                    if let (Ok(ps), Ok(pe), Ok(w)) = (
                        cur.read_point3d(raw),
                        cur.read_point3d(raw),
                        cur.read_f64(raw),
                    ) {
                        seq_start = Some(ps);
                        seq_end = Some(pe);
                        seq_w = Some(w);
                    }
                }
            }
        }
    }

    let start_pt = prop_pt3(&header.prop_map, extra_map, "Start")
        .or(base_start)
        .or(seq_start)
        .ok_or(AecError::InvalidPayload("HvacDuct missing Start"))?;
    let end_pt = prop_pt3(&header.prop_map, extra_map, "End")
        .or(base_end)
        .or(seq_end)
        .ok_or(AecError::InvalidPayload("HvacDuct missing End"))?;

    let width = prop_f64(&header.prop_map, extra_map, "B")
        .or(seq_w)
        .unwrap_or(400.0)
        .abs()
        .max(50.0);
    let single = prop_i32(&header.prop_map, extra_map, "Single").unwrap_or(0) == 1;
    let edge_w = prop_f64(&header.prop_map, extra_map, "EdageWidth").unwrap_or(0.0);
    let show_center = prop_f64(&header.prop_map, extra_map, "CenLineWidth").unwrap_or(1.0) >= 0.0;

    Ok(MepSegmentDescriptor {
        handle: common.handle,
        common: common.clone(),
        system_kind: MepSystemKind::HvacDuct,
        start_pt,
        end_pt,
        mid_pt: None,
        width,
        is_double_line: !single,
        show_centerline: show_center,
        show_rungs: false,
        rung_spacing: 0.0,
        edge_line_width: edge_w.max(0.0),
        label_top: String::new(),
        label_bottom: String::new(),
        unit_scale: header.paper_scale(),
    })
}

fn parse_vent_pipe(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<MepSegmentDescriptor, AecError> {
    let proto = AecPipeProtoHeader::read(raw, &header.stamp)?;
    let ver = raw.read_rc()?;
    if ver == 0 || ver > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(ver)));
    }
    let cur = AecCipherCursor::for_segment(raw, u16::from(ver), 3, &header.stamp)?;
    let _shape = cur.read_u8(raw)?;
    let width = cur.read_f64(raw)?;
    let _height = cur.read_f64(raw)?;
    let elev1 = cur.read_f64(raw)?;
    let elev2 = cur.read_f64(raw)?;
    let _flags = cur.read_u16(raw)?;
    let label = raw.read_string()?;

    let mut sp = proto.start_pt;
    let mut ep = proto.end_pt;
    if sp[2].abs() < 1.0e-6 && elev1.abs() > 1.0e-6 {
        sp[2] = elev1;
    }
    if ep[2].abs() < 1.0e-6 && elev2.abs() > 1.0e-6 {
        ep[2] = elev2;
    }

    Ok(MepSegmentDescriptor {
        handle: common.handle,
        common: common.clone(),
        system_kind: MepSystemKind::HvacDuct,
        start_pt: sp,
        end_pt: ep,
        mid_pt: None,
        width: if width.abs() > 10.0 {
            width.abs()
        } else {
            320.0
        },
        is_double_line: true,
        show_centerline: true,
        show_rungs: false,
        rung_spacing: 0.0,
        edge_line_width: 0.0,
        label_top: label,
        label_bottom: String::new(),
        unit_scale: header.paper_scale(),
    })
}

fn parse_fitting(
    kind: AecClassKind,
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let base = AecFittingBaseHeader::read(raw, header).ok();
    let extra_map = base
        .as_ref()
        .map_or(&header.prop_map, |b| &b.extra_prop_map);

    let runtime = prop_i32(&header.prop_map, extra_map, "Runtime").unwrap_or(match kind {
        AecClassKind::DuctElbow => 2,
        AecClassKind::DuctTapered => 4,
        _ => 2,
    });
    let start_opt = prop_pt3(&header.prop_map, extra_map, "Start");
    let end_opt = prop_pt3(&header.prop_map, extra_map, "End");
    let center_opt = prop_pt3(&header.prop_map, extra_map, "Center");

    // Never invent synthetic coordinates when placement properties are missing; fail cleanly
    // so callers fall back to ProxyGraphicsDecoder.
    let (start_pt, end_pt) = match (start_opt, end_opt) {
        (Some(s), Some(e)) => (s, e),
        _ => {
            return Err(AecError::InvalidPayload(
                "fitting missing Start/End placement properties",
            ));
        }
    };
    let b1 = prop_f64(&header.prop_map, extra_map, "B")
        .unwrap_or(400.0)
        .abs()
        .max(50.0);
    let b2 = prop_f64(&header.prop_map, extra_map, "B2")
        .unwrap_or(b1 * 0.65)
        .abs()
        .max(50.0);
    let z = start_pt[2];

    let mut out = Vec::new();
    if runtime == 4 || kind == AecClassKind::DuctTapered {
        // Trapezoid / square-to-round transition between start_pt (width b1) and end_pt (width b2).
        let dx = end_pt[0] - start_pt[0];
        let dy = end_pt[1] - start_pt[1];
        let l = dx.hypot(dy);
        let (tx, ty) = if l > 1.0e-6 {
            (dx / l, dy / l)
        } else {
            (1.0, 0.0)
        };
        let nx = -ty;
        let ny = tx;
        let hw1 = b1 * 0.5;
        let hw2 = b2 * 0.5;
        let p0_l = [start_pt[0] + nx * hw1, start_pt[1] + ny * hw1];
        let p0_r = [start_pt[0] - nx * hw1, start_pt[1] - ny * hw1];
        let p1_l = [end_pt[0] + nx * hw2, end_pt[1] + ny * hw2];
        let p1_r = [end_pt[0] - nx * hw2, end_pt[1] - ny * hw2];
        out.push(make_line(common, p0_l, p1_l, z));
        out.push(make_line(common, p0_r, p1_r, z));
        out.push(make_line(common, p0_l, p0_r, z));
        out.push(make_line(common, p1_l, p1_r, z));
        out.push(make_line(
            common,
            [start_pt[0], start_pt[1]],
            [end_pt[0], end_pt[1]],
            z,
        ));
    } else {
        // Concentric inner/outer elbow arcs around center (choosing the minor sweep across ±π).
        let center = center_opt.unwrap_or([start_pt[0], end_pt[1], z]);
        let r_mid = prop_f64(&header.prop_map, extra_map, "R")
            .unwrap_or_else(|| (start_pt[0] - center[0]).hypot(start_pt[1] - center[1]))
            .abs()
            .max(b1 * 0.75);
        let r_in = (r_mid - b1 * 0.5).max(10.0);
        let r_out = r_mid + b1 * 0.5;
        let a_start = (start_pt[1] - center[1]).atan2(start_pt[0] - center[0]);
        let a_end = (end_pt[1] - center[1]).atan2(end_pt[0] - center[0]);
        let ccw_sweep = (a_end - a_start).rem_euclid(TAU);
        let (a0, a1) = if ccw_sweep > 1.0e-4 && ccw_sweep < TAU - 1.0e-4 {
            if ccw_sweep <= PI {
                (a_start, a_start + ccw_sweep)
            } else {
                (a_end, a_end + (TAU - ccw_sweep))
            }
        } else {
            (0.0, FRAC_PI_2)
        };
        for r in [r_in, r_mid, r_out] {
            out.push(CadEntity {
                common: common.clone(),
                kind: CadEntityKind::Arc {
                    center: [center[0], center[1], z],
                    radius: r,
                    start_angle_rad: a0,
                    end_angle_rad: a1,
                },
            });
        }
        // End-flange caps at a0 and a1
        for ang in [a0, a1] {
            let (sa, ca) = ang.sin_cos();
            out.push(make_line(
                common,
                [center[0] + ca * r_in, center[1] + sa * r_in],
                [center[0] + ca * r_out, center[1] + sa * r_out],
                z,
            ));
        }
    }

    Ok(out)
}

fn parse_pipe(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    is_double_line: bool,
) -> Result<MepParsedItem, AecError> {
    let proto = AecPipeProtoHeader::read(raw, &header.stamp)?;
    let mut nom_dia = prop_f64_any(
        &header.prop_map,
        &header.prop_map,
        &header.prop_table,
        "PIPE_OUTER_DN",
    )
    .unwrap_or(0.0);
    let mut start_elev = 0.0;
    let mut end_elev = 0.0;
    let mut dia_spec_str = match header.prop_table.entries.get("LINKED_DIM_TEXT") {
        Some(AecPropValue::String(s)) => s.clone(),
        _ => String::new(),
    };
    let mut outer_dia = if is_double_line {
        nom_dia.abs().max(100.0)
    } else {
        nom_dia.abs().max(50.0)
    };

    if let Ok(pipe_ver) = raw.read_rc() {
        if (1..=4).contains(&pipe_ver) {
            if let Ok(cur) =
                AecCipherCursor::for_segment(raw, u16::from(pipe_ver), 3, &header.stamp)
            {
                if let (Ok(nd), Ok(_slope), Ok(mut se), Ok(mut ee)) = (
                    cur.read_f64(raw),
                    cur.read_f64(raw),
                    cur.read_f64(raw),
                    cur.read_f64(raw),
                ) {
                    if pipe_ver == 1 {
                        if se > 20.0 {
                            se /= 100.0;
                        }
                        if ee > 10.0 {
                            ee /= 100.0;
                        }
                    }
                    if nd.is_finite() && nd.abs() < 1.0e5 {
                        nom_dia = nd;
                    }
                    if nom_dia.abs() > 1.0 {
                        outer_dia = if is_double_line {
                            nom_dia.abs().max(100.0)
                        } else {
                            nom_dia.abs().max(50.0)
                        };
                    }
                    if se.is_finite() && se.abs() < 1.0e6 {
                        start_elev = se;
                    }
                    if ee.is_finite() && ee.abs() < 1.0e6 {
                        end_elev = ee;
                    }
                    if let Ok(_pipe_flags) = cur.read_u16(raw) {
                        if let Ok(ds) = raw.read_string() {
                            if !ds.trim().is_empty() {
                                dia_spec_str = ds;
                            }
                        }
                        let _ = cur.read_f64(raw);
                        let _ = cur.read_f64(raw);
                        if is_double_line {
                            if let Ok(dl_ver) = raw.read_rc() {
                                if (1..=3).contains(&dl_ver) {
                                    if let Ok(dl_cur) = AecCipherCursor::for_segment(
                                        raw,
                                        u16::from(dl_ver),
                                        3,
                                        &header.stamp,
                                    ) {
                                        if let Ok(od) = dl_cur.read_f64(raw) {
                                            let _ = dl_cur.read_f64(raw);
                                            let _ = dl_cur.read_u16(raw);
                                            if od.is_finite() && od.abs() > 1.0 && od.abs() < 1.0e5
                                            {
                                                outer_dia = od.abs();
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut sp = proto.start_pt;
    let mut ep = proto.end_pt;
    if sp[2].abs() < 1.0e-6 && start_elev.abs() > 1.0e-6 {
        sp[2] = start_elev;
    }
    if ep[2].abs() < 1.0e-6 && end_elev.abs() > 1.0e-6 {
        ep[2] = end_elev;
    }

    // Vertical riser check: |(end - start).xy| < 1e-4 && |dz| > 1e-4 -> riser Circle.
    let xy_dist = (ep[0] - sp[0]).hypot(ep[1] - sp[1]);
    let dz = (ep[2] - sp[2]).abs();
    if xy_dist < 1.0e-4 && dz > 1.0e-4 {
        let r = (outer_dia * 0.5).max(35.0);
        let mut ents = vec![CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Circle {
                center: sp,
                radius: r,
            },
        }];
        if !dia_spec_str.trim().is_empty() {
            ents.push(make_text(
                common,
                [sp[0] + r * 1.6, sp[1]],
                sp[2],
                (2.5 * header.paper_scale()).max(120.0),
                0.0,
                dia_spec_str,
            ));
        }
        return Ok(MepParsedItem::Entities {
            entities: ents,
            synthetic_styles: Vec::new(),
            synthetic_style_meta: BTreeMap::new(),
            synthetic_style_font_flags: BTreeMap::new(),
            used_proxy_fallback: false,
        });
    }

    let (label_top, label_bottom) = if is_double_line {
        if let Some((top, bot)) = dia_spec_str.split_once('$') {
            (top.trim().to_string(), bot.trim().to_string())
        } else {
            (dia_spec_str, String::new())
        }
    } else {
        (dia_spec_str, String::new())
    };

    Ok(MepParsedItem::Segment(Box::new(MepSegmentDescriptor {
        handle: common.handle,
        common: common.clone(),
        system_kind: if is_double_line {
            MepSystemKind::DoublePipe
        } else {
            MepSystemKind::SinglePipe
        },
        start_pt: sp,
        end_pt: ep,
        mid_pt: None,
        width: outer_dia,
        is_double_line,
        show_centerline: true,
        show_rungs: false,
        rung_spacing: 0.0,
        edge_line_width: 0.0,
        label_top,
        label_bottom,
        unit_scale: header.paper_scale(),
    })))
}

fn parse_cable_tray(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<MepSegmentDescriptor, AecError> {
    let base_res = AecPipeBaseHeader::read(raw, header);
    let base_ok = base_res.is_ok();
    let (extra_map, base_start, base_end) = match &base_res {
        Ok(b) => (&b.extra_prop_map, b.pt_start, b.pt_end),
        Err(err) => {
            if header.prop_map.get_point3d("Start").is_some()
                && header.prop_map.get_point3d("End").is_some()
            {
                (&header.prop_map, None, None)
            } else {
                return Err(err.clone());
            }
        }
    };

    if base_ok && raw.remaining_bits() >= 2 {
        if let Ok(tray_ver) = raw.read_bs() {
            if tray_ver > 1 {
                return Err(AecError::UnsupportedVersion(tray_ver));
            }
        }
    }

    let start_pt = prop_pt3(&header.prop_map, extra_map, "Start")
        .or(base_start)
        .ok_or(AecError::InvalidPayload("CableTray missing Start"))?;
    let end_pt = prop_pt3(&header.prop_map, extra_map, "End")
        .or(base_end)
        .ok_or(AecError::InvalidPayload("CableTray missing End"))?;
    let mid_pt = prop_pt3(&header.prop_map, extra_map, "Mid");

    let width = prop_f64(&header.prop_map, extra_map, "B")
        .unwrap_or(300.0)
        .abs()
        .max(50.0);
    let edge_w = prop_f64(&header.prop_map, extra_map, "EdageWidth").unwrap_or(0.0);
    let show_cnt = prop_i32(&header.prop_map, extra_map, "HasCenLine")
        .or_else(|| prop_i32(&header.prop_map, extra_map, "ShowCntLine"))
        .unwrap_or(0)
        != 0;
    let seg_show = prop_i32(&header.prop_map, extra_map, "SegShow").unwrap_or(0) != 0;
    let seg_len = prop_f64(&header.prop_map, extra_map, "SegLen")
        .unwrap_or(0.0)
        .abs();
    let tray_style = prop_i32(&header.prop_map, extra_map, "Style");
    let show_rungs = seg_show && seg_len > 1.0e-3 && tray_style.unwrap_or(1) > 0;
    let has_cnt1 = has_connected_end_id(&header.prop_map, extra_map, "IdCNT1");
    let has_cnt2 = has_connected_end_id(&header.prop_map, extra_map, "IdCNT2");
    let system_kind = match (has_cnt1, has_cnt2) {
        (true, true) => MepSystemKind::CableTrayOpenBoth,
        (true, false) => MepSystemKind::CableTrayOpenStart,
        (false, true) => MepSystemKind::CableTrayOpenEnd,
        (false, false) => MepSystemKind::CableTray,
    };

    Ok(MepSegmentDescriptor {
        handle: common.handle,
        common: common.clone(),
        system_kind,
        start_pt,
        end_pt,
        mid_pt,
        width,
        is_double_line: true,
        show_centerline: show_cnt,
        show_rungs,
        rung_spacing: seg_len,
        edge_line_width: edge_w.max(0.0),
        label_top: String::new(),
        label_bottom: String::new(),
        unit_scale: header.paper_scale(),
    })
}

fn parse_efitting(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    let base = AecPipeBaseHeader::read(raw, header).ok();
    let extra_map = base
        .as_ref()
        .map_or(&header.prop_map, |b| &b.extra_prop_map);

    let mid = prop_pt3_any(&header.prop_map, extra_map, &header.prop_table, "Mid")
        .ok_or(AecError::InvalidPayload("EFitting missing Mid"))?;
    validate_aec_pt3(mid)?;
    let z = mid[2];

    let pos_width = |keys: &[&str]| -> f64 {
        for &k in keys {
            if let Some(v) = prop_f64_any(&header.prop_map, extra_map, &header.prop_table, k) {
                if v.is_finite() && v.abs() > 1.0e-3 {
                    return v.abs();
                }
            }
        }
        200.0
    };

    let maj_w = pos_width(&["MajBrB", "B"]);
    let min_w = pos_width(&["db3", "MinBrB", "B"]);

    struct EfPort {
        pt: [f64; 2],
        dir: [f64; 2],
        dist: f64,
        angle: f64,
        half_w: f64,
        left: [f64; 2],
        right: [f64; 2],
    }

    let port_keys = [
        ("connectPoint1", maj_w),
        ("connectPoint2", maj_w),
        ("connectPoint3", min_w),
        ("connectPoint4", min_w),
    ];

    let mut ports: Vec<EfPort> = Vec::with_capacity(4);
    for (key, w) in port_keys {
        let Some(p3) = prop_pt3_any(&header.prop_map, extra_map, &header.prop_table, key) else {
            continue;
        };
        validate_aec_pt3(p3)?;
        let pt = [p3[0], p3[1]];
        let dx = pt[0] - mid[0];
        let dy = pt[1] - mid[1];
        let dist = dx.hypot(dy);
        if dist <= 1.0e-3 {
            continue;
        }
        if ports
            .iter()
            .any(|existing| (existing.pt[0] - pt[0]).hypot(existing.pt[1] - pt[1]) <= 1.0e-3)
        {
            continue;
        }
        let dir = [dx / dist, dy / dist];
        let norm = [-dir[1], dir[0]];
        let half_w = w * 0.5;
        let left = [pt[0] + half_w * norm[0], pt[1] + half_w * norm[1]];
        let right = [pt[0] - half_w * norm[0], pt[1] - half_w * norm[1]];
        ports.push(EfPort {
            pt,
            dir,
            dist,
            angle: dir[1].atan2(dir[0]),
            half_w,
            left,
            right,
        });
    }

    if ports.len() < 2 {
        return Err(AecError::InvalidPayload(
            "EFitting requires at least 2 valid distinct ports",
        ));
    }

    ports.sort_by(|a, b| a.angle.total_cmp(&b.angle));

    let mut out = Vec::with_capacity(ports.len() * 2);
    let push_seg = |out: &mut Vec<CadEntity>, a: [f64; 2], b: [f64; 2]| {
        if (b[0] - a[0]).hypot(b[1] - a[1]) > 1.0e-6 {
            out.push(make_line(common, a, b, z));
        }
    };

    let m = ports.len();
    for i in 0..m {
        let pi = &ports[i];
        let pj = &ports[(i + 1) % m];
        let cross = pi.dir[0] * pj.dir[1] - pi.dir[1] * pj.dir[0];
        let dot = pi.dir[0] * pj.dir[0] + pi.dir[1] * pj.dir[1];

        if cross.abs() < 1.0e-4 && dot < 0.0 {
            push_seg(&mut out, pi.left, pj.right);
        } else if cross.abs() >= 1.0e-6 {
            let delta = [pj.right[0] - pi.left[0], pj.right[1] - pi.left[1]];
            let t = -(delta[0] * pj.dir[1] - delta[1] * pj.dir[0]) / cross;
            let corner = [pi.left[0] - t * pi.dir[0], pi.left[1] - t * pi.dir[1]];
            let max_r = pi.dist.max(pj.dist).max(pi.half_w).max(pj.half_w);
            let corner_dist = (corner[0] - mid[0]).hypot(corner[1] - mid[1]);
            if corner[0].is_finite() && corner[1].is_finite() && corner_dist <= 4.0 * max_r {
                push_seg(&mut out, pi.left, corner);
                push_seg(&mut out, corner, pj.right);
            } else {
                push_seg(&mut out, pi.left, pj.right);
            }
        } else {
            push_seg(&mut out, pi.left, pj.right);
        }
    }

    Ok(out)
}

fn try_validated_proxy_fallback(
    custom: &CadCustomEntity,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Option<MepParsedItem> {
    if custom.proxy_graphics.len() > 8 {
        let decoded = ProxyGraphicsDecoder::decode(&custom.proxy_graphics, common, doc);
        if !decoded.entities.is_empty() && validate_aec_entities(&decoded.entities).is_ok() {
            return Some(MepParsedItem::Entities {
                entities: decoded.entities,
                synthetic_styles: decoded.synthetic_styles,
                synthetic_style_meta: decoded.synthetic_style_meta,
                synthetic_style_font_flags: decoded.synthetic_style_font_flags,
                used_proxy_fallback: true,
            });
        }
    }
    None
}

/// Converts millimeter-authored symbol block scales into the entity's drawing units
/// (meter-unit blocks report `unit_scale < 5.0`, e.g. `0.5` for 1:500 meters).
#[inline]
fn symbol_block_unit_scale(header: &AecEntityHeader) -> f64 {
    if header.unit_scale > 0.0 && header.unit_scale < 5.0 {
        0.001
    } else {
        1.0
    }
}

fn parse_pipe_valve(
    custom: &CadCustomEntity,
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<MepParsedItem, AecError> {
    let bv = raw.read_rc()?;
    if bv > 3 {
        return Err(AecError::UnsupportedVersion(u16::from(bv)));
    }
    let bf = AecCipherCursor::for_segment(raw, u16::from(bv), 3, &header.stamp)?;
    let _base_flag = bf.read_u8(raw)?;
    let pos = bf.read_point3d(raw)?;
    let dir = bf.read_vec3d(raw)?;
    let _host_pipe_id = raw.pop_handle();

    let vv = raw.read_rc()?;
    if vv > 4 {
        return Err(AecError::UnsupportedVersion(u16::from(vv)));
    }
    let vf = AecCipherCursor::for_segment(raw, u16::from(vv), 3, &header.stamp)?;
    let block_2d_id = raw.pop_handle();
    let _block_3d_id = raw.pop_handle();
    let label_str = if raw.remaining_bits() >= 2 {
        raw.read_string().unwrap_or_default()
    } else {
        String::new()
    };
    let val_len = if raw.remaining_bits() >= 2 {
        vf.read_f64(raw).unwrap_or(200.0)
    } else {
        200.0
    };
    let _val_width = if raw.remaining_bits() >= 2 {
        vf.read_f64(raw).unwrap_or(120.0)
    } else {
        120.0
    };

    validate_aec_pt3(pos)?;
    let rot = if dir[0].is_finite() && dir[1].is_finite() && dir[0].hypot(dir[1]) > 1.0e-6 {
        dir[1].atan2(dir[0])
    } else {
        0.0
    };

    let blk_scale = symbol_block_unit_scale(header);
    if block_2d_id != 0 {
        if let Some(block_name) = doc.block_handle_names.get(&block_2d_id) {
            return Ok(MepParsedItem::Entities {
                entities: vec![CadEntity {
                    common: common.clone(),
                    kind: CadEntityKind::Insert {
                        block_name: block_name.clone(),
                        ins_pt: pos,
                        scale: [blk_scale, blk_scale, blk_scale],
                        rotation_rad: rot,
                        num_cols: 1,
                        num_rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                        attribs: Vec::new(),
                    },
                }],
                synthetic_styles: Vec::new(),
                synthetic_style_meta: BTreeMap::new(),
                synthetic_style_font_flags: BTreeMap::new(),
                used_proxy_fallback: false,
            });
        }
    }

    if let Some(proxy_item) = try_validated_proxy_fallback(custom, common, doc) {
        return Ok(proxy_item);
    }

    let hw = if val_len.is_finite() && val_len > 1.0e-3 {
        (val_len * 0.5).clamp(80.0 * blk_scale, 600.0 * blk_scale)
    } else {
        120.0 * blk_scale
    };
    let hh = hw * 0.6;
    let (uy, ux) = rot.sin_cos();
    let vx = -uy;
    let vy = ux;
    let z = pos[2];

    let p1 = [pos[0] - hw * ux - hh * vx, pos[1] - hw * uy - hh * vy];
    let p2 = [pos[0] - hw * ux + hh * vx, pos[1] - hw * uy + hh * vy];
    let p3 = [pos[0] + hw * ux - hh * vx, pos[1] + hw * uy - hh * vy];
    let p4 = [pos[0] + hw * ux + hh * vx, pos[1] + hw * uy + hh * vy];

    let mut out = vec![
        make_line(common, p1, p2, z),
        make_line(common, p3, p4, z),
        make_line(common, p1, p4, z),
        make_line(common, p2, p3, z),
    ];
    if !label_str.trim().is_empty() {
        let th = (2.2 * header.paper_scale()).clamp(100.0 * blk_scale, 500.0 * blk_scale);
        out.push(make_text(
            common,
            [pos[0] + vx * (hh + th * 0.6), pos[1] + vy * (hh + th * 0.6)],
            z,
            th,
            0.0,
            label_str,
        ));
    }
    Ok(MepParsedItem::Entities {
        entities: out,
        synthetic_styles: Vec::new(),
        synthetic_style_meta: BTreeMap::new(),
        synthetic_style_font_flags: BTreeMap::new(),
        used_proxy_fallback: false,
    })
}

fn parse_equipment(
    custom: &CadCustomEntity,
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
    doc: &CadDocument,
) -> Result<MepParsedItem, AecError> {
    let eq_ver = raw.read_rc()?;
    if eq_ver == 0 || eq_ver > 5 {
        return Err(AecError::UnsupportedVersion(u16::from(eq_ver)));
    }
    let _b1 = raw.read_rc()?;
    let mode = raw.read_rc()?;

    let (pos, dir) = if mode == 0 {
        let _s1 = raw.read_string()?;
        let _b3 = raw.read_rc()?;
        let _sym_name = raw.read_string()?;
        let pos = raw.read_3bd()?;
        let _pos2 = raw.read_3bd()?;
        let dir = if raw.remaining_bits() >= 6 {
            raw.read_3bd().unwrap_or([1.0, 0.0, 0.0])
        } else {
            [1.0, 0.0, 0.0]
        };
        (pos, dir)
    } else {
        for _ in 0..5 {
            let _ = raw.read_rc()?;
        }
        let _d0 = raw.read_bd()?;
        let pos = raw.read_3bd()?;
        let dir = if raw.remaining_bits() >= 6 {
            raw.read_3bd().unwrap_or([1.0, 0.0, 0.0])
        } else {
            [1.0, 0.0, 0.0]
        };
        (pos, dir)
    };

    validate_aec_pt3(pos)?;
    let rot = if dir[0].is_finite() && dir[1].is_finite() && dir[0].hypot(dir[1]) > 1.0e-6 {
        dir[1].atan2(dir[0])
    } else {
        0.0
    };

    let blk_scale = symbol_block_unit_scale(header);
    // Resolve the 2D plan symbol block from linked handles (first valid non-zero block reference).
    for &h in &custom.linked_handles {
        if h != 0 {
            if let Some(block_name) = doc.block_handle_names.get(&h) {
                return Ok(MepParsedItem::Entities {
                    entities: vec![CadEntity {
                        common: common.clone(),
                        kind: CadEntityKind::Insert {
                            block_name: block_name.clone(),
                            ins_pt: pos,
                            scale: [blk_scale, blk_scale, blk_scale],
                            rotation_rad: rot,
                            num_cols: 1,
                            num_rows: 1,
                            col_spacing: 0.0,
                            row_spacing: 0.0,
                            attribs: Vec::new(),
                        },
                    }],
                    synthetic_styles: Vec::new(),
                    synthetic_style_meta: BTreeMap::new(),
                    synthetic_style_font_flags: BTreeMap::new(),
                    used_proxy_fallback: false,
                });
            }
        }
    }

    if let Some(proxy_item) = try_validated_proxy_fallback(custom, common, doc) {
        return Ok(proxy_item);
    }

    // Fallback when no linked block definition or proxy graphics are available: circle + crosshairs.
    let r = (2.0 * header.paper_scale()).clamp(100.0 * blk_scale, 400.0 * blk_scale);
    let z = pos[2];
    let (sa, ca) = rot.sin_cos();
    let nx = -sa;
    let ny = ca;
    Ok(MepParsedItem::Entities {
        entities: vec![
            CadEntity {
                common: common.clone(),
                kind: CadEntityKind::Circle {
                    center: pos,
                    radius: r,
                },
            },
            make_line(
                common,
                [pos[0] - ca * r, pos[1] - sa * r],
                [pos[0] + ca * r, pos[1] + sa * r],
                z,
            ),
            make_line(
                common,
                [pos[0] - nx * r, pos[1] - ny * r],
                [pos[0] + nx * r, pos[1] + ny * r],
                z,
            ),
        ],
        synthetic_styles: Vec::new(),
        synthetic_style_meta: BTreeMap::new(),
        synthetic_style_font_flags: BTreeMap::new(),
        used_proxy_fallback: false,
    })
}

fn try_parse_pipe_fitting_multiport_substream(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Option<Vec<CadEntity>> {
    let snap = raw.snapshot_all();
    let res = (|| -> Option<Vec<CadEntity>> {
        let base_ver = raw.read_rc().ok()?;
        if base_ver > 1 {
            return None;
        }
        let _fitting_type = raw.read_rc().ok()?;
        let port_count = usize::from(raw.read_rc().ok()?);
        if port_count == 0 || port_count > 32 {
            return None;
        }

        struct SubPort {
            pt: [f64; 3],
            dir: [f64; 3],
            dia: u8,
        }
        let mut ports = Vec::with_capacity(port_count);
        for _ in 0..port_count {
            let port_ver = raw.read_rc().ok()?;
            if port_ver > 4 {
                return None;
            }
            let pcur = AecCipherCursor::for_segment(raw, u16::from(port_ver), 3, "").ok()?;
            let dia = pcur.read_u8(raw).ok()?;
            let _role = pcur.read_u8(raw).ok()?;
            let _sys_idx = pcur.read_u8(raw).ok()?;
            let _flags = pcur.read_u8(raw).ok()?;
            let _label = raw.read_string().ok()?;
            let _pipe_h = raw.pop_handle();
            let pt = pcur.read_point3d(raw).ok()?;
            let dir = pcur.read_vec3d(raw).ok()?;
            if port_ver > 1 {
                let _extra = raw.read_string().ok()?;
            }
            let d_len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
            if validate_aec_pt3(pt).is_err()
                || validate_aec_pt3(dir).is_err()
                || !d_len.is_finite()
                || !(1.0e-4..=1.0e4).contains(&d_len)
            {
                return None;
            }
            ports.push(SubPort { pt, dir, dia });
        }
        let _spec_name = raw.read_string().ok()?;
        let fit_ver = raw.read_rc().ok()?;
        if fit_ver > 2 {
            return None;
        }
        let fcur = AecCipherCursor::for_segment(raw, u16::from(fit_ver), 2, &header.stamp).ok()?;
        let center = fcur.read_point3d(raw).ok()?;
        if validate_aec_pt3(center).is_err()
            || raw.remaining_bits() > 7
            || raw.str_remaining_bits() > 0
        {
            return None;
        }

        let blk_scale = symbol_block_unit_scale(header);
        let r_scale = (0.75 * header.paper_scale()).clamp(45.0 * blk_scale, 150.0 * blk_scale);
        let z = center[2];
        let mut out = Vec::new();
        let mut has_vertical_riser = false;
        let mut max_dia = 0.0f64;

        for p in &ports {
            max_dia = max_dia.max(f64::from(p.dia));
            let d_len = (p.dir[0] * p.dir[0] + p.dir[1] * p.dir[1] + p.dir[2] * p.dir[2]).sqrt();
            let dz = if d_len > 1.0e-6 {
                (p.dir[2] / d_len).abs()
            } else {
                0.0
            };
            if dz > 0.5 {
                has_vertical_riser = true;
                continue;
            }
            let dx = p.pt[0] - center[0];
            let dy = p.pt[1] - center[1];
            let dist = dx.hypot(dy);
            let (ux, uy, tip) = if dist > 1.0e-3 {
                (dx / dist, dy / dist, [p.pt[0], p.pt[1]])
            } else {
                let xy = p.dir[0].hypot(p.dir[1]);
                if xy <= 1.0e-4 {
                    continue;
                }
                let ux = p.dir[0] / xy;
                let uy = p.dir[1] / xy;
                (ux, uy, [center[0] + ux * r_scale, center[1] + uy * r_scale])
            };
            out.push(make_line(common, [center[0], center[1]], tip, z));
            let nx = -uy;
            let ny = ux;
            let tick_hw = 0.3 * r_scale;
            out.push(make_line(
                common,
                [tip[0] - nx * tick_hw, tip[1] - ny * tick_hw],
                [tip[0] + nx * tick_hw, tip[1] + ny * tick_hw],
                z,
            ));
        }

        if has_vertical_riser {
            let r = if max_dia > 1.0 {
                (0.5 * max_dia * blk_scale).clamp(25.0 * blk_scale, r_scale)
            } else {
                0.6 * r_scale
            };
            out.push(CadEntity {
                common: common.clone(),
                kind: CadEntityKind::Circle { center, radius: r },
            });
        }

        if out.is_empty() || validate_aec_entities(&out).is_err() {
            None
        } else {
            Some(out)
        }
    })();

    if res.is_none() {
        raw.restore_all(snap);
    }
    res
}

fn parse_pipe_fitting(
    raw: &mut AecBitStreamReader<'_>,
    header: &AecEntityHeader,
    common: &CadEntityCommon,
) -> Result<Vec<CadEntity>, AecError> {
    if let Some(ents) = try_parse_pipe_fitting_multiport_substream(raw, header, common) {
        return Ok(ents);
    }
    let pf_ver = raw.read_rc()?;
    if pf_ver == 0 || pf_ver > 5 {
        return Err(AecError::UnsupportedVersion(u16::from(pf_ver)));
    }
    for _ in 0..7 {
        let _ = raw.read_rc()?;
    }
    let _d0 = raw.read_bd()?;
    let center = raw.read_3bd()?;
    validate_aec_pt3(center)?;

    // Optional multi-port direction vectors (either following `center` in the bitstream or
    // populated in property map entries `Port1..Port6` / `Dir1..Dir6`).
    // Compact unit-vector 2-port payloads (`BL(2)` + 2x `3BD`) can be as small as 22 bits,
    // so snapshot `bit_pos` and roll back cleanly on unexpected EOF or invalid counts.
    let mut port_dirs: Vec<[f64; 3]> = Vec::new();
    if raw.remaining_bits() >= 10 {
        let saved_pos = raw.bit_pos();
        let mut parsed_ports: Vec<[f64; 3]> = Vec::new();
        let mut ok = false;
        if let Ok(n_ports) = raw.read_bl() {
            if (1..=16).contains(&n_ports) {
                ok = true;
                for _ in 0..(n_ports as usize) {
                    if let Ok(dir) = raw.read_3bd() {
                        if validate_aec_pt3(dir).is_ok() {
                            let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
                            if len.is_finite() && len > 1.0e-6 {
                                parsed_ports.push([dir[0] / len, dir[1] / len, dir[2] / len]);
                            }
                        } else {
                            ok = false;
                            break;
                        }
                    } else {
                        ok = false;
                        break;
                    }
                }
            }
        }
        if ok && !parsed_ports.is_empty() {
            port_dirs = parsed_ports;
        } else {
            raw.set_bit_pos(saved_pos);
        }
    }
    if port_dirs.is_empty() {
        for key in [
            "Port1", "Port2", "Port3", "Port4", "Port5", "Port6", "Dir1", "Dir2", "Dir3", "Dir4",
            "Dir5", "Dir6",
        ] {
            if let Some(dir) =
                prop_pt3_any(&header.prop_map, &header.prop_map, &header.prop_table, key)
            {
                if validate_aec_pt3(dir).is_ok() {
                    let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
                    if len.is_finite() && len > 1.0e-6 {
                        port_dirs.push([dir[0] / len, dir[1] / len, dir[2] / len]);
                    }
                }
            }
        }
    }

    let blk_scale = symbol_block_unit_scale(header);
    let r_scale = (0.75 * header.paper_scale()).clamp(45.0 * blk_scale, 150.0 * blk_scale);
    let z = center[2];

    if port_dirs.len() >= 2 {
        let mut out = Vec::new();
        let has_cross_flanges = port_dirs.len() >= 4;
        let mut has_vertical_riser = false;

        for dir in &port_dirs {
            if dir[2].abs() > 0.7 {
                has_vertical_riser = true;
                continue;
            }
            let xy_len = dir[0].hypot(dir[1]);
            if xy_len <= 1.0e-4 {
                continue;
            }
            let ux = dir[0] / xy_len;
            let uy = dir[1] / xy_len;
            let tip = [center[0] + ux * r_scale, center[1] + uy * r_scale];
            out.push(make_line(common, [center[0], center[1]], tip, z));

            if has_cross_flanges {
                // Perpendicular flange tick near the branch tip disambiguates >= 4-port crosses
                // from unconnected overlapping pipes.
                let nx = -uy;
                let ny = ux;
                let flange_pt = [
                    center[0] + ux * (0.85 * r_scale),
                    center[1] + uy * (0.85 * r_scale),
                ];
                let tick_hw = 0.35 * r_scale;
                out.push(make_line(
                    common,
                    [flange_pt[0] - nx * tick_hw, flange_pt[1] - ny * tick_hw],
                    [flange_pt[0] + nx * tick_hw, flange_pt[1] + ny * tick_hw],
                    z,
                ));
            }
        }

        if has_vertical_riser {
            out.push(CadEntity {
                common: common.clone(),
                kind: CadEntityKind::Circle {
                    center,
                    radius: 0.6 * r_scale,
                },
            });
        }

        if !out.is_empty() {
            return Ok(out);
        }
    }

    Ok(vec![
        CadEntity {
            common: common.clone(),
            kind: CadEntityKind::Circle {
                center,
                radius: r_scale,
            },
        },
        make_line(
            common,
            [center[0] - r_scale, center[1]],
            [center[0] + r_scale, center[1]],
            z,
        ),
        make_line(
            common,
            [center[0], center[1] - r_scale],
            [center[0], center[1] + r_scale],
            z,
        ),
    ])
}

/// Emits 2D MEP geometry applying under-crossing intervals `occluded_intervals` (`[t0, t1]` along length `[0, L]`):
/// - Single-line pipe: removes occluded intervals to produce clean crossing gaps.
/// - Double-line duct / pipe / cable tray: emits exposed intervals solid and occluded intervals
///   with `CadColor::Aci(9)` + `linetype = "HIDDEN"`, returning `needs_hidden_linetype = true`.
#[must_use]
pub fn emit_mep_segment_geometry(
    seg: &MepSegmentDescriptor,
    occluded_intervals: &[(f64, f64)],
) -> (Vec<CadEntity>, bool) {
    let mut out = Vec::new();
    let mut needs_hidden = false;
    let z = seg.elevation_z();

    // 3-point arc cable tray fast path when Mid is non-collinear.
    if let Some(mid) = seg.mid_pt {
        if let Some(arc_ents) = try_emit_arc_tray(seg, mid, occluded_intervals, &mut needs_hidden) {
            return (arc_ents, needs_hidden);
        }
    }

    let dx = seg.end_pt[0] - seg.start_pt[0];
    let dy = seg.end_pt[1] - seg.start_pt[1];
    let len = dx.hypot(dy);
    if len <= 1.0e-6 {
        return (out, false);
    }
    let tx = dx / len;
    let ty = dy / len;
    let nx = -ty;
    let ny = tx;
    let hw = seg.width * 0.5;

    let exposed = subtract_intervals(0.0, len, occluded_intervals);
    let occluded = normalize_intervals(0.0, len, occluded_intervals);

    if !seg.is_double_line {
        // Single-line pipe/duct: only emit exposed intervals (breaks gap under crossing).
        for (s0, s1) in &exposed {
            if s1 - s0 <= 1.0e-4 {
                continue;
            }
            let p0 = [seg.start_pt[0] + tx * s0, seg.start_pt[1] + ty * s0];
            let p1 = [seg.start_pt[0] + tx * s1, seg.start_pt[1] + ty * s1];
            out.push(make_line(&seg.common, p0, p1, z));
        }
    } else {
        // Double-line duct / double-line pipe / cable tray:
        // 1. Exposed solid intervals
        for &(s0, s1) in &exposed {
            if s1 - s0 <= 1.0e-4 {
                continue;
            }
            emit_double_line_span(
                seg,
                &seg.common,
                [tx, ty],
                [nx, ny],
                hw,
                s0,
                s1,
                z,
                &mut out,
            );
        }
        // 2. Occluded under-crossing intervals in ACI 9 HIDDEN dashed linetype
        let hidden_common = make_hidden_common(&seg.common);
        for &(s0, s1) in &occluded {
            if s1 - s0 <= 1.0e-4 {
                continue;
            }
            needs_hidden = true;
            emit_double_line_span(
                seg,
                &hidden_common,
                [tx, ty],
                [nx, ny],
                hw,
                s0,
                s1,
                z,
                &mut out,
            );
        }

        // End caps at start (s=0) and end (s=len)
        let cap_start_hidden = occluded.iter().any(|&(a, b)| a <= 1.0e-4 && b > 0.0);
        let cap_end_hidden = occluded.iter().any(|&(a, b)| b >= len - 1.0e-4 && a < len);
        let c_start = if cap_start_hidden {
            &hidden_common
        } else {
            &seg.common
        };
        let c_end = if cap_end_hidden {
            &hidden_common
        } else {
            &seg.common
        };
        if !seg.system_kind.suppress_start_cap() {
            out.push(make_line(
                c_start,
                [seg.start_pt[0] + nx * hw, seg.start_pt[1] + ny * hw],
                [seg.start_pt[0] - nx * hw, seg.start_pt[1] - ny * hw],
                z,
            ));
        }
        if !seg.system_kind.suppress_end_cap() {
            out.push(make_line(
                c_end,
                [seg.end_pt[0] + nx * hw, seg.end_pt[1] + ny * hw],
                [seg.end_pt[0] - nx * hw, seg.end_pt[1] - ny * hw],
                z,
            ));
        }

        // Optional centerline (ACI 5 for cable trays)
        if seg.show_centerline {
            let mut center_common = seg.common.clone();
            if seg.system_kind.is_cable_tray() {
                center_common.color = CadColor::Aci(5);
            }
            for &(s0, s1) in &exposed {
                if s1 - s0 > 1.0e-4 {
                    out.push(make_line(
                        &center_common,
                        [seg.start_pt[0] + tx * s0, seg.start_pt[1] + ty * s0],
                        [seg.start_pt[0] + tx * s1, seg.start_pt[1] + ty * s1],
                        z,
                    ));
                }
            }
        }

        // Optional ladder rungs / section joints for cable trays
        if seg.show_rungs && seg.rung_spacing > 1.0e-3 {
            let max_rungs = ((len / seg.rung_spacing).floor() as usize).min(256);
            for i in 1..=max_rungs {
                let s = (i as f64) * seg.rung_spacing;
                if s >= len - 1.0e-3 {
                    break;
                }
                let is_occ = occluded.iter().any(|&(a, b)| s >= a && s <= b);
                let rc = if is_occ {
                    needs_hidden = true;
                    &hidden_common
                } else {
                    &seg.common
                };
                let c = [seg.start_pt[0] + tx * s, seg.start_pt[1] + ty * s];
                out.push(make_line(
                    rc,
                    [c[0] + nx * hw, c[1] + ny * hw],
                    [c[0] - nx * hw, c[1] - ny * hw],
                    z,
                ));
            }
        }
    }

    // Labels (upright along pipe/duct midpoint)
    let mut rot = ty.atan2(tx);
    if rot > FRAC_PI_2 || rot <= -FRAC_PI_2 {
        rot += PI;
    }
    let mid_c = [
        seg.start_pt[0] + tx * (len * 0.5),
        seg.start_pt[1] + ty * (len * 0.5),
    ];
    let text_h = (2.5 * seg.unit_scale).max(120.0);
    let off = if seg.is_double_line {
        hw + text_h * 0.65
    } else {
        text_h * 0.65
    };
    if !seg.label_top.trim().is_empty() {
        out.push(make_text(
            &seg.common,
            [mid_c[0] + nx * off, mid_c[1] + ny * off],
            z,
            text_h,
            rot,
            seg.label_top.clone(),
        ));
    }
    if !seg.label_bottom.trim().is_empty() {
        out.push(make_text(
            &seg.common,
            [mid_c[0] - nx * off, mid_c[1] - ny * off],
            z,
            text_h,
            rot,
            seg.label_bottom.clone(),
        ));
    }

    (out, needs_hidden)
}

#[allow(clippy::too_many_arguments)]
fn emit_double_line_span(
    seg: &MepSegmentDescriptor,
    common: &CadEntityCommon,
    t: [f64; 2],
    n: [f64; 2],
    hw: f64,
    s0: f64,
    s1: f64,
    z: f64,
    out: &mut Vec<CadEntity>,
) {
    let p0 = [seg.start_pt[0] + t[0] * s0, seg.start_pt[1] + t[1] * s0];
    let p1 = [seg.start_pt[0] + t[0] * s1, seg.start_pt[1] + t[1] * s1];
    let l0 = [p0[0] + n[0] * hw, p0[1] + n[1] * hw];
    let l1 = [p1[0] + n[0] * hw, p1[1] + n[1] * hw];
    let r0 = [p0[0] - n[0] * hw, p0[1] - n[1] * hw];
    let r1 = [p1[0] - n[0] * hw, p1[1] - n[1] * hw];
    if seg.edge_line_width > 1.0e-4 {
        out.push(CadEntity {
            common: common.clone(),
            kind: CadEntityKind::LwPolyline {
                closed: false,
                plinegen: false,
                elevation: z,
                const_width: seg.edge_line_width,
                vertices: vec![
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
                ],
            },
        });
        out.push(CadEntity {
            common: common.clone(),
            kind: CadEntityKind::LwPolyline {
                closed: false,
                plinegen: false,
                elevation: z,
                const_width: seg.edge_line_width,
                vertices: vec![
                    CadPolylineVertex {
                        x: r0[0],
                        y: r0[1],
                        bulge: 0.0,
                    },
                    CadPolylineVertex {
                        x: r1[0],
                        y: r1[1],
                        bulge: 0.0,
                    },
                ],
            },
        });
    } else {
        out.push(make_line(common, l0, l1, z));
        out.push(make_line(common, r0, r1, z));
    }
}

fn try_emit_arc_tray(
    seg: &MepSegmentDescriptor,
    mid: [f64; 3],
    occluded_intervals: &[(f64, f64)],
    needs_hidden: &mut bool,
) -> Option<Vec<CadEntity>> {
    let p1 = [seg.start_pt[0], seg.start_pt[1]];
    let p2 = [mid[0], mid[1]];
    let p3 = [seg.end_pt[0], seg.end_pt[1]];
    let d = 2.0 * (p1[0] * (p2[1] - p3[1]) + p2[0] * (p3[1] - p1[1]) + p3[0] * (p1[1] - p2[1]));
    if d.abs() < 1.0e-3 {
        return None;
    }
    let p1s = p1[0] * p1[0] + p1[1] * p1[1];
    let p2s = p2[0] * p2[0] + p2[1] * p2[1];
    let p3s = p3[0] * p3[0] + p3[1] * p3[1];
    let cx = (p1s * (p2[1] - p3[1]) + p2s * (p3[1] - p1[1]) + p3s * (p1[1] - p2[1])) / d;
    let cy = (p1s * (p3[0] - p2[0]) + p2s * (p1[0] - p3[0]) + p3s * (p2[0] - p1[0])) / d;
    let r = (p1[0] - cx).hypot(p1[1] - cy);
    if !r.is_finite() || r <= seg.width * 0.55 || r > 1.0e7 {
        return None;
    }
    let a1 = (p1[1] - cy).atan2(p1[0] - cx);
    let a3 = (p3[1] - cy).atan2(p3[0] - cx);
    let (sa, sweep) = if d > 0.0 {
        (a1, (a3 - a1).rem_euclid(TAU))
    } else {
        (a3, (a1 - a3).rem_euclid(TAU))
    };
    if sweep <= 1.0e-4 {
        return None;
    }
    let z = seg.elevation_z();
    let hw = seg.width * 0.5;
    let chord_len = (p3[0] - p1[0]).hypot(p3[1] - p1[1]).max(1.0e-6);

    // Map chord-length occlusion intervals `[s0, s1]` in `[0, chord_len]` onto arc-angle spans `[0, sweep]`.
    let norm_occ = normalize_intervals(0.0, chord_len, occluded_intervals);
    let angle_occ: Vec<(f64, f64)> = norm_occ
        .iter()
        .map(|&(s0, s1)| {
            let mut f0 = (s0 / chord_len).clamp(0.0, 1.0);
            let mut f1 = (s1 / chord_len).clamp(0.0, 1.0);
            if d < 0.0 {
                // Arc parameterized from p3 -> p1 when d < 0.
                let n0 = 1.0 - f1;
                let n1 = 1.0 - f0;
                f0 = n0;
                f1 = n1;
            }
            (f0 * sweep, f1 * sweep)
        })
        .collect();
    let exposed_ang = subtract_intervals(0.0, sweep, &angle_occ);
    let occluded_ang = normalize_intervals(0.0, sweep, &angle_occ);

    let mut out = Vec::new();
    let hidden_common = make_hidden_common(&seg.common);

    for &(t0, t1) in &exposed_ang {
        if t1 - t0 <= 1.0e-4 {
            continue;
        }
        out.push(CadEntity {
            common: seg.common.clone(),
            kind: CadEntityKind::Arc {
                center: [cx, cy, z],
                radius: r - hw,
                start_angle_rad: sa + t0,
                end_angle_rad: sa + t1,
            },
        });
        out.push(CadEntity {
            common: seg.common.clone(),
            kind: CadEntityKind::Arc {
                center: [cx, cy, z],
                radius: r + hw,
                start_angle_rad: sa + t0,
                end_angle_rad: sa + t1,
            },
        });
        if seg.show_centerline {
            let mut cc = seg.common.clone();
            cc.color = CadColor::Aci(5);
            out.push(CadEntity {
                common: cc,
                kind: CadEntityKind::Arc {
                    center: [cx, cy, z],
                    radius: r,
                    start_angle_rad: sa + t0,
                    end_angle_rad: sa + t1,
                },
            });
        }
    }

    for &(t0, t1) in &occluded_ang {
        if t1 - t0 <= 1.0e-4 {
            continue;
        }
        *needs_hidden = true;
        out.push(CadEntity {
            common: hidden_common.clone(),
            kind: CadEntityKind::Arc {
                center: [cx, cy, z],
                radius: r - hw,
                start_angle_rad: sa + t0,
                end_angle_rad: sa + t1,
            },
        });
        out.push(CadEntity {
            common: hidden_common.clone(),
            kind: CadEntityKind::Arc {
                center: [cx, cy, z],
                radius: r + hw,
                start_angle_rad: sa + t0,
                end_angle_rad: sa + t1,
            },
        });
    }
    Some(out)
}

fn normalize_intervals(min_t: f64, max_t: f64, intervals: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut clipped: Vec<(f64, f64)> = intervals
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
    clipped.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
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
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aec::bitstream::AecBitStreamWriter;

    fn write_prop_map_header(w: &mut AecBitStreamWriter, props: &[(&str, i32, PropVal)]) {
        // kernel_ver = 6 -> unit_scale, base_elev, assoc_mask=0, prop_table=0, prop_map
        w.write_rc(6);
        w.write_bd(100.0); // unit_scale
        w.write_bd(0.0); // base_elev
        w.write_rc(0); // assoc_mask
        w.write_bl(0); // prop_table count
        w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
        for (k, tag, val) in props {
            w.write_string(k);
            w.write_bl(*tag);
            match val {
                PropVal::I32(v) => w.write_bl(*v),
                PropVal::F64(v) => w.write_bd(*v),
                PropVal::Pt3(p) => w.write_3bd(*p),
            }
        }
        w.write_string("TDBXDATAMAP_BLOCK_END_");
    }

    enum PropVal {
        I32(i32),
        F64(f64),
        Pt3([f64; 3]),
    }

    fn write_empty_pipe_base(w: &mut AecBitStreamWriter) {
        // AecInterfacesHeader ver=1 (<2 -> sub=0)
        w.write_bs(1);
        w.push_handle(0);
        w.push_handle(0);
        // AecPipeBaseHeader ver=2 (<3 -> sub=0)
        w.write_bs(2);
        w.write_bl(0); // n_ports
        w.write_bl(0); // n_links
    }

    fn write_pipe_proto(w: &mut AecBitStreamWriter, sp: [f64; 3], ep: [f64; 3]) {
        w.write_rc(1); // proto ver=1 (<2)
        w.write_rc(0);
        w.write_rc(0);
        w.write_rc(0);
        w.write_3bd(sp);
        w.write_3bd(ep);
        w.write_bd(0.0);
        w.write_string("J");
        w.push_handle(0);
        w.write_rc(0);
        w.push_handle(0);
        w.write_rc(0);
        w.write_rc(0); // n1
        w.write_rc(0);
        w.write_rc(0); // n2
        w.push_handle(0);
        w.push_handle(0);
        w.write_bd(0.0);
        w.write_3bd([0.0, 0.0, 1.0]);
        w.write_bit(0);
    }

    #[test]
    fn hvac_duct_cable_tray_and_double_line_pipe_expand_expected_geometry() {
        let doc = CadDocument::new("dxf");
        let common = CadEntityCommon {
            handle: 0x300,
            ..CadEntityCommon::default()
        };

        // 1. HvacDuct via AecPropertyMap
        let mut w_duct = AecBitStreamWriter::new(23, "ANSI_1252");
        write_prop_map_header(
            &mut w_duct,
            &[
                ("Start$point3d", 0x4005, PropVal::Pt3([0.0, 0.0, 3200.0])),
                ("End$point3d", 0x4005, PropVal::Pt3([4000.0, 0.0, 3200.0])),
                ("B$double", 5, PropVal::F64(600.0)),
                ("Single$int", 3, PropVal::I32(0)),
            ],
        );
        write_empty_pipe_base(&mut w_duct);
        w_duct.write_bs(2); // duct_ver
        let ent_duct = w_duct.finish(AecClassKind::HvacDuct.canonical_dxf_name());
        let mut r_duct = AecBitStreamReader::from_custom_entity(&ent_duct, "ANSI_1252");
        let MepParsedItem::Segment(duct_seg) = parse_mep_entity(
            AecClassKind::HvacDuct,
            &ent_duct,
            &mut r_duct,
            &common,
            &doc,
        )
        .unwrap() else {
            panic!("expected HvacDuct Segment");
        };
        assert_eq!(duct_seg.width, 600.0);
        assert!(duct_seg.is_double_line);
        let (duct_ents, needs_hidden) = emit_mep_segment_geometry(&duct_seg, &[(1500.0, 2500.0)]);
        assert!(
            needs_hidden,
            "occluded double-line duct must request HIDDEN linetype"
        );
        assert!(duct_ents
            .iter()
            .any(|e| e.common.color == CadColor::Aci(9) && e.common.linetype == "HIDDEN"));

        // 2. CableTray with rungs & ACI 5 centerline
        let mut w_tray = AecBitStreamWriter::new(23, "ANSI_1252");
        write_prop_map_header(
            &mut w_tray,
            &[
                ("Start$point3d", 0x4005, PropVal::Pt3([0.0, 0.0, 2800.0])),
                ("End$point3d", 0x4005, PropVal::Pt3([2000.0, 0.0, 2800.0])),
                ("B$double", 5, PropVal::F64(300.0)),
                ("ShowCntLine$int", 3, PropVal::I32(1)),
                ("SegShow$int", 3, PropVal::I32(1)),
                ("SegLen$double", 5, PropVal::F64(500.0)),
            ],
        );
        write_empty_pipe_base(&mut w_tray);
        w_tray.write_bs(1); // tray_ver
        let ent_tray = w_tray.finish(AecClassKind::CableTray.canonical_dxf_name());
        let mut r_tray = AecBitStreamReader::from_custom_entity(&ent_tray, "ANSI_1252");
        let MepParsedItem::Segment(tray_seg) = parse_mep_entity(
            AecClassKind::CableTray,
            &ent_tray,
            &mut r_tray,
            &common,
            &doc,
        )
        .unwrap() else {
            panic!("expected CableTray Segment");
        };
        let (tray_ents, _) = emit_mep_segment_geometry(&tray_seg, &[]);
        assert!(tray_ents.iter().any(|e| e.common.color == CadColor::Aci(5)));
        assert!(
            tray_ents.len() >= 7,
            "expected side rails + caps + centerline + rungs"
        );

        // 3. DoubleLinePipe with "$"-split upper/lower labels + vertical riser Pipe
        let mut w_dl = AecBitStreamWriter::new(23, "ANSI_1252");
        w_dl.write_rc(2);
        w_dl.write_bd(100.0);
        write_pipe_proto(&mut w_dl, [0.0, 0.0, 2500.0], [3000.0, 0.0, 2500.0]);
        w_dl.write_rc(2); // pipe_ver (<3)
        w_dl.write_bd(150.0);
        w_dl.write_bd(0.0);
        w_dl.write_bd(2500.0);
        w_dl.write_bd(2500.0);
        w_dl.write_bs(0);
        w_dl.write_string("DN150$i=0.005");
        w_dl.write_bd(0.5);
        w_dl.write_bd(100.0);
        w_dl.write_rc(2); // dl_ver (<3)
        w_dl.write_bd(168.0);
        w_dl.write_bd(6.0);
        w_dl.write_bs(0);
        let ent_dl = w_dl.finish(AecClassKind::DoubleLinePipe.canonical_dxf_name());
        let mut r_dl = AecBitStreamReader::from_custom_entity(&ent_dl, "ANSI_1252");
        let MepParsedItem::Segment(dl_seg) = parse_mep_entity(
            AecClassKind::DoubleLinePipe,
            &ent_dl,
            &mut r_dl,
            &common,
            &doc,
        )
        .unwrap() else {
            panic!("expected DoubleLinePipe Segment");
        };
        assert_eq!(dl_seg.label_top, "DN150");
        assert_eq!(dl_seg.label_bottom, "i=0.005");
        assert_eq!(dl_seg.width, 168.0);
    }

    #[test]
    fn corrupt_fitting_proxy_is_rejected_by_bounds_guard() {
        let doc = CadDocument::new("DWG");
        let common = CadEntityCommon::default();
        // Build a synthetic proxy graphics stream containing 8B header + opcode 6 (Polyline)
        // with an extreme 1e200 coordinate that must fail `validate_aec_entities`.
        let mut proxy = Vec::new();
        let total_len: u32 = 8 + 60;
        proxy.extend_from_slice(&total_len.to_le_bytes());
        proxy.extend_from_slice(&1u32.to_le_bytes());
        proxy.extend_from_slice(&60u32.to_le_bytes());
        proxy.extend_from_slice(&6i32.to_le_bytes());
        proxy.extend_from_slice(&2u32.to_le_bytes());
        for c in [0.0_f64, 0.0, 0.0, 1.0e200, 0.0, 0.0] {
            proxy.extend_from_slice(&c.to_le_bytes());
        }
        let decoded = ProxyGraphicsDecoder::decode(&proxy, &common, &doc);
        assert!(
            !decoded.entities.is_empty(),
            "synthetic proxy stream should decode a polyline entity"
        );
        assert!(
            validate_aec_entities(&decoded.entities).is_err(),
            "1e200 proxy entity must fail validate_aec_entities"
        );

        let custom = CadCustomEntity {
            dxf_class_name: AecClassKind::DuctElbow.canonical_dxf_name().to_string(),
            proxy_graphics: proxy,
            ..CadCustomEntity::default()
        };
        let mut r = AecBitStreamReader::from_custom_entity(&custom, "ANSI_1252");
        // Empty entity_bits causes native parse_fitting fallback to return Err instead of
        // returning the corrupt 1e200 proxy entities!
        assert!(
            parse_mep_entity(AecClassKind::DuctElbow, &custom, &mut r, &common, &doc).is_err(),
            "corrupt fitting proxy must not be returned by parse_mep_entity"
        );
    }

    #[test]
    fn pipe_fitting_multiport_substream_emits_arms_ticks_and_vertical_riser() {
        let doc = CadDocument::new("DWG");
        let common = CadEntityCommon::default();
        let mut w = AecBitStreamWriter::new(23, "ANSI_1252");
        w.write_rc(2);
        w.write_bd(100.0);
        // base_ver = 0 (<= 1), fitting_type = 3 (tee), port_count = 3 (2 horiz + 1 vertical riser)
        w.write_rc(0);
        w.write_rc(3);
        w.write_rc(3);
        let ports = [
            ([1200.0, 800.0, 0.0], [1.0, 0.0, 0.0]),
            ([800.0, 800.0, 0.0], [-1.0, 0.0, 0.0]),
            ([1000.0, 800.0, 200.0], [0.0, 0.0, 1.0]),
        ];
        for (pt, dir) in ports {
            w.write_rc(1); // port_ver = 1 (<= 3 -> zero-key unencrypted)
            w.write_rc(100); // dia
            w.write_rc(0); // role
            w.write_rc(1); // sys_idx
            w.write_rc(0); // flags
            w.write_string("P");
            w.push_handle(0);
            w.write_3bd(pt);
            w.write_3bd(dir);
        }
        w.write_string("DN100");
        w.write_rc(1); // fit_ver = 1 (<= 2 -> unencrypted entity-key sub-reader)
        w.write_3bd([1000.0, 800.0, 0.0]);

        let custom = w.finish(AecClassKind::PipeFitting.canonical_dxf_name());
        let mut r = AecBitStreamReader::from_custom_entity(&custom, "ANSI_1252");
        let MepParsedItem::Entities { entities, .. } =
            parse_mep_entity(AecClassKind::PipeFitting, &custom, &mut r, &common, &doc).unwrap()
        else {
            panic!("expected PipeFitting Entities");
        };
        let lines = entities
            .iter()
            .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
            .count();
        let circles = entities
            .iter()
            .filter(|e| matches!(e.kind, CadEntityKind::Circle { .. }))
            .count();
        assert_eq!(
            lines, 4,
            "2 horizontal ports must emit 2 arms + 2 end ticks"
        );
        assert_eq!(circles, 1, "vertical riser port must emit 1 riser circle");
    }
}
