//! Pure-Rust native DWG binary reader (`#![forbid(unsafe_code)]`, Apache-2.0).
//!
//! Supports `AC1015` (R2000) and `AC1018` / `AC1024` / `AC1027` / `AC1032` (R2004, R2010,
//! R2013, R2018+) directly into xCAD's canonical [`CadDocument`] IR without external C or
//! WASI runtimes.

#![forbid(unsafe_code)]

pub mod bits;
pub mod container_r2000;
pub mod container_r2004;
pub mod entities;
pub mod header_classes;
pub mod objects;

pub use bits::{locate_r2007_string_stream, DwgRelease};
pub use entities::{
    count_common_entity_handles, extract_unknown_entity_custom_handles, CommonEntityHandleFlags,
};

use crate::ir::{
    CadBlock, CadComplexLinetypeElement, CadDocument, CadLayer, CadLayout, CadLayoutMeta,
    CadLinetype, CadLinetypeElement, CadTextStyle, CadTextStyleMeta, SandboxError,
};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Default memory budget for decompressed DWG section buffers (`512 MiB`).
pub const DEFAULT_DWG_MEMORY_CAP_BYTES: usize = 512 * 1024 * 1024;
/// Adaptive memory floor for large DWG files (`> 32 MiB`) (`768 MiB`).
pub const LARGE_DWG_MEMORY_CAP_BYTES: usize = 768 * 1024 * 1024;
/// Hard ceiling on configurable DWG memory budgets (`1024 MiB`).
pub const MAX_DWG_MEMORY_CAP_BYTES: usize = 1024 * 1024 * 1024;
/// Source DWG size threshold (`32 MiB`) that activates adaptive large-drawing budgets.
pub const LARGE_DWG_THRESHOLD_BYTES: usize = 32 * 1024 * 1024;
/// Default soft parsing time budget (`30s`).
pub const DEFAULT_DWG_TIMEOUT: Duration = Duration::from_secs(30);
/// Adaptive parsing time budget (`60s`) for large DWG files.
pub const LARGE_DWG_TIMEOUT: Duration = Duration::from_secs(60);
/// Default hard cap on object records decoded from a single DWG file.
pub const DEFAULT_MAX_DWG_OBJECTS: usize = 4_000_000;
/// Hard cumulative vertex budget across all `INSERT` `SPATIAL_FILTER` clip boundaries.
pub const MAX_TOTAL_SPATIAL_FILTER_VERTS: usize = 250_000;

/// Resource budget configuration for the native pure-Rust DWG reader.
#[derive(Clone, Debug)]
pub struct DwgSandboxConfig {
    /// Maximum decompressed section buffer memory in bytes (default `512 MiB`, clamped `<= 1024 MiB`).
    pub max_memory_bytes: usize,
    /// Maximum number of object records processed in a single file.
    pub max_objects: usize,
    /// Hard wall-clock execution budget enforced across container unpacking, handle indexing,
    /// object decoding, and block entity assembly.
    pub timeout: Duration,
}

impl Default for DwgSandboxConfig {
    fn default() -> Self {
        Self {
            max_memory_bytes: DEFAULT_DWG_MEMORY_CAP_BYTES,
            max_objects: DEFAULT_MAX_DWG_OBJECTS,
            timeout: DEFAULT_DWG_TIMEOUT,
        }
    }
}

/// Computes the effective memory and timeout budget for a given DWG byte length.
#[must_use]
pub fn effective_sandbox_budget(config: &DwgSandboxConfig, dwg_len: usize) -> (usize, Duration) {
    let raw_mem = if dwg_len > LARGE_DWG_THRESHOLD_BYTES
        && config.max_memory_bytes == DEFAULT_DWG_MEMORY_CAP_BYTES
    {
        LARGE_DWG_MEMORY_CAP_BYTES
    } else {
        config.max_memory_bytes
    };
    let mem = raw_mem.min(MAX_DWG_MEMORY_CAP_BYTES);
    let timeout = if dwg_len > LARGE_DWG_THRESHOLD_BYTES && config.timeout == DEFAULT_DWG_TIMEOUT {
        LARGE_DWG_TIMEOUT
    } else {
        config.timeout
    };
    (mem, timeout)
}

/// Computes the runtime parse timeout applied by [`parse_dwg_bytes`].
/// In unoptimized debug builds (`cfg!(debug_assertions)` — e.g. `pnpm dev`), scales the default
/// timeout by `6x` (`180s` / `360s`) so 30+ MiB industrial DWG bitstreams never false-timeout,
/// while preserving explicit non-default timeouts (including sub-second unit tests) and keeping
/// `--release` strict at `30s` / `60s`.
#[must_use]
fn effective_parse_timeout(config: &DwgSandboxConfig, dwg_len: usize) -> Duration {
    let (_, base) = effective_sandbox_budget(config, dwg_len);
    if cfg!(debug_assertions) && config.timeout == DEFAULT_DWG_TIMEOUT {
        base.saturating_mul(6)
    } else {
        base
    }
}

/// Unpacked logical DWG sections produced by the R2000 or R2004+ container decoder.
#[derive(Debug)]
pub struct DwgContainer {
    pub release: DwgRelease,
    pub maint_version: u8,
    pub codepage: u16,
    pub header_section: Vec<u8>,
    pub classes_section: Vec<u8>,
    pub handles_section: Vec<u8>,
    pub objects_section: Vec<u8>,
    pub template_section: Vec<u8>,
}

/// Shared bounded-insert primitive enforcing [`MAX_TOTAL_SPATIAL_FILTER_VERTS`] across both
/// new insertions and key replacements while accounting for pre-existing entries in `target`.
pub(crate) fn try_insert_bounded_spatial_filter(
    target: &mut std::collections::BTreeMap<u64, crate::ir::CadSpatialFilter>,
    total_sf_verts: &mut usize,
    ins_handle: u64,
    sf: crate::ir::CadSpatialFilter,
) -> bool {
    if ins_handle == 0 {
        return true;
    }
    let replaced_verts = target.get(&ins_handle).map_or(0, |old| old.boundary.len());
    let next_total = total_sf_verts
        .saturating_sub(replaced_verts)
        .saturating_add(sf.boundary.len());
    if next_total > MAX_TOTAL_SPATIAL_FILTER_VERTS {
        return false;
    }
    *total_sf_verts = next_total;
    target.insert(ins_handle, sf);
    true
}

/// Inserts `(insert_handle, spatial_filter)` entries into `target` while enforcing the
/// cumulative [`MAX_TOTAL_SPATIAL_FILTER_VERTS`] boundary vertex budget.
pub fn collect_bounded_spatial_filters<I>(
    entries: I,
    target: &mut std::collections::BTreeMap<u64, crate::ir::CadSpatialFilter>,
) where
    I: IntoIterator<Item = (u64, crate::ir::CadSpatialFilter)>,
{
    let mut total_sf_verts: usize = target.values().map(|sf| sf.boundary.len()).sum();
    for (ins_handle, sf) in entries {
        if !try_insert_bounded_spatial_filter(target, &mut total_sf_verts, ins_handle, sf) {
            break;
        }
    }
}

/// Checks whether the active parsing deadline has elapsed.
pub(crate) fn check_deadline(deadline: Option<Instant>, stage: &str) -> Result<(), SandboxError> {
    if let Some(limit) = deadline {
        if Instant::now() >= limit {
            return Err(SandboxError::Timeout(format!(
                "DWG parser exceeded time budget during {stage}"
            )));
        }
    }
    Ok(())
}

