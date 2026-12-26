//! Dual-mode Enterprise IAM Single Sign-On (SSO) for standalone `XCAD_AUTH_MODE=bearer` deployments:
//! - **Built-in OAuth2 / OIDC (`ssoMode = "oidc"`)**: Authorization Code + PKCE (`S256`),
//!   stateless HMAC-SHA256 `state` (`SHA-256("xcad-sso-state-v1\0" || secret)`) bound to an
//!   `HttpOnly; SameSite=Lax` nonce cookie, direct backchannel HTTP/HTTPS (`tokio-rustls` TLS 1.3
//!   only — TLS 1.2 disabled — with `aws-lc-rs` hybrid `X25519MLKEM768` preferred first,
//!   `webpki-roots` + optional enterprise `XCAD_SSO_CA_CERT_PATH`; IAM token and userinfo
//!   endpoints must support TLS 1.3), and pure `8+1` `Capability`
//!   claim/group mapping with anti-escalation default stripping.
//! - **External SSO Bridge (`ssoMode = "external"`)**: Configured via `XCAD_SSO_LOGIN_URL` (+ optional
//!   `XCAD_SSO_LOGOUT_URL`) and advertised via `GET /api/v1/embed/config`.

use crate::auth::{
    issue_bearer_token_v2, sanitize_display_name, sanitize_role_label, AuthMode, BearerV2Claims,
    Capability, CapabilitySet,
};
use crate::ssrf::{
    build_outbound_tls_config_with_roots_and_compat, classify_ip, IpTier, OutboundTlsCompat,
    ParsedHttpUrl,
};
use crate::{
    extract_request_host, is_host_header_allowed, known_request_scheme, parse_host_header_strict,
    should_enforce_host_validation, ApiError, AppState,
};
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use hmac::{Hmac, Mac};
use rustls_pki_types::{CertificateDer, ServerName};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::rustls::{
    AlertDescription, Error as RustlsError, InvalidMessage, PeerIncompatible, PeerMisbehaved,
    RootCertStore,
};
use tokio_rustls::TlsConnector;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

const SSO_STATE_KEY_DERIVATION_DOMAIN: &[u8] = b"xcad-sso-state-v1\0";
const SSO_PKCE_KEY_DERIVATION_DOMAIN: &[u8] = b"xcad-sso-pkce-v1\0";
const SSO_STATE_TTL_SECS: u64 = 600;
const SSO_NBF_CLOCK_SKEW_SECS: u64 = 60;
const SSO_NONCE_COOKIE_NAME: &str = "xcad_sso_nonce";
const DEFAULT_SSO_TOKEN_TTL_SECS: u64 = 28_800;
const MIN_SSO_TOKEN_TTL_SECS: u64 = 60;
const MAX_SSO_TOKEN_TTL_SECS: u64 = 86_400 * 7;
const SSO_HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_SSO_HTTP_HEADERS_BYTES: usize = 16 * 1024;
const MAX_SSO_HTTP_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_SSO_LOG_ERROR_CHARS: usize = 512;
const MAX_RETURN_TO_BYTES: usize = 2048;
const MAX_CLIENT_STATE_BYTES: usize = 128;

/// Token endpoint client authentication method (`XCAD_SSO_TOKEN_AUTH_METHOD`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SsoTokenAuthMethod {
    #[default]
    ClientSecretBasic,
    ClientSecretPost,
}

/// Pure `8+1` `Capability` claim/group mapping rules configured via `.env` (zero fixed roles).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsoClaimMapping {
    pub sub_claim: String,
    pub name_claim: String,
    pub role_label_claim: Option<String>,
    pub capabilities_claim: String,
    pub group_claim: String,
    pub capability_map: Vec<(String, CapabilitySet)>,
    pub default_capabilities: CapabilitySet,
}

impl Default for SsoClaimMapping {
    fn default() -> Self {
        Self {
            sub_claim: "sub".to_string(),
            name_claim: "name".to_string(),
            role_label_claim: None,
            capabilities_claim: "xcad_capabilities".to_string(),
            group_claim: "groups".to_string(),
            capability_map: Vec::new(),
            default_capabilities: CapabilitySet::ALL_WORKBENCH,
        }
    }
}

/// Built-in OAuth2 / OIDC Enterprise IAM configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OidcSsoConfig {
    pub auth_url: String,
    pub token_url: String,
    pub userinfo_url: Option<String>,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub token_auth_method: SsoTokenAuthMethod,
    pub scopes: String,
    pub redirect_uri: Option<String>,
    pub logout_url: Option<String>,
    pub ca_cert_path: Option<PathBuf>,
    pub outbound_tls_compat: OutboundTlsCompat,
    pub token_ttl_secs: u64,
    pub claim_mapping: SsoClaimMapping,
}

/// Active Enterprise IAM SSO mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SsoMode {
    #[default]
    Disabled,
    External {
        login_url: String,
        logout_url: Option<String>,
    },
    Oidc(Box<OidcSsoConfig>),
}

/// Top-level SSO configuration attached to `ServerConfig` / `AppState`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SsoConfig {
    pub mode: SsoMode,
}

impl SsoConfig {
    /// Parses Enterprise IAM SSO settings from process environment variables.
    pub fn from_env() -> Result<Self, String> {
        Self::from_env_map(|k| std::env::var(k).ok())
    }

