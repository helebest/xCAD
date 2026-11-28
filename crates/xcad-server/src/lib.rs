pub mod auth;
pub mod converter;

use crate::auth::{authorize_header, now_unix_secs, AuthMode};
use crate::converter::{ConvertError, DrawingConverter, SandboxVectorizerConverter};
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use flate2::{write::GzEncoder, Compression};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::{NamedTempFile, TempDir};
use tokio::sync::Semaphore;
use uuid::Uuid;
use xcad_core::XCF_PROTOCOL_VERSION;
use xcad_storage::{
    NewDocumentInput, NewLayoutInput, NewRevisionInput, PackStore, StorageError, StorageRepo,
    VolumeKind, XcpkCodec,
};

/// Maximum multipart HTTP request body size (105 MiB to allow multipart boundary overhead).
pub const MAX_MULTIPART_BODY_BYTES: usize = 105 * 1024 * 1024;
/// Maximum allowed uploaded drawing file size (100 MiB).
pub const MAX_UPLOAD_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// Default concurrency limit for drawing conversion tasks.
pub const DEFAULT_MAX_CONCURRENCY: usize = 4;

/// Configuration for building an `xcad-server` application instance.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub data_dir: PathBuf,
    pub auth_mode: AuthMode,
    pub max_concurrent_conversions: usize,
    pub max_upload_bytes: u64,
}

impl ServerConfig {
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            auth_mode: AuthMode::Open,
            max_concurrent_conversions: DEFAULT_MAX_CONCURRENCY,
            max_upload_bytes: MAX_UPLOAD_FILE_BYTES,
        }
    }
}

/// Shared runtime state for `xcad-server` handlers.
#[derive(Clone)]
pub struct AppState {
    pub repo: Arc<StorageRepo>,
    pub pack: Arc<PackStore>,
    pub converter: Arc<dyn DrawingConverter>,
    pub convert_semaphore: Arc<Semaphore>,
    pub auth_mode: AuthMode,
    pub max_upload_bytes: u64,
    _ephemeral_dir: Option<Arc<TempDir>>,
}

impl AppState {
    /// Initializes storage and converter state from `ServerConfig`.
    pub fn from_config(
        config: ServerConfig,
        converter: Arc<dyn DrawingConverter>,
    ) -> Result<Self, StorageError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let db_path = config.data_dir.join("xcad_meta.sqlite3");
        let pack_dir = config.data_dir.join("packs");
        let repo = Arc::new(StorageRepo::open(db_path)?);
        let pack = Arc::new(PackStore::open(pack_dir)?);
        let permits = config.max_concurrent_conversions.max(1);
        Ok(Self {
            repo,
            pack,
            converter,
            convert_semaphore: Arc::new(Semaphore::new(permits)),
            auth_mode: config.auth_mode,
            max_upload_bytes: config.max_upload_bytes,
            _ephemeral_dir: None,
        })
    }
}

/// JSON payload returned by `GET /healthz` and `GET /api/v1/health`.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: &'static str,
    pub engine: &'static str,
    pub xcf_version: u16,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutDto {
    pub layout_id: String,
    pub layout_index: i64,
    pub name: String,
    pub is_paper: bool,
    pub prim_count: u32,
    pub xcf_raw_len: u64,
    pub xcf_stored_len: u64,
    pub etag: String,
    pub xcf_url: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawingSummaryDto {
    pub doc_id: String,
    pub title: String,
    pub latest_rev_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawingDetailDto {
    pub doc_id: String,
    pub title: String,
    pub rev_id: Option<String>,
    pub rev_no: Option<i64>,
    pub source_sha256: Option<String>,
    pub source_format: Option<String>,
    pub status: Option<String>,
    pub created_at_ms: i64,
    pub layouts: Vec<LayoutDto>,
}

#[derive(Serialize)]
struct ApiErrorBody {
    error: &'static str,
    message: String,
}

struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: "bad_request",
            message: message.into(),
        }
    }

    fn payload_too_large(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: "payload_too_large",
            message: message.into(),
        }
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            code: "not_found",
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal_error",
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ApiErrorBody {
                error: self.code,
                message: self.message,
            }),
        )
            .into_response()
    }
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

async fn health_handler() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        engine: "xcad",
        xcf_version: XCF_PROTOCOL_VERSION,
    })
}

