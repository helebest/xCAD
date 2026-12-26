//! Outbound HTTP/HTTPS webhook delivery with 3-tier SSRF protection and DNS-rebinding defense.
//!
//! - **Tier 1 (Always Blocked)**: Link-local / cloud metadata (`169.254.0.0/16`,
//!   `::ffff:169.254.0.0/112`, `fe80::/10`), unspecified (`0.0.0.0/8`, `::`), discard (`100::/64`),
//!   multicast (`224.0.0.0/4`, `ff00::/8`), reserved/broadcast (`240.0.0.0/4`), non-`http`/`https`
//!   schemes, embedded credentials, and control/whitespace characters. Cannot be bypassed by any env var.
//! - **Tier 2 (Private / Loopback)**: RFC 1918, `127.0.0.0/8`, `::1`, `fc00::/7`, `fec0::/10`,
//!   CGNAT `100.64.0.0/10`, and their IPv4-mapped / IPv4-compatible / NAT64 (`64:ff9b::/96`) IPv6
//!   equivalents. **Blocked by default** (`XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY=0`) unless explicitly
//!   listed in `XCAD_OPENAPI_ALLOWED_HOSTS` (recommended) or opted in via
//!   `XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY=1`.
//! - **Tier 3 (Public Internet)**: Globally routable unicast addresses.
//! - **DNS Rebinding & Redirect Pinning**: Every hop (initial + up to `5` redirects) resolves DNS,
//!   validates all returned IPs, and connects TCP directly to the validated `SocketAddr` (while
//!   preserving original hostname for HTTP `Host` and TLS SNI).
//! - **Post-Quantum Hybrid TLS 1.3**: Outbound HTTPS webhooks use `tokio-rustls` backed by
//!   `aws-lc-rs`, enforce TLS 1.3 only (TLS 1.2 disabled), and prefer hybrid `X25519MLKEM768`
//!   key exchange.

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

/// Outbound HTTPS TLS compatibility profile (`XCAD_OUTBOUND_TLS_COMPAT`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutboundTlsCompat {
    /// Strict modern baseline: TLS 1.3 only (TLS 1.2 disabled) with hybrid post-quantum
    /// `X25519MLKEM768` preferred first, followed by `[X25519, SECP256R1, SECP384R1]`.
    #[default]
    Modern,
    /// Controlled enterprise/XinChuang compatibility mode: permits TLS 1.3 and TLS 1.2 with
    /// classical ECDHE `[X25519, SECP256R1, SECP384R1]` (omitting post-quantum `X25519MLKEM768`
    /// so legacy IAM servers and security gateways that reject oversized ClientHello frames can
    /// complete handshakes cleanly).
    Tls12,
}

impl OutboundTlsCompat {
    /// Parses `XCAD_OUTBOUND_TLS_COMPAT` from the process environment, failing closed on any
    /// unrecognized value.
    pub fn from_env() -> Result<Self, String> {
        let raw = std::env::var("XCAD_OUTBOUND_TLS_COMPAT").ok();
        Self::parse_env(raw.as_deref())
    }

    /// Deterministic parser for `XCAD_OUTBOUND_TLS_COMPAT` (`None` / `""` / `"modern"` -> `Modern`;
    /// `"tls12"` -> `Tls12`; any other value fails closed with an actionable error).
    pub fn parse_env(raw: Option<&str>) -> Result<Self, String> {
        let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::Modern);
        };
        match trimmed.to_ascii_lowercase().as_str() {
            "modern" => Ok(Self::Modern),
            "tls12" => Ok(Self::Tls12),
            other => Err(format!(
                "invalid XCAD_OUTBOUND_TLS_COMPAT '{other}' (expected 'modern' or 'tls12')"
            )),
        }
    }
}

/// Runtime SSRF policy controlling outbound `notifyUrl` webhooks.
#[derive(Clone, Debug)]
pub struct SsrfPolicy {
    pub allow_private_notify: bool,
    pub allowed_hosts: Vec<String>,
    pub timeout: Duration,
    pub max_redirects: usize,
    pub tls_compat: OutboundTlsCompat,
}

impl Default for SsrfPolicy {
    fn default() -> Self {
        Self {
            allow_private_notify: false,
            allowed_hosts: Vec::new(),
            timeout: DEFAULT_WEBHOOK_TIMEOUT,
            max_redirects: MAX_WEBHOOK_REDIRECTS,
            tls_compat: OutboundTlsCompat::Modern,
        }
    }
}

fn parse_allowed_host_entry(entry: &str) -> Option<(&str, Option<u16>)> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_open) = trimmed.strip_prefix('[') {
        let (ipv6_host, rest) = after_open.split_once(']')?;
        if ipv6_host.is_empty() {
            return None;
        }
        if rest.is_empty() {
            return Some((ipv6_host, None));
        }
        let port = rest.strip_prefix(':')?.parse::<u16>().ok()?;
        if port == 0 {
            return None;
        }
        return Some((ipv6_host, Some(port)));
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        // Unbracketed IPv6 literal (e.g. "::1") contains more than one ':'.
        if host.contains(':') {
            return Some((trimmed, None));
        }
        if host.is_empty() {
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        if port == 0 {
            return None;
        }
        return Some((host, Some(port)));
    }
    Some((trimmed, None))
}

