//! Outbound HTTP/HTTPS webhook delivery with 3-tier SSRF protection and DNS-rebinding defense.
//!
//! - **Tier 1 (Always Blocked)**: Link-local / cloud metadata (`169.254.0.0/16`,
//!   `::ffff:169.254.0.0/112`, `fe80::/10`), unspecified (`0.0.0.0/8`, `::`), multicast
//!   (`224.0.0.0/4`, `ff00::/8`), reserved/broadcast (`240.0.0.0/4`), non-`http`/`https` schemes,
//!   embedded credentials, and control/whitespace characters. Cannot be bypassed by any env var.
//! - **Tier 2 (Private / Loopback)**: RFC 1918, `127.0.0.0/8`, `::1`, `fc00::/7`, CGNAT
//!   `100.64.0.0/10`, and their IPv4-mapped IPv6 equivalents. Allowed by default for enterprise
//!   intranet webhooks (`XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY=1`), blocked when set to `0` unless
//!   explicitly listed in `XCAD_OPENAPI_ALLOWED_HOSTS`.
//! - **Tier 3 (Public Internet)**: Globally routable unicast addresses.
//! - **DNS Rebinding & Redirect Pinning**: Every hop (initial + up to `5` redirects) resolves DNS,
//!   validates all returned IPs, and connects TCP directly to the validated `SocketAddr` (while
//!   preserving original hostname for HTTP `Host` and TLS SNI).

use rustls_pki_types::ServerName;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

/// Default total outbound webhook delivery timeout (`5,000 ms`).
pub const DEFAULT_WEBHOOK_TIMEOUT: Duration = Duration::from_millis(5_000);
/// Maximum HTTP `3xx` redirect hops followed per webhook delivery.
pub const MAX_WEBHOOK_REDIRECTS: usize = 5;
/// Maximum response bytes read from a webhook endpoint (`64 KiB`).
const MAX_WEBHOOK_RESPONSE_BYTES: usize = 64 * 1024;
/// Maximum permitted URL length (`2048` bytes).
const MAX_NOTIFY_URL_BYTES: usize = 2048;

/// Runtime SSRF policy controlling outbound `notifyUrl` webhooks.
#[derive(Clone, Debug)]
pub struct SsrfPolicy {
    pub allow_private_notify: bool,
    pub allowed_hosts: Vec<String>,
    pub timeout: Duration,
    pub max_redirects: usize,
}

impl Default for SsrfPolicy {
    fn default() -> Self {
        Self {
            allow_private_notify: true,
            allowed_hosts: Vec::new(),
            timeout: DEFAULT_WEBHOOK_TIMEOUT,
            max_redirects: MAX_WEBHOOK_REDIRECTS,
        }
    }
}

impl SsrfPolicy {
    /// Constructs policy from `XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY` and `XCAD_OPENAPI_ALLOWED_HOSTS`.
    #[must_use]
    pub fn from_env() -> Self {
        let allow_private_notify = std::env::var("XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"))
            .unwrap_or(true);
        let allowed_hosts = std::env::var("XCAD_OPENAPI_ALLOWED_HOSTS")
            .map(|raw| {
                raw.split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        Self {
            allow_private_notify,
            allowed_hosts,
            timeout: DEFAULT_WEBHOOK_TIMEOUT,
            max_redirects: MAX_WEBHOOK_REDIRECTS,
        }
    }

    #[must_use]
    pub fn is_host_allowed(&self, host: &str) -> bool {
        let normalized = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
        self.allowed_hosts.iter().any(|h| {
            h.trim()
                .trim_matches(['[', ']'])
                .eq_ignore_ascii_case(&normalized)
        })
    }
}

/// Structured error returned by SSRF pre-validation and outbound webhook delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SsrfError {
    Blocked(String),
    InvalidUrl(String),
    DeliveryFailed(String),
}

