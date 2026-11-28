use axum::{
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use hmac::{Hmac, Mac};
use serde::Serialize;
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

/// Authentication mode configured via `XCAD_AUTH_MODE=open|bearer`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthMode {
    Open,
    Bearer { secret: Vec<u8> },
}

impl AuthMode {
    /// Parses `XCAD_AUTH_MODE` (`open` or `bearer`) and `XCAD_AUTH_SECRET` from environment.
    pub fn from_env() -> Result<Self, String> {
        let mode = std::env::var("XCAD_AUTH_MODE").unwrap_or_else(|_| "open".to_string());
        match mode.trim().to_ascii_lowercase().as_str() {
            "" | "open" => Ok(Self::Open),
            "bearer" => {
                let secret = std::env::var("XCAD_AUTH_SECRET").unwrap_or_default();
                if secret.len() < 16 {
                    return Err(
                        "XCAD_AUTH_MODE=bearer requires XCAD_AUTH_SECRET (>= 16 bytes)".to_string(),
                    );
                }
                Ok(Self::Bearer {
                    secret: secret.into_bytes(),
                })
            }
            other => Err(format!(
                "unsupported XCAD_AUTH_MODE '{other}' (expected 'open' or 'bearer')"
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    MissingHeader,
    MalformedHeader,
    InvalidSignature,
    Expired,
    ForbiddenScope,
}

#[derive(Serialize)]
struct AuthErrorBody {
    error: &'static str,
    message: &'static str,
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::MissingHeader => (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Missing Authorization bearer token",
            ),
            Self::MalformedHeader => (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Malformed Authorization bearer token",
            ),
            Self::InvalidSignature => (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Invalid bearer token signature",
            ),
            Self::Expired => (
                StatusCode::UNAUTHORIZED,
                "token_expired",
                "Bearer token has expired",
            ),
            Self::ForbiddenScope => (
                StatusCode::FORBIDDEN,
                "forbidden",
                "Bearer token lacks required scope",
            ),
        };
        let mut resp = (
            status,
            Json(AuthErrorBody {
                error: code,
                message,
            }),
        )
            .into_response();
        if status == StatusCode::UNAUTHORIZED {
            if let Ok(val) = axum::http::HeaderValue::from_str("Bearer realm=\"xcad\"") {
                resp.headers_mut().insert(header::WWW_AUTHENTICATE, val);
            }
        }
        resp
    }
}

/// Returns current UNIX epoch seconds.
#[must_use]
pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Issues an HMAC-SHA256 signed stateless bearer token: `<subject>.<exp_unix_secs>.<hex_mac>`.
pub fn issue_bearer_token(
    secret: &[u8],
    subject: &str,
    exp_unix_secs: u64,
) -> Result<String, AuthError> {
    let payload = format!("{subject}.{exp_unix_secs}");
    let mut mac = HmacSha256::new_from_slice(secret).map_err(|_| AuthError::InvalidSignature)?;
    mac.update(payload.as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    Ok(format!("{payload}.{sig}"))
}

/// Verifies an HMAC-SHA256 bearer token and checks expiry against `now_secs`.
pub fn verify_bearer_token(secret: &[u8], token: &str, now_secs: u64) -> Result<String, AuthError> {
    let mut parts = token.rsplitn(3, '.');
    let Some(sig_hex) = parts.next() else {
        return Err(AuthError::MalformedHeader);
    };
    let Some(exp_str) = parts.next() else {
        return Err(AuthError::MalformedHeader);
    };
    let Some(subject) = parts.next() else {
        return Err(AuthError::MalformedHeader);
    };
    if subject.is_empty() || sig_hex.is_empty() {
        return Err(AuthError::MalformedHeader);
    }
    let exp_secs: u64 = exp_str.parse().map_err(|_| AuthError::MalformedHeader)?;
    let sig_bytes = hex::decode(sig_hex).map_err(|_| AuthError::MalformedHeader)?;

    let payload = format!("{subject}.{exp_secs}");
    let mut mac = HmacSha256::new_from_slice(secret).map_err(|_| AuthError::InvalidSignature)?;
    mac.update(payload.as_bytes());
    mac.verify_slice(&sig_bytes)
        .map_err(|_| AuthError::InvalidSignature)?;

    if exp_secs <= now_secs {
        return Err(AuthError::Expired);
    }
    if subject.starts_with("denied:") {
        return Err(AuthError::ForbiddenScope);
    }
    Ok(subject.to_string())
}

/// Validates an HTTP `Authorization` header value under the active `AuthMode`.
pub fn authorize_header(
    mode: &AuthMode,
    auth_header: Option<&str>,
    now_secs: u64,
) -> Result<Option<String>, AuthError> {
    let AuthMode::Bearer { secret } = mode else {
        return Ok(None);
    };
    let raw = auth_header.ok_or(AuthError::MissingHeader)?;
    let token = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))
        .ok_or(AuthError::MalformedHeader)?
        .trim();
    if token.is_empty() {
        return Err(AuthError::MalformedHeader);
    }
    let subject = verify_bearer_token(secret, token, now_secs)?;
    Ok(Some(subject))
}
