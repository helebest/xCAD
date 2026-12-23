use crate::auth::{AuthError, SessionIdentity};
use crate::drift::{
    evaluate_annotation_drift_for_layout, evaluate_annotation_drift_for_layout_versioned,
    load_layout_origin_and_encoder_version, load_target_layout_entity_index,
    translate_geometry_json, DriftDiagnostic, DriftState, TargetLayoutIndex,
};
use crate::{if_none_match_matches, now_epoch_ms, ApiError, AppState};
use axum::{
    body::Body,
    extract::{Extension, FromRequest, Path as AxumPath, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use image::{GenericImageView, ImageFormat, ImageReader, Limits};
use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::io::Cursor;
use std::sync::Arc;
use uuid::Uuid;
use xcad_storage::{
    format_u64_hex, normalize_layout_name, parse_u64_hex, AnnotationFieldRevs,
    AnnotationMutationOutcome, AnnotationPatchInput, AnnotationRecord, AnnotationReplyRecord,
    BookmarkRecord, NewAnnotationInput, NewAnnotationReplyInput, NewBookmarkInput,
    ReplyMutationOutcome, ReviewSnapshotRecord, StorageError, VolumeKind, ANNOTATION_KINDS,
};
use xxhash_rust::xxh3::xxh3_64;

const MAX_JSON_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;
const MAX_SNAPSHOT_DIM: u32 = 4_096;
const MAX_SNAPSHOT_ALLOC: u64 = 64 * 1024 * 1024;

fn is_json_content_type(headers: &HeaderMap) -> bool {
    let Some(raw) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let mime = raw.split(';').next().unwrap_or("").trim();
    mime.eq_ignore_ascii_case("application/json")
        || (mime.len() > "application/+json".len()
            && mime[..12].eq_ignore_ascii_case("application/")
            && mime[mime.len() - 5..].eq_ignore_ascii_case("+json"))
}

fn is_body_length_limit_error(err: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = cur {
        let msg = e.to_string().to_ascii_lowercase();
        if msg.contains("length limit exceeded") || msg.contains("body length limit") {
            return true;
        }
        cur = e.source();
    }
    false
}

/// Bounded JSON extractor that enforces `Content-Type: application/json` (`415`), enforces
/// `MAX_JSON_BODY_BYTES` (`413`) before buffering the router's 256 MiB multipart limit, and maps
/// syntax/schema errors to structured `400 Bad Request` `ApiError`.
pub(crate) struct AppJson<T>(pub T);

impl<S, T> FromRequest<S> for AppJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, _state: &S) -> Result<Self, Self::Rejection> {
        if !is_json_content_type(req.headers()) {
            return Err(ApiError::unsupported_media_type(
                "Content-Type must be application/json",
            ));
        }
        let bytes = axum::body::to_bytes(req.into_body(), MAX_JSON_BODY_BYTES + 1)
            .await
            .map_err(|err| {
                if is_body_length_limit_error(&err) {
                    ApiError::payload_too_large("JSON request body exceeds 4 MiB limit")
                } else {
                    ApiError::bad_request(format!("failed reading JSON request body: {err}"))
                }
            })?;
        if bytes.len() > MAX_JSON_BODY_BYTES {
            return Err(ApiError::payload_too_large(
                "JSON request body exceeds 4 MiB limit",
            ));
        }
        let parsed = serde_json::from_slice::<T>(&bytes)
            .map_err(|e| ApiError::bad_request(format!("invalid JSON request body: {e}")))?;
        Ok(Self(parsed))
    }
}

