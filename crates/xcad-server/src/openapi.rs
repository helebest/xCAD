use crate::annotations::{
    self, annotation_record_to_dto, reply_record_to_dto, AnnotationDto, AppJson,
    ConflictResponseDto, LayoutFilterQuery,
};
use crate::auth::{
    issue_bearer_token_v2, sanitize_display_name, sanitize_role_label, AuthError, AuthMode,
    BearerV2Claims, Capability, CapabilitySet, SessionIdentity,
};
use crate::{now_epoch_ms, ApiError, AppState, DrawingSummaryDto};
use axum::{
    extract::{Extension, Path as AxumPath, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;
use xcad_core::{decode_header_and_raw_chunks, parse_chunks, XcfSceneHead, TAG_HEAD};
use xcad_storage::{
    AnnotationMutationOutcome, AnnotationPatchInput, NewAnnotationReplyInput, ReplyMutationOutcome,
    VolumeKind,
};

const DEFAULT_PAGE_LIMIT: usize = 50;
const MAX_PAGE_LIMIT: usize = 200;
const DEFAULT_TOKEN_TTL_SECS: u64 = 900;
const MIN_TOKEN_TTL_SECS: u64 = 60;
const MAX_TOKEN_TTL_SECS: u64 = 3600;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorPageQuery {
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiAnnotationsQuery {
    pub limit: Option<usize>,
    pub cursor: Option<String>,
    pub layout_name: Option<String>,
    pub layout_id: Option<String>,
    pub target_rev_id: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiLayoutsQuery {
    pub rev_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaginatedResponse<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
    pub limit: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiLayoutExtentsDto {
    pub layout_id: String,
    pub layout_index: i64,
    pub name: String,
    pub is_paper: bool,
    pub prim_count: u32,
    pub conversion_state: String,
    pub xcf_url: String,
    pub origin_wcs: Option<[f64; 2]>,
    pub bbox_wcs: Option<[f64; 4]>,
    pub insunits: Option<u16>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiLayoutsResponseDto {
    pub doc_id: String,
    pub rev_id: Option<String>,
    pub rev_no: Option<i64>,
    pub layouts: Vec<OpenApiLayoutExtentsDto>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionStatusRequest {
    pub status: String,
    pub base_rev: i64,
    pub comment: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueSessionTokenRequest {
    pub sub: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub role_label: Option<String>,
    #[serde(default = "default_token_capabilities")]
    pub capabilities: Vec<Capability>,
    #[serde(default)]
    pub doc_scope: Option<String>,
    #[serde(default)]
    pub watermark_enforced: bool,
    #[serde(default, alias = "ttlSeconds")]
    pub ttl_secs: Option<u64>,
}

fn default_token_capabilities() -> Vec<Capability> {
    vec![Capability::DrawingRead]
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssuedSessionTokenDto {
    pub token: String,
    pub token_type: &'static str,
    pub expires_at_unix_secs: u64,
    pub ttl_secs: u64,
    pub sub: String,
    pub display_name: String,
    pub role_label: Option<String>,
    pub capabilities: Vec<Capability>,
    pub doc_scope: Option<String>,
    pub watermark_enforced: bool,
}

fn parse_limit(raw: Option<usize>) -> Result<usize, ApiError> {
    match raw {
        None => Ok(DEFAULT_PAGE_LIMIT),
        Some(0) => Err(ApiError::bad_request("limit must be >= 1")),
        Some(n) => Ok(n.min(MAX_PAGE_LIMIT)),
    }
}

fn parse_keyset_cursor(raw: &str) -> Result<(i64, String), ApiError> {
    let trimmed = raw.trim();
    let Some((ts_str, hex_id)) = trimmed.split_once(':') else {
        return Err(ApiError::bad_request("invalid pagination cursor format"));
    };
    let ts = ts_str
        .parse::<i64>()
        .map_err(|_| ApiError::bad_request("invalid pagination cursor timestamp"))?;
    let bytes = hex::decode(hex_id)
        .map_err(|_| ApiError::bad_request("invalid pagination cursor hex id"))?;
    let id = String::from_utf8(bytes)
        .map_err(|_| ApiError::bad_request("invalid pagination cursor utf8 id"))?;
    if id.is_empty() {
        return Err(ApiError::bad_request("invalid pagination cursor empty id"));
    }
    Ok((ts, id))
}

fn format_keyset_cursor(ts: i64, id: &str) -> String {
    format!("{ts}:{}", hex::encode(id.as_bytes()))
}

fn extract_head_from_xcf(xcf_raw_bytes: &[u8]) -> Option<XcfSceneHead> {
    let (hdr, raw_chunks) = decode_header_and_raw_chunks(xcf_raw_bytes).ok()?;
    let chunks = parse_chunks(&raw_chunks, hdr.chunk_count).ok()?;
    for ch in chunks {
        if ch.tag == TAG_HEAD && ch.payload.len() == core::mem::size_of::<XcfSceneHead>() {
            let head: XcfSceneHead = bytemuck::pod_read_unaligned(ch.payload);
            return Some(head);
        }
    }
    None
}

fn validate_status(status: &str) -> Result<(), ApiError> {
    if matches!(
        status,
        "open" | "replied" | "resolved" | "closed" | "reopened"
    ) {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!(
            "invalid annotation status '{status}'"
        )))
    }
}

/// `GET /openapi/v1/drawings?limit=&cursor=` (keyset cursor paginated, respects `doc_scope`).
async fn openapi_list_drawings_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    Query(q): Query<CursorPageQuery>,
) -> Result<Json<PaginatedResponse<DrawingSummaryDto>>, ApiError> {
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let limit = parse_limit(q.limit)?;
    let cursor_opt = match q.cursor {
        Some(ref raw) if !raw.trim().is_empty() => {
            parse_keyset_cursor(raw)?;
            Some(raw.trim().to_string())
        }
        _ => None,
    };

    let repo = Arc::clone(&state.repo);
    let doc_scope = identity.doc_scope;
    let page = tokio::task::spawn_blocking(move || {
        repo.list_documents_page(limit, cursor_opt.as_deref(), doc_scope.as_deref())
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
    .map_err(|e| ApiError::internal(format!("failed listing paginated documents: {e}")))?;

    let items = page
        .items
        .into_iter()
        .map(|d| {
            let thumbnail_url = crate::format_thumbnail_url(&d.doc_id, d.thumbnail_hash64);
            DrawingSummaryDto {
                doc_id: d.doc_id,
                title: d.title,
                latest_rev_id: d.latest_rev_id,
                created_at_ms: d.created_at_ms,
                updated_at_ms: d.updated_at_ms,
                file_size_bytes: d.file_size_bytes,
                thumbnail_url,
            }
        })
        .collect();

    Ok(Json(PaginatedResponse {
        items,
        next_cursor: page.next_cursor,
        limit,
    }))
}

/// `GET /openapi/v1/drawings/{doc_id}/layouts` — layout extents metadata decoded from `HEAD`.
async fn openapi_list_layouts_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    Query(q): Query<OpenApiLayoutsQuery>,
) -> Result<Json<OpenApiLayoutsResponseDto>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }

    let repo = Arc::clone(&state.repo);
    let pack = Arc::clone(&state.pack);
    let doc_c = doc_id.clone();
    let rev_opt = q.rev_id;

    let result = tokio::task::spawn_blocking(
        move || -> Result<Option<OpenApiLayoutsResponseDto>, ApiError> {
            let detail = match rev_opt {
                Some(ref rid) if !rid.trim().is_empty() => {
                    repo.get_document_revision_detail(&doc_c, rid.trim())
                }
                _ => repo.get_document_detail(&doc_c),
            }
            .map_err(|e| ApiError::internal(format!("failed loading drawing layouts: {e}")))?;

            let Some(detail) = detail else {
                return Ok(None);
            };

            let mut layouts = Vec::with_capacity(detail.layouts.len());
            for lay in detail.layouts {
                let head = if lay.conversion_state == "ready" && lay.xcf_stored_len > 0 {
                    pack.read_slice_decoded(VolumeKind::Xcf2d, lay.xcf_vol_seq, lay.xcf_offset)
                        .ok()
                        .and_then(|bytes| extract_head_from_xcf(&bytes))
                } else {
                    None
                };
                let xcf_url = format!("/api/v1/drawings/{doc_c}/layouts/{}/xcf", lay.layout_id);
                layouts.push(OpenApiLayoutExtentsDto {
                    layout_id: lay.layout_id,
                    layout_index: lay.layout_index,
                    name: lay.name,
                    is_paper: lay.is_paper,
                    prim_count: lay.prim_count,
                    conversion_state: lay.conversion_state,
                    xcf_url,
                    origin_wcs: head.map(|h| h.origin_f64),
                    bbox_wcs: head.map(|h| h.wcs_extents),
                    insunits: head.map(|h| h.ins_units),
                });
            }

            Ok(Some(OpenApiLayoutsResponseDto {
                doc_id: detail.document.doc_id,
                rev_id: detail.revision.as_ref().map(|r| r.rev_id.clone()),
                rev_no: detail.revision.as_ref().map(|r| r.rev_no),
                layouts,
            }))
        },
    )
    .await
    .map_err(|e| ApiError::internal(format!("layout metadata task join error: {e}")))??;

    let Some(dto) = result else {
        return Err(ApiError::not_found(format!("drawing '{doc_id}' not found")));
    };
    Ok(Json(dto))
}

/// `GET /openapi/v1/drawings/{doc_id}/annotations?limit=&cursor=&layoutName=&layoutId=&status=&targetRevId=`
async fn openapi_list_annotations_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    Query(q): Query<OpenApiAnnotationsQuery>,
) -> Result<Json<PaginatedResponse<AnnotationDto>>, ApiError> {
    let limit = parse_limit(q.limit)?;
    let parsed_cursor = match q.cursor {
        Some(ref raw) if !raw.trim().is_empty() => Some(parse_keyset_cursor(raw)?),
        _ => None,
    };
    if let Some(ref st) = q.status {
        if !st.trim().is_empty() {
            validate_status(st.trim())?;
        }
    }

    let filter = LayoutFilterQuery {
        layout_name: q.layout_name,
        layout_id: q.layout_id,
        target_rev_id: q.target_rev_id,
    };
    let (items, next_cursor_key) = annotations::list_annotations_paginated(
        &state,
        &identity,
        &doc_id,
        filter,
        q.status.as_deref(),
        parsed_cursor,
        limit,
    )
    .await?;
    let next_cursor = next_cursor_key.map(|(ts, id)| format_keyset_cursor(ts, &id));

    Ok(Json(PaginatedResponse {
        items,
        next_cursor,
        limit,
    }))
}

/// `POST /openapi/v1/drawings/{doc_id}/annotations/{annotation_id}/status`
async fn openapi_transition_annotation_status_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, annotation_id)): AxumPath<(String, String)>,
    AppJson(body): AppJson<TransitionStatusRequest>,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if body.base_rev < 1 {
        return Err(ApiError::bad_request("baseRev must be >= 1"));
    }
    validate_status(&body.status)?;
    if !identity.can_transition_status(&body.status) {
        return Err(AuthError::ForbiddenCapability.into());
    }

    let comment = body
        .comment
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let ann_c = annotation_id.clone();
    let target_status = body.status.clone();
    let base_rev = body.base_rev;

    if let Some(reply_body) = comment {
        let author_role = identity.author_role_label();
        let input = NewAnnotationReplyInput {
            reply_id: Uuid::new_v4().to_string(),
            author_sub: identity.sub,
            author_name: identity.display_name,
            author_role,
            body: reply_body,
            status_transition: Some(target_status),
            base_rev: Some(base_rev),
            created_at_ms: now_epoch_ms(),
        };
        let (outcome, replies) = tokio::task::spawn_blocking(move || {
            let out = repo
                .add_annotation_reply(&doc_c, &ann_c, &input)
                .map_err(|e| ApiError::internal(format!("failed transitioning status: {e}")))?;
            let replies = repo
                .get_annotation_raw(&doc_c, &ann_c)
                .ok()
                .flatten()
                .map(|(_, r)| r)
                .unwrap_or_default();
            Ok::<_, ApiError>((out, replies))
        })
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))??;

        return match outcome {
            ReplyMutationOutcome::NotFound => Err(ApiError::not_found(format!(
                "annotation '{annotation_id}' not found"
            ))),
            ReplyMutationOutcome::Deleted { latest } => Ok((
                StatusCode::CONFLICT,
                Json(ConflictResponseDto {
                    error: "conflict",
                    message: "Cannot transition status on a deleted annotation".to_string(),
                    latest: annotation_record_to_dto(latest, Vec::new(), None),
                    conflicting_fields: Vec::new(),
                    deleted: true,
                }),
            )
                .into_response()),
            ReplyMutationOutcome::Conflict {
                latest,
                conflicting_fields,
            } => Ok((
                StatusCode::CONFLICT,
                Json(ConflictResponseDto {
                    error: "conflict",
                    message: "Concurrent status transition conflict".to_string(),
                    latest: annotation_record_to_dto(latest, replies, None),
                    conflicting_fields,
                    deleted: false,
                }),
            )
                .into_response()),
            ReplyMutationOutcome::Added { annotation, reply } => {
                let ann_dto = annotation_record_to_dto(annotation, replies, None);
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
                Ok((StatusCode::OK, Json(ann_dto)).into_response())
            }
        };
    }

    let patch_input = AnnotationPatchInput {
        status: Some(target_status),
        ..AnnotationPatchInput::default()
    };
    let (outcome, replies) = tokio::task::spawn_blocking(move || {
        let out = repo
            .patch_annotation_optimistic(&doc_c, &ann_c, base_rev, &patch_input, now_epoch_ms())
            .map_err(|e| ApiError::internal(format!("failed transitioning status: {e}")))?;
        let replies = repo
            .get_annotation_raw(&doc_c, &ann_c)
            .ok()
            .flatten()
            .map(|(_, r)| r)
            .unwrap_or_default();
        Ok::<_, ApiError>((out, replies))
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))??;

    match outcome {
        AnnotationMutationOutcome::NotFound => Err(ApiError::not_found(format!(
            "annotation '{annotation_id}' not found"
        ))),
        AnnotationMutationOutcome::Deleted { latest } => Ok((
            StatusCode::CONFLICT,
            Json(ConflictResponseDto {
                error: "conflict",
                message: "Annotation has already been deleted".to_string(),
                latest: annotation_record_to_dto(latest, Vec::new(), None),
                conflicting_fields: Vec::new(),
                deleted: true,
            }),
        )
            .into_response()),
        AnnotationMutationOutcome::Conflict {
            latest,
            conflicting_fields,
        } => Ok((
            StatusCode::CONFLICT,
            Json(ConflictResponseDto {
                error: "conflict",
                message: "Concurrent status transition conflict".to_string(),
                latest: annotation_record_to_dto(latest, replies, None),
                conflicting_fields,
                deleted: false,
            }),
        )
            .into_response()),
        AnnotationMutationOutcome::Updated(updated) => {
            let ann_dto = annotation_record_to_dto(updated, replies, None);
            state.collab.broadcast_room_event(
                &doc_id,
                &ann_dto.layout_name,
                &json!({ "type": "annotation.updated", "annotation": &ann_dto }),
            );
            Ok((StatusCode::OK, Json(ann_dto)).into_response())
        }
    }
}

