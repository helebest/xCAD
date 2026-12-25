//! Single-source standalone `.xcf` muxer built directly on top of `vectorize_single_layout_bundle`.
//!
//! Guarantees 100% geometry parity (`XXH3-64` identical geometry chunks) between hosted multi-slice
//! `PackStore` bundles and self-contained single-file `.xcf` artifacts (`Compact` for layouts
//! `<= progressive_threshold_prims`, and `ProgressiveArchive` for larger layouts up to 10M+ prims).

#[cfg(test)]
use crate::vectorize_single_layout_bundle;
use crate::{
    layout_ucsicon_off, normalize_raster_basename, vectorize_single_layout_bundle_with_search,
    VectorizeError, VectorizeOptions, VectorizedLayoutBundle,
};
use std::collections::{BTreeMap, HashSet};
use xcad_core::{
    compress_raw_frame_to_deflate, decode_header_and_raw_chunks, encode_progressive_archive,
    parse_chunks, XcfArchiveSubframeInput, XcfCompression, XcfInlineRaster, XcfLayoutEntry,
    XcfLayoutMetaRecord, XcfMode, XcfScene, XcfStandaloneExtras, LAYOUT_FLAG_ACTIVE,
    LAYOUT_FLAG_UCSICON_OFF, RASTER_MIME_BMP, RASTER_MIME_GIF, RASTER_MIME_JPEG, RASTER_MIME_PNG,
    SUBFRAME_KIND_LOD0, SUBFRAME_KIND_SEARCH_INDEX, SUBFRAME_KIND_TILE, TAG_ARC0, TAG_ENT0,
    TAG_LIN0, TAG_RNG0, TAG_RNL0, TAG_RNV0, TAG_SEG0, TAG_TRI0, TAG_TXT0,
};
use xcad_dwg_sandbox::{CadDocument, CadLayout};
use xxhash_rust::xxh3::xxh3_64;

/// Default encoder version stamped into `XcfSceneHead.reserved[0..2]` for standalone `.xcf` files.
pub const STANDALONE_DEFAULT_ENCODER_VERSION: u16 = 13;

/// Configuration for single-source standalone `.xcf` muxing.
#[derive(Clone, Debug)]
pub struct StandaloneXcfOptions {
    pub vectorize: VectorizeOptions,
    pub include_search: bool,
    pub encoder_version: u16,
    /// Optional pre-resolved inline raster assets (from companion image uploads or external cache).
    pub inline_rasters: Vec<XcfInlineRaster>,
}

impl Default for StandaloneXcfOptions {
    fn default() -> Self {
        Self {
            vectorize: VectorizeOptions::default(),
            include_search: true,
            encoder_version: STANDALONE_DEFAULT_ENCODER_VERSION,
            inline_rasters: Vec::new(),
        }
    }
}

/// Complete self-contained `.xcf` artifact produced by `vectorize_standalone_layout_xcf`.
#[derive(Clone, Debug)]
pub struct StandaloneXcfArtifact {
    pub layout_index: usize,
    pub layout_nick_name: String,
    pub layout_global_name: String,
    pub layout_handle: u64,
    pub layout_handle_hex: String,
    pub is_paper: bool,
    pub xcf_mode: XcfMode,
    pub encoder_version: u16,
    pub prim_count: u32,
    pub tile_count: usize,
    pub inline_raster_count: usize,
    pub search_run_count: usize,
    pub etag_xxh3: u64,
    pub xcf_bytes: Vec<u8>,
}

/// Geometry chunk tags compared for 100% dual-mode `XXH3-64` byte equivalence.
pub const GEOMETRY_PARITY_TAGS: &[[u8; 4]] = &[
    TAG_LIN0, TAG_TRI0, TAG_TXT0, TAG_ENT0, TAG_ARC0, TAG_SEG0, TAG_RNG0, TAG_RNL0, TAG_RNV0,
];

/// Resolves the canonical CAD global block name (`*Model_Space`, `*Paper_Space`, `*Paper_Space0`, ...)
/// for layout `layout_idx` in `doc`. Shared between `TAG_LAYM` and `/openapi/v1/conversions` so
/// backend `artifacts[].layoutGlobalName` and frontend `changeLayout` payloads are always 100% equal.
#[must_use]
pub fn canonical_layout_global_name(doc: &CadDocument, layout_idx: usize) -> String {
    let Some(layout) = doc.layouts.get(layout_idx) else {
        return "*Model_Space".to_string();
    };
    canonical_layout_global_name_for_layout(doc, layout_idx, layout)
}

fn canonical_layout_global_name_for_layout(
    doc: &CadDocument,
    layout_idx: usize,
    layout: &CadLayout,
) -> String {
    let trimmed = layout.block_name.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if !layout.is_paper {
        return "*Model_Space".to_string();
    }
    let paper_ord = doc
        .layouts
        .iter()
        .take(layout_idx)
        .filter(|l| l.is_paper)
        .count();
    if paper_ord == 0 {
        "*Paper_Space".to_string()
    } else {
        format!("*Paper_Space{}", paper_ord - 1)
    }
}

/// Resolves the 64-bit CAD `BLOCK_HEADER` handle for layout `layout_idx`, or `0` if synthetic.
#[must_use]
pub fn resolve_layout_handle(doc: &CadDocument, layout_idx: usize) -> u64 {
    let global_name = canonical_layout_global_name(doc, layout_idx);
    doc.block_handle_names
        .iter()
        .find_map(|(&handle, blk_name)| {
            if blk_name.eq_ignore_ascii_case(&global_name) {
                Some(handle)
            } else {
                None
            }
        })
        .unwrap_or(0)
}