// --- DTOs ---

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkDto {
    pub bookmark_id: String,
    pub doc_id: String,
    pub layout_name: String,
    pub title: String,
    pub bbox_wcs: [f64; 4],
    pub author_name: String,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotUploadDto {
    pub snapshot_hash_hex: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub url: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationFieldRevsDto {
    pub geometry: i64,
    pub style: i64,
    pub content_text: i64,
    pub status: i64,
    pub severity: i64,
    pub assignee: i64,
    pub snapshot: i64,
}

impl From<AnnotationFieldRevs> for AnnotationFieldRevsDto {
    fn from(v: AnnotationFieldRevs) -> Self {
        Self {
            geometry: v.geometry,
            style: v.style,
            content_text: v.content_text,
            status: v.status,
            severity: v.severity,
            assignee: v.assignee,
            snapshot: v.snapshot,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationReplyDto {
    pub reply_id: String,
    pub annotation_id: String,
    pub author_sub: String,
    pub author_name: String,
    pub author_role: String,
    pub body: String,
    pub status_transition: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationAttachmentDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_hash_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationDto {
    pub annotation_id: String,
    pub doc_id: String,
    pub created_rev_id: String,
    pub anchored_rev_id: String,
    pub layout_name: String,
    pub kind: String,
    pub anchor_mode: String,
    pub entity_handle_hex: String,
    pub viewport_id: u8,
    pub entity_geom_hash32: u32,
    pub entity_bbox_wcs: Option<[f64; 4]>,
    pub anchor_wcs: [f64; 2],
    pub geometry: Value,
    pub style: Value,
    pub content_text: String,
    pub status: String,
    pub severity: String,
    pub assignee: String,
    pub author_sub: String,
    pub author_name: String,
    pub author_role: String,
    pub snapshot_hash_hex: Option<String>,
    pub snapshot_url: Option<String>,
    pub attachments: Vec<AnnotationAttachmentDto>,
    pub item_rev: i64,
    pub field_revs: AnnotationFieldRevsDto,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub replies: Vec<AnnotationReplyDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drift: Option<DriftDiagnostic>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyCreatedDto {
    pub annotation: AnnotationDto,
    pub reply: AnnotationReplyDto,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictResponseDto {
    pub error: &'static str,
    pub message: String,
    pub latest: AnnotationDto,
    pub conflicting_fields: Vec<String>,
    pub deleted: bool,
}

// --- Request Types ---

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutFilterQuery {
    pub layout_name: Option<String>,
    pub layout_id: Option<String>,
    pub target_rev_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBookmarkRequest {
    pub layout_name: String,
    pub title: String,
    pub bbox_wcs: [f64; 4],
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBookmarkRequest {
    pub title: Option<String>,
    pub bbox_wcs: Option<[f64; 4]>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAnnotationRequest {
    pub rev_id: Option<String>,
    pub layout_name: Option<String>,
    pub layout_id: Option<String>,
    pub kind: String,
    #[serde(default = "default_anchor_mode")]
    pub anchor_mode: String,
    #[serde(default)]
    pub entity_handle_hex: Option<String>,
    #[serde(default)]
    pub viewport_id: u8,
    #[serde(default)]
    pub entity_geom_hash32: u32,
    #[serde(default)]
    pub entity_bbox_wcs: Option<[f64; 4]>,
    pub anchor_wcs: [f64; 2],
    pub geometry: Value,
    #[serde(default = "default_style_json")]
    pub style: Value,
    #[serde(default)]
    pub content_text: String,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default = "default_severity")]
    pub severity: String,
    #[serde(default)]
    pub assignee: String,
    #[serde(default)]
    pub snapshot_hash_hex: Option<String>,
    #[serde(default)]
    pub attachments: Vec<AnnotationAttachmentDto>,
}

fn default_anchor_mode() -> String {
    "manual_wcs".to_string()
}

fn default_style_json() -> Value {
    json!({"color": "red", "lineWidth": 2})
}

fn default_status() -> String {
    "open".to_string()
}

fn default_severity() -> String {
    "minor".to_string()
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchAnnotationFields {
    pub geometry: Option<Value>,
    #[serde(alias = "anchorWcs")]
    pub anchor: Option<[f64; 2]>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub entity_bbox_wcs: Option<Option<[f64; 4]>>,
    pub style: Option<Value>,
    pub content_text: Option<String>,
    pub status: Option<String>,
    pub severity: Option<String>,
    pub assignee: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub snapshot_hash_hex: Option<Option<String>>,
    #[serde(default)]
    pub attachments: Option<Vec<AnnotationAttachmentDto>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchAnnotationRequest {
    pub base_rev: i64,
    pub patch: PatchAnnotationFields,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateReplyRequest {
    pub body: String,
    pub status_transition: Option<String>,
    #[serde(default)]
    pub base_rev: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReanchorAnnotationRequest {
    pub target_rev_id: String,
    pub base_rev: i64,
}

// --- Conversions ---

fn bookmark_record_to_dto(rec: BookmarkRecord) -> BookmarkDto {
    let bbox_wcs: [f64; 4] = serde_json::from_str(&rec.bbox_wcs_json).unwrap_or([0.0; 4]);
    BookmarkDto {
        bookmark_id: rec.bookmark_id,
        doc_id: rec.doc_id,
        layout_name: rec.layout_name,
        title: rec.title,
        bbox_wcs,
        author_name: rec.author_name,
        created_at_ms: rec.created_at_ms,
    }
}

pub(crate) fn reply_record_to_dto(rec: AnnotationReplyRecord) -> AnnotationReplyDto {
    AnnotationReplyDto {
        reply_id: rec.reply_id,
        annotation_id: rec.annotation_id,
        author_sub: rec.author_sub,
        author_name: rec.author_name,
        author_role: rec.author_role,
        body: rec.body,
        status_transition: rec.status_transition,
        created_at_ms: rec.created_at_ms,
    }
}

pub(crate) fn annotation_record_to_dto(
    rec: AnnotationRecord,
    replies: Vec<AnnotationReplyRecord>,
    drift: Option<DriftDiagnostic>,
) -> AnnotationDto {
    let entity_bbox_wcs = rec
        .entity_bbox_wcs_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<[f64; 4]>(s).ok());
    let anchor_wcs = serde_json::from_str::<[f64; 2]>(&rec.anchor_wcs_json).unwrap_or([0.0, 0.0]);
    let geometry = serde_json::from_str::<Value>(&rec.geometry_json).unwrap_or(Value::Null);
    let style = serde_json::from_str::<Value>(&rec.style_json).unwrap_or(Value::Null);
    let snapshot_hash_hex = rec.snapshot_hash64.map(format_u64_hex);
    let snapshot_url = snapshot_hash_hex
        .as_ref()
        .map(|h| format!("/api/v1/drawings/{}/snapshots/{h}", rec.doc_id));
    let mut attachments: Vec<AnnotationAttachmentDto> =
        serde_json::from_str(&rec.attachments_json).unwrap_or_default();
    for att in &mut attachments {
        if att.image_url.is_none() {
            if let Some(ref h) = att.snapshot_hash_hex {
                att.image_url = Some(format!("/api/v1/drawings/{}/snapshots/{h}", rec.doc_id));
            }
        }
    }
    AnnotationDto {
        annotation_id: rec.annotation_id,
        doc_id: rec.doc_id,
        created_rev_id: rec.created_rev_id,
        anchored_rev_id: rec.anchored_rev_id,
        layout_name: rec.layout_name,
        kind: rec.kind,
        anchor_mode: rec.anchor_mode,
        entity_handle_hex: format_u64_hex(rec.entity_handle),
        viewport_id: rec.viewport_id,
        entity_geom_hash32: rec.entity_geom_hash32,
        entity_bbox_wcs,
        anchor_wcs,
        geometry,
        style,
        content_text: rec.content_text,
        status: rec.status,
        severity: rec.severity,
        assignee: rec.assignee,
        author_sub: rec.author_sub,
        author_name: rec.author_name,
        author_role: rec.author_role,
        snapshot_hash_hex,
        snapshot_url,
        attachments,
        item_rev: rec.item_rev,
        field_revs: rec.field_revs.into(),
        created_at_ms: rec.created_at_ms,
        updated_at_ms: rec.updated_at_ms,
        replies: replies.into_iter().map(reply_record_to_dto).collect(),
        drift,
    }
}

fn validate_bbox_finite(bbox: &[f64; 4]) -> Result<(), ApiError> {
    if !bbox.iter().all(|v| v.is_finite()) || bbox[0] > bbox[2] || bbox[1] > bbox[3] {
        return Err(ApiError::bad_request(
            "bboxWcs must be a finite [minX, minY, maxX, maxY]",
        ));
    }
    Ok(())
}

fn validate_status(st: &str) -> Result<(), ApiError> {
    if matches!(st, "open" | "replied" | "resolved" | "closed" | "reopened") {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!("unsupported status '{st}'")))
    }
}

fn validate_severity(sev: &str) -> Result<(), ApiError> {
    if matches!(sev, "info" | "minor" | "major" | "critical") {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!(
            "unsupported severity '{sev}'"
        )))
    }
}

const MAX_ANNOTATION_ATTACHMENTS: usize = 32;
const MAX_ATTACHMENT_CAPTION_LEN: usize = 1024;
const MAX_ATTACHMENT_URL_LEN: usize = 2 * 1024 * 1024;

/// Validates and normalizes `attachments`, returning `(normalized_json, referenced_snapshot_hashes)`.
///
/// When an attachment carries `snapshotHashHex` alongside its canonical derived snapshot URL
/// (`/api/v1/drawings/{doc_id}/snapshots/{hex}` or `/openapi/v1/drawings/{doc_id}/snapshots/{hex}`),
/// `imageUrl` is canonicalized back to `None` so `GET -> PATCH` round-trips are 100% idempotent
/// and never trigger spurious `itemRev` / `field_revs.snapshot` bumps.
fn validate_and_normalize_attachments(
    doc_id: &str,
    attachments: &[AnnotationAttachmentDto],
) -> Result<(String, Vec<u64>), ApiError> {
    if attachments.len() > MAX_ANNOTATION_ATTACHMENTS {
        return Err(ApiError::bad_request(format!(
            "too many attachments (max {MAX_ANNOTATION_ATTACHMENTS})"
        )));
    }
    let mut normalized = Vec::with_capacity(attachments.len());
    let mut referenced_hashes = Vec::new();
    for att in attachments {
        let snap_hash = match att.snapshot_hash_hex.as_deref() {
            Some(raw) if !raw.trim().is_empty() => {
                let parsed = parse_u64_hex(raw)
                    .ok_or_else(|| ApiError::bad_request("invalid attachment snapshotHashHex"))?;
                referenced_hashes.push(parsed);
                Some(format_u64_hex(parsed))
            }
            _ => None,
        };
        let mut image_url = match att.image_url.as_deref() {
            Some(raw) if !raw.trim().is_empty() => {
                let trimmed = raw.trim();
                if trimmed.len() > MAX_ATTACHMENT_URL_LEN {
                    return Err(ApiError::bad_request(
                        "attachment imageUrl exceeds size cap",
                    ));
                }
                let lower = trimmed.to_ascii_lowercase();
                let allowed_scheme = lower.starts_with("https://")
                    || lower.starts_with("http://")
                    || lower.starts_with('/')
                    || lower.starts_with("data:image/");
                if !allowed_scheme {
                    return Err(ApiError::bad_request(
                        "attachment imageUrl must use https://, http://, relative /, or data:image/",
                    ));
                }
                Some(trimmed.to_string())
            }
            _ => None,
        };
        if let (Some(ref h), Some(ref url)) = (&snap_hash, &image_url) {
            let api_derived = format!("/api/v1/drawings/{doc_id}/snapshots/{h}");
            let openapi_derived = format!("/openapi/v1/drawings/{doc_id}/snapshots/{h}");
            if url.eq_ignore_ascii_case(&api_derived) || url.eq_ignore_ascii_case(&openapi_derived)
            {
                image_url = None;
            }
        }
        if snap_hash.is_none() && image_url.is_none() {
            return Err(ApiError::bad_request(
                "each attachment must provide snapshotHashHex or imageUrl",
            ));
        }
        let caption = match att.caption.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.len() > MAX_ATTACHMENT_CAPTION_LEN {
                    return Err(ApiError::bad_request(
                        "attachment caption exceeds 1024 bytes",
                    ));
                }
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            }
            None => None,
        };
        normalized.push(AnnotationAttachmentDto {
            snapshot_hash_hex: snap_hash,
            image_url,
            caption,
        });
    }
    let json_str = serde_json::to_string(&normalized)
        .map_err(|e| ApiError::bad_request(format!("invalid attachments: {e}")))?;
    Ok((json_str, referenced_hashes))
}

fn map_storage_err(err: StorageError, context: &str) -> ApiError {
    match err {
        StorageError::InvalidInput(msg) => ApiError::bad_request(msg),
        other => ApiError::internal(format!("{context}: {other}")),
    }
}

// --- Bookmark Handlers ---

pub(crate) async fn list_bookmarks_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    Query(q): Query<LayoutFilterQuery>,
) -> Result<Json<Vec<BookmarkDto>>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let list = tokio::task::spawn_blocking(move || -> Result<Vec<BookmarkRecord>, ApiError> {
        let resolved_name = if let Some(ref lid) = q.layout_id {
            let lay = repo
                .get_layout_for_document(&doc_c, lid)
                .map_err(|e| map_storage_err(e, "failed resolving layoutId"))?
                .ok_or_else(|| {
                    ApiError::not_found(format!("layout '{lid}' for drawing '{doc_c}' not found"))
                })?;
            Some(lay.name)
        } else {
            q.layout_name
        };
        repo.list_bookmarks(&doc_c, resolved_name.as_deref())
            .map_err(|e| map_storage_err(e, "failed listing bookmarks"))
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))??;

    Ok(Json(list.into_iter().map(bookmark_record_to_dto).collect()))
}

pub(crate) async fn create_bookmark_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    AppJson(body): AppJson<CreateBookmarkRequest>,
) -> Result<(StatusCode, Json<BookmarkDto>), ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_manage_bookmarks() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let title = body.title.trim().to_string();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(ApiError::bad_request(
            "bookmark title must be 1..=120 characters",
        ));
    }
    if normalize_layout_name(&body.layout_name).is_empty() {
        return Err(ApiError::bad_request("layoutName must not be empty"));
    }
    validate_bbox_finite(&body.bbox_wcs)?;
    let bbox_wcs_json = serde_json::to_string(&body.bbox_wcs)
        .map_err(|e| ApiError::bad_request(format!("invalid bboxWcs: {e}")))?;

    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let author_name = identity.display_name;
    let rec = tokio::task::spawn_blocking(move || -> Result<BookmarkRecord, ApiError> {
        if repo
            .get_document_detail(&doc_c)
            .map_err(|e| map_storage_err(e, "failed checking document"))?
            .is_none()
        {
            return Err(ApiError::not_found(format!("drawing '{doc_c}' not found")));
        }
        let input = NewBookmarkInput {
            bookmark_id: Uuid::new_v4().to_string(),
            doc_id: doc_c,
            layout_name: body.layout_name,
            title,
            bbox_wcs_json,
            author_name,
            created_at_ms: now_epoch_ms(),
        };
        repo.create_bookmark(&input)
            .map_err(|e| map_storage_err(e, "failed creating bookmark"))
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))??;

    Ok((StatusCode::CREATED, Json(bookmark_record_to_dto(rec))))
}

pub(crate) async fn patch_bookmark_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, bookmark_id)): AxumPath<(String, String)>,
    AppJson(body): AppJson<PatchBookmarkRequest>,
) -> Result<Json<BookmarkDto>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_manage_bookmarks() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let title = match body.title {
        Some(t) => {
            let trimmed = t.trim().to_string();
            if trimmed.is_empty() || trimmed.chars().count() > 120 {
                return Err(ApiError::bad_request(
                    "bookmark title must be 1..=120 characters",
                ));
            }
            Some(trimmed)
        }
        None => None,
    };
    let bbox_json = match body.bbox_wcs {
        Some(b) => {
            validate_bbox_finite(&b)?;
            Some(
                serde_json::to_string(&b)
                    .map_err(|e| ApiError::bad_request(format!("invalid bboxWcs: {e}")))?,
            )
        }
        None => None,
    };

    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let bm_c = bookmark_id.clone();
    let updated = tokio::task::spawn_blocking(move || {
        repo.update_bookmark(&doc_c, &bm_c, title.as_deref(), bbox_json.as_deref())
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
    .map_err(|e| map_storage_err(e, "failed updating bookmark"))?;

    let Some(rec) = updated else {
        return Err(ApiError::not_found(format!(
            "bookmark '{bookmark_id}' not found"
        )));
    };
    Ok(Json(bookmark_record_to_dto(rec)))
}

pub(crate) async fn delete_bookmark_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, bookmark_id)): AxumPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_manage_bookmarks() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let bm_c = bookmark_id.clone();
    let deleted = tokio::task::spawn_blocking(move || repo.delete_bookmark(&doc_c, &bm_c))
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
        .map_err(|e| map_storage_err(e, "failed deleting bookmark"))?;
    if !deleted {
        return Err(ApiError::not_found(format!(
            "bookmark '{bookmark_id}' not found"
        )));
    }
    Ok(Json(json!({ "bookmarkId": bookmark_id, "deleted": true })))
}

