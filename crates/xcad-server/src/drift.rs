use crate::scheduler::TaskKey;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use xcad_core::{
    decode_header_and_raw_chunks, parse_chunks, XcfEntityRecord, XcfSceneHead, TAG_ENT0, TAG_HEAD,
};
use xcad_storage::{
    AnnotationEncoderMigration, AnnotationRecord, PackStore, StorageRepo, VolumeKind,
};

/// Exhaustive, mutually exclusive 5-state cross-revision annotation drift classification (`P-16`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftState {
    ManualWcs,
    MissingEntity,
    Intact,
    Moved,
    Reshaped,
}

/// Cross-revision drift diagnostic attached to `AnnotationDto` when `?targetRevId=` is evaluated.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriftDiagnostic {
    pub state: DriftState,
    pub target_rev_id: String,
    pub drift_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_delta_wcs: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_bbox_wcs: Option<[f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_geom_hash32: Option<u32>,
}

/// Layout-World snapshot of a single CAD entity decoded from `HEAD + ENT0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntitySnapshot {
    pub handle: u64,
    pub viewport_id: u8,
    pub geom_hash32: u32,
    pub bbox_wcs: [f64; 4],
    pub max_rte_abs: f64,
}

/// Multi-instance entity lookup table keyed by `(viewport_id, handle)` to support `INSERT`/`MINSERT`
/// block expansion where many distinct instances share the same entity handle.
pub type EntityIndex = HashMap<(u8, u64), Vec<EntitySnapshot>>;

/// Loading status of a target revision's layout entity index.
pub enum TargetLayoutIndex {
    LayoutMissing,
    Pending {
        boost_keys: Vec<TaskKey>,
    },
    Failed(String),
    Ready {
        origin_f64: [f64; 2],
        encoder_version: i64,
        index: EntityIndex,
        /// `(viewport_id, handle)` pairs whose `XcfEntityRecord::entity_kind` is a tessellated
        /// curve (`3=Circle`, `4=Arc`, `5=Ellipse`, `6=Spline`).
        curve_entities: HashSet<(u8, u64)>,
    },
}

/// Decodes only `HEAD.origin_f64` from an XCF raw frame.
pub fn extract_head_origin_from_xcf(xcf_raw_bytes: &[u8]) -> Result<[f64; 2], String> {
    let (hdr, raw_chunks) = decode_header_and_raw_chunks(xcf_raw_bytes)
        .map_err(|e| format!("XCF decode error: {e}"))?;
    let chunks =
        parse_chunks(&raw_chunks, hdr.chunk_count).map_err(|e| format!("XCF chunk error: {e}"))?;
    for ch in &chunks {
        if ch.tag == TAG_HEAD {
            if ch.payload.len() != core::mem::size_of::<XcfSceneHead>() {
                return Err("invalid HEAD chunk payload size".to_string());
            }
            let head: XcfSceneHead = bytemuck::pod_read_unaligned(ch.payload);
            return Ok(head.origin_f64);
        }
    }
    Err("XCF frame missing HEAD chunk".to_string())
}

/// Loads `(HEAD.origin_f64, encoder_version)` for a specific `(doc_id, rev_id, layout_name)`
/// if its primary XCF slice is ready.
#[must_use]
pub fn load_layout_origin_and_encoder_version(
    repo: &StorageRepo,
    pack: &PackStore,
    doc_id: &str,
    rev_id: &str,
    layout_name: &str,
) -> Option<([f64; 2], i64)> {
    let layout = repo
        .get_layout_by_revision_and_name(doc_id, rev_id, layout_name)
        .ok()??;
    if layout.conversion_state != "ready" || layout.xcf_vol_seq == 0 || layout.xcf_stored_len == 0 {
        return None;
    }
    let raw = pack
        .read_slice_decoded(VolumeKind::Xcf2d, layout.xcf_vol_seq, layout.xcf_offset)
        .ok()?;
    let origin = extract_head_origin_from_xcf(&raw).ok()?;
    Some((origin, layout.encoder_version))
}

/// Loads `HEAD.origin_f64` for a specific `(doc_id, rev_id, layout_name)` if its primary XCF slice is ready.
#[must_use]
pub fn load_layout_origin_f64(
    repo: &StorageRepo,
    pack: &PackStore,
    doc_id: &str,
    rev_id: &str,
    layout_name: &str,
) -> Option<[f64; 2]> {
    load_layout_origin_and_encoder_version(repo, pack, doc_id, rev_id, layout_name)
        .map(|(origin, _)| origin)
}

/// Layout-World entity snapshot paired with its `XcfEntityRecord::entity_kind` code.
pub type EntitySnapshotWithKind = (EntitySnapshot, u8);

