//! RESTful asynchronous standalone conversion pipeline (`/openapi/v1/conversions*`).
//!
//! - `POST /openapi/v1/conversions`: accepts multipart CAD source + optional companion rasters,
//!   synchronously pre-validates `notifyUrl` against the 3-tier SSRF policy BEFORE writing any
//!   slices to disk (`400 ssrf_blocked`, `0` orphan slices), queues async vectorization via the
//!   single-source standalone `.xcf` muxer, and returns `202 Accepted`.
//! - `GET /openapi/v1/conversions/{job_id}`: returns real-time job status and artifact manifest.
//! - `GET /openapi/v1/conversions/{job_id}/artifacts/{artifact_id}`: streams generated `.xcf`
//!   artifacts with `HTTP Range` (`206 Partial Content`), `ETag` (`304 Not Modified`), CORS,
//!   anonymous access in `open` mode, and Bearer header or time-bounded HMAC query signature
//!   (`?exp=<unixSecs>&sig=<hex>`) in `bearer` mode.

use crate::auth::{
    authorize_request_identity, sign_artifact_download, verify_artifact_download_sig, AuthError,
    AuthMode, SessionIdentity,
};
use crate::converter::ParsedDrawing;
use crate::raster::{
    has_supported_raster_magic, is_supported_raster_extension, normalize_raster_upload,
    NormalizedRaster, MAX_COMPANION_IMAGES, MAX_COMPANION_IMAGE_BYTES,
};
use crate::scheduler::TaskKey;
use crate::ssrf::{self, SsrfError};
use crate::{map_multipart_error, now_epoch_ms, ApiError, AppState};
use axum::{
    body::Body,
    extract::{Extension, Multipart, Path as AxumPath, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;
use tempfile::NamedTempFile;
use uuid::Uuid;
use xcad_core::{
    parse_progressive_archive_directory, read_str, XcfInlineRaster, XcfMode, XcfScene,
    LAYOUT_FLAG_ACTIVE, RASTER_MIME_BMP, RASTER_MIME_GIF, RASTER_MIME_JPEG, RASTER_MIME_PNG,
    SUBFRAME_KIND_LOD0, SUBFRAME_KIND_SEARCH_INDEX, SUBFRAME_KIND_TILE,
};
use xcad_dwg_sandbox::CadDocument;
use xcad_storage::{
    ConversionArtifactRecord, ConversionJobDetail, ConversionJobRecord, NewConversionArtifactInput,
    NewConversionJobInput, VolumeKind, CURRENT_XCF_ENCODER_VERSION,
};
use xcad_vectorizer::{
    canonical_layout_global_name, collect_embedded_inline_rasters, vectorize_standalone_layout_xcf,
    StandaloneXcfOptions, VectorizeOptions,
};

/// Maximum permitted `extData` UTF-8 payload length (`64 KiB`).
const MAX_EXT_DATA_BYTES: usize = 64 * 1024;
/// Validity window for HMAC-signed artifact download URLs emitted in `bearer` mode (`24 hours`).
const SIGNED_ARTIFACT_URL_TTL_SECS: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversionArtifactDto {
    pub artifact_id: String,
    pub layout_index: i64,
    pub layout_nick_name: String,
    pub layout_global_name: String,
    pub layout_handle_hex: String,
    pub is_paper: bool,
    pub xcf_mode: String,
    pub encoder_version: i64,
    pub prim_count: u32,
    pub tile_count: u32,
    pub inline_raster_count: u32,
    pub search_run_count: u32,
    pub byte_len: u64,
    pub etag: String,
    pub xcf_url: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversionLayoutSummaryDto {
    pub layout_index: i64,
    pub layout_nick_name: String,
    pub layout_global_name: String,
    pub layout_handle_hex: String,
    pub is_paper: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversionJobDto {
    pub job_id: String,
    pub status: String,
    pub scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_layout: Option<String>,
    pub include_search: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext_data: Option<String>,
    pub source_filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub created_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<i64>,
    pub layouts: Vec<ConversionLayoutSummaryDto>,
    pub artifacts: Vec<ConversionArtifactDto>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ArtifactDownloadQuery {
    pub exp: Option<u64>,
    pub sig: Option<String>,
}

fn build_artifact_xcf_url(state: &AppState, job_id: &str, artifact_id: &str) -> String {
    let base = format!("/openapi/v1/conversions/{job_id}/artifacts/{artifact_id}");
    match state.auth_mode {
        AuthMode::Open => base,
        AuthMode::Bearer { ref secret } => {
            let exp = state
                .current_unix_secs()
                .saturating_add(SIGNED_ARTIFACT_URL_TTL_SECS);
            match sign_artifact_download(secret, job_id, artifact_id, exp) {
                Ok(sig) => format!("{base}?exp={exp}&sig={sig}"),
                Err(_) => base,
            }
        }
    }
}

fn artifact_record_to_dto(
    state: &AppState,
    rec: ConversionArtifactRecord,
) -> ConversionArtifactDto {
    let xcf_url = build_artifact_xcf_url(state, &rec.job_id, &rec.artifact_id);
    ConversionArtifactDto {
        artifact_id: rec.artifact_id,
        layout_index: rec.layout_index,
        layout_nick_name: rec.layout_nick_name,
        layout_global_name: rec.layout_global_name,
        layout_handle_hex: rec.layout_handle_hex,
        is_paper: rec.is_paper,
        xcf_mode: rec.xcf_mode,
        encoder_version: rec.encoder_version,
        prim_count: rec.prim_count,
        tile_count: rec.tile_count,
        inline_raster_count: rec.inline_raster_count,
        search_run_count: rec.search_run_count,
        byte_len: rec.byte_len,
        etag: rec.etag,
        xcf_url,
    }
}

fn job_detail_to_dto(state: &AppState, detail: ConversionJobDetail) -> ConversionJobDto {
    let ConversionJobDetail { job, artifacts } = detail;
    let layouts: Vec<ConversionLayoutSummaryDto> = artifacts
        .iter()
        .map(|a| ConversionLayoutSummaryDto {
            layout_index: a.layout_index,
            layout_nick_name: a.layout_nick_name.clone(),
            layout_global_name: a.layout_global_name.clone(),
            layout_handle_hex: a.layout_handle_hex.clone(),
            is_paper: a.is_paper,
        })
        .collect();
    let artifact_dtos: Vec<ConversionArtifactDto> = artifacts
        .into_iter()
        .map(|a| artifact_record_to_dto(state, a))
        .collect();
    job_record_to_dto(job, layouts, artifact_dtos)
}

fn job_record_to_dto(
    job: ConversionJobRecord,
    layouts: Vec<ConversionLayoutSummaryDto>,
    artifacts: Vec<ConversionArtifactDto>,
) -> ConversionJobDto {
    let source_format = if job.source_format.is_empty() {
        None
    } else {
        Some(job.source_format)
    };
    ConversionJobDto {
        job_id: job.job_id,
        status: job.status,
        scope: job.scope,
        requested_layout: job.requested_layout,
        include_search: job.include_search,
        ext_data: job.ext_data,
        source_filename: job.source_filename,
        source_format,
        error_message: job.error_message,
        created_at_ms: job.created_at_ms,
        started_at_ms: job.started_at_ms,
        finished_at_ms: job.finished_at_ms,
        layouts,
        artifacts,
    }
}

fn parse_bool_field(raw: &str, field_name: &str) -> Result<bool, ApiError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        other => Err(ApiError::bad_request(format!(
            "invalid boolean '{other}' for '{field_name}'"
        ))),
    }
}

fn mime_type_to_xcf_kind(mime: &str) -> u8 {
    match mime {
        "image/png" => RASTER_MIME_PNG,
        "image/jpeg" => RASTER_MIME_JPEG,
        "image/bmp" => RASTER_MIME_BMP,
        "image/gif" => RASTER_MIME_GIF,
        _ => RASTER_MIME_PNG,
    }
}

fn xcf_mode_label(mode: XcfMode) -> &'static str {
    match mode {
        XcfMode::Compact => "compact",
        XcfMode::ProgressiveArchive => "progressive-archive",
        XcfMode::ProgressiveLod0 => "progressive-lod0",
        XcfMode::ProgressiveTile => "progressive-tile",
        XcfMode::SearchIndex => "search-index",
    }
}

/// Extracts `(job_id, artifact_id)` from `/openapi/v1/conversions/{job_id}/artifacts/{artifact_id}`.
#[must_use]
pub(crate) fn parse_conversion_artifact_download_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix("/openapi/v1/conversions/")?;
    let mut parts = rest.split('/');
    let job_id = parts.next()?;
    let lit = parts.next()?;
    let artifact_id = parts.next()?;
    if parts.next().is_none() && !job_id.is_empty() && lit == "artifacts" && !artifact_id.is_empty()
    {
        Some((job_id, artifact_id))
    } else {
        None
    }
}

/// Checks if a request path matches `GET`/`HEAD` `/openapi/v1/conversions/{job_id}/artifacts/{artifact_id}`
/// so `auth_middleware` lets the artifact handler verify either Bearer header or `?exp=&sig=`.
#[must_use]
pub(crate) fn is_conversion_artifact_download_path(path: &str) -> bool {
    parse_conversion_artifact_download_path(path).is_some()
}

/// `POST /openapi/v1/conversions`
///
/// Accepts `multipart/form-data` with:
/// - `file` or `fileStream`: CAD drawing file (`.dwg` / `.dxf` / `.dws` / `.dwt` / `.xcf`)
/// - optional companion raster image parts (`images`, `image`, `companionImages`, or raster filename)
/// - `scope`: `"single"` (default) or `"all"`
/// - `layout`: optional layout nickname, global name, or 0-based index (used when `scope="single"`)
/// - `includeSearch`: `"true"` (default) or `"false"`
/// - `notifyUrl`: optional HTTP/HTTPS webhook URL (pre-validated synchronously against SSRF policy)
/// - `extData`: optional arbitrary string echoed verbatim in status & webhook payloads
pub(crate) async fn create_conversion_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<ConversionJobDto>), ApiError> {
    if identity.doc_scope.is_some() {
        return Err(AuthError::ForbiddenScope.into());
    }
    if !identity.can_upload_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }

    let mut source_tmp: Option<NamedTempFile> = None;
    let mut source_filename: Option<String> = None;
    let mut companion_rasters: Vec<NormalizedRaster> = Vec::new();
    let mut scope = "single".to_string();
    let mut requested_layout: Option<String> = None;
    let mut include_search = true;
    let mut notify_url: Option<String> = None;
    let mut ext_data: Option<String> = None;

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| map_multipart_error(e, "failed reading multipart conversion field"))?
    {
        let field_name = field.name().unwrap_or_default().to_string();
        let file_name_opt = field.file_name().map(ToOwned::to_owned);

        let is_primary_source = field_name == "file" || field_name == "fileStream";
        let is_companion_field = matches!(
            field_name.as_str(),
            "images" | "image" | "companionImages" | "rasters"
        ) || (!is_primary_source
            && file_name_opt
                .as_deref()
                .is_some_and(is_supported_raster_extension));

        if is_primary_source {
            if source_tmp.is_some() {
                return Err(ApiError::bad_request(
                    "multiple primary CAD files provided; expected a single 'file' or 'fileStream'",
                ));
            }
            let fname = file_name_opt
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "drawing.dwg".to_string());
            let mut tmp = NamedTempFile::new().map_err(|e| {
                ApiError::internal(format!("failed creating temp upload file: {e}"))
            })?;
            let mut written: u64 = 0;
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|e| map_multipart_error(e, "failed reading drawing upload chunk"))?
            {
                written = written
                    .checked_add(chunk.len() as u64)
                    .ok_or_else(|| ApiError::payload_too_large("upload size overflow"))?;
                if written > state.max_upload_bytes {
                    return Err(ApiError::payload_too_large(format!(
                        "uploaded drawing exceeds maximum allowed size ({} bytes)",
                        state.max_upload_bytes
                    )));
                }
                tmp.write_all(&chunk)
                    .map_err(|e| ApiError::internal(format!("failed writing temp upload: {e}")))?;
            }
            if written == 0 {
                return Err(ApiError::bad_request("uploaded drawing file is empty"));
            }
            tmp.flush()
                .map_err(|e| ApiError::internal(format!("failed flushing temp upload: {e}")))?;
            source_tmp = Some(tmp);
            source_filename = Some(fname);
        } else if is_companion_field {
            if companion_rasters.len() >= MAX_COMPANION_IMAGES {
                return Err(ApiError::bad_request(format!(
                    "too many companion images (maximum {MAX_COMPANION_IMAGES})"
                )));
            }
            let fname = file_name_opt
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("image_{}.png", companion_rasters.len()));
            let mut raw = Vec::new();
            let mut total: u64 = 0;
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|e| map_multipart_error(e, "failed reading companion raster chunk"))?
            {
                total = total
                    .checked_add(chunk.len() as u64)
                    .ok_or_else(|| ApiError::payload_too_large("companion image overflow"))?;
                if total > MAX_COMPANION_IMAGE_BYTES {
                    return Err(ApiError::payload_too_large(format!(
                        "companion image '{fname}' exceeds 32 MiB limit"
                    )));
                }
                raw.extend_from_slice(&chunk);
            }
            if !has_supported_raster_magic(&raw) {
                return Err(ApiError::bad_request(format!(
                    "companion image '{fname}' is not a supported PNG/JPEG/GIF/BMP file"
                )));
            }
            let norm = normalize_raster_upload(&fname, &raw).map_err(|e| match e {
                crate::raster::RasterError::BadRequest(m) => ApiError::bad_request(m),
                crate::raster::RasterError::PayloadTooLarge(m) => ApiError::payload_too_large(m),
            })?;
            companion_rasters.push(norm);
        } else {
            let text = field
                .text()
                .await
                .map_err(|e| map_multipart_error(e, "failed reading form field"))?;
            match field_name.as_str() {
                "scope" => {
                    let norm = text.trim().to_ascii_lowercase();
                    if norm != "single" && norm != "all" {
                        return Err(ApiError::bad_request(format!(
                            "invalid scope '{text}'; expected 'single' or 'all'"
                        )));
                    }
                    scope = norm;
                }
                "layout" => {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        requested_layout = Some(trimmed.to_string());
                    }
                }
                "includeSearch" | "include_search" => {
                    include_search = parse_bool_field(&text, "includeSearch")?;
                }
                "notifyUrl" | "notify_url" => {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        notify_url = Some(trimmed.to_string());
                    }
                }
                "extData" | "ext_data" => {
                    if text.len() > MAX_EXT_DATA_BYTES {
                        return Err(ApiError::bad_request(format!(
                            "extData exceeds maximum size ({MAX_EXT_DATA_BYTES} bytes)"
                        )));
                    }
                    ext_data = Some(text);
                }
                _ => {
                    // Ignore unknown optional form metadata keys cleanly.
                }
            }
        }
    }

    // 1. Pre-validate notifyUrl synchronously BEFORE persisting anything to PackStore or SQLite!
    // On SSRF violation, returns 400 { error: "ssrf_blocked" } with 0 orphan slices written.
    if let Some(ref url) = notify_url {
        ssrf::validate_notify_url(url, &state.ssrf_policy)
            .await
            .map_err(|err| match err {
                SsrfError::Blocked(m) | SsrfError::InvalidUrl(m) => ApiError::ssrf_blocked(m),
                SsrfError::DeliveryFailed(m) => ApiError::ssrf_blocked(m),
            })?;
    }

    let Some(tmp_file) = source_tmp else {
        return Err(ApiError::bad_request(
            "multipart request requires a 'file' or 'fileStream' CAD drawing part",
        ));
    };
    let source_filename = source_filename.unwrap_or_else(|| "drawing.dwg".to_string());

    // 2. Persist source file to PackStore (VolumeKind::Source) and queue job in SQLite.
    let job_id = Uuid::new_v4().to_string();
    let created_at_ms = now_epoch_ms();
    let pack = Arc::clone(&state.pack);
    let repo = Arc::clone(&state.repo);
    let job_id_db = job_id.clone();
    let scope_db = scope.clone();
    let requested_layout_db = requested_layout.clone();
    let notify_url_db = notify_url.clone();
    let ext_data_db = ext_data.clone();
    let filename_db = source_filename.clone();

    let (source_vol_seq, source_offset, source_stored_len) =
        tokio::task::spawn_blocking(move || -> Result<(u32, u64, u64), ApiError> {
            let slice_ref = pack
                .append_file_raw(VolumeKind::Source, tmp_file.path())
                .map_err(|e| {
                    ApiError::internal(format!("failed storing conversion source: {e}"))
                })?;
            repo.insert_conversion_job(&NewConversionJobInput {
                job_id: job_id_db,
                scope: scope_db,
                requested_layout: requested_layout_db,
                include_search,
                notify_url: notify_url_db,
                ext_data: ext_data_db,
                source_filename: filename_db,
                source_format: String::new(),
                source_vol_seq: slice_ref.vol_seq,
                source_offset: slice_ref.offset,
                source_stored_len: slice_ref.stored_len,
                created_at_ms,
            })
            .map_err(|e| ApiError::internal(format!("failed inserting conversion job: {e}")))?;
            Ok((slice_ref.vol_seq, slice_ref.offset, slice_ref.stored_len))
        })
        .await
        .map_err(|e| ApiError::internal(format!("conversion enqueue task join error: {e}")))??;

    // 3. Spawn async background worker bounded by ConversionScheduler concurrency.
    let state_bg = state.clone();
    let job_id_bg = job_id.clone();
    let scope_bg = scope.clone();
    let requested_layout_bg = requested_layout.clone();
    let notify_url_bg = notify_url.clone();
    let filename_bg = source_filename.clone();
    tokio::spawn(async move {
        run_conversion_job_async(
            state_bg,
            job_id_bg,
            filename_bg,
            source_vol_seq,
            source_offset,
            scope_bg,
            requested_layout_bg,
            include_search,
            companion_rasters,
            notify_url_bg,
        )
        .await;
    });

    let dto = ConversionJobDto {
        job_id,
        status: "queued".to_string(),
        scope,
        requested_layout,
        include_search,
        ext_data,
        source_filename,
        source_format: None,
        error_message: None,
        created_at_ms,
        started_at_ms: None,
        finished_at_ms: None,
        layouts: Vec::new(),
        artifacts: Vec::new(),
    };
    let _ = source_stored_len;
    Ok((StatusCode::ACCEPTED, Json(dto)))
}

