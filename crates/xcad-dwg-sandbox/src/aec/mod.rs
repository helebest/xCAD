//! Architectural & MEP custom entity bitstream expansion and spatial topology engine.
//!
//! Expands all 28+ architectural & MEP custom entity families directly from DWG/DXF
//! bitstreams, solves wall-opening/column clipping and `rstar` 2D R-Tree MEP crossings
//! once per `CadBlock` / `CadLayout`, and automatically falls back to `ProxyGraphicsDecoder`
//! on DXF-format payloads (`original_data_format == 1`), unsupported versions (`kernel_ver > 12`
//! or `sub_ver > 19`), or malformed/truncated bitstreams.

pub mod arch;
pub mod bitstream;
pub mod cipher;
pub mod class_registry;
pub mod mep;
pub mod sheet;
pub mod standard_aec;
pub mod topology;

use arch::parse_arch_entity_with_proxy;
pub use arch::{
    materialize_arch_standalone, parse_arch_entity, ArchParsedItem, ColumnDescriptor,
    CornerWindowDescriptor, CurtainWallSpec, OpeningDescriptor, WallDescriptor, MAX_BLOCK_DEPTH,
};
pub use bitstream::{AecBitStreamReader, AecCurveLoop2d, AecCurveVertex2d, AecError};
pub use cipher::{
    AecCipherCursor, AecEntityHeader, AecFittingBaseHeader, AecInterfacesHeader, AecPipeBaseHeader,
    AecPipeProtoHeader, AecPolyCurveHeader, AecPolyPathHeader, AecPropValue, AecPropertyMap,
    AecPropertyTable, AecStairHeader, AecSymbWithTextHeader, MAX_CIPHER_SUB_VER, MAX_KERNEL_VER,
};
pub use class_registry::{AecClassKind, StandardAecClassKind, StandardAecGroup};
pub use mep::{
    materialize_mep_standalone, parse_mep_entity, MepParsedItem, MepSegmentDescriptor,
    MepSystemKind,
};
pub use sheet::{
    is_ephemeral_sheet_em_handle, lookup_cjk_advance_norm, parse_sheet,
    EPHEMERAL_SHEET_EM_HANDLE_END, EPHEMERAL_SHEET_EM_HANDLE_START,
};
pub use standard_aec::{
    emit_std_circle_wall_geometry, emit_std_wall_geometry, try_extract_std_opening_cutout,
    StandardAecBitWriter, StandardAecEngine, StandardAecReader, StandardArchParsed,
    StandardCircleWallDescriptor, StandardDecodeOutcome, StandardEngineDecodeResult,
    StandardEngineItem, StandardMepParsed, StandardOpeningCutout, StandardStreamRemainders,
    StandardWallDescriptor,
};
pub use topology::{
    solve_arch_topology, solve_arch_topology_indexed, solve_mep_topology,
    solve_mep_topology_indexed, IndexedArchTopologyOutput, IndexedMepTopologyOutput,
    TopologyOutput, MAX_MEP_CANDIDATES_PER_SEG, MAX_MEP_RTREE_SEGMENTS, MAX_MEP_TOTAL_PAIR_CHECKS,
    MAX_OCCLUDED_INTERVALS_PER_SEG, MEP_ELEVATION_DIFF_EPS,
};

use crate::ir::{
    CadCustomEntity, CadDocument, CadEntity, CadEntityKind, CadLinetype, CadLinetypeElement,
    CadTextStyle, CadTextStyleFontFlags, CadTextStyleMeta,
};
use crate::proxy_graphics::{has_drawable_proxy_graphics, ProxyGraphicsDecoder};
use std::collections::{BTreeMap, HashSet};

/// Options controlling custom entity expansion routing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AecExpandOptions {
    /// When `true`, bypasses the `$O(k)` drawable proxy-graphics fast-path for registered
    /// [`StandardAecClassKind`] entities so parametric bitstream decoding & 3-stream
    /// zero-remainder verification run unconditionally (used in golden tests and corpus audits).
    pub force_parametric: bool,
}

/// Custom-entity routing and 3-stream zero-remainder diagnostics collected during document expansion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AecExpandTelemetry {
    pub total_custom_proxies: usize,
    pub proxy_fastpath: usize,
    pub native_parametric: usize,
    pub empty_by_spec: usize,
    pub empty_no_proxy: usize,
    pub std_decoded: usize,
    pub std_zero_rem: usize,
}

impl AecExpandTelemetry {
    fn merge(&mut self, other: Self) {
        self.total_custom_proxies += other.total_custom_proxies;
        self.proxy_fastpath += other.proxy_fastpath;
        self.native_parametric += other.native_parametric;
        self.empty_by_spec += other.empty_by_spec;
        self.empty_no_proxy += other.empty_no_proxy;
        self.std_decoded += other.std_decoded;
        self.std_zero_rem += other.std_zero_rem;
    }
}

/// Cumulative safety cap on total expanded entities retained across all blocks and layouts
/// during a single `expand_document_custom_entities` pass.
pub const MAX_DOCUMENT_EXPANDED_ENTITIES: usize = 500_000;

/// Standalone single-entity expansion result (used by callers and property tests).
#[derive(Clone, Debug, Default)]
pub struct AecExpandOutput {
    pub entities: Vec<CadEntity>,
    pub synthetic_styles: Vec<CadTextStyle>,
    pub synthetic_style_meta: BTreeMap<String, CadTextStyleMeta>,
    pub synthetic_style_font_flags: BTreeMap<String, CadTextStyleFontFlags>,
    pub used_proxy_fallback: bool,
}

#[derive(Default)]
struct SyntheticStyleAccum {
    styles: Vec<CadTextStyle>,
    style_meta: BTreeMap<String, CadTextStyleMeta>,
    style_font_flags: BTreeMap<String, CadTextStyleFontFlags>,
}

impl SyntheticStyleAccum {
    fn extend_from_proxy(
        &mut self,
        styles: &mut Vec<CadTextStyle>,
        meta: BTreeMap<String, CadTextStyleMeta>,
        flags: BTreeMap<String, CadTextStyleFontFlags>,
    ) {
        self.styles.append(styles);
        for (k, v) in meta {
            self.style_meta.entry(k).or_insert(v);
        }
        for (k, v) in flags {
            self.style_font_flags.entry(k).or_insert(v);
        }
    }

    fn merge(&mut self, mut other: Self) {
        self.extend_from_proxy(&mut other.styles, other.style_meta, other.style_font_flags);
    }
}

/// Expands a single `CadEntityKind::CustomProxy` entity using the native AEC bitstream
/// engine, falling back automatically to [`ProxyGraphicsDecoder`] whenever
/// `original_data_format == 1`, `kernel_ver > 12`, `sub_ver > 19`, unknown class,
/// or bitstream decoding fails.
#[must_use]
pub fn expand_custom_entity(ent: &CadEntity, doc: &CadDocument) -> AecExpandOutput {
    expand_custom_entity_with_options(ent, doc, &AecExpandOptions::default())
}

/// Expands a single `CadEntityKind::CustomProxy` entity with explicit [`AecExpandOptions`].
#[must_use]
pub fn expand_custom_entity_with_options(
    ent: &CadEntity,
    doc: &CadDocument,
    opts: &AecExpandOptions,
) -> AecExpandOutput {
    let CadEntityKind::CustomProxy(ref custom) = ent.kind else {
        return AecExpandOutput {
            entities: vec![ent.clone()],
            ..AecExpandOutput::default()
        };
    };

    if let Some(std_kind) = StandardAecClassKind::from_dxf_name(&custom.dxf_class_name) {
        let has_pg = has_drawable_proxy_graphics(&custom.proxy_graphics);
        if !opts.force_parametric && has_pg {
            let decoded = ProxyGraphicsDecoder::decode(&custom.proxy_graphics, &ent.common, doc);
            if !decoded.entities.is_empty() {
                return AecExpandOutput {
                    entities: decoded.entities,
                    synthetic_styles: decoded.synthetic_styles,
                    synthetic_style_meta: decoded.synthetic_style_meta,
                    synthetic_style_font_flags: decoded.synthetic_style_font_flags,
                    used_proxy_fallback: true,
                };
            }
        }
        if let Ok(res) = StandardAecEngine::decode(std_kind, custom, &ent.common, doc) {
            match res.item {
                StandardEngineItem::Arch(StandardArchParsed::Wall(w)) => {
                    return AecExpandOutput {
                        entities: emit_std_wall_geometry(&w, &[]),
                        ..AecExpandOutput::default()
                    };
                }
                StandardEngineItem::Arch(StandardArchParsed::CircleWall(cw)) => {
                    return AecExpandOutput {
                        entities: emit_std_circle_wall_geometry(&cw, &[]),
                        ..AecExpandOutput::default()
                    };
                }
                StandardEngineItem::Arch(StandardArchParsed::PolyWall(segs)) => {
                    let mut entities = Vec::new();
                    for seg in &segs {
                        entities.extend(emit_std_wall_geometry(seg, &[]));
                    }
                    return AecExpandOutput {
                        entities,
                        ..AecExpandOutput::default()
                    };
                }
                StandardEngineItem::Arch(StandardArchParsed::Opening { entities, .. })
                | StandardEngineItem::Arch(StandardArchParsed::MText { entities, .. })
                | StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    StandardDecodeOutcome::Handled(entities),
                ))
                | StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    StandardDecodeOutcome::Handled(entities),
                )) => {
                    return AecExpandOutput {
                        entities,
                        ..AecExpandOutput::default()
                    };
                }
                StandardEngineItem::Mep(StandardMepParsed::Segment(seg)) => {
                    let (entities, _) = mep::emit_mep_segment_geometry(&seg, &[]);
                    return AecExpandOutput {
                        entities,
                        ..AecExpandOutput::default()
                    };
                }
                StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    StandardDecodeOutcome::EmptyBySpec,
                ))
                | StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    StandardDecodeOutcome::EmptyBySpec,
                )) => {
                    return AecExpandOutput::default();
                }
                StandardEngineItem::Arch(StandardArchParsed::Outcome(
                    StandardDecodeOutcome::Unhandled,
                ))
                | StandardEngineItem::Mep(StandardMepParsed::Outcome(
                    StandardDecodeOutcome::Unhandled,
                )) => {
                    if opts.force_parametric && has_pg {
                        return decode_proxy_fallback(custom, ent, doc);
                    }
                    return AecExpandOutput::default();
                }
            }
        }
        if has_pg {
            return decode_proxy_fallback(custom, ent, doc);
        }
        return AecExpandOutput::default();
    }

    if custom.original_data_format == 0 && !custom.entity_bits.is_empty() {
        if let Some(kind) = AecClassKind::from_dxf_name(&custom.dxf_class_name) {
            let mut reader = AecBitStreamReader::from_custom_entity(custom, &doc.header.codepage);
            if kind.is_mep() {
                if let Ok(parsed) = parse_mep_entity(kind, custom, &mut reader, &ent.common, doc) {
                    let out = materialize_mep_standalone(&parsed);
                    if !out.entities.is_empty() {
                        return out;
                    }
                }
            } else if let Ok(parsed) = parse_arch_entity_with_proxy(
                kind,
                &mut reader,
                &ent.common,
                doc,
                custom.proxy_graphics.len() > 8,
            ) {
                let entities = materialize_arch_standalone(&parsed);
                if !entities.is_empty() {
                    return AecExpandOutput {
                        entities,
                        ..AecExpandOutput::default()
                    };
                }
            }
        }
    }

    // Automatic fallback to 39-opcode ProxyGraphicsDecoder.
    decode_proxy_fallback(custom, ent, doc)
}