// --- Review Snapshot Handlers (`VolumeKind::ReviewMedia`, vol=3) ---

pub(crate) async fn upload_snapshot_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    req: Request,
) -> Result<(StatusCode, Json<SnapshotUploadDto>), ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_create_annotation() {
        return Err(AuthError::ForbiddenCapability.into());
    }

    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let png_bytes: Vec<u8> =
        if content_type.starts_with("multipart/form-data") {
            let mut mp =
                <axum::extract::Multipart as axum::extract::FromRequest<AppState>>::from_request(
                    req, &state,
                )
                .await
                .map_err(|e| {
                    ApiError::bad_request(format!("invalid multipart snapshot upload: {e}"))
                })?;
            let mut found: Option<Vec<u8>> = None;
            while let Some(mut field) = mp
                .next_field()
                .await
                .map_err(|e| ApiError::bad_request(format!("malformed multipart snapshot: {e}")))?
            {
                let name = field.name().unwrap_or("");
                if matches!(name, "file" | "snapshot" | "image" | "") {
                    let mut raw = Vec::new();
                    while let Some(chunk) = field.chunk().await.map_err(|e| {
                        ApiError::bad_request(format!("failed reading snapshot: {e}"))
                    })? {
                        if raw.len().saturating_add(chunk.len()) > MAX_SNAPSHOT_BYTES {
                            return Err(ApiError::payload_too_large(
                                "snapshot PNG exceeds 8 MiB limit",
                            ));
                        }
                        raw.extend_from_slice(&chunk);
                    }
                    found = Some(raw);
                    break;
                }
            }
            found.ok_or_else(|| ApiError::bad_request("missing PNG snapshot field"))?
        } else {
            let body = axum::body::to_bytes(req.into_body(), MAX_SNAPSHOT_BYTES + 1)
                .await
                .map_err(|_| ApiError::payload_too_large("snapshot PNG exceeds 8 MiB limit"))?;
            if body.len() > MAX_SNAPSHOT_BYTES {
                return Err(ApiError::payload_too_large(
                    "snapshot PNG exceeds 8 MiB limit",
                ));
            }
            body.to_vec()
        };

    if png_bytes.is_empty() {
        return Err(ApiError::bad_request("snapshot PNG payload is empty"));
    }

    let repo = Arc::clone(&state.repo);
    let pack = Arc::clone(&state.pack);
    let doc_c = doc_id.clone();

    let dto = tokio::task::spawn_blocking(move || -> Result<SnapshotUploadDto, ApiError> {
        // Verify document exists BEFORE writing any bytes to vol=3 pack store.
        if repo
            .get_document_detail(&doc_c)
            .map_err(|e| map_storage_err(e, "failed checking document"))?
            .is_none()
        {
            return Err(ApiError::not_found(format!("drawing '{doc_c}' not found")));
        }

        let mut reader = ImageReader::new(Cursor::new(&png_bytes))
            .with_guessed_format()
            .map_err(|e| ApiError::bad_request(format!("invalid snapshot image: {e}")))?;
        if reader.format() != Some(ImageFormat::Png) {
            return Err(ApiError::bad_request(
                "review snapshots must be valid PNG images",
            ));
        }
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_SNAPSHOT_DIM);
        limits.max_image_height = Some(MAX_SNAPSHOT_DIM);
        limits.max_alloc = Some(MAX_SNAPSHOT_ALLOC);
        reader.limits(limits);
        let decoded = reader
            .decode()
            .map_err(|e| ApiError::bad_request(format!("failed decoding PNG snapshot: {e}")))?;
        let (width, height) = decoded.dimensions();
        if width == 0 || height == 0 {
            return Err(ApiError::bad_request("snapshot PNG has zero dimension"));
        }

        let hash64 = match xxh3_64(&png_bytes) {
            0 => 1,
            h => h,
        };

        let rec = if let Some(existing) = repo
            .get_review_snapshot_by_hash(hash64)
            .map_err(|e| map_storage_err(e, "failed checking snapshot dedup"))?
        {
            existing
        } else {
            let slice = pack
                .append_raw(VolumeKind::ReviewMedia, &png_bytes)
                .map_err(|e| ApiError::internal(format!("failed writing vol=3 snapshot: {e}")))?;
            ReviewSnapshotRecord {
                snapshot_hash64: hash64,
                mime_type: "image/png".to_string(),
                width,
                height,
                vol_seq: slice.vol_seq,
                offset: slice.offset,
                stored_len: slice.stored_len,
            }
        };

        let granted = repo
            .upsert_review_snapshot_and_grant_access(&doc_c, &rec, now_epoch_ms())
            .map_err(|e| map_storage_err(e, "failed persisting snapshot access"))?;
        if !granted {
            return Err(ApiError::not_found(format!("drawing '{doc_c}' not found")));
        }

        let hex_hash = format_u64_hex(hash64);
        Ok(SnapshotUploadDto {
            url: format!("/api/v1/drawings/{doc_c}/snapshots/{hex_hash}"),
            snapshot_hash_hex: hex_hash,
            mime_type: rec.mime_type,
            width: rec.width,
            height: rec.height,
        })
    })
    .await
    .map_err(|e| ApiError::internal(format!("snapshot worker task failed: {e}")))??;

    Ok((StatusCode::CREATED, Json(dto)))
}