impl fmt::Display for SsrfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Blocked(m) => write!(f, "SSRF policy blocked notifyUrl: {m}"),
            Self::InvalidUrl(m) => write!(f, "invalid notifyUrl: {m}"),
            Self::DeliveryFailed(m) => write!(f, "webhook delivery failed: {m}"),
        }
    }
}

impl std::error::Error for SsrfError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpTier {
    Tier1AlwaysForbidden,
    Tier2PrivateOrLoopback,
    Tier3Public,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HttpScheme {
    Http,
    Https,
}

impl HttpScheme {
    const fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }
}

/// Parsed and sanitized HTTP/HTTPS URL components.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedHttpUrl {
    scheme: HttpScheme,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
    pub is_ipv6_literal: bool,
}

impl ParsedHttpUrl {
    /// Strictly parses an HTTP/HTTPS URL, rejecting non-HTTP schemes, embedded credentials,
    /// control/whitespace characters, and malformed hosts/ports.
    pub fn parse(raw: &str) -> Result<Self, SsrfError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(SsrfError::InvalidUrl("URL must be non-empty".to_string()));
        }
        if trimmed.len() > MAX_NOTIFY_URL_BYTES {
            return Err(SsrfError::InvalidUrl("URL exceeds 2048 bytes".to_string()));
        }
        if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(SsrfError::Blocked(
                "URL contains forbidden whitespace or control characters".to_string(),
            ));
        }

        let (scheme, rest) = if let Some(r) = strip_ascii_prefix_ignore_case(trimmed, "http://") {
            (HttpScheme::Http, r)
        } else if let Some(r) = strip_ascii_prefix_ignore_case(trimmed, "https://") {
            (HttpScheme::Https, r)
        } else {
            return Err(SsrfError::Blocked(
                "only http:// and https:// schemes are permitted".to_string(),
            ));
        };

        // Strip fragment (#...) before separating authority and path/query.
        let no_frag = rest.split('#').next().unwrap_or(rest);
        let auth_end = no_frag.find(['/', '?']).unwrap_or(no_frag.len());
        let authority = &no_frag[..auth_end];
        let tail = &no_frag[auth_end..];

        if authority.is_empty() {
            return Err(SsrfError::InvalidUrl("URL missing host".to_string()));
        }
        if authority.contains('@') {
            return Err(SsrfError::Blocked(
                "embedded URL credentials are forbidden".to_string(),
            ));
        }
        if authority.contains('\\') {
            return Err(SsrfError::Blocked(
                "backslash in URL authority is forbidden".to_string(),
            ));
        }

        let (host, port, is_ipv6_literal) = if let Some(after_open) = authority.strip_prefix('[') {
            let Some(close_idx) = after_open.find(']') else {
                return Err(SsrfError::InvalidUrl(
                    "unclosed IPv6 host bracket".to_string(),
                ));
            };
            let ipv6_str = &after_open[..close_idx];
            if ipv6_str.parse::<Ipv6Addr>().is_err() {
                return Err(SsrfError::InvalidUrl(format!(
                    "invalid IPv6 literal '{ipv6_str}'"
                )));
            }
            let port_part = &after_open[close_idx + 1..];
            let port = parse_optional_port(port_part, scheme.default_port())?;
            (ipv6_str.to_ascii_lowercase(), port, true)
        } else {
            let (host_raw, port) = if let Some((h, p)) = authority.rsplit_once(':') {
                if h.contains(':') {
                    return Err(SsrfError::InvalidUrl(
                        "unbracketed IPv6 literal in URL".to_string(),
                    ));
                }
                let parsed_port = p
                    .parse::<u16>()
                    .map_err(|_| SsrfError::InvalidUrl(format!("invalid port '{p}'")))?;
                if parsed_port == 0 {
                    return Err(SsrfError::InvalidUrl("port 0 is forbidden".to_string()));
                }
                (h, parsed_port)
            } else {
                (authority, scheme.default_port())
            };
            let host_clean = host_raw.trim_end_matches('.');
            if host_clean.is_empty()
                || host_clean
                    .bytes()
                    .any(|b| !(b.is_ascii_alphanumeric() || b == b'.' || b == b'-'))
            {
                return Err(SsrfError::InvalidUrl(format!(
                    "invalid hostname '{host_raw}'"
                )));
            }
            (host_clean.to_ascii_lowercase(), port, false)
        };

        let path_and_query = if tail.is_empty() {
            "/".to_string()
        } else if tail.starts_with('?') {
            format!("/{tail}")
        } else {
            tail.to_string()
        };

        Ok(Self {
            scheme,
            host,
            port,
            path_and_query,
            is_ipv6_literal,
        })
    }

    #[must_use]
    pub fn host_header(&self) -> String {
        let is_default = self.port == self.scheme.default_port();
        if self.is_ipv6_literal {
            if is_default {
                format!("[{}]", self.host)
            } else {
                format!("[{}]:{}", self.host, self.port)
            }
        } else if is_default {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// Resolves a `Location` redirect header against the current URL.
    pub fn resolve_redirect(&self, location: &str) -> Result<Self, SsrfError> {
        let loc = location.trim();
        if loc.is_empty() {
            return Err(SsrfError::InvalidUrl("empty redirect Location".to_string()));
        }
        if strip_ascii_prefix_ignore_case(loc, "http://").is_some()
            || strip_ascii_prefix_ignore_case(loc, "https://").is_some()
        {
            return Self::parse(loc);
        }
        if loc.starts_with("//") {
            let prefix = match self.scheme {
                HttpScheme::Http => "http:",
                HttpScheme::Https => "https:",
            };
            return Self::parse(&format!("{prefix}{loc}"));
        }
        if loc.contains("://") {
            return Err(SsrfError::Blocked(
                "redirect to non-http/https scheme is forbidden".to_string(),
            ));
        }
        if loc.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(SsrfError::Blocked(
                "redirect Location contains forbidden characters".to_string(),
            ));
        }
        let no_frag = loc.split('#').next().unwrap_or(loc);
        let new_path = if no_frag.starts_with('/') {
            no_frag.to_string()
        } else if no_frag.starts_with('?') {
            let base_path = self.path_and_query.split('?').next().unwrap_or("/");
            format!("{base_path}{no_frag}")
        } else {
            let base_path = self.path_and_query.split('?').next().unwrap_or("/");
            let dir = match base_path.rfind('/') {
                Some(idx) => &base_path[..=idx],
                None => "/",
            };
            format!("{dir}{no_frag}")
        };
        Ok(Self {
            scheme: self.scheme,
            host: self.host.clone(),
            port: self.port,
            path_and_query: new_path,
            is_ipv6_literal: self.is_ipv6_literal,
        })
    }
}

