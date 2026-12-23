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
/// Maximum character count for optional enterprise IAM `roleLabel`.
pub const MAX_ROLE_LABEL_CHARS: usize = 32;
/// Maximum UTF-8 byte count for optional enterprise IAM `roleLabel`.
pub const MAX_ROLE_LABEL_BYTES: usize = 96;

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

    /// Issues a short-lived HMAC-signed staged upload rollback token in Bearer mode (`None` in Open mode).
    /// - `is_doc_rollback = true`: rolls back a newly created document ONLY while `rev_id` remains its sole revision.
    /// - `is_doc_rollback = false`: rolls back the specific newly uploaded revision `rev_id`.
    #[must_use]
    pub fn issue_upload_rollback_token(
        &self,
        sub: &str,
        doc_id: &str,
        rev_id: &str,
        is_doc_rollback: bool,
    ) -> Option<String> {
        let Self::Bearer { secret } = self else {
            return None;
        };
        let exp = now_unix_secs().saturating_add(UPLOAD_ROLLBACK_TOKEN_TTL_SECS);
        sign_upload_rollback_token(secret, sub, doc_id, rev_id, is_doc_rollback, exp).ok()
    }

    /// Verifies a document-level staged upload rollback token and returns the bound `initial_rev_id`.
    #[must_use]
    pub fn verify_doc_rollback_token(
        &self,
        token: &str,
        expected_sub: &str,
        expected_doc_id: &str,
    ) -> Option<String> {
        let Self::Bearer { secret } = self else {
            return None;
        };
        verify_doc_rollback_token(
            secret,
            token,
            expected_sub,
            expected_doc_id,
            now_unix_secs(),
        )
        .ok()
    }

    /// Verifies a revision-level staged upload rollback token against `(expected_sub, expected_doc_id, expected_rev_id)`.
    #[must_use]
    pub fn verify_revision_rollback_token(
        &self,
        token: &str,
        expected_sub: &str,
        expected_doc_id: &str,
        expected_rev_id: &str,
    ) -> bool {
        let Self::Bearer { secret } = self else {
            return false;
        };
        verify_revision_rollback_token(
            secret,
            token,
            expected_sub,
            expected_doc_id,
            expected_rev_id,
            now_unix_secs(),
        )
        .is_ok()
    }
}

/// Orthogonal atomic capability governing API, WebSocket, and frontend UI permissions (`8+1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Capability {
    #[serde(rename = "drawing:read")]
    DrawingRead,
    #[serde(rename = "drawing:upload")]
    DrawingUpload,
    #[serde(rename = "drawing:delete")]
    DrawingDelete,
    #[serde(rename = "drawing:export")]
    DrawingExport,
    #[serde(rename = "bookmark:manage")]
    BookmarkManage,
    #[serde(rename = "annotation:create")]
    AnnotationCreate,
    #[serde(rename = "annotation:reply")]
    AnnotationReply,
    #[serde(rename = "annotation:manage")]
    AnnotationManage,
    #[serde(rename = "system:admin")]
    SystemAdmin,
}

impl Capability {
    /// Canonical ordering of all 9 capabilities.
    pub const ALL_ORDERED: [Self; 9] = [
        Self::DrawingRead,
        Self::DrawingUpload,
        Self::DrawingDelete,
        Self::DrawingExport,
        Self::BookmarkManage,
        Self::AnnotationCreate,
        Self::AnnotationReply,
        Self::AnnotationManage,
        Self::SystemAdmin,
    ];