    /// Deterministic parser for unit/integration testing without mutating process environment.
    pub fn from_env_map<F>(get: F) -> Result<Self, String>
    where
        F: Fn(&str) -> Option<String>,
    {
        let get_non_empty = |key: &str| -> Option<String> {
            get(key)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };

        let outbound_tls_compat =
            OutboundTlsCompat::parse_env(get("XCAD_OUTBOUND_TLS_COMPAT").as_deref())?;

        let auth_url = get_non_empty("XCAD_SSO_AUTH_URL");
        let token_url = get_non_empty("XCAD_SSO_TOKEN_URL");
        let client_id = get_non_empty("XCAD_SSO_CLIENT_ID");
        let logout_url = get_non_empty("XCAD_SSO_LOGOUT_URL");

        if let Some(ref u) = logout_url {
            validate_http_url("XCAD_SSO_LOGOUT_URL", u)?;
        }

        let any_oidc = auth_url.is_some() || token_url.is_some() || client_id.is_some();
        if any_oidc {
            let auth_url = auth_url.ok_or_else(|| {
                "incomplete OIDC SSO configuration: XCAD_SSO_AUTH_URL is required".to_string()
            })?;
            let token_url = token_url.ok_or_else(|| {
                "incomplete OIDC SSO configuration: XCAD_SSO_TOKEN_URL is required".to_string()
            })?;
            let client_id = client_id.ok_or_else(|| {
                "incomplete OIDC SSO configuration: XCAD_SSO_CLIENT_ID is required".to_string()
            })?;
            validate_http_url("XCAD_SSO_AUTH_URL", &auth_url)?;
            validate_http_url("XCAD_SSO_TOKEN_URL", &token_url)?;

            let userinfo_url = get_non_empty("XCAD_SSO_USERINFO_URL");
            if let Some(ref u) = userinfo_url {
                validate_http_url("XCAD_SSO_USERINFO_URL", u)?;
            }
            let redirect_uri = get_non_empty("XCAD_SSO_REDIRECT_URI");
            if let Some(ref u) = redirect_uri {
                validate_http_url("XCAD_SSO_REDIRECT_URI", u)?;
            }
            let client_secret = get_non_empty("XCAD_SSO_CLIENT_SECRET");
            let token_auth_method = match get_non_empty("XCAD_SSO_TOKEN_AUTH_METHOD") {
                None => SsoTokenAuthMethod::ClientSecretBasic,
                Some(raw) => match raw.to_ascii_lowercase().as_str() {
                    "client_secret_basic" => SsoTokenAuthMethod::ClientSecretBasic,
                    "client_secret_post" => SsoTokenAuthMethod::ClientSecretPost,
                    other => {
                        return Err(format!(
                            "unsupported XCAD_SSO_TOKEN_AUTH_METHOD '{other}' (expected 'client_secret_basic' or 'client_secret_post')"
                        ));
                    }
                },
            };
            let scopes =
                get_non_empty("XCAD_SSO_SCOPES").unwrap_or_else(|| "openid profile".to_string());
            let ca_cert_path = get_non_empty("XCAD_SSO_CA_CERT_PATH").map(PathBuf::from);
            let token_ttl_secs = match get_non_empty("XCAD_SSO_TOKEN_TTL_SECS") {
                Some(raw) => raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid XCAD_SSO_TOKEN_TTL_SECS '{raw}'"))?
                    .clamp(MIN_SSO_TOKEN_TTL_SECS, MAX_SSO_TOKEN_TTL_SECS),
                None => DEFAULT_SSO_TOKEN_TTL_SECS,
            };

            let sub_claim =
                get_non_empty("XCAD_SSO_SUB_CLAIM").unwrap_or_else(|| "sub".to_string());
            let name_claim =
                get_non_empty("XCAD_SSO_NAME_CLAIM").unwrap_or_else(|| "name".to_string());
            let role_label_claim = get_non_empty("XCAD_SSO_ROLE_LABEL_CLAIM");
            let capabilities_claim = get_non_empty("XCAD_SSO_CAPABILITIES_CLAIM")
                .unwrap_or_else(|| "xcad_capabilities".to_string());
            let group_claim =
                get_non_empty("XCAD_SSO_GROUP_CLAIM").unwrap_or_else(|| "groups".to_string());
            let capability_map = get_non_empty("XCAD_SSO_CAPABILITY_MAP")
                .map(|raw| parse_capability_map(&raw))
                .unwrap_or_default();

            // `XCAD_SSO_DEFAULT_CAPABILITIES`: unset -> `workbench`; explicit `""` -> empty;
            // ALWAYS strips `Capability::SystemAdmin` to prevent fallback privilege escalation.
            let default_capabilities = match get("XCAD_SSO_DEFAULT_CAPABILITIES") {
                None => CapabilitySet::ALL_WORKBENCH,
                Some(raw) if raw.trim().is_empty() => CapabilitySet::EMPTY,
                Some(raw) => parse_capability_expr(&raw).without(Capability::SystemAdmin),
            };

            return Ok(Self {
                mode: SsoMode::Oidc(Box::new(OidcSsoConfig {
                    auth_url,
                    token_url,
                    userinfo_url,
                    client_id,
                    client_secret,
                    token_auth_method,
                    scopes,
                    redirect_uri,
                    logout_url,
                    ca_cert_path,
                    outbound_tls_compat,
                    token_ttl_secs,
                    claim_mapping: SsoClaimMapping {
                        sub_claim,
                        name_claim,
                        role_label_claim,
                        capabilities_claim,
                        group_claim,
                        capability_map,
                        default_capabilities,
                    },
                })),
            });
        }

        if let Some(login_url) = get_non_empty("XCAD_SSO_LOGIN_URL") {
            validate_http_url("XCAD_SSO_LOGIN_URL", &login_url)?;
            return Ok(Self {
                mode: SsoMode::External {
                    login_url,
                    logout_url,
                },
            });
        }

        Ok(Self {
            mode: SsoMode::Disabled,
        })
    }

    /// Returns `(sso_mode, sso_login_url, sso_logout_url)` for `GET /api/v1/embed/config` when
    /// running in `AuthMode::Bearer`. Always returns `(None, None, None)` in `Open` or disabled mode.
    #[must_use]
    pub fn embed_config_fields(
        &self,
        auth_mode: &AuthMode,
    ) -> (Option<&'static str>, Option<String>, Option<String>) {
        if !matches!(auth_mode, AuthMode::Bearer { .. }) {
            return (None, None, None);
        }
        match &self.mode {
            SsoMode::Disabled => (None, None, None),
            SsoMode::External {
                login_url,
                logout_url,
            } => (
                Some("external"),
                Some(login_url.clone()),
                logout_url.clone(),
            ),
            SsoMode::Oidc(cfg) => (
                Some("oidc"),
                Some("/api/v1/auth/sso/login".to_string()),
                cfg.logout_url.clone(),
            ),
        }
    }
}

fn validate_http_url(var_name: &str, raw: &str) -> Result<(), String> {
    ParsedHttpUrl::parse(raw).map_err(|e| format!("invalid {var_name}: {e}"))?;
    Ok(())
}

/// Parses a comma/whitespace-separated capability expression supporting `*` (all 9), `workbench` (8),
/// and individual atomic capability names.
#[must_use]
pub fn parse_capability_expr(expr: &str) -> CapabilitySet {
    let mut set = CapabilitySet::EMPTY;
    for tok in expr
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if tok == "*" {
            set = set.union(CapabilitySet::from_slice(&Capability::ALL_ORDERED));
        } else if tok.eq_ignore_ascii_case("workbench") {
            set = set.union(CapabilitySet::from_slice(&Capability::WORKBENCH_ORDERED));
        } else if let Some(cap) = Capability::parse_str(tok) {
            set = set.with(cap);
        }
    }
    set
}

/// Parses semicolon-separated `group=capability_expr` rules from `XCAD_SSO_CAPABILITY_MAP`.
#[must_use]
pub fn parse_capability_map(raw: &str) -> Vec<(String, CapabilitySet)> {
    let mut rules = Vec::new();
    for entry in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((group, caps_expr)) = entry.split_once('=') {
            let group_trimmed = group.trim();
            if !group_trimmed.is_empty() {
                let caps = parse_capability_expr(caps_expr);
                rules.push((group_trimmed.to_string(), caps));
            }
        }
    }
    rules
}

/// Resolved enterprise user identity derived from IAM claims and `SsoClaimMapping`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSsoIdentity {
    pub sub: String,
    pub display_name: String,
    pub role_label: Option<String>,
    pub capabilities: CapabilitySet,
}