/// Extracts `HEAD.origin_f64` and all non-zero-handle `ENT0` `(EntitySnapshot, entity_kind)` pairs.
pub fn extract_entity_snapshots_with_origin_and_kinds(
    xcf_raw_bytes: &[u8],
) -> Result<([f64; 2], Vec<EntitySnapshotWithKind>), String> {
    let (hdr, raw_chunks) = decode_header_and_raw_chunks(xcf_raw_bytes)
        .map_err(|e| format!("XCF decode error: {e}"))?;
    let chunks =
        parse_chunks(&raw_chunks, hdr.chunk_count).map_err(|e| format!("XCF chunk error: {e}"))?;

    let mut head_origin: Option<[f64; 2]> = None;
    let mut ent_chunks: Vec<&[u8]> = Vec::new();
    for ch in &chunks {
        if ch.tag == TAG_HEAD {
            if ch.payload.len() != core::mem::size_of::<XcfSceneHead>() {
                return Err("invalid HEAD chunk payload size".to_string());
            }
            let head: XcfSceneHead = bytemuck::pod_read_unaligned(ch.payload);
            head_origin = Some(head.origin_f64);
        } else if ch.tag == TAG_ENT0 {
            ent_chunks.push(ch.payload);
        }
    }

    let origin = head_origin.ok_or_else(|| "XCF frame missing HEAD chunk".to_string())?;
    let rec_size = core::mem::size_of::<XcfEntityRecord>();
    let mut snapshots = Vec::new();

    for payload in ent_chunks {
        if !payload.len().is_multiple_of(rec_size) {
            return Err("invalid ENT0 chunk record alignment".to_string());
        }
        let records: Vec<XcfEntityRecord> = bytemuck::pod_collect_to_vec(payload);
        for rec in records {
            if rec.handle == 0 {
                continue;
            }
            if !rec.bbox_rte.iter().all(|v| v.is_finite()) {
                continue;
            }
            let max_rte_abs = rec
                .bbox_rte
                .iter()
                .fold(0.0f64, |acc, &v| acc.max(f64::from(v).abs()));
            let bbox_wcs = [
                origin[0] + f64::from(rec.bbox_rte[0]),
                origin[1] + f64::from(rec.bbox_rte[1]),
                origin[0] + f64::from(rec.bbox_rte[2]),
                origin[1] + f64::from(rec.bbox_rte[3]),
            ];
            snapshots.push((
                EntitySnapshot {
                    handle: rec.handle,
                    viewport_id: rec.viewport_id,
                    geom_hash32: rec.geom_hash32,
                    bbox_wcs,
                    max_rte_abs,
                },
                rec.entity_kind,
            ));
        }
    }

    Ok((origin, snapshots))
}

/// Extracts `HEAD.origin_f64` and all non-zero-handle `ENT0` entity snapshots in Layout-World
/// coordinates (`origin_f64 + bbox_rte`, zero `1 / scale_f64` unprojection).
pub fn extract_entity_snapshots_with_origin(
    xcf_raw_bytes: &[u8],
) -> Result<([f64; 2], Vec<EntitySnapshot>), String> {
    extract_entity_snapshots_with_origin_and_kinds(xcf_raw_bytes)
        .map(|(origin, items)| (origin, items.into_iter().map(|(s, _)| s).collect()))
}

/// Convenience wrapper returning only the extracted `EntitySnapshot` list.
pub fn extract_entity_snapshots_from_xcf(
    xcf_raw_bytes: &[u8],
) -> Result<Vec<EntitySnapshot>, String> {
    extract_entity_snapshots_with_origin(xcf_raw_bytes).map(|(_, snaps)| snaps)
}

/// Groups entity snapshots into a `(viewport_id, handle) -> Vec<EntitySnapshot>` multi-value index.
#[must_use]
pub fn build_entity_index(snapshots: Vec<EntitySnapshot>) -> EntityIndex {
    let mut index: EntityIndex = HashMap::new();
    for snap in snapshots {
        if snap.handle == 0 {
            continue;
        }
        index
            .entry((snap.viewport_id, snap.handle))
            .or_default()
            .push(snap);
    }
    index
}

fn bbox_center_size(bbox: [f64; 4]) -> ([f64; 2], f64, f64) {
    let cx = (bbox[0] + bbox[2]) * 0.5;
    let cy = (bbox[1] + bbox[3]) * 0.5;
    let w = (bbox[2] - bbox[0]).abs();
    let h = (bbox[3] - bbox[1]).abs();
    ([cx, cy], w, h)
}

/// Exhaustive 5-state drift classification (`manual_wcs / missing_entity / intact / moved / reshaped`)
/// with multi-instance nearest-neighbor selection and adaptive `f32` ULP quantization tolerances.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn classify_annotation_drift(
    anchor_mode: &str,
    entity_handle: u64,
    viewport_id: u8,
    prev_geom_hash32: u32,
    prev_bbox_wcs: Option<[f64; 4]>,
    prev_max_rte_abs: f64,
    index: &EntityIndex,
    target_rev_id: &str,
) -> DriftDiagnostic {
    classify_annotation_drift_inner(
        anchor_mode,
        entity_handle,
        viewport_id,
        prev_geom_hash32,
        prev_bbox_wcs,
        prev_max_rte_abs,
        index,
        target_rev_id,
        false,
    )
}

fn lookup_entity_candidates(
    index: &EntityIndex,
    viewport_id: u8,
    entity_handle: u64,
) -> Vec<EntitySnapshot> {
    if let Some(exact) = index.get(&(viewport_id, entity_handle)) {
        if !exact.is_empty() {
            return exact.clone();
        }
    }
    // Paper Space unified sheet anchors normalize `viewport_id = 0` while `ENT0` stores the
    // originating model-through-viewport id (`>= 1`). Fall back across `viewport_id >= 1` for
    // matching handles so drift evaluation and encoder migration never falsely report MissingEntity.
    if viewport_id == 0 {
        let mut fallback = Vec::new();
        for (&(vp, handle), cands) in index {
            if vp >= 1 && handle == entity_handle {
                fallback.extend_from_slice(cands);
            }
        }
        return fallback;
    }
    Vec::new()
}

fn is_curve_entity_for_anchor(
    curve_entities: &HashSet<(u8, u64)>,
    viewport_id: u8,
    entity_handle: u64,
) -> bool {
    if curve_entities.contains(&(viewport_id, entity_handle)) {
        return true;
    }
    viewport_id == 0
        && curve_entities
            .iter()
            .any(|&(vp, handle)| vp >= 1 && handle == entity_handle)
}