    /// All 8 business workbench capabilities (excludes `system:admin`).
    pub const WORKBENCH_ORDERED: [Self; 8] = [
        Self::DrawingRead,
        Self::DrawingUpload,
        Self::DrawingDelete,
        Self::DrawingExport,
        Self::BookmarkManage,
        Self::AnnotationCreate,
        Self::AnnotationReply,
        Self::AnnotationManage,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DrawingRead => "drawing:read",
            Self::DrawingUpload => "drawing:upload",
            Self::DrawingDelete => "drawing:delete",
            Self::DrawingExport => "drawing:export",
            Self::BookmarkManage => "bookmark:manage",
            Self::AnnotationCreate => "annotation:create",
            Self::AnnotationReply => "annotation:reply",
            Self::AnnotationManage => "annotation:manage",
            Self::SystemAdmin => "system:admin",
        }
    }

    #[must_use]
    pub const fn bit(self) -> u16 {
        match self {
            Self::DrawingRead => 1 << 0,
            Self::DrawingUpload => 1 << 1,
            Self::DrawingDelete => 1 << 2,
            Self::DrawingExport => 1 << 3,
            Self::BookmarkManage => 1 << 4,
            Self::AnnotationCreate => 1 << 5,
            Self::AnnotationReply => 1 << 6,
            Self::AnnotationManage => 1 << 7,
            Self::SystemAdmin => 1 << 8,
        }
    }

    #[must_use]
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "drawing:read" => Some(Self::DrawingRead),
            "drawing:upload" => Some(Self::DrawingUpload),
            "drawing:delete" => Some(Self::DrawingDelete),
            "drawing:export" => Some(Self::DrawingExport),
            "bookmark:manage" => Some(Self::BookmarkManage),
            "annotation:create" => Some(Self::AnnotationCreate),
            "annotation:reply" => Some(Self::AnnotationReply),
            "annotation:manage" => Some(Self::AnnotationManage),
            "system:admin" => Some(Self::SystemAdmin),
            _ => None,
        }
    }
}

/// Compact zero-allocation bitmask of granted `Capability` flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CapabilitySet(u16);

impl CapabilitySet {
    pub const EMPTY: Self = Self(0);

    /// All 8 business capabilities granted in `open` mode (excludes `system:admin`).
    pub const ALL_WORKBENCH: Self = Self(
        Capability::DrawingRead.bit()
            | Capability::DrawingUpload.bit()
            | Capability::DrawingDelete.bit()
            | Capability::DrawingExport.bit()
            | Capability::BookmarkManage.bit()
            | Capability::AnnotationCreate.bit()
            | Capability::AnnotationReply.bit()
            | Capability::AnnotationManage.bit(),
    );

    /// All 9 capabilities including `system:admin`.
    pub const ALL: Self = Self(Self::ALL_WORKBENCH.0 | Capability::SystemAdmin.bit());

    #[must_use]
    pub fn from_slice(caps: &[Capability]) -> Self {
        let mut bits = 0u16;
        for &cap in caps {
            bits |= cap.bit();
        }
        Self(bits)
    }

    #[must_use]
    pub const fn with(self, cap: Capability) -> Self {
        Self(self.0 | cap.bit())
    }

    #[must_use]
    pub const fn without(self, cap: Capability) -> Self {
        Self(self.0 & !cap.bit())
    }

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn has(self, cap: Capability) -> bool {
        (self.0 & cap.bit()) != 0
    }

    #[must_use]
    pub const fn contains_all(self, required: Self) -> bool {
        (self.0 & required.0) == required.0
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub fn to_vec(self) -> Vec<Capability> {
        Capability::ALL_ORDERED
            .iter()
            .copied()
            .filter(|&cap| self.has(cap))
            .collect()
    }
}

/// Structured claims payload embedded in `v2.<hex_claims_json>.<exp_unix_secs>.<hex_mac>` tokens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BearerV2Claims {
    pub sub: String,
    #[serde(alias = "displayName")]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "roleLabel")]
    pub role_label: Option<String>,
    pub capabilities: Vec<Capability>,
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
    pub role_label: Option<String>,
    pub capabilities: CapabilitySet,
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
    pub role_label: Option<String>,
    pub capabilities: CapabilitySet,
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

    #[must_use]
    pub const fn has_capability(&self, cap: Capability) -> bool {
        self.capabilities.has(cap)
    }

    #[must_use]
    pub const fn can_read_drawing(&self) -> bool {
        self.capabilities.has(Capability::DrawingRead)
    }

    #[must_use]
    pub const fn can_upload_drawing(&self) -> bool {
        self.capabilities.has(Capability::DrawingUpload)
    }

    #[must_use]
    pub const fn can_delete_drawing(&self) -> bool {
        self.capabilities.has(Capability::DrawingDelete)
    }