/// Sniffs supported inline raster MIME kind (`1=png, 2=jpeg, 3=bmp, 4=gif`) from magic bytes.
#[must_use]
pub fn sniff_inline_raster_mime_kind(bytes: &[u8]) -> Option<u8> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(RASTER_MIME_PNG)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(RASTER_MIME_JPEG)
    } else if bytes.starts_with(b"BM") {
        Some(RASTER_MIME_BMP)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(RASTER_MIME_GIF)
    } else {
        None
    }
}

/// Computes the canonical non-zero XXH3-64 raster asset hash matching `xcad-server` (`0 -> 1`).
#[must_use]
pub fn compute_inline_raster_hash64(bytes: &[u8]) -> u64 {
    match xxh3_64(bytes) {
        0 => 1,
        h => h,
    }
}

/// Populates missing `raster_hashes` bindings and `XcfInlineRaster` entries for embedded OLE2FRAME
/// rasters on `doc` so offline/standalone conversion embeds them automatically into `TAG_RAS0`.
pub fn collect_embedded_inline_rasters(
    doc: &CadDocument,
    raster_hashes: &mut std::collections::HashMap<String, u64>,
    inline_rasters: &mut Vec<XcfInlineRaster>,
) {
    if doc.embedded_rasters.is_empty() {
        return;
    }
    let mut seen_hashes: HashSet<u64> = inline_rasters.iter().map(|r| r.asset_hash64).collect();
    for er in &doc.embedded_rasters {
        if er.raw_bytes.is_empty() {
            continue;
        }
        let Some(mime_kind) = sniff_inline_raster_mime_kind(&er.raw_bytes) else {
            continue;
        };
        let norm = normalize_raster_basename(&er.virtual_name);
        if norm.is_empty() {
            continue;
        }
        let hash = *raster_hashes
            .entry(norm)
            .or_insert_with(|| compute_inline_raster_hash64(&er.raw_bytes));
        if seen_hashes.insert(hash) {
            inline_rasters.push(XcfInlineRaster {
                asset_hash64: hash,
                mime_kind,
                bytes: er.raw_bytes.clone(),
            });
        }
    }
}

/// Single-source vectorization and muxing of a single CAD layout into a self-contained `.xcf`.
///
/// Always runs `vectorize_single_layout_bundle` as the sole geometry source of truth, then
/// packages the resulting bundle into `XcfMode::Compact` (`Deflate`) or `XcfMode::ProgressiveArchive`
/// (`Raw` outer `TAG_SUBF` + `TAG_BLOB` wrapping `Deflate` sub-frames).
pub fn vectorize_standalone_layout_xcf(
    doc: &CadDocument,
    layout_idx: usize,
    opts: &StandaloneXcfOptions,
) -> Result<StandaloneXcfArtifact, VectorizeError> {
    let mut resolved_opts = opts.clone();
    collect_embedded_inline_rasters(
        doc,
        &mut resolved_opts.vectorize.raster_hashes,
        &mut resolved_opts.inline_rasters,
    );
    let bundle = vectorize_single_layout_bundle_with_search(
        doc,
        layout_idx,
        &resolved_opts.vectorize,
        resolved_opts.include_search,
    )?;
    mux_bundle_to_standalone_xcf(doc, layout_idx, &bundle, &resolved_opts)
}

/// Pure single-source container muxer transforming a `VectorizedLayoutBundle` produced by
/// `vectorize_single_layout_bundle` into a self-contained `.xcf` artifact without duplicating
/// any vectorization work.
pub fn mux_bundle_to_standalone_xcf(
    doc: &CadDocument,
    layout_idx: usize,
    bundle: &VectorizedLayoutBundle,
    opts: &StandaloneXcfOptions,
) -> Result<StandaloneXcfArtifact, VectorizeError> {
    mux_bundle_to_standalone_xcf_with_threads(doc, layout_idx, bundle, opts, None)
}

