use crate::AppState;
use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode},
    response::{IntoResponse, Response},
};
use flate2::{write::GzEncoder, Compression};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;
use xxhash_rust::xxh3::xxh3_64;

const CSP_HEADER: HeaderName = HeaderName::from_static("content-security-policy");
const CORP_HEADER: HeaderName = HeaderName::from_static("cross-origin-resource-policy");

#[derive(Clone)]
struct CachedSdkBundle {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    raw_bytes: Bytes,
    raw_etag: String,
    gzip_bytes: Option<Bytes>,
    gzip_etag: String,
}

static SDK_BUNDLE_CACHE: OnceLock<Mutex<Option<CachedSdkBundle>>> = OnceLock::new();

fn load_cached_sdk_bundle(path: PathBuf) -> Option<CachedSdkBundle> {
    let meta = std::fs::metadata(&path).ok()?;
    let modified = meta.modified().ok();
    let len = meta.len();

    let cache = SDK_BUNDLE_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some(entry) = guard.as_ref() {
            if entry.path == path && entry.modified == modified && entry.len == len {
                return Some(entry.clone());
            }
        }
    }

    let raw = std::fs::read(&path).ok()?;
    let hash = xxh3_64(&raw);
    let raw_etag = format!("\"xcad-sdk-{hash:016x}\"");
    let gzip_etag = format!("\"xcad-sdk-{hash:016x}-gzip\"");
    let gzip_bytes = {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        if enc.write_all(&raw).is_ok() {
            enc.finish().ok().map(Bytes::from)
        } else {
            None
        }
    };

    let bundle = CachedSdkBundle {
        path,
        modified,
        len,
        raw_bytes: Bytes::from(raw),
        raw_etag,
        gzip_bytes,
        gzip_etag,
    };
    if let Ok(mut guard) = cache.lock() {
        *guard = Some(bundle.clone());
    }
    Some(bundle)
}

/// Resolves the standalone single-file `XCadSDK.js` UMD bundle path in priority order:
/// 1. Explicit `XCAD_SDK_UMD_PATH` override (when configured and existing as a file)
/// 2. `<static_dir>/statics/XCadSDK.js` (when `static_dir` is configured and the file exists)
/// 3. Workspace `<base_dir>/packages/xcad-sdk/dist/umd/XCadSDK.js`
#[must_use]
pub fn resolve_sdk_umd_path(
    explicit_path: Option<&Path>,
    static_root: Option<&Path>,
    base_dir: &Path,
) -> Option<PathBuf> {
    if let Some(p) = explicit_path {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Some(root) = static_root {
        let candidate = root.join("statics").join("XCadSDK.js");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let workspace_candidate = base_dir
        .join("packages")
        .join("xcad-sdk")
        .join("dist")
        .join("umd")
        .join("XCadSDK.js");
    if workspace_candidate.is_file() {
        return Some(workspace_candidate);
    }
    None
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    let Some(raw) = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    raw.split(',').any(|item| {
        let mut parts = item.trim().split(';');
        let enc = parts.next().unwrap_or("").trim();
        if !enc.eq_ignore_ascii_case("gzip") {
            return false;
        }
        // Reject explicit q=0 opt-out.
        for param in parts {
            let trimmed = param.trim();
            if let Some(q) = trimmed
                .strip_prefix("q=")
                .or_else(|| trimmed.strip_prefix("Q="))
            {
                if q.trim().parse::<f32>().ok().is_some_and(|v| v <= 0.0) {
                    return false;
                }
            }
        }
        true
    })
}

fn etag_matches_if_none_match(headers: &HeaderMap, quoted_etag: &str) -> bool {
    let Some(raw) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    raw.split(',').any(|tok| {
        let t = tok.trim();
        t == "*" || t == quoted_etag || t.strip_prefix("W/") == Some(quoted_etag)
    })
}

/// Serves `GET` / `HEAD` `/statics/XCadSDK.js` for cross-origin `<script>` embedding.
///
/// Exempt from `Authorization: Bearer` even in `XCAD_AUTH_MODE=bearer` because browser `<script>`
/// tags cannot attach custom auth headers. Supports `ETag` (`304 Not Modified`), optional `gzip`
/// compression, and `Cross-Origin-Resource-Policy: cross-origin` (+ CORS `*` via `cors_layer`).
pub(crate) async fn serve_standalone_sdk_handler(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let is_head = method == Method::HEAD;
    let use_gzip = accepts_gzip(&headers);
    let explicit_sdk = state.sdk_umd_path.clone();
    let static_root = state.static_root.clone();

    let resolved_bundle = tokio::task::spawn_blocking(move || -> Option<CachedSdkBundle> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let path = resolve_sdk_umd_path(
            explicit_sdk.as_deref().map(PathBuf::as_path),
            static_root.as_deref().map(PathBuf::as_path),
            &cwd,
        )
        .or_else(|| {
            let manifest_workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
            resolve_sdk_umd_path(None, None, &manifest_workspace)
        })?;
        load_cached_sdk_bundle(path)
    })
    .await;

    let bundle = match resolved_bundle {
        Ok(Some(bundle)) => bundle,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };

    // RFC 9110 §8.8.3.3: distinct strong ETags for identity vs gzip representations.
    let (encoded_gzip, quoted_etag, payload) = match (use_gzip, bundle.gzip_bytes) {
        (true, Some(gz)) => (true, bundle.gzip_etag.as_str(), gz),
        _ => (false, bundle.raw_etag.as_str(), bundle.raw_bytes),
    };

    if etag_matches_if_none_match(&headers, quoted_etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(v) = HeaderValue::from_str(quoted_etag) {
            resp.headers_mut().insert(header::ETAG, v);
        }
        resp.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=300"),
        );
        resp.headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        resp.headers_mut()
            .insert(CORP_HEADER, HeaderValue::from_static("cross-origin"));
        return resp;
    }

    let content_len = payload.len();
    let body = if is_head {
        Body::empty()
    } else {
        Body::from(payload)
    };

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )
        .header(header::CACHE_CONTROL, "public, max-age=300")
        .header(header::VARY, "Accept-Encoding")
        .header(CORP_HEADER, "cross-origin")
        .header(header::CONTENT_LENGTH, content_len.to_string())
        .header(header::ETAG, quoted_etag);
    if encoded_gzip {
        builder = builder.header(header::CONTENT_ENCODING, "gzip");
    }
    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Resolves the static frontend directory from `XCAD_STATIC_DIR` (if set and non-empty),