    #[must_use]
    pub const fn can_export_drawing(&self) -> bool {
        self.capabilities.has(Capability::DrawingExport)
    }

    #[must_use]
    pub const fn can_manage_bookmarks(&self) -> bool {
        self.capabilities.has(Capability::BookmarkManage)
    }

    #[must_use]
    pub const fn can_create_annotation(&self) -> bool {
        self.capabilities.has(Capability::AnnotationCreate)
    }

    #[must_use]
    pub const fn can_reply_annotation(&self) -> bool {
        self.capabilities.has(Capability::AnnotationReply)
    }

    #[must_use]
    pub const fn can_manage_annotation(&self) -> bool {
        self.capabilities.has(Capability::AnnotationManage)
    }

    #[must_use]
    pub const fn is_system_admin(&self) -> bool {
        self.capabilities.has(Capability::SystemAdmin)
    }

    /// Returns `true` if the session may transition an annotation to `target_status`.
    /// - `replied | resolved` require `annotation:reply` or `annotation:manage`.
    /// - `open | closed | reopened` require `annotation:manage`.
    #[must_use]
    pub fn can_transition_status(&self, target_status: &str) -> bool {
        match target_status {
            "replied" | "resolved" => self.can_reply_annotation() || self.can_manage_annotation(),
            "open" | "closed" | "reopened" => self.can_manage_annotation(),
            _ => false,
        }
    }

    /// Returns `true` if the identity may patch an annotation authored by `author_sub`.
    /// - Status transitions are checked via `can_transition_status`.
    /// - Non-status edits on any annotation require `annotation:manage`, OR ownership (`self.sub == author_sub`)
    ///   with `annotation:reply` (or `annotation:create` when only attaching a creation `snapshotHashHex`).
    #[must_use]
    pub fn can_patch_annotation(
        &self,
        author_sub: &str,
        edits_non_status: bool,
        snapshot_only_non_status: bool,
        target_status: Option<&str>,
    ) -> bool {
        if let Some(st) = target_status {
            if !self.can_transition_status(st) {
                return false;
            }
        }
        if !edits_non_status {
            return target_status.is_some();
        }
        if self.can_manage_annotation() {
            return true;
        }
        if self.sub == author_sub {
            if self.can_reply_annotation() {
                return true;
            }
            if snapshot_only_non_status && self.can_create_annotation() {
                return true;
            }
        }
        false
    }

    /// Returns `true` if the identity may soft-delete a single annotation authored by `author_sub`.
    #[must_use]
    pub fn can_delete_annotation(&self, author_sub: &str) -> bool {
        self.can_manage_annotation() || (self.can_reply_annotation() && self.sub == author_sub)
    }

    /// Returns `true` if the identity may reanchor an annotation across revisions.
    #[must_use]
    pub const fn can_reanchor_annotation(&self) -> bool {
        self.can_manage_annotation()
    }

    /// Returns `true` if the identity may batch-clear all annotations on a layout (`A-09`).
    #[must_use]
    pub const fn can_clear_layout_annotations(&self) -> bool {
        self.can_manage_annotation()
    }

    /// Returns `true` if the identity may mint a delegated child session token with `requested`.
    /// Enforces `system:admin`, unscoped admin session, no child `system:admin`, and strict subset.
    #[must_use]
    pub const fn can_mint_session_token(&self, requested: CapabilitySet) -> bool {
        self.is_system_admin()
            && self.doc_scope.is_none()
            && !requested.has(Capability::SystemAdmin)
            && self.capabilities.contains_all(requested)
    }

