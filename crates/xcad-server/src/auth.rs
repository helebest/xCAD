use axum::{
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
use unicode_normalization::UnicodeNormalization;

type HmacSha256 = Hmac<Sha256>;

/// Maximum decoded character count for `X-XCad-User-Name` / display names.
pub const MAX_DISPLAY_NAME_CHARS: usize = 64;
/// Maximum decoded UTF-8 byte count for `X-XCad-User-Name` / display names.
pub const MAX_DISPLAY_NAME_BYTES: usize = 128;

/// Authentication mode configured via `XCAD_AUTH_MODE=bearer|open` (defaults to `bearer`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthMode {
    Open,
    Bearer { secret: Vec<u8> },
}

impl AuthMode {
    /// Parses `XCAD_AUTH_MODE` (`bearer` or `open`; defaults to `bearer`) and `XCAD_AUTH_SECRET`
    /// from environment variables. Fails closed if `XCAD_AUTH_MODE` is unset/bearer and
    /// `XCAD_AUTH_SECRET` is missing or shorter than 16 bytes.
    pub fn from_env() -> Result<Self, String> {
        let mode = std::env::var("XCAD_AUTH_MODE").ok();
        let secret = std::env::var("XCAD_AUTH_SECRET").ok();
        Self::from_env_values(mode.as_deref(), secret.as_deref())
    }

    /// Deterministic parser for `XCAD_AUTH_MODE` and `XCAD_AUTH_SECRET` values.
    pub fn from_env_values(mode: Option<&str>, secret: Option<&str>) -> Result<Self, String> {
        let normalized = mode.unwrap_or("bearer").trim().to_ascii_lowercase();
        match normalized.as_str() {
            "" | "bearer" => {
                let raw_secret = secret.unwrap_or_default();
                if raw_secret.len() < 16 {
                    return Err(
                        "XCAD_AUTH_MODE defaults to 'bearer' and requires XCAD_AUTH_SECRET (>= 16 bytes). For local development only, set XCAD_AUTH_MODE=open explicitly."
                            .to_string(),
                    );
                }
                Ok(Self::Bearer {
                    secret: raw_secret.as_bytes().to_vec(),
                })
            }
            "open" => Ok(Self::Open),
            other => Err(format!(
                "unsupported XCAD_AUTH_MODE '{other}' (expected 'bearer' or 'open')"
            )),
        }
    }
}

/// Collaborative CAD review role governing mutation and workflow permissions (`A-15`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    Viewer,
    Designer,
    Reviewer,
    Admin,
}

impl UserRole {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Designer => "designer",
            Self::Reviewer => "reviewer",
            Self::Admin => "admin",
        }
    }

    #[must_use]
    pub fn parse_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "viewer" => Some(Self::Viewer),
            "designer" => Some(Self::Designer),
            "reviewer" => Some(Self::Reviewer),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }

    /// Parses a client-supplied role hint in explicit `XCAD_AUTH_MODE=open` local-dev mode.
    /// `Admin` is NEVER granted from untrusted client headers or WebSocket `hello` frames;
    /// any `"admin"` hint is clamped down to `Reviewer`.
    #[must_use]
    pub fn parse_open_mode_role(raw: &str) -> Option<Self> {
        match Self::parse_loose(raw)? {
            Self::Admin => Some(Self::Reviewer),
            other => Some(other),
        }
    }
}

/// Structured claims payload embedded in `v2.<hex_claims_json>.<exp_unix_secs>.<hex_mac>` tokens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BearerV2Claims {
    pub sub: String,
    #[serde(alias = "displayName")]
    pub display_name: String,
    pub role: UserRole,
    #[serde(default, alias = "watermarkEnforced")]
    pub watermark_enforced: bool,
    #[serde(default, alias = "docScope")]
    pub doc_scope: Option<String>,
}

/// Verified bearer token claims (normalized from both legacy v1 and structured v2 tokens).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenClaims {
    pub sub: String,
    pub display_name: String,
    pub role: UserRole,
    pub watermark_enforced: bool,
    pub doc_scope: Option<String>,
    pub exp_unix_secs: u64,
}

/// Resolved request or WebSocket session identity attached by `auth_middleware` / `/ws/v1/collab`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionIdentity {
    pub auth_mode: &'static str,
    pub sub: String,
    pub display_name: String,
    pub role: UserRole,
    pub watermark_enforced: bool,
    pub doc_scope: Option<String>,
    pub exp_unix_secs: Option<u64>,
}