/// falling back to `<base_dir>/web-dist` when that directory exists (`S-01`).
#[must_use]
pub fn resolve_static_dir(explicit_env: Option<&str>, base_dir: &Path) -> Option<PathBuf> {
    if let Some(raw) = explicit_env {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    let default_dist = base_dir.join("web-dist");
    if default_dist.is_dir() {
        Some(default_dist)
    } else {
        None
    }
}

/// Validates and normalizes `XCAD_EMBED_ALLOWED_ORIGINS` / `XCAD_CORS_ALLOWED_ORIGINS` entries
/// for `GET /api/v1/session`, CORS allowlisting, and `Content-Security-Policy: frame-ancestors` (`S-02`).
/// Accepts schemes case-insensitively (`http://`, `https://`), lowercases scheme and host, and
/// strips explicit default ports (`:80` for `http`, `:443` for `https`).
#[must_use]
pub fn sanitize_embed_allowed_origins(origins: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in origins {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        let has_unsafe_char = trimmed.bytes().any(|b| {
            b <= 0x20
                || b == 0x7f
                || matches!(
                    b,
                    b';' | b',' | b'\'' | b'"' | b'\\' | b'<' | b'>' | b'*' | b'@' | b'?' | b'#'
                )
        });
        if has_unsafe_char {
            continue;
        }
        let (scheme, default_port, after_scheme) = if trimmed
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        {
            ("https", 443u16, &trimmed[8..])
        } else if trimmed
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        {
            ("http", 80u16, &trimmed[7..])
        } else {
            continue;
        };
        // Must have a host after the scheme with no path/wildcard/userinfo/query/fragment.
        if after_scheme.is_empty() || after_scheme.contains('/') {
            continue;
        }
        let (host_part, is_ipv6, port_opt) = if let Some(rest) = after_scheme.strip_prefix('[') {
            let Some((ipv6_host, after_bracket)) = rest.split_once(']') else {
                continue;
            };
            if ipv6_host.is_empty()
                || !ipv6_host
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            {
                continue;
            }
            if after_bracket.is_empty() {
                (ipv6_host, true, None)
            } else if let Some(port_str) = after_bracket.strip_prefix(':') {
                (ipv6_host, true, Some(port_str))
            } else {
                continue;
            }
        } else if let Some((h, p)) = after_scheme.split_once(':') {
            (h, false, Some(p))
        } else {
            (after_scheme, false, None)
        };
        if host_part.is_empty() {
            continue;
        }
        let parsed_port = if let Some(port_str) = port_opt {
            if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(p) = port_str.parse::<u16>() else {
                continue;
            };
            if p == 0 {
                continue;
            }
            if p == default_port {
                None
            } else {
                Some(p)
            }
        } else {
            None
        };
        let lower_host = host_part.to_ascii_lowercase();
        let canonical = match (is_ipv6, parsed_port) {
            (true, Some(p)) => format!("{scheme}://[{lower_host}]:{p}"),
            (true, None) => format!("{scheme}://[{lower_host}]"),
            (false, Some(p)) => format!("{scheme}://{lower_host}:{p}"),
            (false, None) => format!("{scheme}://{lower_host}"),
        };
        if !out.iter().any(|existing| existing == &canonical) {
            out.push(canonical);
        }
    }
    out
}

/// Builds a strict `frame-ancestors` Content-Security-Policy directive.
/// Always includes `'self'` so same-origin print iframes continue to operate cleanly.
#[must_use]
pub fn build_frame_ancestors_csp(allowed_origins: &[String]) -> String {
    let clean = sanitize_embed_allowed_origins(allowed_origins);
    if clean.is_empty() {
        "frame-ancestors 'self'".to_string()
    } else {
        format!("frame-ancestors 'self' {}", clean.join(" "))
    }
}

fn is_reserved_non_static_prefix(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower == "/api"
        || lower.starts_with("/api/")
        || lower == "/openapi"
        || lower.starts_with("/openapi/")
        || lower == "/ws"
        || lower.starts_with("/ws/")
        || lower == "/healthz"
        || lower.starts_with("/healthz/")
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_strict(raw: &str) -> Result<String, StatusCode> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(StatusCode::BAD_REQUEST);
            }
            let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) else {
                return Err(StatusCode::BAD_REQUEST);
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| StatusCode::BAD_REQUEST)
}