#[allow(clippy::too_many_arguments)]
fn classify_annotation_drift_inner(
    anchor_mode: &str,
    entity_handle: u64,
    viewport_id: u8,
    prev_geom_hash32: u32,
    prev_bbox_wcs: Option<[f64; 4]>,
    prev_max_rte_abs: f64,
    index: &EntityIndex,
    target_rev_id: &str,
    allow_hash_mismatch_for_intact: bool,
) -> DriftDiagnostic {
    if anchor_mode == "manual_wcs" || entity_handle == 0 {
        return DriftDiagnostic {
            state: DriftState::ManualWcs,
            target_rev_id: target_rev_id.to_string(),
            drift_pending: false,
            suggested_delta_wcs: None,
            current_bbox_wcs: None,
            current_geom_hash32: None,
        };
    }

    let candidates = lookup_entity_candidates(index, viewport_id, entity_handle);
    if candidates.is_empty() {
        return DriftDiagnostic {
            state: DriftState::MissingEntity,
            target_rev_id: target_rev_id.to_string(),
            drift_pending: false,
            suggested_delta_wcs: None,
            current_bbox_wcs: None,
            current_geom_hash32: None,
        };
    }

    let Some(prev_bbox) = prev_bbox_wcs else {
        let first = candidates[0];
        return DriftDiagnostic {
            state: DriftState::Reshaped,
            target_rev_id: target_rev_id.to_string(),
            drift_pending: false,
            suggested_delta_wcs: None,
            current_bbox_wcs: Some(first.bbox_wcs),
            current_geom_hash32: Some(first.geom_hash32),
        };
    };

    let (c_prev, w_prev, h_prev) = bbox_center_size(prev_bbox);

    // Select nearest neighbor by Euclidean center distance; tie-break by matching geom_hash32,
    // then smallest |Δw| + |Δh|.
    let mut best = candidates[0];
    let mut best_dist = f64::INFINITY;
    let mut best_hash_match = false;
    let mut best_size_diff = f64::INFINITY;

    for &cand in &candidates {
        let (c_cand, w_cand, h_cand) = bbox_center_size(cand.bbox_wcs);
        let dist = (c_cand[0] - c_prev[0]).hypot(c_cand[1] - c_prev[1]);
        let hash_match = cand.geom_hash32 == prev_geom_hash32;
        let size_diff = (w_cand - w_prev).abs() + (h_cand - h_prev).abs();

        let is_better = if (dist - best_dist).abs() > 1e-9 {
            dist < best_dist
        } else if hash_match != best_hash_match {
            hash_match
        } else {
            size_diff < best_size_diff
        };

        if is_better {
            best = cand;
            best_dist = dist;
            best_hash_match = hash_match;
            best_size_diff = size_diff;
        }
    }

    let (c_cand, w_cand, h_cand) = bbox_center_size(best.bbox_wcs);
    let d = (c_cand[0] - c_prev[0]).hypot(c_cand[1] - c_prev[1]);
    let m = 1.0f64
        .max(prev_max_rte_abs.abs())
        .max(best.max_rte_abs.abs());
    let eps_pos = (2e-3f64).max(1e-5 * m);
    let eps_size = (4e-3f64).max(2e-5 * m);

    let size_eq = (w_cand - w_prev).abs() <= eps_size && (h_cand - h_prev).abs() <= eps_size;
    let hash_eq = best.geom_hash32 == prev_geom_hash32 || allow_hash_mismatch_for_intact;

    if d <= eps_pos && size_eq && hash_eq {
        DriftDiagnostic {
            state: DriftState::Intact,
            target_rev_id: target_rev_id.to_string(),
            drift_pending: false,
            suggested_delta_wcs: None,
            current_bbox_wcs: Some(best.bbox_wcs),
            current_geom_hash32: Some(best.geom_hash32),
        }
    } else if d > eps_pos && size_eq {
        DriftDiagnostic {
            state: DriftState::Moved,
            target_rev_id: target_rev_id.to_string(),
            drift_pending: false,
            suggested_delta_wcs: Some([c_cand[0] - c_prev[0], c_cand[1] - c_prev[1]]),
            current_bbox_wcs: Some(best.bbox_wcs),
            current_geom_hash32: Some(best.geom_hash32),
        }
    } else {
        DriftDiagnostic {
            state: DriftState::Reshaped,
            target_rev_id: target_rev_id.to_string(),
            drift_pending: false,
            suggested_delta_wcs: None,
            current_bbox_wcs: Some(best.bbox_wcs),
            current_geom_hash32: Some(best.geom_hash32),
        }
    }
}