fn decode_proxy_fallback(
    custom: &CadCustomEntity,
    ent: &CadEntity,
    doc: &CadDocument,
) -> AecExpandOutput {
    if custom.proxy_graphics.len() > 8 {
        let decoded = ProxyGraphicsDecoder::decode(&custom.proxy_graphics, &ent.common, doc);
        if !decoded.entities.is_empty() {
            return AecExpandOutput {
                entities: decoded.entities,
                synthetic_styles: decoded.synthetic_styles,
                synthetic_style_meta: decoded.synthetic_style_meta,
                synthetic_style_font_flags: decoded.synthetic_style_font_flags,
                used_proxy_fallback: true,
            };
        }
    }
    AecExpandOutput::default()
}

/// Returns `true` if `ent` represents drawable block content (i.e. anything other than an
/// unexpandable or non-graphical `CustomProxy` without drawable proxy graphics).
#[inline]
pub(crate) fn entity_is_drawable_block_content(ent: &CadEntity) -> bool {
    match &ent.kind {
        CadEntityKind::CustomProxy(c) => {
            if has_drawable_proxy_graphics(&c.proxy_graphics) {
                return true;
            }
            if AecClassKind::from_dxf_name(&c.dxf_class_name).is_some() {
                return true;
            }
            if let Some(std_kind) = StandardAecClassKind::from_dxf_name(&c.dxf_class_name) {
                return !c.entity_bits.is_empty()
                    && std_kind.group() != StandardAecGroup::NonGraphicalShellG3;
            }
            false
        }
        _ => true,
    }
}

/// Expands all custom and proxy entities across every `CadBlock` and `CadLayout` in `doc`,
/// executing wall-opening/column clipping and `rstar` MEP crossing resolution ONCE per block
/// definition and ONCE per layout, preserving source draw order, bounding cumulative expanded
/// entities to `MAX_DOCUMENT_EXPANDED_ENTITIES`, and auto-registering the `"HIDDEN"` linetype
/// if any lower MEP crossing switches to dashed hidden lines.
pub fn expand_document_custom_entities(doc: &mut CadDocument) {
    let _ = expand_document_custom_entities_with_options(doc, &AecExpandOptions::default());
}