impl SsrfPolicy {
    /// Constructs policy from `XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY` (defaults to `false`),
    /// `XCAD_OPENAPI_ALLOWED_HOSTS` (comma-separated `host` or `host:port` entries), and
    /// `XCAD_OUTBOUND_TLS_COMPAT` (defaults to `modern`, failing closed on invalid values).
    pub fn from_env_strict() -> Result<Self, String> {
        let allow_private = std::env::var("XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY").ok();
        let allowed_hosts = std::env::var("XCAD_OPENAPI_ALLOWED_HOSTS").ok();
        let tls_compat = std::env::var("XCAD_OUTBOUND_TLS_COMPAT").ok();
        Self::from_env_values_with_tls(
            allow_private.as_deref(),
            allowed_hosts.as_deref(),
            tls_compat.as_deref(),
        )
    }

    /// Constructs policy from environment variables using `OutboundTlsCompat::Modern` fallback if
    /// `XCAD_OUTBOUND_TLS_COMPAT` is unset (prefer [`Self::from_env_strict`] at server startup).
    #[must_use]
    pub fn from_env() -> Self {
        let allow_private = std::env::var("XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY").ok();
        let allowed_hosts = std::env::var("XCAD_OPENAPI_ALLOWED_HOSTS").ok();
        let tls_compat = OutboundTlsCompat::from_env().unwrap_or(OutboundTlsCompat::Modern);
        let mut policy = Self::from_env_values(allow_private.as_deref(), allowed_hosts.as_deref());
        policy.tls_compat = tls_compat;
        policy
    }

    /// Deterministic parser for SSRF + outbound TLS environment variables.
    pub fn from_env_values_with_tls(
        allow_private: Option<&str>,
        allowed_hosts_raw: Option<&str>,
        tls_compat_raw: Option<&str>,
    ) -> Result<Self, String> {
        let tls_compat = OutboundTlsCompat::parse_env(tls_compat_raw)?;
        let mut policy = Self::from_env_values(allow_private, allowed_hosts_raw);
        policy.tls_compat = tls_compat;
        Ok(policy)
    }