/// Loads the target layout's `EntityIndex` from `VolumeKind::Xcf2d` (primary frame + all ready tiles),
/// guarding secondary layouts (`building` / `xcf_vol_seq == 0`), progressive tiles in `building`,
/// and explicit `failed` states so drift never reads offset 0, loops forever, or falsely reports
/// `missing_entity` on failed tiles.
pub fn load_target_layout_entity_index(
    repo: &StorageRepo,
    pack: &PackStore,
    doc_id: &str,
    target_rev_id: &str,
    layout_name: &str,
) -> Result<TargetLayoutIndex, String> {
    let layout_opt = repo
        .get_layout_by_revision_and_name(doc_id, target_rev_id, layout_name)
        .map_err(|e| format!("failed querying target layout: {e}"))?;
    let Some(found_layout) = layout_opt else {
        return Ok(TargetLayoutIndex::LayoutMissing);
    };

    // Fetch layout + tile rows together from the same repo call to keep state consistent.
    let Some((layout, tiles)) = repo
        .list_tiles_for_layout(doc_id, &found_layout.layout_id)
        .map_err(|e| format!("failed querying layout tiles: {e}"))?
    else {
        return Ok(TargetLayoutIndex::LayoutMissing);
    };

    if layout.conversion_state == "failed" {
        return Ok(TargetLayoutIndex::Failed(format!(
            "target layout '{}' conversion failed",
            layout.name
        )));
    }
    if let Some(failed_tile) = tiles.iter().find(|t| t.state == "failed") {
        return Ok(TargetLayoutIndex::Failed(format!(
            "target layout '{}' tile {} conversion failed",
            layout.name, failed_tile.tile_id
        )));
    }

    if layout.conversion_state == "building"
        || layout.xcf_vol_seq == 0
        || layout.xcf_stored_len == 0
    {
        return Ok(TargetLayoutIndex::Pending {
            boost_keys: vec![TaskKey::Layout(layout.layout_id)],
        });
    }

    let building_keys: Vec<TaskKey> = tiles
        .iter()
        .filter(|t| t.state == "building")
        .map(|t| TaskKey::Tile(layout.layout_id.clone(), t.tile_id))
        .collect();
    if !building_keys.is_empty() {
        return Ok(TargetLayoutIndex::Pending {
            boost_keys: building_keys,
        });
    }

    let primary_raw = pack
        .read_slice_decoded(VolumeKind::Xcf2d, layout.xcf_vol_seq, layout.xcf_offset)
        .map_err(|e| format!("failed reading primary XCF slice: {e}"))?;
    let (origin_f64, primary_items) = extract_entity_snapshots_with_origin_and_kinds(&primary_raw)?;
    let mut all_snaps = Vec::with_capacity(primary_items.len());
    let mut curve_entities: HashSet<(u8, u64)> = HashSet::new();
    for (snap, kind) in primary_items {
        if matches!(kind, 3..=6) {
            curve_entities.insert((snap.viewport_id, snap.handle));
        }
        all_snaps.push(snap);
    }

    for tile in tiles {
        if tile.state != "ready" || tile.xcf_vol_seq == 0 || tile.xcf_stored_len == 0 {
            return Ok(TargetLayoutIndex::Failed(format!(
                "target layout '{}' tile {} is not ready (state='{}')",
                layout.name, tile.tile_id, tile.state
            )));
        }
        let tile_raw = pack
            .read_slice_decoded(VolumeKind::Xcf2d, tile.xcf_vol_seq, tile.xcf_offset)
            .map_err(|e| format!("failed reading tile {} XCF slice: {e}", tile.tile_id))?;
        let (_, tile_items) = extract_entity_snapshots_with_origin_and_kinds(&tile_raw)?;
        for (snap, kind) in tile_items {
            if matches!(kind, 3..=6) {
                curve_entities.insert((snap.viewport_id, snap.handle));
            }
            all_snaps.push(snap);
        }
    }

    Ok(TargetLayoutIndex::Ready {
        origin_f64,
        encoder_version: layout.encoder_version,
        index: build_entity_index(all_snaps),
        curve_entities,
    })
}

/// Computes an atomic same-revision encoder upgrade migration (`entity_geom_hash32` +
/// `entity_bbox_wcs_json`, guarded by `anchored_rev_id` & `item_rev`) for an entity-anchored
/// annotation when the rebuilt entity matches its anchored position/bbox. Curves (`3..=6`) use
/// a chord-polygon bbox tolerance (`max(0.1, 2% * max_dim)`) so small chord-count shifts migrate.
#[must_use]
pub fn match_upgraded_entity_migration(
    ann: &AnnotationRecord,
    origin_f64: [f64; 2],
    index: &EntityIndex,
    curve_entities: &HashSet<(u8, u64)>,
) -> Option<AnnotationEncoderMigration> {
    if ann.anchor_mode == "manual_wcs" || ann.entity_handle == 0 {
        return None;
    }
    let prev_bbox = ann
        .entity_bbox_wcs_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<[f64; 4]>(s).ok())?;
    let candidates = lookup_entity_candidates(index, ann.viewport_id, ann.entity_handle);
    if candidates.is_empty() {
        return None;
    }
    let (c_prev, w_prev, h_prev) = bbox_center_size(prev_bbox);
    let mut best = candidates[0];
    let mut best_dist = f64::INFINITY;
    let mut best_size_diff = f64::INFINITY;
    for &cand in &candidates {
        let (c_cand, w_cand, h_cand) = bbox_center_size(cand.bbox_wcs);
        let dist = (c_cand[0] - c_prev[0]).hypot(c_cand[1] - c_prev[1]);
        let size_diff = (w_cand - w_prev).abs() + (h_cand - h_prev).abs();
        if (dist - best_dist).abs() > 1e-9 {
            if dist < best_dist {
                best = cand;
                best_dist = dist;
                best_size_diff = size_diff;
            }
        } else if size_diff < best_size_diff {
            best = cand;
            best_dist = dist;
            best_size_diff = size_diff;
        }
    }
    let (c_cand, w_cand, h_cand) = bbox_center_size(best.bbox_wcs);
    let d = (c_cand[0] - c_prev[0]).hypot(c_cand[1] - c_prev[1]);
    let prev_max_rte_abs = (prev_bbox[0] - origin_f64[0])
        .abs()
        .max((prev_bbox[1] - origin_f64[1]).abs())
        .max((prev_bbox[2] - origin_f64[0]).abs())
        .max((prev_bbox[3] - origin_f64[1]).abs());
    let m = 1.0f64
        .max(prev_max_rte_abs.abs())
        .max(best.max_rte_abs.abs());
    let mut eps_pos = (2e-3f64).max(1e-5 * m);
    let mut eps_size = (4e-3f64).max(2e-5 * m);
    if is_curve_entity_for_anchor(curve_entities, ann.viewport_id, ann.entity_handle) {
        let curve_tol = 0.1f64.max(2.0e-2 * w_prev.max(h_prev));
        eps_pos = eps_pos.max(curve_tol);
        eps_size = eps_size.max(curve_tol);
    }
    let size_eq = (w_cand - w_prev).abs() <= eps_size && (h_cand - h_prev).abs() <= eps_size;
    if d > eps_pos || !size_eq {
        return None;
    }
    let new_bbox_wcs_json = serde_json::to_string(&best.bbox_wcs).ok()?;
    let bbox_changed = ann.entity_bbox_wcs_json.as_deref() != Some(new_bbox_wcs_json.as_str());
    if best.geom_hash32 == ann.entity_geom_hash32 && !bbox_changed {
        return None;
    }
    Some(AnnotationEncoderMigration {
        annotation_id: ann.annotation_id.clone(),
        anchored_rev_id: ann.anchored_rev_id.clone(),
        expected_item_rev: ann.item_rev,
        new_geom_hash32: best.geom_hash32,
        new_bbox_wcs_json,
    })
}