fn extract_string_claim(claims: &Map<String, Value>, key: &str) -> Option<String> {
    match claims.get(key)? {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn extract_string_list_claim(claims: &Map<String, Value>, key: &str) -> Vec<String> {
    match claims.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        None
                    } else {
                        Some(t.to_string())
                    }
                }
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        Some(Value::String(s)) => s
            .split(|c: char| c == ',' || c.is_ascii_whitespace())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Resolves `(sub, display_name, role_label, capabilities)` from merged OIDC `id_token` /
/// `userinfo` JSON claims using pure `8+1` `Capability` mapping rules.
pub fn resolve_sso_identity(
    claims: &Map<String, Value>,
    mapping: &SsoClaimMapping,
) -> Result<ResolvedSsoIdentity, String> {
    let sub = extract_string_claim(claims, &mapping.sub_claim)
        .or_else(|| extract_string_claim(claims, "id"))
        .or_else(|| extract_string_claim(claims, "userid"))
        .ok_or_else(|| "IAM claims missing subject identifier".to_string())?;

    let raw_name = extract_string_claim(claims, &mapping.name_claim)
        .or_else(|| extract_string_claim(claims, "preferred_username"))
        .or_else(|| extract_string_claim(claims, "nickname"))
        .or_else(|| extract_string_claim(claims, "email"))
        .unwrap_or_else(|| sub.clone());
    let sanitized_name = sanitize_display_name(&raw_name);
    let display_name = if sanitized_name.is_empty() {
        sanitize_display_name(&sub)
    } else {
        sanitized_name
    };

    let role_label = mapping
        .role_label_claim
        .as_deref()
        .and_then(|key| extract_string_claim(claims, key))
        .and_then(|raw| sanitize_role_label(&raw));

    // 1. Direct capability claim (array or comma/space-separated string).
    let has_explicit_cap_claim = claims.contains_key(&mapping.capabilities_claim);
    let mut direct_caps = CapabilitySet::EMPTY;
    for raw_cap in extract_string_list_claim(claims, &mapping.capabilities_claim) {
        direct_caps = direct_caps.union(parse_capability_expr(&raw_cap));
    }

    // 2. Group claim mapped through `XCAD_SSO_CAPABILITY_MAP` (set union across matched groups).
    let mut matched_any_group_rule = false;
    let mut mapped_caps = CapabilitySet::EMPTY;
    let groups = extract_string_list_claim(claims, &mapping.group_claim);
    for grp in &groups {
        for (rule_group, rule_caps) in &mapping.capability_map {
            if grp == rule_group {
                matched_any_group_rule = true;
                mapped_caps = mapped_caps.union(*rule_caps);
            }
        }
    }

    let explicit = direct_caps.union(mapped_caps);
    let capabilities = if !has_explicit_cap_claim && !matched_any_group_rule && explicit.is_empty()
    {
        // Defense in depth: fallback default capabilities NEVER grant `system:admin`, and
        // explicit empty grants (e.g. `"xcad_capabilities": []` or `guests=`) never fall back.
        mapping
            .default_capabilities
            .without(Capability::SystemAdmin)
    } else {
        explicit
    };

    Ok(ResolvedSsoIdentity {
        sub,
        display_name,
        role_label,
        capabilities,
    })
}

#[derive(Debug, Deserialize)]
pub(crate) struct SsoLoginQuery {
    return_to: Option<String>,
    client_state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SsoCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SignedSsoState {
    nonce: String,
    return_to: String,
    redirect_uri: String,
    exp: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_state: Option<String>,
}

fn validate_client_state(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_CLIENT_STATE_BYTES
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(ApiError::bad_request(
            "client_state must be 1..=128 characters matching [A-Za-z0-9._-]",
        ));
    }
    Ok(Some(trimmed.to_string()))
}

fn validate_return_to(raw: &str) -> Result<String, ApiError> {
    if raw.is_empty()
        || raw.len() > MAX_RETURN_TO_BYTES
        || !raw.starts_with('/')
        || raw.starts_with("//")
        || raw.starts_with("/\\")
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
    {
        return Err(ApiError::bad_request(
            "return_to must be a relative in-app path starting with a single '/'",
        ));
    }
    Ok(raw.to_string())
}

fn strip_fragment(path: &str) -> &str {
    path.split('#').next().unwrap_or("/")
}

fn derive_sso_state_key(secret: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(SSO_STATE_KEY_DERIVATION_DOMAIN);
    hasher.update(secret);
    hasher.finalize().into()
}

fn derive_pkce_code_verifier(secret: &[u8], nonce: &str) -> Result<String, ApiError> {
    let mut hasher = Sha256::new();
    hasher.update(SSO_PKCE_KEY_DERIVATION_DOMAIN);
    hasher.update(secret);
    let pkce_key: [u8; 32] = hasher.finalize().into();
    let mut mac = HmacSha256::new_from_slice(&pkce_key)
        .map_err(|_| ApiError::internal("failed initializing SSO PKCE verifier HMAC"))?;
    mac.update(nonce.as_bytes());
    Ok(base64url_encode(&mac.finalize().into_bytes()))
}

fn sign_sso_state(secret: &[u8], payload: &SignedSsoState) -> Result<String, ApiError> {
    let json = serde_json::to_vec(payload)
        .map_err(|_| ApiError::internal("failed serializing SSO state"))?;
    let payload_b64 = base64url_encode(&json);
    let key = derive_sso_state_key(secret);
    let mut mac = HmacSha256::new_from_slice(&key)
        .map_err(|_| ApiError::internal("failed initializing SSO state HMAC"))?;
    mac.update(payload_b64.as_bytes());
    let sig_b64 = base64url_encode(&mac.finalize().into_bytes());
    Ok(format!("{payload_b64}.{sig_b64}"))
}

fn verify_sso_state(
    secret: &[u8],
    token: &str,
    now_secs: u64,
) -> Result<SignedSsoState, StatusCode> {
    let Some((payload_b64, sig_b64)) = token.trim().split_once('.') else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    if payload_b64.is_empty() || sig_b64.is_empty() || sig_b64.contains('.') {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let sig_bytes = base64url_decode(sig_b64).ok_or(StatusCode::UNAUTHORIZED)?;
    let key = derive_sso_state_key(secret);
    let mut mac = HmacSha256::new_from_slice(&key).map_err(|_| StatusCode::UNAUTHORIZED)?;
    mac.update(payload_b64.as_bytes());
    mac.verify_slice(&sig_bytes)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    let json_bytes = base64url_decode(payload_b64).ok_or(StatusCode::UNAUTHORIZED)?;
    let parsed: SignedSsoState =
        serde_json::from_slice(&json_bytes).map_err(|_| StatusCode::UNAUTHORIZED)?;
    if parsed.exp <= now_secs {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(parsed)
}

fn random_csprng_32_bytes() -> [u8; 32] {
    let mut out = [0u8; 32];
    let u1 = Uuid::new_v4();
    let u2 = Uuid::new_v4();
    out[..16].copy_from_slice(u1.as_bytes());
    out[16..].copy_from_slice(u2.as_bytes());
    out
}

fn constant_time_str_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn extract_cookie_value(headers: &HeaderMap, cookie_name: &str) -> Option<String> {
    for raw in headers.get_all(header::COOKIE) {
        let Ok(text) = raw.to_str() else {
            continue;
        };
        for pair in text.split(';') {
            if let Some((k, v)) = pair.trim().split_once('=') {
                if k.trim() == cookie_name {
                    let val = v.trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

fn build_nonce_cookie_header(value: &str, max_age_secs: u64, is_https: bool) -> String {
    let secure_attr = if is_https { "; Secure" } else { "" };
    format!(
        "{SSO_NONCE_COOKIE_NAME}={value}; HttpOnly; SameSite=Lax; Path=/api/v1/auth/sso; Max-Age={max_age_secs}{secure_attr}"
    )
}

fn resolve_redirect_uri(
    oidc: &OidcSsoConfig,
    headers: &HeaderMap,
    uri: &Uri,
    state: &AppState,
) -> Result<String, ApiError> {
    if let Some(ref explicit) = oidc.redirect_uri {
        return Ok(explicit.clone());
    }
    if let Some(ref pub_origin) = state.public_origin {
        return Ok(format!("{pub_origin}/api/v1/auth/sso/callback"));
    }
    let host_res = extract_request_host(headers, uri)
        .ok_or_else(|| ApiError::bad_request("missing Host header for SSO callback URI"))?;
    let host = host_res.map_err(|()| {
        ApiError::bad_request("invalid non-UTF-8 Host header for SSO callback URI")
    })?;
    if parse_host_header_strict(host).is_none() {
        return Err(ApiError::bad_request("malformed Host header"));
    }
    if should_enforce_host_validation(state) && !is_host_header_allowed(host, state) {
        return Err(ApiError::forbidden("Host header not permitted"));
    }
    let scheme = known_request_scheme(headers, state).unwrap_or("http");
    Ok(format!("{scheme}://{host}/api/v1/auth/sso/callback"))
}

fn percent_encode_query_component(raw: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(raw.len());
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn encode_form_urlencoded(pairs: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (idx, (k, v)) in pairs.iter().enumerate() {
        if idx > 0 {
            out.push('&');
        }
        out.push_str(&percent_encode_query_component(k));
        out.push('=');
        out.push_str(&percent_encode_query_component(v));
    }
    out
}

fn redirect_response_with_cookie(location: &str, set_cookie: Option<&str>) -> Response {
    let mut builder = Response::builder()
        .status(StatusCode::FOUND)
        .header(header::CACHE_CONTROL, "no-store");
    if let Ok(loc) = HeaderValue::from_str(location) {
        builder = builder.header(header::LOCATION, loc);
    } else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if let Some(cookie) = set_cookie {
        if let Ok(cv) = HeaderValue::from_str(cookie) {
            builder = builder.header(header::SET_COOKIE, cv);
        }
    }
    builder
        .body(axum::body::Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn unauthorized_sso_response(code: &'static str, message: &'static str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({
            "error": code,
            "message": message,
        })),
    )
        .into_response()
}

/// `GET /api/v1/auth/sso/login?return_to=...`
///
/// Validates `return_to` (blocking Open Redirect), mints a PKCE (`S256`) + HMAC-signed `state`
/// bound to an `HttpOnly; SameSite=Lax` nonce cookie, and issues a `302 Found` redirect to the
/// configured enterprise IAM authorization endpoint.
pub(crate) async fn sso_login_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<SsoLoginQuery>,
) -> Result<Response, ApiError> {
    let AuthMode::Bearer { ref secret } = state.auth_mode else {
        return Err(ApiError::not_found(
            "SSO login is only enabled in bearer mode",
        ));
    };
    let SsoMode::Oidc(ref oidc) = state.sso.mode else {
        return Err(ApiError::not_found("built-in OIDC SSO is not configured"));
    };

    let return_to = match query.return_to.as_deref() {
        None => "/".to_string(),
        Some(raw) => validate_return_to(raw)?,
    };
    let client_state = validate_client_state(query.client_state.as_deref())?;
    let redirect_uri = resolve_redirect_uri(oidc, &headers, &uri, &state)?;

    let nonce = hex::encode(random_csprng_32_bytes());
    let code_verifier = derive_pkce_code_verifier(secret, &nonce)?;
    let code_challenge = base64url_encode(&Sha256::digest(code_verifier.as_bytes()));
    let exp = state.current_unix_secs().saturating_add(SSO_STATE_TTL_SECS);

    let signed_state = sign_sso_state(
        secret,
        &SignedSsoState {
            nonce: nonce.clone(),
            return_to,
            redirect_uri: redirect_uri.clone(),
            exp,
            client_state,
        },
    )?;

    let query_string = encode_form_urlencoded(&[
        ("response_type", "code"),
        ("client_id", &oidc.client_id),
        ("redirect_uri", &redirect_uri),
        ("scope", &oidc.scopes),
        ("state", &signed_state),
        ("code_challenge", &code_challenge),
        ("code_challenge_method", "S256"),
    ]);
    let sep = if oidc.auth_url.contains('?') {
        '&'
    } else {
        '?'
    };
    let authorize_url = format!("{}{sep}{query_string}", oidc.auth_url);

    let is_https = known_request_scheme(&headers, &state) == Some("https");
    let cookie = build_nonce_cookie_header(&nonce, SSO_STATE_TTL_SECS, is_https);
    Ok(redirect_response_with_cookie(&authorize_url, Some(&cookie)))
}

/// `GET /api/v1/auth/sso/callback?code=...&state=...`
///
/// Validates `state` HMAC + expiry + `xcad_sso_nonce` cookie (blocking Login CSRF), exchanges the
/// authorization `code` + PKCE `code_verifier` with the enterprise IAM Token (+ optional UserInfo)
/// endpoint over direct HTTP/HTTPS, resolves pure `Capability[]`, mints a `v2.` bearer token,
/// clears the nonce cookie, and redirects `302 Found` to `<return_to>#xcad_token=<v2_token>`.
pub(crate) async fn sso_callback_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SsoCallbackQuery>,
) -> Response {
    let AuthMode::Bearer { ref secret } = state.auth_mode else {
        return ApiError::not_found("SSO callback is only enabled in bearer mode").into_response();
    };
    let SsoMode::Oidc(ref oidc) = state.sso.mode else {
        return ApiError::not_found("built-in OIDC SSO is not configured").into_response();
    };

    let is_https = known_request_scheme(&headers, &state) == Some("https");
    let clear_cookie = build_nonce_cookie_header("", 0, is_https);

    if query
        .error
        .as_deref()
        .map(str::trim)
        .is_some_and(|e| !e.is_empty())
    {
        let error_return_base = query
            .state
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|raw_st| verify_sso_state(secret, raw_st, state.current_unix_secs()).ok())
            .and_then(|verified| {
                let cookie_nonce = extract_cookie_value(&headers, SSO_NONCE_COOKIE_NAME)?;
                if !constant_time_str_eq(&cookie_nonce, &verified.nonce) {
                    return None;
                }
                validate_return_to(&verified.return_to).ok()
            });
        let target = match error_return_base.as_deref() {
            Some(ret) => format!("{}#sso_error=iam_denied", strip_fragment(ret)),
            None => "/#sso_error=iam_denied".to_string(),
        };
        return redirect_response_with_cookie(&target, Some(&clear_cookie));
    }

    let Some(code) = query
        .code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return ApiError::bad_request("missing SSO authorization code").into_response();
    };
    let Some(raw_state) = query
        .state
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return ApiError::bad_request("missing SSO state parameter").into_response();
    };

    let verified_state = match verify_sso_state(secret, raw_state, state.current_unix_secs()) {
        Ok(st) => st,
        Err(_) => {
            return unauthorized_sso_response(
                "invalid_sso_state",
                "SSO state parameter is invalid or expired",
            );
        }
    };

    let Some(cookie_nonce) = extract_cookie_value(&headers, SSO_NONCE_COOKIE_NAME) else {
        return unauthorized_sso_response(
            "sso_csrf_mismatch",
            "Missing SSO anti-CSRF binding cookie",
        );
    };
    if !constant_time_str_eq(&cookie_nonce, &verified_state.nonce) {
        return unauthorized_sso_response(
            "sso_csrf_mismatch",
            "SSO anti-CSRF binding cookie mismatch",
        );
    }

    let safe_return_to = match validate_return_to(&verified_state.return_to) {
        Ok(p) => p,
        Err(err) => return err.into_response(),
    };
    let return_base = strip_fragment(&safe_return_to);

    let code_verifier = match derive_pkce_code_verifier(secret, &verified_state.nonce) {
        Ok(v) => v,
        Err(_) => {
            let err_loc = format!("{return_base}#sso_error=exchange_failed");
            return redirect_response_with_cookie(&err_loc, Some(&clear_cookie));
        }
    };

    let claims = match exchange_code_for_claims(
        oidc,
        code,
        &code_verifier,
        &verified_state,
        state.current_unix_secs(),
    )
    .await
    {
        Ok(map) => map,
        Err(err) => {
            eprintln!(
                "xcad-server SSO code exchange failed: {}",
                sanitize_sso_log_error(&err)
            );
            let err_loc = format!("{return_base}#sso_error=exchange_failed");
            return redirect_response_with_cookie(&err_loc, Some(&clear_cookie));
        }
    };

    let identity = match resolve_sso_identity(&claims, &oidc.claim_mapping) {
        Ok(id) => id,
        Err(_) => {
            let err_loc = format!("{return_base}#sso_error=exchange_failed");
            return redirect_response_with_cookie(&err_loc, Some(&clear_cookie));
        }
    };

    if identity.capabilities.is_empty() {
        let mut resp = ApiError::forbidden(
            "SSO user has no permitted xCAD capabilities under configured IAM mapping",
        )
        .into_response();
        if let Ok(cv) = HeaderValue::from_str(&clear_cookie) {
            resp.headers_mut().insert(header::SET_COOKIE, cv);
        }
        return resp;
    }

    let exp = state
        .current_unix_secs()
        .saturating_add(oidc.token_ttl_secs);
    let bearer_claims = BearerV2Claims {
        sub: identity.sub,
        display_name: identity.display_name,
        role_label: identity.role_label,
        capabilities: identity.capabilities.to_vec(),
        watermark_enforced: state.watermark_force,
        doc_scope: None,
    };
    let v2_token = match issue_bearer_token_v2(secret, &bearer_claims, exp) {
        Ok(tok) => tok,
        Err(_) => {
            let err_loc = format!("{return_base}#sso_error=exchange_failed");
            return redirect_response_with_cookie(&err_loc, Some(&clear_cookie));
        }
    };

    let target = match verified_state.client_state.as_deref() {
        Some(cs) => format!("{return_base}#xcad_token={v2_token}&oidc_state={cs}"),
        None => format!("{return_base}#xcad_token={v2_token}"),
    };
    redirect_response_with_cookie(&target, Some(&clear_cookie))
}

fn validate_id_token_claims(
    jwt_claims: &Map<String, Value>,
    expected_client_id: &str,
    now_secs: u64,
) -> Result<(), String> {
    let aud_matches = match jwt_claims.get("aud") {
        Some(Value::String(s)) => s == expected_client_id,
        Some(Value::Array(arr)) => arr
            .iter()
            .any(|item| item.as_str().is_some_and(|s| s == expected_client_id)),
        _ => false,
    };
    if !aud_matches {
        return Err("id_token aud claim does not match configured client_id".to_string());
    }

    let exp = jwt_claims
        .get("exp")
        .and_then(Value::as_u64)
        .ok_or_else(|| "id_token missing numeric exp claim".to_string())?;
    if exp <= now_secs {
        return Err("id_token has expired".to_string());
    }

    if let Some(nbf_val) = jwt_claims.get("nbf") {
        let nbf = nbf_val
            .as_u64()
            .ok_or_else(|| "id_token nbf claim is not a valid timestamp".to_string())?;
        if nbf > now_secs.saturating_add(SSO_NBF_CLOCK_SKEW_SECS) {
            return Err("id_token is not yet valid (nbf in the future)".to_string());
        }
    }

    Ok(())
}

async fn exchange_code_for_claims(
    oidc: &OidcSsoConfig,
    code: &str,
    code_verifier: &str,
    st: &SignedSsoState,
    now_secs: u64,
) -> Result<Map<String, Value>, String> {
    let mut form_pairs: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", &st.redirect_uri),
        ("client_id", &oidc.client_id),
        ("code_verifier", code_verifier),
    ];

    let basic_auth_header: Option<String> =
        match (oidc.client_secret.as_deref(), oidc.token_auth_method) {
            (Some(secret), SsoTokenAuthMethod::ClientSecretBasic) => {
                let encoded_pair = format!(
                    "{}:{}",
                    percent_encode_query_component(&oidc.client_id),
                    percent_encode_query_component(secret)
                );
                Some(format!(
                    "Basic {}",
                    base64_std_encode(encoded_pair.as_bytes())
                ))
            }
            (Some(secret), SsoTokenAuthMethod::ClientSecretPost) => {
                form_pairs.push(("client_secret", secret));
                None
            }
            (None, _) => None,
        };

    let form_body = encode_form_urlencoded(&form_pairs);
    let mut token_headers: Vec<(&str, &str)> = vec![
        ("Content-Type", "application/x-www-form-urlencoded"),
        ("Accept", "application/json"),
    ];
    if let Some(ref auth_val) = basic_auth_header {
        token_headers.push(("Authorization", auth_val.as_str()));
    }

    let (token_status, token_body) = sso_http_request_with_tls_compat(
        "POST",
        &oidc.token_url,
        &token_headers,
        Some(form_body.as_bytes()),
        oidc.ca_cert_path.as_deref(),
        oidc.outbound_tls_compat,
    )
    .await?;
    if !(200..300).contains(&token_status) {
        return Err(format!("token endpoint returned HTTP {token_status}"));
    }

    let token_json: Value = serde_json::from_slice(&token_body)
        .map_err(|e| format!("invalid token endpoint JSON: {e}"))?;
    let mut merged = Map::new();
    let mut id_token_std_sub: Option<String> = None;
    let mut id_token_custom_sub: Option<String> = None;

    if let Some(id_token_val) = token_json.get("id_token") {
        let id_token = id_token_val
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "token response id_token is not a non-empty string".to_string())?;
        let jwt_claims = decode_jwt_payload_claims(id_token)
            .ok_or_else(|| "failed decoding id_token JWT payload".to_string())?;
        validate_id_token_claims(&jwt_claims, &oidc.client_id, now_secs)?;
        let std_sub = extract_string_claim(&jwt_claims, "sub")
            .ok_or_else(|| "id_token missing required standard 'sub' claim".to_string())?;
        id_token_std_sub = Some(std_sub);
        if oidc.claim_mapping.sub_claim != "sub" {
            id_token_custom_sub = extract_string_claim(&jwt_claims, &oidc.claim_mapping.sub_claim);
        }
        for (k, v) in jwt_claims {
            merged.insert(k, v);
        }
    }

    if let Some(ref userinfo_url) = oidc.userinfo_url {
        let access_token = token_json
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "token response missing access_token for userinfo call".to_string())?;
        let auth_val = format!("Bearer {access_token}");
        let (ui_status, ui_body) = sso_http_request_with_tls_compat(
            "GET",
            userinfo_url,
            &[("Authorization", &auth_val), ("Accept", "application/json")],
            None,
            oidc.ca_cert_path.as_deref(),
            oidc.outbound_tls_compat,
        )
        .await?;
        if !(200..300).contains(&ui_status) {
            return Err(format!("userinfo endpoint returned HTTP {ui_status}"));
        }
        let ui_json: Value = serde_json::from_slice(&ui_body)
            .map_err(|e| format!("invalid userinfo endpoint JSON: {e}"))?;
        let ui_obj = ui_json
            .as_object()
            .ok_or_else(|| "userinfo endpoint response is not a JSON object".to_string())?;
        if let Some(ref id_std_sub) = id_token_std_sub {
            let ui_std_sub = extract_string_claim(ui_obj, "sub").ok_or_else(|| {
                "userinfo response missing required standard 'sub' claim".to_string()
            })?;
            if ui_std_sub != *id_std_sub {
                return Err("id_token standard 'sub' does not match userinfo 'sub'".to_string());
            }
        }
        if oidc.claim_mapping.sub_claim != "sub" {
            let ui_custom_sub = extract_string_claim(ui_obj, &oidc.claim_mapping.sub_claim);
            if let (Some(ref id_c), Some(ref ui_c)) = (&id_token_custom_sub, &ui_custom_sub) {
                if id_c != ui_c {
                    return Err("id_token custom subject claim does not match userinfo".to_string());
                }
            }
        }
        for (k, v) in ui_obj {
            merged.insert(k.clone(), v.clone());
        }
    }

    if merged.is_empty() {
        return Err("IAM token/userinfo exchange yielded zero claims".to_string());
    }
    Ok(merged)
}

fn decode_jwt_payload_claims(jwt: &str) -> Option<Map<String, Value>> {
    let mut parts = jwt.trim().split('.');
    let _header = parts.next()?;
    let payload_b64 = parts.next()?;
    let _sig = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let decoded = base64url_decode(payload_b64)?;
    let val: Value = serde_json::from_slice(&decoded).ok()?;
    val.as_object().cloned()
}

trait AsyncReadWrite: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncReadWrite for T {}

fn build_sso_tls_connector(
    ca_cert_path: Option<&std::path::Path>,
    tls_compat: OutboundTlsCompat,
) -> Result<TlsConnector, String> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    if let Some(ca_path) = ca_cert_path {
        let pem = std::fs::read_to_string(ca_path)
            .map_err(|e| format!("failed reading XCAD_SSO_CA_CERT_PATH: {e}"))?;
        let certs = parse_pem_certificates(&pem);
        if certs.is_empty() {
            return Err("XCAD_SSO_CA_CERT_PATH contained no PEM certificates".to_string());
        }
        for cert in certs {
            roots
                .add(cert)
                .map_err(|e| format!("invalid PEM certificate in XCAD_SSO_CA_CERT_PATH: {e}"))?;
        }
    }

    let cfg = build_outbound_tls_config_with_roots_and_compat(roots, tls_compat)
        .map_err(|e| format!("failed configuring SSO TLS client: {e}"))?;
    Ok(TlsConnector::from(Arc::new(cfg)))
}