/// `POST /openapi/v1/sessions/token` — issues a short-lived signed v2 Bearer token for host embeds.
async fn openapi_issue_session_token_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AppJson(body): AppJson<IssueSessionTokenRequest>,
) -> Result<(StatusCode, Json<IssuedSessionTokenDto>), ApiError> {
    let AuthMode::Bearer { ref secret } = state.auth_mode else {
        return Err(ApiError::bad_request(
            "Session token issuance requires XCAD_AUTH_MODE=bearer",
        ));
    };

    if identity.doc_scope.is_some() {
        return Err(AuthError::ForbiddenScope.into());
    }
    let requested_caps = CapabilitySet::from_slice(&body.capabilities);
    if requested_caps.is_empty() {
        return Err(ApiError::bad_request(
            "capabilities must contain at least one capability",
        ));
    }
    // Strictly restricted to unscoped `system:admin` callers; child tokens can never escalate
    // capabilities beyond what the caller holds and can never receive `system:admin`.
    if !identity.can_mint_session_token(requested_caps) {
        return Err(AuthError::ForbiddenCapability.into());
    }

    if body.sub.len() > 128 || body.sub.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "sub must be <= 128 UTF-8 bytes and contain no control characters",
        ));
    }
    let sub = body.sub.trim();
    if sub.is_empty() {
        return Err(ApiError::bad_request("sub must be non-empty"));
    }
    let sub = sub.to_string();
    let display_name = body
        .display_name
        .as_deref()
        .map(sanitize_display_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| sanitize_display_name(&sub));
    let role_label = body.role_label.as_deref().and_then(sanitize_role_label);
    let canonical_caps = requested_caps.to_vec();

    let doc_scope = match body.doc_scope {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ApiError::bad_request(
                    "docScope must be omitted or non-empty",
                ));
            }
            Some(trimmed.to_string())
        }
    };

    let requested_ttl_secs = match body.ttl_secs {
        None => DEFAULT_TOKEN_TTL_SECS,
        Some(0) => return Err(ApiError::bad_request("ttlSecs must be >= 1")),
        Some(n) => n.clamp(MIN_TOKEN_TTL_SECS, MAX_TOKEN_TTL_SECS),
    };
    let now_secs = state.current_unix_secs();
    let mut exp_unix_secs = now_secs.saturating_add(requested_ttl_secs);
    if let Some(parent_exp) = identity.exp_unix_secs {
        if parent_exp <= now_secs {
            return Err(AuthError::Expired.into());
        }
        exp_unix_secs = exp_unix_secs.min(parent_exp);
    }
    let ttl_secs = exp_unix_secs.saturating_sub(now_secs);
    let watermark_enforced =
        state.watermark_force || identity.watermark_enforced || body.watermark_enforced;

    let claims = BearerV2Claims {
        sub: sub.clone(),
        display_name: display_name.clone(),
        role_label: role_label.clone(),
        capabilities: canonical_caps.clone(),
        watermark_enforced,
        doc_scope: doc_scope.clone(),
    };
    let token = issue_bearer_token_v2(secret, &claims, exp_unix_secs)?;

    Ok((
        StatusCode::CREATED,
        Json(IssuedSessionTokenDto {
            token,
            token_type: "Bearer",
            expires_at_unix_secs: exp_unix_secs,
            ttl_secs,
            sub,
            display_name,
            role_label,
            capabilities: canonical_caps,
            doc_scope,
            watermark_enforced,
        }),
    ))
}