/// Same as [`mux_bundle_to_standalone_xcf`], with an optional explicit worker thread count for
/// parallel `ProgressiveArchive` sub-frame Deflate compression (`None` uses the shared bounded
/// vectorizer pool; `Some(1)` forces sequential execution).
pub fn mux_bundle_to_standalone_xcf_with_threads(
    doc: &CadDocument,
    layout_idx: usize,
    bundle: &VectorizedLayoutBundle,
    opts: &StandaloneXcfOptions,
    explicit_threads: Option<usize>,
) -> Result<StandaloneXcfArtifact, VectorizeError> {
    let (_, _, primary_analytic) = XcfScene::decode_with_analytic(&bundle.primary_xcf_raw_bytes)
        .map_err(|e| {
            VectorizeError::Encode(format!("decode primary bundle analytic failed: {e}"))
        })?;

    let mut primary = bundle.primary_scene.clone();
    primary.head.set_encoder_version(opts.encoder_version);

    let FullLayoutDirectory {
        layouts: full_layouts,
        layout_meta: full_layout_meta,
        active_nick,
        active_global,
        active_handle,
    } = build_full_layout_directory(
        doc,
        layout_idx,
        primary.layouts.first().copied(),
        primary.head.wcs_extents,
        &mut primary.strings,
    )?;
    primary.layouts = full_layouts;

    let inline_rasters = filter_referenced_inline_rasters(&primary, &opts.inline_rasters);
    let inline_raster_count = inline_rasters.len();
    let search_run_count = if opts.include_search {
        bundle.search_scene.search_runs.len()
    } else {
        0
    };

    let (xcf_mode, xcf_bytes) = match bundle.primary_mode {
        XcfMode::Compact => {
            if opts.include_search && !bundle.search_scene.search_runs.is_empty() {
                let search_str_base = u32::try_from(primary.strings.len()).map_err(|_| {
                    VectorizeError::Encode("string pool overflow merging search runs".to_string())
                })?;
                primary
                    .strings
                    .extend_from_slice(&bundle.search_scene.strings);
                primary.search_runs = bundle
                    .search_scene
                    .search_runs
                    .iter()
                    .map(|run| {
                        let mut shifted = *run;
                        shifted.text_off = shifted
                            .text_off
                            .checked_add(search_str_base)
                            .ok_or_else(|| {
                                VectorizeError::Encode("search run text_off overflow".to_string())
                            })?;
                        Ok(shifted)
                    })
                    .collect::<Result<Vec<_>, VectorizeError>>()?;
                primary.char_boxes = bundle.search_scene.char_boxes.clone();
            }
            let extras = XcfStandaloneExtras {
                layout_meta: full_layout_meta,
                inline_rasters,
            };
            let bytes = primary
                .encode_with_extras(
                    &primary_analytic,
                    &extras,
                    XcfMode::Compact,
                    XcfCompression::Deflate,
                )
                .map_err(|e| {
                    VectorizeError::Encode(format!(
                        "encode standalone Compact XCF for '{}': {e}",
                        active_nick
                    ))
                })?;
            (XcfMode::Compact, bytes)
        }
        XcfMode::ProgressiveLod0 => {
            let extras = XcfStandaloneExtras {
                layout_meta: full_layout_meta,
                inline_rasters,
            };
            let active_nick_ref = active_nick.as_str();
            let (lod0_res, (tiles_res, search_res)) = crate::parallel::with_vectorizer_pool(
                explicit_threads,
                |threads| {
                    crate::parallel::par_join(
                        threads,
                        || {
                            primary
                                .encode_with_extras(
                                    &primary_analytic,
                                    &extras,
                                    XcfMode::ProgressiveLod0,
                                    XcfCompression::Deflate,
                                )
                                .map_err(|e| {
                                    VectorizeError::Encode(format!(
                                        "encode standalone Lod0 sub-frame for '{active_nick_ref}': {e}"
                                    ))
                                })
                        },
                        || {
                            crate::parallel::par_join(
                                threads,
                                || {
                                    let tile_refs: Vec<_> = bundle.tiles.iter().collect();
                                    crate::parallel::par_try_map_indexed(
                                        threads,
                                        tile_refs,
                                        |_, tile| {
                                            compress_raw_frame_to_deflate(&tile.xcf_raw_bytes)
                                                .map_err(|e| {
                                                    VectorizeError::Encode(format!(
                                                        "compress tile {} sub-frame for '{active_nick_ref}': {e}",
                                                        tile.tile_id
                                                    ))
                                                })
                                        },
                                    )
                                },
                                || -> Result<Option<Vec<u8>>, VectorizeError> {
                                    if opts.include_search
                                        && !bundle.search_scene.search_runs.is_empty()
                                    {
                                        let bytes = compress_raw_frame_to_deflate(
                                            &bundle.search_xcf_raw_bytes,
                                        )
                                        .map_err(|e| {
                                            VectorizeError::Encode(format!(
                                                "compress search sub-frame for '{active_nick_ref}': {e}"
                                            ))
                                        })?;
                                        Ok(Some(bytes))
                                    } else {
                                        Ok(None)
                                    }
                                },
                            )
                        },
                    )
                },
            );
            let lod0_deflate = lod0_res?;
            let tile_deflates = tiles_res?;
            let search_deflate = search_res?;

            let scene_bbox_rte = scene_bbox_rte_from_head(&primary.head);
            let mut subframes =
                Vec::with_capacity(1 + tile_deflates.len() + usize::from(search_deflate.is_some()));
            subframes.push(XcfArchiveSubframeInput {
                subframe_kind: SUBFRAME_KIND_LOD0,
                tile_id: 0,
                hilbert_code: 0,
                bbox_rte: scene_bbox_rte,
                frame_bytes: &lod0_deflate,
            });
            for (tile, tile_bytes) in bundle.tiles.iter().zip(tile_deflates.iter()) {
                subframes.push(XcfArchiveSubframeInput {
                    subframe_kind: SUBFRAME_KIND_TILE,
                    tile_id: tile.tile_id,
                    hilbert_code: tile.hilbert_code,
                    bbox_rte: tile.bbox_rte,
                    frame_bytes: tile_bytes,
                });
            }
            if let Some(ref srh_bytes) = search_deflate {
                subframes.push(XcfArchiveSubframeInput {
                    subframe_kind: SUBFRAME_KIND_SEARCH_INDEX,
                    tile_id: 0,
                    hilbert_code: 0,
                    bbox_rte: scene_bbox_rte,
                    frame_bytes: srh_bytes,
                });
            }

            let archive = encode_progressive_archive(&subframes).map_err(|e| {
                VectorizeError::Encode(format!(
                    "encode standalone ProgressiveArchive for '{}': {e}",
                    active_nick
                ))
            })?;
            (XcfMode::ProgressiveArchive, archive)
        }
        other => {
            return Err(VectorizeError::Encode(format!(
                "unexpected primary bundle mode {other:?} for standalone muxer"
            )));
        }
    };

    let etag_xxh3 = xxh3_64(&xcf_bytes);
    Ok(StandaloneXcfArtifact {
        layout_index: layout_idx,
        layout_nick_name: active_nick,
        layout_global_name: active_global,
        layout_handle: active_handle,
        layout_handle_hex: format!("{active_handle:X}"),
        is_paper: bundle.is_paper,
        xcf_mode,
        encoder_version: opts.encoder_version,
        prim_count: bundle.prim_count,
        tile_count: bundle.tiles.len(),
        inline_raster_count,
        search_run_count,
        etag_xxh3,
        xcf_bytes,
    })
}