/// Parses binary DWG bytes directly into a [`CadDocument`] using the pure-Rust DWG engine.
pub fn parse_dwg_bytes(
    bytes: &[u8],
    config: &DwgSandboxConfig,
) -> Result<CadDocument, SandboxError> {
    if bytes.len() < 6 || &bytes[0..4] != b"AC10" {
        return Err(SandboxError::MalformedInput(
            "input does not start with valid AC10xx DWG magic".to_string(),
        ));
    }

    let release = DwgRelease::from_magic(&bytes[0..6])?;
    let (mem_cap, _) = effective_sandbox_budget(config, bytes.len());
    let timeout = effective_parse_timeout(config, bytes.len());
    if timeout.is_zero() {
        return Err(SandboxError::Timeout(
            "DWG parser configured with zero timeout budget".to_string(),
        ));
    }
    let deadline = Instant::now().checked_add(timeout);
    check_deadline(deadline, "DWG parse start")?;

    let container = match release {
        DwgRelease::R2000 => container_r2000::unpack_r2000(bytes, mem_cap, deadline)?,
        DwgRelease::R2004 | DwgRelease::R2010 | DwgRelease::R2013 | DwgRelease::R2018 => {
            container_r2004::unpack_r2004(bytes, release, mem_cap, deadline)?
        }
    };

    let header = header_classes::decode_header(&container)?;
    let classes = header_classes::decode_classes(&container, header.legacy_encoding)?;
    let handles = header_classes::decode_handles(&container, config.max_objects, deadline)?;

    let container_bytes = container
        .header_section
        .capacity()
        .saturating_add(container.classes_section.capacity())
        .saturating_add(container.handles_section.capacity())
        .saturating_add(container.objects_section.capacity())
        .saturating_add(container.template_section.capacity());
    let handle_bytes = handles
        .ordered
        .capacity()
        .saturating_mul(std::mem::size_of::<(u64, usize)>())
        .saturating_add(
            handles
                .map
                .capacity()
                .saturating_mul(std::mem::size_of::<(u64, usize)>()),
        );
    let unpack_used_bytes = container_bytes.saturating_add(handle_bytes);
    if unpack_used_bytes > mem_cap {
        return Err(SandboxError::MemoryLimitExceeded(format!(
            "DWG unpacked sections and handle table ({unpack_used_bytes} bytes) exceed memory cap {mem_cap}"
        )));
    }
    let mut remaining_decode_bytes = mem_cap.saturating_sub(unpack_used_bytes);

    let store = objects::decode_non_graphical_objects(
        &container,
        &header,
        &classes,
        &handles,
        deadline,
        &mut remaining_decode_bytes,
    )?;

    // Completeness circuit breaker: reject partially decoded / orphaned containers rather than
    // silently emitting an empty or corrupted document.
    if !container.objects_section.is_empty() {
        let has_model_space = store
            .blocks
            .iter()
            .any(|bh| bh.name.eq_ignore_ascii_case("*Model_Space"));
        if !has_model_space {
            return Err(SandboxError::MalformedInput(
                "DWG objects section is missing required *Model_Space block header".into(),
            ));
        }
        let total_handles = handles
            .map
            .len()
            .saturating_add(handles.invalid_offset_count);
        if total_handles >= 50 && store.recognized_object_count.saturating_mul(20) < total_handles {
            return Err(SandboxError::MalformedInput(format!(
                "DWG partial decode circuit breaker triggered ({} of {} handles recognized, {} out-of-range offsets)",
                store.recognized_object_count, total_handles, handles.invalid_offset_count
            )));
        }
    }

    let mut doc = CadDocument::new("dwg");
    doc.layers.clear();
    doc.styles.clear();
    doc.header = header.header.clone();

    // 1. Layers
    for layer in &store.layers {
        if layer.name.is_empty() {
            continue;
        }
        if layer.handle != 0 {
            doc.layer_handle_names
                .insert(layer.handle, layer.name.clone());
        }
        let linetype = store
            .ltype_by_handle
            .get(&layer.ltype_handle)
            .and_then(|&idx| store.ltypes.get(idx))
            .map(|lt| lt.name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "CONTINUOUS".to_string());
        doc.layers.push(CadLayer {
            name: layer.name.clone(),
            visible: !layer.off,
            frozen: layer.frozen,
            locked: layer.locked,
            plottable: layer.plottable,
            color: layer.color.to_cad_color(),
            lineweight: layer.lineweight,
            linetype,
        });
    }
    if !doc.layers.iter().any(|l| l.name.eq_ignore_ascii_case("0")) {
        doc.layers.insert(0, CadLayer::default());
    }

    // 2. Linetypes & complex linetype elements
    for lt in &store.ltypes {
        if lt.name.is_empty() {
            continue;
        }
        let mut elements = Vec::with_capacity(lt.dashes.len());
        let mut complex_elements = Vec::with_capacity(lt.dashes.len());
        let mut has_any_complex = false;
        for d in &lt.dashes {
            elements.push(CadLinetypeElement {
                length: d.length,
                complex_flag: d.shape_flag,
            });
            let is_complex = (d.shape_flag & 0x02) != 0
                || (d.shape_flag & 0x04) != 0
                || !d.text.is_empty()
                || d.complex_shapecode != 0;
            if is_complex {
                has_any_complex = true;
                complex_elements.push(Some(CadComplexLinetypeElement {
                    shape_number: d.complex_shapecode,
                    style_name: store.resolve_style_name_or_empty(d.style_handle),
                    scale: if d.scale > 0.0 { d.scale } else { 1.0 },
                    rotation_rad: d.rotation_rad,
                    offset_x: d.offset_x,
                    offset_y: d.offset_y,
                    text: d.text.clone(),
                }));
            } else {
                complex_elements.push(None);
            }
        }
        if has_any_complex {
            doc.linetype_complex_elements
                .insert(lt.name.to_ascii_uppercase(), complex_elements);
        }
        doc.linetypes.push(CadLinetype {
            name: lt.name.clone(),
            pattern_length: lt.pattern_length.abs(),
            elements,
        });
    }

    // 3. Text styles & TrueType/fixed-height metadata
    for st in &store.styles {
        if st.name.is_empty() {
            continue;
        }
        if st.handle != 0 {
            doc.style_handle_names.insert(st.handle, st.name.clone());
        }
        let fixed_height = st.fixed_height.max(0.0);
        let (ttf_family, font_flags) =
            store.extract_style_ttf_info(st, container.release, header.legacy_encoding);
        let style_upper = st.name.to_ascii_uppercase();
        if fixed_height > 0.0 || !ttf_family.is_empty() {
            doc.style_meta.insert(
                style_upper.clone(),
                CadTextStyleMeta {
                    fixed_height,
                    ttf_family,
                },
            );
        }
        if font_flags.bold || font_flags.italic {
            doc.style_font_flags.insert(style_upper, font_flags);
        }
        doc.styles.push(CadTextStyle {
            name: st.name.clone(),
            font_file: st.font_file.clone(),
            bigfont_file: st.bigfont_file.clone(),
            width_factor: if st.width_factor > 0.0 {
                st.width_factor
            } else {
                1.0
            },
            oblique_rad: st.oblique_rad,
        });
    }
    if !doc
        .styles
        .iter()
        .any(|s| s.name.eq_ignore_ascii_case("Standard"))
    {
        doc.styles.insert(0, CadTextStyle::default());
    }

    // 4. 0-based Layer & Linetype symbol table order (preserving erased slots as placeholders)
    if !store.layer_control_entries.is_empty() {
        doc.layer_table_order = store
            .layer_control_entries
            .iter()
            .map(|&h| store.resolve_layer_name(h))
            .collect();
    } else {
        doc.layer_table_order = doc.layers.iter().map(|l| l.name.clone()).collect();
    }

    doc.linetype_table_order.push("BYBLOCK".to_string());
    doc.linetype_table_order.push("BYLAYER".to_string());
    if !store.ltype_control_entries.is_empty() {
        for (i, &h) in store.ltype_control_entries.iter().enumerate() {
            let resolved = store
                .ltype_by_handle
                .get(&h)
                .and_then(|&idx| store.ltypes.get(idx))
                .map(|lt| lt.name.as_str())
                .filter(|s| !s.is_empty());
            if let Some(name) = resolved {
                if i < 2
                    && (name.eq_ignore_ascii_case("BYBLOCK")
                        || name.eq_ignore_ascii_case("BYLAYER"))
                {
                    continue;
                }
                doc.linetype_table_order.push(name.to_string());
            } else {
                doc.linetype_table_order.push("BYLAYER".to_string());
            }
        }
    } else {
        for lt in &doc.linetypes {
            if !lt.name.eq_ignore_ascii_case("BYBLOCK") && !lt.name.eq_ignore_ascii_case("BYLAYER")
            {
                doc.linetype_table_order.push(lt.name.clone());
            }
        }
    }

    // 5. IMAGEDEF dictionary
    for (&h, path) in &store.imagedefs {
        if h != 0 {
            doc.image_defs.insert(h, path.clone());
        }
    }

    // 6. Blocks & Layouts
    let ctx = entities::EntityDecodeContext {
        release: container.release,
        legacy_enc: header.legacy_encoding,
        header: &header,
        classes: &classes,
        handles: &handles,
        container: &container,
        store: &store,
    };
    let entity_index = entities::build_entity_index(&ctx, deadline, &mut remaining_decode_bytes)?;
    let mut seen_entities: HashSet<u64> = HashSet::new();
    // `config.max_objects` caps raw DWG object records (enforced in `decode_handles`); allow a
    // separate expanded-entity ceiling because 1 LEADER / 3DFACE can emit multiple Line segments.
    let max_expanded_entities = config
        .max_objects
        .saturating_mul(16)
        .max(DEFAULT_MAX_DWG_OBJECTS);
    let mut decode_budget =
        entities::DecodeBudget::new(deadline, max_expanded_entities, remaining_decode_bytes);

    // Pre-index layouts by `block_header_handle` for O(1) lookup.
    let layout_by_block_handle: HashMap<u64, &objects::DecodedLayout> = store
        .layouts
        .values()
        .filter(|l| l.block_header_handle != 0)
        .map(|l| (l.block_header_handle, l))
        .collect();

    let mut seen_paper_space_keys: HashSet<String> = HashSet::new();

    for (block_idx, bh) in store.blocks.iter().enumerate() {
        decode_budget.check_deadline("DWG block assembly")?;
        if bh.name.is_empty() {
            continue;
        }
        let is_model_block = bh.name.eq_ignore_ascii_case("*Model_Space");
        let is_paper_block = bh.name.to_ascii_uppercase().starts_with("*PAPER_SPACE");
        let mut blk_key = objects::format_block_key(&bh.name, bh.anonymous, bh.handle);
        if is_paper_block {
            let upper = blk_key.to_ascii_uppercase();
            if !seen_paper_space_keys.insert(upper) && bh.handle != 0 {
                blk_key = format!("{}#{:x}", bh.name, bh.handle);
                seen_paper_space_keys.insert(blk_key.to_ascii_uppercase());
            }
        }
        if bh.handle != 0 {
            doc.block_handle_names.insert(bh.handle, blk_key.clone());
        }

        let layout_rec = store
            .layouts
            .get(&bh.layout_handle)
            .or_else(|| layout_by_block_handle.get(&bh.handle).copied());
        let is_layout = layout_rec.is_some() || is_model_block || is_paper_block;
        let is_paper = if is_model_block {
            false
        } else {
            is_paper_block || layout_rec.is_some()
        };
        let tab_order = if is_model_block {
            0
        } else {
            layout_rec.map_or(1, |l| l.tab_order.max(1))
        };
        let layout_name = layout_rec
            .map(|l| l.name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if is_model_block {
                    "Model".to_string()
                } else {
                    blk_key.clone()
                }
            });

        let block_entities = entities::decode_block_entities(
            &ctx,
            &entity_index,
            block_idx,
            &blk_key,
            is_layout,
            is_paper,
            &mut seen_entities,
            &mut doc.polyline_vertex_widths,
            &mut doc.mtext_line_spacing,
            &mut decode_budget,
        )?;

        if is_layout {
            let mut meta = if let Some(lrec) = layout_rec {
                CadLayoutMeta {
                    paper_size: lrec.paper_size,
                    plot_paper_units: lrec.plot_paper_units,
                    lim_min: lrec.lim_min,
                    lim_max: lrec.lim_max,
                    ext_min: lrec.ext_min,
                    ext_max: lrec.ext_max,
                    ucsicon_off: None,
                }
            } else {
                CadLayoutMeta::default()
            };
            if !is_paper {
                if let Some(u) = store.active_vport_ucsicon {
                    doc.header.ucsicon = u;
                    meta.ucsicon_off = Some((u & 1) == 0);
                }
            } else if let Some(vp1) = block_entities.iter().find_map(|e| match &e.kind {
                crate::ir::CadEntityKind::Viewport(vp) if vp.id == 1 && vp.status_flags != 0 => {
                    Some(vp)
                }
                _ => None,
            }) {
                meta.ucsicon_off = Some((vp1.status_flags & 0x20) == 0);
            }
            if layout_rec.is_some() || meta.ucsicon_off.is_some() {
                doc.layout_meta
                    .insert(blk_key.to_ascii_uppercase(), meta.clone());
                if !layout_name.is_empty() {
                    doc.layout_meta
                        .entry(layout_name.to_ascii_uppercase())
                        .or_insert(meta);
                }
            }
            let layout_clone_bytes: usize = block_entities
                .iter()
                .map(entities::estimate_entity_heap_bytes)
                .fold(0usize, usize::saturating_add);
            decode_budget.charge_bytes(layout_clone_bytes)?;
            doc.layouts.push(CadLayout {
                name: layout_name,
                block_name: blk_key.clone(),
                is_paper,
                tab_order,
                entities: block_entities.clone(),
            });
        }
        doc.blocks.insert(
            blk_key.clone(),
            CadBlock {
                name: blk_key,
                base_pt: bh.base_pt,
                entities: block_entities,
            },
        );
    }

    // 7. INSERT / MINSERT spatial filters with unified incremental vertex cap, byte budget,
    //    and periodic deadline checks (never eagerly cloning unbounded shared clip polygons).
    let mut total_sf_verts: usize = doc
        .insert_spatial_filters
        .values()
        .map(|sf| sf.boundary.len())
        .sum();
    for (idx, &(ins_handle, xdic_handle)) in entity_index.insert_xdics.iter().enumerate() {
        if (idx & 0xFF) == 0 {
            check_deadline(deadline, "DWG spatial filter resolution")?;
        }
        if ins_handle == 0 || xdic_handle == 0 {
            continue;
        }
        let Some(sf) = store.resolve_insert_spatial_filter(xdic_handle) else {
            continue;
        };
        let sf_bytes = std::mem::size_of::<crate::ir::CadSpatialFilter>().saturating_add(
            sf.boundary
                .capacity()
                .saturating_mul(std::mem::size_of::<[f64; 2]>()),
        );
        if !try_insert_bounded_spatial_filter(
            &mut doc.insert_spatial_filters,
            &mut total_sf_verts,
            ins_handle,
            sf,
        ) {
            break;
        }
        decode_budget.charge_bytes(sf_bytes)?;
    }

    doc.layouts.sort_by_key(|l| (l.is_paper, l.tab_order));
    if doc.layouts.is_empty() {
        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: Vec::new(),
        });
    }

    crate::aec::expand_document_custom_entities(&mut doc);
    check_deadline(deadline, "DWG decode completion")?;
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::CadEntityKind;

    #[test]
    fn adaptive_budget_scales_for_large_dwg_files() {
        let cfg = DwgSandboxConfig::default();
        let (small_mem, small_to) = effective_sandbox_budget(&cfg, 10 * 1024 * 1024);
        assert_eq!(small_mem, DEFAULT_DWG_MEMORY_CAP_BYTES);
        assert_eq!(small_to, DEFAULT_DWG_TIMEOUT);

        let (large_mem, large_to) = effective_sandbox_budget(&cfg, LARGE_DWG_THRESHOLD_BYTES + 1);
        assert_eq!(large_mem, LARGE_DWG_MEMORY_CAP_BYTES);
        assert_eq!(large_to, LARGE_DWG_TIMEOUT);

        let strict_cfg = DwgSandboxConfig {
            max_memory_bytes: 64 * 1024 * 1024,
            timeout: Duration::from_secs(10),
            ..DwgSandboxConfig::default()
        };
        let (mem, to) = effective_sandbox_budget(&strict_cfg, LARGE_DWG_THRESHOLD_BYTES + 1024);
        assert_eq!(mem, 64 * 1024 * 1024);
        assert_eq!(to, Duration::from_secs(10));
    }

    #[test]
    fn r21_debug_parse_timeout_scales_default_timeout_only() {
        let cfg = DwgSandboxConfig::default();
        let rt_default = effective_parse_timeout(&cfg, 31 * 1024 * 1024);
        let rt_large = effective_parse_timeout(&cfg, LARGE_DWG_THRESHOLD_BYTES + 1);
        if cfg!(debug_assertions) {
            assert_eq!(rt_default, DEFAULT_DWG_TIMEOUT * 6);
            assert_eq!(rt_large, LARGE_DWG_TIMEOUT * 6);
        } else {
            assert_eq!(rt_default, DEFAULT_DWG_TIMEOUT);
            assert_eq!(rt_large, LARGE_DWG_TIMEOUT);
        }
        let strict_cfg = DwgSandboxConfig {
            max_memory_bytes: 64 * 1024 * 1024,
            timeout: Duration::from_secs(10),
            ..DwgSandboxConfig::default()
        };
        assert_eq!(
            effective_parse_timeout(&strict_cfg, LARGE_DWG_THRESHOLD_BYTES + 1024),
            Duration::from_secs(10)
        );
    }

    #[test]
    fn rejects_unsupported_dwg_versions_cleanly() {
        let cfg = DwgSandboxConfig::default();
        assert!(matches!(
            parse_dwg_bytes(b"AC1014\x00\x00\x00\x00", &cfg),
            Err(SandboxError::UnsupportedFormat(_))
        ));
        assert!(matches!(
            parse_dwg_bytes(b"AC1021\x00\x00\x00\x00", &cfg),
            Err(SandboxError::UnsupportedFormat(_))
        ));
        assert!(matches!(
            parse_dwg_bytes(b"NOTDWG", &cfg),
            Err(SandboxError::MalformedInput(_))
        ));
    }

    #[test]
    fn parses_r2000_cp936_fixture_end_to_end() {
        let bytes = include_bytes!("../../tests/fixtures/sample_r2000_cp936.dwg");
        let doc = parse_dwg_bytes(bytes, &DwgSandboxConfig::default()).expect("parse r2000 cp936");
        assert_eq!(doc.source_format, "dwg");
        assert_eq!(doc.header.version, "AC1015");
        assert!(!doc.layouts.is_empty());
        assert!(
            !doc.blocks.is_empty(),
            "expected *Model_Space block in doc.blocks, got keys={:?}, layouts={:?}",
            doc.blocks.keys().collect::<Vec<_>>(),
            doc.layouts
        );
        let model = doc
            .layouts
            .iter()
            .find(|l| !l.is_paper)
            .expect("model layout");
        assert!(!model.entities.is_empty());
        assert!(model.entities.iter().any(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } | CadEntityKind::MText { raw_text, .. } => {
                raw_text
                    .chars()
                    .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
            }
            _ => false,
        }));
    }

    #[test]
    fn parses_r2000_paper_vp_fixture_end_to_end() {
        let bytes = include_bytes!("../../tests/fixtures/sample_r2000_paper_vp.dwg");
        let doc =
            parse_dwg_bytes(bytes, &DwgSandboxConfig::default()).expect("parse r2000 paper vp");
        let paper = doc
            .layouts
            .iter()
            .find(|l| l.is_paper)
            .expect("paper layout");
        assert!(paper
            .entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Viewport(_))));
    }

    #[test]
    fn parses_synthetic_r2010_paginated_lz77_dwg_end_to_end() {
        struct Bw {
            buf: Vec<u8>,
            bits: usize,
        }
        impl Bw {
            fn new() -> Self {
                Self {
                    buf: Vec::new(),
                    bits: 0,
                }
            }
            fn bit(&mut self, b: bool) {
                if self.bits.is_multiple_of(8) {
                    self.buf.push(0);
                }
                if b {
                    self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
                }
                self.bits += 1;
            }
            fn u(&mut self, v: u64, n: usize) {
                for i in (0..n).rev() {
                    self.bit(((v >> i) & 1) != 0);
                }
            }
            fn rc(&mut self, v: u8) {
                self.u(u64::from(v), 8);
            }
            fn rs(&mut self, v: u16) {
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
            fn bs(&mut self, v: u16) {
                if v == 0 {
                    self.u(2, 2);
                } else if v == 256 {
                    self.u(3, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    self.rs(v);
                }
            }
            fn bl(&mut self, v: u32) {
                if v == 0 {
                    self.u(2, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn bd(&mut self, v: f64) {
                if v == 0.0 {
                    self.u(2, 2);
                } else if v == 1.0 {
                    self.u(1, 2);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn rd(&mut self, v: f64) {
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
            fn bot(&mut self, v: u16) {
                self.u(0, 2);
                self.rc(v as u8);
            }
            fn tu(&mut self, s: &str) {
                let units: Vec<u16> = s.encode_utf16().collect();
                self.bs(units.len() as u16);
                for u in units {
                    self.rs(u);
                }
            }
            fn append_bits(&mut self, other: &Bw) {
                for i in 0..other.bits {
                    let b = (other.buf[i >> 3] >> (7 - (i & 7))) & 1;
                    self.bit(b != 0);
                }
            }
        }

        // Helper to pack an R2010 object record: MS(obj_size) + UMC(hdlstream_bits) + body.
        let pack_r2010_object = |dat: &Bw, str_opt: Option<&Bw>, hdl: &Bw| -> Vec<u8> {
            let mut body = Bw::new();
            body.append_bits(dat);
            if let Some(sb) = str_opt {
                body.append_bits(sb);
                // R2007+ string stream trailer: 16-bit bit-length + 1-bit has_strings=1
                body.rs(sb.bits as u16);
                body.bit(true);
            } else {
                body.bit(false);
            }
            let bitsize = body.bits;
            body.append_bits(hdl);
            // Pad body to whole bytes; hdlstream_size = total_bits - bitsize
            let total_bytes = body.bits.div_ceil(8);
            let total_bits = total_bytes * 8;
            let hdl_bits = total_bits - bitsize;
            let mut raw = body.buf;
            raw.resize(total_bytes, 0);

            let mut out = Vec::new();
            // MS (little-endian modular short, < 0x8000 -> single u16)
            out.extend_from_slice(&(total_bytes as u16).to_le_bytes());
            // UMC (unsigned modular char, < 0x80 -> single byte)
            assert!(hdl_bits < 0x80, "test handle stream fits 1-byte UMC");
            out.push(hdl_bits as u8);
            out.extend_from_slice(&raw);
            out
        };

        // 1. Build R2010 AcDb:Header section with non-default LTSCALE=2.5, PSLTSCALE=false, MIRRTEXT=1, ATTMODE=2.
        let mut hdat = Bw::new();
        for _ in 0..4 {
            hdat.bd(1.0);
        }
        hdat.bl(0);
        hdat.bl(0);
        hdat.bit(true); // dimaso
        hdat.bit(true); // dimsho
        hdat.bit(false); // plinegen
        hdat.bit(false); // orthomode
        hdat.bit(true); // regenmode
        hdat.bit(true); // fillmode
        hdat.bit(false); // qtextmode
        hdat.bit(false); // PSLTSCALE = false
        hdat.bit(false); // limcheck
        hdat.bit(false); // unk11
        hdat.bit(true); // usrtimer
        hdat.bit(false); // skpoly
        hdat.bit(false); // angdir
        hdat.bit(false); // splframe
        hdat.bit(true); // MIRRTEXT = 1
        hdat.bit(true); // worldview
        hdat.bit(true); // tilemode
        hdat.bit(false); // plimcheck
        hdat.bit(true); // visretain
        hdat.bit(false); // dispsilh
        hdat.bit(false); // pellipse
        hdat.bs(1);
        hdat.bs(3020);
        hdat.bs(2);
        hdat.bs(4);
        hdat.bs(0);
        hdat.bs(0);
        hdat.bs(2); // ATTMODE = 2
        hdat.bs(0);
        for _ in 0..3 {
            hdat.bl(0);
        }
        for _ in 0..19 {
            hdat.bs(0);
        }
        hdat.bd(2.5); // LTSCALE = 2.5
        for _ in 0..20 {
            hdat.bd(0.0);
        }
        for _ in 0..11 {
            hdat.bl(0);
        }
        hdat.bs(256); // CECOLOR index
        hdat.bl(0);
        hdat.rc(0);
        hdat.rc(0x01); // HANDSEED
        hdat.rc(0x50);
        hdat.bit(false); // has_string_stream = 0
        let hdr_bitsize = (hdat.bits + 32) as u32;
        for h in [0x10u8, 0x11, 0x12, 0x13, 0x14, 0x15] {
            hdat.rc(0x01);
            hdat.rc(h);
        }
        let mut header_sec = vec![
            0xCF, 0x7B, 0x1F, 0x23, 0xFD, 0xDE, 0x38, 0xA9, 0x5F, 0x7C, 0x68, 0xB8, 0x4E, 0x6D,
            0x33, 0x5F,
        ];
        header_sec.extend_from_slice(&(hdat.buf.len() as u32).to_le_bytes());
        header_sec.extend_from_slice(&hdr_bitsize.to_le_bytes());
        header_sec.extend_from_slice(&hdat.buf);

        // 2. Build AcDb:AcDbObjects containing:
        //    - Handle 0x20: BLOCK_HEADER (type 49) "*Model_Space" with num_owned=0 (triggers R2004+ owner fallback!)
        //    - Handle 0x30: LINE (type 19) in Model Space (entmode=2), (1,2,0) -> (101,52,0)
        let mut bh_dat = Bw::new();
        bh_dat.bot(49); // BLOCK_HEADER
        bh_dat.rc(0x01); // obj_handle = 0x20
        bh_dat.rc(0x20);
        bh_dat.bs(0); // eed_size = 0
        bh_dat.bl(0); // num_reactors
        bh_dat.bit(true); // is_xdic_missing
        bh_dat.bs(0); // is_xref_resolved
        bh_dat.bit(false); // anonymous
        bh_dat.bit(false); // hasattrs
        bh_dat.bit(false); // blkisxref
        bh_dat.bit(false); // xrefoverlaid
        bh_dat.bit(false); // xref_loaded
        bh_dat.bl(0); // num_owned = 0 (exercises R2004+ owner-fallback!)
        bh_dat.bd(0.0); // base_pt
        bh_dat.bd(0.0);
        bh_dat.bd(0.0);
        bh_dat.rc(0); // num_inserts terminator
        bh_dat.bl(0); // preview_size
        bh_dat.bs(0); // insert_units
        bh_dat.bit(true); // explodable
        bh_dat.rc(0); // block_scaling

        let mut bh_str = Bw::new();
        bh_str.tu("*Model_Space"); // name
        bh_str.tu(""); // xref_pname
        bh_str.tu(""); // description

        let mut bh_hdl = Bw::new();
        bh_hdl.rc(0x41);
        bh_hdl.rc(0x01); // owner
        bh_hdl.rc(0x00); // xref
        bh_hdl.rc(0x00); // block_entity
        bh_hdl.rc(0x00); // endblk_entity
        bh_hdl.rc(0x00); // layout
        let bh_rec = pack_r2010_object(&bh_dat, Some(&bh_str), &bh_hdl);

        let mut line_dat = Bw::new();
        line_dat.bot(19); // LINE
        line_dat.rc(0x01); // obj_handle = 0x30
        line_dat.rc(0x30);
        line_dat.bs(0); // eed_size = 0
        line_dat.bit(false); // preview_exists
        line_dat.u(2, 2); // entmode = 2 (model space)
        line_dat.bl(0); // num_reactors
        line_dat.bit(true); // is_xdic_missing
        line_dat.bs(256); // ENC color = ByLayer
        line_dat.bd(1.0); // ltype_scale
        line_dat.u(0, 2); // ltype_flags = ByLayer
        line_dat.u(0, 2); // material_flags
        line_dat.u(0, 2); // plotstyle_flags
        line_dat.rc(0); // shadow_flags
        line_dat.bit(false); // has_full_vs
        line_dat.bit(false); // has_face_vs
        line_dat.bit(false); // has_edge_vs
        line_dat.bs(0); // invisible
        line_dat.rc(29); // linewt = ByLayer
                         // LINE body: z_is_zero (B), sx (RD), ex (DD), sy (RD), ey (DD), thickness (BT=1->0), extrusion (BE=1->(0,0,1))
        line_dat.bit(true); // z_is_zero
        line_dat.rd(1.0); // sx
        line_dat.u(3, 2); // ex DD raw
        line_dat.rd(101.0);
        line_dat.rd(2.0); // sy
        line_dat.u(3, 2); // ey DD raw
        line_dat.rd(52.0);
        line_dat.bit(true); // BT = 0.0
        line_dat.bit(true); // BE = (0,0,1)

        let mut line_hdl = Bw::new();
        line_hdl.rc(0x41);
        line_hdl.rc(0x10); // layer_handle
        let line_rec = pack_r2010_object(&line_dat, None, &line_hdl);

        let line_off = bh_rec.len();
        let mut objects_sec = Vec::new();
        objects_sec.extend_from_slice(&bh_rec);
        objects_sec.extend_from_slice(&line_rec);

        // 3. Build AcDb:Handles mapping 0x20 -> 0, 0x30 -> line_off
        let mut hbody = Vec::new();
        // (delta_h = 0x20, delta_off = 0)
        hbody.push(0x20);
        hbody.push(0x00);
        // (delta_h = 0x10, delta_off = line_off)
        assert!(line_off < 0x40, "line_off fits 1-byte positive MC");
        hbody.push(0x10);
        hbody.push(line_off as u8);
        let mut handles_sec = Vec::new();
        handles_sec.extend_from_slice(&((2 + hbody.len()) as u16).to_be_bytes());
        handles_sec.extend_from_slice(&hbody);
        handles_sec.extend_from_slice(&[0u8; 2]); // CRC
        handles_sec.extend_from_slice(&2u16.to_be_bytes());
        handles_sec.extend_from_slice(&[0u8; 2]);

        let dwg = container_r2004::tests::build_synthetic_r2004_container(
            &[
                ("AcDb:Header", header_sec),
                ("AcDb:Handles", handles_sec),
                ("AcDb:AcDbObjects", objects_sec),
            ],
            true,
            false,
        );

        let doc = parse_dwg_bytes(&dwg, &DwgSandboxConfig::default())
            .expect("parse synthetic R2010 AC1024 DWG");
        assert_eq!(doc.source_format, "dwg");
        assert_eq!(doc.header.version, "AC1024");
        assert!(!doc.header.psltscale);
        assert_eq!(doc.header.mirrtext, 1);
        assert_eq!(doc.header.attmode, 2);
        assert!((doc.header.ltscale - 2.5).abs() < 1e-9);

        assert!(
            !doc.blocks.is_empty(),
            "expected *Model_Space block in doc.blocks, got keys={:?}, layouts={:?}",
            doc.blocks.keys().collect::<Vec<_>>(),
            doc.layouts
        );
        let model = doc
            .layouts
            .iter()
            .find(|l| !l.is_paper)
            .expect("model layout");
        assert!(
            model.entities.iter().any(|e| matches!(
                e.kind,
                CadEntityKind::Line { start, end }
                if (start[0] - 1.0).abs() < 1e-9
                    && (start[1] - 2.0).abs() < 1e-9
                    && (end[0] - 101.0).abs() < 1e-9
                    && (end[1] - 52.0).abs() < 1e-9
            )),
            "expected LINE entity recovered via R2004+ owner fallback: {:?}",
            model.entities
        );

        // Enforce timeout & memory DoS caps on R2010 as well.
        assert!(matches!(
            parse_dwg_bytes(
                &dwg,
                &DwgSandboxConfig {
                    timeout: Duration::ZERO,
                    ..DwgSandboxConfig::default()
                },
            ),
            Err(SandboxError::Timeout(_))
        ));
        assert!(matches!(
            parse_dwg_bytes(
                &dwg,
                &DwgSandboxConfig {
                    max_memory_bytes: 64,
                    ..DwgSandboxConfig::default()
                },
            ),
            Err(SandboxError::MemoryLimitExceeded(_))
        ));
    }

    #[test]
    fn max_objects_cap_allows_multi_segment_leader_expansion_at_exact_handle_count() {
        // Synthetic R2010 DWG with exactly 2 handle records:
        //   0x20: BLOCK_HEADER "*Model_Space" (owns 0x30)
        //   0x30: LEADER (type 45) with 5 vertices -> expands into 4 CadEntityKind::Line segments.
        // Setting `config.max_objects = 2` (exact raw DWG handle count) must SUCCEED!
        struct Bw {
            buf: Vec<u8>,
            bits: usize,
        }
        impl Bw {
            fn new() -> Self {
                Self {
                    buf: Vec::new(),
                    bits: 0,
                }
            }
            fn bit(&mut self, b: bool) {
                if self.bits.is_multiple_of(8) {
                    self.buf.push(0);
                }
                if b {
                    self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
                }
                self.bits += 1;
            }
            fn u(&mut self, v: u64, n: usize) {
                for i in (0..n).rev() {
                    self.bit(((v >> i) & 1) != 0);
                }
            }
            fn rc(&mut self, v: u8) {
                self.u(u64::from(v), 8);
            }
            fn rs(&mut self, v: u16) {
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
            fn bs(&mut self, v: u16) {
                if v == 0 {
                    self.u(2, 2);
                } else if v == 256 {
                    self.u(3, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    self.rs(v);
                }
            }
            fn bl(&mut self, v: u32) {
                if v == 0 {
                    self.u(2, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn bd(&mut self, v: f64) {
                if v == 0.0 {
                    self.u(2, 2);
                } else if v == 1.0 {
                    self.u(1, 2);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn bot(&mut self, v: u16) {
                self.u(0, 2);
                self.rc(v as u8);
            }
            fn tu(&mut self, s: &str) {
                let units: Vec<u16> = s.encode_utf16().collect();
                self.bs(units.len() as u16);
                for u in units {
                    self.rs(u);
                }
            }
            fn append_bits(&mut self, other: &Bw) {
                for i in 0..other.bits {
                    let b = (other.buf[i >> 3] >> (7 - (i & 7))) & 1;
                    self.bit(b != 0);
                }
            }
        }
        let pack_obj = |dat: &Bw, str_opt: Option<&Bw>, hdl: &Bw| -> Vec<u8> {
            let mut body = Bw::new();
            body.append_bits(dat);
            if let Some(sb) = str_opt {
                body.append_bits(sb);
                body.rs(sb.bits as u16);
                body.bit(true);
            } else {
                body.bit(false);
            }
            let bitsize = body.bits;
            body.append_bits(hdl);
            let total_bytes = body.bits.div_ceil(8);
            let hdl_bits = total_bytes * 8 - bitsize;
            let mut raw = body.buf;
            raw.resize(total_bytes, 0);
            let mut out = Vec::new();
            out.extend_from_slice(&(total_bytes as u16).to_le_bytes());
            out.push(hdl_bits as u8);
            out.extend_from_slice(&raw);
            out
        };

        // Minimal header section (no sentinel -> default CadHeader)
        let header_sec = b"NO_HEADER_SENTINEL".to_vec();

        // 0x20 BLOCK_HEADER "*Model_Space" owning 0x30
        let mut bh_d = Bw::new();
        bh_d.bot(49);
        bh_d.rc(0x01);
        bh_d.rc(0x20);
        bh_d.bs(0);
        bh_d.bl(0);
        bh_d.bit(true);
        bh_d.bs(0);
        for _ in 0..5 {
            bh_d.bit(false);
        }
        bh_d.bl(1); // num_owned = 1
        bh_d.bd(0.0);
        bh_d.bd(0.0);
        bh_d.bd(0.0);
        bh_d.rc(0);
        bh_d.bl(0);
        bh_d.bs(0);
        bh_d.bit(true);
        bh_d.rc(0);
        let mut bh_s = Bw::new();
        bh_s.tu("*Model_Space");
        bh_s.tu("");
        bh_s.tu("");
        let mut bh_h = Bw::new();
        bh_h.rc(0x41);
        bh_h.rc(0x01); // owner
        bh_h.rc(0x00); // xref
        bh_h.rc(0x00); // block_entity
        bh_h.rc(0x41);
        bh_h.rc(0x30); // owned[0] = LEADER 0x30
        bh_h.rc(0x00); // endblk
        bh_h.rc(0x00); // layout
        let bh_rec = pack_obj(&bh_d, Some(&bh_s), &bh_h);

        // 0x30 LEADER (type 45) with 5 points -> 4 Line segments
        let mut ld = Bw::new();
        ld.bot(45);
        ld.rc(0x01);
        ld.rc(0x30);
        ld.bs(0);
        ld.bit(false); // preview
        ld.u(2, 2); // entmode=2
        ld.bl(0); // reactors
        ld.bit(true); // xdic missing
        ld.bs(256); // color
        ld.bd(1.0); // ltype_scale
        ld.u(0, 2);
        ld.u(0, 2);
        ld.u(0, 2);
        ld.rc(0);
        ld.bit(false);
        ld.bit(false);
        ld.bit(false);
        ld.bs(0);
        ld.rc(29);
        // LEADER body: unknown_b1, annot_type, path_type, num_points=5, 5x 3BD
        ld.bit(false);
        ld.bs(0);
        ld.bs(0);
        ld.bl(5);
        for i in 0..5 {
            ld.bd(f64::from(i) * 10.0);
            ld.bd(0.0);
            ld.bd(0.0);
        }
        let mut lh = Bw::new();
        lh.rc(0x41);
        lh.rc(0x10); // layer
        let leader_rec = pack_obj(&ld, None, &lh);

        let leader_off = bh_rec.len();
        let mut objects_sec = Vec::new();
        objects_sec.extend_from_slice(&bh_rec);
        objects_sec.extend_from_slice(&leader_rec);

        let mut hbody = Vec::new();
        hbody.push(0x20);
        hbody.push(0x00);
        hbody.push(0x10);
        if leader_off < 0x40 {
            hbody.push(leader_off as u8);
        } else {
            hbody.push(((leader_off & 0x7F) as u8) | 0x80);
            hbody.push((leader_off >> 7) as u8);
        }
        let mut handles_sec = Vec::new();
        handles_sec.extend_from_slice(&((2 + hbody.len()) as u16).to_be_bytes());
        handles_sec.extend_from_slice(&hbody);
        handles_sec.extend_from_slice(&[0u8; 2]);
        handles_sec.extend_from_slice(&2u16.to_be_bytes());
        handles_sec.extend_from_slice(&[0u8; 2]);

        let dwg = container_r2004::tests::build_synthetic_r2004_container(
            &[
                ("AcDb:Header", header_sec),
                ("AcDb:Handles", handles_sec),
                ("AcDb:AcDbObjects", objects_sec),
            ],
            false,
            false,
        );

        let doc = parse_dwg_bytes(
            &dwg,
            &DwgSandboxConfig {
                max_objects: 2,
                ..DwgSandboxConfig::default()
            },
        )
        .expect("max_objects=2 must allow 2 raw handles whose LEADER expands into 4 Line segments");
        let model = doc
            .layouts
            .iter()
            .find(|l| !l.is_paper)
            .expect("Model layout");
        let line_count = model
            .entities
            .iter()
            .filter(|e| matches!(e.kind, CadEntityKind::Line { .. }))
            .count();
        assert_eq!(line_count, 4);
    }

    #[test]
    fn r14_synthetic_incremental_r2004_dwg_recovers_all_entities_and_trips_circuit_breaker() {
        use super::header_classes::oda_crc16;

        struct Bw {
            buf: Vec<u8>,
            bits: usize,
        }
        impl Bw {
            fn new() -> Self {
                Self {
                    buf: Vec::new(),
                    bits: 0,
                }
            }
            fn bit(&mut self, b: bool) {
                if self.bits.is_multiple_of(8) {
                    self.buf.push(0);
                }
                if b {
                    self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
                }
                self.bits += 1;
            }
            fn u(&mut self, v: u64, n: usize) {
                for i in (0..n).rev() {
                    self.bit(((v >> i) & 1) != 0);
                }
            }
            fn rc(&mut self, v: u8) {
                self.u(u64::from(v), 8);
            }
            fn rs(&mut self, v: u16) {
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
            fn bs(&mut self, v: u16) {
                if v == 0 {
                    self.u(2, 2);
                } else if v == 256 {
                    self.u(3, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    self.rs(v);
                }
            }
            fn bl(&mut self, v: u32) {
                if v == 0 {
                    self.u(2, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn bd(&mut self, v: f64) {
                if v == 0.0 {
                    self.u(2, 2);
                } else if v == 1.0 {
                    self.u(1, 2);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn rd(&mut self, v: f64) {
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
            fn bot(&mut self, v: u16) {
                self.u(0, 2);
                self.rc(v as u8);
            }
            fn tu(&mut self, s: &str) {
                let units: Vec<u16> = s.encode_utf16().collect();
                self.bs(units.len() as u16);
                for u in units {
                    self.rs(u);
                }
            }
            fn append_bits(&mut self, other: &Bw) {
                for i in 0..other.bits {
                    let b = (other.buf[i >> 3] >> (7 - (i & 7))) & 1;
                    self.bit(b != 0);
                }
            }
        }
        let pack_obj = |dat: &Bw, str_opt: Option<&Bw>, hdl: &Bw| -> Vec<u8> {
            let mut body = Bw::new();
            body.append_bits(dat);
            if let Some(sb) = str_opt {
                body.append_bits(sb);
                body.rs(sb.bits as u16);
                body.bit(true);
            } else {
                body.bit(false);
            }
            let bitsize = body.bits;
            body.append_bits(hdl);
            let total_bytes = body.bits.div_ceil(8);
            let hdl_bits = total_bytes * 8 - bitsize;
            let mut raw = body.buf;
            raw.resize(total_bytes, 0);
            let mut out = Vec::new();
            out.extend_from_slice(&(total_bytes as u16).to_le_bytes());
            out.push(hdl_bits as u8);
            out.extend_from_slice(&raw);
            out
        };
        let encode_umc = |mut v: u64| -> Vec<u8> {
            let mut out = Vec::new();
            loop {
                if v < 0x80 {
                    out.push(v as u8);
                    break;
                }
                out.push(((v & 0x7F) as u8) | 0x80);
                v >>= 7;
            }
            out
        };
        let encode_mc = |v: i64| -> Vec<u8> {
            let neg = v < 0;
            let mut mag = v.unsigned_abs();
            let mut out = Vec::new();
            loop {
                if mag < 0x40 {
                    out.push((mag as u8) | if neg { 0x40 } else { 0 });
                    break;
                }
                out.push(((mag & 0x7F) as u8) | 0x80);
                mag >>= 7;
            }
            out
        };
        let push_handle_block = |dst: &mut Vec<u8>, body: &[u8]| {
            let start = dst.len();
            let bsz = (2 + body.len()) as u16;
            dst.extend_from_slice(&bsz.to_be_bytes());
            dst.extend_from_slice(body);
            let crc = oda_crc16(&dst[start..], 0xC0C1);
            dst.extend_from_slice(&crc.to_be_bytes());
        };
        let make_block_header = |handle: u8, name: &str, owned: &[u8]| -> Vec<u8> {
            let mut d = Bw::new();
            d.bot(49);
            d.rc(0x01);
            d.rc(handle);
            d.bs(0);
            d.bl(0);
            d.bit(true);
            d.bs(0);
            for _ in 0..5 {
                d.bit(false);
            }
            d.bl(owned.len() as u32);
            d.bd(0.0);
            d.bd(0.0);
            d.bd(0.0);
            d.rc(0);
            d.bl(0);
            d.bs(0);
            d.bit(true);
            d.rc(0);
            let mut s = Bw::new();
            s.tu(name);
            s.tu("");
            s.tu("");
            let mut h = Bw::new();
            h.rc(0x41);
            h.rc(0x01);
            h.rc(0x00);
            h.rc(0x00);
            for &oh in owned {
                h.rc(0x41);
                h.rc(oh);
            }
            h.rc(0x00);
            h.rc(0x00);
            pack_obj(&d, Some(&s), &h)
        };
        let make_line = |handle: u8, x1: f64, y1: f64, x2: f64, y2: f64| -> Vec<u8> {
            let mut d = Bw::new();
            d.bot(19);
            d.rc(0x01);
            d.rc(handle);
            d.bs(0);
            d.bit(false);
            d.u(2, 2);
            d.bl(0);
            d.bit(true);
            d.bs(256);
            d.bd(1.0);
            d.u(0, 2);
            d.u(0, 2);
            d.u(0, 2);
            d.rc(0);
            d.bit(false);
            d.bit(false);
            d.bit(false);
            d.bs(0);
            d.rc(29);
            d.bit(true);
            d.rd(x1);
            d.u(3, 2);
            d.rd(x2);
            d.rd(y1);
            d.u(3, 2);
            d.rd(y2);
            d.bit(true);
            d.bit(true);
            let mut h = Bw::new();
            h.rc(0x41);
            h.rc(0x10);
            pack_obj(&d, None, &h)
        };

        let header_sec = b"NO_HEADER_SENTINEL".to_vec();

        // Case A: Non-empty objects_section missing `*Model_Space` (only `*Paper_Space0`) must Fail-Closed!
        let pspace_only_objs = make_block_header(0x21, "*Paper_Space0", &[]);
        let mut pspace_only_hdls = Vec::new();
        push_handle_block(&mut pspace_only_hdls, &[0x21, 0x00]);
        push_handle_block(&mut pspace_only_hdls, &[]);
        let missing_model_dwg = container_r2004::tests::build_synthetic_r2004_container(
            &[
                ("AcDb:Header", header_sec.clone()),
                ("AcDb:Handles", pspace_only_hdls),
                ("AcDb:AcDbObjects", pspace_only_objs),
            ],
            false,
            false,
        );
        assert!(
            matches!(
                parse_dwg_bytes(&missing_model_dwg, &DwgSandboxConfig::default()),
                Err(SandboxError::MalformedInput(_))
            ),
            "non-empty objects section missing *Model_Space must trip completeness circuit breaker"
        );

        // Case B: >= 50 handles where < 5% decode cleanly (1 valid *Model_Space + 59 corrupt offsets)
        // must trip the partial-decode circuit breaker.
        let mut partial_objs = make_block_header(0x20, "*Model_Space", &[]);
        partial_objs.extend_from_slice(&[0xFFu8; 64]); // garbage tail
        let mut partial_body = Vec::new();
        // Handle 0x20 -> offset 0 (valid)
        partial_body.extend_from_slice(&encode_umc(0x20));
        partial_body.extend_from_slice(&encode_mc(0));
        // 59 handles pointing into garbage byte at offset `partial_objs.len() - 1`
        let bad_off = (partial_objs.len() - 1) as i64;
        let mut prev_off = 0i64;
        for _ in 0..59 {
            partial_body.extend_from_slice(&encode_umc(1));
            partial_body.extend_from_slice(&encode_mc(bad_off - prev_off));
            prev_off = bad_off;
        }
        let mut partial_hdls = Vec::new();
        push_handle_block(&mut partial_hdls, &partial_body);
        push_handle_block(&mut partial_hdls, &[]);
        let partial_dwg = container_r2004::tests::build_synthetic_r2004_container(
            &[
                ("AcDb:Header", header_sec.clone()),
                ("AcDb:Handles", partial_hdls),
                ("AcDb:AcDbObjects", partial_objs),
            ],
            false,
            false,
        );
        assert!(
            matches!(
                parse_dwg_bytes(&partial_dwg, &DwgSandboxConfig::default()),
                Err(SandboxError::MalformedInput(_))
            ),
            "handles >= 50 with < 5% recognized objects must trip circuit breaker"
        );

        // Case C: Valid incremental DWG with overwritten handle offset + 0x00 microblock padding
        // matches compact baseline identically.
        let ms_rec = make_block_header(0x20, "*Model_Space", &[0x30]);
        let old_line = make_line(0x30, 0.0, 0.0, 10.0, 0.0);
        let new_line = make_line(0x30, 5.0, 6.0, 55.0, 66.0);
        let mut objs = Vec::new();
        objs.extend_from_slice(&ms_rec);
        let old_off = objs.len() as i64;
        objs.extend_from_slice(&old_line);
        let new_off = objs.len() as i64;
        objs.extend_from_slice(&new_line);

        let mut inc_hdls = Vec::new();
        // Microblock 1: 0x20 -> 0, 0x30 -> old_off, plus 2 bytes of 0x00 tail padding.
        let mut b1 = Vec::new();
        b1.extend_from_slice(&encode_umc(0x20));
        b1.extend_from_slice(&encode_mc(0));
        b1.extend_from_slice(&encode_umc(0x10));
        b1.extend_from_slice(&encode_mc(old_off));
        b1.extend_from_slice(&[0x00, 0x00]);
        push_handle_block(&mut inc_hdls, &b1);
        // Microblock 2: overwrites 0x30 -> new_off!
        let mut b2 = Vec::new();
        b2.extend_from_slice(&encode_umc(0x30));
        b2.extend_from_slice(&encode_mc(new_off));
        push_handle_block(&mut inc_hdls, &b2);
        push_handle_block(&mut inc_hdls, &[]);

        let inc_dwg = container_r2004::tests::build_synthetic_r2004_container(
            &[
                ("AcDb:Header", header_sec),
                ("AcDb:Handles", inc_hdls),
                ("AcDb:AcDbObjects", objs),
            ],
            true,
            false,
        );
        let doc = parse_dwg_bytes(&inc_dwg, &DwgSandboxConfig::default())
            .expect("incremental overwrite DWG must parse cleanly");
        let model = doc.layouts.iter().find(|l| !l.is_paper).expect("Model");
        assert!(
            model.entities.iter().any(|e| matches!(
                e.kind,
                CadEntityKind::Line { start, end }
                if (start[0] - 5.0).abs() < 1e-9 && (end[0] - 55.0).abs() < 1e-9
            )),
            "expected overwritten LINE (5,6)->(55,66), got {:?}",
            model.entities
        );
    }

    #[test]
    fn r16_dwg_disambiguates_duplicate_paper_space_blocks_strict_pext_and_layout_meta() {
        use super::header_classes::oda_crc16;

        struct Bw {
            buf: Vec<u8>,
            bits: usize,
        }
        impl Bw {
            fn new() -> Self {
                Self {
                    buf: Vec::new(),
                    bits: 0,
                }
            }
            fn bit(&mut self, b: bool) {
                if self.bits.is_multiple_of(8) {
                    self.buf.push(0);
                }
                if b {
                    self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
                }
                self.bits += 1;
            }
            fn u(&mut self, v: u64, n: usize) {
                for i in (0..n).rev() {
                    self.bit(((v >> i) & 1) != 0);
                }
            }
            fn rc(&mut self, v: u8) {
                self.u(u64::from(v), 8);
            }
            fn rs(&mut self, v: u16) {
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
            fn bs(&mut self, v: u16) {
                if v == 0 {
                    self.u(2, 2);
                } else if v == 256 {
                    self.u(3, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    self.rs(v);
                }
            }
            fn bl(&mut self, v: u32) {
                if v == 0 {
                    self.u(2, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn bd(&mut self, v: f64) {
                if v == 0.0 {
                    self.u(2, 2);
                } else if v == 1.0 {
                    self.u(1, 2);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn bot(&mut self, v: u16) {
                self.u(0, 2);
                self.rc(v as u8);
            }
            fn tu(&mut self, s: &str) {
                let units: Vec<u16> = s.encode_utf16().collect();
                self.bs(units.len() as u16);
                for u in units {
                    self.rs(u);
                }
            }
            fn append_bits(&mut self, other: &Bw) {
                for i in 0..other.bits {
                    let b = (other.buf[i >> 3] >> (7 - (i & 7))) & 1;
                    self.bit(b != 0);
                }
            }
        }
        let pack_obj = |dat: &Bw, str_opt: Option<&Bw>, hdl: &Bw| -> Vec<u8> {
            let mut body = Bw::new();
            body.append_bits(dat);
            if let Some(sb) = str_opt {
                body.append_bits(sb);
                body.rs(sb.bits as u16);
                body.bit(true);
            } else {
                body.bit(false);
            }
            let bitsize = body.bits;
            body.append_bits(hdl);
            let total_bytes = body.bits.div_ceil(8);
            let hdl_bits = total_bytes * 8 - bitsize;
            let mut raw = body.buf;
            raw.resize(total_bytes, 0);
            let mut out = Vec::new();
            out.extend_from_slice(&(total_bytes as u16).to_le_bytes());
            out.push(hdl_bits as u8);
            out.extend_from_slice(&raw);
            out
        };
        let make_bh = |handle: u8, name: &str| -> Vec<u8> {
            let mut d = Bw::new();
            d.bot(49);
            d.rc(0x01);
            d.rc(handle);
            d.bs(0);
            d.bl(0);
            d.bit(true);
            d.bs(0);
            d.bit(true); // anonymous
            for _ in 0..4 {
                d.bit(false);
            }
            d.bl(0);
            d.bd(0.0);
            d.bd(0.0);
            d.bd(0.0);
            d.rc(0);
            d.bl(0);
            d.bs(0);
            d.bit(true);
            d.rc(0);
            let mut s = Bw::new();
            s.tu(name);
            s.tu("");
            s.tu("");
            let mut h = Bw::new();
            h.rc(0x41);
            h.rc(0x01);
            h.rc(0x00);
            h.rc(0x00);
            h.rc(0x00);
            h.rc(0x00);
            pack_obj(&d, Some(&s), &h)
        };

        let ms = make_bh(0x20, "*Model_Space");
        let ps1 = make_bh(0x21, "*Paper_Space");
        let ps2 = make_bh(0x22, "*Paper_Space"); // duplicate anonymous *Paper_Space!
        let mut objs = Vec::new();
        objs.extend_from_slice(&ms);
        let o1 = objs.len();
        objs.extend_from_slice(&ps1);
        let o2 = objs.len();
        objs.extend_from_slice(&ps2);

        let encode_mc = |v: i64| -> Vec<u8> {
            let neg = v < 0;
            let mut mag = v.unsigned_abs();
            let mut out = Vec::new();
            loop {
                if mag < 0x40 {
                    out.push((mag as u8) | if neg { 0x40 } else { 0 });
                    break;
                }
                out.push(((mag & 0x7F) as u8) | 0x80);
                mag >>= 7;
            }
            out
        };
        let mut hbody = Vec::new();
        hbody.push(0x20);
        hbody.push(0x00);
        hbody.push(0x01);
        hbody.extend_from_slice(&encode_mc(o1 as i64));
        hbody.push(0x01);
        hbody.extend_from_slice(&encode_mc((o2 - o1) as i64));
        let mut hsec = Vec::new();
        let bsz = (2 + hbody.len()) as u16;
        hsec.extend_from_slice(&bsz.to_be_bytes());
        hsec.extend_from_slice(&hbody);
        let crc = oda_crc16(&hsec, 0xC0C1);
        hsec.extend_from_slice(&crc.to_be_bytes());
        let term_start = hsec.len();
        hsec.extend_from_slice(&2u16.to_be_bytes());
        let tcrc = oda_crc16(&hsec[term_start..], 0xC0C1);
        hsec.extend_from_slice(&tcrc.to_be_bytes());

        let dwg = container_r2004::tests::build_synthetic_r2004_container(
            &[
                ("AcDb:Header", b"NO_HEADER_SENTINEL".to_vec()),
                ("AcDb:Handles", hsec),
                ("AcDb:AcDbObjects", objs),
            ],
            false,
            false,
        );
        let doc = parse_dwg_bytes(&dwg, &DwgSandboxConfig::default()).expect("parse dup pspace");
        assert!(
            doc.blocks.contains_key("*Paper_Space"),
            "primary *Paper_Space block must keep canonical key"
        );
        assert!(
            doc.blocks.contains_key("*Paper_Space#22"),
            "secondary duplicate *Paper_Space block must disambiguate to *Paper_Space#22, got keys={:?}",
            doc.blocks.keys().collect::<Vec<_>>()
        );
        let paper_layouts: Vec<&str> = doc
            .layouts
            .iter()
            .filter(|l| l.is_paper)
            .map(|l| l.block_name.as_str())
            .collect();
        assert_eq!(paper_layouts.len(), 2);
        assert!(paper_layouts.contains(&"*Paper_Space"));
        assert!(paper_layouts.contains(&"*Paper_Space#22"));
    }

    #[test]
    fn r14_circuit_breaker_counts_out_of_range_handle_offsets() {
        use crate::dwg::header_classes::oda_crc16;

        // Construct a valid *Model_Space block header (handle 0x20 at offset 0) plus 98 handles
        // whose offsets point past objects_section.len(). Even though only 1 valid handle maps
        // inside objects_section, 1 / (1 + 98) < 5% must trip the completeness circuit breaker.
        struct Bw {
            buf: Vec<u8>,
            bits: usize,
        }
        impl Bw {
            fn new() -> Self {
                Self {
                    buf: Vec::new(),
                    bits: 0,
                }
            }
            fn bit(&mut self, b: bool) {
                if self.bits.is_multiple_of(8) {
                    self.buf.push(0);
                }
                if b {
                    self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
                }
                self.bits += 1;
            }
            fn u(&mut self, v: u64, n: usize) {
                for i in (0..n).rev() {
                    self.bit(((v >> i) & 1) != 0);
                }
            }
            fn rc(&mut self, v: u8) {
                self.u(u64::from(v), 8);
            }
            fn rs(&mut self, v: u16) {
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
            fn bs(&mut self, v: u16) {
                if v == 0 {
                    self.u(2, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    self.rs(v);
                }
            }
            fn bl(&mut self, v: u32) {
                if v == 0 {
                    self.u(2, 2);
                } else if v < 256 {
                    self.u(1, 2);
                    self.rc(v as u8);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn bd(&mut self, v: f64) {
                if v == 0.0 {
                    self.u(2, 2);
                } else if v == 1.0 {
                    self.u(1, 2);
                } else {
                    self.u(0, 2);
                    for b in v.to_le_bytes() {
                        self.rc(b);
                    }
                }
            }
            fn bot(&mut self, v: u16) {
                self.u(0, 2);
                self.rc(v as u8);
            }
            fn tu(&mut self, s: &str) {
                let units: Vec<u16> = s.encode_utf16().collect();
                self.bs(units.len() as u16);
                for u in units {
                    self.rs(u);
                }
            }
            fn append_bits(&mut self, other: &Bw) {
                for i in 0..other.bits {
                    let b = (other.buf[i >> 3] >> (7 - (i & 7))) & 1;
                    self.bit(b != 0);
                }
            }
        }

        let mut dw = Bw::new();
        dw.bot(49);
        dw.rc(0x01);
        dw.rc(0x20);
        dw.bs(0);
        dw.bl(0);
        dw.bit(true);
        dw.bs(0);
        for _ in 0..5 {
            dw.bit(false);
        }
        dw.bl(0);
        dw.bd(0.0);
        dw.bd(0.0);
        dw.bd(0.0);
        dw.rc(0);
        dw.bl(0);
        dw.bs(0);
        dw.bit(true);
        dw.rc(0);
        let mut sw = Bw::new();
        sw.tu("*Model_Space");
        sw.tu("");
        sw.tu("");
        let mut hw = Bw::new();
        hw.rc(0x41);
        hw.rc(0x01);
        hw.rc(0x00);
        hw.rc(0x00);
        hw.rc(0x00);
        hw.rc(0x00);

        let mut body = Bw::new();
        body.append_bits(&dw);
        body.append_bits(&sw);
        body.rs(sw.bits as u16);
        body.bit(true);
        let bitsize = body.bits;
        body.append_bits(&hw);
        let total_bytes = body.bits.div_ceil(8);
        let hdl_bits = total_bytes * 8 - bitsize;
        while body.buf.len() < total_bytes {
            body.buf.push(0);
        }
        let mut objs = Vec::new();
        objs.extend_from_slice(&(total_bytes as u16).to_le_bytes());
        objs.push(hdl_bits as u8);
        objs.extend_from_slice(&body.buf);

        let encode_mc = |val: i64| -> Vec<u8> {
            let neg = val < 0;
            let mut mag = val.unsigned_abs();
            let mut out = Vec::new();
            loop {
                if mag < 64 {
                    let mut b = (mag as u8) & 0x3F;
                    if neg {
                        b |= 0x40;
                    }
                    out.push(b);
                    break;
                }
                out.push(((mag & 0x7F) as u8) | 0x80);
                mag >>= 7;
            }
            out
        };

        let mut hbody = Vec::new();
        // Handle 0x20 -> offset 0 (valid *Model_Space)
        hbody.push(0x20);
        hbody.push(0x00);
        // Handle 0x21 -> offset objs.len() + 100 (out of range!)
        hbody.push(0x01);
        hbody.extend_from_slice(&encode_mc((objs.len() + 100) as i64));
        // 97 more handles with +1 offset delta (all out of range)
        for _ in 0..97 {
            hbody.push(0x01);
            hbody.push(0x01);
        }
        let mut hsec = Vec::new();
        let bsz = (2 + hbody.len()) as u16;
        hsec.extend_from_slice(&bsz.to_be_bytes());
        hsec.extend_from_slice(&hbody);
        let crc = oda_crc16(&hsec, 0xC0C1);
        hsec.extend_from_slice(&crc.to_be_bytes());
        let term_start = hsec.len();
        hsec.extend_from_slice(&2u16.to_be_bytes());
        let tcrc = oda_crc16(&hsec[term_start..], 0xC0C1);
        hsec.extend_from_slice(&tcrc.to_be_bytes());

        let dwg = container_r2004::tests::build_synthetic_r2004_container(
            &[
                ("AcDb:Header", b"NO_HEADER_SENTINEL".to_vec()),
                ("AcDb:Handles", hsec),
                ("AcDb:AcDbObjects", objs),
            ],
            false,
            false,
        );
        let err = parse_dwg_bytes(&dwg, &DwgSandboxConfig::default())
            .expect_err("98 out-of-range handle offsets must trigger circuit breaker");
        assert!(
            matches!(err, SandboxError::MalformedInput(ref msg) if msg.contains("circuit breaker")),
            "expected circuit breaker MalformedInput, got {err:?}"
        );
    }
}