/// `GET /openapi/v1/openapi.json` — OpenAPI 3.1.0 specification for external host integration (`S-02`).
async fn openapi_spec_handler() -> Json<Value> {
    Json(build_openapi_3_1_spec())
}

#[must_use]
pub fn build_openapi_3_1_spec() -> Value {
    let mut spec = json!({
        "openapi": "3.1.0",
        "info": {
            "title": "xCAD OpenAPI v1",
            "version": "1.0.0",
            "description": "Enterprise 2D/3D CAD viewing, layout extents, review annotations, snapshots, and host embed token integration API."
        },
        "security": [{ "bearerAuth": [] }],
        "components": {
            "securitySchemes": {
                "bearerAuth": {
                    "type": "http",
                    "scheme": "bearer",
                    "bearerFormat": "xCAD-HMAC-v2"
                }
            },
            "schemas": {
                "DrawingSummary": {
                    "type": "object",
                    "required": ["docId", "title", "createdAtMs", "updatedAtMs"],
                    "properties": {
                        "docId": { "type": "string" },
                        "title": { "type": "string" },
                        "latestRevId": { "type": ["string", "null"] },
                        "createdAtMs": { "type": "integer" },
                        "updatedAtMs": { "type": "integer" },
                        "fileSizeBytes": { "type": ["integer", "null"] }
                    }
                },
                "LayoutExtents": {
                    "type": "object",
                    "required": ["layoutId", "layoutIndex", "name", "isPaper", "primCount", "conversionState", "xcfUrl"],
                    "properties": {
                        "layoutId": { "type": "string" },
                        "layoutIndex": { "type": "integer" },
                        "name": { "type": "string" },
                        "isPaper": { "type": "boolean" },
                        "primCount": { "type": "integer" },
                        "conversionState": { "type": "string" },
                        "xcfUrl": { "type": "string" },
                        "originWcs": { "type": ["array", "null"], "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                        "bboxWcs": { "type": ["array", "null"], "items": { "type": "number" }, "minItems": 4, "maxItems": 4 },
                        "insunits": { "type": ["integer", "null"] }
                    }
                },
                "AnnotationAttachment": {
                    "type": "object",
                    "properties": {
                        "snapshotHashHex": { "type": ["string", "null"] },
                        "imageUrl": { "type": ["string", "null"] },
                        "caption": { "type": ["string", "null"] }
                    }
                },
                "Annotation": {
                    "type": "object",
                    "required": ["annotationId", "docId", "layoutName", "kind", "status", "itemRev"],
                    "properties": {
                        "annotationId": { "type": "string" },
                        "docId": { "type": "string" },
                        "createdRevId": { "type": "string" },
                        "anchoredRevId": { "type": "string" },
                        "layoutName": { "type": "string" },
                        "kind": {
                            "type": "string",
                            "enum": [
                                "text", "leader-arrow", "leader-ortho",
                                "rev-cloud-rect", "rev-cloud-poly", "rev-cloud-leader",
                                "line", "arrow", "polyline",
                                "rect", "circle", "ellipse", "polygon",
                                "highlighter", "freehand", "stamp", "photo-pin"
                            ]
                        },
                        "entityHandleHex": { "type": "string" },
                        "snapshotHashHex": { "type": ["string", "null"] },
                        "attachments": {
                            "type": "array",
                            "items": { "$ref": "#/components/schemas/AnnotationAttachment" }
                        },
                        "status": { "type": "string", "enum": ["open", "replied", "resolved", "closed", "reopened"] },
                        "itemRev": { "type": "integer" }
                    }
                },
                "PaginatedDrawings": {
                    "type": "object",
                    "required": ["items", "nextCursor", "limit"],
                    "properties": {
                        "items": { "type": "array", "items": { "$ref": "#/components/schemas/DrawingSummary" } },
                        "nextCursor": { "type": ["string", "null"] },
                        "limit": { "type": "integer" }
                    }
                },
                "DrawingDetail": {
                    "type": "object",
                    "required": ["docId", "title", "revId", "revNo", "layouts"],
                    "properties": {
                        "docId": { "type": "string" },
                        "title": { "type": "string" },
                        "revId": { "type": "string" },
                        "revNo": { "type": "integer" },
                        "fileSizeBytes": { "type": ["integer", "null"] },
                        "layouts": { "type": "array", "items": { "$ref": "#/components/schemas/LayoutExtents" } }
                    }
                },
                "RevisionSummary": {
                    "type": "object",
                    "required": ["revId", "revNo", "createdAtMs"],
                    "properties": {
                        "revId": { "type": "string" },
                        "revNo": { "type": "integer" },
                        "createdAtMs": { "type": "integer" },
                        "fileSizeBytes": { "type": ["integer", "null"] }
                    }
                },
                "LayoutsResponse": {
                    "type": "object",
                    "required": ["docId", "layouts"],
                    "properties": {
                        "docId": { "type": "string" },
                        "revId": { "type": ["string", "null"] },
                        "revNo": { "type": ["integer", "null"] },
                        "layouts": { "type": "array", "items": { "$ref": "#/components/schemas/LayoutExtents" } }
                    }
                },
                "PaginatedAnnotations": {
                    "type": "object",
                    "required": ["items", "nextCursor", "limit"],
                    "properties": {
                        "items": { "type": "array", "items": { "$ref": "#/components/schemas/Annotation" } },
                        "nextCursor": { "type": ["string", "null"] },
                        "limit": { "type": "integer" }
                    }
                },
                "CreateAnnotationRequest": {
                    "type": "object",
                    "required": ["kind", "anchorWcs", "geometry"],
                    "properties": {
                        "revId": { "type": ["string", "null"] },
                        "layoutId": { "type": ["string", "null"] },
                        "layoutName": { "type": ["string", "null"] },
                        "kind": {
                            "type": "string",
                            "enum": [
                                "text", "leader-arrow", "leader-ortho",
                                "rev-cloud-rect", "rev-cloud-poly", "rev-cloud-leader",
                                "line", "arrow", "polyline",
                                "rect", "circle", "ellipse", "polygon",
                                "highlighter", "freehand", "stamp", "photo-pin"
                            ]
                        },
                        "anchorMode": { "type": "string", "enum": ["entity", "manual_wcs"] },
                        "anchorWcs": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                        "entityHandleHex": { "type": ["string", "null"] },
                        "viewportId": { "type": "integer" },
                        "entityGeomHash32": { "type": "integer" },
                        "entityBboxWcs": { "type": ["array", "null"], "items": { "type": "number" }, "minItems": 4, "maxItems": 4 },
                        "geometry": { "type": "object" },
                        "style": { "type": "object" },
                        "contentText": { "type": "string" },
                        "severity": { "type": "string" },
                        "assignee": { "type": ["string", "null"] },
                        "snapshotHashHex": { "type": ["string", "null"] },
                        "attachments": {
                            "type": "array",
                            "items": { "$ref": "#/components/schemas/AnnotationAttachment" }
                        }
                    }
                },
                "PatchAnnotationRequest": {
                    "type": "object",
                    "required": ["baseRev", "patch"],
                    "properties": {
                        "baseRev": { "type": "integer", "minimum": 1 },
                        "patch": {
                            "type": "object",
                            "properties": {
                                "attachments": {
                                    "type": "array",
                                    "items": { "$ref": "#/components/schemas/AnnotationAttachment" }
                                }
                            }
                        }
                    }
                },
                "TransitionStatusRequest": {
                    "type": "object",
                    "required": ["status", "baseRev"],
                    "properties": {
                        "status": { "type": "string", "enum": ["open", "replied", "resolved", "closed", "reopened"] },
                        "baseRev": { "type": "integer", "minimum": 1 },
                        "comment": { "type": ["string", "null"] }
                    }
                },
                "SessionTokenRequest": {
                    "type": "object",
                    "required": ["sub"],
                    "properties": {
                        "sub": { "type": "string", "minLength": 1, "maxLength": 128 },
                        "displayName": { "type": ["string", "null"] },
                        "roleLabel": { "type": ["string", "null"], "maxLength": 32 },
                        "capabilities": {
                            "type": "array",
                            "minItems": 1,
                            "items": {
                                "type": "string",
                                "enum": [
                                    "drawing:read",
                                    "drawing:upload",
                                    "drawing:delete",
                                    "drawing:export",
                                    "bookmark:manage",
                                    "annotation:create",
                                    "annotation:reply",
                                    "annotation:manage"
                                ]
                            }
                        },
                        "docScope": { "type": ["string", "null"] },
                        "watermarkEnforced": { "type": "boolean" },
                        "ttlSecs": { "type": "integer", "minimum": 60, "maximum": 3600 }
                    }
                },
                "SessionTokenResponse": {
                    "type": "object",
                    "required": ["token", "tokenType", "expiresAtUnixSecs", "ttlSecs", "sub", "capabilities", "watermarkEnforced"],
                    "properties": {
                        "token": { "type": "string" },
                        "tokenType": { "type": "string", "const": "Bearer" },
                        "expiresAtUnixSecs": { "type": "integer" },
                        "ttlSecs": { "type": "integer" },
                        "sub": { "type": "string" },
                        "displayName": { "type": "string" },
                        "roleLabel": { "type": ["string", "null"] },
                        "capabilities": {
                            "type": "array",
                            "items": {
                                "type": "string",
                                "enum": [
                                    "drawing:read",
                                    "drawing:upload",
                                    "drawing:delete",
                                    "drawing:export",
                                    "bookmark:manage",
                                    "annotation:create",
                                    "annotation:reply",
                                    "annotation:manage"
                                ]
                            }
                        },
                        "docScope": { "type": ["string", "null"] },
                        "watermarkEnforced": { "type": "boolean" }
                    }
                },
                "ConflictResponse": {
                    "type": "object",
                    "required": ["error", "message", "conflictingFields", "latest", "deleted"],
                    "properties": {
                        "error": { "type": "string" },
                        "message": { "type": "string" },
                        "conflictingFields": { "type": "array", "items": { "type": "string" } },
                        "latest": { "$ref": "#/components/schemas/Annotation" },
                        "deleted": { "type": "boolean" }
                    }
                },
                "ApiError": {
                    "type": "object",
                    "required": ["error", "message"],
                    "properties": {
                        "error": { "type": "string" },
                        "message": { "type": "string" }
                    }
                }
            }
        },
        "paths": {
            "/openapi/v1/openapi.json": {
                "get": {
                    "summary": "Retrieve OpenAPI 3.1.0 specification document",
                    "security": [],
                    "responses": {
                        "200": {
                            "description": "OpenAPI 3.1.0 JSON specification",
                            "content": { "application/json": { "schema": { "type": "object" } } }
                        }
                    }
                }
            },
            "/openapi/v1/drawings": {
                "get": {
                    "summary": "List drawings with keyset cursor pagination",
                    "parameters": [
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "minimum": 1, "maximum": 200 } },
                        { "name": "cursor", "in": "query", "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "Paginated drawings list",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/PaginatedDrawings" } } }
                        }
                    }
                },
                "post": {
                    "summary": "Upload a CAD drawing (.dwg/.dxf/.dws/.dwt + optional companion images)",
                    "requestBody": {
                        "required": true,
                        "content": {
                            "multipart/form-data": {
                                "schema": {
                                    "type": "object",
                                    "required": ["file"],
                                    "properties": {
                                        "file": { "type": "string", "format": "binary" },
                                        "images": { "type": "array", "items": { "type": "string", "format": "binary" } }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "201": {
                            "description": "Drawing uploaded and converted",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/DrawingDetail" } } }
                        }
                    }
                }
            },
            "/openapi/v1/drawings/{docId}": {
                "get": {
                    "summary": "Fetch drawing detail (optionally for a specific revId)",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "revId", "in": "query", "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "Drawing detail",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/DrawingDetail" } } }
                        }
                    }
                }
            },
            "/openapi/v1/drawings/{docId}/revisions": {
                "get": {
                    "summary": "List drawing revisions",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "Revision summaries",
                            "content": {
                                "application/json": {
                                    "schema": { "type": "array", "items": { "$ref": "#/components/schemas/RevisionSummary" } }
                                }
                            }
                        }
                    }
                },
                "post": {
                    "summary": "Upload a new revision for an existing drawing",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "multipart/form-data": {
                                "schema": {
                                    "type": "object",
                                    "required": ["file"],
                                    "properties": {
                                        "file": { "type": "string", "format": "binary" },
                                        "images": { "type": "array", "items": { "type": "string", "format": "binary" } }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "201": {
                            "description": "Revision created",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/DrawingDetail" } } }
                        }
                    }
                }
            },
            "/openapi/v1/drawings/{docId}/layouts": {
                "get": {
                    "summary": "List drawing layouts with Layout-World extents metadata",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "revId", "in": "query", "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "Layout extents metadata",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/LayoutsResponse" } } }
                        }
                    }
                }
            },
            "/openapi/v1/drawings/{docId}/annotations": {
                "get": {
                    "summary": "List annotations with keyset cursor pagination",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "minimum": 1, "maximum": 200 } },
                        { "name": "cursor", "in": "query", "schema": { "type": "string" } },
                        { "name": "layoutName", "in": "query", "schema": { "type": "string" } },
                        { "name": "layoutId", "in": "query", "schema": { "type": "string" } },
                        { "name": "status", "in": "query", "schema": { "type": "string" } },
                        { "name": "targetRevId", "in": "query", "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "Paginated annotations list",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/PaginatedAnnotations" } } }
                        }
                    }
                },
                "post": {
                    "summary": "Create a parametric review annotation",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CreateAnnotationRequest" } } }
                    },
                    "responses": {
                        "201": {
                            "description": "Annotation created",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Annotation" } } }
                        }
                    }
                }
            },
            "/openapi/v1/drawings/{docId}/annotations/{annotationId}": {
                "get": {
                    "summary": "Fetch a single annotation",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "annotationId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "Annotation record",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Annotation" } } }
                        }
                    }
                },
                "patch": {
                    "summary": "Optimistically patch annotation fields with baseRev merge",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "annotationId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/PatchAnnotationRequest" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "Annotation updated",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Annotation" } } }
                        },
                        "409": {
                            "description": "Concurrent field conflict",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ConflictResponse" } } }
                        }
                    }
                },
                "delete": {
                    "summary": "Soft-delete an annotation with capability, ownership, and document-scope checks",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "annotationId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "204": {
                            "description": "Annotation soft-deleted"
                        },
                        "401": {
                            "description": "Missing or invalid Bearer token",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ApiError" } } }
                        },
                        "403": {
                            "description": "Insufficient capability, ownership, or document scope",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ApiError" } } }
                        },
                        "404": {
                            "description": "Annotation not found or already deleted",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ApiError" } } }
                        },
                        "409": {
                            "description": "Concurrent deletion or tombstone mutation conflict",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ConflictResponse" } } }
                        }
                    }
                }
            },
            "/openapi/v1/drawings/{docId}/annotations/{annotationId}/status": {
                "post": {
                    "summary": "Transition annotation review status with capability guard",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "annotationId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/TransitionStatusRequest" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "Annotation status updated",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Annotation" } } }
                        },
                        "409": {
                            "description": "Concurrent status transition conflict",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ConflictResponse" } } }
                        }
                    }
                }
            },
            "/openapi/v1/drawings/{docId}/snapshots/{snapshotHashHex}": {
                "get": {
                    "summary": "Read an archived vol=3 review snapshot image",
                    "parameters": [
                        { "name": "docId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "snapshotHashHex", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "Snapshot image bytes",
                            "content": { "image/png": { "schema": { "type": "string", "format": "binary" } } }
                        }
                    }
                }
            },
            "/openapi/v1/sessions/token": {
                "post": {
                    "summary": "Issue a short-lived signed v2 Bearer token for host iframe embeds (system:admin only)",
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/SessionTokenRequest" } } }
                    },
                    "responses": {
                        "201": {
                            "description": "Short-lived session token issued",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/SessionTokenResponse" } } }
                        },
                        "403": {
                            "description": "system:admin capability required or requested capability escalation denied",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ApiError" } } }
                        }
                    }
                }
            }
        }
    });

    if let Some(schemas) = spec["components"]["schemas"].as_object_mut() {
        schemas.insert(
            "ConversionLayoutSummary".to_string(),
            json!({
                "type": "object",
                "required": ["layoutIndex", "layoutNickName", "layoutGlobalName", "layoutHandleHex", "isPaper"],
                "properties": {
                    "layoutIndex": { "type": "integer" },
                    "layoutNickName": { "type": "string" },
                    "layoutGlobalName": { "type": "string" },
                    "layoutHandleHex": { "type": "string" },
                    "isPaper": { "type": "boolean" }
                }
            }),
        );
        schemas.insert(
            "ConversionArtifact".to_string(),
            json!({
                "type": "object",
                "required": [
                    "artifactId", "layoutIndex", "layoutNickName", "layoutGlobalName",
                    "layoutHandleHex", "isPaper", "xcfMode", "encoderVersion",
                    "primCount", "tileCount", "inlineRasterCount", "searchRunCount",
                    "byteLen", "etag", "xcfUrl"
                ],
                "properties": {
                    "artifactId": { "type": "string" },
                    "layoutIndex": { "type": "integer" },
                    "layoutNickName": { "type": "string" },
                    "layoutGlobalName": { "type": "string" },
                    "layoutHandleHex": { "type": "string" },
                    "isPaper": { "type": "boolean" },
                    "xcfMode": { "type": "string", "enum": ["compact", "progressive-archive"] },
                    "encoderVersion": { "type": "integer" },
                    "primCount": { "type": "integer" },
                    "tileCount": { "type": "integer" },
                    "inlineRasterCount": { "type": "integer" },
                    "searchRunCount": { "type": "integer" },
                    "byteLen": { "type": "integer" },
                    "etag": { "type": "string" },
                    "xcfUrl": { "type": "string" }
                }
            }),
        );
        schemas.insert(
            "ConversionJob".to_string(),
            json!({
                "type": "object",
                "required": [
                    "jobId", "status", "scope", "includeSearch",
                    "sourceFilename", "createdAtMs", "layouts", "artifacts"
                ],
                "properties": {
                    "jobId": { "type": "string" },
                    "status": { "type": "string", "enum": ["queued", "running", "succeeded", "failed"] },
                    "scope": { "type": "string", "enum": ["single", "all"] },
                    "requestedLayout": { "type": ["string", "null"] },
                    "includeSearch": { "type": "boolean" },
                    "extData": { "type": ["string", "null"] },
                    "sourceFilename": { "type": "string" },
                    "sourceFormat": { "type": ["string", "null"] },
                    "errorMessage": { "type": ["string", "null"] },
                    "createdAtMs": { "type": "integer" },
                    "startedAtMs": { "type": ["integer", "null"] },
                    "finishedAtMs": { "type": ["integer", "null"] },
                    "layouts": { "type": "array", "items": { "$ref": "#/components/schemas/ConversionLayoutSummary" } },
                    "artifacts": { "type": "array", "items": { "$ref": "#/components/schemas/ConversionArtifact" } }
                }
            }),
        );
    }

    if let Some(paths) = spec["paths"].as_object_mut() {
        paths.insert(
            "/openapi/v1/conversions".to_string(),
            json!({
                "post": {
                    "summary": "Submit an asynchronous CAD-to-standalone-XCF conversion job",
                    "requestBody": {
                        "required": true,
                        "content": {
                            "multipart/form-data": {
                                "schema": {
                                    "type": "object",
                                    "required": ["file"],
                                    "properties": {
                                        "file": { "type": "string", "format": "binary" },
                                        "fileStream": { "type": "string", "format": "binary" },
                                        "images": { "type": "array", "items": { "type": "string", "format": "binary" } },
                                        "scope": { "type": "string", "enum": ["single", "all"], "default": "single" },
                                        "layout": { "type": "string" },
                                        "includeSearch": { "type": "boolean", "default": true },
                                        "notifyUrl": { "type": "string", "format": "uri" },
                                        "extData": { "type": "string" }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "202": {
                            "description": "Conversion job queued",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ConversionJob" } } }
                        },
                        "400": {
                            "description": "Invalid request or SSRF policy blocked notifyUrl",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ApiError" } } }
                        }
                    }
                }
            }),
        );
        paths.insert(
            "/openapi/v1/conversions/{jobId}".to_string(),
            json!({
                "get": {
                    "summary": "Poll asynchronous conversion job status and standalone .xcf artifact manifest",
                    "parameters": [
                        { "name": "jobId", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "Conversion job status and artifacts",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ConversionJob" } } }
                        },
                        "404": {
                            "description": "Conversion job not found",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ApiError" } } }
                        }
                    }
                }
            }),
        );
        paths.insert(
            "/openapi/v1/conversions/{jobId}/artifacts/{artifactId}".to_string(),
            json!({
                "get": {
                    "summary": "Download a self-contained .xcf conversion artifact with HTTP Range and ETag support",
                    "parameters": [
                        { "name": "jobId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "artifactId", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "exp", "in": "query", "schema": { "type": "integer" } },
                        { "name": "sig", "in": "query", "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "Full standalone .xcf binary payload",
                            "content": { "application/octet-stream": { "schema": { "type": "string", "format": "binary" } } }
                        },
                        "206": {
                            "description": "Partial byte-range slice of a standalone .xcf payload",
                            "content": { "application/octet-stream": { "schema": { "type": "string", "format": "binary" } } }
                        },
                        "304": { "description": "Not Modified (ETag match)" },
                        "416": {
                            "description": "Requested Range Not Satisfiable",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ApiError" } } }
                        }
                    }
                }
            }),
        );
    }

    spec
}

/// `DELETE /openapi/v1/drawings/{doc_id}/annotations/{annotation_id}`
async fn openapi_delete_annotation_handler(
    state: State<AppState>,
    identity: Extension<SessionIdentity>,
    path: AxumPath<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let _ = annotations::delete_annotation_handler(state, identity, path).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Mounts the `/openapi/v1/*` route family onto the shared Axum router.
pub(crate) fn mount_openapi_routes(router: Router<AppState>) -> Router<AppState> {
    router
        .route("/openapi/v1/openapi.json", get(openapi_spec_handler))
        .route(
            "/openapi/v1/drawings",
            get(openapi_list_drawings_handler).post(crate::upload_drawing_handler),
        )
        .route(
            "/openapi/v1/drawings/{doc_id}",
            get(crate::get_drawing_handler),
        )
        .route(
            "/openapi/v1/drawings/{doc_id}/revisions",
            get(crate::list_revisions_handler).post(crate::upload_revision_handler),
        )
        .route(
            "/openapi/v1/drawings/{doc_id}/layouts",
            get(openapi_list_layouts_handler),
        )
        .route(
            "/openapi/v1/drawings/{doc_id}/annotations",
            get(openapi_list_annotations_handler).post(annotations::create_annotation_handler),
        )
        .route(
            "/openapi/v1/drawings/{doc_id}/annotations/{annotation_id}",
            get(annotations::get_annotation_handler)
                .patch(annotations::patch_annotation_handler)
                .delete(openapi_delete_annotation_handler),
        )
        .route(
            "/openapi/v1/drawings/{doc_id}/annotations/{annotation_id}/status",
            post(openapi_transition_annotation_status_handler),
        )
        .route(
            "/openapi/v1/drawings/{doc_id}/snapshots/{snapshot_hash_hex}",
            get(annotations::get_snapshot_handler),
        )
        .route(
            "/openapi/v1/conversions",
            post(crate::conversions::create_conversion_handler),
        )
        .route(
            "/openapi/v1/conversions/{job_id}",
            get(crate::conversions::get_conversion_job_handler),
        )
        .route(
            "/openapi/v1/conversions/{job_id}/artifacts/{artifact_id}",
            get(crate::conversions::download_conversion_artifact_handler),
        )
        .route(
            "/openapi/v1/sessions/token",
            post(openapi_issue_session_token_handler),
        )
}