pub(crate) async fn get_snapshot_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, snapshot_hash_hex)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let Some(hash64) = parse_u64_hex(&snapshot_hash_hex) else {
        return Err(ApiError::not_found("review snapshot not found"));
    };

    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let rec =
        tokio::task::spawn_blocking(move || repo.get_review_snapshot_for_document(&doc_c, hash64))
            .await
            .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
            .map_err(|e| map_storage_err(e, "failed fetching review snapshot"))?;

    let Some(snap) = rec else {
        return Err(ApiError::not_found(format!(
            "review snapshot '{snapshot_hash_hex}' not found for drawing '{doc_id}'"
        )));
    };

    let strong_etag = format!("\"{}\"", format_u64_hex(snap.snapshot_hash64));
    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok());
    if if_none_match_matches(if_none_match, &strong_etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        let h = resp.headers_mut();
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=31536000, immutable"),
        );
        h.insert(header::VARY, HeaderValue::from_static("Authorization"));
        if let Ok(etag_val) = HeaderValue::from_str(&strong_etag) {
            h.insert(header::ETAG, etag_val);
        }
        return Ok(resp);
    }

    let pack = Arc::clone(&state.pack);
    let vol_seq = snap.vol_seq;
    let offset = snap.offset;
    let payload = tokio::task::spawn_blocking(move || {
        pack.read_slice_decoded(VolumeKind::ReviewMedia, vol_seq, offset)
            .map_err(|e| ApiError::internal(format!("failed reading vol=3 snapshot slice: {e}")))
    })
    .await
    .map_err(|e| ApiError::internal(format!("snapshot reader failed: {e}")))??;

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, snap.mime_type)
        .header(
            header::CACHE_CONTROL,
            "private, max-age=31536000, immutable",
        )
        .header(header::VARY, "Authorization")
        .header(header::ETAG, &strong_etag)
        .body(Body::from(payload))
        .map_err(|e| ApiError::internal(format!("failed building snapshot response: {e}")))
}

// --- Annotation Handlers ---

type AnnotationWithReplies = (AnnotationRecord, Vec<AnnotationReplyRecord>);
type LoadedAnnotationRows = Vec<AnnotationWithReplies>;
type DriftIndexLoadResult = (
    HashMap<String, TargetLayoutIndex>,
    HashMap<(String, String), Option<([f64; 2], i64)>>,
);

pub(crate) async fn list_annotations_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    Query(q): Query<LayoutFilterQuery>,
) -> Result<Json<Vec<AnnotationDto>>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let rows = load_annotation_rows_for_query(&state, &doc_id, &q).await?;
    let dtos = finalize_annotation_rows_to_dtos(&state, &doc_id, rows, q.target_rev_id).await?;
    Ok(Json(dtos))
}

/// Paginates and status-filters annotation rows BEFORE evaluating per-item drift or building DTOs.
pub(crate) async fn list_annotations_paginated(
    state: &AppState,
    identity: &SessionIdentity,
    doc_id: &str,
    q: LayoutFilterQuery,
    status_filter: Option<&str>,
    cursor: Option<(i64, String)>,
    limit: usize,
) -> Result<(Vec<AnnotationDto>, Option<(i64, String)>), ApiError> {
    identity.check_doc_scope(doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let mut rows = load_annotation_rows_for_query(state, doc_id, &q).await?;

    if let Some(target_st) = status_filter.map(str::trim).filter(|s| !s.is_empty()) {
        rows.retain(|(rec, _)| rec.status == target_st);
    }

    // Deterministic keyset order `(created_at_ms ASC, annotation_id ASC)` prior to slicing.
    rows.sort_by(|(a, _), (b, _)| {
        a.created_at_ms
            .cmp(&b.created_at_ms)
            .then_with(|| a.annotation_id.cmp(&b.annotation_id))
    });

    if let Some((c_ts, c_id)) = cursor {
        rows.retain(|(rec, _)| {
            rec.created_at_ms > c_ts || (rec.created_at_ms == c_ts && rec.annotation_id > c_id)
        });
    }

    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit);
    }
    let next_cursor_key = if has_more {
        rows.last()
            .map(|(rec, _)| (rec.created_at_ms, rec.annotation_id.clone()))
    } else {
        None
    };

    let dtos = finalize_annotation_rows_to_dtos(state, doc_id, rows, q.target_rev_id).await?;
    Ok((dtos, next_cursor_key))
}