/// Evaluates an annotation's drift diagnostic against a loaded `TargetLayoutIndex`.
/// `anchored_origin_f64` supplies the `HEAD.origin_f64` of `ann.anchored_rev_id` (falling back to
/// the target layout's `origin_f64` only when unavailable).
pub fn evaluate_annotation_drift_for_layout(
    ann: &AnnotationRecord,
    target_rev_id: &str,
    target: &TargetLayoutIndex,
    anchored_origin_f64: Option<[f64; 2]>,
) -> Result<DriftDiagnostic, String> {
    evaluate_annotation_drift_for_layout_versioned(
        ann,
        target_rev_id,
        target,
        anchored_origin_f64,
        None,
    )
}

/// Version-aware companion to [`evaluate_annotation_drift_for_layout`]: when the anchored revision
/// and target revision were built by different XCF encoder versions (e.g. `v4` vs `v5`), unchanged
/// curve entities (`Circle`, `Arc`, `Ellipse`, `Spline`) stay `Intact` on exact center+size match
/// while non-curve entities (e.g. in-place `Text` edits) continue requiring strict `geom_hash32`.
pub fn evaluate_annotation_drift_for_layout_versioned(
    ann: &AnnotationRecord,
    target_rev_id: &str,
    target: &TargetLayoutIndex,
    anchored_origin_f64: Option<[f64; 2]>,
    anchored_encoder_version: Option<i64>,
) -> Result<DriftDiagnostic, String> {
    if ann.anchor_mode == "manual_wcs" || ann.entity_handle == 0 {
        return Ok(DriftDiagnostic {
            state: DriftState::ManualWcs,
            target_rev_id: target_rev_id.to_string(),
            drift_pending: false,
            suggested_delta_wcs: None,
            current_bbox_wcs: None,
            current_geom_hash32: None,
        });
    }

    match target {
        TargetLayoutIndex::Failed(reason) => Err(reason.clone()),
        TargetLayoutIndex::Pending { .. } => Ok(DriftDiagnostic {
            state: DriftState::Intact,
            target_rev_id: target_rev_id.to_string(),
            drift_pending: true,
            suggested_delta_wcs: None,
            current_bbox_wcs: None,
            current_geom_hash32: None,
        }),
        TargetLayoutIndex::LayoutMissing => Ok(DriftDiagnostic {
            state: DriftState::MissingEntity,
            target_rev_id: target_rev_id.to_string(),
            drift_pending: false,
            suggested_delta_wcs: None,
            current_bbox_wcs: None,
            current_geom_hash32: None,
        }),
        TargetLayoutIndex::Ready {
            origin_f64,
            encoder_version,
            index,
            curve_entities,
        } => {
            let prev_bbox = ann
                .entity_bbox_wcs_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<[f64; 4]>(s).ok());
            let prev_origin = anchored_origin_f64.unwrap_or(*origin_f64);
            let prev_max_rte_abs = prev_bbox.map_or(1.0, |b| {
                (b[0] - prev_origin[0])
                    .abs()
                    .max((b[1] - prev_origin[1]).abs())
                    .max((b[2] - prev_origin[0]).abs())
                    .max((b[3] - prev_origin[1]).abs())
            });
            let allow_curve_hash_mismatch = anchored_encoder_version
                .is_some_and(|v| v != *encoder_version)
                && is_curve_entity_for_anchor(curve_entities, ann.viewport_id, ann.entity_handle);
            Ok(classify_annotation_drift_inner(
                &ann.anchor_mode,
                ann.entity_handle,
                ann.viewport_id,
                ann.entity_geom_hash32,
                prev_bbox,
                prev_max_rte_abs,
                index,
                target_rev_id,
                allow_curve_hash_mismatch,
            ))
        }
    }
}

/// Translates all Layout-World coordinates inside a parametric annotation `geometry_json` by
/// `delta = [dx, dy]`. Supports both M4b's canonical `{"params": [f64, ...]}` parametric layout
/// across all 17 `MarkupKind`s and structured coordinate objects/arrays (`points`, `vertices`,
/// `center`, `bbox`, top-level `[[x, y], ...]`). Returns `Err` if a non-zero delta translates 0
/// coordinates.
pub fn translate_geometry_json(
    kind: &str,
    geometry_json: &str,
    delta: [f64; 2],
) -> Result<String, String> {
    let mut val: Value =
        serde_json::from_str(geometry_json).map_err(|e| format!("invalid geometry json: {e}"))?;
    let mut translated_count = 0usize;

    if let Some(obj) = val.as_object_mut() {
        if let Some(params_arr) = obj.get_mut("params").and_then(Value::as_array_mut) {
            translated_count += translate_params_array(kind, params_arr, delta)?;
        }
        translated_count += translate_json_object(obj, delta);
    } else if let Some(arr) = val.as_array_mut() {
        for item in arr.iter_mut() {
            if let Some(pair) = item.as_array_mut() {
                if translate_point2_array(pair, delta) {
                    translated_count += 1;
                }
            } else if let Some(obj) = item.as_object_mut() {
                translated_count += translate_json_object(obj, delta);
            }
        }
    }

    if (delta[0] != 0.0 || delta[1] != 0.0) && translated_count == 0 {
        return Err(format!(
            "geometry payload for kind '{kind}' contains no translatable coordinates"
        ));
    }

    serde_json::to_string(&val).map_err(|e| format!("failed serializing geometry json: {e}"))
}