fn strip_ascii_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn parse_optional_port(rest: &str, default_port: u16) -> Result<u16, SsrfError> {
    if rest.is_empty() {
        return Ok(default_port);
    }
    let Some(port_str) = rest.strip_prefix(':') else {
        return Err(SsrfError::InvalidUrl(format!(
            "unexpected trailing authority characters '{rest}'"
        )));
    };
    let port = port_str
        .parse::<u16>()
        .map_err(|_| SsrfError::InvalidUrl(format!("invalid port '{port_str}'")))?;
    if port == 0 {
        return Err(SsrfError::InvalidUrl("port 0 is forbidden".to_string()));
    }
    Ok(port)
}

/// Classifies an IP address into the 3-tier xCAD SSRF security matrix.
/// IPv4-mapped IPv6 addresses (`::ffff:a.b.c.d`) are unwrapped and classified identically to IPv4.
#[must_use]
pub fn classify_ip(ip: IpAddr) -> IpTier {
    match ip {
        IpAddr::V4(v4) => classify_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return classify_ipv4(mapped_v4);
            }
            let segs = v6.segments();
            // Also catch IPv4-compatible legacy ::a.b.c.d except :: and ::1.
            if v6.is_unspecified() || v6.is_multicast() {
                return IpTier::Tier1AlwaysForbidden;
            }
            // fe80::/10 link-local
            if (segs[0] & 0xFFC0) == 0xFE80 {
                return IpTier::Tier1AlwaysForbidden;
            }
            // ::1 loopback or fc00::/7 unique local (ULA)
            if v6.is_loopback() || (segs[0] & 0xFE00) == 0xFC00 {
                return IpTier::Tier2PrivateOrLoopback;
            }
            IpTier::Tier3Public
        }
    }
}

