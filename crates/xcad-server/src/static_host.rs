use crate::AppState;
use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderName, HeaderValue, Method, Request, StatusCode},
    response::{IntoResponse, Response},
};
use std::path::{Path, PathBuf};

const CSP_HEADER: HeaderName = HeaderName::from_static("content-security-policy");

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

/// Validates and normalizes `XCAD_EMBED_ALLOWED_ORIGINS` entries for both `GET /api/v1/session`
/// and `Content-Security-Policy: frame-ancestors ...` headers (`S-02`).
#[must_use]
pub fn sanitize_embed_allowed_origins(origins: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in origins {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        let has_valid_scheme = trimmed.starts_with("https://") || trimmed.starts_with("http://");
        let has_unsafe_char = trimmed.bytes().any(|b| {
            b <= 0x20
                || b == 0x7f
                || matches!(
                    b,
                    b';' | b',' | b'\'' | b'"' | b'\\' | b'<' | b'>' | b'*' | b'@' | b'?' | b'#'
                )
        });
        if !has_valid_scheme || has_unsafe_char {
            continue;
        }
        // Must have a host after the scheme with no path/wildcard/userinfo/query/fragment.
        let after_scheme = trimmed
            .strip_prefix("https://")
            .or_else(|| trimmed.strip_prefix("http://"))
            .unwrap_or("");
        if after_scheme.is_empty() || after_scheme.contains('/') {
            continue;
        }
        let (host_part, port_opt) = if let Some(rest) = after_scheme.strip_prefix('[') {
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
                (ipv6_host, None)
            } else if let Some(port_str) = after_bracket.strip_prefix(':') {
                (ipv6_host, Some(port_str))
            } else {
                continue;
            }
        } else if let Some((h, p)) = after_scheme.split_once(':') {
            (h, Some(p))
        } else {
            (after_scheme, None)
        };
        if host_part.is_empty() {
            continue;
        }
        if let Some(port_str) = port_opt {
            if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            if port_str.parse::<u16>().map_or(true, |p| p == 0) {
                continue;
            }
        }
        if !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_string());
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