impl SessionIdentity {
    /// Verifies that the identity is authorized to access `doc_id`.
    pub fn check_doc_scope(&self, doc_id: &str) -> Result<(), AuthError> {
        if let Some(ref scoped) = self.doc_scope {
            if scoped != doc_id {
                return Err(AuthError::ForbiddenScope);
            }
        }
        Ok(())
    }

    /// Returns `true` if the role may perform general write operations (all roles except `viewer`).
    #[must_use]
    pub const fn can_write(&self) -> bool {
        !matches!(self.role, UserRole::Viewer)
    }

    /// Returns `true` if the role may transition an annotation to `target_status`.
    #[must_use]
    pub fn can_transition_status(&self, target_status: &str) -> bool {
        match self.role {
            UserRole::Viewer => false,
            UserRole::Designer => matches!(target_status, "replied" | "resolved"),
            UserRole::Reviewer | UserRole::Admin => {
                matches!(
                    target_status,
                    "open" | "replied" | "resolved" | "closed" | "reopened"
                )
            }
        }
    }

    /// Returns `true` if the identity may patch an annotation authored by `author_sub`.
    /// Designers may transition status to `replied`/`resolved` on any annotation, but may only
    /// edit non-status fields on their own annotations.
    #[must_use]
    pub fn can_patch_annotation(
        &self,
        author_sub: &str,
        edits_non_status: bool,
        target_status: Option<&str>,
    ) -> bool {
        match self.role {
            UserRole::Viewer => false,
            UserRole::Reviewer | UserRole::Admin => {
                target_status.is_none_or(|st| self.can_transition_status(st))
            }
            UserRole::Designer => {
                if let Some(st) = target_status {
                    if !self.can_transition_status(st) {
                        return false;
                    }
                }
                !(edits_non_status && self.sub != author_sub)
            }
        }
    }

    /// Returns `true` if the identity may soft-delete a single annotation authored by `author_sub`.
    #[must_use]
    pub fn can_delete_annotation(&self, author_sub: &str) -> bool {
        match self.role {
            UserRole::Viewer => false,
            UserRole::Designer => self.sub == author_sub,
            UserRole::Reviewer | UserRole::Admin => true,
        }
    }