async fn load_annotation_rows_for_query(
    state: &AppState,
    doc_id: &str,
    q: &LayoutFilterQuery,
) -> Result<LoadedAnnotationRows, ApiError> {
    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.to_string();
    let layout_id_opt = q.layout_id.clone();
    let layout_name_opt = q.layout_name.clone();

    tokio::task::spawn_blocking(move || -> Result<LoadedAnnotationRows, ApiError> {
        let resolved_name = if let Some(ref lid) = layout_id_opt {
            let lay = repo
                .get_layout_for_document(&doc_c, lid)
                .map_err(|e| map_storage_err(e, "failed resolving layoutId"))?
                .ok_or_else(|| {
                    ApiError::not_found(format!("layout '{lid}' for drawing '{doc_c}' not found"))
                })?;
            Some(lay.name)
        } else {
            layout_name_opt
        };
        repo.list_annotations(&doc_c, resolved_name.as_deref())
            .map_err(|e| map_storage_err(e, "failed listing annotations"))
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
}

async fn finalize_annotation_rows_to_dtos(
    state: &AppState,
    doc_id: &str,
    rows: LoadedAnnotationRows,
    target_rev_id_opt: Option<String>,
) -> Result<Vec<AnnotationDto>, ApiError> {
    let Some(target_rev_id) = target_rev_id_opt.filter(|s| !s.trim().is_empty()) else {
        let dtos: Vec<AnnotationDto> = rows
            .into_iter()
            .map(|(rec, replies)| annotation_record_to_dto(rec, replies, None))
            .collect();
        return Ok(dtos);
    };

    // Only load TargetLayoutIndex for layouts that actually have entity-anchored annotations,
    // and collect distinct (anchored_rev_id, layout_name) pairs for anchored HEAD.origin_f64 caching.
    let mut entity_layout_names: BTreeSet<String> = BTreeSet::new();
    let mut anchored_origin_keys: BTreeSet<(String, String)> = BTreeSet::new();
    for (rec, _) in &rows {
        if rec.anchor_mode == "entity" && rec.entity_handle != 0 {
            entity_layout_names.insert(rec.layout_name.clone());
            anchored_origin_keys.insert((rec.anchored_rev_id.clone(), rec.layout_name.clone()));
        }
    }

    let repo_d = Arc::clone(&state.repo);
    let pack_d = Arc::clone(&state.pack);
    let doc_d = doc_id.to_string();
    let tid_d = target_rev_id.clone();
    let (indexes, anchored_origins) =
        tokio::task::spawn_blocking(move || -> Result<DriftIndexLoadResult, ApiError> {
            // Validate targetRevId belongs to doc_id (404 if missing).
            if repo_d
                .get_document_revision_detail(&doc_d, &tid_d)
                .map_err(|e| map_storage_err(e, "failed verifying targetRevId"))?
                .is_none()
            {
                return Err(ApiError::not_found(format!(
                    "target revision '{tid_d}' not found for drawing '{doc_d}'"
                )));
            }

            let mut map = HashMap::with_capacity(entity_layout_names.len());
            for name in entity_layout_names {
                let idx = load_target_layout_entity_index(&repo_d, &pack_d, &doc_d, &tid_d, &name)
                    .map_err(ApiError::internal)?;
                map.insert(name, idx);
            }

            let mut origins = HashMap::with_capacity(anchored_origin_keys.len());
            for (rev_id, lay_name) in anchored_origin_keys {
                if rev_id == tid_d
                    || !matches!(map.get(&lay_name), Some(TargetLayoutIndex::Ready { .. }))
                {
                    continue;
                }
                let origin_and_ver = load_layout_origin_and_encoder_version(
                    &repo_d, &pack_d, &doc_d, &rev_id, &lay_name,
                );
                origins.insert((rev_id, lay_name), origin_and_ver);
            }
            Ok((map, origins))
        })
        .await
        .map_err(|e| ApiError::internal(format!("drift evaluation task failed: {e}")))??;

    // Trigger non-blocking priority boost for any secondary layout or tile still in `building`.
    for target_idx in indexes.values() {
        if let TargetLayoutIndex::Pending { boost_keys } = target_idx {
            for key in boost_keys {
                let _ = state
                    .scheduler
                    .boost_and_wait(key, std::time::Duration::from_millis(0))
                    .await;
            }
        }
    }

    let mut dtos = Vec::with_capacity(rows.len());
    for (rec, replies) in rows {
        let diag = if rec.anchor_mode == "manual_wcs" || rec.entity_handle == 0 {
            Some(DriftDiagnostic {
                state: DriftState::ManualWcs,
                target_rev_id: target_rev_id.clone(),
                drift_pending: false,
                suggested_delta_wcs: None,
                current_bbox_wcs: None,
                current_geom_hash32: None,
            })
        } else if let Some(target) = indexes.get(&rec.layout_name) {
            let anchored_meta = anchored_origins
                .get(&(rec.anchored_rev_id.clone(), rec.layout_name.clone()))
                .copied()
                .flatten();
            let anchored_origin = anchored_meta.map(|(o, _)| o);
            let anchored_ver = anchored_meta.map(|(_, v)| v);
            let d = evaluate_annotation_drift_for_layout_versioned(
                &rec,
                &target_rev_id,
                target,
                anchored_origin,
                anchored_ver,
            )
            .map_err(ApiError::internal)?;
            Some(d)
        } else {
            None
        };
        dtos.push(annotation_record_to_dto(rec, replies, diag));
    }
    Ok(dtos)
}

pub(crate) async fn reanchor_annotation_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, annotation_id)): AxumPath<(String, String)>,
    AppJson(body): AppJson<ReanchorAnnotationRequest>,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_reanchor_annotation() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    if body.base_rev < 1 {
        return Err(ApiError::bad_request("baseRev must be >= 1"));
    }
    let target_rev_id = body.target_rev_id.trim().to_string();
    if target_rev_id.is_empty() {
        return Err(ApiError::bad_request("targetRevId must not be empty"));
    }

    let repo = Arc::clone(&state.repo);
    let pack = Arc::clone(&state.pack);
    let doc_c = doc_id.clone();
    let ann_c = annotation_id.clone();
    let tid_c = target_rev_id.clone();
    let id_clone = identity.clone();

    enum ReanchorStep {
        Pending(Vec<crate::scheduler::TaskKey>),
        Done(Box<AnnotationMutationOutcome>, Vec<AnnotationReplyRecord>),
    }

    let step = tokio::task::spawn_blocking(move || -> Result<ReanchorStep, ApiError> {
        // Read raw row (including tombstones) so deleted annotations return 409 { deleted: true }
        // and role/ownership checks apply consistently.
        let Some((existing, replies)) = repo
            .get_annotation_raw(&doc_c, &ann_c)
            .map_err(|e| map_storage_err(e, "failed loading annotation"))?
        else {
            return Ok(ReanchorStep::Done(
                Box::new(AnnotationMutationOutcome::NotFound),
                Vec::new(),
            ));
        };

        if !id_clone.can_reanchor_annotation() {
            return Err(AuthError::ForbiddenCapability.into());
        }
        if existing.deleted_at_ms.is_some() {
            return Ok(ReanchorStep::Done(
                Box::new(AnnotationMutationOutcome::Deleted { latest: existing }),
                replies,
            ));
        }
        if body.base_rev > existing.item_rev || body.base_rev < existing.field_revs.geometry {
            return Ok(ReanchorStep::Done(
                Box::new(AnnotationMutationOutcome::Conflict {
                    latest: existing,
                    conflicting_fields: vec!["geometry".to_string()],
                }),
                replies,
            ));
        }
        if existing.anchor_mode != "entity" || existing.entity_handle == 0 {
            return Err(ApiError::bad_request(
                "only entity-anchored annotations can be reanchored",
            ));
        }

        if repo
            .get_document_revision_detail(&doc_c, &tid_c)
            .map_err(|e| map_storage_err(e, "failed verifying targetRevId"))?
            .is_none()
        {
            return Err(ApiError::not_found(format!(
                "target revision '{tid_c}' not found for drawing '{doc_c}'"
            )));
        }

        let target =
            load_target_layout_entity_index(&repo, &pack, &doc_c, &tid_c, &existing.layout_name)
                .map_err(ApiError::internal)?;
        if let TargetLayoutIndex::Pending { boost_keys } = target {
            return Ok(ReanchorStep::Pending(boost_keys));
        }

        let anchored_meta = load_layout_origin_and_encoder_version(
            &repo,
            &pack,
            &doc_c,
            &existing.anchored_rev_id,
            &existing.layout_name,
        );
        let anchored_origin = anchored_meta.map(|(o, _)| o);
        // `POST /reanchor` always requires strict `geom_hash32` evidence (never silently
        // auto-accepting a cross-revision curve via bbox-only tolerance when interior shape may
        // have changed). Same-revision encoder upgrades migrate `entity_geom_hash32` atomically.
        let diag =
            evaluate_annotation_drift_for_layout(&existing, &tid_c, &target, anchored_origin)
                .map_err(ApiError::internal)?;
        match diag.state {
            DriftState::ManualWcs | DriftState::MissingEntity => {
                return Err(ApiError::bad_request(
                    "entity is missing in target revision and cannot be automatically reanchored",
                ));
            }
            DriftState::Reshaped => {
                return Err(ApiError::bad_request(
                    "reshaped entity requires manual review and cannot be automatically reanchored",
                ));
            }
            DriftState::Intact | DriftState::Moved => {}
        }

        let delta = diag.suggested_delta_wcs.unwrap_or([0.0, 0.0]);
        let new_geometry_json = if delta[0] != 0.0 || delta[1] != 0.0 {
            translate_geometry_json(&existing.kind, &existing.geometry_json, delta)
                .map_err(ApiError::bad_request)?
        } else {
            existing.geometry_json.clone()
        };
        let old_anchor: [f64; 2] =
            serde_json::from_str(&existing.anchor_wcs_json).unwrap_or([0.0, 0.0]);
        let new_anchor = [old_anchor[0] + delta[0], old_anchor[1] + delta[1]];
        let new_anchor_json = serde_json::to_string(&new_anchor)
            .map_err(|e| ApiError::internal(format!("failed serializing anchor: {e}")))?;

        let new_bbox = diag.current_bbox_wcs.unwrap_or_else(|| {
            let old = existing
                .entity_bbox_wcs_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<[f64; 4]>(s).ok())
                .unwrap_or([0.0; 4]);
            [
                old[0] + delta[0],
                old[1] + delta[1],
                old[2] + delta[0],
                old[3] + delta[1],
            ]
        });
        let new_bbox_json = serde_json::to_string(&new_bbox)
            .map_err(|e| ApiError::internal(format!("failed serializing bbox: {e}")))?;
        let new_geom_hash = diag
            .current_geom_hash32
            .unwrap_or(existing.entity_geom_hash32);

        let out = repo
            .reanchor_annotation(
                &doc_c,
                &ann_c,
                body.base_rev,
                &tid_c,
                &new_geometry_json,
                &new_anchor_json,
                &new_bbox_json,
                new_geom_hash,
                now_epoch_ms(),
            )
            .map_err(|e| map_storage_err(e, "failed reanchoring annotation"))?;
        let latest_replies = repo
            .get_annotation_raw(&doc_c, &ann_c)
            .ok()
            .flatten()
            .map(|(_, r)| r)
            .unwrap_or_default();
        Ok(ReanchorStep::Done(Box::new(out), latest_replies))
    })
    .await
    .map_err(|e| ApiError::internal(format!("reanchor worker failed: {e}")))??;

    match step {
        ReanchorStep::Pending(boost_keys) => {
            for key in &boost_keys {
                let _ = state
                    .scheduler
                    .boost_and_wait(key, std::time::Duration::from_millis(0))
                    .await;
            }
            Ok((
                StatusCode::ACCEPTED,
                Json(json!({
                    "status": "building",
                    "driftPending": true,
                    "message": "Target revision layout is still building"
                })),
            )
                .into_response())
        }
        ReanchorStep::Done(outcome, replies) => match *outcome {
            AnnotationMutationOutcome::NotFound => Err(ApiError::not_found(format!(
                "annotation '{annotation_id}' not found"
            ))),
            AnnotationMutationOutcome::Deleted { latest } => {
                let dto = annotation_record_to_dto(latest, Vec::new(), None);
                Ok((
                    StatusCode::CONFLICT,
                    Json(ConflictResponseDto {
                        error: "conflict",
                        message: "Cannot reanchor a deleted annotation".to_string(),
                        latest: dto,
                        conflicting_fields: Vec::new(),
                        deleted: true,
                    }),
                )
                    .into_response())
            }
            AnnotationMutationOutcome::Conflict {
                latest,
                conflicting_fields,
            } => {
                let dto = annotation_record_to_dto(latest, replies, None);
                Ok((
                    StatusCode::CONFLICT,
                    Json(ConflictResponseDto {
                        error: "conflict",
                        message: "Concurrent geometry edit conflict during reanchor".to_string(),
                        latest: dto,
                        conflicting_fields,
                        deleted: false,
                    }),
                )
                    .into_response())
            }
            AnnotationMutationOutcome::Updated(updated) => {
                let dto = annotation_record_to_dto(updated, replies, None);
                state.collab.broadcast_room_event(
                    &doc_id,
                    &dto.layout_name,
                    &json!({ "type": "annotation.updated", "annotation": &dto }),
                );
                Ok((StatusCode::OK, Json(dto)).into_response())
            }
        },
    }
}