async fn auth_middleware(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if req.method() == Method::OPTIONS || path == "/healthz" || path == "/api/v1/health" {
        return next.run(req).await;
    }

    let auth_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    if let Err(err) = authorize_header(&state.auth_mode, auth_header, now_unix_secs()) {
        return err.into_response();
    }

    next.run(req).await
}

async fn cors_layer(req: Request, next: Next) -> Response {
    let mut response = if req.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };

    let headers = response.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Authorization, Content-Type, If-None-Match, Accept"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("ETag"),
    );
    response
}

fn map_multipart_error(err: axum::extract::multipart::MultipartError, context: &str) -> ApiError {
    if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
        ApiError::payload_too_large(format!("{context}: {err}"))
    } else {
        ApiError::bad_request(format!("{context}: {err}"))
    }
}

async fn upload_drawing_handler(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<DrawingDetailDto>), ApiError> {
    let mut uploaded_file: Option<(String, NamedTempFile, String, u64)> = None;

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| map_multipart_error(e, "malformed multipart payload"))?
    {
        let field_name = field.name().unwrap_or("");
        if field_name != "file" && field_name != "drawing" {
            continue;
        }
        let filename = field
            .file_name()
            .map(ToOwned::to_owned)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "untitled.dxf".to_string());

        let mut tmp = NamedTempFile::new()
            .map_err(|e| ApiError::internal(format!("failed to create upload temp file: {e}")))?;
        let mut hasher = Sha256::new();
        let mut total_bytes: u64 = 0;

        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| map_multipart_error(e, "failed reading multipart chunk"))?
        {
            total_bytes = total_bytes
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| ApiError::payload_too_large("upload size overflow"))?;
            if total_bytes > state.max_upload_bytes {
                return Err(ApiError::payload_too_large(format!(
                    "uploaded file exceeds limit of {} bytes",
                    state.max_upload_bytes
                )));
            }
            hasher.update(&chunk);
            tmp.write_all(&chunk)
                .map_err(|e| ApiError::internal(format!("failed writing upload temp file: {e}")))?;
        }
        tmp.flush()
            .map_err(|e| ApiError::internal(format!("failed flushing upload temp file: {e}")))?;

        if total_bytes == 0 {
            return Err(ApiError::bad_request("uploaded file is empty"));
        }

        let sha256_hex = hex::encode(hasher.finalize());
        uploaded_file = Some((filename, tmp, sha256_hex, total_bytes));
        break;
    }

    let Some((filename, tmp_file, source_sha256, _total_bytes)) = uploaded_file else {
        return Err(ApiError::bad_request(
            "multipart request must include a non-empty 'file' field",
        ));
    };

    let permit = state
        .convert_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| ApiError::internal("conversion concurrency limiter closed"))?;

    let pack = Arc::clone(&state.pack);
    let repo = Arc::clone(&state.repo);
    let converter = Arc::clone(&state.converter);

    let detail = tokio::task::spawn_blocking(move || -> Result<DrawingDetailDto, ApiError> {
        let _permit = permit;
        let src_path = tmp_file.path();

        let converted = converter
            .convert(&filename, src_path)
            .map_err(|e| match e {
                ConvertError::BadInput(msg) => ApiError::bad_request(msg),
                ConvertError::Internal(msg) => ApiError::internal(msg),
            })?;

        if converted.layouts.is_empty() {
            return Err(ApiError::internal("converter produced zero layouts"));
        }

        let src_slice = pack
            .append_file_raw(VolumeKind::Source, src_path)
            .map_err(|e| ApiError::internal(format!("failed persisting source pack: {e}")))?;

        let doc_id = Uuid::new_v4().to_string();
        let rev_id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();

        let mut layout_inputs = Vec::with_capacity(converted.layouts.len());
        let mut layout_dtos = Vec::with_capacity(converted.layouts.len());

        for (idx, lay) in converted.layouts.into_iter().enumerate() {
            let xcf_slice = pack
                .append_zstd(VolumeKind::Xcf2d, &lay.xcf_raw_bytes, 3)
                .map_err(|e| ApiError::internal(format!("failed persisting XCF pack: {e}")))?;
            let layout_id = Uuid::new_v4().to_string();
            let base_etag = format!("{:016x}", xcf_slice.checksum_xxh3);

            layout_inputs.push(NewLayoutInput {
                layout_id: layout_id.clone(),
                rev_id: rev_id.clone(),
                layout_index: idx as i64,
                name: lay.name.clone(),
                is_paper: lay.is_paper,
                xcf_vol_seq: xcf_slice.vol_seq,
                xcf_offset: xcf_slice.offset,
                xcf_stored_len: xcf_slice.stored_len,
                xcf_raw_len: xcf_slice.raw_len,
                etag: base_etag.clone(),
                prim_count: lay.prim_count,
            });

            layout_dtos.push(LayoutDto {
                xcf_url: format!("/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf"),
                layout_id,
                layout_index: idx as i64,
                name: lay.name,
                is_paper: lay.is_paper,
                prim_count: lay.prim_count,
                xcf_raw_len: xcf_slice.raw_len,
                xcf_stored_len: xcf_slice.stored_len,
                etag: base_etag,
            });
        }

        let doc_input = NewDocumentInput {
            doc_id: doc_id.clone(),
            title: filename.clone(),
            created_at_ms: now_ms,
        };
        let rev_input = NewRevisionInput {
            rev_id: rev_id.clone(),
            doc_id: doc_id.clone(),
            rev_no: 1,
            source_sha256: source_sha256.clone(),
            source_format: converted.source_format.clone(),
            source_vol_seq: src_slice.vol_seq,
            source_offset: src_slice.offset,
            source_stored_len: src_slice.stored_len,
            status: "ready".to_string(),
            created_at_ms: now_ms,
        };

        repo.insert_document_bundle(&doc_input, &rev_input, &layout_inputs)
            .map_err(|e| ApiError::internal(format!("failed persisting metadata: {e}")))?;

        Ok(DrawingDetailDto {
            doc_id,
            title: filename,
            rev_id: Some(rev_id),
            rev_no: Some(1),
            source_sha256: Some(source_sha256),
            source_format: Some(converted.source_format),
            status: Some("ready".to_string()),
            created_at_ms: now_ms,
            layouts: layout_dtos,
        })
    })
    .await
    .map_err(|e| ApiError::internal(format!("conversion worker panicked or cancelled: {e}")))??;

    Ok((StatusCode::CREATED, Json(detail)))
}