fn translate_param_pair(arr: &mut [Value], ix: usize, iy: usize, delta: [f64; 2]) -> bool {
    if iy < arr.len() {
        if let (Some(x), Some(y)) = (arr[ix].as_f64(), arr[iy].as_f64()) {
            arr[ix] = serde_json::json!(x + delta[0]);
            arr[iy] = serde_json::json!(y + delta[1]);
            return true;
        }
    }
    false
}

fn translate_param_pairs_from(arr: &mut [Value], start: usize, delta: [f64; 2]) -> usize {
    let mut count = 0usize;
    let mut i = start;
    while i + 1 < arr.len() {
        if translate_param_pair(arr, i, i + 1, delta) {
            count += 1;
        }
        i += 2;
    }
    count
}

fn translate_params_array(
    kind: &str,
    params: &mut [Value],
    delta: [f64; 2],
) -> Result<usize, String> {
    if !params
        .iter()
        .all(|v| v.as_f64().is_some_and(f64::is_finite))
    {
        return Err(format!(
            "params array for kind '{kind}' must contain only finite numbers"
        ));
    }

    let len = params.len();
    let valid_arity = match kind {
        "text" => len == 5,
        "leader-arrow" => len >= 6 && len.is_multiple_of(2),
        "leader-ortho" => len == 6,
        "rev-cloud-rect" | "arrow" => len == 5,
        "rev-cloud-poly" => {
            let is_open = params
                .first()
                .and_then(Value::as_f64)
                .is_some_and(|c| c < 0.0);
            let min_len = if is_open { 5 } else { 7 };
            len >= min_len && len % 2 == 1
        }
        "highlighter" | "freehand" => len >= 5 && len % 2 == 1,
        "rev-cloud-leader" => {
            len == 9
                || (len >= 11 && (len - 5).is_multiple_of(2))
                || (len >= 12 && len.is_multiple_of(2))
        }
        "line" | "rect" => len == 4,
        "polyline" => len >= 4 && len.is_multiple_of(2),
        "polygon" => len >= 6 && len.is_multiple_of(2),
        "circle" | "photo-pin" => len == 3,
        "ellipse" => len == 4,
        "stamp" => len == 5,
        other => {
            return Err(format!(
                "unsupported annotation kind '{other}' for parametric translation"
            ));
        }
    };
    if !valid_arity {
        return Err(format!(
            "invalid params length {len} for annotation kind '{kind}'"
        ));
    }

    let mut count = 0usize;
    match kind {
        // [x0, y0, x1, y1, bordered] -> (0,1), (2,3)
        "text" => {
            if translate_param_pair(params, 0, 1, delta) {
                count += 1;
            }
            if translate_param_pair(params, 2, 3, delta) {
                count += 1;
            }
        }
        // [arrow_size, shoulder_len, x0, y0, ...] -> pairs from index 2
        "leader-arrow" => {
            count += translate_param_pairs_from(params, 2, delta);
        }
        // [arrow_size, shoulder_len, x0, y0, x1, y1] -> (2,3), (4,5)
        "leader-ortho" => {
            if translate_param_pair(params, 2, 3, delta) {
                count += 1;
            }
            if translate_param_pair(params, 4, 5, delta) {
                count += 1;
            }
        }
        // [chord_len, x0, y0, x1, y1] | [arrow_size, x0, y0, x1, y1] -> (1,2), (3,4)
        "rev-cloud-rect" | "arrow" => {
            if translate_param_pair(params, 1, 2, delta) {
                count += 1;
            }
            if translate_param_pair(params, 3, 4, delta) {
                count += 1;
            }
        }
        // [scalar0, x0, y0, ...] -> pairs from index 1
        "rev-cloud-poly" | "highlighter" | "freehand" => {
            count += translate_param_pairs_from(params, 1, delta);
        }
        // Legacy 9-param rect: [chord_len, arrow_size, shoulder_len, x0, y0, x1, y1, lx, ly]
        // Legacy >=11-param odd poly: [chord_len, arrow_size, shoulder_len, lx, ly, v0x, v0y, ...]
        // V2 >=12-param even: [chord_len, arrow_size, shape_code, border_code, tb_x0, tb_y0, tb_x1, tb_y1, ...region]
        //   shape_code: 1=rect-cloud, 2=freehand-cloud(closed), 3=freehand-cloud(open), 4=rect, 5=ellipse, 6=circle
        "rev-cloud-leader" => {
            if len >= 12 && len.is_multiple_of(2) {
                if translate_param_pair(params, 4, 5, delta) {
                    count += 1;
                }
                if translate_param_pair(params, 6, 7, delta) {
                    count += 1;
                }
                let shape_code = params[2].as_f64().unwrap_or(1.0).round() as i64;
                if (shape_code == 5 || shape_code == 6) && len == 12 {
                    // Ellipse/Circle region stores [cx, cy, rx, ry] — translate center (8,9) ONLY.
                    if translate_param_pair(params, 8, 9, delta) {
                        count += 1;
                    }
                } else {
                    count += translate_param_pairs_from(params, 8, delta);
                }
            } else {
                count += translate_param_pairs_from(params, 3, delta);
            }
        }
        // [x0, y0, ...] -> pairs from index 0
        "line" | "rect" | "polyline" | "polygon" => {
            count += translate_param_pairs_from(params, 0, delta);
        }
        // [cx, cy, r] | [cx, cy, rx, ry] | [cx, cy, r, rot, preset] | [ax, ay, pin_r] -> ONLY (0,1)
        "circle" | "ellipse" | "stamp" | "photo-pin" => {
            if translate_param_pair(params, 0, 1, delta) {
                count += 1;
            }
        }
        _ => unreachable!(),
    }
    Ok(count)
}

