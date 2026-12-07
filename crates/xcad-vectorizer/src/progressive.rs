//! Entity-granularity `LOD0 + Hilbert Tiles` partitioning, `SearchIndex` (`SRH0 + CHR0`)
//! assembly, and raster basename normalization for `XCF v1` progressive layouts.

use std::collections::BTreeMap;
use unicode_normalization::UnicodeNormalization;
use xcad_core::{
    pack_entity_ref, unpack_draw_order, unpack_order_flags, wcs_to_rte, XcfAnalyticChunks,
    XcfCharBox, XcfCompression, XcfEntityRecord, XcfImageRecord, XcfLineRecord, XcfMode,
    XcfRingLoop, XcfScene, XcfSceneHead, XcfSearchRun, XcfStringPool, XcfTextRecord, XcfTileEntry,
    XcfTriRecord, ENTITY_REF_NONE, TRI_FLAG_TRANSLUCENT,
};

use crate::{RawEntityMeta, RawSearchRun, VectorizeError, VectorizedTile};

/// Hard safety cap on Tier-0 `LOD0` primitives (`WIPEOUT` overflow spills into spatial tiles).
pub const LOD0_TIER0_HARD_CAP_PRIMS: usize = 250_000;
/// Backbone budget for Tier 1–3 `LOD0` selection under the default `300,000` progressive threshold.
pub const LOD0_BACKBONE_BUDGET_PRIMS: usize = 150_000;
/// Threshold above which progressive tile grids upgrade from `4x4` (`grid_order=2`) to `8x8` (`grid_order=3`).
pub const TILE_GRID_8X8_THRESHOLD_PRIMS: usize = 1_200_000;
/// Single-cell primitive threshold above which a dense Hilbert cell is deterministically sub-chunked
/// into multiple tight-bbox `ProgressiveTile` frames to prevent mega-tiles.
pub const HILBERT_CELL_SUBCHUNK_TRIGGER_PRIMS: usize = 400_000;
/// Target primitive budget per sub-chunked tile when splitting an oversized Hilbert cell.
pub const HILBERT_SUBCHUNK_TARGET_PRIMS: usize = 250_000;
/// Hard cap on total progressive tiles per layout (`frame_id = 1..=64` fits cleanly in 8-bit `entity_ref`).
pub const MAX_PROGRESSIVE_TILES: usize = 64;
/// High bit on pre-shift cell keys marking dedicated out-of-extents outlier buckets so far-flung
/// outlier entities never contaminate real in-extents corner tiles' `bbox_rte` while preserving
/// strictly increasing `u32` `hilbert_code` ordering (`(OUTLIER_HCODE_FLAG << 8) == 1 << 28`).
const OUTLIER_HCODE_FLAG: u32 = 1 << 20;

/// Normalizes a CAD `IMAGEDEF` path or uploaded raster filename to its canonical match key:
/// splits on both `/` and `\`, takes the final segment, applies Unicode NFC normalization,
/// and converts to lowercase.
#[must_use]
pub fn normalize_raster_basename(raw_path: &str) -> String {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let last_seg = trimmed
        .split(['/', '\\'])
        .rfind(|seg| !seg.trim().is_empty())
        .unwrap_or("")
        .trim();
    if last_seg.is_empty() {
        return String::new();
    }
    last_seg.nfc().collect::<String>().to_lowercase()
}

/// Deterministically sub-chunks oversized Hilbert cells (`cell_prims > trigger_prims`) into
/// spatially coherent tiles targeting `<= target_prims` primitives per tile while strictly
/// preserving entity granularity and capping total output tiles at `<= max_tiles` (`64`).
pub(crate) fn subchunk_hilbert_cells(
    cells: BTreeMap<u32, (u8, u8, Vec<usize>)>,
    ent_prim_counts: &[usize],
    raw_entities: &[RawEntityMeta],
    trigger_prims: usize,
    target_prims: usize,
    max_tiles: usize,
) -> Vec<(u8, u8, u32, Vec<usize>)> {
    if cells.is_empty() {
        return Vec::new();
    }
    let target = target_prims.max(1);
    let mut entries: Vec<(u32, u8, u8, Vec<usize>, usize, usize)> = cells
        .into_iter()
        .map(|(hcode, (gx, gy, ents))| {
            let prims: usize = ents
                .iter()
                .map(|&idx| ent_prim_counts.get(idx).copied().unwrap_or(0))
                .sum();
            (hcode, gx, gy, ents, prims, 1usize)
        })
        .collect();

    // If oversized in-extents cells need more slots than currently free (e.g. a full 64-cell 8x8
    // grid containing a 2M-prim dense cell), coalesce adjacent tiny Hilbert neighbors whose
    // combined load stays <= `target / 2` so oversized in-extents cells are never starved of split
    // slots. Out-of-extents outlier buckets (`OUTLIER_HCODE_FLAG`) must NOT force real in-extents
    // cells to coalesce just to create extra split slots for far-flung outliers.
    let needed_extra_core: usize = entries
        .iter()
        .map(|&(hcode, _, _, ref ents, prims, _)| {
            if (hcode & OUTLIER_HCODE_FLAG) == 0 && prims > trigger_prims && ents.len() > 1 {
                prims.div_ceil(target).min(ents.len()).saturating_sub(1)
            } else {
                0
            }
        })
        .sum();
    let tiny_merge_cap = (target / 2).max(1);
    while (entries.len() > max_tiles || max_tiles.saturating_sub(entries.len()) < needed_extra_core)
        && entries.len() >= 2
    {
        let mut best_pair: Option<(usize, usize)> = None;
        for i in 0..(entries.len() - 1) {
            // Never merge an in-extents cell with a dedicated out-of-extents outlier bucket.
            if (entries[i].0 & OUTLIER_HCODE_FLAG) != (entries[i + 1].0 & OUTLIER_HCODE_FLAG) {
                continue;
            }
            let p_a = entries[i].4;
            let p_b = entries[i + 1].4;
            if p_a > trigger_prims || p_b > trigger_prims {
                continue;
            }
            let combined = p_a.saturating_add(p_b);
            if combined > tiny_merge_cap {
                continue;
            }
            if best_pair.is_none_or(|(_, best_sum)| combined < best_sum) {
                best_pair = Some((i, combined));
            }
        }
        let Some((idx, _)) = best_pair else {
            break;
        };
        let next_entry = entries.remove(idx + 1);
        entries[idx].3.extend(next_entry.3);
        entries[idx].4 = entries[idx].4.saturating_add(next_entry.4);
    }

    // Hard safety cap: if `entries.len() > max_tiles` (for example all 64 cells of an 8x8 grid
    // are occupied plus dedicated outlier bucket(s)), coalesce the smallest adjacent same-partition
    // pair first (falling back to any adjacent pair only if unavoidable) so `<= max_tiles` holds.
    while entries.len() > max_tiles && entries.len() >= 2 {
        let mut best_same: Option<(usize, usize)> = None;
        let mut best_any: Option<(usize, usize)> = None;
        for i in 0..(entries.len() - 1) {
            let combined = entries[i].4.saturating_add(entries[i + 1].4);
            if best_any.is_none_or(|(_, best_sum)| combined < best_sum) {
                best_any = Some((i, combined));
            }
            if (entries[i].0 & OUTLIER_HCODE_FLAG) == (entries[i + 1].0 & OUTLIER_HCODE_FLAG)
                && best_same.is_none_or(|(_, best_sum)| combined < best_sum)
            {
                best_same = Some((i, combined));
            }
        }
        let Some((idx, _)) = best_same.or(best_any) else {
            break;
        };
        let next_entry = entries.remove(idx + 1);
        entries[idx].3.extend(next_entry.3);
        entries[idx].4 = entries[idx].4.saturating_add(next_entry.4);
    }

    let mut extra_budget = max_tiles.saturating_sub(entries.len());
    if extra_budget > 0 {
        // Greedily allocate extra tile slots to oversized in-extents cells FIRST, then use any
        // leftover budget for oversized outlier buckets (`OUTLIER_HCODE_FLAG`), breaking ties
        // deterministically by ascending `hcode`.
        for want_outlier in [false, true] {
            while extra_budget > 0 {
                let mut best_idx: Option<usize> = None;
                let mut best_load: usize = 0;
                for (i, &(hcode, _, _, ref ents, prims, chunks)) in entries.iter().enumerate() {
                    let is_outlier = (hcode & OUTLIER_HCODE_FLAG) != 0;
                    if is_outlier != want_outlier {
                        continue;
                    }
                    if prims <= trigger_prims || ents.len() <= chunks {
                        continue;
                    }
                    let desired = prims.div_ceil(target).min(ents.len());
                    if chunks >= desired {
                        continue;
                    }
                    let load = prims.div_ceil(chunks);
                    if load > best_load {
                        best_load = load;
                        best_idx = Some(i);
                    }
                }
                let Some(idx) = best_idx else {
                    break;
                };
                entries[idx].5 += 1;
                extra_budget -= 1;
            }
        }
    }

    let mut out: Vec<(u8, u8, u32, Vec<usize>)> = Vec::with_capacity(entries.len());
    for (hcode, gx, gy, ents, total_cell_prims, k_chunks) in entries {
        if k_chunks <= 1 || ents.len() <= 1 {
            out.push((gx, gy, hcode << 8, ents));
            continue;
        }

        // Sort entities inside the oversized cell along a local 16x16 Hilbert curve over the
        // cell's own tight entity-center bounds so every sub-tile gets a tight spatial bbox.
        let mut cmin_x = f64::INFINITY;
        let mut cmin_y = f64::INFINITY;
        let mut cmax_x = f64::NEG_INFINITY;
        let mut cmax_y = f64::NEG_INFINITY;
        for &idx in &ents {
            if let Some(meta) = raw_entities.get(idx) {
                if meta.has_bounds {
                    let cx = 0.5 * (meta.min_x + meta.max_x);
                    let cy = 0.5 * (meta.min_y + meta.max_y);
                    if cx.is_finite() && cy.is_finite() {
                        cmin_x = cmin_x.min(cx);
                        cmin_y = cmin_y.min(cy);
                        cmax_x = cmax_x.max(cx);
                        cmax_y = cmax_y.max(cy);
                    }
                }
            }
        }
        let span_x = if cmin_x.is_finite() {
            (cmax_x - cmin_x).max(0.0)
        } else {
            0.0
        };
        let span_y = if cmin_y.is_finite() {
            (cmax_y - cmin_y).max(0.0)
        } else {
            0.0
        };

        const LOCAL_GRID: u32 = 16;
        let mut keyed: Vec<(u32, usize)> = ents
            .into_iter()
            .map(|idx| {
                let key = match raw_entities.get(idx) {
                    Some(meta) if meta.has_bounds && cmin_x.is_finite() => {
                        let cx = 0.5 * (meta.min_x + meta.max_x);
                        let cy = 0.5 * (meta.min_y + meta.max_y);
                        let u = if span_x > 1.0e-12 {
                            ((cx - cmin_x) / span_x).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let v = if span_y > 1.0e-12 {
                            ((cy - cmin_y) / span_y).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let lx = ((u * f64::from(LOCAL_GRID)).floor() as u32).min(LOCAL_GRID - 1);
                        let ly = ((v * f64::from(LOCAL_GRID)).floor() as u32).min(LOCAL_GRID - 1);
                        xy_to_hilbert(LOCAL_GRID, lx, ly)
                    }
                    _ => 0,
                };
                (key, idx)
            })
            .collect();
        keyed.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let ents: Vec<usize> = keyed.into_iter().map(|(_, idx)| idx).collect();

        let mut remaining_prims = total_cell_prims;
        let total_ents = ents.len();
        let mut cursor = 0usize;
        for chunk_i in 0..k_chunks {
            if cursor >= total_ents {
                break;
            }
            let sub_idx = chunk_i as u32;
            let remaining_chunks = k_chunks - chunk_i;
            if remaining_chunks == 1 {
                out.push((gx, gy, (hcode << 8) | sub_idx, ents[cursor..].to_vec()));
                break;
            }
            let step_cap = remaining_prims.div_ceil(remaining_chunks).max(1);
            let max_end = total_ents - (remaining_chunks - 1);
            let mut end = cursor;
            let mut acc_prims = 0usize;
            while end < max_end {
                let p = ent_prim_counts.get(ents[end]).copied().unwrap_or(0);
                if end > cursor && acc_prims.saturating_add(p) > step_cap {
                    break;
                }
                acc_prims = acc_prims.saturating_add(p);
                end += 1;
            }
            if end == cursor {
                acc_prims = ent_prim_counts.get(ents[cursor]).copied().unwrap_or(0);
                end = cursor + 1;
            }
            out.push((gx, gy, (hcode << 8) | sub_idx, ents[cursor..end].to_vec()));
            remaining_prims = remaining_prims.saturating_sub(acc_prims);
            cursor = end;
        }
    }

    out
}

/// Converts a 2D grid coordinate `(x, y)` inside an `n × n` power-of-two grid (`n = 2^order`)
/// into its 1D Hilbert curve distance `0..n*n`.
#[must_use]
pub fn xy_to_hilbert(n: u32, mut x: u32, mut y: u32) -> u32 {
    debug_assert!(n.is_power_of_two() && n > 0);
    let mut d = 0u32;
    let mut s = n / 2;
    while s > 0 {
        let rx = u32::from((x & s) > 0);
        let ry = u32::from((y & s) > 0);
        d += s * s * ((3 * rx) ^ ry);
        if ry == 0 {
            if rx == 1 {
                x = (n - 1).wrapping_sub(x);
                y = (n - 1).wrapping_sub(y);
            }
            core::mem::swap(&mut x, &mut y);
        }
        s /= 2;
    }
    d
}

/// Returns `true` if a layer name belongs to Tier-1 structural/frame backbone layers.
#[must_use]
pub(crate) fn is_structural_backbone_layer(name: &str) -> bool {
    let upper = name.trim().to_ascii_uppercase();
    const ASCII_TOKENS: &[&str] = &[
        "WALL", "AXIS", "GRID", "COL", "COLUMN", "BEAM", "STRUCT", "FRAME", "TITLE", "BORDER",
        "SLAB", "SHEAR",
    ];
    if ASCII_TOKENS.iter().any(|tok| upper.contains(tok)) {
        return true;
    }
    const CJK_TOKENS: &[&str] = &["墙", "柱", "梁", "轴", "图框", "标题", "结构", "框"];
    CJK_TOKENS.iter().any(|tok| name.contains(tok))
}

/// Intermediate resolved text primitive before `STR0` pool emission (allows clean
/// per-tile local `STR0` encoding without copying full-layout strings into every tile).
#[derive(Clone, Debug)]
pub(crate) struct ResolvedTextItem {
    pub anchor_rte: [f32; 2],
    pub basis_u: [f32; 2],
    pub basis_v: [f32; 2],
    pub advance_units: f32,
    pub rgba: [u8; 4],
    pub layer_id: u16,
    pub viewport_id: u8,
    pub decor_flags: u8,
    pub order_and_flags: u32,
    pub text: String,
    pub font: String,
    pub entity_idx: u32,
}

/// Builds a standalone `XcfMode::SearchIndex` (`HEAD + STR0 + SRH0 + CHR0`) scene
/// using `entity_remap` (`orig_entity_idx -> (frame_id, local_entity_idx)`).
pub(crate) fn build_search_index_scene(
    head: XcfSceneHead,
    origin: [f64; 2],
    raw_runs: &[RawSearchRun],
    entity_remap: &[Option<(u8, u32)>],
) -> Result<(XcfScene, Vec<u8>), VectorizeError> {
    let mut pool = XcfStringPool::new();
    let mut search_runs = Vec::with_capacity(raw_runs.len());
    let mut char_boxes = Vec::new();

    for run in raw_runs {
        if run.text.is_empty() || run.char_boxes.is_empty() {
            continue;
        }
        debug_assert_eq!(run.text.chars().count(), run.char_boxes.len());
        let mut run_boxes = Vec::with_capacity(run.char_boxes.len());
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut all_finite = true;

        for cb in &run.char_boxes {
            let o = wcs_to_rte(cb.origin, origin);
            let u = [cb.adv_u[0] as f32, cb.adv_u[1] as f32];
            let v = [cb.height_v[0] as f32, cb.height_v[1] as f32];
            let corners = [
                o,
                [o[0] + u[0], o[1] + u[1]],
                [o[0] + v[0], o[1] + v[1]],
                [o[0] + u[0] + v[0], o[1] + u[1] + v[1]],
            ];
            if !o[0].is_finite()
                || !o[1].is_finite()
                || !u[0].is_finite()
                || !u[1].is_finite()
                || !v[0].is_finite()
                || !v[1].is_finite()
                || !corners.iter().all(|c| c[0].is_finite() && c[1].is_finite())
            {
                all_finite = false;
                break;
            }
            for c in corners {
                min_x = min_x.min(c[0]);
                min_y = min_y.min(c[1]);
                max_x = max_x.max(c[0]);
                max_y = max_y.max(c[1]);
            }
            run_boxes.push(XcfCharBox {
                origin_rte: o,
                adv_u: u,
                height_v: v,
            });
        }

        if !all_finite || !min_x.is_finite() {
            continue;
        }

        let (text_off, text_len) = pool
            .push(&run.text)
            .map_err(|e| VectorizeError::Encode(e.to_string()))?;
        let chr_start = u32::try_from(char_boxes.len())
            .map_err(|_| VectorizeError::Encode("CHR0 length overflow".to_string()))?;
        let chr_count = u32::try_from(run_boxes.len())
            .map_err(|_| VectorizeError::Encode("SRH0 chr_count overflow".to_string()))?;
        char_boxes.extend(run_boxes);

        let bbox_rte = [min_x, min_y, max_x, max_y];

        let entity_ref = entity_remap
            .get(run.entity_idx as usize)
            .and_then(|opt| *opt)
            .map_or(ENTITY_REF_NONE, |(frame_id, local_idx)| {
                pack_entity_ref(frame_id, local_idx)
            });

        search_runs.push(XcfSearchRun {
            bbox_rte,
            text_off,
            text_len,
            chr_start,
            chr_count,
            entity_ref,
            layer_id: run.layer_id,
            viewport_id: run.viewport_id,
            flags: 0,
        });
    }

    let mut scene = XcfScene::empty_model();
    scene.head = head;
    scene.strings = pool.into_bytes();
    scene.search_runs = search_runs;
    scene.char_boxes = char_boxes;

    let raw_bytes = scene
        .encode(XcfMode::SearchIndex, XcfCompression::Raw)
        .map_err(|e| VectorizeError::Encode(format!("failed encoding search.xcf: {e}")))?;

    Ok((scene, raw_bytes))
}

/// Inputs for entity-granularity `LOD0 + Hilbert Tiles` partitioning.
pub(crate) struct PartitionInput<'a> {
    pub head: XcfSceneHead,
    pub extents: [f64; 4],
    pub layer_names: &'a [String],
    pub raw_entities: &'a [RawEntityMeta],
    pub xcf_entities: Vec<XcfEntityRecord>,
    pub lines: Vec<XcfLineRecord>,
    pub tris: Vec<XcfTriRecord>,
    pub texts: Vec<ResolvedTextItem>,
    pub images: Vec<XcfImageRecord>,
    pub progressive_threshold_prims: usize,
}

/// Output of entity-granularity `LOD0 + Hilbert Tiles` partitioning.
#[allow(dead_code)]
pub(crate) struct PartitionOutput {
    pub lod0_lines: Vec<XcfLineRecord>,
    pub lod0_tris: Vec<XcfTriRecord>,
    pub lod0_texts: Vec<ResolvedTextItem>,
    pub lod0_images: Vec<XcfImageRecord>,
    pub lod0_entities: Vec<XcfEntityRecord>,
    pub lod0_analytic: XcfAnalyticChunks,
    pub lod0_tile_entries: Vec<XcfTileEntry>,
    pub tiles: Vec<VectorizedTile>,
    pub entity_remap: Vec<Option<(u8, u32)>>,
}

/// Intermediate entity-partitioned buckets ready for concurrent Stage 3B-2 sorting & encoding.
pub(crate) struct TileBucket {
    pub tile_id: u16,
    pub grid_x: u8,
    pub grid_y: u8,
    pub hilbert_code: u32,
    pub entities: Vec<XcfEntityRecord>,
    pub lines: Vec<XcfLineRecord>,
    pub tris: Vec<XcfTriRecord>,
    pub texts: Vec<ResolvedTextItem>,
    pub analytic: XcfAnalyticChunks,
}

/// Pure Stage 3B-1 output before parallel tile/LOD0 sort & XCF encoding.
pub(crate) struct PartitionedBuckets {
    pub head: XcfSceneHead,
    pub grid_order: u8,
    pub lod0_lines: Vec<XcfLineRecord>,
    pub lod0_tris: Vec<XcfTriRecord>,
    pub lod0_texts: Vec<ResolvedTextItem>,
    pub lod0_images: Vec<XcfImageRecord>,
    pub lod0_entities: Vec<XcfEntityRecord>,
    pub lod0_analytic: XcfAnalyticChunks,
    pub tile_buckets: Vec<TileBucket>,
    pub entity_remap: Vec<Option<(u8, u32)>>,
}

/// Partitions a layout strictly by complete entities into `LOD0` + `K` Hilbert-ordered
/// self-contained `XcfMode::ProgressiveTile` raw frames.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn partition_progressive_layout(
    input: PartitionInput<'_>,
) -> Result<PartitionOutput, VectorizeError> {
    partition_progressive_layout_with_analytic(input, XcfAnalyticChunks::default())
}