fn sanitize_sso_log_error(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_SSO_LOG_ERROR_CHARS));
    let mut truncated = false;
    for (count, c) in raw.chars().enumerate() {
        if count >= MAX_SSO_LOG_ERROR_CHARS {
            truncated = true;
            break;
        }
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    if truncated {
        let keep_end = out
            .char_indices()
            .nth(MAX_SSO_LOG_ERROR_CHARS - 3)
            .map_or(out.len(), |(idx, _)| idx);
        out.truncate(keep_end);
        out.push_str("...");
    }
    out
}

fn format_sso_tls_handshake_error_with_compat(
    host: &str,
    err: &std::io::Error,
    tls_compat: OutboundTlsCompat,
) -> String {
    let tls_err = err
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<RustlsError>());

    match (tls_compat, tls_err) {
        (
            OutboundTlsCompat::Modern,
            Some(
                RustlsError::PeerIncompatible(
                    PeerIncompatible::ServerTlsVersionIsDisabledByOurConfig
                    | PeerIncompatible::ServerDoesNotSupportTls12Or13,
                )
                | RustlsError::PeerMisbehaved(
                    PeerMisbehaved::SelectedTls12UsingTls13VersionExtension
                    | PeerMisbehaved::IllegalHelloRetryRequestWithUnsupportedVersion,
                )
                | RustlsError::InvalidMessage(InvalidMessage::UnknownProtocolVersion)
                | RustlsError::AlertReceived(AlertDescription::ProtocolVersion),
            ),
        ) => format!(
            "TLS 1.3 handshake with '{host}' failed: {err} (the IAM token/userinfo endpoint must support TLS 1.3; TLS 1.2 is disabled — set XCAD_OUTBOUND_TLS_COMPAT=tls12 only if connecting to a legacy TLS 1.2 enterprise IAM)"
        ),
        (
            OutboundTlsCompat::Modern,
            Some(RustlsError::AlertReceived(
                AlertDescription::HandshakeFailure | AlertDescription::InsufficientSecurity,
            )),
        ) => format!(
            "TLS 1.3 handshake with '{host}' failed: {err} (TLS 1.2 is disabled; check that the IAM token/userinfo endpoint supports TLS 1.3 or configure XCAD_OUTBOUND_TLS_COMPAT=tls12 for legacy TLS 1.2 enterprise IAMs)"
        ),
        (
            _,
            Some(
                RustlsError::InvalidCertificate(_)
                | RustlsError::NoCertificatesPresented
                | RustlsError::UnsupportedNameType
                | RustlsError::InvalidCertRevocationList(_),
            ),
        ) => format!(
            "TLS handshake with '{host}' failed: {err} (verify the IAM server certificate chain or configure XCAD_SSO_CA_CERT_PATH for a private CA)"
        ),
        (OutboundTlsCompat::Modern, _) => format!("TLS 1.3 handshake with '{host}' failed: {err}"),
        (OutboundTlsCompat::Tls12, _) => {
            format!("TLS 1.2/1.3 handshake with '{host}' failed: {err}")
        }
    }
}