fn validate_and_split_path(raw_path: &str) -> Result<Vec<String>, StatusCode> {
    if raw_path.contains('\0')
        || raw_path.contains('\\')
        || raw_path.contains(':')
        || raw_path.contains("..")
    {
        return Err(StatusCode::BAD_REQUEST);
    }

    let decoded = percent_decode_strict(raw_path)?;
    if decoded.contains('\0') || decoded.contains('\\') || decoded.contains(':') {
        return Err(StatusCode::BAD_REQUEST);
    }

    let mut segments = Vec::new();
    for seg in decoded.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg == "."
            || seg == ".."
            || seg.contains('\\')
            || seg.contains(':')
            || seg.contains('\0')
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        segments.push(seg.to_string());
    }
    Ok(segments)
}

#[must_use]
pub fn mime_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[must_use]
fn cache_control_for_path(segments: &[String], mime: &str) -> &'static str {
    if mime.starts_with("text/html") {
        return "no-cache";
    }
    let first_seg = segments.first().map(String::as_str).unwrap_or("");
    if matches!(first_seg, "assets" | "fonts")
        || matches!(
            mime,
            "application/wasm" | "font/woff2" | "font/woff" | "font/ttf" | "font/otf"
        )
    {
        return "public, max-age=31536000, immutable";
    }
    "public, max-age=300"
}

fn serve_file_response(
    canonical_root: &Path,
    candidate: &Path,
    segments: &[String],
    is_head: bool,
    embed_allowed_origins: &[String],
) -> Result<Response, StatusCode> {
    let canonical_file = std::fs::canonicalize(candidate).map_err(|_| StatusCode::NOT_FOUND)?;
    if !canonical_file.starts_with(canonical_root) {
        return Err(StatusCode::FORBIDDEN);
    }
    let meta = std::fs::metadata(&canonical_file).map_err(|_| StatusCode::NOT_FOUND)?;
    if !meta.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }

    let mime = mime_for_path(&canonical_file);
    let cache_control = cache_control_for_path(segments, mime);
    let len = meta.len();

    let body = if is_head {
        Body::empty()
    } else {
        let bytes = std::fs::read(&canonical_file).map_err(|_| StatusCode::NOT_FOUND)?;
        Body::from(bytes)
    };

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::CONTENT_LENGTH, len.to_string());

    if mime.starts_with("text/html") {
        let csp = build_frame_ancestors_csp(embed_allowed_origins);
        if let Ok(csp_val) = HeaderValue::from_str(&csp) {
            builder = builder.header(CSP_HEADER, csp_val);
        }
    }

    builder
        .body(body)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

/// Axum fallback handler serving single-binary static frontend assets with strict traversal
/// guards, explicit `.wasm`/`.woff2` MIME + `immutable` caching, CSP `frame-ancestors`, and
/// extensionless SPA `index.html` fallback (`S-01`).
pub(crate) async fn static_fallback_handler(
    State(state): State<AppState>,
    req: Request<Body>,
) -> Response {
    let Some(static_root) = state.static_root.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::NOT_FOUND.into_response();
    }
    let is_head = method == Method::HEAD;

    let raw_path = req.uri().path().to_string();
    if is_reserved_non_static_prefix(&raw_path) {
        return StatusCode::NOT_FOUND.into_response();
    }

    let segments = match validate_and_split_path(&raw_path) {
        Ok(segs) => segs,
        Err(status) => return status.into_response(),
    };

    let origins = state.embed_allowed_origins.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<Response, StatusCode> {
        if segments.is_empty() {
            let index_path = static_root.join("index.html");
            return serve_file_response(&static_root, &index_path, &[], is_head, &origins);
        }

        let mut candidate = static_root.as_ref().clone();
        for seg in &segments {
            candidate.push(seg);
        }

        if candidate.is_file() {
            return serve_file_response(&static_root, &candidate, &segments, is_head, &origins);
        }

        // Extensionless navigation paths outside reserved prefixes fall back to `index.html`.
        let has_extension = segments.last().is_some_and(|last| last.contains('.'));
        if has_extension {
            return Err(StatusCode::NOT_FOUND);
        }

        let index_path = static_root.join("index.html");
        serve_file_response(&static_root, &index_path, &[], is_head, &origins)
    })
    .await;

    match res {
        Ok(Ok(resp)) => resp,
        Ok(Err(status)) => status.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