/// Extracts per-tag `XXH3-64` checksums of all geometry chunks (`GEOMETRY_PARITY_TAGS`) in a
/// single `Compact`, `ProgressiveLod0`, or `ProgressiveTile` frame (either `Raw` or `Deflate`).
pub fn geometry_chunk_hashes(
    xcf_frame_bytes: &[u8],
) -> Result<BTreeMap<[u8; 4], u64>, VectorizeError> {
    let (hdr, raw_chunks) = decode_header_and_raw_chunks(xcf_frame_bytes)
        .map_err(|e| VectorizeError::Encode(format!("decode frame for parity hash failed: {e}")))?;
    let chunks = parse_chunks(&raw_chunks, hdr.chunk_count)
        .map_err(|e| VectorizeError::Encode(format!("parse chunks for parity hash failed: {e}")))?;
    let mut map = BTreeMap::new();
    for ch in chunks {
        if GEOMETRY_PARITY_TAGS.contains(&ch.tag) {
            map.insert(ch.tag, xxh3_64(ch.payload));
        }
    }
    Ok(map)
}

fn push_str_into_vec(strings: &mut Vec<u8>, s: &str) -> Result<(u32, u32), VectorizeError> {
    let off = u32::try_from(strings.len())
        .map_err(|_| VectorizeError::Encode("STR0 string pool length overflow".to_string()))?;
    let len = u32::try_from(s.len())
        .map_err(|_| VectorizeError::Encode("STR0 string length overflow".to_string()))?;
    strings.extend_from_slice(s.as_bytes());
    Ok((off, len))
}

struct FullLayoutDirectory {
    layouts: Vec<XcfLayoutEntry>,
    layout_meta: Vec<XcfLayoutMetaRecord>,
    active_nick: String,
    active_global: String,
    active_handle: u64,
}

fn build_full_layout_directory(
    doc: &CadDocument,
    active_layout_idx: usize,
    active_orig: Option<XcfLayoutEntry>,
    head_extents: [f64; 4],
    strings: &mut Vec<u8>,
) -> Result<FullLayoutDirectory, VectorizeError> {
    if doc.layouts.is_empty() {
        let fallback_entry = active_orig.unwrap_or(XcfLayoutEntry {
            extents_f64: head_extents,
            name_off: 0,
            name_len: 0,
            prim_count: 0,
            layout_id: 0,
            is_paper: 0,
            flags: 0,
        });
        let (name_off, name_len) = if fallback_entry.name_len > 0 {
            (fallback_entry.name_off, fallback_entry.name_len)
        } else {
            push_str_into_vec(strings, "Model")?
        };
        let (g_off, g_len) = push_str_into_vec(strings, "*Model_Space")?;
        let mut entry = fallback_entry;
        entry.name_off = name_off;
        entry.name_len = name_len;
        entry.flags |= LAYOUT_FLAG_ACTIVE;
        let meta = XcfLayoutMetaRecord {
            layout_handle: 0,
            global_name_off: g_off,
            global_name_len: g_len,
        };
        return Ok(FullLayoutDirectory {
            layouts: vec![entry],
            layout_meta: vec![meta],
            active_nick: "Model".to_string(),
            active_global: "*Model_Space".to_string(),
            active_handle: 0,
        });
    }

    let mut layouts = Vec::with_capacity(doc.layouts.len());
    let mut metas = Vec::with_capacity(doc.layouts.len());
    let mut active_nick = String::new();
    let mut active_global = String::new();
    let mut active_handle = 0u64;

    for (idx, lay) in doc.layouts.iter().enumerate() {
        let is_active = idx == active_layout_idx;
        let global_name = canonical_layout_global_name_for_layout(doc, idx, lay);
        let handle = resolve_layout_handle(doc, idx);
        let (name_off, name_len) = push_str_into_vec(strings, &lay.name)?;
        let (g_off, g_len) = push_str_into_vec(strings, &global_name)?;

        let mut flags = if layout_ucsicon_off(doc, lay) {
            LAYOUT_FLAG_UCSICON_OFF
        } else {
            0
        };
        if is_active {
            flags |= LAYOUT_FLAG_ACTIVE;
            active_nick = lay.name.clone();
            active_global = global_name.clone();
            active_handle = handle;
        }

        let (extents_f64, prim_count) = if is_active {
            if let Some(orig) = active_orig {
                (orig.extents_f64, orig.prim_count)
            } else {
                (head_extents, 0)
            }
        } else {
            ([0.0; 4], 0)
        };

        layouts.push(XcfLayoutEntry {
            extents_f64,
            name_off,
            name_len,
            prim_count,
            layout_id: idx as u16,
            is_paper: u8::from(lay.is_paper),
            flags,
        });
        metas.push(XcfLayoutMetaRecord {
            layout_handle: handle,
            global_name_off: g_off,
            global_name_len: g_len,
        });
    }

    Ok(FullLayoutDirectory {
        layouts,
        layout_meta: metas,
        active_nick,
        active_global,
        active_handle,
    })
}