#[cfg(test)]
fn format_sso_tls_handshake_error(host: &str, err: &std::io::Error) -> String {
    format_sso_tls_handshake_error_with_compat(host, err, OutboundTlsCompat::Modern)
}

async fn resolve_sso_target_addr(parsed: &ParsedHttpUrl) -> Result<SocketAddr, String> {
    if let Ok(ip) = parsed.host.parse::<IpAddr>() {
        if classify_ip(ip) == IpTier::Tier1AlwaysForbidden {
            return Err(format!(
                "SSO endpoint address {ip} is permanently forbidden"
            ));
        }
        return Ok(SocketAddr::new(ip, parsed.port));
    }
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((parsed.host.as_str(), parsed.port))
        .await
        .map_err(|e| format!("DNS resolution failed for '{}': {e}", parsed.host))?
        .collect();
    if addrs.is_empty() {
        return Err(format!(
            "DNS resolution returned no addresses for '{}'",
            parsed.host
        ));
    }
    for addr in &addrs {
        if classify_ip(addr.ip()) == IpTier::Tier1AlwaysForbidden {
            return Err(format!(
                "SSO endpoint resolved address {} is permanently forbidden",
                addr.ip()
            ));
        }
    }
    Ok(addrs[0])
}

/// Performs an outbound HTTP/1.1 (`http://` or `tokio-rustls` `https://`) request to a configured
/// SSO IAM endpoint using the strict default `Modern` TLS 1.3 profile, permanently blocking Tier 1
/// cloud IMDS / link-local addresses.
pub async fn sso_http_request(
    method: &str,
    raw_url: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
    ca_cert_path: Option<&std::path::Path>,
) -> Result<(u16, Vec<u8>), String> {
    sso_http_request_with_tls_compat(
        method,
        raw_url,
        extra_headers,
        body,
        ca_cert_path,
        OutboundTlsCompat::Modern,
    )
    .await
}