async fn list_drawings_handler(
    State(state): State<AppState>,
) -> Result<Json<Vec<DrawingSummaryDto>>, ApiError> {
    let repo = Arc::clone(&state.repo);
    let items = tokio::task::spawn_blocking(move || repo.list_documents())
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
        .map_err(|e| ApiError::internal(format!("failed listing documents: {e}")))?;

    let dtos = items
        .into_iter()
        .map(|d| DrawingSummaryDto {
            doc_id: d.doc_id,
            title: d.title,
            latest_rev_id: d.latest_rev_id,
            created_at_ms: d.created_at_ms,
            updated_at_ms: d.updated_at_ms,
        })
        .collect();
    Ok(Json(dtos))
}

async fn get_drawing_handler(
    State(state): State<AppState>,
    AxumPath(doc_id): AxumPath<String>,
) -> Result<Json<DrawingDetailDto>, ApiError> {
    let repo = Arc::clone(&state.repo);
    let doc_id_clone = doc_id.clone();
    let detail = tokio::task::spawn_blocking(move || repo.get_document_detail(&doc_id_clone))
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
        .map_err(|e| ApiError::internal(format!("failed fetching document: {e}")))?;

    let Some(detail) = detail else {
        return Err(ApiError::not_found(format!("drawing '{doc_id}' not found")));
    };

    let layouts = detail
        .layouts
        .into_iter()
        .map(|l| LayoutDto {
            xcf_url: format!(
                "/api/v1/drawings/{}/layouts/{}/xcf",
                detail.document.doc_id, l.layout_id
            ),
            layout_id: l.layout_id,
            layout_index: l.layout_index,
            name: l.name,
            is_paper: l.is_paper,
            prim_count: l.prim_count,
            xcf_raw_len: l.xcf_raw_len,
            xcf_stored_len: l.xcf_stored_len,
            etag: l.etag,
        })
        .collect();

    Ok(Json(DrawingDetailDto {
        doc_id: detail.document.doc_id,
        title: detail.document.title,
        rev_id: detail.revision.as_ref().map(|r| r.rev_id.clone()),
        rev_no: detail.revision.as_ref().map(|r| r.rev_no),
        source_sha256: detail.revision.as_ref().map(|r| r.source_sha256.clone()),
        source_format: detail.revision.as_ref().map(|r| r.source_format.clone()),
        status: detail.revision.as_ref().map(|r| r.status.clone()),
        created_at_ms: detail.document.created_at_ms,
        layouts,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NegotiatedEncoding {
    Zstd,
    Gzip,
    Identity,
}

impl NegotiatedEncoding {
    fn etag_suffix(self) -> &'static str {
        match self {
            Self::Zstd => "zstd",
            Self::Gzip => "gzip",
            Self::Identity => "raw",
        }
    }

    fn content_encoding(self) -> Option<&'static str> {
        match self {
            Self::Zstd => Some("zstd"),
            Self::Gzip => Some("gzip"),
            Self::Identity => None,
        }
    }
}

fn negotiate_encoding(accept_encoding: Option<&str>) -> NegotiatedEncoding {
    let Some(raw) = accept_encoding else {
        return NegotiatedEncoding::Identity;
    };
    let mut zstd_q: Option<f32> = None;
    let mut gzip_q: Option<f32> = None;

    for part in raw.split(',') {
        let mut segments = part.trim().split(';');
        let Some(name) = segments.next().map(|s| s.trim().to_ascii_lowercase()) else {
            continue;
        };
        let mut q = 1.0f32;
        for param in segments {
            let trimmed = param.trim();
            if let Some(val) = trimmed
                .strip_prefix("q=")
                .or_else(|| trimmed.strip_prefix("Q="))
            {
                if let Ok(parsed) = val.trim().parse::<f32>() {
                    q = parsed.clamp(0.0, 1.0);
                }
            }
        }
        match name.as_str() {
            "zstd" => zstd_q = Some(q),
            "gzip" => gzip_q = Some(q),
            _ => {}
        }
    }

    let zq = zstd_q.unwrap_or(0.0);
    let gq = gzip_q.unwrap_or(0.0);
    if zq > 0.0 && zq >= gq {
        NegotiatedEncoding::Zstd
    } else if gq > 0.0 {
        NegotiatedEncoding::Gzip
    } else {
        NegotiatedEncoding::Identity
    }
}

fn if_none_match_matches(header_val: Option<&str>, strong_etag: &str) -> bool {
    let Some(raw) = header_val else {
        return false;
    };
    let target = strong_etag.strip_prefix("W/").unwrap_or(strong_etag);
    raw.split(',').any(|candidate| {
        let trimmed = candidate.trim();
        trimmed == "*" || trimmed.strip_prefix("W/").unwrap_or(trimmed) == target
    })
}

async fn get_layout_xcf_handler(
    State(state): State<AppState>,
    AxumPath((doc_id, layout_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let repo = Arc::clone(&state.repo);
    let doc_id_c = doc_id.clone();
    let layout_id_c = layout_id.clone();

    let layout =
        tokio::task::spawn_blocking(move || repo.get_layout_for_document(&doc_id_c, &layout_id_c))
            .await
            .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
            .map_err(|e| ApiError::internal(format!("failed loading layout metadata: {e}")))?;

    let Some(layout) = layout else {
        return Err(ApiError::not_found(format!(
            "layout '{layout_id}' for drawing '{doc_id}' not found"
        )));
    };

    let accept_encoding = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok());
    let encoding = negotiate_encoding(accept_encoding);
    let strong_etag = format!("\"{}-{}\"", layout.etag, encoding.etag_suffix());

    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok());
    if if_none_match_matches(if_none_match, &strong_etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        let h = resp.headers_mut();
        h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        if let Ok(etag_val) = HeaderValue::from_str(&strong_etag) {
            h.insert(header::ETAG, etag_val);
        }
        return Ok(resp);
    }

    let pack = Arc::clone(&state.pack);
    let vol_seq = layout.xcf_vol_seq;
    let offset = layout.xcf_offset;
    let payload = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiError> {
        let (hdr, stored) = pack
            .read_slice_at(VolumeKind::Xcf2d, vol_seq, offset)
            .map_err(|e| ApiError::internal(format!("failed reading XCF pack slice: {e}")))?;
        let stored_codec = XcpkCodec::from_u8(hdr.codec)
            .map_err(|e| ApiError::internal(format!("invalid XCF pack codec: {e}")))?;

        match (encoding, stored_codec) {
            // Zero-recompress passthrough when stored as XCPK Zstd and client accepts zstd.
            (NegotiatedEncoding::Zstd, XcpkCodec::Zstd) => Ok(stored),
            (NegotiatedEncoding::Zstd, XcpkCodec::Raw) => zstd::bulk::compress(&stored, 3)
                .map_err(|e| ApiError::internal(format!("zstd compress failed: {e}"))),
            (NegotiatedEncoding::Identity, XcpkCodec::Raw) => Ok(stored),
            (NegotiatedEncoding::Identity, XcpkCodec::Zstd) => {
                let raw_cap = usize::try_from(hdr.raw_len)
                    .map_err(|_| ApiError::internal("XCF raw length overflow"))?;
                zstd::bulk::decompress(&stored, raw_cap)
                    .map_err(|e| ApiError::internal(format!("zstd decompress failed: {e}")))
            }
            (NegotiatedEncoding::Gzip, _) => {
                let raw = match stored_codec {
                    XcpkCodec::Raw => stored,
                    XcpkCodec::Zstd => {
                        let raw_cap = usize::try_from(hdr.raw_len)
                            .map_err(|_| ApiError::internal("XCF raw length overflow"))?;
                        zstd::bulk::decompress(&stored, raw_cap).map_err(|e| {
                            ApiError::internal(format!("zstd decompress failed: {e}"))
                        })?
                    }
                };
                let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
                encoder
                    .write_all(&raw)
                    .map_err(|e| ApiError::internal(format!("gzip encode failed: {e}")))?;
                encoder
                    .finish()
                    .map_err(|e| ApiError::internal(format!("gzip finish failed: {e}")))
            }
        }
    })
    .await
    .map_err(|e| ApiError::internal(format!("pack reader task failed: {e}")))??;

    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::VARY, "Accept-Encoding")
        .header(header::ETAG, &strong_etag)
        .header(header::CACHE_CONTROL, "private, max-age=0, must-revalidate");

    if let Some(ce) = encoding.content_encoding() {
        resp = resp.header(header::CONTENT_ENCODING, ce);
    }

    resp.body(Body::from(payload))
        .map_err(|e| ApiError::internal(format!("failed constructing HTTP response: {e}")))
}