/// Partitions a layout together with its analytic geometry chunks (`ARC0`/`SEG0`/`RNG0`/`RNL0`/`RNV0`).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn partition_progressive_layout_with_analytic(
    input: PartitionInput<'_>,
    analytic: XcfAnalyticChunks,
) -> Result<PartitionOutput, VectorizeError> {
    let mut buckets = partition_progressive_buckets(input, analytic);
    sort_lines_and_tris(&mut buckets.lod0_lines, &mut buckets.lod0_tris);
    let (lod0_tile_entries, tiles) =
        encode_progressive_tile_buckets(buckets.head, buckets.grid_order, buckets.tile_buckets, 1)?;
    Ok(PartitionOutput {
        lod0_lines: buckets.lod0_lines,
        lod0_tris: buckets.lod0_tris,
        lod0_texts: buckets.lod0_texts,
        lod0_images: buckets.lod0_images,
        lod0_entities: buckets.lod0_entities,
        lod0_analytic: buckets.lod0_analytic,
        lod0_tile_entries,
        tiles,
        entity_remap: buckets.entity_remap,
    })
}

/// Stage 3B-1: selects `LOD0` tiers, Hilbert sub-chunks, pre-counts per-bucket capacities,
/// and partitions all geometry and analytic chunks into isolated `LOD0` and `TileBucket` containers.
pub(crate) fn partition_progressive_buckets(
    input: PartitionInput<'_>,
    analytic: XcfAnalyticChunks,
) -> PartitionedBuckets {
    let n_entities = input.xcf_entities.len();
    let total_prims = input.lines.len() + input.tris.len() + input.texts.len() + input.images.len();

    let mut ent_prim_counts = vec![0usize; n_entities];
    for l in &input.lines {
        if let Some(c) = ent_prim_counts.get_mut(l.entity_idx as usize) {
            *c += 1;
        }
    }
    for t in &input.tris {
        if let Some(c) = ent_prim_counts.get_mut(t.entity_idx as usize) {
            *c += 1;
        }
    }
    for txt in &input.texts {
        if let Some(c) = ent_prim_counts.get_mut(txt.entity_idx as usize) {
            *c += 1;
        }
    }
    for img in &input.images {
        if let Some(c) = ent_prim_counts.get_mut(img.entity_idx as usize) {
            *c += 1;
        }
    }
    for arc in &analytic.arcs {
        if let Some(c) = ent_prim_counts.get_mut(arc.entity_idx as usize) {
            *c += 1;
        }
    }
    for seg in &analytic.segs {
        if let Some(c) = ent_prim_counts.get_mut(seg.entity_idx as usize) {
            *c += 1;
        }
    }
    for ring in &analytic.rings {
        if let Some(c) = ent_prim_counts.get_mut(ring.entity_idx as usize) {
            let l_start = ring.loop_start as usize;
            let l_end = l_start.saturating_add(ring.loop_count as usize);
            let v_count: usize = analytic
                .ring_loops
                .get(l_start..l_end)
                .map(|loops| loops.iter().map(|lp| lp.vert_count as usize).sum())
                .unwrap_or(0);
            *c = c.saturating_add(1 + v_count);
        }
    }

    let extents_dx = (input.extents[2] - input.extents[0]).abs();
    let extents_dy = (input.extents[3] - input.extents[1]).abs();
    let extents_diag = extents_dx.hypot(extents_dy) as f32;

    // Identify entities that overlap the robust `wcs_extents` window (with a small 1% tolerance).
    // Far-flung outlier entities lying completely outside `wcs_extents` must NOT outrank real
    // in-extents geometry during `LOD0` backbone selection or pollute real Hilbert tile bboxes.
    let ext_pad_x = extents_dx * 0.01 + 1.0e-6;
    let ext_pad_y = extents_dy * 0.01 + 1.0e-6;
    let in_extents: Vec<bool> = input
        .raw_entities
        .iter()
        .map(|meta| {
            meta.has_bounds
                && meta.max_x >= input.extents[0] - ext_pad_x
                && meta.min_x <= input.extents[2] + ext_pad_x
                && meta.max_y >= input.extents[1] - ext_pad_y
                && meta.min_y <= input.extents[3] + ext_pad_y
        })
        .collect();

    let ent_diags: Vec<f32> = input
        .xcf_entities
        .iter()
        .map(|e| {
            let dx = (e.bbox_rte[2] - e.bbox_rte[0]).abs();
            let dy = (e.bbox_rte[3] - e.bbox_rte[1]).abs();
            let d = dx.hypot(dy);
            if d.is_finite() {
                d
            } else {
                0.0
            }
        })
        .collect();

    let mut in_lod0 = vec![false; n_entities];
    let mut lod0_prims = 0usize;

    // Tier 0a: `IMG0` entities (`entity_kind == 14`) cannot live in `ProgressiveTile`, so they
    // are always placed in `LOD0` first.
    for (idx, ent) in input.raw_entities.iter().enumerate() {
        if ent.entity_kind == 14 {
            in_lod0[idx] = true;
            lod0_prims = lod0_prims.saturating_add(ent_prim_counts[idx]);
        }
    }

    // Tier 0b: Paper viewport border frames (`entity_kind == 13`) followed by `WIPEOUT` masks
    // (`entity_kind == 9`), both bounded by `LOD0_TIER0_HARD_CAP_PRIMS` (`250,000`) and
    // restricted to in-extents entities so excess or far-flung outlier wipeouts spill cleanly
    // into their own spatial tiles rather than bloating LOD0.
    let mut tier0_capped = lod0_prims >= LOD0_TIER0_HARD_CAP_PRIMS;
    for target_kind in [13u8, 9u8] {
        for (idx, ent) in input.raw_entities.iter().enumerate() {
            if in_lod0[idx]
                || ent.entity_kind != target_kind
                || (ent.has_bounds && !in_extents[idx])
            {
                continue;
            }
            let cost = ent_prim_counts[idx];
            if lod0_prims.saturating_add(cost) <= LOD0_TIER0_HARD_CAP_PRIMS {
                in_lod0[idx] = true;
                lod0_prims = lod0_prims.saturating_add(cost);
            } else {
                tier0_capped = true;
                break;
            }
        }
    }

    // Tier 1–3: deterministic backbone budget (150k under default 300k threshold, or `threshold / 2`
    // for smaller custom test thresholds, and strictly 0 when Tier 0 reached the 250k hard cap).
    let tier13_budget = if tier0_capped || lod0_prims >= LOD0_TIER0_HARD_CAP_PRIMS {
        0
    } else {
        let base_budget = (input.progressive_threshold_prims / 2).min(LOD0_BACKBONE_BUDGET_PRIMS);
        base_budget.min(LOD0_TIER0_HARD_CAP_PRIMS.saturating_sub(lod0_prims))
    };

    if tier13_budget > 0 && extents_diag > 0.0 {
        let mut tier13_used = 0usize;
        let min_diag_02 = 0.002 * extents_diag;
        let min_title_h = 0.004 * f64::from(extents_diag);

        let structural_flags: Vec<bool> = input
            .layer_names
            .iter()
            .map(|n| is_structural_backbone_layer(n))
            .collect();

        let cmp_det = |a: &usize, b: &usize| {
            ent_diags[*b]
                .to_bits()
                .cmp(&ent_diags[*a].to_bits())
                .then_with(|| a.cmp(b))
        };

        // Tier 1: Structural layers >= 0.2% ExtentsDiag (in-extents only).
        let mut tier1: Vec<usize> = (0..n_entities)
            .filter(|&i| {
                !in_lod0[i]
                    && in_extents[i]
                    && ent_diags[i] >= min_diag_02
                    && structural_flags
                        .get(input.raw_entities[i].layer_id as usize)
                        .copied()
                        .unwrap_or(false)
            })
            .collect();
        tier1.sort_unstable_by(cmp_det);
        for i in tier1 {
            let cost = ent_prim_counts[i];
            if tier13_used.saturating_add(cost) <= tier13_budget {
                in_lod0[i] = true;
                tier13_used += cost;
            }
        }

        // Tier 2: Large title text entities (height >= 0.4% ExtentsDiag, in-extents only).
        let mut tier2: Vec<usize> = (0..n_entities)
            .filter(|&i| {
                !in_lod0[i]
                    && in_extents[i]
                    && (input.raw_entities[i].entity_kind == 10
                        || input.raw_entities[i].entity_kind == 11)
                    && input.raw_entities[i].max_text_height >= min_title_h
            })
            .collect();
        tier2.sort_unstable_by(cmp_det);
        for i in tier2 {
            let cost = ent_prim_counts[i];
            if tier13_used.saturating_add(cost) <= tier13_budget {
                in_lod0[i] = true;
                tier13_used += cost;
            }
        }

        // Tier 3: Remaining in-extents entities >= 0.2% ExtentsDiag.
        let mut tier3: Vec<usize> = (0..n_entities)
            .filter(|&i| !in_lod0[i] && in_extents[i] && ent_diags[i] >= min_diag_02)
            .collect();
        tier3.sort_unstable_by(cmp_det);
        for i in tier3 {
            let cost = ent_prim_counts[i];
            if tier13_used.saturating_add(cost) <= tier13_budget {
                in_lod0[i] = true;
                tier13_used += cost;
            }
        }
    }

    // Partition remaining entities by entity bbox center into `4x4` or `8x8` Hilbert cells.
    let grid_order: u8 = if total_prims > TILE_GRID_8X8_THRESHOLD_PRIMS {
        3
    } else {
        2
    };
    let grid_dim: u32 = 1u32 << grid_order;
    let span_x = (input.extents[2] - input.extents[0]).max(0.0);
    let span_y = (input.extents[3] - input.extents[1]).max(0.0);

    // Map `hilbert_code -> (grid_x, grid_y, Vec<orig_entity_idx>)`.
    let mut cell_entities: BTreeMap<u32, (u8, u8, Vec<usize>)> = BTreeMap::new();
    let mut lod0_orig_entities: Vec<usize> = Vec::new();

    for (idx, meta) in input.raw_entities.iter().enumerate() {
        if in_lod0[idx] {
            lod0_orig_entities.push(idx);
        } else {
            let (cx, cy) = if meta.has_bounds {
                (
                    0.5 * (meta.min_x + meta.max_x),
                    0.5 * (meta.min_y + meta.max_y),
                )
            } else {
                (
                    0.5 * (input.extents[0] + input.extents[2]),
                    0.5 * (input.extents[1] + input.extents[3]),
                )
            };
            let u = if span_x > 1.0e-12 {
                ((cx - input.extents[0]) / span_x).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let v = if span_y > 1.0e-12 {
                ((cy - input.extents[1]) / span_y).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let gx = ((u * f64::from(grid_dim)).floor() as u32).min(grid_dim - 1);
            let gy = ((v * f64::from(grid_dim)).floor() as u32).min(grid_dim - 1);
            let base_hcode = xy_to_hilbert(grid_dim, gx, gy);
            // Isolate out-of-extents outlier entities into dedicated outlier Hilbert buckets so
            // they never inflate edge cells' `bbox_rte` or force unnecessary tile fetches when
            // viewing the robust drawing core.
            let hcode = if meta.has_bounds && !in_extents[idx] {
                OUTLIER_HCODE_FLAG | base_hcode
            } else {
                base_hcode
            };
            cell_entities
                .entry(hcode)
                .or_insert_with(|| (gx as u8, gy as u8, Vec::new()))
                .2
                .push(idx);
        }
    }

    // Sub-chunk any single dense Hilbert cell exceeding `HILBERT_CELL_SUBCHUNK_TRIGGER_PRIMS`
    // into multiple spatially coherent tiles (`<= 250k` prims target, `<= 64` tiles total).
    let chunked_tiles = subchunk_hilbert_cells(
        cell_entities,
        &ent_prim_counts,
        input.raw_entities,
        HILBERT_CELL_SUBCHUNK_TRIGGER_PRIMS,
        HILBERT_SUBCHUNK_TARGET_PRIMS,
        MAX_PROGRESSIVE_TILES,
    );

    // Build global `orig_entity_idx -> (frame_id, local_entity_idx)` map.
    // `frame_id = 0` for `LOD0`, `frame_id = tile_idx + 1` for each non-empty Hilbert tile.
    let mut entity_remap: Vec<Option<(u8, u32)>> = vec![None; n_entities];
    let mut lod0_entities = Vec::with_capacity(lod0_orig_entities.len());
    for (local_idx, &orig_idx) in lod0_orig_entities.iter().enumerate() {
        entity_remap[orig_idx] = Some((0, local_idx as u32));
        lod0_entities.push(input.xcf_entities[orig_idx]);
    }

    let tile_count = chunked_tiles.len();
    let mut tile_meta: Vec<(u16, u8, u8, u32)> = Vec::with_capacity(tile_count);
    let mut tile_entities_buckets: Vec<Vec<XcfEntityRecord>> = Vec::with_capacity(tile_count);

    for (tile_idx, (gx, gy, hcode, orig_list)) in chunked_tiles.into_iter().enumerate() {
        let frame_id = (tile_idx + 1) as u8;
        let mut local_ents = Vec::with_capacity(orig_list.len());
        for (local_idx, orig_idx) in orig_list.into_iter().enumerate() {
            entity_remap[orig_idx] = Some((frame_id, local_idx as u32));
            local_ents.push(input.xcf_entities[orig_idx]);
        }
        tile_meta.push((tile_idx as u16, gx, gy, hcode));
        tile_entities_buckets.push(local_ents);
    }

    // Pre-count exact per-bucket capacities using `entity_remap` so every `LOD0` and tile vector
    // is allocated once without dynamic reallocation.
    let mut lod0_line_cap = 0usize;
    let mut tile_line_caps = vec![0usize; tile_count];
    for l in &input.lines {
        let frame_id = entity_remap
            .get(l.entity_idx as usize)
            .and_then(|opt| *opt)
            .map_or(0, |(fid, _)| fid);
        if frame_id == 0 {
            lod0_line_cap += 1;
        } else {
            tile_line_caps[(frame_id - 1) as usize] += 1;
        }
    }

    let mut lod0_tri_cap = 0usize;
    let mut tile_tri_caps = vec![0usize; tile_count];
    for t in &input.tris {
        let frame_id = entity_remap
            .get(t.entity_idx as usize)
            .and_then(|opt| *opt)
            .map_or(0, |(fid, _)| fid);
        if frame_id == 0 {
            lod0_tri_cap += 1;
        } else {
            tile_tri_caps[(frame_id - 1) as usize] += 1;
        }
    }

    let mut lod0_text_cap = 0usize;
    let mut tile_text_caps = vec![0usize; tile_count];
    for txt in &input.texts {
        let frame_id = entity_remap
            .get(txt.entity_idx as usize)
            .and_then(|opt| *opt)
            .map_or(0, |(fid, _)| fid);
        if frame_id == 0 {
            lod0_text_cap += 1;
        } else {
            tile_text_caps[(frame_id - 1) as usize] += 1;
        }
    }

    let mut lod0_arc_cap = 0usize;
    let mut tile_arc_caps = vec![0usize; tile_count];
    for arc in &analytic.arcs {
        let frame_id = entity_remap
            .get(arc.entity_idx as usize)
            .and_then(|opt| *opt)
            .map_or(0, |(fid, _)| fid);
        if frame_id == 0 {
            lod0_arc_cap += 1;
        } else {
            tile_arc_caps[(frame_id - 1) as usize] += 1;
        }
    }

    let mut lod0_seg_cap = 0usize;
    let mut tile_seg_caps = vec![0usize; tile_count];
    for seg in &analytic.segs {
        let frame_id = entity_remap
            .get(seg.entity_idx as usize)
            .and_then(|opt| *opt)
            .map_or(0, |(fid, _)| fid);
        if frame_id == 0 {
            lod0_seg_cap += 1;
        } else {
            tile_seg_caps[(frame_id - 1) as usize] += 1;
        }
    }

    let mut lod0_ring_caps = (0usize, 0usize, 0usize);
    let mut tile_ring_caps = vec![(0usize, 0usize, 0usize); tile_count];
    for ring in &analytic.rings {
        let frame_id = entity_remap
            .get(ring.entity_idx as usize)
            .and_then(|opt| *opt)
            .map_or(0, |(fid, _)| fid);
        let orig_l_start = ring.loop_start as usize;
        let orig_l_end = orig_l_start.saturating_add(ring.loop_count as usize);
        let Some(orig_loops) = analytic.ring_loops.get(orig_l_start..orig_l_end) else {
            continue;
        };
        let mut valid_loops = 0usize;
        let mut valid_verts = 0usize;
        for lp in orig_loops {
            let v_start = lp.vert_start as usize;
            let v_end = v_start.saturating_add(lp.vert_count as usize);
            if let Some(verts) = analytic.ring_verts.get(v_start..v_end) {
                valid_loops += 1;
                valid_verts += verts.len();
            }
        }
        if valid_loops > 0 {
            let caps = if frame_id == 0 {
                &mut lod0_ring_caps
            } else {
                &mut tile_ring_caps[(frame_id - 1) as usize]
            };
            caps.0 += 1;
            caps.1 += valid_loops;
            caps.2 += valid_verts;
        }
    }

    // Partition all primitives strictly according to `entity_remap`.
    let mut lod0_lines = Vec::with_capacity(lod0_line_cap);
    let mut lod0_tris = Vec::with_capacity(lod0_tri_cap);
    let mut lod0_texts = Vec::with_capacity(lod0_text_cap);
    let mut lod0_images = Vec::with_capacity(input.images.len());

    let mut tile_lines_buckets: Vec<Vec<XcfLineRecord>> =
        tile_line_caps.into_iter().map(Vec::with_capacity).collect();
    let mut tile_tris_buckets: Vec<Vec<XcfTriRecord>> =
        tile_tri_caps.into_iter().map(Vec::with_capacity).collect();
    let mut tile_texts_buckets: Vec<Vec<ResolvedTextItem>> =
        tile_text_caps.into_iter().map(Vec::with_capacity).collect();

    for mut l in input.lines {
        let (frame_id, local_idx) = entity_remap
            .get(l.entity_idx as usize)
            .and_then(|opt| *opt)
            .unwrap_or((0, l.entity_idx));
        l.entity_idx = local_idx;
        if frame_id == 0 {
            lod0_lines.push(l);
        } else {
            tile_lines_buckets[(frame_id - 1) as usize].push(l);
        }
    }

    for mut t in input.tris {
        let (frame_id, local_idx) = entity_remap
            .get(t.entity_idx as usize)
            .and_then(|opt| *opt)
            .unwrap_or((0, t.entity_idx));
        t.entity_idx = local_idx;
        if frame_id == 0 {
            lod0_tris.push(t);
        } else {
            tile_tris_buckets[(frame_id - 1) as usize].push(t);
        }
    }

    for mut txt in input.texts {
        let (frame_id, local_idx) = entity_remap
            .get(txt.entity_idx as usize)
            .and_then(|opt| *opt)
            .unwrap_or((0, txt.entity_idx));
        txt.entity_idx = local_idx;
        if frame_id == 0 {
            lod0_texts.push(txt);
        } else {
            tile_texts_buckets[(frame_id - 1) as usize].push(txt);
        }
    }

    for mut img in input.images {
        let (frame_id, local_idx) = entity_remap
            .get(img.entity_idx as usize)
            .and_then(|opt| *opt)
            .unwrap_or((0, img.entity_idx));
        debug_assert_eq!(frame_id, 0, "IMG0 entities must always reside in LOD0");
        img.entity_idx = local_idx;
        lod0_images.push(img);
    }

    let mut lod0_analytic = XcfAnalyticChunks {
        arcs: Vec::with_capacity(lod0_arc_cap),
        segs: Vec::with_capacity(lod0_seg_cap),
        rings: Vec::with_capacity(lod0_ring_caps.0),
        ring_loops: Vec::with_capacity(lod0_ring_caps.1),
        ring_verts: Vec::with_capacity(lod0_ring_caps.2),
    };
    let mut tile_analytic_buckets: Vec<XcfAnalyticChunks> = (0..tile_count)
        .map(|i| XcfAnalyticChunks {
            arcs: Vec::with_capacity(tile_arc_caps[i]),
            segs: Vec::with_capacity(tile_seg_caps[i]),
            rings: Vec::with_capacity(tile_ring_caps[i].0),
            ring_loops: Vec::with_capacity(tile_ring_caps[i].1),
            ring_verts: Vec::with_capacity(tile_ring_caps[i].2),
        })
        .collect();

    for mut arc in analytic.arcs {
        let (frame_id, local_idx) = entity_remap
            .get(arc.entity_idx as usize)
            .and_then(|opt| *opt)
            .unwrap_or((0, arc.entity_idx));
        arc.entity_idx = local_idx;
        if frame_id == 0 {
            lod0_analytic.arcs.push(arc);
        } else {
            tile_analytic_buckets[(frame_id - 1) as usize]
                .arcs
                .push(arc);
        }
    }

    for mut seg in analytic.segs {
        let (frame_id, local_idx) = entity_remap
            .get(seg.entity_idx as usize)
            .and_then(|opt| *opt)
            .unwrap_or((0, seg.entity_idx));
        seg.entity_idx = local_idx;
        if frame_id == 0 {
            lod0_analytic.segs.push(seg);
        } else {
            tile_analytic_buckets[(frame_id - 1) as usize]
                .segs
                .push(seg);
        }
    }

    for mut ring in analytic.rings {
        let (frame_id, local_idx) = entity_remap
            .get(ring.entity_idx as usize)
            .and_then(|opt| *opt)
            .unwrap_or((0, ring.entity_idx));
        let orig_l_start = ring.loop_start as usize;
        let orig_l_end = orig_l_start.saturating_add(ring.loop_count as usize);
        let Some(orig_loops) = analytic.ring_loops.get(orig_l_start..orig_l_end) else {
            continue;
        };
        let target = if frame_id == 0 {
            &mut lod0_analytic
        } else {
            &mut tile_analytic_buckets[(frame_id - 1) as usize]
        };
        let new_l_start = target.ring_loops.len() as u32;
        let mut pushed_loops = 0u32;
        for lp in orig_loops {
            let v_start = lp.vert_start as usize;
            let v_end = v_start.saturating_add(lp.vert_count as usize);
            let Some(verts) = analytic.ring_verts.get(v_start..v_end) else {
                continue;
            };
            let new_v_start = target.ring_verts.len() as u32;
            target.ring_verts.extend_from_slice(verts);
            target.ring_loops.push(XcfRingLoop {
                vert_start: new_v_start,
                vert_count: verts.len() as u32,
            });
            pushed_loops += 1;
        }
        if pushed_loops > 0 {
            ring.loop_start = new_l_start;
            ring.loop_count = pushed_loops;
            ring.entity_idx = local_idx;
            target.rings.push(ring);
        }
    }

    let mut tile_buckets = Vec::with_capacity(tile_count);
    for (tile_idx, ((tile_id, grid_x, grid_y, hilbert_code), entities)) in
        tile_meta.into_iter().zip(tile_entities_buckets).enumerate()
    {
        tile_buckets.push(TileBucket {
            tile_id,
            grid_x,
            grid_y,
            hilbert_code,
            entities,
            lines: core::mem::take(&mut tile_lines_buckets[tile_idx]),
            tris: core::mem::take(&mut tile_tris_buckets[tile_idx]),
            texts: core::mem::take(&mut tile_texts_buckets[tile_idx]),
            analytic: core::mem::take(&mut tile_analytic_buckets[tile_idx]),
        });
    }

    PartitionedBuckets {
        head: input.head,
        grid_order,
        lod0_lines,
        lod0_tris,
        lod0_texts,
        lod0_images,
        lod0_entities,
        lod0_analytic,
        tile_buckets,
        entity_remap,
    }
}

/// Stage 3B-2: sorts, builds tile-local `STR0`, and raw-encodes all `K` isolated `TileBucket`s
/// concurrently in exact `0..K` order using the active vectorizer thread pool.
pub(crate) fn encode_progressive_tile_buckets(
    head: XcfSceneHead,
    grid_order: u8,
    tile_buckets: Vec<TileBucket>,
    threads: usize,
) -> Result<(Vec<XcfTileEntry>, Vec<VectorizedTile>), VectorizeError> {
    let tile_count = tile_buckets.len();
    let encoded = crate::parallel::par_try_map_indexed(threads, tile_buckets, |_idx, bucket| {
        encode_single_tile_bucket(head, grid_order, bucket, threads)
    })?;
    let mut lod0_tile_entries = Vec::with_capacity(tile_count);
    let mut tiles = Vec::with_capacity(tile_count);
    for (entry, tile) in encoded {
        lod0_tile_entries.push(entry);
        tiles.push(tile);
    }
    Ok((lod0_tile_entries, tiles))
}

fn encode_single_tile_bucket(
    head: XcfSceneHead,
    grid_order: u8,
    bucket: TileBucket,
    threads: usize,
) -> Result<(XcfTileEntry, VectorizedTile), VectorizeError> {
    let TileBucket {
        tile_id,
        grid_x: gx,
        grid_y: gy,
        hilbert_code: hcode,
        entities: tile_ents,
        lines: mut t_lines,
        tris: mut t_tris,
        texts: t_text_items,
        analytic: t_analytic,
    } = bucket;

    sort_lines_and_tris_with_threads(&mut t_lines, &mut t_tris, threads);

    // Compute tight RTE bounding box covering all primitives and entities in this tile.
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut include = |x: f32, y: f32| {
        if x.is_finite() && y.is_finite() {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    };
    for l in &t_lines {
        include(l.p0[0], l.p0[1]);
        include(l.p1[0], l.p1[1]);
    }
    for t in &t_tris {
        include(t.v0[0], t.v0[1]);
        include(t.v1[0], t.v1[1]);
        include(t.v2[0], t.v2[1]);
    }
    for txt in &t_text_items {
        let adv = txt.advance_units.max(0.1);
        let ux = txt.basis_u[0] * adv;
        let uy = txt.basis_u[1] * adv;
        let vx = txt.basis_v[0];
        let vy = txt.basis_v[1];
        include(txt.anchor_rte[0], txt.anchor_rte[1]);
        include(txt.anchor_rte[0] + ux, txt.anchor_rte[1] + uy);
        include(txt.anchor_rte[0] + vx, txt.anchor_rte[1] + vy);
        include(txt.anchor_rte[0] + ux + vx, txt.anchor_rte[1] + uy + vy);
    }
    for e in &tile_ents {
        include(e.bbox_rte[0], e.bbox_rte[1]);
        include(e.bbox_rte[2], e.bbox_rte[3]);
    }
    for s in &t_analytic.segs {
        include(s.p0_rte[0], s.p0_rte[1]);
        include(s.p1_rte[0], s.p1_rte[1]);
    }
    for a in &t_analytic.arcs {
        let [ax0, ay0, ax1, ay1] = crate::swept_arc_bbox_f64(
            a.center_rel_f64,
            a.radius_f64,
            a.start_angle_rad,
            a.sweep_angle_rad,
            (a.flags & xcad_core::ARC_FLAG_FULL_CIRCLE) != 0,
        );
        include(ax0 as f32, ay0 as f32);
        include(ax1 as f32, ay1 as f32);
    }
    for r in &t_analytic.rings {
        include(r.bbox_rte[0], r.bbox_rte[1]);
        include(r.bbox_rte[2], r.bbox_rte[3]);
    }
    let bbox_rte = if min_x.is_finite() {
        [min_x, min_y, max_x, max_y]
    } else {
        [0.0; 4]
    };

    // Build tile-local `STR0` only when `TXT0` is non-empty.
    let mut tile_pool = XcfStringPool::new();
    let mut t_texts = Vec::with_capacity(t_text_items.len());
    for txt in t_text_items {
        let (text_off, text_len) = tile_pool
            .push(&txt.text)
            .map_err(|e| VectorizeError::Encode(e.to_string()))?;
        let (font_off, font_len) = tile_pool
            .push(&txt.font)
            .map_err(|e| VectorizeError::Encode(e.to_string()))?;
        t_texts.push(XcfTextRecord {
            anchor_rte: txt.anchor_rte,
            basis_u: txt.basis_u,
            basis_v: txt.basis_v,
            rgba: txt.rgba,
            layer_id: txt.layer_id,
            viewport_id: txt.viewport_id,
            decor_flags: txt.decor_flags,
            order_and_flags: txt.order_and_flags,
            text_off,
            text_len,
            font_off,
            font_len,
            entity_idx: txt.entity_idx,
        });
    }

    let prim_count =
        u32::try_from(t_lines.len() + t_tris.len() + t_texts.len()).unwrap_or(u32::MAX);
    let entity_count = u32::try_from(tile_ents.len()).unwrap_or(u32::MAX);

    let mut tile_scene = XcfScene::empty_model();
    tile_scene.head = head;
    tile_scene.strings = tile_pool.into_bytes();
    tile_scene.lines = t_lines;
    tile_scene.tris = t_tris;
    tile_scene.texts = t_texts;
    tile_scene.entities = tile_ents;

    let xcf_raw_bytes = tile_scene
        .encode_with_analytic(&t_analytic, XcfMode::ProgressiveTile, XcfCompression::Raw)
        .map_err(|e| VectorizeError::Encode(format!("failed encoding tile {tile_id}: {e}")))?;
    // Read canonical XXH3-64 checksum from XcfHeader offset 16..24 (zero-padding fixed header).
    let mut csum_bytes = [0u8; 8];
    csum_bytes.copy_from_slice(&xcf_raw_bytes[16..24]);
    let etag_xxh3 = u64::from_le_bytes(csum_bytes);
    let raw_byte_len = u32::try_from(xcf_raw_bytes.len())
        .map_err(|_| VectorizeError::Encode("tile raw_byte_len overflow".to_string()))?;

    let tile_entry = XcfTileEntry {
        bbox_rte,
        hilbert_code: hcode,
        prim_count,
        raw_byte_len,
        entity_count,
        etag_xxh3,
        tile_id,
        grid_x: gx,
        grid_y: gy,
        grid_order,
        flags: 0,
        reserved: [0; 2],
    };

    let tile = VectorizedTile {
        tile_id,
        grid_x: gx,
        grid_y: gy,
        grid_order,
        hilbert_code: hcode,
        bbox_rte,
        prim_count,
        entity_count,
        etag_xxh3,
        scene: tile_scene,
        xcf_raw_bytes,
    };

    Ok((tile_entry, tile))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn sort_lines_and_tris(lines: &mut [XcfLineRecord], tris: &mut [XcfTriRecord]) {
    sort_lines_and_tris_with_threads(lines, tris, 1);
}

pub(crate) fn sort_lines_and_tris_with_threads(
    lines: &mut [XcfLineRecord],
    tris: &mut [XcfTriRecord],
    threads: usize,
) {
    crate::parallel::par_join(
        threads,
        || crate::parallel::par_sort_by_key(threads, lines, |l| l.layer_id),
        || {
            crate::parallel::par_sort_by_key(threads, tris, |t| {
                let flags = unpack_order_flags(t.order_and_flags);
                let is_translucent = (flags & TRI_FLAG_TRANSLUCENT) != 0;
                if is_translucent {
                    (1u8, 0u16, unpack_draw_order(t.order_and_flags))
                } else {
                    (0u8, t.layer_id, 0u32)
                }
            });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        collect_referenced_rasters, vectorize_document, vectorize_document_bundles,
        VectorizeOptions,
    };
    use proptest::prelude::*;
    use std::collections::HashMap;
    use xcad_core::{
        read_str, unpack_entity_ref, XcfHeader, XcfStreamValidator, IMG_FLAG_CLIP_INVERTED,
        IMG_FLAG_TRANSPARENT, TRI_FLAG_WIPEOUT_MASK,
    };
    use xcad_dwg_sandbox::{
        CadColor, CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadLayer, CadLayout,
        CadRasterImage, CadViewport,
    };

    fn validate_frame_both_paths(raw: &[u8]) -> (XcfHeader, XcfScene) {
        let (hdr, scene) = XcfScene::decode(raw).expect("XcfScene::decode must succeed");
        let mut validator = XcfStreamValidator::new();
        for chunk in raw.chunks(37) {
            validator
                .push(chunk)
                .expect("XcfStreamValidator::push must succeed");
        }
        validator
            .finish()
            .expect("XcfStreamValidator::finish must succeed");
        (hdr, scene)
    }

    fn simple_case_fold_1to1(s: &str) -> Vec<char> {
        s.chars()
            .map(|c| {
                let mut lower = c.to_lowercase();
                let first = lower.next().unwrap_or(c);
                if lower.next().is_none() {
                    first
                } else {
                    c
                }
            })
            .collect()
    }

    #[test]
    fn hilbert_curve_is_bijective_and_adjacent_for_4x4_and_8x8() {
        for n in [4u32, 8u32] {
            let total = (n * n) as usize;
            let mut inv: Vec<Option<(u32, u32)>> = vec![None; total];
            for y in 0..n {
                for x in 0..n {
                    let d = xy_to_hilbert(n, x, y) as usize;
                    assert!(d < total, "hilbert code out of range for n={n}");
                    assert!(inv[d].is_none(), "duplicate hilbert code {d} for n={n}");
                    inv[d] = Some((x, y));
                }
            }
            for d in 0..total - 1 {
                let (x0, y0) = inv[d].unwrap();
                let (x1, y1) = inv[d + 1].unwrap();
                let manhattan = x0.abs_diff(x1) + y0.abs_diff(y1);
                assert_eq!(
                    manhattan,
                    1,
                    "hilbert step {d}->{} for n={n} is not unit Manhattan adjacent",
                    d + 1
                );
            }
        }
    }

    #[test]
    fn normalize_raster_basename_handles_slashes_unicode_nfc_and_case() {
        assert_eq!(
            normalize_raster_basename(r"D:\Plans\SubDir\SitePlan_01.PNG"),
            "siteplan_01.png"
        );
        assert_eq!(
            normalize_raster_basename("/srv/assets/Floor/Map.JPEG"),
            "map.jpeg"
        );
        // NFD ('e' + U+0301) must normalize identically to NFC (U+00E9).
        assert_eq!(
            normalize_raster_basename("dir/Cafe\u{0301}_Plan.PNG"),
            normalize_raster_basename("other\\caf\u{00E9}_plan.png")
        );
        assert_eq!(normalize_raster_basename("   "), "");
    }

    #[test]
    fn img0_emission_clip_polygon_fade_alpha_and_hash_binding() {
        let mut doc = CadDocument::new("DXF");
        doc.image_defs
            .insert(0x10, r"..\Rasters\Site_Overlay.PNG".to_string());
        doc.image_defs
            .insert(0x20, "/images/Missing_Photo.JPG".to_string());

        let img_rect_clip = CadEntity {
            common: CadEntityCommon {
                handle: 101,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::RasterImage(CadRasterImage {
                ins_pt: [10.0, 20.0, 0.0],
                u_vec: [0.5, 0.0, 0.0],
                v_vec: [0.0, 0.25, 0.0],
                image_size: [200.0, 100.0],
                imagedef_handle: 0x10,
                display_flags: 0x04 | 0x08,
                clipping_enabled: true,
                clip_boundary_type: 1,
                clip_inverted: true,
                fade: 20, // 80% opacity -> alpha = 204
                clip_verts: vec![[10.0, 10.0], [190.0, 90.0]],
            }),
        };

        let img_unbound_poly = CadEntity {
            common: CadEntityCommon {
                handle: 102,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::RasterImage(CadRasterImage {
                ins_pt: [200.0, 20.0, 0.0],
                u_vec: [1.0, 0.0, 0.0],
                v_vec: [0.0, 1.0, 0.0],
                image_size: [80.0, 60.0],
                imagedef_handle: 0x20,
                display_flags: 0x04,
                clipping_enabled: true,
                clip_boundary_type: 2,
                clip_inverted: false,
                fade: 0,
                clip_verts: vec![[0.0, 0.0], [80.0, 0.0], [40.0, 60.0]],
            }),
        };

        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![img_rect_clip, img_unbound_poly],
        });

        let mut raster_hashes = HashMap::new();
        raster_hashes.insert("site_overlay.png".to_string(), 0xABCD_EF01_2345_6789u64);
        let opts = VectorizeOptions {
            progressive_threshold_prims: 300_000,
            raster_hashes,
        };
        let bundles = vectorize_document_bundles(&doc, &opts).unwrap();
        assert_eq!(bundles.len(), 1);
        let b = &bundles[0];
        assert_eq!(b.primary_mode, XcfMode::Compact);
        assert_eq!(
            b.referenced_rasters,
            vec![
                "missing_photo.jpg".to_string(),
                "site_overlay.png".to_string()
            ]
        );
        assert_eq!(collect_referenced_rasters(&doc), b.referenced_rasters);

        let (_, scene) = validate_frame_both_paths(&b.primary_xcf_raw_bytes);
        assert_eq!(scene.images.len(), 2);

        let r0 = scene.images[0];
        assert_eq!(r0.asset_hash64, 0xABCD_EF01_2345_6789u64);
        assert!((r0.u_extent[0] - 100.0).abs() < 1e-4);
        assert!((r0.v_extent[1] - 25.0).abs() < 1e-4);
        assert_eq!(r0.clip_vert_count, 4);
        assert_eq!(r0.alpha, 204);
        let f0 = unpack_order_flags(r0.order_and_flags);
        assert_ne!(f0 & IMG_FLAG_TRANSPARENT, 0);
        assert_ne!(f0 & IMG_FLAG_CLIP_INVERTED, 0);
        assert_eq!(
            read_str(&scene.strings, r0.name_off, r0.name_len).unwrap(),
            "site_overlay.png"
        );

        let r1 = scene.images[1];
        assert_eq!(r1.asset_hash64, 0);
        assert_eq!(r1.clip_vert_count, 3);
        assert_eq!(r1.alpha, 255);
        assert_eq!(
            read_str(&scene.strings, r1.name_off, r1.name_len).unwrap(),
            "missing_photo.jpg"
        );
    }

    #[test]
    fn convert_twice_byte_exact_determinism_across_lod0_tiles_and_search() {
        let mut doc = CadDocument::new("DXF");
        doc.layers.push(CadLayer {
            name: "A-WALL".to_string(),
            ..CadLayer::default()
        });
        doc.image_defs.insert(0x55, "ortho/Aerial.PNG".to_string());

        let mut entities = Vec::new();
        // Add 1 raster image, 2 wipeouts, 20 texts (SHX + CJK), and 120 spatial lines.
        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 1,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::RasterImage(CadRasterImage {
                ins_pt: [0.0, 0.0, 0.0],
                u_vec: [1.0, 0.0, 0.0],
                v_vec: [0.0, 1.0, 0.0],
                image_size: [100.0, 100.0],
                imagedef_handle: 0x55,
                ..CadRasterImage::default()
            }),
        });
        for w in 0..2u64 {
            let base = (w as f64) * 400.0;
            entities.push(CadEntity {
                common: CadEntityCommon {
                    handle: 10 + w,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Wipeout {
                    boundary: vec![
                        [base, base],
                        [base + 50.0, base],
                        [base + 50.0, base + 50.0],
                        [base, base + 50.0],
                    ],
                    elevation: 0.0,
                },
            });
        }
        for i in 0..120u64 {
            let x = ((i % 12) as f64) * 100.0;
            let y = ((i / 12) as f64) * 100.0;
            entities.push(CadEntity {
                common: CadEntityCommon {
                    handle: 100 + i,
                    layer: if i % 4 == 0 {
                        "A-WALL".to_string()
                    } else {
                        "0".to_string()
                    },
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [x, y, 0.0],
                    end: [x + 12.0, y + 8.0, 0.0],
                },
            });
        }
        for t in 0..12u64 {
            let x = ((t % 4) as f64) * 300.0;
            let y = ((t / 4) as f64) * 300.0;
            entities.push(CadEntity {
                common: CadEntityCommon {
                    handle: 500 + t,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Text {
                    ins_pt: [x, y, 0.0],
                    align_pt: [x, y],
                    height: 8.0,
                    rotation_rad: 0.25,
                    width_factor: 1.0,
                    oblique_rad: 0.1,
                    horiz_align: 0,
                    vert_align: 0,
                    style: "Standard".to_string(),
                    raw_text: format!("Axis-{t} 轴号{t}"),
                },
            });
        }

        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities,
        });

        let mut hashes = HashMap::new();
        hashes.insert("aerial.png".to_string(), 0x1234_5678_9ABC_DEF0u64);
        let opts = VectorizeOptions {
            progressive_threshold_prims: 40,
            raster_hashes: hashes,
        };

        let run1 = vectorize_document_bundles(&doc, &opts).unwrap();
        let run2 = vectorize_document_bundles(&doc, &opts).unwrap();

        assert_eq!(run1.len(), 1);
        assert_eq!(run1[0].primary_mode, XcfMode::ProgressiveLod0);
        assert!(!run1[0].tiles.is_empty());
        assert_eq!(run1[0].primary_xcf_raw_bytes, run2[0].primary_xcf_raw_bytes);
        assert_eq!(run1[0].search_xcf_raw_bytes, run2[0].search_xcf_raw_bytes);
        assert_eq!(run1[0].tiles.len(), run2[0].tiles.len());
        for (t1, t2) in run1[0].tiles.iter().zip(run2[0].tiles.iter()) {
            assert_eq!(t1.xcf_raw_bytes, t2.xcf_raw_bytes);
            assert_eq!(t1.etag_xxh3, t2.etag_xxh3);
        }
    }

    #[test]
    fn lod0_tier0_250k_hard_cap_overflows_excess_wipeouts_to_tiles() {
        // Each 50-vertex convex wipeout emits 48 triangles + 50 frame lines = 98 primitives.
        // 2,600 wipeouts = 254,800 primitives (> 250,000 hard cap!), plus 20 normal lines.
        let mut doc = CadDocument::new("DXF");
        let mut entities = Vec::with_capacity(2620);
        let n_verts = 50usize;
        let base_ring: Vec<[f64; 2]> = (0..n_verts)
            .map(|k| {
                let a = std::f64::consts::TAU * (k as f64) / (n_verts as f64);
                [a.cos() * 2.0, a.sin() * 2.0]
            })
            .collect();

        for i in 0..2600u64 {
            let ox = ((i % 52) as f64) * 20.0;
            let oy = ((i / 52) as f64) * 20.0;
            let boundary = base_ring.iter().map(|p| [p[0] + ox, p[1] + oy]).collect();
            entities.push(CadEntity {
                common: CadEntityCommon {
                    handle: 1 + i,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Wipeout {
                    boundary,
                    elevation: 0.0,
                },
            });
        }
        for i in 0..20u64 {
            let ox = (i as f64) * 50.0;
            entities.push(CadEntity {
                common: CadEntityCommon {
                    handle: 10_000 + i,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [ox, 0.0, 0.0],
                    end: [ox + 100.0, 100.0, 0.0],
                },
            });
        }

        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities,
        });

        let opts = VectorizeOptions {
            progressive_threshold_prims: 100_000,
            raster_hashes: HashMap::new(),
        };
        let bundles = vectorize_document_bundles(&doc, &opts).unwrap();
        let b = &bundles[0];
        assert_eq!(b.primary_mode, XcfMode::ProgressiveLod0);

        let lod0_prims =
            b.primary_scene.lines.len() + b.primary_scene.tris.len() + b.primary_scene.texts.len();
        assert!(
            lod0_prims <= LOD0_TIER0_HARD_CAP_PRIMS,
            "LOD0 primitives {lod0_prims} must be capped at <= {LOD0_TIER0_HARD_CAP_PRIMS}"
        );
        assert!(
            !b.tiles.is_empty(),
            "overflow wipeouts and normal lines must spill into tiles"
        );
        // Because Tier 0 reached the 250k hard cap, Tier 1-3 budget is 0 so ALL 20 normal lines
        // (entity_kind == 1) must be placed in tiles rather than LOD0.
        assert!(
            b.primary_scene.entities.iter().all(|e| e.entity_kind == 9),
            "only Tier-0 wipeouts should be admitted into LOD0 when Tier-0 hits 250k cap"
        );
        let tile_ent_total: usize = b.tiles.iter().map(|t| t.scene.entities.len()).sum();
        assert_eq!(b.primary_scene.entities.len() + tile_ent_total, 2620);
    }

    // P-09 (256 cases): Entity-granularity LOD0 + Hilbert Tiles conservation, WIPEOUT placement,
    // strict disjoint ENT0 & primitive partition, draw_order parity with Compact, and dual validation.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p09_progressive_lod0_and_hilbert_tiles_conservation_and_order_parity(
            line_specs in prop::collection::vec((0.0f64..1000.0, 0.0f64..1000.0, 1.0f64..80.0, 0u8..3u8, any::<bool>()), 25..60),
            wipeout_specs in prop::collection::vec((20.0f64..950.0, 20.0f64..950.0, 5.0f64..40.0), 1..5),
            text_specs in prop::collection::vec((20.0f64..950.0, 20.0f64..950.0, prop::sample::select(vec!["A1", "墙体", "梁B2", "柱C3", "轴网"])), 2..8),
            is_paper in any::<bool>(),
        ) {
            let mut doc = CadDocument::new("DXF");
            doc.layers = vec![
                CadLayer { name: "0".to_string(), ..CadLayer::default() },
                CadLayer { name: "A-WALL".to_string(), ..CadLayer::default() },
                CadLayer { name: "DETAIL".to_string(), ..CadLayer::default() },
            ];

            let mut model_entities = Vec::new();
            let mut next_handle = 1u64;

            for (x, y, len, lyr_idx, translucent_solid) in line_specs {
                let layer = doc.layers[lyr_idx as usize].name.clone();
                if translucent_solid {
                    model_entities.push(CadEntity {
                        common: CadEntityCommon {
                            handle: next_handle,
                            layer,
                            alpha: 160,
                            color: CadColor::Aci(3),
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::Solid {
                            elevation: 0.0,
                            corners: [[x, y], [x + len, y], [x, y + len], [x + len, y + len]],
                        },
                    });
                } else {
                    model_entities.push(CadEntity {
                        common: CadEntityCommon {
                            handle: next_handle,
                            layer,
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::Line {
                            start: [x, y, 0.0],
                            end: [x + len, y + len * 0.5, 0.0],
                        },
                    });
                }
                next_handle += 1;
            }

            for (x, y, sz) in wipeout_specs {
                model_entities.push(CadEntity {
                    common: CadEntityCommon {
                        handle: next_handle,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Wipeout {
                        boundary: vec![[x, y], [x + sz, y], [x + sz, y + sz], [x, y + sz]],
                        elevation: 0.0,
                    },
                });
                next_handle += 1;
            }

            for (x, y, txt) in text_specs {
                model_entities.push(CadEntity {
                    common: CadEntityCommon {
                        handle: next_handle,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Text {
                        ins_pt: [x, y, 0.0],
                        align_pt: [x, y],
                        height: 6.0,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        horiz_align: 0,
                        vert_align: 0,
                        style: "Standard".to_string(),
                        raw_text: txt.to_string(),
                    },
                });
                next_handle += 1;
            }

            doc.layouts.push(CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: model_entities,
            });

            if is_paper {
                let vp1 = CadEntity {
                    common: CadEntityCommon {
                        handle: 90_001,
                        layer: "0".to_string(),
                        in_paper_space: true,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Viewport(CadViewport {
                        id: 2,
                        active: true,
                        paper_center: [100.0, 100.0],
                        paper_size: [180.0, 180.0],
                        model_target: [500.0, 500.0, 0.0],
                        view_dir: [0.0, 0.0, 1.0],
                        view_center_dcs: [0.0, 0.0],
                        view_height_dcs: 1050.0,
                        view_twist_rad: 0.0,
                        frozen_layers: Vec::new(),
                        clip_polygon: Vec::new(),
                        status_flags: 0,
                    }),
                };
                let vp2 = CadEntity {
                    common: CadEntityCommon {
                        handle: 90_002,
                        layer: "0".to_string(),
                        in_paper_space: true,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Viewport(CadViewport {
                        id: 3,
                        active: true,
                        paper_center: [300.0, 100.0],
                        paper_size: [180.0, 180.0],
                        model_target: [500.0, 500.0, 0.0],
                        view_dir: [0.0, 0.0, 1.0],
                        view_center_dcs: [0.0, 0.0],
                        view_height_dcs: 1050.0,
                        view_twist_rad: 0.0,
                        frozen_layers: Vec::new(),
                        clip_polygon: Vec::new(),
                        status_flags: 0,
                    }),
                };
                doc.layouts.push(CadLayout {
                    name: "Layout1".to_string(),
                    block_name: "*Paper_Space".to_string(),
                    is_paper: true,
                    tab_order: 1,
                    entities: vec![vp1, vp2],
                });
            }

            let compact_layouts = vectorize_document(&doc).unwrap();
            let prog_opts = VectorizeOptions {
                progressive_threshold_prims: 20,
                raster_hashes: HashMap::new(),
            };
            let prog_bundles = vectorize_document_bundles(&doc, &prog_opts).unwrap();
            prop_assert_eq!(compact_layouts.len(), prog_bundles.len());

            for (compact, bundle) in compact_layouts.iter().zip(prog_bundles.iter()) {
                prop_assert_eq!(bundle.primary_mode, XcfMode::ProgressiveLod0);

                // 1. Dual validation on LOD0, every TILE_k, and search.xcf.
                let (_, lod0) = validate_frame_both_paths(&bundle.primary_xcf_raw_bytes);
                let (_, search) = validate_frame_both_paths(&bundle.search_xcf_raw_bytes);
                prop_assert_eq!(lod0.tiles.len(), bundle.tiles.len());

                let mut prev_hcode: Option<u32> = None;
                for (k, tile) in bundle.tiles.iter().enumerate() {
                    let (tile_hdr, tile_scene) = validate_frame_both_paths(&tile.xcf_raw_bytes);
                    prop_assert_eq!(tile_hdr.mode().unwrap(), XcfMode::ProgressiveTile);
                    prop_assert_eq!(tile_scene.head, lod0.head);
                    prop_assert_eq!(lod0.tiles[k].etag_xxh3, tile_hdr.checksum_xxh3);
                    prop_assert_eq!(lod0.tiles[k].raw_byte_len as usize, tile.xcf_raw_bytes.len());
                    prop_assert_eq!(tile_scene.strings.is_empty(), tile_scene.texts.is_empty());
                    if let Some(prev) = prev_hcode {
                        prop_assert!(lod0.tiles[k].hilbert_code > prev);
                    }
                    prev_hcode = Some(lod0.tiles[k].hilbert_code);

                    // 2. Zero WIPEOUT masks in tiles (all WIPEOUTs must live in LOD0).
                    for tri in &tile_scene.tris {
                        prop_assert_eq!(unpack_order_flags(tri.order_and_flags) & TRI_FLAG_WIPEOUT_MASK, 0);
                    }
                    for ent in &tile_scene.entities {
                        prop_assert_ne!(ent.entity_kind, 9);
                    }
                }

                // 3. Exact ENT0 conservation across LOD0 U TILE_*.
                let ent_key = |e: &XcfEntityRecord| {
                    (
                        e.handle,
                        e.layer_id,
                        e.entity_kind,
                        e.viewport_id,
                        e.geom_hash32,
                        e.bbox_rte.map(f32::to_bits),
                    )
                };
                let mut compact_ents: Vec<_> = compact.scene.entities.iter().map(ent_key).collect();
                let mut split_ents: Vec<_> = lod0.entities.iter().map(ent_key).collect();
                for tile in &bundle.tiles {
                    split_ents.extend(tile.scene.entities.iter().map(ent_key));
                }
                compact_ents.sort_unstable();
                split_ents.sort_unstable();
                prop_assert_eq!(split_ents, compact_ents);

                // 4. Exact LIN0, TRI0, TXT0 conservation AND draw_order parity with Compact.
                let line_key = |l: &XcfLineRecord| {
                    (
                        l.p0.map(f32::to_bits),
                        l.p1.map(f32::to_bits),
                        l.rgba,
                        l.layer_id,
                        l.viewport_id,
                        l.lwt_01mm,
                        l.order_and_flags,
                    )
                };
                let mut compact_lines: Vec<_> = compact.scene.lines.iter().map(line_key).collect();
                let mut split_lines: Vec<_> = lod0.lines.iter().map(line_key).collect();
                for tile in &bundle.tiles {
                    split_lines.extend(tile.scene.lines.iter().map(line_key));
                }
                compact_lines.sort_unstable();
                split_lines.sort_unstable();
                prop_assert_eq!(split_lines, compact_lines);

                let tri_key = |t: &XcfTriRecord| {
                    (
                        t.v0.map(f32::to_bits),
                        t.v1.map(f32::to_bits),
                        t.v2.map(f32::to_bits),
                        t.rgba,
                        t.layer_id,
                        t.viewport_id,
                        t.order_and_flags,
                    )
                };
                let mut compact_tris: Vec<_> = compact.scene.tris.iter().map(tri_key).collect();
                let mut split_tris: Vec<_> = lod0.tris.iter().map(tri_key).collect();
                for tile in &bundle.tiles {
                    split_tris.extend(tile.scene.tris.iter().map(tri_key));
                }
                compact_tris.sort_unstable();
                split_tris.sort_unstable();
                prop_assert_eq!(split_tris, compact_tris);

                let text_key = |scene: &XcfScene, t: &XcfTextRecord| {
                    (
                        t.anchor_rte.map(f32::to_bits),
                        t.basis_u.map(f32::to_bits),
                        t.basis_v.map(f32::to_bits),
                        t.rgba,
                        t.layer_id,
                        t.viewport_id,
                        t.decor_flags,
                        t.order_and_flags,
                        read_str(&scene.strings, t.text_off, t.text_len).unwrap().to_string(),
                        read_str(&scene.strings, t.font_off, t.font_len).unwrap().to_string(),
                    )
                };
                let mut compact_texts: Vec<_> = compact
                    .scene
                    .texts
                    .iter()
                    .map(|t| text_key(&compact.scene, t))
                    .collect();
                let mut split_texts: Vec<_> = lod0
                    .texts
                    .iter()
                    .map(|t| text_key(&lod0, t))
                    .collect();
                for tile in &bundle.tiles {
                    split_texts.extend(
                        tile.scene
                            .texts
                            .iter()
                            .map(|t| text_key(&tile.scene, t)),
                    );
                }
                compact_texts.sort();
                split_texts.sort();
                prop_assert_eq!(split_texts, compact_texts);

                // 5. Every SRH0.entity_ref points to a valid (frame_id, local_entity_idx).
                for srh in &search.search_runs {
                    if let Some((frame_id, local_idx)) = unpack_entity_ref(srh.entity_ref) {
                        let target_ent = if frame_id == 0 {
                            lod0.entities.get(local_idx as usize)
                        } else {
                            bundle
                                .tiles
                                .get((frame_id - 1) as usize)
                                .and_then(|t| t.scene.entities.get(local_idx as usize))
                        };
                        prop_assert!(target_ent.is_some());
                        let ent = target_ent.unwrap();
                        prop_assert_eq!(ent.layer_id, srh.layer_id);
                        prop_assert_eq!(ent.viewport_id, srh.viewport_id);
                    }
                }
            }
        }
    }

    // P-10 (256 cases): Mixed CJK/Latin/space search.xcf (SRH0 + CHR0) under arbitrary rotation
    // & oblique shear: 1:1 simple case folding has zero index drift and every CHR0 oriented
    // parallelogram accurately matches rotated/sheared local 4-corner geometry.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p10_search_index_char_boxes_exact_oriented_parallelograms_and_case_folding(
            prefix in "[A-Za-z0-9 ]{1,6}",
            cjk in prop::collection::vec(prop::sample::select(vec!['建', '筑', '平', '面', '轴', '柱', '梁', '渝']), 1..5),
            suffix in "[A-Za-z0-9]{1,5}",
            rot_deg in -180.0f64..180.0f64,
            oblique_deg in -80.0f64..80.0f64,
            height in 2.0f64..40.0f64,
            width_factor in 0.5f64..2.0f64,
            tx in -500.0f64..500.0f64,
            ty in -500.0f64..500.0f64,
        ) {
            let cjk_str: String = cjk.into_iter().collect();
            let raw_text = format!("{prefix}{cjk_str}{suffix}");
            let mut doc = CadDocument::new("DXF");
            doc.layouts.push(CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: vec![CadEntity {
                    common: CadEntityCommon {
                        handle: 42,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Text {
                        ins_pt: [tx, ty, 0.0],
                        align_pt: [tx, ty],
                        height,
                        rotation_rad: rot_deg.to_radians(),
                        width_factor,
                        oblique_rad: oblique_deg.to_radians(),
                        horiz_align: 0,
                        vert_align: 0,
                        style: "Standard".to_string(),
                        raw_text: raw_text.clone(),
                    },
                }],
            });

            let bundles = vectorize_document_bundles(&doc, &VectorizeOptions::default()).unwrap();
            let b = &bundles[0];
            let (_, search) = validate_frame_both_paths(&b.search_xcf_raw_bytes);
            prop_assert_eq!(search.search_runs.len(), 1);

            let srh = search.search_runs[0];
            let stored_text = read_str(&search.strings, srh.text_off, srh.text_len).unwrap();
            prop_assert_eq!(stored_text, raw_text.as_str());
            prop_assert_eq!(srh.chr_count as usize, stored_text.chars().count());

            // 1:1 Unicode simple case-folding query for mixed-case suffix + preceding CJK char.
            let query_src = format!("{}{}", cjk_str.chars().last().unwrap(), suffix.to_ascii_lowercase());
            let hay_folded = simple_case_fold_1to1(stored_text);
            let needle_folded = simple_case_fold_1to1(&query_src);
            prop_assert_eq!(hay_folded.len(), srh.chr_count as usize);

            let match_pos = hay_folded
                .windows(needle_folded.len())
                .position(|w| w == needle_folded.as_slice());
            prop_assert!(match_pos.is_some(), "expected 1:1 case-folded match for {query_src:?} in {stored_text:?}");
            let match_start = match_pos.unwrap();

            let (sin_r, cos_r) = rot_deg.to_radians().sin_cos();
            let shear = oblique_deg.to_radians().tan();
            let exp_hv = [
                ((-sin_r + cos_r * shear) * height) as f32,
                ((cos_r + sin_r * shear) * height) as f32,
            ];

            let boxes = &search.char_boxes
                [srh.chr_start as usize..(srh.chr_start + srh.chr_count) as usize];
            for offset in 0..needle_folded.len() {
                let cb = boxes[match_start + offset];
                // Verify exact sheared height_v vector and orientation of adv_u along (cos_r, sin_r).
                prop_assert!((cb.height_v[0] - exp_hv[0]).abs() < 1e-2);
                prop_assert!((cb.height_v[1] - exp_hv[1]).abs() < 1e-2);

                let adv_len = cb.adv_u[0].hypot(cb.adv_u[1]);
                prop_assert!(adv_len > 0.0);
                let dot_u = (cb.adv_u[0] * cos_r as f32 + cb.adv_u[1] * sin_r as f32) / adv_len;
                prop_assert!(dot_u > 0.999, "adv_u must align with text rotation dir_u, dot={dot_u}");

                // All 4 parallelogram corners must lie strictly within srh.bbox_rte.
                let corners = [
                    cb.origin_rte,
                    [cb.origin_rte[0] + cb.adv_u[0], cb.origin_rte[1] + cb.adv_u[1]],
                    [cb.origin_rte[0] + cb.height_v[0], cb.origin_rte[1] + cb.height_v[1]],
                    [
                        cb.origin_rte[0] + cb.adv_u[0] + cb.height_v[0],
                        cb.origin_rte[1] + cb.adv_u[1] + cb.height_v[1],
                    ],
                ];
                for c in corners {
                    prop_assert!(c[0] >= srh.bbox_rte[0] - 1e-3 && c[0] <= srh.bbox_rte[2] + 1e-3);
                    prop_assert!(c[1] >= srh.bbox_rte[1] - 1e-3 && c[1] <= srh.bbox_rte[3] + 1e-3);
                }
            }

            // Consecutive characters must connect head-to-tail: boxes[i].origin + boxes[i].adv_u == boxes[i+1].origin.
            for w in boxes.windows(2) {
                let expected_next = [w[0].origin_rte[0] + w[0].adv_u[0], w[0].origin_rte[1] + w[0].adv_u[1]];
                prop_assert!((w[1].origin_rte[0] - expected_next[0]).abs() < 1e-2);
                prop_assert!((w[1].origin_rte[1] - expected_next[1]).abs() < 1e-2);
            }
        }
    }

    #[test]
    fn discards_1e219_outlier_without_poisoning_extents_or_emitting_inf_rte() {
        let mut doc = CadDocument::new("DXF");
        doc.image_defs.insert(900, "site_plan.png".to_string());
        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: vec![
                CadEntity {
                    common: CadEntityCommon {
                        handle: 1,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [1000.0, 500.0, 0.0],
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 2,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [-6.171_184_269_216_957e219, -6.378_485_032_782_385e216, 0.0],
                        end: [6.171_184_269_216_957e219, 6.378_485_032_782_385e216, 0.0],
                    },
                },
                // Valid text + corrupt 1e+219 text (must never leak ±Inf into SRH0/CHR0).
                CadEntity {
                    common: CadEntityCommon {
                        handle: 3,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Text {
                        raw_text: "VALID".to_string(),
                        ins_pt: [100.0, 100.0, 0.0],
                        align_pt: [100.0, 100.0],
                        height: 20.0,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        style: "STANDARD".to_string(),
                        horiz_align: 0,
                        vert_align: 0,
                    },
                },
                CadEntity {
                    common: CadEntityCommon {
                        handle: 4,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Text {
                        raw_text: "CORRUPT_OUTLIER".to_string(),
                        ins_pt: [1.0e219, 1.0e219, 0.0],
                        align_pt: [1.0e219, 1.0e219],
                        height: 20.0,
                        rotation_rad: 0.0,
                        width_factor: 1.0,
                        oblique_rad: 0.0,
                        style: "STANDARD".to_string(),
                        horiz_align: 0,
                        vert_align: 0,
                    },
                },
                // Cropped image with corrupt clip polygon vertex (must be dropped, NOT rendered unmasked!).
                CadEntity {
                    common: CadEntityCommon {
                        handle: 5,
                        layer: "0".to_string(),
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::RasterImage(CadRasterImage {
                        ins_pt: [10.0, 10.0, 0.0],
                        u_vec: [1.0, 0.0, 0.0],
                        v_vec: [0.0, 1.0, 0.0],
                        image_size: [100.0, 100.0],
                        imagedef_handle: 900,
                        display_flags: 0x05,
                        clipping_enabled: true,
                        clip_boundary_type: 2,
                        clip_inverted: false,
                        fade: 0,
                        clip_verts: vec![[0.0, 0.0], [1.0e219, 0.0], [50.0, 50.0]],
                    }),
                },
            ],
        });
        // Paper Space layout with a viewport whose clip_polygon contains a 1e219 outlier:
        // must cleanly fall back to rectangular viewport across extents, border, and VPC0.
        doc.layouts.push(CadLayout {
            name: "Sheet1".to_string(),
            block_name: "*Paper_Space".to_string(),
            is_paper: true,
            tab_order: 1,
            entities: vec![CadEntity {
                common: CadEntityCommon {
                    handle: 20,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Viewport(xcad_dwg_sandbox::CadViewport {
                    id: 2,
                    active: true,
                    paper_center: [200.0, 150.0],
                    paper_size: [200.0, 100.0],
                    model_target: [500.0, 250.0, 0.0],
                    view_dir: [0.0, 0.0, 1.0],
                    view_center_dcs: [0.0, 0.0],
                    view_height_dcs: 500.0,
                    view_twist_rad: 0.0,
                    status_flags: 0,
                    frozen_layers: Vec::new(),
                    clip_polygon: vec![[100.0, 100.0], [1.0e219, 100.0], [300.0, 200.0]],
                }),
            }],
        });

        let bundles = vectorize_document_bundles(&doc, &VectorizeOptions::default()).unwrap();
        let scene = &bundles[0].primary_scene;
        assert!(
            scene
                .head
                .wcs_extents
                .iter()
                .all(|v| v.is_finite() && v.abs() <= 2000.0),
            "Model extents must remain bounded: {:?}",
            scene.head.wcs_extents
        );
        assert!(
            !scene.lines.is_empty(),
            "valid line and SHX strokes for VALID text must be emitted"
        );
        assert!(
            scene.images.is_empty(),
            "cropped image with corrupt clip polygon must be dropped rather than rendered unmasked"
        );
        for l in &scene.lines {
            assert!(l.p0[0].is_finite() && l.p0[1].is_finite());
            assert!(l.p1[0].is_finite() && l.p1[1].is_finite());
            let ent_handle = scene.entities[l.entity_idx as usize].handle;
            assert_ne!(ent_handle, 2, "corrupt 1e219 line must be discarded");
            assert_ne!(ent_handle, 4, "corrupt 1e219 text must be discarded");
        }
        // Search index must exclude corrupt 1e219 text and contain only finite CHR0 entries.
        let search = &bundles[0].search_scene;
        assert_eq!(search.search_runs.len(), 1);
        for cb in &search.char_boxes {
            assert!(cb.origin_rte[0].is_finite() && cb.origin_rte[1].is_finite());
            assert!(cb.adv_u[0].is_finite() && cb.adv_u[1].is_finite());
            assert!(cb.height_v[0].is_finite() && cb.height_v[1].is_finite());
        }
        // Paper Space viewport with corrupt clip_polygon degrades consistently to rectangular.
        let paper = &bundles[1].primary_scene;
        assert_eq!(paper.head.wcs_extents, [100.0, 100.0, 300.0, 200.0]);
        assert_eq!(paper.viewports.len(), 1);
        assert_eq!(paper.viewports[0].clip_vert_count, 0);
        assert!(paper.clip_verts.is_empty());
    }

    #[test]
    fn dense_hilbert_cell_subchunks_deterministically_under_64_tiles_with_tight_bboxes() {
        // Build 2 spatially distant clusters:
        // - Cluster A at [0..1000, 0..1000]: 1,000 entities x 500 prims = 500,000 prims in 1 Hilbert cell!
        // - Cluster B at [1_000_000..1_001_000, 1_000_000..1_001_000]: 5 entities x 10 prims = 50 prims in 1 Hilbert cell!
        let mut raw_entities = Vec::new();
        let mut ent_prim_counts = Vec::new();
        let mut cells: BTreeMap<u32, (u8, u8, Vec<usize>)> = BTreeMap::new();

        let mut cluster_a_ids = Vec::new();
        for i in 0..1_000usize {
            let gx = (i % 40) as f64 * 25.0;
            let gy = (i / 40) as f64 * 40.0;
            raw_entities.push(RawEntityMeta {
                handle: (i + 1) as u64,
                min_x: gx,
                min_y: gy,
                max_x: gx + 10.0,
                max_y: gy + 10.0,
                has_bounds: true,
                geom_hash32: i as u32,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
                max_text_height: 0.0,
            });
            ent_prim_counts.push(500);
            cluster_a_ids.push(i);
        }
        cells.insert(0, (0, 0, cluster_a_ids));

        let mut cluster_b_ids = Vec::new();
        for j in 0..5usize {
            let idx = raw_entities.len();
            raw_entities.push(RawEntityMeta {
                handle: (idx + 1) as u64,
                min_x: 1_000_000.0 + j as f64 * 10.0,
                min_y: 1_000_000.0,
                max_x: 1_000_005.0 + j as f64 * 10.0,
                max_y: 1_000_005.0,
                has_bounds: true,
                geom_hash32: idx as u32,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
                max_text_height: 0.0,
            });
            ent_prim_counts.push(10);
            cluster_b_ids.push(idx);
        }
        cells.insert(42, (7, 7, cluster_b_ids));

        let run1 = subchunk_hilbert_cells(
            cells.clone(),
            &ent_prim_counts,
            &raw_entities,
            HILBERT_CELL_SUBCHUNK_TRIGGER_PRIMS,
            HILBERT_SUBCHUNK_TARGET_PRIMS,
            MAX_PROGRESSIVE_TILES,
        );
        let run2 = subchunk_hilbert_cells(
            cells,
            &ent_prim_counts,
            &raw_entities,
            HILBERT_CELL_SUBCHUNK_TRIGGER_PRIMS,
            HILBERT_SUBCHUNK_TARGET_PRIMS,
            MAX_PROGRESSIVE_TILES,
        );

        assert_eq!(run1, run2, "sub-chunking must be 100% deterministic");
        assert!(
            run1.len() >= 3,
            "500k dense cell must split into >= 2 sub-tiles (+1 for Cluster B)"
        );
        assert!(run1.len() <= MAX_PROGRESSIVE_TILES);

        let mut seen = std::collections::HashSet::new();
        let mut prev_hcode: Option<u32> = None;
        for &(_gx, _gy, hcode, ref ents) in &run1 {
            assert!(!ents.is_empty());
            if let Some(prev) = prev_hcode {
                assert!(
                    hcode > prev,
                    "P-09 invariant violated: tile hilbert_code {hcode} not strictly > {prev}"
                );
            }
            prev_hcode = Some(hcode);
            let prims: usize = ents.iter().map(|&idx| ent_prim_counts[idx]).sum();
            if (hcode >> 8) == 0 {
                assert!(
                    prims <= HILBERT_SUBCHUNK_TARGET_PRIMS,
                    "sub-chunked dense tile prims {prims} exceeded target {HILBERT_SUBCHUNK_TARGET_PRIMS}"
                );
            }
            for &idx in ents {
                assert!(seen.insert(idx), "duplicate entity {idx} across tiles");
            }
        }
        assert_eq!(seen.len(), raw_entities.len(), "100% entity conservation");

        // 2. Dynamic tail-chunk balancing: 6 chunky entities x 160k = 960k into 4 chunks must cap at 320k (not 480k).
        let chunky_raw: Vec<RawEntityMeta> = (0..6usize)
            .map(|i| RawEntityMeta {
                handle: (i + 1) as u64,
                min_x: i as f64 * 100.0,
                min_y: 0.0,
                max_x: i as f64 * 100.0 + 10.0,
                max_y: 10.0,
                has_bounds: true,
                geom_hash32: i as u32,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
                max_text_height: 0.0,
            })
            .collect();
        let chunky_counts = vec![160_000usize; 6];
        let mut chunky_cells = BTreeMap::new();
        chunky_cells.insert(0u32, (0u8, 0u8, (0..6usize).collect()));
        let chunky_out = subchunk_hilbert_cells(
            chunky_cells,
            &chunky_counts,
            &chunky_raw,
            HILBERT_CELL_SUBCHUNK_TRIGGER_PRIMS,
            HILBERT_SUBCHUNK_TARGET_PRIMS,
            MAX_PROGRESSIVE_TILES,
        );
        assert_eq!(chunky_out.len(), 4);
        let max_chunk_prims = chunky_out
            .iter()
            .map(|(_, _, _, ents)| ents.iter().map(|&i| chunky_counts[i]).sum::<usize>())
            .max()
            .unwrap();
        assert!(
            max_chunk_prims <= 320_000,
            "dynamic step_cap must avoid 480k tail dump; got {max_chunk_prims}"
        );

        // 3. 64-cell starvation guard: full 8x8 grid (63 tiny 1k cells + 1 dense 2M cell with 20 entities)
        //    must coalesce adjacent tiny cells so the 2M cell splits into multiple <=250k tiles while
        //    total tiles stay <= 64 and hilbert_code stays strictly increasing.
        let mut full_raw = Vec::new();
        let mut full_counts = Vec::new();
        let mut full_cells = BTreeMap::new();
        for cell_id in 0..64u32 {
            let gx = (cell_id % 8) as u8;
            let gy = (cell_id / 8) as u8;
            if cell_id == 30 {
                let mut dense_ents = Vec::new();
                for k in 0..20usize {
                    let idx = full_raw.len();
                    full_raw.push(RawEntityMeta {
                        handle: (idx + 1) as u64,
                        min_x: k as f64 * 10.0,
                        min_y: 0.0,
                        max_x: k as f64 * 10.0 + 5.0,
                        max_y: 5.0,
                        has_bounds: true,
                        geom_hash32: idx as u32,
                        layer_id: 0,
                        entity_kind: 1,
                        viewport_id: 0,
                        max_text_height: 0.0,
                    });
                    full_counts.push(100_000);
                    dense_ents.push(idx);
                }
                full_cells.insert(cell_id, (gx, gy, dense_ents));
            } else {
                let idx = full_raw.len();
                full_raw.push(RawEntityMeta {
                    handle: (idx + 1) as u64,
                    min_x: cell_id as f64 * 100.0,
                    min_y: 100.0,
                    max_x: cell_id as f64 * 100.0 + 5.0,
                    max_y: 105.0,
                    has_bounds: true,
                    geom_hash32: idx as u32,
                    layer_id: 0,
                    entity_kind: 1,
                    viewport_id: 0,
                    max_text_height: 0.0,
                });
                full_counts.push(1_000);
                full_cells.insert(cell_id, (gx, gy, vec![idx]));
            }
        }
        let full_out = subchunk_hilbert_cells(
            full_cells,
            &full_counts,
            &full_raw,
            HILBERT_CELL_SUBCHUNK_TRIGGER_PRIMS,
            HILBERT_SUBCHUNK_TARGET_PRIMS,
            MAX_PROGRESSIVE_TILES,
        );
        assert!(full_out.len() <= MAX_PROGRESSIVE_TILES);
        let dense_tiles: Vec<usize> = full_out
            .iter()
            .filter(|(_, _, hc, _)| (*hc >> 8) == 30)
            .map(|(_, _, _, ents)| ents.iter().map(|&i| full_counts[i]).sum::<usize>())
            .collect();
        assert!(
            dense_tiles.len() >= 8,
            "2M cell on full 64-cell grid must not be starved; got {} tiles",
            dense_tiles.len()
        );
        assert!(
            dense_tiles.iter().all(|&p| p <= 300_000),
            "dense sub-tiles must stay balanced: {dense_tiles:?}"
        );
        let mut prev_hc: Option<u32> = None;
        let mut full_seen = std::collections::HashSet::new();
        for &(_, _, hc, ref ents) in &full_out {
            if let Some(p) = prev_hc {
                assert!(hc > p, "hilbert_code {hc} must be strictly > {p}");
            }
            prev_hc = Some(hc);
            for &idx in ents {
                assert!(full_seen.insert(idx));
            }
        }
        assert_eq!(full_seen.len(), full_raw.len());
    }

    #[test]
    fn partition_progressive_layout_serialization_preserves_strictly_increasing_hilbert_code_on_split(
    ) {
        // End-to-end `partition_progressive_layout` serialization check: create 1 dense cell
        // (> 400k prims across 8 entities) + 1 distant cell so sub-chunking triggers through
        // full XCF serialization and `lod0.tiles[k].hilbert_code > prev` holds strictly.
        let mut raw_entities = Vec::new();
        let mut xcf_entities = Vec::new();
        let mut lines = Vec::new();
        let prims_per_dense_ent = 55_000usize; // 8 * 55k = 440k > 400k trigger
        for e in 0..8usize {
            let x0 = e as f64 * 10.0;
            raw_entities.push(RawEntityMeta {
                handle: (e + 1) as u64,
                min_x: x0,
                min_y: 0.0,
                max_x: x0 + 5.0,
                max_y: 5.0,
                has_bounds: true,
                geom_hash32: e as u32,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
                max_text_height: 0.0,
            });
            xcf_entities.push(XcfEntityRecord {
                handle: (e + 1) as u64,
                bbox_rte: [x0 as f32, 0.0, (x0 + 5.0) as f32, 5.0],
                geom_hash32: e as u32,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
            });
            for p in 0..prims_per_dense_ent {
                lines.push(XcfLineRecord {
                    p0: [x0 as f32, (p % 5) as f32],
                    p1: [(x0 + 5.0) as f32, (p % 5) as f32],
                    rgba: [255, 255, 255, 255],
                    layer_id: 0,
                    lwt_01mm: 25,
                    viewport_id: 0,
                    order_and_flags: xcad_core::pack_order_and_flags(
                        (e * prims_per_dense_ent + p) as u32,
                        0,
                    ),
                    entity_idx: e as u32,
                });
            }
        }
        // Distant cell entity so dense cluster sits inside 1 Hilbert cell (hcode = 0).
        let far_idx = raw_entities.len();
        raw_entities.push(RawEntityMeta {
            handle: 999,
            min_x: 100_000.0,
            min_y: 100_000.0,
            max_x: 100_010.0,
            max_y: 100_010.0,
            has_bounds: true,
            geom_hash32: 999,
            layer_id: 0,
            entity_kind: 1,
            viewport_id: 0,
            max_text_height: 0.0,
        });
        xcf_entities.push(XcfEntityRecord {
            handle: 999,
            bbox_rte: [100_000.0, 100_000.0, 100_010.0, 100_010.0],
            geom_hash32: 999,
            layer_id: 0,
            entity_kind: 1,
            viewport_id: 0,
        });
        lines.push(XcfLineRecord {
            p0: [100_000.0, 100_000.0],
            p1: [100_010.0, 100_010.0],
            rgba: [255, 255, 255, 255],
            layer_id: 0,
            lwt_01mm: 25,
            viewport_id: 0,
            order_and_flags: xcad_core::pack_order_and_flags(lines.len() as u32, 0),
            entity_idx: far_idx as u32,
        });

        let mut head = XcfScene::empty_model().head;
        head.wcs_extents = [0.0, 0.0, 100_010.0, 100_010.0];
        let layer_names = vec!["0".to_string()];

        let output = partition_progressive_layout(PartitionInput {
            head,
            extents: [0.0, 0.0, 100_010.0, 100_010.0],
            layer_names: &layer_names,
            raw_entities: &raw_entities,
            xcf_entities,
            lines,
            tris: Vec::new(),
            texts: Vec::new(),
            images: Vec::new(),
            progressive_threshold_prims: 300_000,
        })
        .unwrap();

        let mut lod0_scene = XcfScene::empty_model();
        lod0_scene.head = head;
        lod0_scene.lines = output.lod0_lines;
        lod0_scene.entities = output.lod0_entities;
        lod0_scene.tiles = output.lod0_tile_entries;
        let lod0_raw_bytes = lod0_scene
            .encode(XcfMode::ProgressiveLod0, XcfCompression::Raw)
            .unwrap();
        let (_, lod0) = validate_frame_both_paths(&lod0_raw_bytes);
        assert!(
            lod0.tiles.len() >= 3,
            "expected split dense cell + distant cell (>= 3 tiles), got {}",
            lod0.tiles.len()
        );
        let mut prev_hcode: Option<u32> = None;
        for (k, tile) in output.tiles.iter().enumerate() {
            let (hdr, scene) = validate_frame_both_paths(&tile.xcf_raw_bytes);
            assert_eq!(hdr.mode().unwrap(), XcfMode::ProgressiveTile);
            assert_eq!(scene.head, lod0.head);
            assert_eq!(lod0.tiles[k].etag_xxh3, hdr.checksum_xxh3);
            if let Some(prev) = prev_hcode {
                assert!(
                    lod0.tiles[k].hilbert_code > prev,
                    "serialized TIL0[{k}].hilbert_code ({}) must be strictly > {prev}",
                    lod0.tiles[k].hilbert_code
                );
            }
            prev_hcode = Some(lod0.tiles[k].hilbert_code);
        }
    }
}