#[allow(clippy::too_many_arguments)]
async fn run_conversion_job_async(
    state: AppState,
    job_id: String,
    source_filename: String,
    source_vol_seq: u32,
    source_offset: u64,
    scope: String,
    requested_layout: Option<String>,
    include_search: bool,
    companion_rasters: Vec<NormalizedRaster>,
    notify_url: Option<String>,
) {
    let token = state
        .scheduler
        .try_register_task(vec![TaskKey::Layout(format!("conv:{job_id}"))]);
    let permit = match token.as_ref() {
        Some(t) => state.scheduler.acquire_for_task(t).await.ok(),
        None => None,
    };

    let state_work = state.clone();
    let job_id_work = job_id.clone();
    let work_res = tokio::task::spawn_blocking(move || {
        execute_conversion_job_blocking(
            &state_work,
            &job_id_work,
            &source_filename,
            source_vol_seq,
            source_offset,
            &scope,
            requested_layout.as_deref(),
            include_search,
            &companion_rasters,
        )
    })
    .await;

    // Release scheduler permit and task registration BEFORE outbound webhook I/O so a slow/5s
    // webhook never starves queued conversions.
    drop(permit);
    if let Some(t) = token {
        t.finish();
    }

    if let Err(join_err) = work_res {
        let msg = format!("conversion worker panicked: {join_err}");
        let _ = state
            .repo
            .mark_conversion_job_failed(&job_id, &msg, now_epoch_ms());
        state
            .telemetry
            .record_bg_error("conversion_worker", &job_id, &msg);
    }

    // Deliver outbound webhook notification if notifyUrl was provided.
    if let Some(url) = notify_url {
        let repo_c = Arc::clone(&state.repo);
        let job_id_c = job_id.clone();
        if let Ok(Ok(Some(detail))) =
            tokio::task::spawn_blocking(move || repo_c.get_conversion_job(&job_id_c)).await
        {
            let dto = job_detail_to_dto(&state, detail);
            if let Ok(payload) = serde_json::to_vec(&dto) {
                if let Err(err) = ssrf::post_json_webhook(&url, &payload, &state.ssrf_policy).await
                {
                    state.telemetry.record_bg_error(
                        "conversion_webhook",
                        &job_id,
                        &err.to_string(),
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_conversion_job_blocking(
    state: &AppState,
    job_id: &str,
    source_filename: &str,
    source_vol_seq: u32,
    source_offset: u64,
    scope: &str,
    requested_layout: Option<&str>,
    include_search: bool,
    companion_rasters: &[NormalizedRaster],
) {
    let started_at_ms = now_epoch_ms();
    if let Err(e) = state
        .repo
        .mark_conversion_job_running(job_id, started_at_ms)
    {
        state
            .telemetry
            .record_bg_error("conversion_mark_running", job_id, &e.to_string());
        return;
    }

    let source_bytes =
        match state
            .pack
            .read_slice_decoded(VolumeKind::Source, source_vol_seq, source_offset)
        {
            Ok(b) => b,
            Err(e) => {
                let msg = format!("failed reading stored conversion source: {e}");
                let _ = state
                    .repo
                    .mark_conversion_job_failed(job_id, &msg, now_epoch_ms());
                return;
            }
        };

    let parsed = match state
        .converter
        .parse_source_bytes(source_filename, &source_bytes)
    {
        Ok(p) => p,
        Err(e) => {
            let msg = e.to_string();
            let _ = state
                .repo
                .mark_conversion_job_failed(job_id, &msg, now_epoch_ms());
            return;
        }
    };

    match parsed {
        ParsedDrawing::Cad(doc) => {
            let target_indices = match resolve_target_layout_indices(&doc, scope, requested_layout)
            {
                Ok(idxs) => idxs,
                Err(msg) => {
                    let _ = state
                        .repo
                        .mark_conversion_job_failed(job_id, &msg, now_epoch_ms());
                    return;
                }
            };

            let mut raster_hashes: HashMap<String, u64> = HashMap::new();
            let mut inline_rasters: Vec<XcfInlineRaster> = Vec::new();
            for nr in companion_rasters {
                raster_hashes.insert(nr.normalized_basename.clone(), nr.asset_hash64);
                inline_rasters.push(XcfInlineRaster {
                    asset_hash64: nr.asset_hash64,
                    mime_kind: mime_type_to_xcf_kind(nr.mime_type),
                    bytes: nr.stored_bytes.clone(),
                });
            }
            collect_embedded_inline_rasters(&doc, &mut raster_hashes, &mut inline_rasters);

            let opts = StandaloneXcfOptions {
                vectorize: VectorizeOptions {
                    progressive_threshold_prims: state.progressive_threshold_prims,
                    raster_hashes,
                },
                include_search,
                encoder_version: CURRENT_XCF_ENCODER_VERSION as u16,
                inline_rasters,
            };

            let mut persisted_artifacts = Vec::with_capacity(target_indices.len());
            for layout_idx in target_indices {
                let artifact = match vectorize_standalone_layout_xcf(&doc, layout_idx, &opts) {
                    Ok(a) => a,
                    Err(e) => {
                        let msg = format!("vectorizing layout {layout_idx} failed: {e}");
                        let _ = state
                            .repo
                            .mark_conversion_job_failed(job_id, &msg, now_epoch_ms());
                        return;
                    }
                };
                let slice_ref = match state
                    .pack
                    .append_raw(VolumeKind::Exports, &artifact.xcf_bytes)
                {
                    Ok(sr) => sr,
                    Err(e) => {
                        let msg = format!("storing artifact for layout {layout_idx} failed: {e}");
                        let _ = state
                            .repo
                            .mark_conversion_job_failed(job_id, &msg, now_epoch_ms());
                        return;
                    }
                };
                persisted_artifacts.push(NewConversionArtifactInput {
                    artifact_id: Uuid::new_v4().to_string(),
                    job_id: job_id.to_string(),
                    layout_index: layout_idx as i64,
                    layout_nick_name: artifact.layout_nick_name,
                    layout_global_name: artifact.layout_global_name,
                    layout_handle_hex: artifact.layout_handle_hex,
                    is_paper: artifact.is_paper,
                    xcf_mode: xcf_mode_label(artifact.xcf_mode).to_string(),
                    encoder_version: i64::from(artifact.encoder_version),
                    prim_count: artifact.prim_count,
                    tile_count: artifact.tile_count as u32,
                    inline_raster_count: artifact.inline_raster_count as u32,
                    search_run_count: artifact.search_run_count as u32,
                    byte_len: artifact.xcf_bytes.len() as u64,
                    etag: format!("{:016x}", artifact.etag_xxh3),
                    pack_vol_seq: slice_ref.vol_seq,
                    pack_offset: slice_ref.offset,
                    pack_stored_len: slice_ref.stored_len,
                    created_at_ms: now_epoch_ms(),
                });
            }

            if let Err(e) = state.repo.complete_conversion_job_succeeded(
                job_id,
                &doc.source_format,
                &persisted_artifacts,
                now_epoch_ms(),
            ) {
                let msg = format!("failed committing conversion artifacts: {e}");
                let _ = state
                    .repo
                    .mark_conversion_job_failed(job_id, &msg, now_epoch_ms());
            }
        }
        ParsedDrawing::PreConverted {
            source_format,
            layouts,
            ..
        } => {
            if !companion_rasters.is_empty() {
                let _ = state.repo.mark_conversion_job_failed(
                    job_id,
                    "companion raster uploads cannot be merged into pre-converted .xcf inputs",
                    now_epoch_ms(),
                );
                return;
            }
            let inspected: Vec<_> = layouts
                .into_iter()
                .enumerate()
                .map(|(idx, lay)| {
                    let meta = inspect_preconverted_xcf_metadata(
                        &lay.primary_xcf_raw_bytes,
                        &lay.name,
                        lay.is_paper,
                        lay.prim_count,
                    );
                    (idx, lay.primary_xcf_raw_bytes, meta)
                })
                .collect();

            let selected: Vec<_> = if scope == "all" {
                inspected
            } else if let Some(req) = requested_layout {
                let trimmed = req.trim();
                let found: Vec<_> = inspected
                    .into_iter()
                    .filter(|(idx, _, m)| {
                        m.layout_nick_name.eq_ignore_ascii_case(trimmed)
                            || m.layout_global_name.eq_ignore_ascii_case(trimmed)
                            || trimmed.parse::<usize>().ok() == Some(*idx)
                    })
                    .collect();
                if found.is_empty() {
                    let _ = state.repo.mark_conversion_job_failed(
                        job_id,
                        &format!("requested layout '{trimmed}' not found in pre-converted .xcf"),
                        now_epoch_ms(),
                    );
                    return;
                }
                found.into_iter().take(1).collect()
            } else {
                inspected.into_iter().take(1).collect()
            };

            if !include_search && selected.iter().any(|(_, _, m)| m.search_run_count > 0) {
                let _ = state.repo.mark_conversion_job_failed(
                    job_id,
                    "includeSearch=false is not supported for pre-converted .xcf inputs that already contain embedded search runs",
                    now_epoch_ms(),
                );
                return;
            }

            let mut persisted_artifacts = Vec::with_capacity(selected.len());
            for (idx, bytes, meta) in selected {
                let slice_ref = match state.pack.append_raw(VolumeKind::Exports, &bytes) {
                    Ok(sr) => sr,
                    Err(e) => {
                        let msg = format!("storing preconverted artifact failed: {e}");
                        let _ = state
                            .repo
                            .mark_conversion_job_failed(job_id, &msg, now_epoch_ms());
                        return;
                    }
                };
                let etag = format!("{:016x}", xxhash_rust::xxh3::xxh3_64(&bytes));
                persisted_artifacts.push(NewConversionArtifactInput {
                    artifact_id: Uuid::new_v4().to_string(),
                    job_id: job_id.to_string(),
                    layout_index: idx as i64,
                    layout_nick_name: meta.layout_nick_name,
                    layout_global_name: meta.layout_global_name,
                    layout_handle_hex: meta.layout_handle_hex,
                    is_paper: meta.is_paper,
                    xcf_mode: meta.xcf_mode,
                    encoder_version: meta.encoder_version,
                    prim_count: meta.prim_count,
                    tile_count: meta.tile_count,
                    inline_raster_count: meta.inline_raster_count,
                    search_run_count: meta.search_run_count,
                    byte_len: bytes.len() as u64,
                    etag,
                    pack_vol_seq: slice_ref.vol_seq,
                    pack_offset: slice_ref.offset,
                    pack_stored_len: slice_ref.stored_len,
                    created_at_ms: now_epoch_ms(),
                });
            }
            if let Err(e) = state.repo.complete_conversion_job_succeeded(
                job_id,
                &source_format,
                &persisted_artifacts,
                now_epoch_ms(),
            ) {
                let msg = format!("failed committing preconverted artifacts: {e}");
                let _ = state
                    .repo
                    .mark_conversion_job_failed(job_id, &msg, now_epoch_ms());
            }
        }
    }
}

struct PreConvertedXcfMeta {
    layout_nick_name: String,
    layout_global_name: String,
    layout_handle_hex: String,
    is_paper: bool,
    xcf_mode: String,
    encoder_version: i64,
    prim_count: u32,
    tile_count: u32,
    inline_raster_count: u32,
    search_run_count: u32,
}

fn inspect_preconverted_xcf_metadata(
    bytes: &[u8],
    fallback_name: &str,
    fallback_is_paper: bool,
    fallback_prim_count: u32,
) -> PreConvertedXcfMeta {
    let default_global = if fallback_is_paper {
        "*Paper_Space".to_string()
    } else {
        "*Model_Space".to_string()
    };

    if let Ok((_, entries)) = parse_progressive_archive_directory(bytes) {
        let tile_count = entries
            .iter()
            .filter(|e| e.subframe_kind == SUBFRAME_KIND_TILE)
            .count() as u32;
        let search_run_count = entries
            .iter()
            .find(|e| e.subframe_kind == SUBFRAME_KIND_SEARCH_INDEX)
            .and_then(|e| {
                let slice = bytes
                    .get(e.file_offset as usize..(e.file_offset as usize + e.byte_len as usize))?;
                XcfScene::decode(slice)
                    .ok()
                    .map(|(_, s)| s.search_runs.len() as u32)
            })
            .unwrap_or(0);
        if let Some(lod0_e) = entries
            .iter()
            .find(|e| e.subframe_kind == SUBFRAME_KIND_LOD0)
        {
            if let Some(slice) = bytes.get(
                lod0_e.file_offset as usize
                    ..(lod0_e.file_offset as usize + lod0_e.byte_len as usize),
            ) {
                if let Ok((_, scene, _, extras)) = XcfScene::decode_with_extras(slice) {
                    let (nick, global, handle_hex, is_paper, prim_count) =
                        extract_active_layout_meta(
                            &scene,
                            &extras.layout_meta,
                            fallback_name,
                            fallback_is_paper,
                            fallback_prim_count,
                        );
                    let enc_ver = match scene.head.encoder_version() {
                        0 => CURRENT_XCF_ENCODER_VERSION,
                        v => i64::from(v),
                    };
                    return PreConvertedXcfMeta {
                        layout_nick_name: nick,
                        layout_global_name: global,
                        layout_handle_hex: handle_hex,
                        is_paper,
                        xcf_mode: xcf_mode_label(XcfMode::ProgressiveArchive).to_string(),
                        encoder_version: enc_ver,
                        prim_count,
                        tile_count,
                        inline_raster_count: extras.inline_rasters.len() as u32,
                        search_run_count,
                    };
                }
            }
        }
        return PreConvertedXcfMeta {
            layout_nick_name: fallback_name.to_string(),
            layout_global_name: default_global,
            layout_handle_hex: "0".to_string(),
            is_paper: fallback_is_paper,
            xcf_mode: xcf_mode_label(XcfMode::ProgressiveArchive).to_string(),
            encoder_version: CURRENT_XCF_ENCODER_VERSION,
            prim_count: fallback_prim_count,
            tile_count,
            inline_raster_count: 0,
            search_run_count,
        };
    }

    if let Ok((hdr, scene, _, extras)) = XcfScene::decode_with_extras(bytes) {
        let mode_str = hdr
            .mode()
            .map(xcf_mode_label)
            .unwrap_or("compact")
            .to_string();
        let (nick, global, handle_hex, is_paper, prim_count) = extract_active_layout_meta(
            &scene,
            &extras.layout_meta,
            fallback_name,
            fallback_is_paper,
            fallback_prim_count,
        );
        let enc_ver = match scene.head.encoder_version() {
            0 => CURRENT_XCF_ENCODER_VERSION,
            v => i64::from(v),
        };
        return PreConvertedXcfMeta {
            layout_nick_name: nick,
            layout_global_name: global,
            layout_handle_hex: handle_hex,
            is_paper,
            xcf_mode: mode_str,
            encoder_version: enc_ver,
            prim_count,
            tile_count: scene.tiles.len() as u32,
            inline_raster_count: extras.inline_rasters.len() as u32,
            search_run_count: scene.search_runs.len() as u32,
        };
    }

    PreConvertedXcfMeta {
        layout_nick_name: fallback_name.to_string(),
        layout_global_name: default_global,
        layout_handle_hex: "0".to_string(),
        is_paper: fallback_is_paper,
        xcf_mode: "compact".to_string(),
        encoder_version: CURRENT_XCF_ENCODER_VERSION,
        prim_count: fallback_prim_count,
        tile_count: 0,
        inline_raster_count: 0,
        search_run_count: 0,
    }
}

fn extract_active_layout_meta(
    scene: &XcfScene,
    layout_meta: &[xcad_core::XcfLayoutMetaRecord],
    fallback_name: &str,
    fallback_is_paper: bool,
    fallback_prim_count: u32,
) -> (String, String, String, bool, u32) {
    let active_idx = scene
        .layouts
        .iter()
        .position(|l| (l.flags & LAYOUT_FLAG_ACTIVE) != 0)
        .unwrap_or(0);
    let Some(entry) = scene.layouts.get(active_idx) else {
        let default_global = if fallback_is_paper {
            "*Paper_Space".to_string()
        } else {
            "*Model_Space".to_string()
        };
        return (
            fallback_name.to_string(),
            default_global,
            "0".to_string(),
            fallback_is_paper,
            fallback_prim_count,
        );
    };
    let nick = read_str(&scene.strings, entry.name_off, entry.name_len)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|_| fallback_name.to_string());
    let is_paper = entry.is_paper != 0;
    let default_global = if is_paper {
        "*Paper_Space".to_string()
    } else {
        "*Model_Space".to_string()
    };
    let (global, handle_hex) = match layout_meta.get(active_idx) {
        Some(m) => {
            let g = read_str(&scene.strings, m.global_name_off, m.global_name_len)
                .map(ToOwned::to_owned)
                .unwrap_or(default_global);
            (g, format!("{:X}", m.layout_handle))
        }
        None => (default_global, "0".to_string()),
    };
    let prim_count = if entry.prim_count > 0 {
        entry.prim_count
    } else {
        fallback_prim_count
    };
    (nick, global, handle_hex, is_paper, prim_count)
}

fn resolve_target_layout_indices(
    doc: &CadDocument,
    scope: &str,
    requested_layout: Option<&str>,
) -> Result<Vec<usize>, String> {
    if doc.layouts.is_empty() {
        return Ok(vec![0]);
    }
    if scope == "all" {
        return Ok((0..doc.layouts.len()).collect());
    }
    if let Some(req) = requested_layout {
        let trimmed = req.trim();
        for (idx, lay) in doc.layouts.iter().enumerate() {
            let global_name = canonical_layout_global_name(doc, idx);
            if lay.name.eq_ignore_ascii_case(trimmed) || global_name.eq_ignore_ascii_case(trimmed) {
                return Ok(vec![idx]);
            }
        }
        if let Ok(idx) = trimmed.parse::<usize>() {
            if idx < doc.layouts.len() {
                return Ok(vec![idx]);
            }
        }
        return Err(format!("requested layout '{trimmed}' not found in drawing"));
    }
    // Default single-layout selection: honor $TILEMODE (0 => active paper layout if present, else Model).
    if doc.header.tilemode == 0 {
        if let Some(paper_idx) = doc.layouts.iter().position(|l| l.is_paper) {
            return Ok(vec![paper_idx]);
        }
    }
    let model_idx = doc.layouts.iter().position(|l| !l.is_paper).unwrap_or(0);
    Ok(vec![model_idx])
}

/// `GET /openapi/v1/conversions/{job_id}`
pub(crate) async fn get_conversion_job_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(job_id): AxumPath<String>,
) -> Result<Json<ConversionJobDto>, ApiError> {
    if identity.doc_scope.is_some() {
        return Err(AuthError::ForbiddenScope.into());
    }
    if !(identity.can_read_drawing() || identity.can_upload_drawing()) {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let jid = job_id.clone();
    let detail = tokio::task::spawn_blocking(move || repo.get_conversion_job(&jid))
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
        .map_err(|e| ApiError::internal(format!("failed loading conversion job: {e}")))?;

    let Some(detail) = detail else {
        return Err(ApiError::not_found(format!(
            "conversion job '{job_id}' not found"
        )));
    };
    Ok(Json(job_detail_to_dto(&state, detail)))
}

/// Parses a single HTTP `Range: bytes=...` header into inclusive `(start, end)` byte positions.
fn parse_single_byte_range(raw: &str, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let trimmed = raw.trim();
    let spec = trimmed
        .strip_prefix("bytes=")
        .or_else(|| trimmed.strip_prefix("BYTES="))?;
    // Multi-range requests are rejected cleanly with 416.
    if spec.contains(',') {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();
    if start_s.is_empty() {
        // Suffix byte range: bytes=-N
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix);
        return Some((start, total_len - 1));
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        let parsed_end: u64 = end_s.parse().ok()?;
        if parsed_end < start {
            return None;
        }
        parsed_end.min(total_len - 1)
    };
    Some((start, end))
}

fn etag_matches_if_none_match(headers: &HeaderMap, quoted_etag: &str) -> bool {
    let Some(val) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    val.split(',').any(|tok| {
        let t = tok.trim();
        t == "*" || t == quoted_etag || t.strip_prefix("W/") == Some(quoted_etag)
    })
}

/// `GET /openapi/v1/conversions/{job_id}/artifacts/{artifact_id}`
///
/// Supports `open` anonymous download, `bearer` Authorization header OR time-bounded HMAC query
/// signature (`?exp=<unixSecs>&sig=<hex>`), `ETag` (`304 Not Modified`), CORS, and
/// `Range: bytes=start-end` (`206 Partial Content` + `Accept-Ranges: bytes` + `Content-Range`).
pub(crate) async fn download_conversion_artifact_handler(
    State(state): State<AppState>,
    AxumPath((job_id, artifact_id)): AxumPath<(String, String)>,
    Query(query): Query<ArtifactDownloadQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    // Dual-path auth in bearer mode: Bearer header OR ?exp=&sig= HMAC query signature.
    if let AuthMode::Bearer { ref secret } = state.auth_mode {
        let now_secs = state.current_unix_secs();
        if let (Some(exp), Some(sig)) = (query.exp, query.sig.as_deref()) {
            if let Err(err) =
                verify_artifact_download_sig(secret, &job_id, &artifact_id, exp, sig, now_secs)
            {
                return Ok(err.into_response());
            }
        } else {
            let identity = match authorize_request_identity(
                &state.auth_mode,
                &headers,
                state.watermark_force,
                now_secs,
            ) {
                Ok(id) => id,
                Err(err) => return Ok(err.into_response()),
            };
            if identity.doc_scope.is_some() {
                return Ok(AuthError::ForbiddenScope.into_response());
            }
            if !(identity.can_read_drawing() || identity.can_upload_drawing()) {
                return Ok(AuthError::ForbiddenCapability.into_response());
            }
        }
    }

    let repo = Arc::clone(&state.repo);
    let jid = job_id.clone();
    let aid = artifact_id.clone();
    let artifact = tokio::task::spawn_blocking(move || repo.get_conversion_artifact(&jid, &aid))
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
        .map_err(|e| ApiError::internal(format!("failed loading conversion artifact: {e}")))?;

    let Some(art) = artifact else {
        return Err(ApiError::not_found(format!(
            "conversion artifact '{artifact_id}' not found for job '{job_id}'"
        )));
    };

    let quoted_etag = format!("\"xcf-{}\"", art.etag);
    if etag_matches_if_none_match(&headers, &quoted_etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(v) = HeaderValue::from_str(&quoted_etag) {
            resp.headers_mut().insert(header::ETAG, v);
        }
        resp.headers_mut()
            .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        return Ok(resp);
    }

    let total_len = art.byte_len;
    if let Some(range_raw) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        let Some((start, end)) = parse_single_byte_range(range_raw, total_len) else {
            let mut resp = ApiError::range_not_satisfiable(format!(
                "invalid or unsatisfiable byte range '{range_raw}' for artifact of length {total_len}"
            ))
            .into_response();
            if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total_len}")) {
                resp.headers_mut().insert(header::CONTENT_RANGE, cr);
            }
            resp.headers_mut()
                .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            return Ok(resp);
        };
        let slice_len = usize::try_from(end - start + 1)
            .map_err(|_| ApiError::range_not_satisfiable("requested byte range too large"))?;
        let pack = Arc::clone(&state.pack);
        let vol_seq = art.pack_vol_seq;
        let offset = art.pack_offset;
        let (_, chunk_bytes) = tokio::task::spawn_blocking(move || {
            pack.read_slice_raw_range(VolumeKind::Exports, vol_seq, offset, start, slice_len)
        })
        .await
        .map_err(|e| ApiError::internal(format!("pack range task join error: {e}")))?
        .map_err(|e| ApiError::internal(format!("failed reading artifact byte range: {e}")))?;

        let mut resp = Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::ACCEPT_RANGES, "bytes")
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{total_len}"),
            )
            .header(header::CONTENT_LENGTH, chunk_bytes.len().to_string())
            .header(header::ETAG, &quoted_etag)
            .header(header::CACHE_CONTROL, "private, max-age=3600")
            .body(Body::from(chunk_bytes))
            .map_err(|e| ApiError::internal(format!("failed building 206 response: {e}")))?;
        let _ = &mut resp;
        return Ok(resp);
    }

    let pack = Arc::clone(&state.pack);
    let vol_seq = art.pack_vol_seq;
    let offset = art.pack_offset;
    let bytes = tokio::task::spawn_blocking(move || {
        pack.read_slice_decoded(VolumeKind::Exports, vol_seq, offset)
    })
    .await
    .map_err(|e| ApiError::internal(format!("pack read task join error: {e}")))?
    .map_err(|e| ApiError::internal(format!("failed reading conversion artifact: {e}")))?;

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .header(header::ETAG, &quoted_etag)
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .body(Body::from(bytes))
        .map_err(|e| ApiError::internal(format!("failed building artifact response: {e}")))
}