    /// Returns `true` if the identity may batch-clear all annotations on a layout (`A-09`).
    #[must_use]
    pub const fn can_clear_layout_annotations(&self) -> bool {
        matches!(self.role, UserRole::Reviewer | UserRole::Admin)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    MissingHeader,
    MalformedHeader,
    InvalidSignature,
    Expired,
    ForbiddenScope,
    ForbiddenRole,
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
            Self::ForbiddenRole => (
                StatusCode::FORBIDDEN,
                "forbidden",
                "Current role is not permitted to perform this action",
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

/// Truncates a Unicode NFC-normalized, trimmed display name to `<= 64` chars and `<= 128` bytes.
#[must_use]
pub fn sanitize_display_name(raw: &str) -> String {
    let nfc: String = raw.trim().nfc().collect();
    let mut out = String::new();
    for (chars, ch) in nfc.chars().enumerate() {
        if chars >= MAX_DISPLAY_NAME_CHARS || out.len() + ch.len_utf8() > MAX_DISPLAY_NAME_BYTES {
            break;
        }
        out.push(ch);
    }
    out
}

/// Decodes an RFC 3986 `encodeURIComponent` percent-encoded UTF-8 header value, then applies
/// Unicode NFC normalization, trimming, and `<= 64` chars / `<= 128` bytes truncation.
#[must_use]
pub fn decode_rfc3986_user_name(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                decoded.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    let text = String::from_utf8_lossy(&decoded);
    sanitize_display_name(&text)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Issues a legacy HMAC-SHA256 signed stateless bearer token: `<subject>.<exp_unix_secs>.<hex_mac>`.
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

const BEARER_V2_KEY_DERIVATION_DOMAIN: &[u8] = b"xcad-bearer-v2-key\0";
const ARTIFACT_DOWNLOAD_KEY_DERIVATION_DOMAIN: &[u8] = b"xcad-conversion-artifact-dl-v1\0";

/// Derives a cryptographically disjoint 32-byte HMAC signing key for v2 structured bearer tokens
/// so a v2 signature can never validate under legacy v1 HMAC verification (even with arbitrary
/// string prefixes).
fn derive_v2_key(secret: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(BEARER_V2_KEY_DERIVATION_DOMAIN);
    hasher.update(secret);
    hasher.finalize().into()
}

fn derive_artifact_download_key(secret: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(ARTIFACT_DOWNLOAD_KEY_DERIVATION_DOMAIN);
    hasher.update(secret);
    hasher.finalize().into()
}

/// Signs a time-bounded HMAC-SHA256 query signature for downloading a conversion artifact
/// (`?exp=<exp_unix_secs>&sig=<hex>`) under `XCAD_AUTH_MODE=bearer`.
pub fn sign_artifact_download(
    secret: &[u8],
    job_id: &str,
    artifact_id: &str,
    exp_unix_secs: u64,
) -> Result<String, AuthError> {
    let key = derive_artifact_download_key(secret);
    let payload = format!("{job_id}.{artifact_id}.{exp_unix_secs}");
    let mut mac = HmacSha256::new_from_slice(&key).map_err(|_| AuthError::InvalidSignature)?;
    mac.update(payload.as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

/// Verifies a time-bounded HMAC-SHA256 query signature for a conversion artifact download.
pub fn verify_artifact_download_sig(
    secret: &[u8],
    job_id: &str,
    artifact_id: &str,
    exp_unix_secs: u64,
    sig_hex: &str,
    now_secs: u64,
) -> Result<(), AuthError> {
    let sig_bytes = hex::decode(sig_hex.trim()).map_err(|_| AuthError::MalformedHeader)?;
    let key = derive_artifact_download_key(secret);
    let payload = format!("{job_id}.{artifact_id}.{exp_unix_secs}");
    let mut mac = HmacSha256::new_from_slice(&key).map_err(|_| AuthError::InvalidSignature)?;
    mac.update(payload.as_bytes());
    mac.verify_slice(&sig_bytes)
        .map_err(|_| AuthError::InvalidSignature)?;
    if exp_unix_secs <= now_secs {
        return Err(AuthError::Expired);
    }
    Ok(())
}

/// Issues a structured v2 HMAC-SHA256 bearer token: `v2.<hex_claims_json>.<exp_unix_secs>.<hex_mac>`
/// signed with a disjoint derived key (`SHA-256("xcad-bearer-v2-key\0" || secret)`) so a v2 token
/// can never downgrade to legacy v1 verification.
pub fn issue_bearer_token_v2(
    secret: &[u8],
    claims: &BearerV2Claims,
    exp_unix_secs: u64,
) -> Result<String, AuthError> {
    if let Some(ref scope) = claims.doc_scope {
        if scope.trim().is_empty() {
            return Err(AuthError::MalformedHeader);
        }
    }
    let claims_json = serde_json::to_vec(claims).map_err(|_| AuthError::MalformedHeader)?;
    let claims_hex = hex::encode(claims_json);
    let payload = format!("v2.{claims_hex}.{exp_unix_secs}");
    let v2_key = derive_v2_key(secret);
    let mut mac = HmacSha256::new_from_slice(&v2_key).map_err(|_| AuthError::InvalidSignature)?;
    mac.update(payload.as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    Ok(format!("{payload}.{sig}"))
}

fn verify_bearer_v2(secret: &[u8], rest: &str, now_secs: u64) -> Result<TokenClaims, AuthError> {
    let mut parts = rest.split('.');
    let Some(claims_hex) = parts.next() else {
        return Err(AuthError::MalformedHeader);
    };
    let Some(exp_str) = parts.next() else {
        return Err(AuthError::MalformedHeader);
    };
    let Some(sig_hex) = parts.next() else {
        return Err(AuthError::MalformedHeader);
    };
    if parts.next().is_some() || claims_hex.is_empty() || sig_hex.is_empty() {
        return Err(AuthError::MalformedHeader);
    }
    let exp_secs: u64 = exp_str.parse().map_err(|_| AuthError::MalformedHeader)?;
    let sig_bytes = hex::decode(sig_hex).map_err(|_| AuthError::MalformedHeader)?;

    let payload = format!("v2.{claims_hex}.{exp_secs}");
    let v2_key = derive_v2_key(secret);
    let mut mac = HmacSha256::new_from_slice(&v2_key).map_err(|_| AuthError::InvalidSignature)?;
    mac.update(payload.as_bytes());
    mac.verify_slice(&sig_bytes)
        .map_err(|_| AuthError::InvalidSignature)?;

    if exp_secs <= now_secs {
        return Err(AuthError::Expired);
    }

    let claims_bytes = hex::decode(claims_hex).map_err(|_| AuthError::MalformedHeader)?;
    let claims: BearerV2Claims =
        serde_json::from_slice(&claims_bytes).map_err(|_| AuthError::MalformedHeader)?;
    if claims.sub.trim().is_empty() {
        return Err(AuthError::MalformedHeader);
    }
    if claims.sub.starts_with("denied:") {
        return Err(AuthError::ForbiddenScope);
    }
    let doc_scope = match claims.doc_scope {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(AuthError::MalformedHeader);
            }
            Some(trimmed.to_string())
        }
    };
    let display_name = sanitize_display_name(&claims.display_name);
    let display_name = if display_name.is_empty() {
        sanitize_display_name(&claims.sub)
    } else {
        display_name
    };
    Ok(TokenClaims {
        sub: claims.sub,
        display_name,
        role: claims.role,
        watermark_enforced: claims.watermark_enforced,
        doc_scope,
        exp_unix_secs: exp_secs,
    })
}

fn verify_bearer_v1(secret: &[u8], token: &str, now_secs: u64) -> Result<TokenClaims, AuthError> {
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
    let sub = subject.to_string();
    let display_name = sanitize_display_name(&sub);
    Ok(TokenClaims {
        sub,
        display_name,
        role: UserRole::Reviewer,
        watermark_enforced: false,
        doc_scope: None,
        exp_unix_secs: exp_secs,
    })
}

/// Verifies either a structured v2 or legacy v1 HMAC-SHA256 bearer token and checks expiry.
/// 4-segment `v2.<claims_hex>.<exp>.<sig>` tokens are reserved strictly for `verify_bearer_v2`
/// (signed under `derive_v2_key(secret)`) and never fall back to legacy v1 verification.
pub fn verify_bearer_claims(
    secret: &[u8],
    token: &str,
    now_secs: u64,
) -> Result<TokenClaims, AuthError> {
    if let Some(rest) = token.strip_prefix("v2.") {
        if rest.split('.').count() == 3 {
            return verify_bearer_v2(secret, rest, now_secs);
        }
    }
    verify_bearer_v1(secret, token, now_secs)
}

/// Verifies an HMAC-SHA256 bearer token and returns its subject (legacy API compatibility).
pub fn verify_bearer_token(secret: &[u8], token: &str, now_secs: u64) -> Result<String, AuthError> {
    verify_bearer_claims(secret, token, now_secs).map(|c| c.sub)
}

/// Extracts the raw bearer token from an HTTP `Authorization` header value.
pub fn extract_bearer_token(auth_header: Option<&str>) -> Result<&str, AuthError> {
    let raw = auth_header.ok_or(AuthError::MissingHeader)?;
    let token = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))
        .ok_or(AuthError::MalformedHeader)?
        .trim();
    if token.is_empty() {
        return Err(AuthError::MalformedHeader);
    }
    Ok(token)
}

/// Validates an HTTP `Authorization` header value under the active `AuthMode` (legacy API).
pub fn authorize_header(
    mode: &AuthMode,
    auth_header: Option<&str>,
    now_secs: u64,
) -> Result<Option<String>, AuthError> {
    let AuthMode::Bearer { secret } = mode else {
        return Ok(None);
    };
    let token = extract_bearer_token(auth_header)?;
    let subject = verify_bearer_token(secret, token, now_secs)?;
    Ok(Some(subject))
}

/// Resolves an `AuthMode::Open` identity from optional `X-XCad-User-*` headers.
/// Never grants `UserRole::Admin` from untrusted client headers (clamped to `Reviewer`).
#[must_use]
pub fn resolve_open_identity(headers: &HeaderMap, watermark_force: bool) -> SessionIdentity {
    let sub = headers
        .get("x-xcad-user-sub")
        .and_then(|v| v.to_str().ok())
        .map(sanitize_display_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "open-reviewer".to_string());
    let display_name = headers
        .get("x-xcad-user-name")
        .and_then(|v| v.to_str().ok())
        .map(decode_rfc3986_user_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "审图员".to_string());
    let role = headers
        .get("x-xcad-user-role")
        .and_then(|v| v.to_str().ok())
        .and_then(UserRole::parse_open_mode_role)
        .unwrap_or(UserRole::Reviewer);

    SessionIdentity {
        auth_mode: "open",
        sub,
        display_name,
        role,
        watermark_enforced: watermark_force,
        doc_scope: None,
        exp_unix_secs: None,
    }
}

/// Authorizes a request and resolves its `SessionIdentity` under either `Open` or `Bearer` mode.
pub fn authorize_request_identity(
    mode: &AuthMode,
    headers: &HeaderMap,
    watermark_force: bool,
    now_secs: u64,
) -> Result<SessionIdentity, AuthError> {
    match mode {
        AuthMode::Open => Ok(resolve_open_identity(headers, watermark_force)),
        AuthMode::Bearer { secret } => {
            let auth_header = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok());
            let token = extract_bearer_token(auth_header)?;
            let claims = verify_bearer_claims(secret, token, now_secs)?;
            Ok(SessionIdentity {
                auth_mode: "bearer",
                sub: claims.sub,
                display_name: claims.display_name,
                role: claims.role,
                watermark_enforced: watermark_force || claims.watermark_enforced,
                doc_scope: claims.doc_scope,
                exp_unix_secs: Some(claims.exp_unix_secs),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_derived_key_prevents_v1_privilege_escalation_with_or_without_prefix() {
        let secret = b"xcad-unit-v2-key-derivation-secret";
        let now = 1_750_000_000u64;
        let v2_token = issue_bearer_token_v2(
            secret,
            &BearerV2Claims {
                sub: "scoped-viewer".to_string(),
                display_name: "Scoped Viewer".to_string(),
                role: UserRole::Viewer,
                watermark_enforced: true,
                doc_scope: Some("doc-123".to_string()),
            },
            now + 3600,
        )
        .unwrap();

        // Raw v2 token MUST fail v1 verification under `secret`.
        assert_eq!(
            verify_bearer_v1(secret, &v2_token, now).unwrap_err(),
            AuthError::InvalidSignature
        );
        // Prepending legacy prefix string MUST ALSO fail v1 verification!
        let prefixed = format!("xcad-bearer-v2:{v2_token}");
        assert_eq!(
            verify_bearer_v1(secret, &prefixed, now).unwrap_err(),
            AuthError::InvalidSignature
        );
        assert_eq!(
            verify_bearer_claims(secret, &prefixed, now).unwrap_err(),
            AuthError::InvalidSignature
        );
    }

    #[test]
    fn auth_mode_defaults_to_bearer_and_fails_closed_without_secret() {
        // Unset or empty XCAD_AUTH_MODE defaults to bearer and fails closed when secret is missing/short.
        assert!(AuthMode::from_env_values(None, None).is_err());
        assert!(AuthMode::from_env_values(Some(""), None).is_err());
        assert!(AuthMode::from_env_values(None, Some("too-short")).is_err());
        assert!(AuthMode::from_env_values(Some("bearer"), Some("short")).is_err());

        // Valid secret with unset XCAD_AUTH_MODE selects Bearer mode.
        let secret = "0123456789abcdef-strong-secret";
        assert_eq!(
            AuthMode::from_env_values(None, Some(secret)),
            Ok(AuthMode::Bearer {
                secret: secret.as_bytes().to_vec()
            })
        );
        assert_eq!(
            AuthMode::from_env_values(Some("bearer"), Some(secret)),
            Ok(AuthMode::Bearer {
                secret: secret.as_bytes().to_vec()
            })
        );

        // Open mode requires explicit opt-in.
        assert_eq!(
            AuthMode::from_env_values(Some("open"), None),
            Ok(AuthMode::Open)
        );
        assert!(AuthMode::from_env_values(Some("unknown"), Some(secret)).is_err());
    }

    #[test]
    fn open_mode_never_grants_admin_and_bearer_ignores_user_role_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-xcad-user-role",
            axum::http::HeaderValue::from_static("admin"),
        );
        headers.insert(
            "x-xcad-user-sub",
            axum::http::HeaderValue::from_static("spoofed"),
        );

        // Open mode clamps client-supplied "admin" down to Reviewer.
        let open_id = resolve_open_identity(&headers, false);
        assert_eq!(open_id.role, UserRole::Reviewer);

        // Bearer mode ignores X-XCad-User-* headers completely.
        let secret = b"0123456789abcdef-bearer-test-key";
        let now = 1_750_000_000u64;
        let viewer_tok = issue_bearer_token_v2(
            secret,
            &BearerV2Claims {
                sub: "real-viewer".to_string(),
                display_name: "Real Viewer".to_string(),
                role: UserRole::Viewer,
                watermark_enforced: false,
                doc_scope: None,
            },
            now + 3600,
        )
        .unwrap();
        headers.insert(
            header::AUTHORIZATION,
            axum::http::HeaderValue::from_str(&format!("Bearer {viewer_tok}")).unwrap(),
        );
        let bearer_id = authorize_request_identity(
            &AuthMode::Bearer {
                secret: secret.to_vec(),
            },
            &headers,
            false,
            now,
        )
        .unwrap();
        assert_eq!(bearer_id.sub, "real-viewer");
        assert_eq!(bearer_id.role, UserRole::Viewer);
    }
}