#[must_use]
fn classify_ipv4(v4: Ipv4Addr) -> IpTier {
    let oct = v4.octets();
    // Tier 1: link-local / cloud metadata (169.254.0.0/16), unspecified (0.0.0.0/8),
    // multicast (224.0.0.0/4), reserved / broadcast (240.0.0.0/4).
    if v4.is_link_local() || oct[0] == 0 || v4.is_multicast() || oct[0] >= 240 {
        return IpTier::Tier1AlwaysForbidden;
    }
    // Tier 2: loopback (127.0.0.0/8), RFC 1918 private, CGNAT (100.64.0.0/10).
    let is_cgnat = oct[0] == 100 && (oct[1] & 0xC0) == 64;
    if v4.is_loopback() || v4.is_private() || is_cgnat {
        return IpTier::Tier2PrivateOrLoopback;
    }
    IpTier::Tier3Public
}

/// Evaluates whether `ip` (resolved for `host`) is permitted under `policy`.
pub fn check_ip_allowed(host: &str, ip: IpAddr, policy: &SsrfPolicy) -> Result<(), SsrfError> {
    match classify_ip(ip) {
        IpTier::Tier1AlwaysForbidden => Err(SsrfError::Blocked(format!(
            "target address {ip} is in a permanently forbidden range"
        ))),
        IpTier::Tier2PrivateOrLoopback => {
            if policy.allow_private_notify || policy.is_host_allowed(host) {
                Ok(())
            } else {
                Err(SsrfError::Blocked(format!(
                    "private/loopback target address {ip} is blocked by policy"
                )))
            }
        }
        IpTier::Tier3Public => Ok(()),
    }
}

/// Resolves `parsed.host` using a caller-supplied async resolver and validates **all** returned
/// addresses against `policy`, returning the pinned `SocketAddr` list for direct TCP connection.
pub async fn resolve_and_validate_with<F, Fut>(
    parsed: &ParsedHttpUrl,
    policy: &SsrfPolicy,
    resolver: &F,
) -> Result<Vec<SocketAddr>, SsrfError>
where
    F: Fn(String, u16) -> Fut,
    Fut: Future<Output = Result<Vec<SocketAddr>, String>>,
{
    if let Ok(ip) = parsed.host.parse::<IpAddr>() {
        check_ip_allowed(&parsed.host, ip, policy)?;
        return Ok(vec![SocketAddr::new(ip, parsed.port)]);
    }

    let addrs = resolver(parsed.host.clone(), parsed.port)
        .await
        .map_err(|e| {
            SsrfError::Blocked(format!("DNS resolution failed for '{}': {e}", parsed.host))
        })?;
    if addrs.is_empty() {
        return Err(SsrfError::Blocked(format!(
            "DNS resolution returned no addresses for '{}'",
            parsed.host
        )));
    }
    for addr in &addrs {
        check_ip_allowed(&parsed.host, addr.ip(), policy)?;
    }
    Ok(addrs)
}

async fn system_dns_resolve(host: String, port: u16) -> Result<Vec<SocketAddr>, String> {
    let iter = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| e.to_string())?;
    Ok(iter.collect())
}