/// Builds the Axum router with explicit `AppState`.
/// CORS middleware is mounted outermost (last `.layer(...)`) so `OPTIONS` preflight never hits auth `401`.
pub fn build_app_router_with_state(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(health_handler))
        .route("/api/v1/health", get(health_handler))
        .route(
            "/api/v1/drawings",
            get(list_drawings_handler).post(upload_drawing_handler),
        )
        .route("/api/v1/drawings/{doc_id}", get(get_drawing_handler))
        .route(
            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf",
            get(get_layout_xcf_handler),
        )
        .layer(DefaultBodyLimit::max(MAX_MULTIPART_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        .layer(middleware::from_fn(cors_layer))
        .with_state(state)
}

/// Builds the Axum router from `ServerConfig` using the real `SandboxVectorizerConverter`.
pub fn build_app_router_with_config(config: ServerConfig) -> Result<Router, StorageError> {
    let state = AppState::from_config(config, Arc::new(SandboxVectorizerConverter::default()))?;
    Ok(build_app_router_with_state(state))
}

/// Builds a default ephemeral `xcad-server` router in open mode (cleans up its temp directory on drop).
pub fn build_app_router() -> Router {
    let Ok(tmp_dir) = TempDir::new() else {
        return Router::new()
            .route("/healthz", get(health_handler))
            .route("/api/v1/health", get(health_handler))
            .layer(middleware::from_fn(cors_layer));
    };
    let config = ServerConfig::new(tmp_dir.path());
    match AppState::from_config(config, Arc::new(SandboxVectorizerConverter::default())) {
        Ok(mut state) => {
            state._ephemeral_dir = Some(Arc::new(tmp_dir));
            build_app_router_with_state(state)
        }
        Err(_) => Router::new()
            .route("/healthz", get(health_handler))
            .route("/api/v1/health", get(health_handler))
            .layer(middleware::from_fn(cors_layer)),
    }
}