fn filter_referenced_inline_rasters(
    scene: &XcfScene,
    candidates: &[XcfInlineRaster],
) -> Vec<XcfInlineRaster> {
    if scene.images.is_empty() || candidates.is_empty() {
        return Vec::new();
    }
    let referenced: HashSet<u64> = scene
        .images
        .iter()
        .map(|img| img.asset_hash64)
        .filter(|&h| h != 0)
        .collect();
    let mut emitted = HashSet::new();
    let mut out = Vec::new();
    for cand in candidates {
        if referenced.contains(&cand.asset_hash64) && emitted.insert(cand.asset_hash64) {
            out.push(cand.clone());
        }
    }
    out
}

fn scene_bbox_rte_from_head(head: &xcad_core::XcfSceneHead) -> [f32; 4] {
    let ext = head.wcs_extents;
    let org = head.origin_f64;
    if !ext.iter().all(|v| v.is_finite()) || !org.iter().all(|v| v.is_finite()) {
        return [0.0; 4];
    }
    let min_x = (ext[0] - org[0]) as f32;
    let min_y = (ext[1] - org[1]) as f32;
    let max_x = (ext[2] - org[0]) as f32;
    let max_y = (ext[3] - org[1]) as f32;
    if [min_x, min_y, max_x, max_y].iter().all(|v| v.is_finite()) {
        [min_x, min_y, max_x, max_y]
    } else {
        [0.0; 4]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xcad_core::{
        decompress_frame_to_raw, parse_progressive_archive_directory, read_str, XcfScene,
        XCF_MAX_RAW_BYTES,
    };
    use xcad_dwg_sandbox::{
        CadEmbeddedRaster, CadEntity, CadEntityCommon, CadEntityKind, CadLayer, CadRasterImage,
    };

    fn build_multi_layout_doc(line_count: usize) -> CadDocument {
        let mut doc = CadDocument::new("dxf");
        doc.layers.push(CadLayer::default());
        doc.block_handle_names
            .insert(0x1F, "*Model_Space".to_string());
        doc.block_handle_names
            .insert(0x2A, "*Paper_Space".to_string());
        doc.image_defs.insert(0x9001, "ole_embed_0.png".to_string());
        doc.embedded_rasters.push(CadEmbeddedRaster {
            synthetic_imagedef_handle: 0x9001,
            virtual_name: "ole_embed_0.png".to_string(),
            raw_bytes: vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01],
        });

        let mut model_entities = Vec::with_capacity(line_count + 2);
        for i in 0..line_count {
            let x = (i as f64) * 10.0;
            model_entities.push(CadEntity {
                common: CadEntityCommon {
                    handle: (i as u64) + 100,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [x, 0.0, 0.0],
                    end: [x + 8.0, 12.0, 0.0],
                },
            });
        }
        model_entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 5000,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Text {
                ins_pt: [5.0, 5.0, 0.0],
                align_pt: [5.0, 5.0],
                height: 3.0,
                rotation_rad: 0.0,
                width_factor: 1.0,
                oblique_rad: 0.0,
                horiz_align: 0,
                vert_align: 0,
                style: "Standard".to_string(),
                raw_text: "AXIS-A1".to_string(),
            },
        });
        model_entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 5001,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::RasterImage(CadRasterImage {
                ins_pt: [0.0, 0.0, 0.0],
                u_vec: [1.0, 0.0, 0.0],
                v_vec: [0.0, 1.0, 0.0],
                image_size: [10.0, 10.0],
                imagedef_handle: 0x9001,
                display_flags: 1,
                clipping_enabled: false,
                clip_boundary_type: 1,
                clip_inverted: false,
                fade: 0,
                clip_verts: Vec::new(),
            }),
        });

        doc.layouts = vec![
            CadLayout {
                name: "Model".to_string(),
                block_name: "*Model_Space".to_string(),
                is_paper: false,
                tab_order: 0,
                entities: model_entities,
            },
            CadLayout {
                name: "Layout1".to_string(),
                block_name: "*Paper_Space".to_string(),
                is_paper: true,
                tab_order: 1,
                entities: vec![CadEntity {
                    common: CadEntityCommon {
                        handle: 9000,
                        layer: "0".to_string(),
                        in_paper_space: true,
                        ..CadEntityCommon::default()
                    },
                    kind: CadEntityKind::Line {
                        start: [0.0, 0.0, 0.0],
                        end: [297.0, 210.0, 0.0],
                    },
                }],
            },
        ];
        doc
    }

    #[test]
    fn standalone_compact_muxer_matches_bundle_geometry_xxh3_and_embeds_laym_ras0_srh0() {
        let doc = build_multi_layout_doc(5);
        let mut opts = StandaloneXcfOptions::default();
        collect_embedded_inline_rasters(
            &doc,
            &mut opts.vectorize.raster_hashes,
            &mut opts.inline_rasters,
        );
        let bundle = vectorize_single_layout_bundle(&doc, 0, &opts.vectorize).unwrap();
        let artifact = vectorize_standalone_layout_xcf(&doc, 0, &StandaloneXcfOptions::default())
            .expect("standalone compact mux");

        assert_eq!(artifact.xcf_mode, XcfMode::Compact);
        assert_eq!(artifact.layout_nick_name, "Model");
        assert_eq!(artifact.layout_global_name, "*Model_Space");
        assert_eq!(artifact.layout_handle, 0x1F);
        assert_eq!(artifact.layout_handle_hex, "1F");
        assert_eq!(artifact.inline_raster_count, 1);
        assert!(artifact.search_run_count >= 1);

        // 100% geometry XXH3-64 equivalence with PackStore bundle.
        assert_eq!(
            geometry_chunk_hashes(&artifact.xcf_bytes).unwrap(),
            geometry_chunk_hashes(&bundle.primary_xcf_raw_bytes).unwrap()
        );

        let (_, scene, _, extras) = XcfScene::decode_with_extras(&artifact.xcf_bytes).unwrap();
        assert_eq!(
            scene.head.encoder_version(),
            STANDALONE_DEFAULT_ENCODER_VERSION
        );
        assert_eq!(scene.layouts.len(), 2);
        assert_eq!(extras.layout_meta.len(), 2);
        assert_ne!(scene.layouts[0].flags & LAYOUT_FLAG_ACTIVE, 0);
        assert_eq!(scene.layouts[1].flags & LAYOUT_FLAG_ACTIVE, 0);
        assert_eq!(
            read_str(
                &scene.strings,
                extras.layout_meta[1].global_name_off,
                extras.layout_meta[1].global_name_len
            )
            .unwrap(),
            "*Paper_Space"
        );
        assert_eq!(extras.layout_meta[1].layout_handle, 0x2A);
        assert_eq!(extras.inline_rasters.len(), 1);
        assert_eq!(
            extras.inline_rasters[0].asset_hash64,
            scene.images[0].asset_hash64
        );
    }

    #[test]
    fn standalone_progressive_archive_muxer_matches_bundle_lod0_tiles_and_search_byte_for_byte() {
        let doc = build_multi_layout_doc(40);
        let mut opts = StandaloneXcfOptions {
            vectorize: VectorizeOptions {
                progressive_threshold_prims: 10,
                raster_hashes: std::collections::HashMap::new(),
            },
            include_search: true,
            encoder_version: STANDALONE_DEFAULT_ENCODER_VERSION,
            inline_rasters: Vec::new(),
        };
        collect_embedded_inline_rasters(
            &doc,
            &mut opts.vectorize.raster_hashes,
            &mut opts.inline_rasters,
        );
        let bundle = vectorize_single_layout_bundle(&doc, 0, &opts.vectorize).unwrap();
        assert_eq!(bundle.primary_mode, XcfMode::ProgressiveLod0);
        assert!(!bundle.tiles.is_empty());

        let artifact = mux_bundle_to_standalone_xcf(&doc, 0, &bundle, &opts)
            .expect("standalone progressive archive mux");
        assert_eq!(artifact.xcf_mode, XcfMode::ProgressiveArchive);
        assert_eq!(artifact.tile_count, bundle.tiles.len());

        let (_, entries) = parse_progressive_archive_directory(&artifact.xcf_bytes).unwrap();
        assert_eq!(entries.len(), 1 + bundle.tiles.len() + 1);

        // Every subframe must respect < XCF_MAX_RAW_BYTES.
        for e in &entries {
            assert!((e.raw_len as usize) < XCF_MAX_RAW_BYTES);
        }

        // Lod0 geometry parity + LAYM + RAS0.
        let lod0_slice = &artifact.xcf_bytes[entries[0].file_offset as usize
            ..(entries[0].file_offset as usize + entries[0].byte_len as usize)];
        assert_eq!(
            geometry_chunk_hashes(lod0_slice).unwrap(),
            geometry_chunk_hashes(&bundle.primary_xcf_raw_bytes).unwrap()
        );
        let (_, lod0_scene, _, lod0_extras) = XcfScene::decode_with_extras(lod0_slice).unwrap();
        assert_eq!(lod0_scene.layouts.len(), 2);
        assert_eq!(lod0_extras.layout_meta.len(), 2);
        assert_eq!(lod0_extras.inline_rasters.len(), 1);

        // Every Tile subframe decompresses byte-for-byte identically to bundle.tiles[k].xcf_raw_bytes!
        for (k, tile) in bundle.tiles.iter().enumerate() {
            let e = &entries[1 + k];
            assert_eq!(e.subframe_kind, SUBFRAME_KIND_TILE);
            assert_eq!(e.tile_id, tile.tile_id);
            let tile_slice = &artifact.xcf_bytes
                [e.file_offset as usize..(e.file_offset as usize + e.byte_len as usize)];
            let decompressed_raw = decompress_frame_to_raw(tile_slice).unwrap();
            assert_eq!(decompressed_raw, tile.xcf_raw_bytes);
        }

        // SearchIndex subframe decompresses byte-for-byte identically to bundle.search_xcf_raw_bytes!
        let srh_entry = entries.last().unwrap();
        assert_eq!(srh_entry.subframe_kind, SUBFRAME_KIND_SEARCH_INDEX);
        let srh_slice = &artifact.xcf_bytes[srh_entry.file_offset as usize
            ..(srh_entry.file_offset as usize + srh_entry.byte_len as usize)];
        assert_eq!(
            decompress_frame_to_raw(srh_slice).unwrap(),
            bundle.search_xcf_raw_bytes
        );
    }

    fn build_doc_with_text_and_mtext(line_count: usize) -> CadDocument {
        let mut doc = build_multi_layout_doc(line_count);
        doc.layouts[0].entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 5002,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::MText {
                ins_pt: [20.0, 20.0, 0.0],
                x_axis_dir: [1.0, 0.0, 0.0],
                height: 3.5,
                rect_width: 40.0,
                attachment: 1,
                style: "Standard".to_string(),
                raw_text: r"NOTE-B2\P建筑平面".to_string(),
            },
        });
        doc
    }

    fn frame_has_search_chunks(xcf_frame_bytes: &[u8]) -> bool {
        let (hdr, raw_chunks) = decode_header_and_raw_chunks(xcf_frame_bytes).unwrap();
        let chunks = parse_chunks(&raw_chunks, hdr.chunk_count).unwrap();
        chunks
            .iter()
            .any(|ch| ch.tag == xcad_core::TAG_SRH0 || ch.tag == xcad_core::TAG_CHR0)
    }

    #[test]
    fn include_search_false_skips_search_runs_and_preserves_geometry_parity_in_compact_and_progressive(
    ) {
        // 1. Compact mode
        let compact_doc = build_doc_with_text_and_mtext(5);
        let mut compact_opts_with = StandaloneXcfOptions {
            include_search: true,
            ..StandaloneXcfOptions::default()
        };
        collect_embedded_inline_rasters(
            &compact_doc,
            &mut compact_opts_with.vectorize.raster_hashes,
            &mut compact_opts_with.inline_rasters,
        );
        let mut compact_opts_without = compact_opts_with.clone();
        compact_opts_without.include_search = false;

        let compact_bundle_no_search = crate::vectorize_single_layout_bundle_with_search(
            &compact_doc,
            0,
            &compact_opts_without.vectorize,
            false,
        )
        .expect("compact bundle without search");
        assert_eq!(compact_bundle_no_search.primary_mode, XcfMode::Compact);
        assert!(compact_bundle_no_search.search_scene.search_runs.is_empty());
        assert!(compact_bundle_no_search.search_scene.char_boxes.is_empty());
        assert!(compact_bundle_no_search.search_xcf_raw_bytes.is_empty());

        let compact_art_with = vectorize_standalone_layout_xcf(&compact_doc, 0, &compact_opts_with)
            .expect("compact standalone with search");
        let compact_art_without =
            vectorize_standalone_layout_xcf(&compact_doc, 0, &compact_opts_without)
                .expect("compact standalone without search");
        assert_eq!(compact_art_with.xcf_mode, XcfMode::Compact);
        assert_eq!(compact_art_without.xcf_mode, XcfMode::Compact);
        assert!(compact_art_with.search_run_count >= 2);
        assert_eq!(compact_art_without.search_run_count, 0);
        assert!(frame_has_search_chunks(&compact_art_with.xcf_bytes));
        assert!(!frame_has_search_chunks(&compact_art_without.xcf_bytes));
        assert_eq!(
            geometry_chunk_hashes(&compact_art_without.xcf_bytes).unwrap(),
            geometry_chunk_hashes(&compact_art_with.xcf_bytes).unwrap()
        );

        // 2. ProgressiveArchive mode
        let prog_doc = build_doc_with_text_and_mtext(40);
        let mut prog_opts_with = StandaloneXcfOptions {
            vectorize: VectorizeOptions {
                progressive_threshold_prims: 10,
                raster_hashes: std::collections::HashMap::new(),
            },
            include_search: true,
            encoder_version: STANDALONE_DEFAULT_ENCODER_VERSION,
            inline_rasters: Vec::new(),
        };
        collect_embedded_inline_rasters(
            &prog_doc,
            &mut prog_opts_with.vectorize.raster_hashes,
            &mut prog_opts_with.inline_rasters,
        );
        let mut prog_opts_without = prog_opts_with.clone();
        prog_opts_without.include_search = false;

        let prog_bundle_no_search = crate::vectorize_single_layout_bundle_with_search(
            &prog_doc,
            0,
            &prog_opts_without.vectorize,
            false,
        )
        .expect("progressive bundle without search");
        assert_eq!(prog_bundle_no_search.primary_mode, XcfMode::ProgressiveLod0);
        assert!(!prog_bundle_no_search.tiles.is_empty());
        assert!(prog_bundle_no_search.search_scene.search_runs.is_empty());
        assert!(prog_bundle_no_search.search_scene.char_boxes.is_empty());
        assert!(prog_bundle_no_search.search_xcf_raw_bytes.is_empty());

        let prog_art_with = vectorize_standalone_layout_xcf(&prog_doc, 0, &prog_opts_with)
            .expect("progressive standalone with search");
        let prog_art_without = vectorize_standalone_layout_xcf(&prog_doc, 0, &prog_opts_without)
            .expect("progressive standalone without search");
        assert_eq!(prog_art_with.xcf_mode, XcfMode::ProgressiveArchive);
        assert_eq!(prog_art_without.xcf_mode, XcfMode::ProgressiveArchive);
        assert!(prog_art_with.search_run_count >= 2);
        assert_eq!(prog_art_without.search_run_count, 0);
        assert_eq!(prog_art_without.tile_count, prog_art_with.tile_count);

        let (_, entries_with) =
            parse_progressive_archive_directory(&prog_art_with.xcf_bytes).unwrap();
        let (_, entries_without) =
            parse_progressive_archive_directory(&prog_art_without.xcf_bytes).unwrap();
        assert!(entries_with
            .iter()
            .any(|e| e.subframe_kind == SUBFRAME_KIND_SEARCH_INDEX));
        assert!(!entries_without
            .iter()
            .any(|e| e.subframe_kind == SUBFRAME_KIND_SEARCH_INDEX));
        assert_eq!(entries_without.len(), 1 + prog_art_without.tile_count);

        // LOD0 parity & zero search chunks
        let lod0_with = &prog_art_with.xcf_bytes[entries_with[0].file_offset as usize
            ..(entries_with[0].file_offset as usize + entries_with[0].byte_len as usize)];
        let lod0_without = &prog_art_without.xcf_bytes[entries_without[0].file_offset as usize
            ..(entries_without[0].file_offset as usize + entries_without[0].byte_len as usize)];
        assert!(!frame_has_search_chunks(lod0_without));
        assert_eq!(
            geometry_chunk_hashes(lod0_without).unwrap(),
            geometry_chunk_hashes(lod0_with).unwrap()
        );

        // Every Hilbert tile parity & zero search chunks
        for k in 0..prog_art_without.tile_count {
            let ew = &entries_with[1 + k];
            let ewo = &entries_without[1 + k];
            assert_eq!(ew.subframe_kind, SUBFRAME_KIND_TILE);
            assert_eq!(ewo.subframe_kind, SUBFRAME_KIND_TILE);
            assert_eq!(ewo.tile_id, ew.tile_id);
            let slice_with = &prog_art_with.xcf_bytes
                [ew.file_offset as usize..(ew.file_offset as usize + ew.byte_len as usize)];
            let slice_without = &prog_art_without.xcf_bytes
                [ewo.file_offset as usize..(ewo.file_offset as usize + ewo.byte_len as usize)];
            assert!(!frame_has_search_chunks(slice_without));
            assert_eq!(
                geometry_chunk_hashes(slice_without).unwrap(),
                geometry_chunk_hashes(slice_with).unwrap()
            );
        }
    }

    #[test]
    fn parallel_mux_progressive_archive_matches_single_thread_byte_for_byte() {
        let mut doc = build_doc_with_text_and_mtext(120);
        // Spread extra lines across both X and Y quadrants so Hilbert partitioning yields multiple tiles.
        for j in 0..40usize {
            let y = ((j as f64) + 1.0) * 30.0;
            let x = ((j % 8) as f64) * 150.0;
            doc.layouts[0].entities.push(CadEntity {
                common: CadEntityCommon {
                    handle: 6000 + j as u64,
                    layer: "0".to_string(),
                    ..CadEntityCommon::default()
                },
                kind: CadEntityKind::Line {
                    start: [x, y, 0.0],
                    end: [x + 40.0, y + 18.0, 0.0],
                },
            });
        }
        let mut opts = StandaloneXcfOptions {
            vectorize: VectorizeOptions {
                progressive_threshold_prims: 10,
                raster_hashes: std::collections::HashMap::new(),
            },
            include_search: true,
            encoder_version: STANDALONE_DEFAULT_ENCODER_VERSION,
            inline_rasters: Vec::new(),
        };
        collect_embedded_inline_rasters(
            &doc,
            &mut opts.vectorize.raster_hashes,
            &mut opts.inline_rasters,
        );
        let bundle = vectorize_single_layout_bundle(&doc, 0, &opts.vectorize)
            .expect("progressive bundle with search");
        assert_eq!(bundle.primary_mode, XcfMode::ProgressiveLod0);
        assert!(
            bundle.tiles.len() >= 2,
            "expected multi-tile bundle, got {} tiles",
            bundle.tiles.len()
        );
        assert!(!bundle.search_scene.search_runs.is_empty());

        let artifact_1 =
            mux_bundle_to_standalone_xcf_with_threads(&doc, 0, &bundle, &opts, Some(1))
                .expect("single-thread progressive mux");
        let artifact_4 =
            mux_bundle_to_standalone_xcf_with_threads(&doc, 0, &bundle, &opts, Some(4))
                .expect("4-thread progressive mux");

        assert_eq!(artifact_1.xcf_mode, XcfMode::ProgressiveArchive);
        assert_eq!(artifact_4.xcf_mode, XcfMode::ProgressiveArchive);
        assert_eq!(artifact_1.tile_count, bundle.tiles.len());
        assert_eq!(artifact_4.tile_count, bundle.tiles.len());
        assert_eq!(artifact_1.search_run_count, artifact_4.search_run_count);
        assert!(artifact_1.search_run_count >= 2);
        assert_eq!(artifact_1.xcf_bytes.len(), artifact_4.xcf_bytes.len());
        assert_eq!(artifact_1.etag_xxh3, artifact_4.etag_xxh3);
        assert_eq!(artifact_1.xcf_bytes, artifact_4.xcf_bytes);
    }
}