/// Performs an outbound HTTP/1.1 (`http://` or `tokio-rustls` `https://`) request to a configured
/// SSO IAM endpoint with an explicit [`OutboundTlsCompat`] profile.
pub async fn sso_http_request_with_tls_compat(
    method: &str,
    raw_url: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
    ca_cert_path: Option<&std::path::Path>,
    tls_compat: OutboundTlsCompat,
) -> Result<(u16, Vec<u8>), String> {
    let trimmed = raw_url.trim();
    let is_https = trimmed
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"));
    let parsed = ParsedHttpUrl::parse(trimmed).map_err(|e| e.to_string())?;

    tokio::time::timeout(SSO_HTTP_TIMEOUT, async move {
        let pinned_addr = resolve_sso_target_addr(&parsed).await?;
        let tcp = TcpStream::connect(pinned_addr)
            .await
            .map_err(|e| format!("TCP connect to {pinned_addr} failed: {e}"))?;

        let mut stream: Pin<Box<dyn AsyncReadWrite>> = if is_https {
            let connector = build_sso_tls_connector(ca_cert_path, tls_compat)?;
            let server_name = ServerName::try_from(parsed.host.clone())
                .map_err(|_| format!("invalid TLS SNI server name '{}'", parsed.host))?;
            let tls = connector.connect(server_name, tcp).await.map_err(|e| {
                format_sso_tls_handshake_error_with_compat(&parsed.host, &e, tls_compat)
            })?;
            Box::pin(tls)
        } else {
            Box::pin(tcp)
        };

        let mut req_head = format!(
            "{method} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: xCAD-SSO/1.0\r\nConnection: close\r\n",
            parsed.path_and_query,
            parsed.host_header()
        );
        for (k, v) in extra_headers {
            req_head.push_str(k);
            req_head.push_str(": ");
            req_head.push_str(v);
            req_head.push_str("\r\n");
        }
        if let Some(payload) = body {
            req_head.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        }
        req_head.push_str("\r\n");

        stream
            .write_all(req_head.as_bytes())
            .await
            .map_err(|e| format!("failed writing SSO HTTP request headers: {e}"))?;
        if let Some(payload) = body {
            stream
                .write_all(payload)
                .await
                .map_err(|e| format!("failed writing SSO HTTP request body: {e}"))?;
        }
        stream
            .flush()
            .await
            .map_err(|e| format!("failed flushing SSO HTTP request: {e}"))?;

        let mut resp_buf = Vec::with_capacity(4096);
        let mut tmp = [0u8; 4096];
        let mut parsed_head: Option<(usize, u16, Option<usize>, bool)> = None;
        let max_total_bytes = MAX_SSO_HTTP_HEADERS_BYTES + MAX_SSO_HTTP_RESPONSE_BYTES;

        loop {
            let n = stream
                .read(&mut tmp)
                .await
                .map_err(|e| format!("failed reading SSO HTTP response: {e}"))?;
            if n == 0 {
                if let Some((body_start, _, Some(expected_len), false)) = parsed_head {
                    if resp_buf.len().saturating_sub(body_start) < expected_len {
                        return Err(
                            "truncated SSO HTTP response body before Content-Length".to_string()
                        );
                    }
                }
                break;
            }

            let remain = max_total_bytes.saturating_sub(resp_buf.len());
            let take = n.min(remain);
            resp_buf.extend_from_slice(&tmp[..take]);

            if parsed_head.is_none() {
                if let Some(pos) = resp_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    if pos > MAX_SSO_HTTP_HEADERS_BYTES {
                        return Err("SSO HTTP response headers exceed size limit".to_string());
                    }
                    let (status, content_len, is_chunked) =
                        parse_http_headers_meta(&resp_buf[..pos])?;
                    if content_len.is_some_and(|cl| cl > MAX_SSO_HTTP_RESPONSE_BYTES) {
                        return Err(
                            "SSO HTTP response Content-Length exceeds size limit".to_string()
                        );
                    }
                    parsed_head = Some((pos + 4, status, content_len, is_chunked));
                } else if resp_buf.len() > MAX_SSO_HTTP_HEADERS_BYTES {
                    return Err("SSO HTTP response headers exceed size limit".to_string());
                }
            }

            if let Some((body_start, _, content_len, is_chunked)) = parsed_head {
                let body_slice = &resp_buf[body_start..];
                if is_chunked {
                    if is_chunked_body_complete(body_slice)? {
                        break;
                    }
                    if body_slice.len() > MAX_SSO_HTTP_RESPONSE_BYTES + 4096 {
                        return Err("chunked SSO HTTP response exceeds size limit".to_string());
                    }
                } else if let Some(expected_len) = content_len {
                    if body_slice.len() >= expected_len {
                        resp_buf.truncate(body_start + expected_len);
                        break;
                    }
                } else if body_slice.len() >= MAX_SSO_HTTP_RESPONSE_BYTES {
                    break;
                }
            }
        }

        let Some((body_start, status, _, is_chunked)) = parsed_head else {
            return Err("malformed SSO HTTP response".to_string());
        };
        let raw_body = &resp_buf[body_start..];
        let body = if is_chunked {
            decode_chunked_body(raw_body)?
        } else {
            raw_body.to_vec()
        };
        Ok((status, body))
    })
    .await
    .map_err(|_| "SSO HTTP request timed out".to_string())?
}