pub(crate) async fn get_annotation_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, annotation_id)): AxumPath<(String, String)>,
) -> Result<Json<AnnotationDto>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let ann_c = annotation_id.clone();
    let found = tokio::task::spawn_blocking(move || repo.get_annotation(&doc_c, &ann_c))
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
        .map_err(|e| map_storage_err(e, "failed loading annotation"))?;

    let Some((rec, replies)) = found else {
        return Err(ApiError::not_found(format!(
            "annotation '{annotation_id}' not found"
        )));
    };
    Ok(Json(annotation_record_to_dto(rec, replies, None)))
}

pub(crate) async fn create_annotation_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    AppJson(body): AppJson<CreateAnnotationRequest>,
) -> Result<(StatusCode, Json<AnnotationDto>), ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_create_annotation() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    if !ANNOTATION_KINDS.contains(&body.kind.as_str()) {
        return Err(ApiError::bad_request(format!(
            "unsupported annotation kind '{}'",
            body.kind
        )));
    }
    if !matches!(body.anchor_mode.as_str(), "entity" | "manual_wcs") {
        return Err(ApiError::bad_request(format!(
            "unsupported anchorMode '{}'",
            body.anchor_mode
        )));
    }
    validate_status(&body.status)?;
    if body.status != "open" && !identity.can_transition_status(&body.status) {
        return Err(AuthError::ForbiddenCapability.into());
    }
    validate_severity(&body.severity)?;
    if !body.anchor_wcs.iter().all(|v| v.is_finite()) {
        return Err(ApiError::bad_request("anchorWcs must be finite [x, y]"));
    }
    if let Some(ref bbox) = body.entity_bbox_wcs {
        validate_bbox_finite(bbox)?;
    }

    let entity_handle = match body.entity_handle_hex.as_deref() {
        Some(hex_str) if !hex_str.trim().is_empty() => parse_u64_hex(hex_str)
            .ok_or_else(|| ApiError::bad_request("invalid entityHandleHex (expected hex u64)"))?,
        _ => 0,
    };
    if body.anchor_mode == "entity" && entity_handle == 0 {
        return Err(ApiError::bad_request(
            "entity anchorMode requires a non-zero entityHandleHex",
        ));
    }

    let snapshot_hash64 = match body.snapshot_hash_hex.as_deref() {
        Some(hex_str) if !hex_str.trim().is_empty() => Some(
            parse_u64_hex(hex_str)
                .ok_or_else(|| ApiError::bad_request("invalid snapshotHashHex"))?,
        ),
        _ => None,
    };

    let (attachments_json, attachment_snap_hashes) =
        validate_and_normalize_attachments(&doc_id, &body.attachments)?;

    let anchor_wcs_json = serde_json::to_string(&body.anchor_wcs)
        .map_err(|e| ApiError::bad_request(format!("invalid anchorWcs: {e}")))?;
    let entity_bbox_wcs_json = body
        .entity_bbox_wcs
        .map(|b| serde_json::to_string(&b))
        .transpose()
        .map_err(|e| ApiError::bad_request(format!("invalid entityBboxWcs: {e}")))?;
    let geometry_json = serde_json::to_string(&body.geometry)
        .map_err(|e| ApiError::bad_request(format!("invalid geometry: {e}")))?;
    let style_json = serde_json::to_string(&body.style)
        .map_err(|e| ApiError::bad_request(format!("invalid style: {e}")))?;

    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let author_sub = identity.sub.clone();
    let author_name = identity.display_name.clone();
    let author_role = identity.author_role_label();

    let created = tokio::task::spawn_blocking(move || -> Result<AnnotationRecord, ApiError> {
        for snap_hash in &attachment_snap_hashes {
            let allowed = repo
                .has_doc_snapshot_access(&doc_c, *snap_hash)
                .map_err(|e| map_storage_err(e, "failed checking attachment snapshot access"))?;
            if !allowed {
                return Err(ApiError::bad_request(format!(
                    "attachment snapshot '{}' is not authorized for document '{doc_c}'",
                    format_u64_hex(*snap_hash)
                )));
            }
        }
        let (resolved_rev_id, resolved_layout_name) = if let Some(ref lid) = body.layout_id {
            let lay = repo
                .get_layout_for_document(&doc_c, lid)
                .map_err(|e| map_storage_err(e, "failed resolving layoutId"))?
                .ok_or_else(|| {
                    ApiError::not_found(format!("layout '{lid}' for drawing '{doc_c}' not found"))
                })?;
            if let Some(ref requested_rev) = body.rev_id {
                if requested_rev.trim() != lay.rev_id {
                    return Err(ApiError::bad_request(format!(
                        "revId '{}' does not match layoutId '{}' revision '{}'",
                        requested_rev, lid, lay.rev_id
                    )));
                }
            }
            (lay.rev_id, lay.name)
        } else if let Some(ref requested_rev) = body.rev_id {
            let rev_detail = repo
                .get_document_revision_detail(&doc_c, requested_rev.trim())
                .map_err(|e| map_storage_err(e, "failed verifying revId"))?
                .ok_or_else(|| {
                    ApiError::not_found(format!(
                        "revision '{}' not found for drawing '{doc_c}'",
                        requested_rev.trim()
                    ))
                })?;
            let lay_name = body
                .layout_name
                .filter(|n| !normalize_layout_name(n).is_empty())
                .unwrap_or_else(|| {
                    rev_detail
                        .layouts
                        .first()
                        .map(|l| l.name.clone())
                        .unwrap_or_else(|| "Model".to_string())
                });
            (requested_rev.trim().to_string(), lay_name)
        } else {
            let detail = repo
                .get_document_detail(&doc_c)
                .map_err(|e| map_storage_err(e, "failed checking document"))?
                .ok_or_else(|| ApiError::not_found(format!("drawing '{doc_c}' not found")))?;
            let rev_id = detail
                .revision
                .map(|r| r.rev_id)
                .ok_or_else(|| ApiError::bad_request("drawing has no revisions"))?;
            let lay_name = body
                .layout_name
                .filter(|n| !normalize_layout_name(n).is_empty())
                .unwrap_or_else(|| {
                    detail
                        .layouts
                        .first()
                        .map(|l| l.name.clone())
                        .unwrap_or_else(|| "Model".to_string())
                });
            (rev_id, lay_name)
        };

        let input = NewAnnotationInput {
            annotation_id: Uuid::new_v4().to_string(),
            doc_id: doc_c,
            created_rev_id: resolved_rev_id,
            layout_name: resolved_layout_name,
            kind: body.kind,
            anchor_mode: body.anchor_mode,
            entity_handle,
            viewport_id: body.viewport_id,
            entity_geom_hash32: body.entity_geom_hash32,
            entity_bbox_wcs_json,
            anchor_wcs_json,
            geometry_json,
            style_json,
            content_text: body.content_text,
            status: body.status,
            severity: body.severity,
            assignee: body.assignee,
            author_sub,
            author_name,
            author_role,
            snapshot_hash64,
            attachments_json,
            created_at_ms: now_epoch_ms(),
        };
        repo.create_annotation(&input)
            .map_err(|e| map_storage_err(e, "failed creating annotation"))
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))??;

    let dto = annotation_record_to_dto(created, Vec::new(), None);
    state.collab.broadcast_room_event(
        &doc_id,
        &dto.layout_name,
        &json!({ "type": "annotation.created", "annotation": &dto }),
    );
    Ok((StatusCode::CREATED, Json(dto)))
}