/// Synchronously pre-validates `notify_url` (parsing, scheme, credentials, DNS resolution, and
/// 3-tier IP check) BEFORE any source/artifact slices are persisted to disk.
pub async fn validate_notify_url(
    notify_url: &str,
    policy: &SsrfPolicy,
) -> Result<(ParsedHttpUrl, Vec<SocketAddr>), SsrfError> {
    let parsed = ParsedHttpUrl::parse(notify_url)?;
    let addrs = tokio::time::timeout(
        policy.timeout,
        resolve_and_validate_with(&parsed, policy, &system_dns_resolve),
    )
    .await
    .map_err(|_| {
        SsrfError::Blocked("DNS lookup timed out during notifyUrl validation".to_string())
    })??;
    Ok((parsed, addrs))
}

fn shared_tls_connector() -> &'static TlsConnector {
    static CONNECTOR: OnceLock<TlsConnector> = OnceLock::new();
    CONNECTOR.get_or_init(|| {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        #[allow(deprecated)]
        let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("rustls safe default TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        TlsConnector::from(Arc::new(cfg))
    })
}

/// Posts a JSON webhook payload to `notify_url`, following up to `policy.max_redirects` redirects
/// with per-hop DNS validation and direct pinned `SocketAddr` TCP/TLS connections (defeating DNS
/// Rebinding), bounded by `policy.timeout`.
pub async fn post_json_webhook(
    notify_url: &str,
    json_body: &[u8],
    policy: &SsrfPolicy,
) -> Result<u16, SsrfError> {
    post_json_webhook_with_resolver(notify_url, json_body, policy, &system_dns_resolve).await
}

/// Testable webhook delivery entry point accepting a custom DNS resolver (e.g. for DNS Rebinding tests).
pub async fn post_json_webhook_with_resolver<F, Fut>(
    notify_url: &str,
    json_body: &[u8],
    policy: &SsrfPolicy,
    resolver: &F,
) -> Result<u16, SsrfError>
where
    F: Fn(String, u16) -> Fut,
    Fut: Future<Output = Result<Vec<SocketAddr>, String>>,
{
    tokio::time::timeout(
        policy.timeout,
        post_json_webhook_inner(notify_url, json_body, policy, resolver),
    )
    .await
    .map_err(|_| SsrfError::DeliveryFailed("webhook delivery timed out".to_string()))?
}

async fn post_json_webhook_inner<F, Fut>(
    notify_url: &str,
    json_body: &[u8],
    policy: &SsrfPolicy,
    resolver: &F,
) -> Result<u16, SsrfError>
where
    F: Fn(String, u16) -> Fut,
    Fut: Future<Output = Result<Vec<SocketAddr>, String>>,
{
    let mut current = ParsedHttpUrl::parse(notify_url)?;
    for hop in 0..=policy.max_redirects {
        let addrs = resolve_and_validate_with(&current, policy, resolver).await?;
        let pinned_addr = addrs[0];
        let (status, location) = send_single_http_post(&current, pinned_addr, json_body).await?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop >= policy.max_redirects {
                return Err(SsrfError::Blocked(format!(
                    "webhook exceeded maximum redirect hops ({})",
                    policy.max_redirects
                )));
            }
            let Some(loc) = location else {
                return Err(SsrfError::DeliveryFailed(format!(
                    "redirect status {status} missing Location header"
                )));
            };
            current = current.resolve_redirect(&loc)?;
            continue;
        }
        return Ok(status);
    }
    Err(SsrfError::Blocked("redirect loop detected".to_string()))
}

trait AsyncReadWrite: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncReadWrite for T {}