/// Expands all custom and proxy entities across every `CadBlock` and `CadLayout` in `doc` using
/// explicit [`AecExpandOptions`], returning routing and 3-stream zero-remainder telemetry.
pub fn expand_document_custom_entities_with_options(
    doc: &mut CadDocument,
    opts: &AecExpandOptions,
) -> AecExpandTelemetry {
    let mut telemetry = AecExpandTelemetry::default();
    let has_any_custom = doc.blocks.values().any(|b| {
        b.entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::CustomProxy(_)))
    }) || doc.layouts.iter().any(|l| {
        l.entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::CustomProxy(_)))
    });

    if !has_any_custom {
        return telemetry;
    }

    // Track layout block names so we solve each layout once and sync its mirror block without double work.
    let layout_block_names: HashSet<String> = doc
        .layouts
        .iter()
        .map(|l| l.block_name.to_ascii_uppercase())
        .collect();

    let entity_needs_full_blocks = |e: &CadEntity| -> bool {
        matches!(
            &e.kind,
            CadEntityKind::CustomProxy(c)
                if AecClassKind::from_dxf_name(&c.dxf_class_name) == Some(AecClassKind::Sheet)
                    || ((opts.force_parametric || !has_drawable_proxy_graphics(&c.proxy_graphics))
                        && matches!(
                            StandardAecClassKind::from_dxf_name(&c.dxf_class_name),
                            Some(
                                StandardAecClassKind::HvacDuctValve
                                    | StandardAecClassKind::HvacTerminal
                                    | StandardAecClassKind::HvacWaterEquipment
                                    | StandardAecClassKind::HvacAxialFan
                            )
                        ))
        )
    };
    let entity_needs_block_presence = |e: &CadEntity| -> bool {
        matches!(
            &e.kind,
            CadEntityKind::CustomProxy(c)
                if matches!(
                    AecClassKind::from_dxf_name(&c.dxf_class_name),
                    Some(AecClassKind::Opening | AecClassKind::GroupOpening)
                ) || ((opts.force_parametric || !has_drawable_proxy_graphics(&c.proxy_graphics))
                    && matches!(
                        StandardAecClassKind::from_dxf_name(&c.dxf_class_name),
                        Some(
                            StandardAecClassKind::LockedInsert
                                | StandardAecClassKind::PlumbingEquipment
                                | StandardAecClassKind::PlumbingValve
                                | StandardAecClassKind::HvacValve
                        )
                    ))
        )
    };
    let needs_full_blocks = doc
        .blocks
        .values()
        .any(|b| b.entities.iter().any(entity_needs_full_blocks))
        || doc
            .layouts
            .iter()
            .any(|l| l.entities.iter().any(entity_needs_full_blocks));
    let has_sheet = needs_full_blocks;
    let needs_block_presence = !has_sheet
        && (doc
            .blocks
            .values()
            .any(|b| b.entities.iter().any(entity_needs_block_presence))
            || doc
                .layouts
                .iter()
                .any(|l| l.entities.iter().any(entity_needs_block_presence)));
    let snapshot_blocks = if has_sheet {
        doc.blocks
            .iter()
            .filter(|(k, _)| !layout_block_names.contains(&k.to_ascii_uppercase()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    } else if needs_block_presence {
        doc.blocks
            .iter()
            .filter(|(k, _)| !layout_block_names.contains(&k.to_ascii_uppercase()))
            .map(|(k, v)| {
                (
                    k.clone(),
                    crate::ir::CadBlock {
                        name: v.name.clone(),
                        base_pt: v.base_pt,
                        entities: v
                            .entities
                            .iter()
                            .find(|e| entity_is_drawable_block_content(e))
                            .cloned()
                            .into_iter()
                            .collect(),
                    },
                )
            })
            .collect()
    } else {
        std::collections::BTreeMap::new()
    };

    // Read-only metadata snapshot for handle/codepage/layer/symbol-table lookups during expansion.
    let snapshot_doc = CadDocument {
        source_format: doc.source_format.clone(),
        header: doc.header.clone(),
        layers: doc.layers.clone(),
        linetypes: Vec::new(),
        styles: doc.styles.clone(),
        blocks: snapshot_blocks,
        layouts: Vec::new(),
        layer_table_order: doc.layer_table_order.clone(),
        linetype_table_order: doc.linetype_table_order.clone(),
        block_handle_names: doc.block_handle_names.clone(),
        style_handle_names: doc.style_handle_names.clone(),
        layer_handle_names: doc.layer_handle_names.clone(),
        image_defs: std::collections::BTreeMap::new(),
        insert_spatial_filters: std::collections::BTreeMap::new(),
        style_meta: doc.style_meta.clone(),
        linetype_complex_elements: std::collections::BTreeMap::new(),
        polyline_vertex_widths: std::collections::BTreeMap::new(),
        layout_meta: std::collections::BTreeMap::new(),
        style_font_flags: doc.style_font_flags.clone(),
        mtext_line_spacing: std::collections::BTreeMap::new(),
        em_height_text_handles: std::collections::BTreeSet::new(),
        embedded_rasters: Vec::new(),
    };

    let mut style_accum = SyntheticStyleAccum::default();
    let mut em_height_handles: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
    let mut mtext_spacings: std::collections::BTreeMap<u64, crate::ir::CadMTextLineSpacing> =
        std::collections::BTreeMap::new();
    let mut next_em_synth_handle: u64 = 0x7FFF_0000_0000_0001;
    let mut next_mtext_synth_handle: u64 = 0x7FFD_0000_0000_0001;
    let mut needs_hidden_linetype = false;
    let mut remaining_entity_budget = MAX_DOCUMENT_EXPANDED_ENTITIES;

    // 1. Expand & topology-solve every non-layout CadBlock definition ONCE.
    for (blk_name, blk) in &mut doc.blocks {
        if layout_block_names.contains(&blk_name.to_ascii_uppercase()) {
            continue;
        }
        let (blk_styles, hidden, blk_tel) = expand_entity_container(
            &mut blk.entities,
            &snapshot_doc,
            opts,
            &mut remaining_entity_budget,
            &mut em_height_handles,
            &mut next_em_synth_handle,
            &mut mtext_spacings,
            &mut next_mtext_synth_handle,
        );
        style_accum.merge(blk_styles);
        needs_hidden_linetype |= hidden;
        telemetry.merge(blk_tel);
    }

    // 2. Expand & topology-solve every CadLayout ONCE (and sync matching mirror block if present).
    for lay in &mut doc.layouts {
        let (lay_styles, hidden, lay_tel) = expand_entity_container(
            &mut lay.entities,
            &snapshot_doc,
            opts,
            &mut remaining_entity_budget,
            &mut em_height_handles,
            &mut next_em_synth_handle,
            &mut mtext_spacings,
            &mut next_mtext_synth_handle,
        );
        style_accum.merge(lay_styles);
        needs_hidden_linetype |= hidden;
        telemetry.merge(lay_tel);

        if let Some(mirror_blk) = doc.blocks.get_mut(&lay.block_name) {
            if lay.entities.len() <= remaining_entity_budget {
                remaining_entity_budget -= lay.entities.len();
                mirror_blk.entities = lay.entities.clone();
            } else {
                mirror_blk.entities.clear();
            }
        }
    }

    doc.em_height_text_handles.extend(em_height_handles);
    doc.mtext_line_spacing.extend(mtext_spacings);

    // 3. Register any synthesized text styles, GDI TrueType metadata, and bold/italic flags.
    for st in style_accum.styles {
        if !doc
            .styles
            .iter()
            .any(|existing| existing.name.eq_ignore_ascii_case(&st.name))
        {
            doc.styles.push(st);
        }
    }
    for (key, meta) in style_accum.style_meta {
        doc.style_meta.entry(key).or_insert(meta);
    }
    for (key, flags) in style_accum.style_font_flags {
        doc.style_font_flags.entry(key).or_insert(flags);
    }

    // 4. Auto-register "HIDDEN" linetype on CadDocument if absent and requested by MEP crossings.
    if needs_hidden_linetype {
        ensure_hidden_linetype(doc);
    }
    telemetry
}

fn ensure_hidden_linetype(doc: &mut CadDocument) {
    if !doc
        .linetypes
        .iter()
        .any(|lt| lt.name.eq_ignore_ascii_case("HIDDEN"))
    {
        doc.linetypes.push(CadLinetype {
            name: "HIDDEN".to_string(),
            pattern_length: 9.525,
            elements: vec![
                CadLinetypeElement {
                    length: 6.35,
                    complex_flag: 0,
                },
                CadLinetypeElement {
                    length: -3.175,
                    complex_flag: 0,
                },
            ],
        });
    }
    if !doc
        .linetype_table_order
        .iter()
        .any(|name| name.eq_ignore_ascii_case("HIDDEN"))
    {
        doc.linetype_table_order.push("HIDDEN".to_string());
    }
}

enum ContainerSlot {
    Direct(Vec<CadEntity>),
    Wall { idx: usize, orig: CadEntity },
    Opening { idx: usize, orig: CadEntity },
    CornerWindow { idx: usize, orig: CadEntity },
    Column { idx: usize, orig: CadEntity },
    MepSegment { idx: usize, orig: CadEntity },
    StdWall { idx: usize },
    StdCircleWall { idx: usize },
    StdPolyWall { start: usize, len: usize },
}

fn push_with_budget(dst: &mut Vec<CadEntity>, src: Vec<CadEntity>, remaining_budget: &mut usize) {
    if *remaining_budget == 0 || src.is_empty() {
        return;
    }
    if src.len() <= *remaining_budget {
        *remaining_budget -= src.len();
        dst.extend(src);
    } else {
        let take = *remaining_budget;
        *remaining_budget = 0;
        dst.extend(src.into_iter().take(take));
    }
}

#[allow(clippy::too_many_arguments)]
fn expand_entity_container(
    entities: &mut Vec<CadEntity>,
    doc: &CadDocument,
    opts: &AecExpandOptions,
    remaining_budget: &mut usize,
    em_height_handles: &mut std::collections::BTreeSet<u64>,
    next_em_synth_handle: &mut u64,
    mtext_spacings: &mut std::collections::BTreeMap<u64, crate::ir::CadMTextLineSpacing>,
    next_mtext_synth_handle: &mut u64,
) -> (SyntheticStyleAccum, bool, AecExpandTelemetry) {
    let mut telemetry = AecExpandTelemetry::default();
    if !entities
        .iter()
        .any(|e| matches!(e.kind, CadEntityKind::CustomProxy(_)))
    {
        *remaining_budget = remaining_budget.saturating_sub(entities.len());
        return (SyntheticStyleAccum::default(), false, telemetry);
    }

    let old = core::mem::take(entities);
    let mut slots: Vec<ContainerSlot> = Vec::with_capacity(old.len());
    let mut styles = SyntheticStyleAccum::default();

    let mut walls = Vec::new();
    let mut openings = Vec::new();
    let mut corner_windows = Vec::new();
    let mut columns = Vec::new();
    let mut mep_segments = Vec::new();
    let mut std_walls: Vec<StandardWallDescriptor> = Vec::new();
    let mut std_circle_walls: Vec<StandardCircleWallDescriptor> = Vec::new();
    let mut std_opening_cutouts: Vec<StandardOpeningCutout> = Vec::new();

    for ent in old {
        let CadEntityKind::CustomProxy(ref custom) = ent.kind else {
            slots.push(ContainerSlot::Direct(vec![ent]));
            continue;
        };

        if *remaining_budget == 0 {
            break;
        }
        telemetry.total_custom_proxies += 1;

        // 1. Standard non-obfuscated AEC 54-class hybrid routing ($O(k)$ proxy gate + StandardAecEngine).
        if let Some(std_kind) = StandardAecClassKind::from_dxf_name(&custom.dxf_class_name) {
            let has_pg = has_drawable_proxy_graphics(&custom.proxy_graphics);
            if !opts.force_parametric && has_pg {
                // Pre-extract Opening cutout even on proxy fast-path so parametrically decoded
                // walls in the same container still clip around this door/window.
                if std_kind == StandardAecClassKind::Opening {
                    if let Some(cutout) = try_extract_std_opening_cutout(
                        custom,
                        &doc.header.codepage,
                        &ent.common,
                        doc,
                    ) {
                        std_opening_cutouts.push(cutout);
                    }
                }
                let mut decoded =
                    ProxyGraphicsDecoder::decode(&custom.proxy_graphics, &ent.common, doc);
                if !decoded.entities.is_empty() {
                    telemetry.proxy_fastpath += 1;
                    styles.extend_from_proxy(
                        &mut decoded.synthetic_styles,
                        decoded.synthetic_style_meta,
                        decoded.synthetic_style_font_flags,
                    );
                    slots.push(ContainerSlot::Direct(decoded.entities));
                    continue;
                }
            }

            let decode_res = StandardAecEngine::decode(std_kind, custom, &ent.common, doc);
            match decode_res {
                Ok(res) => {
                    let is_unhandled = matches!(
                        res.item,
                        StandardEngineItem::Arch(StandardArchParsed::Outcome(
                            StandardDecodeOutcome::Unhandled
                        )) | StandardEngineItem::Mep(StandardMepParsed::Outcome(
                            StandardDecodeOutcome::Unhandled
                        ))
                    );
                    if !is_unhandled {
                        telemetry.std_decoded += 1;
                        if res.remainders.is_zero_bit_remainder() {
                            telemetry.std_zero_rem += 1;
                        }
                    }
                    match res.item {
                        StandardEngineItem::Arch(StandardArchParsed::Wall(w)) => {
                            let idx = std_walls.len();
                            std_walls.push(*w);
                            telemetry.native_parametric += 1;
                            slots.push(ContainerSlot::StdWall { idx });
                        }
                        StandardEngineItem::Arch(StandardArchParsed::CircleWall(cw)) => {
                            let idx = std_circle_walls.len();
                            std_circle_walls.push(*cw);
                            telemetry.native_parametric += 1;
                            slots.push(ContainerSlot::StdCircleWall { idx });
                        }
                        StandardEngineItem::Arch(StandardArchParsed::PolyWall(segs)) => {
                            let start = std_walls.len();
                            let len = segs.len();
                            std_walls.extend(segs);
                            telemetry.native_parametric += 1;
                            slots.push(ContainerSlot::StdPolyWall { start, len });
                        }
                        StandardEngineItem::Arch(StandardArchParsed::Opening {
                            entities: ents,
                            cutout,
                        }) => {
                            std_opening_cutouts.push(cutout);
                            telemetry.native_parametric += 1;
                            slots.push(ContainerSlot::Direct(ents));
                        }
                        StandardEngineItem::Arch(StandardArchParsed::MText {
                            mut entities,
                            line_spacing,
                        }) => {
                            if let Some(ls) = line_spacing {
                                for item in &mut entities {
                                    if matches!(item.kind, CadEntityKind::MText { .. }) {
                                        if item.common.handle == 0 {
                                            item.common.handle = *next_mtext_synth_handle;
                                            *next_mtext_synth_handle =
                                                next_mtext_synth_handle.saturating_add(1);
                                        }
                                        mtext_spacings.insert(item.common.handle, ls);
                                    }
                                }
                            }
                            telemetry.native_parametric += 1;
                            slots.push(ContainerSlot::Direct(entities));
                        }
                        StandardEngineItem::Arch(StandardArchParsed::Outcome(
                            StandardDecodeOutcome::Handled(ents),
                        ))
                        | StandardEngineItem::Mep(StandardMepParsed::Outcome(
                            StandardDecodeOutcome::Handled(ents),
                        )) => {
                            telemetry.native_parametric += 1;
                            slots.push(ContainerSlot::Direct(ents));
                        }
                        StandardEngineItem::Mep(StandardMepParsed::Segment(seg)) => {
                            let idx = mep_segments.len();
                            mep_segments.push(*seg);
                            telemetry.native_parametric += 1;
                            slots.push(ContainerSlot::MepSegment {
                                idx,
                                orig: ent.clone(),
                            });
                        }
                        StandardEngineItem::Arch(StandardArchParsed::Outcome(
                            StandardDecodeOutcome::EmptyBySpec,
                        ))
                        | StandardEngineItem::Mep(StandardMepParsed::Outcome(
                            StandardDecodeOutcome::EmptyBySpec,
                        )) => {
                            telemetry.empty_by_spec += 1;
                        }
                        StandardEngineItem::Arch(StandardArchParsed::Outcome(
                            StandardDecodeOutcome::Unhandled,
                        ))
                        | StandardEngineItem::Mep(StandardMepParsed::Outcome(
                            StandardDecodeOutcome::Unhandled,
                        )) => {
                            if opts.force_parametric && has_pg {
                                let mut fallback = decode_proxy_fallback(custom, &ent, doc);
                                if !fallback.entities.is_empty() {
                                    telemetry.proxy_fastpath += 1;
                                    styles.extend_from_proxy(
                                        &mut fallback.synthetic_styles,
                                        fallback.synthetic_style_meta,
                                        fallback.synthetic_style_font_flags,
                                    );
                                    slots.push(ContainerSlot::Direct(fallback.entities));
                                    continue;
                                }
                            }
                            telemetry.empty_no_proxy += 1;
                        }
                    }
                    continue;
                }
                Err(_) => {
                    if has_pg {
                        let mut fallback = decode_proxy_fallback(custom, &ent, doc);
                        if !fallback.entities.is_empty() {
                            telemetry.proxy_fastpath += 1;
                            styles.extend_from_proxy(
                                &mut fallback.synthetic_styles,
                                fallback.synthetic_style_meta,
                                fallback.synthetic_style_font_flags,
                            );
                            slots.push(ContainerSlot::Direct(fallback.entities));
                            continue;
                        }
                    }
                    telemetry.empty_no_proxy += 1;
                    continue;
                }
            }
        }

        let mut handled_slot: Option<ContainerSlot> = None;
        let mut handled_used_proxy = false;
        if custom.original_data_format == 0 && !custom.entity_bits.is_empty() {
            if let Some(kind) = AecClassKind::from_dxf_name(&custom.dxf_class_name) {
                let mut reader =
                    AecBitStreamReader::from_custom_entity(custom, &doc.header.codepage);
                if kind.is_mep() {
                    if let Ok(parsed) =
                        parse_mep_entity(kind, custom, &mut reader, &ent.common, doc)
                    {
                        match parsed {
                            MepParsedItem::Entities {
                                entities: ents,
                                mut synthetic_styles,
                                synthetic_style_meta,
                                synthetic_style_font_flags,
                                used_proxy_fallback,
                            } => {
                                if !ents.is_empty() {
                                    styles.extend_from_proxy(
                                        &mut synthetic_styles,
                                        synthetic_style_meta,
                                        synthetic_style_font_flags,
                                    );
                                    handled_used_proxy = used_proxy_fallback;
                                    handled_slot = Some(ContainerSlot::Direct(ents));
                                }
                            }
                            MepParsedItem::Segment(seg) => {
                                let idx = mep_segments.len();
                                mep_segments.push(*seg);
                                handled_slot = Some(ContainerSlot::MepSegment {
                                    idx,
                                    orig: ent.clone(),
                                });
                            }
                        }
                    }
                } else if let Ok(parsed) = parse_arch_entity_with_proxy(
                    kind,
                    &mut reader,
                    &ent.common,
                    doc,
                    custom.proxy_graphics.len() > 8,
                ) {
                    match parsed {
                        ArchParsedItem::Entities(mut ents) => {
                            if !ents.is_empty() {
                                if kind == AecClassKind::AecText {
                                    for item in &mut ents {
                                        if matches!(item.kind, CadEntityKind::Text { .. }) {
                                            if item.common.handle == 0 {
                                                item.common.handle = *next_em_synth_handle;
                                                *next_em_synth_handle =
                                                    next_em_synth_handle.saturating_add(1);
                                            }
                                            em_height_handles.insert(item.common.handle);
                                        }
                                    }
                                } else if kind == AecClassKind::Sheet {
                                    // Register only direct `emit_cell_text` labels (carrying the
                                    // Sheet's handle or the disjoint ephemeral 0x7FFE_... marker
                                    // for handleless Sheets), leaving grid lines and copied
                                    // `^B{BLOCK=...}` symbol-block `Text` at handle == 0 untouched.
                                    for item in &ents {
                                        if matches!(item.kind, CadEntityKind::Text { .. })
                                            && ((ent.common.handle != 0
                                                && item.common.handle == ent.common.handle)
                                                || sheet::is_ephemeral_sheet_em_handle(
                                                    item.common.handle,
                                                ))
                                        {
                                            em_height_handles.insert(item.common.handle);
                                        }
                                    }
                                }
                                handled_slot = Some(ContainerSlot::Direct(ents));
                            }
                        }
                        ArchParsedItem::MTextWithSpacing {
                            mut entities,
                            line_spacing,
                        } => {
                            if !entities.is_empty() {
                                if let Some(ls) = line_spacing {
                                    for item in &mut entities {
                                        if matches!(item.kind, CadEntityKind::MText { .. }) {
                                            if item.common.handle == 0 {
                                                item.common.handle = *next_mtext_synth_handle;
                                                *next_mtext_synth_handle =
                                                    next_mtext_synth_handle.saturating_add(1);
                                            }
                                            mtext_spacings.insert(item.common.handle, ls);
                                        }
                                    }
                                }
                                handled_slot = Some(ContainerSlot::Direct(entities));
                            }
                        }
                        ArchParsedItem::Wall(w) => {
                            let idx = walls.len();
                            walls.push(w);
                            handled_slot = Some(ContainerSlot::Wall {
                                idx,
                                orig: ent.clone(),
                            });
                        }
                        ArchParsedItem::Opening(o) => {
                            let idx = openings.len();
                            openings.push(o);
                            handled_slot = Some(ContainerSlot::Opening {
                                idx,
                                orig: ent.clone(),
                            });
                        }
                        ArchParsedItem::CornerWindow(cw) => {
                            let idx = corner_windows.len();
                            corner_windows.push(cw);
                            handled_slot = Some(ContainerSlot::CornerWindow {
                                idx,
                                orig: ent.clone(),
                            });
                        }
                        ArchParsedItem::Column(col) => {
                            let idx = columns.len();
                            columns.push(col);
                            handled_slot = Some(ContainerSlot::Column {
                                idx,
                                orig: ent.clone(),
                            });
                        }
                    }
                }
            }
        }

        if let Some(slot) = handled_slot {
            if handled_used_proxy {
                telemetry.proxy_fastpath += 1;
            } else {
                telemetry.native_parametric += 1;
            }
            slots.push(slot);
            continue;
        }

        // Fallback to 39-opcode ProxyGraphicsDecoder (gated by $O(k)$ drawable check).
        if has_drawable_proxy_graphics(&custom.proxy_graphics) {
            let mut fallback = decode_proxy_fallback(custom, &ent, doc);
            if !fallback.entities.is_empty() {
                telemetry.proxy_fastpath += 1;
                styles.extend_from_proxy(
                    &mut fallback.synthetic_styles,
                    fallback.synthetic_style_meta,
                    fallback.synthetic_style_font_flags,
                );
                slots.push(ContainerSlot::Direct(fallback.entities));
                continue;
            }
        }
        telemetry.empty_no_proxy += 1;
        // Preserve unexpanded opaque proxy metadata stub for callers/inspectors; the vectorizer
        // emits 0 primitives when `!has_drawable_proxy_graphics` (never synthesizes fake boxes).
        slots.push(ContainerSlot::Direct(vec![ent]));
    }

    let mut arch_out = if !walls.is_empty()
        || !openings.is_empty()
        || !corner_windows.is_empty()
        || !columns.is_empty()
    {
        solve_arch_topology_indexed(&walls, &openings, &corner_windows, &columns)
    } else {
        IndexedArchTopologyOutput::default()
    };

    let (mut mep_seg_entities, needs_hidden_linetype) = if !mep_segments.is_empty() {
        let mep_out = solve_mep_topology_indexed(&mep_segments);
        (mep_out.segment_entities, mep_out.needs_hidden_linetype)
    } else {
        (Vec::new(), false)
    };

    // Index StandardOpeningCutouts once in O(O) by `host_wall_id` plus unhosted fallback so
    // per-wall clipping runs in O(W + O) instead of O(W * O).
    let mut std_cutouts_by_wall: std::collections::HashMap<u64, Vec<&StandardOpeningCutout>> =
        std::collections::HashMap::new();
    let mut std_unhosted_cutouts: Vec<&StandardOpeningCutout> = Vec::new();
    for op in &std_opening_cutouts {
        if op.host_wall_id != 0 {
            std_cutouts_by_wall
                .entry(op.host_wall_id)
                .or_default()
                .push(op);
        } else {
            std_unhosted_cutouts.push(op);
        }
    }

    // Splice each item's materialized geometry back at its exact original draw-order slot,
    // falling back to ProxyGraphicsDecoder whenever a parsed descriptor yields 0 entities.
    let mut next = Vec::with_capacity(slots.len());
    for slot in slots {
        if *remaining_budget == 0 {
            break;
        }
        match slot {
            ContainerSlot::Direct(ents) => push_with_budget(&mut next, ents, remaining_budget),
            ContainerSlot::StdWall { idx } => {
                let wall = &std_walls[idx];
                let ents = match (
                    wall.handle != 0,
                    std_cutouts_by_wall.get(&wall.handle),
                    std_unhosted_cutouts.is_empty(),
                ) {
                    (true, Some(hosted), true) => emit_std_wall_geometry(wall, hosted),
                    (true, Some(hosted), false) => {
                        let mut combined =
                            Vec::with_capacity(hosted.len() + std_unhosted_cutouts.len());
                        combined.extend_from_slice(hosted);
                        combined.extend_from_slice(&std_unhosted_cutouts);
                        emit_std_wall_geometry(wall, &combined)
                    }
                    (_, None, false) => emit_std_wall_geometry(wall, &std_unhosted_cutouts),
                    _ => emit_std_wall_geometry(wall, &[]),
                };
                push_with_budget(&mut next, ents, remaining_budget);
            }
            ContainerSlot::StdCircleWall { idx } => {
                let cw = &std_circle_walls[idx];
                let ents = match (
                    cw.handle != 0,
                    std_cutouts_by_wall.get(&cw.handle),
                    std_unhosted_cutouts.is_empty(),
                ) {
                    (true, Some(hosted), true) => emit_std_circle_wall_geometry(cw, hosted),
                    (true, Some(hosted), false) => {
                        let mut combined =
                            Vec::with_capacity(hosted.len() + std_unhosted_cutouts.len());
                        combined.extend_from_slice(hosted);
                        combined.extend_from_slice(&std_unhosted_cutouts);
                        emit_std_circle_wall_geometry(cw, &combined)
                    }
                    (_, None, false) => emit_std_circle_wall_geometry(cw, &std_unhosted_cutouts),
                    _ => emit_std_circle_wall_geometry(cw, &[]),
                };
                push_with_budget(&mut next, ents, remaining_budget);
            }
            ContainerSlot::StdPolyWall { start, len } => {
                let mut combined_ents = Vec::new();
                for wall in &std_walls[start..start + len] {
                    let ents = match (
                        wall.handle != 0,
                        std_cutouts_by_wall.get(&wall.handle),
                        std_unhosted_cutouts.is_empty(),
                    ) {
                        (true, Some(hosted), true) => emit_std_wall_geometry(wall, hosted),
                        (true, Some(hosted), false) => {
                            let mut combined =
                                Vec::with_capacity(hosted.len() + std_unhosted_cutouts.len());
                            combined.extend_from_slice(hosted);
                            combined.extend_from_slice(&std_unhosted_cutouts);
                            emit_std_wall_geometry(wall, &combined)
                        }
                        (_, None, false) => emit_std_wall_geometry(wall, &std_unhosted_cutouts),
                        _ => emit_std_wall_geometry(wall, &[]),
                    };
                    combined_ents.extend(ents);
                }
                push_with_budget(&mut next, combined_ents, remaining_budget);
            }
            ContainerSlot::Wall { idx, orig } => {
                let ents = core::mem::take(&mut arch_out.wall_entities[idx]);
                splice_or_fallback(
                    ents,
                    orig,
                    doc,
                    &mut next,
                    &mut styles,
                    remaining_budget,
                    &mut telemetry,
                );
            }
            ContainerSlot::Opening { idx, orig } => {
                let ents = core::mem::take(&mut arch_out.opening_entities[idx]);
                splice_or_fallback(
                    ents,
                    orig,
                    doc,
                    &mut next,
                    &mut styles,
                    remaining_budget,
                    &mut telemetry,
                );
            }
            ContainerSlot::CornerWindow { idx, orig } => {
                let ents = core::mem::take(&mut arch_out.corner_window_entities[idx]);
                splice_or_fallback(
                    ents,
                    orig,
                    doc,
                    &mut next,
                    &mut styles,
                    remaining_budget,
                    &mut telemetry,
                );
            }
            ContainerSlot::Column { idx, orig } => {
                let ents = core::mem::take(&mut arch_out.column_entities[idx]);
                splice_or_fallback(
                    ents,
                    orig,
                    doc,
                    &mut next,
                    &mut styles,
                    remaining_budget,
                    &mut telemetry,
                );
            }
            ContainerSlot::MepSegment { idx, orig } => {
                let ents = core::mem::take(&mut mep_seg_entities[idx]);
                splice_or_fallback(
                    ents,
                    orig,
                    doc,
                    &mut next,
                    &mut styles,
                    remaining_budget,
                    &mut telemetry,
                );
            }
        }
    }

    *entities = next;
    (styles, needs_hidden_linetype, telemetry)
}

fn splice_or_fallback(
    ents: Vec<CadEntity>,
    orig: CadEntity,
    doc: &CadDocument,
    next: &mut Vec<CadEntity>,
    styles: &mut SyntheticStyleAccum,
    remaining_budget: &mut usize,
    telemetry: &mut AecExpandTelemetry,
) {
    if !ents.is_empty() {
        push_with_budget(next, ents, remaining_budget);
        return;
    }
    telemetry.native_parametric = telemetry.native_parametric.saturating_sub(1);
    if let CadEntityKind::CustomProxy(ref custom) = orig.kind {
        let mut fallback = decode_proxy_fallback(custom, &orig, doc);
        if !fallback.entities.is_empty() {
            telemetry.proxy_fastpath += 1;
            styles.extend_from_proxy(
                &mut fallback.synthetic_styles,
                fallback.synthetic_style_meta,
                fallback.synthetic_style_font_flags,
            );
            push_with_budget(next, fallback.entities, remaining_budget);
            return;
        }
    }
    telemetry.empty_no_proxy += 1;
    push_with_budget(next, vec![orig], remaining_budget);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aec::bitstream::AecBitStreamWriter;
    use crate::ir::{CadBlock, CadColor, CadEntityCommon, CadLayout};
    use proptest::prelude::*;

    fn build_proxy_graphics_line(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<u8> {
        // 8B header + 0x06 Polyline (8B rec hdr + 4B count=2 + 48B 2xPoint3d = 60B)
        let mut out = Vec::new();
        let total_len: u32 = 8 + 60;
        out.extend_from_slice(&total_len.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&60u32.to_le_bytes());
        out.extend_from_slice(&6i32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        for v in [x0, y0, 0.0, x1, y1, 0.0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    fn write_basic_hdr(w: &mut AecBitStreamWriter) {
        w.write_rc(2);
        w.write_bd(100.0);
    }

    fn write_prop_map_hdr(w: &mut AecBitStreamWriter, start: [f64; 3], end: [f64; 3], width: f64) {
        w.write_rc(6);
        w.write_bd(100.0);
        w.write_bd(0.0);
        w.write_rc(0);
        w.write_bl(0);
        w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
        w.write_string("Start$point3d");
        w.write_bl(0x4005);
        w.write_3bd(start);
        w.write_string("End$point3d");
        w.write_bl(0x4005);
        w.write_3bd(end);
        w.write_string("B$double");
        w.write_bl(5);
        w.write_bd(width);
        w.write_string("TDBXDATAMAP_BLOCK_END_");
    }

    fn write_pipe_base_empty(w: &mut AecBitStreamWriter) {
        w.write_bs(1);
        w.push_handle(0);
        w.push_handle(0);
        w.write_bs(2);
        w.write_bl(0);
        w.write_bl(0);
    }

    fn write_pipe_proto(w: &mut AecBitStreamWriter, sp: [f64; 3], ep: [f64; 3]) {
        w.write_rc(1);
        w.write_rc(0);
        w.write_rc(0);
        w.write_rc(0);
        w.write_3bd(sp);
        w.write_3bd(ep);
        w.write_bd(0.0);
        w.write_string("S");
        w.push_handle(0);
        w.write_rc(0);
        w.push_handle(0);
        w.write_rc(0);
        w.write_rc(0);
        w.write_rc(0);
        w.write_rc(0);
        w.push_handle(0);
        w.push_handle(0);
        w.write_bd(0.0);
        w.write_3bd([0.0, 0.0, 1.0]);
        w.write_bit(0);
    }

    fn synthesize_entity_for_kind(kind: AecClassKind) -> CadCustomEntity {
        let mut w = AecBitStreamWriter::new(23, "ANSI_1252");
        match kind {
            AecClassKind::Wall | AecClassKind::CurtainWall => {
                write_basic_hdr(&mut w);
                w.write_rc(3); // wall_ver=3 (<12)
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_3bd([3000.0, 0.0, 0.0]);
                w.write_bd(0.0);
                w.write_bl(0);
                w.write_bd(100.0);
                w.write_bd(100.0);
                w.write_bd(3000.0);
                w.write_rc(0);
                w.write_bs(0);
                w.write_rc(60);
                w.write_rc(0);
                w.write_bd(0.0);
                if kind == AecClassKind::CurtainWall {
                    w.write_rc(1);
                    w.write_rc(0);
                    for v in [60.0, 120.0, 50.0, 100.0, 24.0, 0.0] {
                        w.write_bd(v);
                    }
                    w.write_rc(3);
                    w.write_rc(2);
                }
            }
            AecClassKind::Opening | AecClassKind::GroupOpening => {
                write_basic_hdr(&mut w);
                w.write_rc(2);
                w.write_3bd([1500.0, 0.0, 0.0]);
                w.write_bd(900.0);
                w.write_bd(2100.0);
                w.write_bd(0.0);
                w.write_bd(50.0);
                w.write_rc(0);
                w.write_rc(0);
                w.write_bd(0.5);
                w.write_string("M0921");
                w.push_handle(0);
                w.push_handle(0);
                w.write_3bd([1.0, 0.0, 0.0]);
                w.push_handle(0);
            }
            AecClassKind::CornerWindow | AecClassKind::BandWindow => {
                write_basic_hdr(&mut w);
                w.write_rc(2);
                w.write_bl(0);
                w.write_3bd([0.0, 0.0, 0.0]);
                w.push_handle(0);
                w.push_handle(0);
                w.write_bd(1200.0);
                w.write_bd(1200.0);
                for _ in 0..7 {
                    w.write_bd(0.0);
                }
                w.write_string("ZC1");
                w.write_2rd([300.0, 300.0]);
            }
            AecClassKind::Column => {
                write_basic_hdr(&mut w);
                w.write_rc(2);
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_curve_loop_2d(
                    true,
                    &[
                        ([0.0, 0.0], 0.0),
                        ([400.0, 0.0], 0.0),
                        ([400.0, 400.0], 0.0),
                        ([0.0, 400.0], 0.0),
                    ],
                );
                w.write_bd(3000.0);
                w.write_rc(0);
                w.write_rc(0);
                w.write_rc(60);
            }
            AecClassKind::Slab => {
                write_basic_hdr(&mut w);
                w.write_rc(2);
                w.write_bd(120.0);
                w.write_bl(0);
                w.write_bd(0.0);
                w.write_curve_loop_2d(
                    true,
                    &[
                        ([0.0, 0.0], 0.0),
                        ([5000.0, 0.0], 0.0),
                        ([5000.0, 4000.0], 0.0),
                        ([0.0, 4000.0], 0.0),
                    ],
                );
                w.write_bs(0);
            }
            AecClassKind::AxisLabel => {
                write_basic_hdr(&mut w);
                w.write_rc(3);
                w.write_bs(0); // set_flags before sub_ver!
                w.push_handle(0);
                w.write_2rd([0.0, 0.0]);
                w.write_2rd([3000.0, 0.0]);
                w.write_bd(0.0);
                w.write_rc(1);
                w.write_bs(0);
                w.write_string("A");
                w.write_bd(0.0);
                w.write_bd(4.0);
                w.write_bd(5.0);
                w.write_bd(5.0);
                w.write_bd(3.5);
            }
            AecClassKind::Dimension2 | AecClassKind::Dimension => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_bd(400.0);
                w.write_bd(0.0);
                if kind == AecClassKind::Dimension {
                    w.write_bd(0.0);
                }
                w.push_handle(0);
                w.write_bs(1);
                w.write_bd(3600.0);
                w.write_bs(0);
            }
            AecClassKind::Elevation => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.push_handle(0);
                w.write_bd(3.0);
                w.write_rc(2);
                w.write_rc(0);
                w.write_2rd([0.0, 0.0]);
                w.write_string("");
                w.write_bd(3.6);
                w.write_bd(3.0);
            }
            AecClassKind::DrawingIndex => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.push_handle(0);
                w.write_bd(3.0);
                w.write_rc(1);
                w.write_2rd([0.0, 0.0]);
                w.write_bd(10.0);
                w.write_bd(0.0);
                w.write_string("1");
                w.write_string("A-02");
            }
            AecClassKind::Cut | AecClassKind::Rupture => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.write_curve_loop_2d(false, &[([0.0, 0.0], 0.0), ([1000.0, 0.0], 0.0)]);
                w.write_rc(2);
                w.write_bit(1);
            }
            AecClassKind::SymbSection => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.push_handle(0);
                w.write_bd(3.5);
                w.write_rc(1);
                w.write_bs(0);
                w.write_bd(8.0);
                w.write_bs(2);
                w.write_2rd([0.0, 0.0]);
                w.write_2rd([2000.0, 0.0]);
                w.write_string("1");
                w.write_2rd([0.0, 500.0]);
                w.write_2rd([2000.0, 500.0]);
            }
            AecClassKind::IndexPointer => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.push_handle(0);
                w.write_bd(3.0);
                w.write_rc(1);
                w.write_rc(0);
                w.write_2rd([0.0, 0.0]);
                w.write_2rd([1500.0, 1500.0]);
                w.write_bd(10.0);
                w.write_bd(400.0);
                w.write_bd(300.0);
                w.write_string("2");
                w.write_string("S-05");
                w.write_string("");
                w.write_string("");
            }
            AecClassKind::AutoStair | AecClassKind::RectStair => {
                write_basic_hdr(&mut w);
                w.write_rc(1); // PolyPath ver=1
                w.push_handle(0);
                w.write_rc(1); // stair ver=1 (AutoStair min_sub=1 -> sub_ver=0)
                if kind == AecClassKind::AutoStair {
                    w.write_rc(0); // sub_ver = 0
                }
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_bd(0.0);
                w.write_bd(3000.0);
                w.write_bd(280.0);
                w.write_bd(1200.0);
                w.write_bd(200.0);
                w.write_bs(8);
                w.write_bs(8);
                w.write_bd(1200.0);
                w.write_bd(1200.0);
                w.write_rc(0);
                w.write_rc(0);
                w.write_bd(60.0);
            }
            AecClassKind::ArcStair => {
                write_basic_hdr(&mut w);
                w.write_rc(1); // AecStairHeader ver=1
                w.write_bs(0);
                w.write_bd(3000.0);
                w.write_rc(10);
                w.write_rc(1); // ArcStair ver=1
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_bd(800.0);
                w.write_bd(2000.0);
                w.write_bd(0.0);
                w.write_bd(std::f64::consts::PI);
            }
            AecClassKind::LineStair => {
                write_basic_hdr(&mut w);
                w.write_rc(2); // AecStairHeader ver=2
                w.write_bs(0);
                w.write_bd(3000.0);
                w.write_rc(8);
                w.write_bd(280.0);
                w.write_bd(900.0);
                w.write_rc(1);
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_bd(0.0);
                w.write_bd(1200.0);
            }
            AecClassKind::AecText | AecClassKind::AecMText => {
                write_basic_hdr(&mut w);
                w.write_rc(2);
                w.push_handle(0);
                w.write_string("NOTE-1");
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_bd(350.0);
                w.write_bd(0.0);
                w.write_rc(5);
                w.write_rc(1); // background wipeout mask enabled
                if kind == AecClassKind::AecMText {
                    w.write_rc(1);
                    w.write_bd(2000.0);
                    w.write_bd(500.0);
                }
            }
            AecClassKind::BlockInsert => {
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_bits(3, 2);
                w.write_bd(0.0);
                w.write_be([0.0, 0.0, 1.0]);
                w.push_handle(0x700);
            }
            AecClassKind::MultiLeader => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.push_handle(0);
                w.write_bd(3.5);
                w.write_rc(1);
                w.write_rc(0);
                w.write_2rd([500.0, 500.0]);
                w.write_bd(15.0);
                w.write_rc(0);
                w.write_string("TOP");
                w.write_string("BOT");
                w.write_rc(1);
                w.write_2rd([0.0, 0.0]);
            }
            AecClassKind::DrawingName => {
                write_basic_hdr(&mut w);
                w.write_bs(2);
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_string("FLOOR PLAN");
                w.write_string("1:100");
                w.write_bd(0.0);
                w.write_bd(5.0);
                w.write_bd(3.5);
                w.write_bd(0.7);
                w.write_bd(0.7);
                w.push_handle(0);
                w.push_handle(0);
                w.write_bit(1);
                w.write_bs(1);
                w.write_bs(7);
                w.write_3bd([1000.0, 500.0, 0.0]);
            }
            AecClassKind::Arrow => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.push_handle(0);
                w.write_bd(3.0);
                w.write_rc(2);
                w.write_rc(1);
                w.write_string("UP");
                w.write_3bd([500.0, 150.0, 0.0]);
                w.write_curve_loop_2d(false, &[([0.0, 0.0], 0.0), ([1000.0, 0.0], 0.0)]);
                w.write_bd(3.0);
            }
            AecClassKind::HvacDuct => {
                write_prop_map_hdr(&mut w, [0.0, 0.0, 3200.0], [3000.0, 0.0, 3200.0], 500.0);
                write_pipe_base_empty(&mut w);
                w.write_bs(2);
            }
            AecClassKind::VentPipe => {
                write_basic_hdr(&mut w);
                write_pipe_proto(&mut w, [0.0, 0.0, 3000.0], [2000.0, 0.0, 3000.0]);
                w.write_rc(1);
                w.write_rc(0);
                w.write_bd(400.0);
                w.write_bd(250.0);
                w.write_bd(3000.0);
                w.write_bd(3000.0);
                w.write_bs(0);
                w.write_string("400x250");
            }
            AecClassKind::DuctElbow | AecClassKind::DuctTapered | AecClassKind::HvacFitting => {
                write_prop_map_hdr(&mut w, [0.0, 0.0, 3000.0], [500.0, 500.0, 3000.0], 400.0);
                w.write_bs(1);
                w.push_handle(0);
                w.push_handle(0);
                w.write_bs(2);
                w.push_handle(0);
            }
            AecClassKind::Pipe => {
                write_basic_hdr(&mut w);
                write_pipe_proto(&mut w, [0.0, 0.0, 2600.0], [2500.0, 0.0, 2600.0]);
                w.write_rc(2);
                w.write_bd(100.0);
                w.write_bd(0.0);
                w.write_bd(2600.0);
                w.write_bd(2600.0);
                w.write_bs(0);
                w.write_string("DN100");
                w.write_bd(0.5);
                w.write_bd(50.0);
            }
            AecClassKind::DoubleLinePipe => {
                write_basic_hdr(&mut w);
                write_pipe_proto(&mut w, [0.0, 0.0, 2600.0], [2500.0, 0.0, 2600.0]);
                w.write_rc(2);
                w.write_bd(150.0);
                w.write_bd(0.0);
                w.write_bd(2600.0);
                w.write_bd(2600.0);
                w.write_bs(0);
                w.write_string("DN150$J");
                w.write_bd(0.5);
                w.write_bd(50.0);
                w.write_rc(2);
                w.write_bd(168.0);
                w.write_bd(5.0);
                w.write_bs(0);
            }
            AecClassKind::CableTray => {
                write_prop_map_hdr(&mut w, [0.0, 0.0, 2900.0], [3000.0, 0.0, 2900.0], 300.0);
                write_pipe_base_empty(&mut w);
                w.write_bs(1);
            }
            AecClassKind::EFitting => {
                w.write_rc(6);
                w.write_bd(100.0);
                w.write_bd(0.0);
                w.write_rc(0);
                w.write_bl(0);
                w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
                w.write_string("Mid$point3d");
                w.write_bl(0x4005);
                w.write_3bd([0.0, 0.0, 2800.0]);
                w.write_string("connectPoint1$point3d");
                w.write_bl(0x4005);
                w.write_3bd([1000.0, 0.0, 2800.0]);
                w.write_string("connectPoint2$point3d");
                w.write_bl(0x4005);
                w.write_3bd([0.0, 1000.0, 2800.0]);
                w.write_string("B$double");
                w.write_bl(5);
                w.write_bd(300.0);
                w.write_string("TDBXDATAMAP_BLOCK_END_");
            }
            AecClassKind::Sheet => {
                write_basic_hdr(&mut w);
                w.write_rc(1); // sheet_ver = 1 (< 5 -> no top sub_ver)
                               // default CellAttr ver=1 (<3), mask=0
                w.write_rc(1);
                w.write_rc(0);
                // outer_border LineStyle ver=1 (<2), mode=0
                w.write_rc(1);
                w.write_rc(0);
                // inner_horiz LineStyle ver=1 (<2), mode=0
                w.write_rc(1);
                w.write_rc(0);
                // TitleHeader: Row(ver=1, LineStyle(1,0), row_type=0, row_h=8, extra=0), Cell(ver=1, merge=0, CellAttr(1,0), ""), ver=1, show_title=0
                w.write_rc(1);
                w.write_rc(1);
                w.write_rc(0);
                w.write_rc(0);
                w.write_bd(8.0);
                w.write_rc(0);
                w.write_rc(1);
                w.write_bs(0);
                w.write_rc(1);
                w.write_rc(0);
                w.write_string("");
                w.write_rc(1);
                w.write_rc(0);
                // n_cols = 1 (u8 for sheet_ver=1)
                w.write_rc(1);
                // Col ver=1: CellAttr(1,0), LineStyle(1,0), flags=0, width=20
                w.write_rc(1);
                w.write_rc(1);
                w.write_rc(0);
                w.write_rc(1);
                w.write_rc(0);
                w.write_rc(0);
                w.write_bd(20.0);
                // n_rows = 1 (u8)
                w.write_rc(1);
                // Row ver=1: LineStyle(1,0), row_type=0, row_h=8, extra=0
                w.write_rc(1);
                w.write_rc(1);
                w.write_rc(0);
                w.write_rc(0);
                w.write_bd(8.0);
                w.write_rc(0);
                // n_merged = 0 (u16)
                w.write_bs(0);
                // 1x Cell ver=1: merge=0, CellAttr(1,0), "A1"
                w.write_rc(1);
                w.write_bs(0);
                w.write_rc(1);
                w.write_rc(0);
                w.write_string("A1");
                // default_row_h, corner_mode, ins_pt, rot_rad
                w.write_bd(8.0);
                w.write_rc(1);
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_bd(0.0);
            }
            AecClassKind::Space => {
                write_basic_hdr(&mut w);
                w.write_rc(5);
                w.write_bs(0);
                w.write_3bd([5000.0, 5000.0, 0.0]);
                w.write_string("1001");
                w.write_string("ROOM");
                for _ in 0..10 {
                    w.write_bd(0.0);
                }
                w.write_curve_loop_2d(
                    true,
                    &[
                        ([0.0, 0.0], 0.0),
                        ([4000.0, 0.0], 0.0),
                        ([4000.0, 3000.0], 0.0),
                        ([0.0, 3000.0], 0.0),
                    ],
                );
            }
            AecClassKind::MultiStair => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.push_handle(0);
                w.write_rc(2);
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_bd(0.0);
                w.write_bd(3000.0);
                w.write_bd(280.0);
                w.write_bd(1200.0);
                w.write_bd(200.0);
                w.write_bs(8);
                w.write_bs(8);
                w.write_bd(1200.0);
                w.write_bd(1200.0);
                w.write_rc(1);
                w.write_rc(0);
                w.write_bd(60.0);
            }
            AecClassKind::Handrail => {
                write_basic_hdr(&mut w);
                w.write_rc(2);
                w.write_rc(2);
                w.write_rc(2);
                w.write_rc(0);
                w.write_bl(2);
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_bd(0.0);
                w.write_3bd([2400.0, 0.0, 900.0]);
                w.write_bd(0.0);
                w.write_bit(0);
            }
            AecClassKind::PathArray | AecClassKind::Apron => {
                write_basic_hdr(&mut w);
                w.write_rc(0);
                w.write_bl(2);
                w.write_3bd([0.0, 0.0, 0.0]);
                w.write_bd(0.0);
                w.write_3bd([3000.0, 0.0, 0.0]);
                w.write_bd(0.0);
                w.write_bit(0);
            }
            AecClassKind::NorthThumb => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.write_2rd([1000.0, 1000.0]);
                w.write_bd(12.0);
                w.write_bd(std::f64::consts::FRAC_PI_2);
            }
            AecClassKind::PipeFitting => {
                write_basic_hdr(&mut w);
                for b in [1u8, 0, 1, 1, 6, 1, 0, 0] {
                    w.write_rc(b);
                }
                w.write_bd(0.0);
                w.write_3bd([1200.0, 800.0, 0.0]);
            }
            AecClassKind::PipeValve => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.write_rc(0);
                w.write_3bd([1200.0, 800.0, 0.0]);
                w.write_3bd([1.0, 0.0, 0.0]);
                w.push_handle(0);
                w.write_rc(1);
                w.push_handle(0x700);
                w.push_handle(0);
                w.write_string("V1");
                w.write_bd(200.0);
                w.write_bd(120.0);
            }
            AecClassKind::Equipment => {
                write_basic_hdr(&mut w);
                w.write_rc(1);
                w.write_rc(1);
                w.write_rc(0);
                w.write_string("");
                w.write_rc(3);
                w.write_string("EQ");
                w.write_3bd([1200.0, 800.0, 0.0]);
                w.write_3bd([1200.0, 800.0, 0.0]);
                w.write_3bd([1.0, 0.0, 0.0]);
                w.push_handle(0x700);
            }
        }
        w.finish(kind.canonical_dxf_name())
    }

    #[test]
    fn all_33_aec_class_variants_expand_natively_and_fallback_gates_trigger_proxy_decoder() {
        let mut doc = CadDocument::new("dxf");
        doc.block_handle_names.insert(0x700, "RefBlock".to_string());

        for &kind in AecClassKind::all_variants() {
            let custom = synthesize_entity_for_kind(kind);
            let ent = CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(custom),
            };
            let out = expand_custom_entity(&ent, &doc);
            assert!(
                !out.entities.is_empty() && !out.used_proxy_fallback,
                "class {kind:?} must expand natively without fallback"
            );
        }

        // Verify fallback triggers for: original_data_format == 1, kernel_ver > 12, truncated bitstream.
        let pg = build_proxy_graphics_line(0.0, 0.0, 100.0, 0.0);

        let mut dxf_fmt = synthesize_entity_for_kind(AecClassKind::Wall);
        dxf_fmt.original_data_format = 1;
        dxf_fmt.proxy_graphics = pg.clone();
        let out1 = expand_custom_entity(
            &CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(dxf_fmt),
            },
            &doc,
        );
        assert!(out1.used_proxy_fallback && out1.entities.len() == 1);

        let mut bad_ver = synthesize_entity_for_kind(AecClassKind::Wall);
        bad_ver.entity_bits[0] = 99; // kernel_ver = 99 > 12
        bad_ver.proxy_graphics = pg;
        let out2 = expand_custom_entity(
            &CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(bad_ver),
            },
            &doc,
        );
        assert!(out2.used_proxy_fallback && out2.entities.len() == 1);
    }

    #[test]
    fn document_expansion_auto_registers_hidden_linetype_and_solves_block_once() {
        let mut doc = CadDocument::new("dxf");
        // Put two crossing MEP cable trays (Z=3500 & Z=2500) inside a reusable block.
        let mut w_top = AecBitStreamWriter::new(23, "ANSI_1252");
        write_prop_map_hdr(
            &mut w_top,
            [2000.0, 0.0, 3500.0],
            [2000.0, 4000.0, 3500.0],
            500.0,
        );
        write_pipe_base_empty(&mut w_top);
        w_top.write_bs(1);
        let mut w_bot = AecBitStreamWriter::new(23, "ANSI_1252");
        write_prop_map_hdr(
            &mut w_bot,
            [0.0, 2000.0, 2500.0],
            [4000.0, 2000.0, 2500.0],
            300.0,
        );
        write_pipe_base_empty(&mut w_bot);
        w_bot.write_bs(1);

        doc.blocks.insert(
            "MepZone".to_string(),
            CadBlock {
                name: "MepZone".to_string(),
                base_pt: [0.0; 3],
                entities: vec![
                    CadEntity {
                        common: CadEntityCommon {
                            handle: 0x501,
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::CustomProxy(
                            w_top.finish(AecClassKind::CableTray.canonical_dxf_name()),
                        ),
                    },
                    CadEntity {
                        common: CadEntityCommon {
                            handle: 0x502,
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::CustomProxy(
                            w_bot.finish(AecClassKind::CableTray.canonical_dxf_name()),
                        ),
                    },
                ],
            },
        );
        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: Vec::new(),
        });

        assert!(
            !doc.linetypes.iter().any(|l| l.name == "HIDDEN"),
            "HIDDEN linetype starts absent"
        );
        expand_document_custom_entities(&mut doc);

        assert!(
            doc.linetypes.iter().any(|l| l.name == "HIDDEN"),
            "HIDDEN linetype must be auto-registered when lower MEP crossing emits dashed spans"
        );
        let blk = doc.blocks.get("MepZone").unwrap();
        assert!(
            blk.entities
                .iter()
                .all(|e| !matches!(e.kind, CadEntityKind::CustomProxy(_))),
            "all custom entities inside block must be expanded"
        );
        assert!(blk.entities.iter().any(|e| {
            e.common.handle == 0x502
                && e.common.color == CadColor::Aci(9)
                && e.common.linetype == "HIDDEN"
        }));
    }

    #[test]
    fn dxf_end_to_end_expands_and_clips_wall_and_hosted_opening() {
        // Synthesize a Wall (handle 0x100) from (0,0) to (4000,0) hosting Opening (handle 0x101) at (2000,0) width=1000.
        let mut w_wall = AecBitStreamWriter::new(23, "ANSI_1252");
        write_basic_hdr(&mut w_wall);
        w_wall.write_rc(3);
        w_wall.write_3bd([0.0, 0.0, 0.0]);
        w_wall.write_3bd([4000.0, 0.0, 0.0]);
        w_wall.write_bd(0.0);
        w_wall.write_bl(0);
        w_wall.write_bd(100.0);
        w_wall.write_bd(100.0);
        w_wall.write_bd(3000.0);
        w_wall.write_rc(0);
        w_wall.write_bs(1); // 1 hosted opening handle (slot 6 after 6 common wall handles)
        w_wall.write_rc(60); // reinforced concrete hatch
        w_wall.write_rc(0);
        w_wall.write_bd(0.0);
        for _ in 0..6 {
            w_wall.push_handle(0);
        }
        w_wall.push_handle(0x101);
        let wall_ent = w_wall.finish(AecClassKind::Wall.canonical_dxf_name());

        let mut w_op = AecBitStreamWriter::new(23, "ANSI_1252");
        write_basic_hdr(&mut w_op);
        w_op.write_rc(2);
        w_op.write_3bd([2000.0, 0.0, 0.0]);
        w_op.write_bd(1000.0);
        w_op.write_bd(2100.0);
        w_op.write_bd(0.0);
        w_op.write_bd(50.0);
        w_op.write_rc(0);
        w_op.write_rc(0); // swing door
        w_op.write_bd(0.5);
        w_op.write_string("M1021");
        w_op.push_handle(0);
        w_op.push_handle(0);
        w_op.write_3bd([1.0, 0.0, 0.0]);
        w_op.push_handle(0x100);
        let op_ent = w_op.finish(AecClassKind::Opening.canonical_dxf_name());

        let wall_hex = hex::encode_upper(&wall_ent.entity_bits);
        let op_hex = hex::encode_upper(&op_ent.entity_bits);
        let wall_cls = AecClassKind::Wall.canonical_dxf_name();
        let op_cls = AecClassKind::Opening.canonical_dxf_name();

        let dxf = format!(
            "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1015\r\n0\r\nENDSEC\r\n\
             0\r\nSECTION\r\n2\r\nCLASSES\r\n\
             0\r\nCLASS\r\n1\r\n{wall_cls}\r\n91\r\n1\r\n\
             0\r\nCLASS\r\n1\r\n{op_cls}\r\n91\r\n1\r\n\
             0\r\nENDSEC\r\n\
             0\r\nSECTION\r\n2\r\nENTITIES\r\n\
             0\r\nACAD_PROXY_ENTITY\r\n5\r\n100\r\n100\r\nAcDbEntity\r\n8\r\n0\r\n\
             100\r\nAcDbProxyEntity\r\n90\r\n498\r\n91\r\n500\r\n95\r\n23\r\n70\r\n0\r\n\
             93\r\n{wall_bits}\r\n310\r\n{wall_hex}\r\n\
             330\r\n0\r\n330\r\n0\r\n330\r\n0\r\n330\r\n0\r\n330\r\n0\r\n330\r\n0\r\n330\r\n101\r\n94\r\n0\r\n\
             0\r\nACAD_PROXY_ENTITY\r\n5\r\n101\r\n100\r\nAcDbEntity\r\n8\r\n0\r\n\
             100\r\nAcDbProxyEntity\r\n90\r\n498\r\n91\r\n501\r\n95\r\n23\r\n70\r\n0\r\n\
             93\r\n{op_bits}\r\n310\r\n{op_hex}\r\n\
             330\r\n0\r\n330\r\n0\r\n330\r\n100\r\n94\r\n0\r\n\
             0\r\nENDSEC\r\n0\r\nEOF\r\n",
            wall_bits = wall_ent.num_entity_bits,
            op_bits = op_ent.num_entity_bits,
        );

        let doc =
            crate::parse_dxf_bytes(dxf.as_bytes()).expect("end-to-end DXF parse must succeed");
        let model = doc.layouts.iter().find(|l| !l.is_paper).unwrap();
        assert!(
            model
                .entities
                .iter()
                .all(|e| !matches!(e.kind, CadEntityKind::CustomProxy(_))),
            "all AEC custom proxies must be expanded by parse_dxf_bytes"
        );
        // Wall clipped around opening into 2 solid concrete hatch segments + swing door Arc + M1021 label!
        let wall_hatches = model
            .entities
            .iter()
            .filter(|e| {
                e.common.handle == 0x100
                    && matches!(e.kind, CadEntityKind::Hatch { is_solid: true, .. })
            })
            .count();
        assert_eq!(
            wall_hatches, 2,
            "wall must clip into 2 segments around hosted door"
        );
        assert!(model
            .entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Arc { .. })));
        assert!(model.entities.iter().any(|e| matches!(
            &e.kind,
            CadEntityKind::Text { raw_text, .. } if raw_text == "M1021"
        )));
    }

    #[test]
    fn draw_order_preserved_behind_wipeout_and_empty_descriptor_and_fitting_fallback() {
        let mut doc = CadDocument::new("dxf");
        let pg_line = build_proxy_graphics_line(10.0, 20.0, 30.0, 40.0);

        // 1. Wall at slot 0, WIPEOUT at slot 1 -> expanded wall entities MUST stay before WIPEOUT!
        let wall_custom = synthesize_entity_for_kind(AecClassKind::Wall);
        // 2. Degenerate 0-length wall with valid proxy_graphics at slot 2 -> materializes to 0 native
        //    entities and MUST fall back to ProxyGraphicsDecoder!
        let mut w_zero = AecBitStreamWriter::new(23, "ANSI_1252");
        write_basic_hdr(&mut w_zero);
        w_zero.write_rc(3);
        w_zero.write_3bd([0.0, 0.0, 0.0]);
        w_zero.write_3bd([0.0, 0.0, 0.0]); // zero length!
        w_zero.write_bd(0.0);
        w_zero.write_bl(0);
        w_zero.write_bd(100.0);
        w_zero.write_bd(100.0);
        w_zero.write_bd(3000.0);
        w_zero.write_rc(0);
        w_zero.write_bs(0);
        w_zero.write_rc(1);
        w_zero.write_rc(0);
        w_zero.write_bd(0.0);
        let mut zero_wall = w_zero.finish(AecClassKind::Wall.canonical_dxf_name());
        zero_wall.proxy_graphics = pg_line.clone();

        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 0x10,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::CustomProxy(wall_custom),
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 0x11,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Wipeout {
                        boundary: vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0]],
                        elevation: 0.0,
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 0x12,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::CustomProxy(zero_wall),
                },
            ],
        });

        expand_document_custom_entities(&mut doc);
        let ents = &doc.layouts[0].entities;
        let wipeout_idx = ents
            .iter()
            .position(|e| matches!(e.kind, CadEntityKind::Wipeout { .. }))
            .expect("wipeout must remain");
        assert!(wipeout_idx >= 4, "wall entities must stay BEFORE wipeout");
        assert!(ents[..wipeout_idx].iter().all(|e| e.common.handle == 0x10));
        // Slot after wipeout must be the fallback proxy line from the degenerate wall!
        assert!(matches!(
            ents[wipeout_idx + 1].kind,
            CadEntityKind::Line { start, end } if start == [10.0, 20.0, 0.0] && end == [30.0, 40.0, 0.0]
        ));

        // 3. Fitting using ProxyGraphicsDecoder must report `used_proxy_fallback == true`,
        //    and fitting missing Start/End without proxy graphics must not invent fake coords.
        let mut fit_pg = synthesize_entity_for_kind(AecClassKind::DuctElbow);
        fit_pg.proxy_graphics = pg_line;
        let out_fit = expand_custom_entity(
            &CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(fit_pg),
            },
            &doc,
        );
        assert!(out_fit.used_proxy_fallback && out_fit.entities.len() == 1);

        let mut w_fit_empty = AecBitStreamWriter::new(23, "ANSI_1252");
        write_basic_hdr(&mut w_fit_empty);
        let fit_empty = w_fit_empty.finish(AecClassKind::DuctElbow.canonical_dxf_name());
        let out_empty = expand_custom_entity(
            &CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(fit_empty),
            },
            &doc,
        );
        assert!(out_empty.entities.is_empty());
    }

    #[test]
    fn curved_wall_custom_loop_clip_elbow_wrap_arc_tray_and_sloped_pipe_z_interpolation() {
        // 1. Curved wall (90 deg CCW arc, bulge = tan(pi/8)): concentric arc offsets & tan(sub_sweep/4) bulge.
        let bulge_90 = (std::f64::consts::FRAC_PI_8).tan();
        let curved = WallDescriptor {
            handle: 0x90,
            common: CadEntityCommon::default(),
            start_pt: [1000.0, 0.0, 0.0],
            end_pt: [0.0, 1000.0, 0.0],
            bulge: bulge_90,
            left_w: 100.0,
            right_w: 100.0,
            mat_code: 1,
            insul_thick: 0.0,
            custom_loop: None,
            opening_ids: Vec::new(),
            curtain: None,
        };
        let c_ents = arch::emit_wall_geometry(&curved, &[]);
        // Left (inner R=900) and right (outer R=1100) polylines start at (900, 0) and (1100, 0).
        let polys: Vec<_> = c_ents
            .iter()
            .filter_map(|e| match &e.kind {
                CadEntityKind::LwPolyline { vertices, .. } => Some(vertices),
                _ => None,
            })
            .collect();
        assert_eq!(polys.len(), 2);
        assert!((polys[0][0].x - 900.0).abs() < 1e-6 && polys[0][0].y.abs() < 1e-6);
        assert!((polys[1][0].x - 1100.0).abs() < 1e-6 && polys[1][0].y.abs() < 1e-6);
        assert!((polys[0][0].bulge - bulge_90).abs() < 1e-9);

        // 2. Custom-loop wall clipped across [400, 600] yields 2 clipped polygon segments.
        let custom_wall = WallDescriptor {
            handle: 0x91,
            common: CadEntityCommon::default(),
            start_pt: [0.0, 0.0, 0.0],
            end_pt: [1000.0, 0.0, 0.0],
            bulge: 0.0,
            left_w: 100.0,
            right_w: 100.0,
            mat_code: 60,
            insul_thick: 0.0,
            custom_loop: Some(AecCurveLoop2d {
                is_closed: true,
                vertices: vec![
                    AecCurveVertex2d {
                        pt: [0.0, -100.0],
                        bulge: 0.0,
                    },
                    AecCurveVertex2d {
                        pt: [1000.0, -100.0],
                        bulge: 0.0,
                    },
                    AecCurveVertex2d {
                        pt: [1000.0, 100.0],
                        bulge: 0.0,
                    },
                    AecCurveVertex2d {
                        pt: [0.0, 100.0],
                        bulge: 0.0,
                    },
                ],
            }),
            opening_ids: Vec::new(),
            curtain: None,
        };
        let cl_ents = arch::emit_wall_geometry(&custom_wall, &[(400.0, 600.0)]);
        let cl_hatches = cl_ents
            .iter()
            .filter(|e| matches!(e.kind, CadEntityKind::Hatch { is_solid: true, .. }))
            .count();
        assert_eq!(cl_hatches, 2, "custom_loop wall must clip into 2 segments");

        // 3. Elbow crossing ±π branch cut (135° to -135°) must sweep 90° (<= π), NOT 270°!
        let mut w_el = AecBitStreamWriter::new(23, "ANSI_1252");
        w_el.write_rc(6);
        w_el.write_bd(100.0);
        w_el.write_bd(0.0);
        w_el.write_rc(0);
        w_el.write_bl(0);
        w_el.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
        w_el.write_string("Center$point3d");
        w_el.write_bl(0x4005);
        w_el.write_3bd([0.0, 0.0, 0.0]);
        w_el.write_string("Start$point3d");
        w_el.write_bl(0x4005);
        w_el.write_3bd([-500.0, 500.0, 0.0]); // +135°
        w_el.write_string("End$point3d");
        w_el.write_bl(0x4005);
        w_el.write_3bd([-500.0, -500.0, 0.0]); // -135°
        w_el.write_string("B$double");
        w_el.write_bl(5);
        w_el.write_bd(300.0);
        w_el.write_string("TDBXDATAMAP_BLOCK_END_");
        w_el.write_bs(1);
        w_el.push_handle(0);
        w_el.push_handle(0);
        w_el.write_bs(2);
        w_el.push_handle(0);
        let el_custom = w_el.finish(AecClassKind::DuctElbow.canonical_dxf_name());
        let doc = CadDocument::new("dxf");
        let el_out = expand_custom_entity(
            &CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(el_custom),
            },
            &doc,
        );
        for e in &el_out.entities {
            if let CadEntityKind::Arc {
                start_angle_rad,
                end_angle_rad,
                ..
            } = e.kind
            {
                let sweep = (end_angle_rad - start_angle_rad).abs();
                assert!(
                    (sweep - std::f64::consts::FRAC_PI_2).abs() < 1e-6,
                    "elbow crossing ±π must sweep 90°, got {sweep}"
                );
            }
        }

        // 4. 3-point arc cable tray partial occlusion emits BOTH solid exposed and ACI 9 HIDDEN arcs.
        let arc_tray = MepSegmentDescriptor {
            handle: 0x92,
            common: CadEntityCommon::default(),
            system_kind: MepSystemKind::CableTray,
            start_pt: [1000.0, 0.0, 2500.0],
            mid_pt: Some([707.10678, 707.10678, 2500.0]),
            end_pt: [0.0, 1000.0, 2500.0],
            width: 200.0,
            is_double_line: true,
            show_centerline: true,
            show_rungs: false,
            rung_spacing: 0.0,
            edge_line_width: 0.0,
            label_top: String::new(),
            label_bottom: String::new(),
            unit_scale: 100.0,
        };
        let (arc_ents, needs_hidden) = mep::emit_mep_segment_geometry(&arc_tray, &[(500.0, 900.0)]);
        assert!(needs_hidden);
        let solid_arcs = arc_ents
            .iter()
            .filter(|e| {
                matches!(e.kind, CadEntityKind::Arc { .. }) && e.common.linetype != "HIDDEN"
            })
            .count();
        let hidden_arcs = arc_ents
            .iter()
            .filter(|e| {
                matches!(e.kind, CadEntityKind::Arc { .. })
                    && e.common.color == CadColor::Aci(9)
                    && e.common.linetype == "HIDDEN"
            })
            .count();
        assert!(solid_arcs >= 4 && hidden_arcs >= 2);

        // 5. Sloped pipe crossing: pipe A slopes Z 2000->4000 (mean 3000) and pipe B is flat Z=3000.
        //    At crossing x=1000 (t_A=0.25), z_A = 2500 < z_B = 3000 -> pipe A MUST split even though mean Zs are equal!
        let sloped_a = MepSegmentDescriptor {
            handle: 0xA1,
            common: CadEntityCommon {
                handle: 0xA1,
                ..CadEntityCommon::default()
            },
            system_kind: MepSystemKind::SinglePipe,
            start_pt: [0.0, 1000.0, 2000.0],
            end_pt: [4000.0, 1000.0, 4000.0],
            mid_pt: None,
            width: 100.0,
            is_double_line: false,
            show_centerline: true,
            show_rungs: false,
            rung_spacing: 0.0,
            edge_line_width: 0.0,
            label_top: String::new(),
            label_bottom: String::new(),
            unit_scale: 100.0,
        };
        let flat_b = MepSegmentDescriptor {
            handle: 0xA2,
            common: CadEntityCommon {
                handle: 0xA2,
                ..CadEntityCommon::default()
            },
            system_kind: MepSystemKind::SinglePipe,
            start_pt: [1000.0, 0.0, 3000.0],
            end_pt: [1000.0, 2000.0, 3000.0],
            mid_pt: None,
            width: 100.0,
            is_double_line: false,
            show_centerline: true,
            show_rungs: false,
            rung_spacing: 0.0,
            edge_line_width: 0.0,
            label_top: String::new(),
            label_bottom: String::new(),
            unit_scale: 100.0,
        };
        let sloped_out = solve_mep_topology(&[sloped_a, flat_b]);
        let a_lines = sloped_out
            .entities
            .iter()
            .filter(|e| e.common.handle == 0xA1 && matches!(e.kind, CadEntityKind::Line { .. }))
            .count();
        assert_eq!(
            a_lines, 2,
            "sloped pipe A is lower at crossing x=1000 and must split"
        );
    }

    // P-08: Arbitrary random / truncated / malformed huge-count byte streams fed into
    // AecBitStreamReader, AecCipherCursor, AecEntityHeader, and expand_custom_entity
    // MUST halt in finite steps with zero panic, zero arithmetic overflow, and zero over-allocation.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p08_aec_bitstream_cipher_and_expander_never_panic_on_arbitrary_bytes(
            raw_bits in prop::collection::vec(any::<u8>(), 0..512),
            proxy_bytes in prop::collection::vec(any::<u8>(), 0..256),
            handles in prop::collection::vec(any::<u64>(), 0..16),
            class_idx in 0usize..34usize,
            dwg_ver in prop::sample::select(vec![21u16, 23, 25, 27, 29, 31, 33]),
            orig_fmt in 0u8..=2u8,
            has_str in any::<bool>(),
            str_a in 0u32..4096u32,
            str_b in 0u32..4096u32,
            sub_ver in 0u8..=25u8,
            stamp in ".{0,48}",
        ) {
            let variants = AecClassKind::all_variants();
            let class_name = variants
                .get(class_idx)
                .map_or("UNKNOWN_FUZZ", |k| k.canonical_dxf_name());

            let custom = CadCustomEntity {
                dxf_class_name: class_name.to_string(),
                dwg_version_code: dwg_ver,
                original_data_format: orig_fmt,
                proxy_graphics: proxy_bytes,
                num_entity_bits: (raw_bits.len() * 8) as u32,
                entity_bits: raw_bits,
                has_string_stream: has_str,
                str_start_bit: str_a.min(str_b),
                str_end_bit: str_a.max(str_b),
                linked_handles: handles,
            };

            let doc = CadDocument::new("dwg");

            // 1. Direct bitstream primitives + curve loop reader
            let mut r = AecBitStreamReader::from_custom_entity(&custom, "ANSI_936");
            let _ = r.read_rc();
            let _ = r.read_bs();
            let _ = r.read_bl();
            let _ = r.read_bd();
            let _ = r.read_2rd();
            let _ = r.read_3bd();
            let _ = r.read_string();
            let _ = r.read_curve_loop_2d();

            // 2. Cipher cursor key schedule + scalar reads + axis un-permutation
            let mut cur = AecCipherCursor::new();
            cur.sub_ver = sub_ver.min(19);
            cur.init_key(&stamp);
            let mut r2 = AecBitStreamReader::from_custom_entity(&custom, "ANSI_936");
            let _ = cur.read_u8(&mut r2);
            let _ = cur.read_u16(&mut r2);
            let _ = cur.read_f64(&mut r2);
            let _ = cur.read_point2d(&mut r2);
            let _ = cur.read_point3d(&mut r2);

            // 3. Entity header
            let mut r3 = AecBitStreamReader::from_custom_entity(&custom, "ANSI_936");
            let _ = AecEntityHeader::read(&mut r3);

            // 4. Full entity expander with proxy fallback
            let ent = CadEntity {
                common: CadEntityCommon::default(),
                kind: CadEntityKind::CustomProxy(custom),
            };
            let out = expand_custom_entity(&ent, &doc);
            for e in &out.entities {
                if let CadEntityKind::Line { start, end } = e.kind {
                    prop_assert!(start.iter().all(|v| v.is_finite()));
                    prop_assert!(end.iter().all(|v| v.is_finite()));
                }
            }
        }
    }
}