pub(crate) async fn patch_annotation_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, annotation_id)): AxumPath<(String, String)>,
    AppJson(body): AppJson<PatchAnnotationRequest>,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !(identity.can_create_annotation()
        || identity.can_reply_annotation()
        || identity.can_manage_annotation())
    {
        return Err(AuthError::ForbiddenCapability.into());
    }
    if body.base_rev < 1 {
        return Err(ApiError::bad_request("baseRev must be >= 1"));
    }
    if let Some(ref st) = body.patch.status {
        validate_status(st)?;
    }
    if let Some(ref sev) = body.patch.severity {
        validate_severity(sev)?;
    }
    if let Some(ref anchor) = body.patch.anchor {
        if !anchor.iter().all(|v| v.is_finite()) {
            return Err(ApiError::bad_request("anchor must be finite [x, y]"));
        }
    }
    if let Some(Some(ref bbox)) = body.patch.entity_bbox_wcs {
        validate_bbox_finite(bbox)?;
    }

    let snapshot_hash64 = match body.patch.snapshot_hash_hex {
        None => None,
        Some(None) => Some(None),
        Some(Some(ref s)) if s.trim().is_empty() => Some(None),
        Some(Some(ref hex_str)) => {
            Some(Some(parse_u64_hex(hex_str).ok_or_else(|| {
                ApiError::bad_request("invalid snapshotHashHex")
            })?))
        }
    };

    let (attachments_json, attachment_snap_hashes) = match body.patch.attachments.as_deref() {
        Some(list) => {
            let (json_str, hashes) = validate_and_normalize_attachments(&doc_id, list)?;
            (Some(json_str), hashes)
        }
        None => (None, Vec::new()),
    };

    let edits_non_status = body.patch.geometry.is_some()
        || body.patch.anchor.is_some()
        || body.patch.entity_bbox_wcs.is_some()
        || body.patch.style.is_some()
        || body.patch.content_text.is_some()
        || body.patch.severity.is_some()
        || body.patch.assignee.is_some()
        || snapshot_hash64.is_some()
        || attachments_json.is_some();
    let sets_snapshot_only_non_status = matches!(snapshot_hash64, Some(Some(_)))
        && body.patch.geometry.is_none()
        && body.patch.anchor.is_none()
        && body.patch.entity_bbox_wcs.is_none()
        && body.patch.style.is_none()
        && body.patch.content_text.is_none()
        && body.patch.severity.is_none()
        && body.patch.assignee.is_none()
        && attachments_json.is_none();

    let patch_input = AnnotationPatchInput {
        geometry_json: body
            .patch
            .geometry
            .map(|v| serde_json::to_string(&v))
            .transpose()
            .map_err(|e| ApiError::bad_request(format!("invalid geometry: {e}")))?,
        anchor_wcs_json: body
            .patch
            .anchor
            .map(|v| serde_json::to_string(&v))
            .transpose()
            .map_err(|e| ApiError::bad_request(format!("invalid anchor: {e}")))?,
        entity_bbox_wcs_json: match body.patch.entity_bbox_wcs {
            None => None,
            Some(None) => Some(None),
            Some(Some(b)) => {
                Some(Some(serde_json::to_string(&b).map_err(|e| {
                    ApiError::bad_request(format!("invalid entityBboxWcs: {e}"))
                })?))
            }
        },
        style_json: body
            .patch
            .style
            .map(|v| serde_json::to_string(&v))
            .transpose()
            .map_err(|e| ApiError::bad_request(format!("invalid style: {e}")))?,
        content_text: body.patch.content_text,
        status: body.patch.status.clone(),
        severity: body.patch.severity,
        assignee: body.patch.assignee,
        snapshot_hash64,
        attachments_json,
    };

    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let ann_c = annotation_id.clone();
    let status_ref = body.patch.status.clone();
    let id_clone = identity.clone();

    let outcome = tokio::task::spawn_blocking(
        move || -> Result<(AnnotationMutationOutcome, Vec<AnnotationReplyRecord>), ApiError> {
            for snap_hash in &attachment_snap_hashes {
                let allowed = repo
                    .has_doc_snapshot_access(&doc_c, *snap_hash)
                    .map_err(|e| {
                        map_storage_err(e, "failed checking attachment snapshot access")
                    })?;
                if !allowed {
                    return Err(ApiError::bad_request(format!(
                        "attachment snapshot '{}' is not authorized for document '{doc_c}'",
                        format_u64_hex(*snap_hash)
                    )));
                }
            }
            // Inspect raw row (including tombstones) so capability/ownership checks are enforced even on tombstones.
            if let Some((existing, _)) = repo
                .get_annotation_raw(&doc_c, &ann_c)
                .map_err(|e| map_storage_err(e, "failed checking annotation permissions"))?
            {
                let initial_snapshot_attach_only =
                    sets_snapshot_only_non_status && existing.snapshot_hash64.is_none();
                if !id_clone.can_patch_annotation(
                    &existing.author_sub,
                    edits_non_status,
                    initial_snapshot_attach_only,
                    status_ref.as_deref(),
                ) {
                    return Err(AuthError::ForbiddenCapability.into());
                }
            } else if let Some(ref st) = status_ref {
                if !id_clone.can_transition_status(st) {
                    return Err(AuthError::ForbiddenCapability.into());
                }
            }

            let out = repo
                .patch_annotation_optimistic(
                    &doc_c,
                    &ann_c,
                    body.base_rev,
                    &patch_input,
                    now_epoch_ms(),
                )
                .map_err(|e| map_storage_err(e, "failed patching annotation"))?;
            let replies = repo
                .get_annotation_raw(&doc_c, &ann_c)
                .ok()
                .flatten()
                .map(|(_, r)| r)
                .unwrap_or_default();
            Ok((out, replies))
        },
    )
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))??;

    match outcome.0 {
        AnnotationMutationOutcome::NotFound => Err(ApiError::not_found(format!(
            "annotation '{annotation_id}' not found"
        ))),
        AnnotationMutationOutcome::Deleted { latest } => {
            let dto = annotation_record_to_dto(latest, Vec::new(), None);
            Ok((
                StatusCode::CONFLICT,
                Json(ConflictResponseDto {
                    error: "conflict",
                    message: "Annotation has already been deleted".to_string(),
                    latest: dto,
                    conflicting_fields: Vec::new(),
                    deleted: true,
                }),
            )
                .into_response())
        }
        AnnotationMutationOutcome::Conflict {
            latest,
            conflicting_fields,
        } => {
            let dto = annotation_record_to_dto(latest, outcome.1, None);
            Ok((
                StatusCode::CONFLICT,
                Json(ConflictResponseDto {
                    error: "conflict",
                    message: "Concurrent edit conflict on one or more annotation fields"
                        .to_string(),
                    latest: dto,
                    conflicting_fields,
                    deleted: false,
                }),
            )
                .into_response())
        }
        AnnotationMutationOutcome::Updated(updated) => {
            let dto = annotation_record_to_dto(updated, outcome.1, None);
            state.collab.broadcast_room_event(
                &doc_id,
                &dto.layout_name,
                &json!({ "type": "annotation.updated", "annotation": &dto }),
            );
            Ok((StatusCode::OK, Json(dto)).into_response())
        }
    }
}