fn translate_point2_array(arr: &mut [Value], delta: [f64; 2]) -> bool {
    if arr.len() == 2 {
        if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
            arr[0] = serde_json::json!(x + delta[0]);
            arr[1] = serde_json::json!(y + delta[1]);
            return true;
        }
    }
    false
}

fn translate_bbox4_array(arr: &mut [Value], delta: [f64; 2]) -> bool {
    if arr.len() == 4 {
        if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
            arr[0].as_f64(),
            arr[1].as_f64(),
            arr[2].as_f64(),
            arr[3].as_f64(),
        ) {
            arr[0] = serde_json::json!(x0 + delta[0]);
            arr[1] = serde_json::json!(y0 + delta[1]);
            arr[2] = serde_json::json!(x1 + delta[0]);
            arr[3] = serde_json::json!(y1 + delta[1]);
            return true;
        }
    }
    false
}

fn translate_json_object(obj: &mut serde_json::Map<String, Value>, delta: [f64; 2]) -> usize {
    let mut count = 0usize;

    // Scalar (x, y) pair on root or nested point object.
    if let (Some(x), Some(y)) = (
        obj.get("x").and_then(Value::as_f64),
        obj.get("y").and_then(Value::as_f64),
    ) {
        obj.insert("x".to_string(), serde_json::json!(x + delta[0]));
        obj.insert("y".to_string(), serde_json::json!(y + delta[1]));
        count += 1;
    }

    for (key, child) in obj.iter_mut() {
        match key.as_str() {
            "points" | "vertices" | "leaderPoints" | "cloudPoints" | "polyline" => {
                if let Some(list) = child.as_array_mut() {
                    for item in list.iter_mut() {
                        if let Some(pair) = item.as_array_mut() {
                            if translate_point2_array(pair, delta) {
                                count += 1;
                            }
                        } else if let Some(inner) = item.as_object_mut() {
                            count += translate_json_object(inner, delta);
                        }
                    }
                }
            }
            "center" | "p0" | "p1" | "start" | "end" | "anchor" | "elbow" | "textPos"
            | "textPosition" | "tip" | "position" | "origin" => {
                if let Some(pair) = child.as_array_mut() {
                    if translate_point2_array(pair, delta) {
                        count += 1;
                    }
                } else if let Some(inner) = child.as_object_mut() {
                    count += translate_json_object(inner, delta);
                }
            }
            "bbox" | "rect" | "bounds" | "cloudBbox" => {
                if let Some(arr) = child.as_array_mut() {
                    if translate_bbox4_array(arr, delta) {
                        count += 1;
                    }
                } else if let Some(inner) = child.as_object_mut() {
                    count += translate_json_object(inner, delta);
                }
            }
            _ => {}
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translate_geometry_json_handles_photo_pin_anchor_and_preserves_radius() {
        let out = translate_geometry_json(
            "photo-pin",
            r#"{"params":[512000.0,3450000.0,16.0]}"#,
            [10.5, -2.25],
        )
        .expect("photo-pin translation should succeed");
        let parsed: Value = serde_json::from_str(&out).unwrap();
        let params = parsed["params"].as_array().unwrap();
        assert_eq!(params.len(), 3);
        assert!((params[0].as_f64().unwrap() - 512010.5).abs() < 1e-9);
        assert!((params[1].as_f64().unwrap() - 3449997.75).abs() < 1e-9);
        assert!((params[2].as_f64().unwrap() - 16.0).abs() < 1e-12);

        // Wrong arity is rejected cleanly.
        assert!(
            translate_geometry_json("photo-pin", r#"{"params":[1.0,2.0]}"#, [1.0, 0.0]).is_err()
        );
    }

    #[test]
    fn translate_geometry_json_handles_polygonal_rev_cloud_leader() {
        let out = translate_geometry_json(
            "rev-cloud-leader",
            r#"{"params":[4.0,2.0,5.0,30.0,15.0,0.0,0.0,20.0,0.0,10.0,12.0]}"#,
            [10.0, -5.0],
        )
        .expect("polygonal rev-cloud-leader translation should succeed");
        let parsed: Value = serde_json::from_str(&out).unwrap();
        let params = parsed["params"].as_array().unwrap();
        assert_eq!(params.len(), 11);
        // Scalars [chord, arrow, shoulder] remain untouched
        assert!((params[0].as_f64().unwrap() - 4.0).abs() < 1e-12);
        assert!((params[1].as_f64().unwrap() - 2.0).abs() < 1e-12);
        assert!((params[2].as_f64().unwrap() - 5.0).abs() < 1e-12);
        // Landing point and all cloud vertices shift by (+10, -5)
        assert!((params[3].as_f64().unwrap() - 40.0).abs() < 1e-9);
        assert!((params[4].as_f64().unwrap() - 10.0).abs() < 1e-9);
        assert!((params[5].as_f64().unwrap() - 10.0).abs() < 1e-9);
        assert!((params[6].as_f64().unwrap() - (-5.0)).abs() < 1e-9);
        assert!((params[7].as_f64().unwrap() - 30.0).abs() < 1e-9);
        assert!((params[8].as_f64().unwrap() - (-5.0)).abs() < 1e-9);
        assert!((params[9].as_f64().unwrap() - 20.0).abs() < 1e-9);
        assert!((params[10].as_f64().unwrap() - 7.0).abs() < 1e-9);

        // Even-length 10-param payload is rejected cleanly
        assert!(translate_geometry_json(
            "rev-cloud-leader",
            r#"{"params":[4.0,2.0,5.0,0.0,0.0,10.0,0.0,10.0,10.0,0.0]}"#,
            [1.0, 1.0],
        )
        .is_err());
    }

    #[test]
    fn translate_geometry_json_handles_open_rev_cloud_poly_and_v2_rev_cloud_leader_shapes() {
        // 2-point open rev-cloud-poly (len == 5, negative chordLen)
        let open_cloud = translate_geometry_json(
            "rev-cloud-poly",
            r#"{"params":[-6.0,10.0,20.0,40.0,50.0]}"#,
            [5.0, -3.0],
        )
        .expect("2-pt open rev-cloud-poly translation should succeed");
        let parsed_open: Value = serde_json::from_str(&open_cloud).unwrap();
        let p = parsed_open["params"].as_array().unwrap();
        assert_eq!(p.len(), 5);
        assert!((p[0].as_f64().unwrap() - (-6.0)).abs() < 1e-12);
        assert!((p[1].as_f64().unwrap() - 15.0).abs() < 1e-9);
        assert!((p[2].as_f64().unwrap() - 17.0).abs() < 1e-9);
        assert!((p[3].as_f64().unwrap() - 45.0).abs() < 1e-9);
        assert!((p[4].as_f64().unwrap() - 47.0).abs() < 1e-9);

        // V2 ellipse (shape_code=5, len=12): translate tb (4..8) + center (8,9), preserve radii (10,11)!
        let v2_ellipse = translate_geometry_json(
            "rev-cloud-leader",
            r#"{"params":[6.0,2.5,5.0,0.0,100.0,20.0,140.0,40.0,50.0,60.0,18.0,9.0]}"#,
            [10.0, -4.0],
        )
        .expect("v2 ellipse rev-cloud-leader translation should succeed");
        let pe: Value = serde_json::from_str(&v2_ellipse).unwrap();
        let ep = pe["params"].as_array().unwrap();
        assert!((ep[2].as_f64().unwrap() - 5.0).abs() < 1e-12);
        assert!((ep[4].as_f64().unwrap() - 110.0).abs() < 1e-9);
        assert!((ep[5].as_f64().unwrap() - 16.0).abs() < 1e-9);
        assert!((ep[6].as_f64().unwrap() - 150.0).abs() < 1e-9);
        assert!((ep[7].as_f64().unwrap() - 36.0).abs() < 1e-9);
        assert!((ep[8].as_f64().unwrap() - 60.0).abs() < 1e-9);
        assert!((ep[9].as_f64().unwrap() - 56.0).abs() < 1e-9);
        // Radii (10, 11) MUST NOT change!
        assert!((ep[10].as_f64().unwrap() - 18.0).abs() < 1e-12);
        assert!((ep[11].as_f64().unwrap() - 9.0).abs() < 1e-12);

        // V2 circle (shape_code=6, len=12): radii (10, 11) preserved
        let v2_circle = translate_geometry_json(
            "rev-cloud-leader",
            r#"{"params":[6.0,2.5,6.0,1.0,100.0,20.0,140.0,40.0,50.0,60.0,15.0,15.0]}"#,
            [-8.0, 12.0],
        )
        .expect("v2 circle rev-cloud-leader translation should succeed");
        let pc: Value = serde_json::from_str(&v2_circle).unwrap();
        let cp = pc["params"].as_array().unwrap();
        assert!((cp[8].as_f64().unwrap() - 42.0).abs() < 1e-9);
        assert!((cp[9].as_f64().unwrap() - 72.0).abs() < 1e-9);
        assert!((cp[10].as_f64().unwrap() - 15.0).abs() < 1e-12);
        assert!((cp[11].as_f64().unwrap() - 15.0).abs() < 1e-12);

        // V2 rect-cloud (shape_code=1, len=12): translates both corners (8,9) & (10,11)
        let v2_rect = translate_geometry_json(
            "rev-cloud-leader",
            r#"{"params":[6.0,2.5,1.0,0.0,100.0,20.0,140.0,40.0,10.0,10.0,50.0,40.0]}"#,
            [3.0, 7.0],
        )
        .expect("v2 rect-cloud rev-cloud-leader translation should succeed");
        let pr: Value = serde_json::from_str(&v2_rect).unwrap();
        let rp = pr["params"].as_array().unwrap();
        assert!((rp[8].as_f64().unwrap() - 13.0).abs() < 1e-9);
        assert!((rp[9].as_f64().unwrap() - 17.0).abs() < 1e-9);
        assert!((rp[10].as_f64().unwrap() - 53.0).abs() < 1e-9);
        assert!((rp[11].as_f64().unwrap() - 47.0).abs() < 1e-9);
    }

    #[test]
    fn paper_space_viewport0_anchor_falls_back_to_viewport_entities_and_curves() {
        let mut index: EntityIndex = HashMap::new();
        index.insert(
            (2, 0xABCD),
            vec![EntitySnapshot {
                handle: 0xABCD,
                viewport_id: 2,
                bbox_wcs: [20.0, 30.0, 40.0, 50.0],
                geom_hash32: 0x11223344,
                max_rte_abs: 50.0,
            }],
        );
        let mut curve_entities = HashSet::new();
        curve_entities.insert((2, 0xABCD));

        assert!(is_curve_entity_for_anchor(&curve_entities, 0, 0xABCD));
        // Exact same bbox shifted by (+10, +5) -> Moved (NOT MissingEntity!)
        let diag = classify_annotation_drift_inner(
            "entity",
            0xABCD,
            0,
            0x11223344,
            Some([10.0, 25.0, 30.0, 45.0]),
            50.0,
            &index,
            "rev-2",
            true,
        );
        assert_eq!(diag.state, DriftState::Moved);
        let delta = diag.suggested_delta_wcs.expect("suggested delta");
        assert!((delta[0] - 10.0).abs() < 1e-6);
        assert!((delta[1] - 5.0).abs() < 1e-6);
    }
}