    /// Returns the audit/display role label persisted on annotations and replies (empty if unset).
    #[must_use]
    pub fn author_role_label(&self) -> String {
        self.role_label.clone().unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    MissingHeader,
    MalformedHeader,
    InvalidSignature,
    Expired,
    ForbiddenScope,
    ForbiddenCapability,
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
            Self::ForbiddenCapability => (
                StatusCode::FORBIDDEN,
                "forbidden",
                "Current session lacks required capability",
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

/// Normalizes an optional enterprise IAM display-only role label (`<= 32` chars, NFC, trimmed).
/// Returns `None` when empty; never participates in authorization checks.
#[must_use]
pub fn sanitize_role_label(raw: &str) -> Option<String> {
    let nfc: String = raw.trim().nfc().collect();
    if nfc.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (chars, ch) in nfc.chars().enumerate() {
        if chars >= MAX_ROLE_LABEL_CHARS || out.len() + ch.len_utf8() > MAX_ROLE_LABEL_BYTES {
            break;
        }
        out.push(ch);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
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
const UPLOAD_ROLLBACK_KEY_DERIVATION_DOMAIN: &[u8] = b"xcad-upload-rollback-v1-key\0";

/// Short-lived TTL (30 minutes) for staged upload rollback tokens issued under `drawing:upload`.
pub const UPLOAD_ROLLBACK_TOKEN_TTL_SECS: u64 = 1800;

/// Claims bound into a short-lived HMAC-signed staged upload rollback token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct UploadRollbackClaims {
    sub: String,
    doc_id: String,
    rev_id: String,
    is_doc_rollback: bool,
}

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

fn derive_upload_rollback_key(secret: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(UPLOAD_ROLLBACK_KEY_DERIVATION_DOMAIN);
    hasher.update(secret);
    hasher.finalize().into()
}

/// Signs a short-lived HMAC-SHA256 staged upload rollback token (`rb1.<hex_claims>.<exp>.<hex_mac>`)
/// bound to `{ sub, doc_id, rev_id, is_doc_rollback }` using a disjoint key-derivation domain.
pub fn sign_upload_rollback_token(
    secret: &[u8],
    sub: &str,
    doc_id: &str,
    rev_id: &str,
    is_doc_rollback: bool,
    exp_unix_secs: u64,
) -> Result<String, AuthError> {
    if sub.trim().is_empty() || doc_id.trim().is_empty() || rev_id.trim().is_empty() {
        return Err(AuthError::MalformedHeader);
    }
    let claims = UploadRollbackClaims {
        sub: sub.to_string(),
        doc_id: doc_id.to_string(),
        rev_id: rev_id.to_string(),
        is_doc_rollback,
    };
    let claims_json = serde_json::to_vec(&claims).map_err(|_| AuthError::MalformedHeader)?;
    let claims_hex = hex::encode(claims_json);
    let payload = format!("rb1.{claims_hex}.{exp_unix_secs}");
    let key = derive_upload_rollback_key(secret);
    let mut mac = HmacSha256::new_from_slice(&key).map_err(|_| AuthError::InvalidSignature)?;
    mac.update(payload.as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    Ok(format!("{payload}.{sig}"))
}

fn decode_and_verify_upload_rollback_claims(
    secret: &[u8],
    token: &str,
    now_secs: u64,
) -> Result<UploadRollbackClaims, AuthError> {
    let trimmed = token.trim();
    let Some(rest) = trimmed.strip_prefix("rb1.") else {
        return Err(AuthError::MalformedHeader);
    };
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
    let exp_unix_secs: u64 = exp_str.parse().map_err(|_| AuthError::MalformedHeader)?;
    let sig_bytes = hex::decode(sig_hex).map_err(|_| AuthError::MalformedHeader)?;
    let payload = format!("rb1.{claims_hex}.{exp_unix_secs}");
    let key = derive_upload_rollback_key(secret);
    let mut mac = HmacSha256::new_from_slice(&key).map_err(|_| AuthError::InvalidSignature)?;
    mac.update(payload.as_bytes());
    mac.verify_slice(&sig_bytes)
        .map_err(|_| AuthError::InvalidSignature)?;
    if exp_unix_secs <= now_secs {
        return Err(AuthError::Expired);
    }
    let claims_bytes = hex::decode(claims_hex).map_err(|_| AuthError::MalformedHeader)?;
    serde_json::from_slice(&claims_bytes).map_err(|_| AuthError::MalformedHeader)
}

/// Verifies a document-level staged upload rollback token and returns its bound `initial_rev_id`.
pub fn verify_doc_rollback_token(
    secret: &[u8],
    token: &str,
    expected_sub: &str,
    expected_doc_id: &str,
    now_secs: u64,
) -> Result<String, AuthError> {
    let claims = decode_and_verify_upload_rollback_claims(secret, token, now_secs)?;
    if !claims.is_doc_rollback
        || claims.sub != expected_sub
        || claims.doc_id != expected_doc_id
        || claims.rev_id.trim().is_empty()
    {
        return Err(AuthError::ForbiddenScope);
    }
    Ok(claims.rev_id)
}

/// Verifies a revision-level staged upload rollback token against `(expected_sub, expected_doc_id, expected_rev_id)`.
pub fn verify_revision_rollback_token(
    secret: &[u8],
    token: &str,
    expected_sub: &str,
    expected_doc_id: &str,
    expected_rev_id: &str,
    now_secs: u64,
) -> Result<(), AuthError> {
    let claims = decode_and_verify_upload_rollback_claims(secret, token, now_secs)?;
    if claims.is_doc_rollback
        || claims.sub != expected_sub
        || claims.doc_id != expected_doc_id
        || claims.rev_id != expected_rev_id
    {
        return Err(AuthError::ForbiddenScope);
    }
    Ok(())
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
    let role_label = claims.role_label.as_deref().and_then(sanitize_role_label);
    let capabilities = CapabilitySet::from_slice(&claims.capabilities);
    Ok(TokenClaims {
        sub: claims.sub,
        display_name,
        role_label,
        capabilities,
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
        role_label: None,
        capabilities: CapabilitySet::ALL_WORKBENCH,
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

/// Resolves an `AuthMode::Open` identity from optional `X-XCad-User-Sub` / `X-XCad-User-Name` headers.
/// Always grants `CapabilitySet::ALL_WORKBENCH` (never `system:admin`) and ignores any legacy role headers.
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
        .unwrap_or_else(|| "演示用户".to_string());

    SessionIdentity {
        auth_mode: "open",
        sub,
        display_name,
        role_label: None,
        capabilities: CapabilitySet::ALL_WORKBENCH,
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
                role_label: claims.role_label,
                capabilities: claims.capabilities,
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
                role_label: Some("只读访客".to_string()),
                capabilities: vec![Capability::DrawingRead],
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
    fn open_mode_grants_all_workbench_never_system_admin_and_ignores_legacy_role_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-xcad-user-role",
            axum::http::HeaderValue::from_static("admin"),
        );
        headers.insert(
            "x-xcad-user-sub",
            axum::http::HeaderValue::from_static("spoofed"),
        );
        headers.insert(
            "x-xcad-user-name",
            axum::http::HeaderValue::from_static("%E6%BC%94%E7%A4%BA%E7%94%A8%E6%88%B7%201"),
        );

        let open_id = resolve_open_identity(&headers, false);
        assert_eq!(open_id.auth_mode, "open");
        assert_eq!(open_id.sub, "spoofed");
        assert_eq!(open_id.display_name, "演示用户 1");
        assert_eq!(open_id.role_label, None);
        assert_eq!(open_id.capabilities, CapabilitySet::ALL_WORKBENCH);
        assert!(!open_id.is_system_admin());
        assert!(open_id.can_read_drawing());
        assert!(open_id.can_manage_annotation());
        assert!(
            !open_id.can_mint_session_token(CapabilitySet::from_slice(&[Capability::DrawingRead]))
        );
    }

    #[test]
    fn bearer_v2_claims_deduplicate_capabilities_and_enforce_mint_subset_guard() {
        let secret = b"0123456789abcdef-bearer-test-key";
        let now = 1_750_000_000u64;
        let tok = issue_bearer_token_v2(
            secret,
            &BearerV2Claims {
                sub: "real-reviewer".to_string(),
                display_name: "王工".to_string(),
                role_label: Some("  结构专业总工  ".to_string()),
                capabilities: vec![
                    Capability::DrawingRead,
                    Capability::DrawingRead,
                    Capability::AnnotationReply,
                ],
                watermark_enforced: false,
                doc_scope: None,
            },
            now + 3600,
        )
        .unwrap();

        let mut headers = HeaderMap::new();
        headers.insert(
            "x-xcad-user-role",
            axum::http::HeaderValue::from_static("admin"),
        );
        headers.insert(
            "x-xcad-user-sub",
            axum::http::HeaderValue::from_static("spoofed"),
        );
        headers.insert(
            header::AUTHORIZATION,
            axum::http::HeaderValue::from_str(&format!("Bearer {tok}")).unwrap(),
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
        assert_eq!(bearer_id.sub, "real-reviewer");
        assert_eq!(bearer_id.role_label.as_deref(), Some("结构专业总工"));
        assert_eq!(
            bearer_id.capabilities.to_vec(),
            vec![Capability::DrawingRead, Capability::AnnotationReply]
        );
        assert!(!bearer_id.can_create_annotation());
        assert!(!bearer_id.can_manage_annotation());
        assert!(!bearer_id.is_system_admin());

        let limited_admin = SessionIdentity {
            auth_mode: "bearer",
            sub: "svc-admin".to_string(),
            display_name: "Service Admin".to_string(),
            role_label: None,
            capabilities: CapabilitySet::from_slice(&[
                Capability::SystemAdmin,
                Capability::DrawingRead,
                Capability::AnnotationReply,
            ]),
            watermark_enforced: false,
            doc_scope: None,
            exp_unix_secs: Some(now + 3600),
        };
        assert!(
            limited_admin.can_mint_session_token(CapabilitySet::from_slice(&[
                Capability::DrawingRead,
                Capability::AnnotationReply,
            ]))
        );
        assert!(
            !limited_admin.can_mint_session_token(CapabilitySet::from_slice(&[
                Capability::DrawingRead,
                Capability::DrawingDelete,
            ]))
        );
        assert!(!limited_admin
            .can_mint_session_token(CapabilitySet::from_slice(&[Capability::SystemAdmin,])));
    }

    #[test]
    fn sanitize_role_label_trims_and_truncates_utf8_safely() {
        assert_eq!(sanitize_role_label("   "), None);
        assert_eq!(
            sanitize_role_label("  结构审图专家  "),
            Some("结构审图专家".to_string())
        );
        let long = "架构".repeat(30);
        let sanitized = sanitize_role_label(&long).unwrap();
        assert_eq!(sanitized.chars().count(), MAX_ROLE_LABEL_CHARS);
    }

    #[test]
    fn upload_rollback_token_binds_sub_doc_rev_and_expiry() {
        let secret = b"xcad-unit-test-rollback-secret-32bytes";
        let now = 1_800_000_000u64;
        let doc_tok =
            sign_upload_rollback_token(secret, "uploader-1", "doc-1", "rev-1", true, now + 600)
                .unwrap();
        assert_eq!(
            verify_doc_rollback_token(secret, &doc_tok, "uploader-1", "doc-1", now).unwrap(),
            "rev-1"
        );
        // Reject wrong sub, wrong doc, revision-endpoint misuse, expired, tampered.
        assert!(verify_doc_rollback_token(secret, &doc_tok, "uploader-2", "doc-1", now).is_err());
        assert!(verify_doc_rollback_token(secret, &doc_tok, "uploader-1", "doc-2", now).is_err());
        assert!(verify_revision_rollback_token(
            secret,
            &doc_tok,
            "uploader-1",
            "doc-1",
            "rev-1",
            now
        )
        .is_err());
        assert!(
            verify_doc_rollback_token(secret, &doc_tok, "uploader-1", "doc-1", now + 601).is_err()
        );
        let tampered = format!("{doc_tok}00");
        assert!(verify_doc_rollback_token(secret, &tampered, "uploader-1", "doc-1", now).is_err());

        let rev_tok =
            sign_upload_rollback_token(secret, "uploader-1", "doc-1", "rev-2", false, now + 600)
                .unwrap();
        assert!(verify_revision_rollback_token(
            secret,
            &rev_tok,
            "uploader-1",
            "doc-1",
            "rev-2",
            now
        )
        .is_ok());
        assert!(verify_doc_rollback_token(secret, &rev_tok, "uploader-1", "doc-1", now).is_err());
    }
}