pub(crate) async fn add_reply_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, annotation_id)): AxumPath<(String, String)>,
    AppJson(body): AppJson<CreateReplyRequest>,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !(identity.can_reply_annotation() || identity.can_manage_annotation()) {
        return Err(AuthError::ForbiddenCapability.into());
    }
    if let Some(base_rev) = body.base_rev {
        if base_rev < 1 {
            return Err(ApiError::bad_request("baseRev must be >= 1"));
        }
    }
    let trimmed_body = body.body.trim().to_string();
    if trimmed_body.is_empty() {
        return Err(ApiError::bad_request("reply body must not be empty"));
    }
    if let Some(ref st) = body.status_transition {
        validate_status(st)?;
        if !identity.can_transition_status(st) {
            return Err(AuthError::ForbiddenCapability.into());
        }
    }

    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let ann_c = annotation_id.clone();
    let author_role = identity.author_role_label();
    let input = NewAnnotationReplyInput {
        reply_id: Uuid::new_v4().to_string(),
        author_sub: identity.sub,
        author_name: identity.display_name,
        author_role,
        body: trimmed_body,
        status_transition: body.status_transition,
        base_rev: body.base_rev,
        created_at_ms: now_epoch_ms(),
    };

    let outcome = tokio::task::spawn_blocking(
        move || -> Result<(ReplyMutationOutcome, Vec<AnnotationReplyRecord>), ApiError> {
            let out = repo
                .add_annotation_reply(&doc_c, &ann_c, &input)
                .map_err(|e| map_storage_err(e, "failed adding reply"))?;
            let replies = repo
                .get_annotation_raw(&doc_c, &ann_c)
                .ok()
                .flatten()
                .map(|(_, r)| r)
                .unwrap_or_default();
            Ok((out, replies))
        },
    )
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))??;

    match outcome.0 {
        ReplyMutationOutcome::NotFound => Err(ApiError::not_found(format!(
            "annotation '{annotation_id}' not found"
        ))),
        ReplyMutationOutcome::Deleted { latest } => {
            let dto = annotation_record_to_dto(latest, Vec::new(), None);
            Ok((
                StatusCode::CONFLICT,
                Json(ConflictResponseDto {
                    error: "conflict",
                    message: "Cannot reply to a deleted annotation".to_string(),
                    latest: dto,
                    conflicting_fields: Vec::new(),
                    deleted: true,
                }),
            )
                .into_response())
        }
        ReplyMutationOutcome::Conflict {
            latest,
            conflicting_fields,
        } => {
            let dto = annotation_record_to_dto(latest, outcome.1, None);
            Ok((
                StatusCode::CONFLICT,
                Json(ConflictResponseDto {
                    error: "conflict",
                    message: "Concurrent status conflict on reply transition".to_string(),
                    latest: dto,
                    conflicting_fields,
                    deleted: false,
                }),
            )
                .into_response())
        }
        ReplyMutationOutcome::Added { annotation, reply } => {
            let ann_dto = annotation_record_to_dto(annotation, outcome.1, None);
            let reply_dto = reply_record_to_dto(reply);
            state.collab.broadcast_room_event(
                &doc_id,
                &ann_dto.layout_name,
                &json!({
                    "type": "annotation.replied",
                    "annotation": &ann_dto,
                    "reply": &reply_dto
                }),
            );
            Ok((
                StatusCode::CREATED,
                Json(ReplyCreatedDto {
                    annotation: ann_dto,
                    reply: reply_dto,
                }),
            )
                .into_response())
        }
    }
}

pub(crate) async fn delete_annotation_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, annotation_id)): AxumPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !(identity.can_reply_annotation() || identity.can_manage_annotation()) {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let ann_c = annotation_id.clone();
    let id_clone = identity.clone();

    let out =
        tokio::task::spawn_blocking(move || -> Result<AnnotationMutationOutcome, ApiError> {
            if let Some((existing, _)) = repo
                .get_annotation(&doc_c, &ann_c)
                .map_err(|e| map_storage_err(e, "failed checking delete permissions"))?
            {
                if !id_clone.can_delete_annotation(&existing.author_sub) {
                    return Err(AuthError::ForbiddenCapability.into());
                }
            }
            repo.soft_delete_annotation(&doc_c, &ann_c, now_epoch_ms())
                .map_err(|e| map_storage_err(e, "failed soft-deleting annotation"))
        })
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))??;

    match out {
        AnnotationMutationOutcome::Updated(deleted_rec) => {
            state.collab.broadcast_room_event(
                &doc_id,
                &deleted_rec.layout_name,
                &json!({
                    "type": "annotation.deleted",
                    "annotationId": deleted_rec.annotation_id,
                    "layoutName": deleted_rec.layout_name
                }),
            );
            Ok(Json(json!({
                "annotationId": annotation_id,
                "deleted": true
            })))
        }
        AnnotationMutationOutcome::NotFound | AnnotationMutationOutcome::Deleted { .. } => Err(
            ApiError::not_found(format!("annotation '{annotation_id}' not found")),
        ),
        AnnotationMutationOutcome::Conflict { .. } => {
            Err(ApiError::internal("unexpected conflict during soft delete"))
        }
    }
}

pub(crate) async fn clear_layout_annotations_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    Query(q): Query<LayoutFilterQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_clear_layout_annotations() {
        return Err(AuthError::ForbiddenCapability.into());
    }

    let confirm_ok = headers
        .get("x-xcad-confirm-clear")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
    if !confirm_ok {
        return Err(ApiError::bad_request(
            "Batch clear requires header 'X-XCad-Confirm-Clear: true'",
        ));
    }

    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let (layout_name, deleted_count) =
        tokio::task::spawn_blocking(move || -> Result<(String, usize), ApiError> {
            let resolved_name = if let Some(ref lid) = q.layout_id {
                repo.get_layout_for_document(&doc_c, lid)
                    .map_err(|e| map_storage_err(e, "failed resolving layoutId"))?
                    .map(|l| l.name)
                    .ok_or_else(|| {
                        ApiError::not_found(format!(
                            "layout '{lid}' for drawing '{doc_c}' not found"
                        ))
                    })?
            } else if let Some(name) = q.layout_name {
                let norm = normalize_layout_name(&name);
                if norm.is_empty() {
                    return Err(ApiError::bad_request("layoutName must not be empty"));
                }
                norm
            } else {
                return Err(ApiError::bad_request(
                    "batch clear requires layoutName or layoutId query parameter",
                ));
            };
            let count = repo
                .soft_delete_annotations_for_layout(&doc_c, &resolved_name, now_epoch_ms())
                .map_err(|e| map_storage_err(e, "failed clearing layout annotations"))?;
            Ok((resolved_name, count))
        })
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))??;

    state.collab.broadcast_room_event(
        &doc_id,
        &layout_name,
        &json!({
            "type": "annotation.cleared",
            "docId": doc_id,
            "layoutName": layout_name,
            "deletedCount": deleted_count
        }),
    );
    Ok(Json(json!({
        "docId": doc_id,
        "layoutName": layout_name,
        "deletedCount": deleted_count
    })))
}