async fn send_single_http_post(
    url: &ParsedHttpUrl,
    pinned_addr: SocketAddr,
    json_body: &[u8],
) -> Result<(u16, Option<String>), SsrfError> {
    let tcp = TcpStream::connect(pinned_addr).await.map_err(|e| {
        SsrfError::DeliveryFailed(format!("TCP connect to {pinned_addr} failed: {e}"))
    })?;
    let mut stream: Pin<Box<dyn AsyncReadWrite>> = match url.scheme {
        HttpScheme::Http => Box::pin(tcp),
        HttpScheme::Https => {
            let server_name = ServerName::try_from(url.host.clone()).map_err(|_| {
                SsrfError::InvalidUrl(format!("invalid TLS SNI server name '{}'", url.host))
            })?;
            let tls = shared_tls_connector()
                .connect(server_name, tcp)
                .await
                .map_err(|e| {
                    SsrfError::DeliveryFailed(format!(
                        "TLS handshake with '{}' failed: {e}",
                        url.host
                    ))
                })?;
            Box::pin(tls)
        }
    };

    let req_head = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nUser-Agent: xCAD-Webhook/1.0\r\nConnection: close\r\n\r\n",
        url.path_and_query,
        url.host_header(),
        json_body.len()
    );
    stream
        .write_all(req_head.as_bytes())
        .await
        .map_err(|e| SsrfError::DeliveryFailed(format!("failed writing request headers: {e}")))?;
    stream
        .write_all(json_body)
        .await
        .map_err(|e| SsrfError::DeliveryFailed(format!("failed writing request body: {e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| SsrfError::DeliveryFailed(format!("failed flushing request: {e}")))?;

    let mut resp_buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    loop {
        let n = stream
            .read(&mut tmp)
            .await
            .map_err(|e| SsrfError::DeliveryFailed(format!("failed reading response: {e}")))?;
        if n == 0 {
            break;
        }
        let remain = MAX_WEBHOOK_RESPONSE_BYTES.saturating_sub(resp_buf.len());
        let take = n.min(remain);
        resp_buf.extend_from_slice(&tmp[..take]);
        if resp_buf.len() >= MAX_WEBHOOK_RESPONSE_BYTES {
            break;
        }
    }

    parse_http_response_head(&resp_buf)
}

fn parse_http_response_head(raw: &[u8]) -> Result<(u16, Option<String>), SsrfError> {
    let head_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(raw.len());
    let head_text = std::str::from_utf8(&raw[..head_end])
        .map_err(|_| SsrfError::DeliveryFailed("non-UTF-8 HTTP response header".to_string()))?;
    let mut lines = head_text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| SsrfError::DeliveryFailed("empty HTTP response".to_string()))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            SsrfError::DeliveryFailed(format!("malformed HTTP status line '{status_line}'"))
        })?;
    let mut location = None;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("location") {
                location = Some(val.trim().to_string());
                break;
            }
        }
    }
    Ok((status, location))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;

    #[test]
    fn tier1_always_blocked_even_with_private_allowed_and_allowlist() {
        let policy = SsrfPolicy {
            allow_private_notify: true,
            allowed_hosts: vec![
                "169.254.169.254".to_string(),
                "::ffff:169.254.169.254".to_string(),
                "fe80::1".to_string(),
                "0.0.0.0".to_string(),
            ],
            ..SsrfPolicy::default()
        };
        let blocked_ips = [
            "169.254.169.254",
            "169.254.0.1",
            "::ffff:169.254.169.254",
            "fe80::1",
            "0.0.0.0",
            "::",
            "224.0.0.1",
            "255.255.255.255",
            "ff02::1",
        ];
        for ip_str in blocked_ips {
            let ip: IpAddr = ip_str.parse().unwrap();
            assert_eq!(classify_ip(ip), IpTier::Tier1AlwaysForbidden, "{ip_str}");
            assert!(
                matches!(
                    check_ip_allowed(ip_str, ip, &policy),
                    Err(SsrfError::Blocked(_))
                ),
                "Tier 1 IP {ip_str} must never be bypassable"
            );
        }
    }

    #[test]
    fn tier2_private_loopback_respects_policy_and_allowlist() {
        let default_policy = SsrfPolicy::default();
        let strict_policy = SsrfPolicy {
            allow_private_notify: false,
            allowed_hosts: vec!["webhook.corp.local".to_string()],
            ..SsrfPolicy::default()
        };
        let priv_ips = [
            "127.0.0.1",
            "10.0.0.5",
            "172.16.0.9",
            "192.168.1.50",
            "100.64.0.1",
            "::1",
            "fc00::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
        ];
        for ip_str in priv_ips {
            let ip: IpAddr = ip_str.parse().unwrap();
            assert_eq!(classify_ip(ip), IpTier::Tier2PrivateOrLoopback, "{ip_str}");
            assert!(check_ip_allowed("any.local", ip, &default_policy).is_ok());
            assert!(matches!(
                check_ip_allowed("any.local", ip, &strict_policy),
                Err(SsrfError::Blocked(_))
            ));
            assert!(check_ip_allowed("webhook.corp.local", ip, &strict_policy).is_ok());
        }

        // Public IPv4 passes under both policies.
        let pub_ip: IpAddr = "93.184.216.34".parse().unwrap();
        assert_eq!(classify_ip(pub_ip), IpTier::Tier3Public);
        assert!(check_ip_allowed("example.com", pub_ip, &strict_policy).is_ok());
    }

    #[test]
    fn url_parser_rejects_non_http_credentials_and_crlf() {
        assert!(matches!(
            ParsedHttpUrl::parse("ftp://example.com/hook"),
            Err(SsrfError::Blocked(_))
        ));
        assert!(matches!(
            ParsedHttpUrl::parse("http://user:pass@127.0.0.1/hook"),
            Err(SsrfError::Blocked(_))
        ));
        assert!(matches!(
            ParsedHttpUrl::parse("http://127.0.0.1/hook\r\nX-Injected: 1"),
            Err(SsrfError::Blocked(_))
        ));
        let ok = ParsedHttpUrl::parse("https://[::1]:8443/cb?x=1#frag").unwrap();
        assert_eq!(ok.host, "::1");
        assert_eq!(ok.port, 8443);
        assert_eq!(ok.path_and_query, "/cb?x=1");
        assert_eq!(ok.host_header(), "[::1]:8443");
    }

    #[tokio::test]
    async fn webhook_follows_redirect_and_blocks_dns_rebinding_to_metadata_ip() {
        // Local loopback server that first responds 307 -> http://rebind.test/final,
        // where our mock resolver resolves hop 1 to loopback and hop 2 to 169.254.169.254.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://rebind.test:{}/step2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                addr.port()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = Arc::clone(&calls);
        let resolver = move |_host: String, port: u16| {
            let n = calls_c.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    Ok(vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)])
                } else {
                    // Simulated DNS Rebinding on hop 2 -> cloud metadata IP!
                    Ok(vec![SocketAddr::new(
                        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
                        port,
                    )])
                }
            }
        };

        let policy = SsrfPolicy::default();
        let url = format!("http://rebind.test:{}/step1", addr.port());
        let res = post_json_webhook_with_resolver(&url, b"{\"ok\":true}", &policy, &resolver).await;
        assert!(
            matches!(res, Err(SsrfError::Blocked(ref m)) if m.contains("169.254.169.254")),
            "DNS rebinding to 169.254.169.254 must be blocked, got {res:?}"
        );
        let _ = server_task.await;
    }

    #[tokio::test]
    async fn webhook_delivers_json_payload_to_local_http_endpoint() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            let mut tmp = [0u8; 1024];
            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&tmp[..n]);
                if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    if req.len() >= pos + 4 + 13 {
                        break;
                    }
                }
            }
            sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK")
                .await
                .unwrap();
            String::from_utf8_lossy(&req).to_string()
        });

        let url = format!("http://127.0.0.1:{}/webhook", addr.port());
        let status = post_json_webhook(&url, b"{\"job\":\"123\"}", &SsrfPolicy::default())
            .await
            .expect("webhook POST ok");
        assert_eq!(status, 200);
        let received = server_task.await.unwrap();
        assert!(received.starts_with("POST /webhook HTTP/1.1"));
        assert!(received.ends_with("{\"job\":\"123\"}"));
    }
}