fn parse_http_headers_meta(head_bytes: &[u8]) -> Result<(u16, Option<usize>, bool), String> {
    let head_str = std::str::from_utf8(head_bytes)
        .map_err(|_| "non-UTF-8 SSO HTTP response headers".to_string())?;
    let mut lines = head_str.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| "empty SSO HTTP response".to_string())?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("malformed SSO HTTP status line '{status_line}'"))?;

    let mut is_chunked = false;
    let mut content_len: Option<usize> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let name = k.trim();
            if name.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            } else if name.eq_ignore_ascii_case("content-length") {
                let parsed_cl = v
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| "invalid SSO HTTP Content-Length header".to_string())?;
                if let Some(prev) = content_len {
                    if prev != parsed_cl {
                        return Err("conflicting SSO HTTP Content-Length headers".to_string());
                    }
                }
                content_len = Some(parsed_cl);
            }
        }
    }
    Ok((status, content_len, is_chunked))
}

fn is_chunked_body_complete(mut input: &[u8]) -> Result<bool, String> {
    let mut total_decoded: usize = 0;
    loop {
        let Some(crlf) = input.windows(2).position(|w| w == b"\r\n") else {
            return Ok(false);
        };
        let size_line = std::str::from_utf8(&input[..crlf])
            .map_err(|_| "invalid chunk size encoding".to_string())?;
        let hex_len = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex_len, 16)
            .map_err(|_| format!("invalid chunk size '{hex_len}'"))?;
        input = &input[crlf + 2..];
        if chunk_len == 0 {
            if input.starts_with(b"\r\n") {
                return Ok(true);
            }
            if input.windows(4).any(|w| w == b"\r\n\r\n") {
                return Ok(true);
            }
            return Ok(false);
        }
        total_decoded = total_decoded
            .checked_add(chunk_len)
            .ok_or_else(|| "chunked HTTP body size overflow".to_string())?;
        if total_decoded > MAX_SSO_HTTP_RESPONSE_BYTES {
            return Err("chunked HTTP body exceeds maximum allowed size".to_string());
        }
        let need = chunk_len
            .checked_add(2)
            .ok_or_else(|| "chunk size overflow".to_string())?;
        if input.len() < need {
            return Ok(false);
        }
        if &input[chunk_len..need] != b"\r\n" {
            return Err("missing CRLF after chunk payload".to_string());
        }
        input = &input[need..];
    }
}

fn decode_chunked_body(mut input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let Some(crlf) = input.windows(2).position(|w| w == b"\r\n") else {
            return Err("truncated chunked HTTP body".to_string());
        };
        let size_line = std::str::from_utf8(&input[..crlf])
            .map_err(|_| "invalid chunk size encoding".to_string())?;
        let hex_len = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex_len, 16)
            .map_err(|_| format!("invalid chunk size '{hex_len}'"))?;
        input = &input[crlf + 2..];
        if chunk_len == 0 {
            if input.starts_with(b"\r\n") || input.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
            return Err("truncated chunked trailer terminator".to_string());
        }
        let next_len = out
            .len()
            .checked_add(chunk_len)
            .ok_or_else(|| "chunked HTTP body size overflow".to_string())?;
        if next_len > MAX_SSO_HTTP_RESPONSE_BYTES {
            return Err("chunked HTTP body exceeds maximum allowed size".to_string());
        }
        let need = chunk_len
            .checked_add(2)
            .ok_or_else(|| "chunk size overflow".to_string())?;
        if input.len() < need {
            return Err("truncated chunk payload".to_string());
        }
        if &input[chunk_len..need] != b"\r\n" {
            return Err("missing CRLF after chunk payload".to_string());
        }
        out.extend_from_slice(&input[..chunk_len]);
        input = &input[need..];
    }
    Ok(out)
}

fn base64_std_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if i + 2 < input.len() {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        }
        i += 3;
    }
    out
}

fn base64_decode_char(b: u8, url_safe: bool) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' if !url_safe => Some(62),
        b'/' if !url_safe => Some(63),
        b'-' if url_safe => Some(62),
        b'_' if url_safe => Some(63),
        _ => None,
    }
}