    /// Deterministic parser for SSRF environment variables (`XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY`
    /// defaults to `false`; only `"1"`, `"true"`, or `"yes"` enables blanket private targets).
    #[must_use]
    pub fn from_env_values(allow_private: Option<&str>, allowed_hosts_raw: Option<&str>) -> Self {
        let allow_private_notify = allow_private
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
        let allowed_hosts = allowed_hosts_raw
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
            tls_compat: OutboundTlsCompat::Modern,
        }
    }

    #[must_use]
    pub fn is_host_allowed(&self, host: &str) -> bool {
        let normalized = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
        self.allowed_hosts.iter().any(|entry| {
            parse_allowed_host_entry(entry).is_some_and(|(h, port_opt)| {
                port_opt.is_none() && h.eq_ignore_ascii_case(&normalized)
            })
        })
    }

    /// Returns `true` when `(host, port)` matches either a host-only entry (`host`) or an
    /// explicit `host:port` / `[ipv6]:port` entry in `allowed_hosts`.
    #[must_use]
    pub fn is_host_port_allowed(&self, host: &str, port: u16) -> bool {
        let normalized = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
        self.allowed_hosts.iter().any(|entry| {
            parse_allowed_host_entry(entry).is_some_and(|(h, port_opt)| {
                h.eq_ignore_ascii_case(&normalized) && port_opt.is_none_or(|p| p == port)
            })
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
    /// Permanently blocks `https://` -> `http://` scheme downgrades.
    pub fn resolve_redirect(&self, location: &str) -> Result<Self, SsrfError> {
        let loc = location.trim();
        if loc.is_empty() {
            return Err(SsrfError::InvalidUrl("empty redirect Location".to_string()));
        }
        if strip_ascii_prefix_ignore_case(loc, "http://").is_some()
            || strip_ascii_prefix_ignore_case(loc, "https://").is_some()
        {
            let next = Self::parse(loc)?;
            if self.scheme == HttpScheme::Https && next.scheme == HttpScheme::Http {
                return Err(SsrfError::Blocked(
                    "HTTPS to HTTP redirect downgrade is forbidden".to_string(),
                ));
            }
            return Ok(next);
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
    if s.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    {
        s.get(prefix.len()..)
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
/// Unwraps IPv4-mapped (`::ffff:a.b.c.d`), SIIT (`::ffff:0:a.b.c.d`), deprecated IPv4-compatible
/// (`::a.b.c.d`), well-known NAT64 (`64:ff9b::/96`), local NAT64 (`64:ff9b:1::/48`), 6to4
/// (`2002::/16`), and Teredo (`2001:0000::/32`) addresses, permanently blocks cloud IMDS endpoints
/// (`169.254.0.0/16`, `100.100.100.200`, `fd00:ec2::254`), and default-denies non-global ranges.
#[must_use]
pub fn classify_ip(ip: IpAddr) -> IpTier {
    match ip {
        IpAddr::V4(v4) => classify_ipv4(v4),
        IpAddr::V6(v6) => {
            if v6.is_unspecified() || v6.is_multicast() {
                return IpTier::Tier1AlwaysForbidden;
            }
            let segs = v6.segments();
            // AWS IPv6 IMDS (fd00:ec2::254) — permanently forbidden cloud metadata endpoint.
            if segs == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254] {
                return IpTier::Tier1AlwaysForbidden;
            }
            // Discard prefix 100::/64 (RFC 6666) and link-local fe80::/10.
            if (segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0)
                || (segs[0] & 0xFFC0) == 0xFE80
            {
                return IpTier::Tier1AlwaysForbidden;
            }
            if v6.is_loopback() {
                return IpTier::Tier2PrivateOrLoopback;
            }
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return classify_ipv4(mapped_v4);
            }
            // RFC 2765 / RFC 6052 SIIT IPv4-translated (::ffff:0:0/96 -> [0,0,0,0,0xffff,0,hi,lo]).
            if segs[0..4] == [0, 0, 0, 0] && segs[4] == 0xffff && segs[5] == 0 {
                let embedded = Ipv4Addr::from((u32::from(segs[6]) << 16) | u32::from(segs[7]));
                return classify_ipv4(embedded);
            }
            if let Some(compat_v4) = v6.to_ipv4() {
                return classify_ipv4(compat_v4);
            }
            // NAT64 well-known prefix 64:ff9b::/96 (RFC 6052).
            if segs[0] == 0x0064
                && segs[1] == 0xff9b
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0
                && segs[5] == 0
            {
                let embedded = Ipv4Addr::from((u32::from(segs[6]) << 16) | u32::from(segs[7]));
                return classify_ipv4(embedded);
            }
            // RFC 8215 local-use NAT64 64:ff9b:1::/48 (never globally routable).
            if segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2] == 0x0001 {
                let embedded = Ipv4Addr::from((u32::from(segs[6]) << 16) | u32::from(segs[7]));
                return match classify_ipv4(embedded) {
                    IpTier::Tier1AlwaysForbidden => IpTier::Tier1AlwaysForbidden,
                    _ => IpTier::Tier2PrivateOrLoopback,
                };
            }
            // RFC 3056 6to4 2002::/16 (embeds IPv4 in segs[1..=2]; deprecated tunnel range).
            if segs[0] == 0x2002 {
                let embedded = Ipv4Addr::from((u32::from(segs[1]) << 16) | u32::from(segs[2]));
                return match classify_ipv4(embedded) {
                    IpTier::Tier1AlwaysForbidden => IpTier::Tier1AlwaysForbidden,
                    _ => IpTier::Tier2PrivateOrLoopback,
                };
            }
            // RFC 4380 Teredo 2001:0000::/32 (server IPv4 in segs[2..=3], inverted client IPv4 in segs[6..=7]).
            if segs[0] == 0x2001 && segs[1] == 0x0000 {
                let server = Ipv4Addr::from((u32::from(segs[2]) << 16) | u32::from(segs[3]));
                let client = Ipv4Addr::from((u32::from(!segs[6]) << 16) | u32::from(!segs[7]));
                if matches!(classify_ipv4(server), IpTier::Tier1AlwaysForbidden)
                    || matches!(classify_ipv4(client), IpTier::Tier1AlwaysForbidden)
                {
                    return IpTier::Tier1AlwaysForbidden;
                }
                return IpTier::Tier2PrivateOrLoopback;
            }
            // Non-global IETF special ranges inside 2000::/3:
            // - 2001:db8::/32 (RFC 3849 documentation)
            // - 3fff::/20 (RFC 9637 documentation)
            // - 2001:2::/48 (RFC 5180 benchmarking)
            // - 2001:10::/28 & 2001:20::/28 (ORCHID / ORCHIDv2)
            let is_doc_or_special_global = (segs[0] == 0x2001 && segs[1] == 0x0db8)
                || (segs[0] == 0x3fff && (segs[1] & 0xf000) == 0)
                || (segs[0] == 0x2001 && segs[1] == 0x0002 && segs[2] == 0)
                || (segs[0] == 0x2001
                    && ((segs[1] & 0xfff0) == 0x0010 || (segs[1] & 0xfff0) == 0x0020));
            if is_doc_or_special_global {
                return IpTier::Tier2PrivateOrLoopback;
            }
            // fc00::/7 unique local (ULA), deprecated fec0::/10 site-local, and default-deny
            // any IPv6 address outside IANA Global Unicast 2000::/3.
            if (segs[0] & 0xFE00) == 0xFC00
                || (segs[0] & 0xFFC0) == 0xFEC0
                || (segs[0] & 0xE000) != 0x2000
            {
                return IpTier::Tier2PrivateOrLoopback;
            }
            IpTier::Tier3Public
        }
    }
}

#[must_use]
fn classify_ipv4(v4: Ipv4Addr) -> IpTier {
    let oct = v4.octets();
    // Tier 1: link-local / cloud metadata (169.254.0.0/16), Alibaba Cloud IMDS (100.100.100.200),
    // unspecified (0.0.0.0/8), multicast (224.0.0.0/4), reserved / broadcast (240.0.0.0/4).
    let is_alibaba_imds = oct == [100, 100, 100, 200];
    if v4.is_link_local() || is_alibaba_imds || oct[0] == 0 || v4.is_multicast() || oct[0] >= 240 {
        return IpTier::Tier1AlwaysForbidden;
    }
    // Tier 2: loopback (127.0.0.0/8), RFC 1918 private, CGNAT (100.64.0.0/10),
    // IETF protocol assignments (192.0.0.0/24), RFC 2544 benchmarking / fake-IP (198.18.0.0/15),
    // and RFC 5737 TEST-NET-1/2/3 documentation ranges.
    let is_cgnat = oct[0] == 100 && (oct[1] & 0xC0) == 64;
    let is_ietf_protocol = oct[0] == 192 && oct[1] == 0 && oct[2] == 0;
    let is_benchmarking = oct[0] == 198 && (oct[1] & 0xFE) == 18;
    let is_doc = (oct[0] == 192 && oct[1] == 0 && oct[2] == 2)
        || (oct[0] == 198 && oct[1] == 51 && oct[2] == 100)
        || (oct[0] == 203 && oct[1] == 0 && oct[2] == 113);
    if v4.is_loopback()
        || v4.is_private()
        || is_cgnat
        || is_ietf_protocol
        || is_benchmarking
        || is_doc
    {
        return IpTier::Tier2PrivateOrLoopback;
    }
    IpTier::Tier3Public
}

/// Evaluates whether `ip` (resolved for `host`) is permitted under `policy` (host-only matching).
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

/// Evaluates whether `(host, port, ip)` is permitted under `policy`, honoring optional
/// `host:port` entries in `XCAD_OPENAPI_ALLOWED_HOSTS`.
pub fn check_target_allowed(
    host: &str,
    port: u16,
    ip: IpAddr,
    policy: &SsrfPolicy,
) -> Result<(), SsrfError> {
    match classify_ip(ip) {
        IpTier::Tier1AlwaysForbidden => Err(SsrfError::Blocked(format!(
            "target address {ip} is in a permanently forbidden range"
        ))),
        IpTier::Tier2PrivateOrLoopback => {
            if policy.allow_private_notify || policy.is_host_port_allowed(host, port) {
                Ok(())
            } else {
                Err(SsrfError::Blocked(format!(
                    "private/loopback target address {ip}:{port} is blocked by policy"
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
        check_target_allowed(&parsed.host, parsed.port, ip, policy)?;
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
        check_target_allowed(&parsed.host, addr.port(), addr.ip(), policy)?;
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

/// Builds the shared outbound HTTPS rustls `ClientConfig` using `aws-lc-rs` according to the
/// requested [`OutboundTlsCompat`] profile:
/// - `Modern` (default): TLS 1.3 only (TLS 1.2 disabled) with hybrid post-quantum
///   `X25519MLKEM768` preferred first, followed by `[X25519, SECP256R1, SECP384R1]`.
/// - `Tls12`: TLS 1.3 + TLS 1.2 with classical ECDHE `[X25519, SECP256R1, SECP384R1]` (no PQ
///   ClientHello expansion).
pub(crate) fn build_outbound_tls_config_with_roots_and_compat(
    roots: RootCertStore,
    compat: OutboundTlsCompat,
) -> Result<ClientConfig, String> {
    let mut provider = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider();
    let versions: &[&'static tokio_rustls::rustls::SupportedProtocolVersion] = match compat {
        OutboundTlsCompat::Modern => {
            provider.kx_groups = vec![
                tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768,
                tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::X25519,
                tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::SECP256R1,
                tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::SECP384R1,
            ];
            &[&tokio_rustls::rustls::version::TLS13]
        }
        OutboundTlsCompat::Tls12 => {
            provider.kx_groups = vec![
                tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::X25519,
                tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::SECP256R1,
                tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::SECP384R1,
            ];
            &[
                &tokio_rustls::rustls::version::TLS13,
                &tokio_rustls::rustls::version::TLS12,
            ]
        }
    };
    let cfg = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(versions)
        .map_err(|e| format!("failed configuring outbound TLS client: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(cfg)
}

/// Builds the shared outbound HTTPS rustls `ClientConfig` using the strict `Modern` TLS 1.3 policy.
pub(crate) fn build_outbound_tls_config_with_roots(
    roots: RootCertStore,
) -> Result<ClientConfig, String> {
    build_outbound_tls_config_with_roots_and_compat(roots, OutboundTlsCompat::Modern)
}

/// Builds the outbound webhook rustls `ClientConfig` using the shared outbound TLS 1.3 policy.
pub fn build_webhook_tls_config_with_roots(
    roots: RootCertStore,
) -> Result<ClientConfig, SsrfError> {
    build_outbound_tls_config_with_roots(roots).map_err(SsrfError::DeliveryFailed)
}

/// Builds the outbound webhook rustls `ClientConfig` with an explicit [`OutboundTlsCompat`] mode.
pub fn build_webhook_tls_config_with_roots_and_compat(
    roots: RootCertStore,
    compat: OutboundTlsCompat,
) -> Result<ClientConfig, SsrfError> {
    build_outbound_tls_config_with_roots_and_compat(roots, compat)
        .map_err(SsrfError::DeliveryFailed)
}

fn shared_tls_connector(compat: OutboundTlsCompat) -> Result<&'static TlsConnector, SsrfError> {
    static MODERN_CONNECTOR: OnceLock<Result<TlsConnector, String>> = OnceLock::new();
    static TLS12_CONNECTOR: OnceLock<Result<TlsConnector, String>> = OnceLock::new();
    let slot = match compat {
        OutboundTlsCompat::Modern => &MODERN_CONNECTOR,
        OutboundTlsCompat::Tls12 => &TLS12_CONNECTOR,
    };
    let res = slot.get_or_init(|| {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        build_webhook_tls_config_with_roots_and_compat(roots, compat)
            .map(|cfg| TlsConnector::from(Arc::new(cfg)))
            .map_err(|e| e.to_string())
    });
    res.as_ref()
        .map_err(|e| SsrfError::DeliveryFailed(e.clone()))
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
        let (status, location) =
            send_single_http_post(&current, &addrs, json_body, policy.tls_compat).await?;
        if matches!(status, 301 | 302 | 307 | 308) {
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

async fn connect_any_validated(pinned_addrs: &[SocketAddr]) -> Result<TcpStream, SsrfError> {
    let mut last_err: Option<String> = None;
    for &addr in pinned_addrs {
        match TcpStream::connect(addr).await {
            Ok(tcp) => return Ok(tcp),
            Err(e) => {
                last_err = Some(format!("TCP connect to {addr} failed: {e}"));
            }
        }
    }
    Err(SsrfError::DeliveryFailed(last_err.unwrap_or_else(|| {
        "no validated webhook socket addresses available".to_string()
    })))
}

async fn send_single_http_post(
    url: &ParsedHttpUrl,
    pinned_addrs: &[SocketAddr],
    json_body: &[u8],
    tls_compat: OutboundTlsCompat,
) -> Result<(u16, Option<String>), SsrfError> {
    let tcp = connect_any_validated(pinned_addrs).await?;
    let mut stream: Pin<Box<dyn AsyncReadWrite>> = match url.scheme {
        HttpScheme::Http => Box::pin(tcp),
        HttpScheme::Https => {
            let server_name = ServerName::try_from(url.host.clone()).map_err(|_| {
                SsrfError::InvalidUrl(format!("invalid TLS SNI server name '{}'", url.host))
            })?;
            let tls = shared_tls_connector(tls_compat)?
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
    let mut req_buf = Vec::with_capacity(req_head.len() + json_body.len());
    req_buf.extend_from_slice(req_head.as_bytes());
    req_buf.extend_from_slice(json_body);
    stream
        .write_all(&req_buf)
        .await
        .map_err(|e| SsrfError::DeliveryFailed(format!("failed writing request: {e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| SsrfError::DeliveryFailed(format!("failed flushing request: {e}")))?;

    let mut resp_buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    loop {
        match stream.read(&mut tmp).await {
            Ok(0) => break,
            Ok(n) => {
                let remain = MAX_WEBHOOK_RESPONSE_BYTES.saturating_sub(resp_buf.len());
                let take = n.min(remain);
                resp_buf.extend_from_slice(&tmp[..take]);
                if resp_buf.len() >= MAX_WEBHOOK_RESPONSE_BYTES {
                    break;
                }
            }
            // RFC 9112 §9.6: peers responding with `Connection: close` may trigger a late TCP RST
            // after already transmitting the complete HTTP response header block (`\r\n\r\n`).
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) && resp_buf.windows(4).any(|w| w == b"\r\n\r\n") =>
            {
                break;
            }
            Err(e) => {
                return Err(SsrfError::DeliveryFailed(format!(
                    "failed reading response: {e}"
                )));
            }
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
    fn tier2_private_loopback_blocked_by_default_and_respects_allowlist() {
        let default_policy = SsrfPolicy::default();
        assert!(!default_policy.allow_private_notify);
        assert!(!SsrfPolicy::from_env_values(None, None).allow_private_notify);
        assert!(!SsrfPolicy::from_env_values(Some(""), None).allow_private_notify);
        assert!(!SsrfPolicy::from_env_values(Some("0"), None).allow_private_notify);
        assert!(SsrfPolicy::from_env_values(Some("1"), None).allow_private_notify);
        assert!(SsrfPolicy::from_env_values(Some("true"), None).allow_private_notify);

        let allowlist_policy =
            SsrfPolicy::from_env_values(None, Some("webhook.corp.local, 10.0.0.5"));
        let opt_in_policy = SsrfPolicy::from_env_values(Some("1"), None);

        let priv_ips = [
            "127.0.0.1",
            "10.0.0.5",
            "172.16.0.9",
            "192.168.1.50",
            "100.64.0.1",
            "::1",
            "fc00::1",
            "fec0::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::127.0.0.1",
            "64:ff9b::127.0.0.1",
            "64:ff9b::10.0.0.1",
        ];
        for ip_str in priv_ips {
            let ip: IpAddr = ip_str.parse().unwrap();
            assert_eq!(classify_ip(ip), IpTier::Tier2PrivateOrLoopback, "{ip_str}");
            assert!(
                matches!(
                    check_ip_allowed("any.local", ip, &default_policy),
                    Err(SsrfError::Blocked(_))
                ),
                "default policy must block Tier 2 IP {ip_str}"
            );
            assert!(check_ip_allowed("webhook.corp.local", ip, &allowlist_policy).is_ok());
            assert!(check_ip_allowed("any.local", ip, &opt_in_policy).is_ok());
        }

        // NAT64 and IPv4-compatible wrappers around cloud metadata stay Tier 1 always blocked.
        for meta_ip_str in ["64:ff9b::169.254.169.254", "::169.254.169.254", "100::1"] {
            let ip: IpAddr = meta_ip_str.parse().unwrap();
            assert_eq!(
                classify_ip(ip),
                IpTier::Tier1AlwaysForbidden,
                "{meta_ip_str}"
            );
            assert!(matches!(
                check_ip_allowed("webhook.corp.local", ip, &opt_in_policy),
                Err(SsrfError::Blocked(_))
            ));
        }

        // Public IPv4 passes under default policy.
        let pub_ip: IpAddr = "93.184.216.34".parse().unwrap();
        assert_eq!(classify_ip(pub_ip), IpTier::Tier3Public);
        assert!(check_ip_allowed("example.com", pub_ip, &default_policy).is_ok());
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
            // Drain complete HTTP request (headers + Content-Length body) before writing the
            // 307 response and shutting down, preventing BSD/macOS TCP RST (os error 54) on
            // unread receive-buffer bytes.
            let mut req = Vec::new();
            let mut buf = [0u8; 2048];
            let mut expected_total: Option<usize> = None;
            loop {
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
                if expected_total.is_none() {
                    if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&req[..pos]);
                        let cl = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    v.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                        expected_total = Some(pos + 4 + cl);
                    }
                }
                if expected_total.is_some_and(|tot| req.len() >= tot) {
                    break;
                }
            }
            let resp = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://rebind.test:{}/step2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                addr.port()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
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

        let policy = SsrfPolicy {
            allowed_hosts: vec!["rebind.test".to_string()],
            ..SsrfPolicy::default()
        };
        let url = format!("http://rebind.test:{}/step1", addr.port());
        let res = post_json_webhook_with_resolver(&url, b"{\"ok\":true}", &policy, &resolver).await;
        assert!(
            matches!(res, Err(SsrfError::Blocked(ref m)) if m.contains("169.254.169.254")),
            "DNS rebinding to 169.254.169.254 must be blocked, got {res:?}"
        );
        let _ = server_task.await;
    }

    #[tokio::test]
    async fn webhook_delivers_json_payload_to_allowlisted_local_http_endpoint_and_blocks_default() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://127.0.0.1:{}/webhook", addr.port());

        // Default policy MUST block loopback webhook delivery before connecting.
        let blocked = post_json_webhook(&url, b"{\"job\":\"123\"}", &SsrfPolicy::default()).await;
        assert!(
            matches!(blocked, Err(SsrfError::Blocked(_))),
            "default SsrfPolicy must block loopback webhook, got {blocked:?}"
        );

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

        let allowlist_policy = SsrfPolicy {
            allowed_hosts: vec!["127.0.0.1".to_string()],
            ..SsrfPolicy::default()
        };
        let status = post_json_webhook(&url, b"{\"job\":\"123\"}", &allowlist_policy)
            .await
            .expect("allowlisted local webhook POST ok");
        assert_eq!(status, 200);
        let received = server_task.await.unwrap();
        assert!(received.starts_with("POST /webhook HTTP/1.1"));
        assert!(received.ends_with("{\"job\":\"123\"}"));
    }

    #[derive(Debug)]
    struct ParsedClientHello {
        supported_versions: Vec<u16>,
        supported_groups: Vec<u16>,
        key_share_groups: Vec<(u16, usize)>,
    }

    fn parse_tls_client_hello(record: &[u8]) -> ParsedClientHello {
        assert!(record.len() > 9, "truncated TLS record");
        assert_eq!(record[0], 0x16, "expected TLS Handshake record");
        let rec_len = u16::from_be_bytes([record[3], record[4]]) as usize;
        let hs = &record[5..5 + rec_len];
        assert_eq!(hs[0], 0x01, "expected ClientHello handshake message");
        let mut pos = 4; // type(1) + len(3)
        pos += 2 + 32; // legacy_version(2) + random(32)
        let sid_len = hs[pos] as usize;
        pos += 1 + sid_len;
        let cs_len = u16::from_be_bytes([hs[pos], hs[pos + 1]]) as usize;
        pos += 2 + cs_len;
        let comp_len = hs[pos] as usize;
        pos += 1 + comp_len;
        let ext_len = u16::from_be_bytes([hs[pos], hs[pos + 1]]) as usize;
        pos += 2;
        let ext_end = pos + ext_len;

        let mut supported_versions = Vec::new();
        let mut supported_groups = Vec::new();
        let mut key_share_groups = Vec::new();

        while pos + 4 <= ext_end {
            let ext_type = u16::from_be_bytes([hs[pos], hs[pos + 1]]);
            let elen = u16::from_be_bytes([hs[pos + 2], hs[pos + 3]]) as usize;
            pos += 4;
            let body = &hs[pos..pos + elen];
            pos += elen;
            match ext_type {
                0x002b => {
                    // supported_versions
                    let vlen = body[0] as usize;
                    for &chunk in body[1..1 + vlen].as_chunks::<2>().0 {
                        supported_versions.push(u16::from_be_bytes(chunk));
                    }
                }
                0x000a => {
                    // supported_groups
                    let glen = u16::from_be_bytes([body[0], body[1]]) as usize;
                    for &chunk in body[2..2 + glen].as_chunks::<2>().0 {
                        supported_groups.push(u16::from_be_bytes(chunk));
                    }
                }
                0x0033 => {
                    // key_share
                    let klen = u16::from_be_bytes([body[0], body[1]]) as usize;
                    let mut p = 2;
                    while p + 4 <= 2 + klen {
                        let group = u16::from_be_bytes([body[p], body[p + 1]]);
                        let share_len = u16::from_be_bytes([body[p + 2], body[p + 3]]) as usize;
                        key_share_groups.push((group, share_len));
                        p += 4 + share_len;
                    }
                }
                _ => {}
            }
        }
        ParsedClientHello {
            supported_versions,
            supported_groups,
            key_share_groups,
        }
    }

    #[tokio::test]
    async fn webhook_tls_client_hello_offers_tls13_only_and_prefers_x25519mlkem768() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let capture_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            // Read the complete first TLS record (ClientHello).
            loop {
                let n = sock.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() >= 5 {
                    let rec_len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
                    if buf.len() >= 5 + rec_len {
                        break;
                    }
                }
            }
            buf
        });

        let policy = SsrfPolicy {
            allowed_hosts: vec!["127.0.0.1".to_string()],
            timeout: Duration::from_secs(3),
            ..SsrfPolicy::default()
        };
        let url = format!("https://127.0.0.1:{}/tls-hook", addr.port());
        let _ = post_json_webhook(&url, b"{}", &policy).await;

        let raw_hello = capture_task.await.unwrap();
        let parsed = parse_tls_client_hello(&raw_hello);

        // Strictly TLS 1.3 (0x0304); TLS 1.2 (0x0303) MUST NOT be offered.
        assert_eq!(
            parsed.supported_versions,
            vec![0x0304],
            "outbound webhook TLS must offer TLS 1.3 only, got {:?}",
            parsed.supported_versions
        );
        // Hybrid post-quantum X25519MLKEM768 (0x11ec) MUST be preferred first, followed by
        // X25519 (0x001d), secp256r1 (0x0017), secp384r1 (0x0018) so rustls reuses the X25519
        // hybrid component share (32 B) instead of computing a 97 B P-384 key share.
        assert_eq!(
            parsed.supported_groups,
            vec![0x11ec, 0x001d, 0x0017, 0x0018],
            "expected [X25519MLKEM768, X25519, secp256r1, secp384r1], got {:?}",
            parsed.supported_groups
        );
        assert_eq!(
            parsed.key_share_groups,
            vec![(0x11ec, 1216), (0x001d, 32)],
            "expected X25519MLKEM768 (1216 B) + reused X25519 (32 B) key shares, got {:?}",
            parsed.key_share_groups
        );

        // Also prove X25519MLKEM768 hybrid KEX completes cleanly end-to-end under aws-lc-rs.
        let group = tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768;
        assert_eq!(
            group.name(),
            tokio_rustls::rustls::NamedGroup::X25519MLKEM768
        );
        let client_kx = group.start().expect("start X25519MLKEM768 client kx");
        let server_kx = group
            .start_and_complete(client_kx.pub_key())
            .expect("server encapsulate X25519MLKEM768");
        let client_secret = client_kx
            .complete(&server_kx.pub_key)
            .expect("client decapsulate X25519MLKEM768");
        assert_eq!(
            client_secret.secret_bytes(),
            server_kx.secret.secret_bytes(),
            "X25519MLKEM768 client/server shared secrets must match"
        );
    }

    #[test]
    fn ssrf_classifier_covers_ipv6_translation_tunnels_special_ranges_and_cloud_imds_tier1() {
        let opt_in = SsrfPolicy::from_env_values(Some("1"), None);
        let default_policy = SsrfPolicy::default();

        // Cloud IMDS endpoints MUST be Tier 1 (permanently blocked even with allow_private_notify=true).
        for tier1_str in [
            "fd00:ec2::254",
            "100.100.100.200",
            "::ffff:0:169.254.169.254",
            "64:ff9b:1::169.254.169.254",
            "2002:a9fe:a9fe::1",
            // Teredo client = 169.254.169.254 => inverted = !0xa9fe = 0x5601
            "2001:0000:4136:e378:8000:63bf:5601:5601",
            "::ffff:100.100.100.200",
        ] {
            let ip: IpAddr = tier1_str.parse().unwrap();
            assert_eq!(classify_ip(ip), IpTier::Tier1AlwaysForbidden, "{tier1_str}");
            assert!(matches!(
                check_ip_allowed("any.host", ip, &opt_in),
                Err(SsrfError::Blocked(_))
            ));
        }

        // Translation/tunnel/documentation/benchmarking ranges MUST NOT classify as Tier3Public.
        for tier2_str in [
            "64:ff9b:1::10.0.0.1",
            "64:ff9b:1::93.184.216.34",
            "::ffff:0:127.0.0.1",
            "::ffff:0:10.0.0.5",
            "2002:7f00:0001::1",
            "2002:0a00:0001::1",
            "2001:0000:4136:e378:8000:63bf:3fff:fdd2",
            "2001:db8::1",
            "3fff::1",
            "2001:2::1",
            "198.18.0.1",
            "198.19.255.254",
            "192.0.0.1",
            "192.0.2.1",
            "198.51.100.1",
            "203.0.113.1",
        ] {
            let ip: IpAddr = tier2_str.parse().unwrap();
            assert_eq!(
                classify_ip(ip),
                IpTier::Tier2PrivateOrLoopback,
                "{tier2_str} must be Tier 2 (non-public)"
            );
            assert!(matches!(
                check_ip_allowed("any.host", ip, &default_policy),
                Err(SsrfError::Blocked(_))
            ));
        }

        // Real global unicast IPv6 remains Tier3Public.
        let pub_v6: IpAddr = "2606:2800:220:1:248:1893:25c8:1946".parse().unwrap();
        assert_eq!(classify_ip(pub_v6), IpTier::Tier3Public);
        assert!(check_ip_allowed("example.com", pub_v6, &default_policy).is_ok());
    }

    #[test]
    fn resolve_redirect_blocks_https_to_http_downgrade_and_allows_https_or_upgrade() {
        let https_src = ParsedHttpUrl::parse("https://hooks.example.com/v1/cb").unwrap();
        assert!(matches!(
            https_src.resolve_redirect("http://hooks.example.com/v1/cb"),
            Err(SsrfError::Blocked(ref m)) if m.contains("downgrade")
        ));
        assert!(matches!(
            https_src.resolve_redirect("HTTP://other.example.com/cb"),
            Err(SsrfError::Blocked(_))
        ));
        // HTTPS -> HTTPS and protocol-relative redirects preserve HTTPS.
        assert!(https_src
            .resolve_redirect("https://hooks.example.com/v2/cb")
            .is_ok());
        assert!(https_src
            .resolve_redirect("//hooks.example.com/v2/cb")
            .is_ok());
        // HTTP -> HTTPS upgrade is permitted.
        let http_src = ParsedHttpUrl::parse("http://hooks.example.com/v1/cb").unwrap();
        assert!(http_src
            .resolve_redirect("https://hooks.example.com/v1/cb")
            .is_ok());
    }

    #[test]
    fn allowed_hosts_supports_optional_host_port_pinning() {
        let policy = SsrfPolicy::from_env_values(
            None,
            Some("127.0.0.1:8095, [::1]:8443, webhook.corp.local:9000, anyport.corp.local"),
        );
        let lo4: IpAddr = "127.0.0.1".parse().unwrap();
        let lo6: IpAddr = "::1".parse().unwrap();
        let priv4: IpAddr = "10.0.0.5".parse().unwrap();

        assert!(check_target_allowed("127.0.0.1", 8095, lo4, &policy).is_ok());
        assert!(matches!(
            check_target_allowed("127.0.0.1", 6379, lo4, &policy),
            Err(SsrfError::Blocked(_))
        ));
        assert!(check_target_allowed("::1", 8443, lo6, &policy).is_ok());
        assert!(matches!(
            check_target_allowed("::1", 9000, lo6, &policy),
            Err(SsrfError::Blocked(_))
        ));
        assert!(check_target_allowed("webhook.corp.local", 9000, priv4, &policy).is_ok());
        assert!(matches!(
            check_target_allowed("webhook.corp.local", 80, priv4, &policy),
            Err(SsrfError::Blocked(_))
        ));
        // Host-only entries continue to allow any port on that host.
        assert!(check_target_allowed("anyport.corp.local", 8080, priv4, &policy).is_ok());
    }

    #[test]
    fn outbound_tls_compat_parser_defaults_modern_accepts_tls12_and_fails_closed_on_invalid() {
        assert_eq!(
            OutboundTlsCompat::parse_env(None).unwrap(),
            OutboundTlsCompat::Modern
        );
        assert_eq!(
            OutboundTlsCompat::parse_env(Some("")).unwrap(),
            OutboundTlsCompat::Modern
        );
        assert_eq!(
            OutboundTlsCompat::parse_env(Some("  modern ")).unwrap(),
            OutboundTlsCompat::Modern
        );
        assert_eq!(
            OutboundTlsCompat::parse_env(Some("MODERN")).unwrap(),
            OutboundTlsCompat::Modern
        );
        assert_eq!(
            OutboundTlsCompat::parse_env(Some("tls12")).unwrap(),
            OutboundTlsCompat::Tls12
        );
        assert_eq!(
            OutboundTlsCompat::parse_env(Some("  TLS12 ")).unwrap(),
            OutboundTlsCompat::Tls12
        );

        for invalid in ["tls10", "ssl3", "1.2", "legacy", "insecure"] {
            let err = OutboundTlsCompat::parse_env(Some(invalid)).unwrap_err();
            assert!(
                err.contains("XCAD_OUTBOUND_TLS_COMPAT"),
                "expected actionable error for '{invalid}', got: {err}"
            );
            assert!(SsrfPolicy::from_env_values_with_tls(None, None, Some(invalid)).is_err());
        }

        let policy_tls12 =
            SsrfPolicy::from_env_values_with_tls(None, Some("127.0.0.1"), Some("tls12")).unwrap();
        assert_eq!(policy_tls12.tls_compat, OutboundTlsCompat::Tls12);
    }

    #[tokio::test]
    async fn webhook_tls_compat_tls12_offers_tls13_and_tls12_with_classical_ecdhe_only() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let capture_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = sock.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() >= 5 {
                    let rec_len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
                    if buf.len() >= 5 + rec_len {
                        break;
                    }
                }
            }
            buf
        });

        let policy = SsrfPolicy {
            allowed_hosts: vec!["127.0.0.1".to_string()],
            timeout: Duration::from_secs(3),
            tls_compat: OutboundTlsCompat::Tls12,
            ..SsrfPolicy::default()
        };
        let url = format!("https://127.0.0.1:{}/tls12-hook", addr.port());
        let _ = post_json_webhook(&url, b"{}", &policy).await;

        let raw_hello = capture_task.await.unwrap();
        let parsed = parse_tls_client_hello(&raw_hello);

        assert_eq!(
            parsed.supported_versions,
            vec![0x0304, 0x0303],
            "tls12 compat mode must offer TLS 1.3 and TLS 1.2, got {:?}",
            parsed.supported_versions
        );
        assert_eq!(
            parsed.supported_groups,
            vec![0x001d, 0x0017, 0x0018],
            "tls12 compat mode must offer classical ECDHE [X25519, secp256r1, secp384r1] without PQ X25519MLKEM768, got {:?}",
            parsed.supported_groups
        );
        assert!(
            !parsed.key_share_groups.iter().any(|(g, _)| *g == 0x11ec),
            "tls12 compat mode must NOT send PQ X25519MLKEM768 key share, got {:?}",
            parsed.key_share_groups
        );
    }
}