fn base64_decode_inner(raw: &str, url_safe: bool) -> Option<Vec<u8>> {
    let trimmed = raw.trim().trim_end_matches('=');
    let bytes = trimmed.as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut i = 0;
    while i < bytes.len() {
        let rem = bytes.len() - i;
        let v0 = base64_decode_char(bytes[i], url_safe)?;
        let v1 = base64_decode_char(bytes[i + 1], url_safe)?;
        out.push((v0 << 2) | (v1 >> 4));
        if rem >= 3 {
            let v2 = base64_decode_char(bytes[i + 2], url_safe)?;
            out.push((v1 << 4) | (v2 >> 2));
            if rem >= 4 {
                let v3 = base64_decode_char(bytes[i + 3], url_safe)?;
                out.push((v2 << 6) | v3);
            }
        }
        i += 4;
    }
    Some(out)
}

fn base64url_decode(raw: &str) -> Option<Vec<u8>> {
    base64_decode_inner(raw, true)
}

fn parse_pem_certificates(pem: &str) -> Vec<CertificateDer<'static>> {
    let mut certs = Vec::new();
    let mut in_block = false;
    let mut b64_buf = String::new();

    for line in pem.lines() {
        let trimmed = line.trim();
        if trimmed == "-----BEGIN CERTIFICATE-----" {
            in_block = true;
            b64_buf.clear();
        } else if trimmed == "-----END CERTIFICATE-----" && in_block {
            in_block = false;
            if let Some(der) = base64_decode_inner(&b64_buf, false) {
                certs.push(CertificateDer::from(der));
            }
            b64_buf.clear();
        } else if in_block {
            for ch in trimmed.chars() {
                if !ch.is_ascii_whitespace() {
                    b64_buf.push(ch);
                }
            }
        }
    }
    certs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_roundtrip_and_chunked_decoder_work() {
        for sample in [
            b"" as &[u8],
            b"f",
            b"fo",
            b"foo",
            b"foob",
            b"fooba",
            b"foobar",
        ] {
            let enc = base64url_encode(sample);
            let dec = base64url_decode(&enc).unwrap();
            assert_eq!(dec.as_slice(), sample);
        }
        assert_eq!(base64_std_encode(b"xcad:secret"), "eGNhZDpzZWNyZXQ=");
        let chunked = b"5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\n\r\n";
        assert!(is_chunked_body_complete(chunked).unwrap());
        assert_eq!(decode_chunked_body(chunked).unwrap(), b"hello world");

        let chunked_with_trailer = b"5\r\nhello\r\n0\r\nX-Trailer: ok\r\n\r\n";
        assert!(is_chunked_body_complete(chunked_with_trailer).unwrap());
        assert_eq!(decode_chunked_body(chunked_with_trailer).unwrap(), b"hello");

        // Missing final trailer CRLF must be incomplete and fail decoding.
        let truncated_trailer = b"5\r\nhello\r\n0\r\n";
        assert!(!is_chunked_body_complete(truncated_trailer).unwrap());
        assert!(decode_chunked_body(truncated_trailer).is_err());

        // Overflowing chunk length must fail cleanly without panic.
        let huge_chunk = b"ffffffffffffffff\r\nabcd\r\n0\r\n\r\n";
        assert!(is_chunked_body_complete(huge_chunk).is_err());
        assert!(decode_chunked_body(huge_chunk).is_err());
    }

    #[tokio::test]
    async fn sso_outbound_http_client_blocks_cloud_imds_endpoints() {
        for imds in [
            "http://169.254.169.254/latest/meta-data/",
            "http://[fd00:ec2::254]/latest/meta-data/",
        ] {
            let err = sso_http_request("GET", imds, &[], None, None)
                .await
                .unwrap_err();
            assert!(
                err.contains("permanently forbidden"),
                "expected Tier 1 IMDS block for {imds}, got: {err}"
            );
        }
    }

    #[tokio::test]
    async fn sso_log_error_sanitizes_peer_control_chars_and_caps_length_preserving_tls_hints() {
        // 1. Peer-supplied bare LF, CR, ESC in malformed HTTP status line and chunk size MUST be
        //    neutralized when sanitized for stderr logging.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let long_tail = "X".repeat(2048);
        let server_long_tail = long_tail.clone();
        let server = tokio::spawn(async move {
            let responses = [
                // Malformed status line with bare LF + ANSI ESC log-forging payload
                b"HTTP/1.1\nFAKE LOG LINE\x1b[31m\r\n\r\n".to_vec(),
                // Valid 200 chunked header with bare LF + ESC in chunk-size line
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nBAD\nFORGED\x1b[0m\r\n"
                    .to_vec(),
                // Over-long malformed status line (> 2 KiB) containing bare LF
                format!("HTTP/1.1 {server_long_tail}\nFORGED\r\n\r\n").into_bytes(),
            ];
            for resp in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut req = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    req.extend_from_slice(&chunk[..n]);
                    if req.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let _ = sock.write_all(&resp).await;
                let _ = sock.shutdown().await;
            }
        });

        let url = format!("http://{addr}/token");
        let lf_status_err = sso_http_request("POST", &url, &[], None, None)
            .await
            .unwrap_err();
        assert!(
            lf_status_err.contains('\n') && lf_status_err.contains('\x1b'),
            "raw status-line error should contain peer LF/ESC before sanitization, got: {lf_status_err:?}"
        );
        let clean_status = sanitize_sso_log_error(&lf_status_err);
        assert!(
            !clean_status
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
            "sanitized status-line log must contain no control chars: {clean_status:?}"
        );
        assert!(clean_status.contains("malformed SSO HTTP status line"));

        let lf_chunk_err = sso_http_request("POST", &url, &[], None, None)
            .await
            .unwrap_err();
        assert!(
            lf_chunk_err.contains('\n') && lf_chunk_err.contains('\x1b'),
            "raw chunk-size error should contain peer LF/ESC before sanitization, got: {lf_chunk_err:?}"
        );
        let clean_chunk = sanitize_sso_log_error(&lf_chunk_err);
        assert!(
            !clean_chunk
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
            "sanitized chunk-size log must contain no control chars: {clean_chunk:?}"
        );
        assert!(clean_chunk.contains("invalid chunk size"));

        let overlong_err = sso_http_request("POST", &url, &[], None, None)
            .await
            .unwrap_err();
        assert!(overlong_err.chars().count() > MAX_SSO_LOG_ERROR_CHARS);
        let clean_overlong = sanitize_sso_log_error(&overlong_err);
        assert_eq!(clean_overlong.chars().count(), MAX_SSO_LOG_ERROR_CHARS);
        assert!(clean_overlong.ends_with("..."));
        assert!(!clean_overlong.chars().any(char::is_control));

        server.await.unwrap();

        // 2. Direct CR, LF, ESC, and Unicode line/paragraph separators are neutralized.
        let clean_unicode = sanitize_sso_log_error("a\r\nb\x1bc\u{2028}d\u{2029}e");
        assert_eq!(clean_unicode, "a  b c d e");

        // 3. Normal TLS 1.3 and private-CA hints (even with a long DNS hostname) are preserved intact.
        let long_host = format!("{}.idp.corp.example.com", "iam-node-01".repeat(8));
        let tls13_err = format_sso_tls_handshake_error(
            &long_host,
            &std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                RustlsError::PeerIncompatible(
                    PeerIncompatible::ServerTlsVersionIsDisabledByOurConfig,
                ),
            ),
        );
        assert_eq!(sanitize_sso_log_error(&tls13_err), tls13_err);
        assert!(sanitize_sso_log_error(&tls13_err)
            .contains("must support TLS 1.3; TLS 1.2 is disabled"));

        let ca_err = format_sso_tls_handshake_error(
            &long_host,
            &std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                RustlsError::InvalidCertificate(
                    tokio_rustls::rustls::CertificateError::UnknownIssuer,
                ),
            ),
        );
        assert_eq!(sanitize_sso_log_error(&ca_err), ca_err);
        assert!(sanitize_sso_log_error(&ca_err).contains("XCAD_SSO_CA_CERT_PATH"));
    }
}
