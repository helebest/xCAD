use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::Value;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::{rustls, TlsAcceptor};
use tower::ServiceExt;
use xcad_server::{
    auth::{issue_bearer_token_v2, now_unix_secs, AuthMode, BearerV2Claims, CapabilitySet},
    build_app_router_with_config, build_app_router_with_state,
    converter::SandboxVectorizerConverter,
    sso::{sso_http_request, sso_http_request_with_tls_compat, SsoConfig},
    ssrf::{post_json_webhook, OutboundTlsCompat, SsrfError, SsrfPolicy},
    AppState, ServerConfig,
};

fn make_minimal_dxf() -> Vec<u8> {
    b"0\nSECTION\n2\nENTITIES\n0\nLINE\n5\n100\n8\n0\n10\n0.0\n20\n0.0\n11\n50.0\n21\n0.0\n0\nENDSEC\n0\nEOF\n"
        .to_vec()
}

fn build_multipart_conversion(boundary: &str, notify_url: &str) -> Vec<u8> {
    let dxf = make_minimal_dxf();
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"notifyUrl\"\r\n\r\n");
    body.extend_from_slice(notify_url.as_bytes());
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"plan.dxf\"\r\nContent-Type: application/dxf\r\n\r\n",
    );
    body.extend_from_slice(&dxf);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[test]
fn finding1_binary_fails_closed_without_auth_secret_and_blocks_non_loopback_open_mode() {
    let bin = env!("CARGO_BIN_EXE_xcad-server");
    let data_dir = TempDir::new().unwrap();

    // 1. Running xcad-server with no XCAD_AUTH_* env vars MUST fail closed (bearer default requires secret).
    let out_default = Command::new(bin)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("XCAD_DATA_DIR", data_dir.path())
        .env("XCAD_ADDR", "127.0.0.1:0")
        .output()
        .expect("spawn xcad-server");
    assert!(
        !out_default.status.success(),
        "xcad-server must fail closed when XCAD_AUTH_MODE & XCAD_AUTH_SECRET are unset"
    );
    let stderr_default = String::from_utf8_lossy(&out_default.stderr);
    assert!(
        stderr_default.contains("XCAD_AUTH_SECRET"),
        "expected actionable XCAD_AUTH_SECRET error, got: {stderr_default}"
    );

    // 2. Running xcad-server with XCAD_AUTH_MODE=open on a non-loopback address MUST fail closed.
    let out_non_loopback = Command::new(bin)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("XCAD_DATA_DIR", data_dir.path())
        .env("XCAD_ADDR", "0.0.0.0:0")
        .env("XCAD_AUTH_MODE", "open")
        .output()
        .expect("spawn xcad-server");
    assert!(
        !out_non_loopback.status.success(),
        "xcad-server must refuse XCAD_AUTH_MODE=open on non-loopback 0.0.0.0 without explicit opt-in"
    );
    let stderr_non_loopback = String::from_utf8_lossy(&out_non_loopback.stderr);
    assert!(
        stderr_non_loopback.contains("non-loopback"),
        "expected non-loopback refusal error, got: {stderr_non_loopback}"
    );
}

#[tokio::test]
async fn finding1_cors_denies_arbitrary_origins_blocks_csrf_and_prevents_admin_spoofing() {
    let dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Open;
    cfg.cors_allowed_origins = vec!["https://trusted-app.example.com".to_string()];
    cfg.embed_allowed_origins = vec!["https://Portal.Example.com:443".to_string()];
    let app = build_app_router_with_config(cfg).unwrap();

    // 1. Disallowed origin MUST NOT receive Access-Control-Allow-Origin on OPTIONS or GET /api/v1/*.
    let evil_preflight = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/api/v1/drawings")
                .header(header::ORIGIN, "https://evil.example")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evil_preflight.status(), StatusCode::NO_CONTENT);
    assert!(
        evil_preflight
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none(),
        "disallowed origin must never receive Access-Control-Allow-Origin"
    );
    assert_eq!(
        evil_preflight
            .headers()
            .get(header::VARY)
            .and_then(|v| v.to_str().ok()),
        Some("Origin")
    );

    let evil_get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/session")
                .header(header::ORIGIN, "https://evil.example")
                .header("X-XCad-User-Role", "admin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evil_get.status(), StatusCode::OK);
    assert!(
        evil_get
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none(),
        "disallowed origin must never receive Access-Control-Allow-Origin on GET /api/v1/session"
    );
    // Even in explicit open mode, X-XCad-User-Role: admin MUST NOT grant system:admin.
    let session_json: Value =
        serde_json::from_slice(&to_bytes(evil_get.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let caps: Vec<&str> = session_json["user"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(caps.len(), 8);
    assert!(!caps.contains(&"system:admin"));

    // 2. Cross-origin state-changing simple POST from evil.example MUST be rejected with 403 before handler!
    let boundary = "csrf_bnd_01";
    let body = build_multipart_conversion(boundary, "");
    let evil_post = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "127.0.0.1:8090")
                .header(header::ORIGIN, "https://evil.example")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evil_post.status(), StatusCode::FORBIDDEN);
    let err_json: Value =
        serde_json::from_slice(&to_bytes(evil_post.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(err_json["error"], "forbidden_origin");

    // 3. Disallowed Origin on WebSocket /ws/v1/collab MUST be rejected with 403 (CSWSH defense).
    let evil_ws = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/ws/v1/collab")
                .header(header::HOST, "127.0.0.1:8090")
                .header(header::ORIGIN, "https://evil.example")
                .header(header::CONNECTION, "Upgrade")
                .header(header::UPGRADE, "websocket")
                .header("Sec-WebSocket-Version", "13")
                .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evil_ws.status(), StatusCode::FORBIDDEN);

    // 4. Configured allowlist origins (both XCAD_CORS_ALLOWED_ORIGINS and XCAD_EMBED_ALLOWED_ORIGINS)
    //    receive exact reflected origin (never '*') + Vary: Origin.
    for allowed in [
        "https://trusted-app.example.com",
        "https://portal.example.com",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings")
                    .header(header::ORIGIN, allowed)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(allowed)
        );
        assert_eq!(
            resp.headers()
                .get(header::VARY)
                .and_then(|v| v.to_str().ok()),
            Some("Origin")
        );
    }

    // 5. Same-origin POST (Origin matches Host) succeeds cleanly.
    let same_origin_post = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "127.0.0.1:8090")
                .header(header::ORIGIN, "http://127.0.0.1:8090")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(same_origin_post.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn finding2_default_ssrf_policy_blocks_private_and_loopback_notify_urls() {
    let tmp = TempDir::new().unwrap();
    let secret = b"finding2-bearer-secret-at-least-32b!".to_vec();
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    // Keep untouched default SsrfPolicy (allow_private_notify MUST default to false).
    assert!(!cfg.ssrf_policy.allow_private_notify);
    assert!(!SsrfPolicy::from_env_values(None, None).allow_private_notify);

    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();
    let app = build_app_router_with_state(state);

    let reviewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-rev".to_string(),
            display_name: "Reviewer".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        now_unix_secs() + 3600,
    )
    .unwrap();

    for blocked_url in [
        "http://127.0.0.1:8080/internal-admin",
        "http://[::1]:8080/internal-admin",
        "http://10.0.0.5/hook",
        "http://172.16.0.12/hook",
        "http://192.168.1.25/hook",
        "http://100.64.0.10/hook",
        "http://[fc00::1]/hook",
        "http://[64:ff9b::127.0.0.1]/hook",
        "http://169.254.169.254/latest/meta-data/",
    ] {
        let boundary = "ssrf_default_bnd";
        let body = build_multipart_conversion(boundary, blocked_url);
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/openapi/v1/conversions")
                    .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "default SSRF policy must reject {blocked_url}"
        );
        let err_json: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
        assert_eq!(err_json["error"], "ssrf_blocked", "{blocked_url}");
    }

    // Zero orphan pack files written on SSRF rejection.
    let pack_entries: Vec<_> = std::fs::read_dir(tmp.path().join("packs"))
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert!(pack_entries.is_empty());
}

fn parse_client_hello_extensions(record: &[u8]) -> (Vec<u16>, Vec<u16>, Vec<(u16, usize)>) {
    assert!(record.len() > 9 && record[0] == 0x16);
    let rec_len = u16::from_be_bytes([record[3], record[4]]) as usize;
    let hs = &record[5..5 + rec_len];
    assert_eq!(hs[0], 0x01);
    let mut pos = 4 + 2 + 32;
    let sid_len = hs[pos] as usize;
    pos += 1 + sid_len;
    let cs_len = u16::from_be_bytes([hs[pos], hs[pos + 1]]) as usize;
    pos += 2 + cs_len;
    let comp_len = hs[pos] as usize;
    pos += 1 + comp_len;
    let ext_len = u16::from_be_bytes([hs[pos], hs[pos + 1]]) as usize;
    pos += 2;
    let ext_end = pos + ext_len;

    let mut versions = Vec::new();
    let mut groups = Vec::new();
    let mut key_shares = Vec::new();
    while pos + 4 <= ext_end {
        let et = u16::from_be_bytes([hs[pos], hs[pos + 1]]);
        let el = u16::from_be_bytes([hs[pos + 2], hs[pos + 3]]) as usize;
        pos += 4;
        let body = &hs[pos..pos + el];
        pos += el;
        match et {
            0x002b => {
                let vlen = body[0] as usize;
                for &c in body[1..1 + vlen].as_chunks::<2>().0 {
                    versions.push(u16::from_be_bytes(c));
                }
            }
            0x000a => {
                let glen = u16::from_be_bytes([body[0], body[1]]) as usize;
                for &c in body[2..2 + glen].as_chunks::<2>().0 {
                    groups.push(u16::from_be_bytes(c));
                }
            }
            0x0033 => {
                let klen = u16::from_be_bytes([body[0], body[1]]) as usize;
                let mut p = 2;
                while p + 4 <= 2 + klen {
                    let g = u16::from_be_bytes([body[p], body[p + 1]]);
                    let kl = u16::from_be_bytes([body[p + 2], body[p + 3]]) as usize;
                    key_shares.push((g, kl));
                    p += 4 + kl;
                }
            }
            _ => {}
        }
    }
    (versions, groups, key_shares)
}

#[tokio::test]
async fn finding3_conversion_webhook_https_uses_tls13_only_and_x25519mlkem768_and_rejects_tls12() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    // 1. End-to-end through POST /openapi/v1/conversions -> background worker -> HTTPS notifyUrl:
    let (tx, rx) = tokio::sync::oneshot::channel::<Vec<u8>>();
    tokio::spawn(async move {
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
        let _ = tx.send(buf);
    });

    let tmp = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.ssrf_policy = SsrfPolicy {
        allow_private_notify: false,
        allowed_hosts: vec!["127.0.0.1".to_string()],
        timeout: Duration::from_secs(3),
        ..SsrfPolicy::default()
    };
    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();
    let app = build_app_router_with_state(state);

    let boundary = "pq_tls_bnd";
    let body =
        build_multipart_conversion(boundary, &format!("https://127.0.0.1:{}/hook", addr.port()));
    let resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);

    let raw_hello = tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .expect("TLS ClientHello received")
        .unwrap();
    let (versions, groups, key_shares) = parse_client_hello_extensions(&raw_hello);
    assert_eq!(
        versions,
        vec![0x0304],
        "expected TLS 1.3 only (0x0304), got {versions:?}"
    );
    assert_eq!(
        groups,
        vec![0x11ec, 0x001d, 0x0017, 0x0018],
        "expected [X25519MLKEM768, X25519, secp256r1, secp384r1], got {groups:?}"
    );
    assert_eq!(
        key_shares,
        vec![(0x11ec, 1216), (0x001d, 32)],
        "expected X25519MLKEM768 (1216 B) + reused X25519 (32 B) key shares, got {key_shares:?}"
    );

    // 2. Simulated TLS 1.2 ServerHello downgrade attempt MUST be rejected by webhook client.
    let tls12_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls12_addr = tls12_listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let (mut sock, _) = tls12_listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = sock.read(&mut buf).await;
        // Minimal syntactically valid TLS 1.2 ServerHello (legacy_version 0x0303, no supported_versions ext).
        let mut sh = vec![
            0x02, // HandshakeType::ServerHello
            0x00, 0x00, 0x26, // length = 38 bytes
            0x03, 0x03, // TLS 1.2
        ];
        sh.extend_from_slice(&[0x11u8; 32]); // server_random
        sh.push(0x00); // session_id_len = 0
        sh.extend_from_slice(&[0xc0, 0x2f]); // TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256
        sh.push(0x00); // compression = null
        let mut rec = vec![0x16, 0x03, 0x03, 0x00, sh.len() as u8];
        rec.extend_from_slice(&sh);
        let _ = sock.write_all(&rec).await;
    });

    let policy = SsrfPolicy {
        allowed_hosts: vec!["127.0.0.1".to_string()],
        timeout: Duration::from_secs(3),
        ..SsrfPolicy::default()
    };
    let err = post_json_webhook(
        &format!("https://127.0.0.1:{}/tls12-only", tls12_addr.port()),
        b"{}",
        &policy,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, SsrfError::DeliveryFailed(ref m) if m.contains("TLS handshake")),
        "expected TLS handshake rejection for TLS 1.2 ServerHello, got {err:?}"
    );
    let _ = server_task.await;
}

#[tokio::test]
async fn carbon1_dns_rebinding_host_header_validation_blocks_attacker_host_in_open_and_loopback_mode(
) {
    let dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Open;
    cfg.listen_addr = Some("127.0.0.1:8090".parse().unwrap());
    cfg.cors_allowed_origins = vec!["http://127.0.0.1:5173".to_string()];
    cfg.allowed_hosts = vec!["cad-dev.internal:8090".to_string()];
    let app = build_app_router_with_config(cfg).unwrap();

    // 1. DNS rebinding read (GET) with attacker Host + Origin MUST be rejected with 403 forbidden_host.
    let rebind_get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .header(header::HOST, "rebind.attacker.example:8090")
                .header(header::ORIGIN, "http://rebind.attacker.example:8090")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rebind_get.status(), StatusCode::FORBIDDEN);
    let err: Value =
        serde_json::from_slice(&to_bytes(rebind_get.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(err["error"], "forbidden_host");

    // 2. DNS rebinding mutation (POST) with attacker Host == Origin MUST be rejected with 403.
    let bnd = "rebind_post";
    let mp = build_multipart_conversion(bnd, "");
    let rebind_post = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "rebind.attacker.example:8090")
                .header(header::ORIGIN, "http://rebind.attacker.example:8090")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rebind_post.status(), StatusCode::FORBIDDEN);

    // 3. DNS rebinding WebSocket upgrade MUST be rejected with 403.
    let rebind_ws = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/ws/v1/collab")
                .header(header::HOST, "rebind.attacker.example:8090")
                .header(header::ORIGIN, "http://rebind.attacker.example:8090")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rebind_ws.status(), StatusCode::FORBIDDEN);

    // 4. Loopback host with wrong port or spoofed suffix (localhost.attacker.example) MUST be rejected.
    for bad_host in ["127.0.0.1:9999", "localhost.attacker.example:8090"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings")
                    .header(header::HOST, bad_host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "Host '{bad_host}' must be rejected"
        );
    }

    // 5. Valid loopback hosts on bound port, allowlisted origin authority, and XCAD_ALLOWED_HOSTS succeed.
    for ok_host in [
        "127.0.0.1:8090",
        "localhost:8090",
        "[::1]:8090",
        "127.0.0.1:5173",
        "cad-dev.internal:8090",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings")
                    .header(header::HOST, ok_host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "Host '{ok_host}' must be allowed"
        );
    }
}

#[tokio::test]
async fn carbon2_scheme_aware_same_origin_blocks_http_to_https_bypass_and_sec_fetch_site() {
    let dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Open;
    cfg.public_origin = Some("https://cad.example.com".to_string());
    let app = build_app_router_with_config(cfg).unwrap();

    let bnd = "scheme_bnd";
    let mp = build_multipart_conversion(bnd, "");

    // 1. Cross-scheme Origin http://cad.example.com against https://cad.example.com (via X-Forwarded-Proto)
    //    MUST be rejected with 403 forbidden_origin.
    let cross_scheme_xfp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "cad.example.com")
                .header("X-Forwarded-Proto", "https")
                .header(header::ORIGIN, "http://cad.example.com")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_scheme_xfp.status(), StatusCode::FORBIDDEN);

    // 2. Even without X-Forwarded-Proto, public_origin=https://cad.example.com rejects http:// Origin.
    let cross_scheme_pub = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "cad.example.com")
                .header(header::ORIGIN, "http://cad.example.com")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_scheme_pub.status(), StatusCode::FORBIDDEN);

    // 3. Sec-Fetch-Site: same-site (non-same-origin) rejects even matching host/scheme if not in allowlist.
    let same_site_rejected = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "cad.example.com")
                .header("X-Forwarded-Proto", "https")
                .header("Sec-Fetch-Site", "same-site")
                .header(header::ORIGIN, "https://cad.example.com")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(same_site_rejected.status(), StatusCode::FORBIDDEN);

    // 4. Legitimate same-origin HTTPS request (Origin https://cad.example.com + Host + Sec-Fetch-Site: same-origin) succeeds!
    let valid_https = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "cad.example.com")
                .header("X-Forwarded-Proto", "https")
                .header("Sec-Fetch-Site", "same-origin")
                .header(header::ORIGIN, "https://cad.example.com")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(valid_https.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn carbon3_ssrf_blocks_ipv6_translation_tunnels_special_ranges_and_cloud_imds_in_tier1() {
    let tmp = TempDir::new().unwrap();
    // 1. Default policy rejects IPv6 translation/tunnel/doc ranges and IPv4 special ranges.
    let app_default = build_app_router_with_config(ServerConfig::new(tmp.path())).unwrap();
    for url in [
        "http://[64:ff9b:1::10.0.0.1]/hook",
        "http://[::ffff:0:127.0.0.1]/hook",
        "http://[2002:7f00:0001::1]/hook",
        "http://[2001:0000:4136:e378:8000:63bf:3fff:fdd2]/hook",
        "http://[2001:db8::1]/hook",
        "http://[3fff::1]/hook",
        "http://198.18.0.1/hook",
        "http://192.0.0.1/hook",
    ] {
        let bnd = "c3_def";
        let body = build_multipart_conversion(bnd, url);
        let resp = app_default
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/openapi/v1/conversions")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={bnd}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{url}");
        let err: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
        assert_eq!(err["error"], "ssrf_blocked", "{url}");
    }

    // 2. Even with allow_private_notify=true, Tier 1 cloud IMDS (fd00:ec2::254 & 100.100.100.200)
    //    MUST remain permanently blocked!
    let mut cfg_opt_in = ServerConfig::new(tmp.path());
    cfg_opt_in.ssrf_policy = SsrfPolicy::from_env_values(Some("1"), None);
    let app_opt_in = build_app_router_with_config(cfg_opt_in).unwrap();
    for imds_url in [
        "http://[fd00:ec2::254]/latest/meta-data/",
        "http://100.100.100.200/latest/meta-data/",
        "http://[::ffff:0:169.254.169.254]/latest/meta-data/",
        "http://[2002:a9fe:a9fe::1]/latest/meta-data/",
    ] {
        let bnd = "c3_imds";
        let body = build_multipart_conversion(bnd, imds_url);
        let resp = app_opt_in
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/openapi/v1/conversions")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={bnd}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{imds_url}");
        let err: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
        assert_eq!(err["error"], "ssrf_blocked", "{imds_url}");
    }
}

#[tokio::test]
async fn carbon4_head_on_openapi_and_signed_artifacts_and_scoped_wildcard_cors() {
    let tmp = TempDir::new().unwrap();
    let secret = b"carbon4-bearer-secret-32-bytes-ok".to_vec();
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let app = build_app_router_with_config(cfg).unwrap();

    // 1. HEAD /openapi/v1/openapi.json without Authorization MUST succeed (200 OK).
    let head_spec = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::HEAD)
                .uri("/openapi/v1/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(head_spec.status(), StatusCode::OK);

    // 2. Submit a conversion job and wait for signed artifact URL.
    let reviewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-rev".to_string(),
            display_name: "Reviewer".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        now_unix_secs() + 3600,
    )
    .unwrap();
    let bnd = "c4_conv";
    let body = build_multipart_conversion(bnd, "");
    let created = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::ACCEPTED);
    let created_json: Value =
        serde_json::from_slice(&to_bytes(created.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let job_id = created_json["jobId"].as_str().unwrap().to_string();

    let mut signed_url = String::new();
    for _ in 0..100 {
        let poll = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/openapi/v1/conversions/{job_id}"))
                    .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let j: Value =
            serde_json::from_slice(&to_bytes(poll.into_body(), 64 * 1024).await.unwrap()).unwrap();
        if j["status"] == "succeeded" {
            signed_url = j["artifacts"][0]["xcfUrl"].as_str().unwrap().to_string();
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(signed_url.contains("?exp=") && signed_url.contains("&sig="));
    let unsigned_url = signed_url.split('?').next().unwrap();

    // 3. Unsigned HEAD without Authorization MUST return 401 and MUST NOT emit wildcard ACAO: *.
    let head_unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::HEAD)
                .uri(unsigned_url)
                .header(header::ORIGIN, "https://evil.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(head_unauth.status(), StatusCode::UNAUTHORIZED);
    assert!(head_unauth
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());

    // 4. Unsigned GET with Bearer header from disallowed origin MUST NOT emit wildcard ACAO: *.
    let get_unsigned_evil = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(unsigned_url)
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(header::ORIGIN, "https://evil.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_unsigned_evil.status(), StatusCode::OK);
    assert!(get_unsigned_evil
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());

    // 5. Capability-signed HEAD MUST succeed (200 OK) and emit wildcard ACAO: * + Accept-Ranges: bytes.
    let head_signed = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::HEAD)
                .uri(&signed_url)
                .header(header::ORIGIN, "https://any-host.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(head_signed.status(), StatusCode::OK);
    assert_eq!(
        head_signed
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );
    assert_eq!(
        head_signed
            .headers()
            .get(header::ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
}

#[test]
fn carbon5_sanitize_embed_allowed_origins_handles_uppercase_scheme_and_canonicalizes() {
    let sanitized = xcad_server::static_host::sanitize_embed_allowed_origins(&[
        "HTTPS://Portal.Example.COM:443/".to_string(),
        "https://portal.example.com".to_string(),
        "HTTP://LocalHost:80".to_string(),
        "HTTP://[::1]:5173".to_string(),
        "https:/é".to_string(),
    ]);
    assert_eq!(
        sanitized,
        vec![
            "https://portal.example.com".to_string(),
            "http://localhost".to_string(),
            "http://[::1]:5173".to_string(),
        ]
    );
}

#[tokio::test]
async fn carbon6_webhook_does_not_replay_post_on_303_and_blocks_https_downgrade() {
    // 1. 303 See Other must NOT follow and replay JSON POST body to the Location target.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_addr = target_listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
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
            "HTTP/1.1 303 See Other\r\nLocation: http://127.0.0.1:{}/leaked\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            target_addr.port()
        );
        let _ = sock.write_all(resp.as_bytes()).await;
        let _ = sock.shutdown().await;
    });

    let policy = SsrfPolicy {
        allowed_hosts: vec!["127.0.0.1".to_string()],
        timeout: Duration::from_secs(3),
        ..SsrfPolicy::default()
    };
    let status = post_json_webhook(
        &format!("http://127.0.0.1:{}/hook", addr.port()),
        b"{\"secretUrl\":\"?exp=1&sig=abc\"}",
        &policy,
    )
    .await
    .unwrap();
    assert_eq!(status, 303);
    // Target listener must NOT receive any connection.
    let leaked = tokio::time::timeout(Duration::from_millis(150), target_listener.accept()).await;
    assert!(leaked.is_err(), "303 See Other must not replay POST body");
    let _ = server_task.await;

    // 2. HTTPS -> HTTP redirect downgrade is permanently blocked.
    let https_url = xcad_server::ssrf::ParsedHttpUrl::parse("https://hook.example.com/v1").unwrap();
    assert!(matches!(
        https_url.resolve_redirect("http://hook.example.com/v2"),
        Err(SsrfError::Blocked(_))
    ));
}

#[tokio::test]
async fn carbon7_allowed_hosts_host_port_pinning_restricts_ports_on_conversion_webhook() {
    let tmp = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.ssrf_policy = SsrfPolicy::from_env_values(None, Some("127.0.0.1:8095"));
    let app = build_app_router_with_config(cfg).unwrap();

    // Non-allowlisted port 6379 on 127.0.0.1 MUST be blocked.
    let bnd = "c7_port";
    let blocked_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(build_multipart_conversion(
                    bnd,
                    "http://127.0.0.1:6379/hook",
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(blocked_resp.status(), StatusCode::BAD_REQUEST);
    let err: Value =
        serde_json::from_slice(&to_bytes(blocked_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(err["error"], "ssrf_blocked");

    // Allowlisted port 8095 on 127.0.0.1 is accepted.
    let ok_resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(build_multipart_conversion(
                    bnd,
                    "http://127.0.0.1:8095/hook",
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::ACCEPTED);
}

#[tokio::test]
async fn carbon9_timing_allow_origin_scoped_on_cross_origin_and_cross_site_requests() {
    let dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.cors_allowed_origins = vec!["https://trusted-app.example.com".to_string()];
    let app = build_app_router_with_config(cfg).unwrap();

    // Upload a drawing to obtain an XCF route that emits Server-Timing.
    let bnd = "c9_tao";
    let up = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(build_multipart_conversion(bnd, "")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up.status(), StatusCode::CREATED);
    let detail: Value =
        serde_json::from_slice(&to_bytes(up.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let xcf_url = detail["layouts"][0]["xcfUrl"].as_str().unwrap().to_string();

    // 1. Disallowed cross-origin fetch MUST NOT receive Timing-Allow-Origin.
    let evil_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&xcf_url)
                .header(header::ORIGIN, "https://evil.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evil_resp.status(), StatusCode::OK);
    assert!(evil_resp.headers().get("server-timing").is_some());
    assert!(evil_resp.headers().get("timing-allow-origin").is_none());

    // 2. Cross-site no-cors fetch (Sec-Fetch-Site: cross-site without Origin) MUST NOT receive Timing-Allow-Origin.
    let nocors_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&xcf_url)
                .header("Sec-Fetch-Site", "cross-site")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(nocors_resp.status(), StatusCode::OK);
    assert!(nocors_resp.headers().get("timing-allow-origin").is_none());

    // 3. Allowlisted origin receives exact reflected Timing-Allow-Origin.
    let trusted_resp = app
        .oneshot(
            Request::builder()
                .uri(&xcf_url)
                .header(header::ORIGIN, "https://trusted-app.example.com")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(trusted_resp.status(), StatusCode::OK);
    assert_eq!(
        trusted_resp
            .headers()
            .get("timing-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("https://trusted-app.example.com")
    );
}

#[tokio::test]
async fn carbon_r2_bearer_loopback_behind_tls_reverse_proxy_works_with_and_without_xfp() {
    let dir = TempDir::new().unwrap();
    let secret = b"r2-prod-bearer-secret-32-bytes-ok".to_vec();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    // Default production listener on 127.0.0.1:8090 behind Nginx/Caddy with NO extra Host/Origin env vars.
    cfg.listen_addr = Some("127.0.0.1:8090".parse().unwrap());
    let app = build_app_router_with_config(cfg).unwrap();

    let reviewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-rev".to_string(),
            display_name: "Reviewer".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        now_unix_secs() + 3600,
    )
    .unwrap();

    // 1. GET /healthz with forwarded Host: cad.company.com -> 200 OK (not 403 forbidden_host).
    let health = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .header(header::HOST, "cad.company.com")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK);

    // 2. Bearer-authenticated GET /api/v1/drawings with Host: cad.company.com -> 200 OK.
    let list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .header(header::HOST, "cad.company.com")
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);

    // 3. Same-origin HTTPS POST without X-Forwarded-Proto (default Nginx proxy_pass) -> 201 CREATED.
    let bnd = "r2_proxy_bnd";
    let mp = build_multipart_conversion(bnd, "");
    let post_no_xfp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "cad.company.com")
                .header(header::ORIGIN, "https://cad.company.com")
                .header("Sec-Fetch-Site", "same-origin")
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_no_xfp.status(), StatusCode::CREATED);

    // 4. Same-origin HTTPS POST with X-Forwarded-Proto: https -> 201 CREATED.
    let post_with_xfp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "cad.company.com")
                .header("X-Forwarded-Proto", "https")
                .header(header::ORIGIN, "https://cad.company.com")
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_with_xfp.status(), StatusCode::CREATED);

    // 5. Cross-scheme HTTP Origin against HTTPS proxy (with X-Forwarded-Proto: https OR Sec-Fetch-Site: same-site) -> 403.
    let cross_scheme_xfp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "cad.company.com")
                .header("X-Forwarded-Proto", "https")
                .header(header::ORIGIN, "http://cad.company.com")
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_scheme_xfp.status(), StatusCode::FORBIDDEN);

    let cross_scheme_sfs = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "cad.company.com")
                .header("Sec-Fetch-Site", "same-site")
                .header(header::ORIGIN, "http://cad.company.com")
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_scheme_sfs.status(), StatusCode::FORBIDDEN);

    // 6. Same-origin WebSocket upgrade origin check (both without and with X-Forwarded-Proto: https)
    //    passes the Origin gate (reaches WebSocketUpgrade extractor -> 426 in oneshot, never 403).
    for xfp in [None, Some("https")] {
        let mut builder = Request::builder()
            .uri("/ws/v1/collab")
            .header(header::HOST, "cad.company.com")
            .header(header::ORIGIN, "https://cad.company.com")
            .header("Sec-Fetch-Site", "same-origin");
        if let Some(proto) = xfp {
            builder = builder.header("X-Forwarded-Proto", proto);
        }
        let ws_resp = app
            .clone()
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_ne!(
            ws_resp.status(),
            StatusCode::FORBIDDEN,
            "same-origin WS behind TLS proxy (xfp={xfp:?}) must not be rejected with 403"
        );
    }

    // Disallowed cross-origin WS upgrade still returns 403.
    let evil_ws = app
        .oneshot(
            Request::builder()
                .uri("/ws/v1/collab")
                .header(header::HOST, "cad.company.com")
                .header(header::ORIGIN, "https://evil.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evil_ws.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn carbon_r2_public_origin_precedence_missing_host_rejection_and_h2_authority() {
    let dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Open;
    cfg.listen_addr = Some("127.0.0.1:8090".parse().unwrap());
    cfg.public_origin = Some("https://cad.company.com".to_string());
    cfg.allowed_hosts = vec!["cad.company.com:443".to_string()];
    let app = build_app_router_with_config(cfg).unwrap();

    // 1. Missing Host header (raw HTTP/1.0) on a bound Open-mode listener MUST be rejected with 403 forbidden_host.
    let no_host = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_host.status(), StatusCode::FORBIDDEN);
    let no_host_json: Value =
        serde_json::from_slice(&to_bytes(no_host.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(no_host_json["error"], "forbidden_host");

    // 2. XCAD_ALLOWED_HOSTS=cad.company.com:443 matches Host without default port and trailing dot.
    for ok_host in ["cad.company.com", "cad.company.com.", "cad.company.com:443"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings")
                    .header(header::HOST, ok_host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "Host '{ok_host}' must match cad.company.com:443"
        );
    }

    // 3. XCAD_PUBLIC_ORIGIN=https://cad.company.com takes priority over client-spoofed X-Forwarded-Proto: http.
    let bnd = "r2_prio";
    let mp = build_multipart_conversion(bnd, "");
    let spoofed_xfp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::HOST, "cad.company.com")
                .header("X-Forwarded-Proto", "http")
                .header(header::ORIGIN, "http://cad.company.com")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(spoofed_xfp.status(), StatusCode::FORBIDDEN);

    // 4. HTTP/2 :authority without Host header is honored consistently in both Host check and same-origin check.
    let h2_post = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("https://cad.company.com/api/v1/drawings")
                .header(header::ORIGIN, "https://cad.company.com")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={bnd}"),
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(h2_post.status(), StatusCode::CREATED);
}

// Ephemeral test-only ECDSA P-256 private CA and leaf certificate (SAN: IP:127.0.0.1,
// DNS:localhost; valid 2020-01-01..2099-12-31) used exclusively by local TLS 1.3 SSO tests.
const TEST_SSO_PRIVATE_CA_PEM: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIBdTCCARqgAwIBAgIBATAKBggqhkjOPQQDAjAfMR0wGwYDVQQDDBR4Q0FEIFRl\n\
c3QgUHJpdmF0ZSBDQTAgFw0yMDAxMDEwMDAwMDBaGA8yMDk5MTIzMTIzNTk1OVow\n\
HzEdMBsGA1UEAwwUeENBRCBUZXN0IFByaXZhdGUgQ0EwWTATBgcqhkjOPQIBBggq\n\
hkjOPQMBBwNCAAQwvNhKtxSK6NGPfCDLE/0QzZg8wIwG0gOYZh5sj3GdGr7cG+5d\n\
FJ4GK2/ruiBfSpbrpmv/HLAfokZWyW21yELKo0UwQzASBgNVHRMBAf8ECDAGAQH/\n\
AgEAMA4GA1UdDwEB/wQEAwIBBjAdBgNVHQ4EFgQUrsNvGx1VKe6LnM6wx8MSqPc1\n\
Zo4wCgYIKoZIzj0EAwIDSQAwRgIhAMShoajp/x+fpsCFbomw4c/2o+qvC/R2KEUo\n\
FtyOc7TYAiEAtEmA4fYpwlcAlPE8M1xBKbbcsTG7m2qcZZp8k7iQcZU=\n\
-----END CERTIFICATE-----\n";

const TEST_SSO_LEAF_CERT_DER_HEX: &str = concat!(
    "308201b83082015da003020102020102300a06082a8648ce3d040302301f311d",
    "301b06035504030c147843414420546573742050726976617465204341302017",
    "0d3230303130313030303030305a180f32303939313233313233353935395a30",
    "143112301006035504030c096c6f63616c686f73743059301306072a8648ce3d",
    "020106082a8648ce3d0301070342000468cfa6328424b3efd1223d6f0efa1653",
    "8ecab136290252dc943800b2f3c99ef6b7d6ab65ef60e3ceaf1b053e4c9fafc0",
    "8c4c12cf2c60b5c773a69bcb3e8c4511a3819230818f300c0603551d130101ff",
    "04023000300e0603551d0f0101ff04040302078030130603551d25040c300a06",
    "082b06010505070301301a0603551d110413301187047f00000182096c6f6361",
    "6c686f7374301d0603551d0e0416041473e4f4d927e71d9ff4d686afab538fc4",
    "2d905544301f0603551d23041830168014aec36f1b1d5529ee8b9cceb0c7c312",
    "a8f735668e300a06082a8648ce3d0403020349003046022100bcedb58cd10ae8",
    "11127822a674c1f91a7fe2fa7f511cbf434a7b17c490d3df38022100b36a4e49",
    "22fa8e5b571c8b1b32fa2604e9b0a170e2cf2d39cfc0d8e49b6f1377"
);

const TEST_SSO_LEAF_KEY_PKCS8_DER_HEX: &str = concat!(
    "308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b02",
    "01010420450abf086226a05dc1d0152244c1315b2be4785c7ec58674bb3bb5a3",
    "3e5d6256a1440342000468cfa6328424b3efd1223d6f0efa16538ecab1362902",
    "52dc943800b2f3c99ef6b7d6ab65ef60e3ceaf1b053e4c9fafc08c4c12cf2c60",
    "b5c773a69bcb3e8c4511"
);

fn build_tls12_server_hello_record() -> Vec<u8> {
    // Minimal syntactically valid TLS 1.2 ServerHello (legacy_version 0x0303, no supported_versions ext).
    let mut sh = vec![
        0x02, // HandshakeType::ServerHello
        0x00, 0x00, 0x26, // length = 38 bytes
        0x03, 0x03, // TLS 1.2
    ];
    sh.extend_from_slice(&[0x11u8; 32]); // server_random
    sh.push(0x00); // session_id_len = 0
    sh.extend_from_slice(&[0xc0, 0x2f]); // TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256
    sh.push(0x00); // compression = null
    let mut rec = vec![0x16, 0x03, 0x03, 0x00, sh.len() as u8];
    rec.extend_from_slice(&sh);
    rec
}

fn build_oidc_sso_test_app(
    data_dir: &std::path::Path,
    token_url: &str,
    userinfo_url: Option<&str>,
    ca_cert_path: Option<&std::path::Path>,
) -> axum::Router {
    let ca_str = ca_cert_path.map(|p| p.to_string_lossy().into_owned());
    let sso_cfg = SsoConfig::from_env_map(|k| match k {
        "XCAD_SSO_AUTH_URL" => Some("https://iam.test.invalid/authorize".to_string()),
        "XCAD_SSO_TOKEN_URL" => Some(token_url.to_string()),
        "XCAD_SSO_USERINFO_URL" => userinfo_url.map(str::to_string),
        "XCAD_SSO_CLIENT_ID" => Some("xcad-tls13-client".to_string()),
        "XCAD_SSO_CLIENT_SECRET" => Some("tls13-client-secret".to_string()),
        "XCAD_SSO_CA_CERT_PATH" => ca_str.clone(),
        "XCAD_SSO_CAPABILITY_MAP" => Some("cad-reviewers=workbench".to_string()),
        "XCAD_SSO_DEFAULT_CAPABILITIES" => Some("drawing:read".to_string()),
        _ => None,
    })
    .unwrap();
    let mut cfg = ServerConfig::new(data_dir);
    cfg.auth_mode = AuthMode::Bearer {
        secret: b"sso-tls13-regression-secret-32-b".to_vec(),
    };
    cfg.sso = sso_cfg;
    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();
    build_app_router_with_state(state)
}

async fn start_oidc_login_state_and_cookie(
    app: &axum::Router,
    return_to_encoded: &str,
) -> (String, String) {
    let login_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/login?return_to={return_to_encoded}"
                ))
                .header(header::HOST, "127.0.0.1:8090")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::FOUND);
    let cookie_kv = login_resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("xcad_sso_nonce cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let loc = login_resp
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("authorize redirect")
        .to_string();
    let query = loc.split_once('?').expect("authorize query").1;
    let state = query
        .split('&')
        .find_map(|kv| kv.strip_prefix("state="))
        .expect("state param")
        .to_string();
    (state, cookie_kv)
}

fn build_unsigned_test_jwt(payload_json: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let b64url = |input: &[u8]| -> String {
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
    };
    format!(
        "{}.{}.sig",
        b64url(br#"{"alg":"RS256","typ":"JWT"}"#),
        b64url(payload_json.as_bytes())
    )
}

async fn read_full_tls_record<S: tokio::io::AsyncRead + Unpin>(sock: &mut S) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = sock.read(&mut chunk).await.unwrap_or(0);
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
}

async fn read_full_http_request<S: tokio::io::AsyncRead + Unpin>(stream: &mut S) -> Vec<u8> {
    let mut req = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut expected_total: Option<usize> = None;
    loop {
        let n = stream.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        req.extend_from_slice(&chunk[..n]);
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
    req
}

#[tokio::test]
async fn sso_https_backchannel_enforces_tls13_only_with_x25519mlkem768_and_private_ca() {
    // 1. Captured ClientHello through the real /api/v1/auth/sso/callback request path MUST offer
    //    strictly TLS 1.3 (0x0304) and the exact shared key-exchange group order
    //    [X25519MLKEM768, X25519, secp256r1, secp384r1].
    let ch_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ch_addr = ch_listener.local_addr().unwrap();
    let (ch_tx, ch_rx) = tokio::sync::oneshot::channel::<Vec<u8>>();
    tokio::spawn(async move {
        let (mut sock, _) = ch_listener.accept().await.unwrap();
        let buf = read_full_tls_record(&mut sock).await;
        let _ = sock.shutdown().await;
        let _ = ch_tx.send(buf);
    });

    let data_dir = TempDir::new().unwrap();
    let app_ch = build_oidc_sso_test_app(
        data_dir.path(),
        &format!("https://127.0.0.1:{}/token", ch_addr.port()),
        None,
        None,
    );
    let (state_ch, cookie_ch) = start_oidc_login_state_and_cookie(&app_ch, "%2F").await;
    let cb_ch = app_ch
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?code=code-ch&state={state_ch}"
                ))
                .header(header::HOST, "127.0.0.1:8090")
                .header(header::COOKIE, cookie_ch)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb_ch.status(), StatusCode::FOUND);
    assert_eq!(
        cb_ch
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some("/#sso_error=exchange_failed")
    );

    let raw_hello = tokio::time::timeout(Duration::from_secs(5), ch_rx)
        .await
        .expect("SSO TLS ClientHello received")
        .unwrap();
    let (versions, groups, key_shares) = parse_client_hello_extensions(&raw_hello);
    assert_eq!(
        versions,
        vec![0x0304],
        "SSO backchannel TLS must offer TLS 1.3 only (0x0304), got {versions:?}"
    );
    assert_eq!(
        groups,
        vec![0x11ec, 0x001d, 0x0017, 0x0018],
        "SSO backchannel must offer [X25519MLKEM768, X25519, secp256r1, secp384r1], got {groups:?}"
    );
    assert_eq!(
        key_shares,
        vec![(0x11ec, 1216), (0x001d, 32)],
        "SSO backchannel must send X25519MLKEM768 (1216 B) + reused X25519 (32 B) key shares, got {key_shares:?}"
    );

    // 2. A TLS 1.2 ServerHello MUST be rejected with an actionable server-side error telling the
    //    operator that the IAM endpoint must support TLS 1.3, and the login callback MUST fail
    //    closed without leaking internal detail to the browser.
    let tls12_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls12_addr = tls12_listener.local_addr().unwrap();
    let tls12_server = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut sock, _) = tls12_listener.accept().await.unwrap();
            let _ = read_full_tls_record(&mut sock).await;
            let _ = sock.write_all(&build_tls12_server_hello_record()).await;
            let _ = sock.shutdown().await;
        }
    });

    let tls12_url = format!("https://127.0.0.1:{}/token", tls12_addr.port());
    let tls12_err = sso_http_request(
        "POST",
        &tls12_url,
        &[("Content-Type", "application/x-www-form-urlencoded")],
        Some(b"grant_type=authorization_code"),
        None,
    )
    .await
    .unwrap_err();
    assert!(
        tls12_err.contains("TLS 1.3")
            && tls12_err.contains("must support TLS 1.3")
            && tls12_err.contains("TLS 1.2 is disabled"),
        "expected actionable TLS 1.3 requirement error for TLS 1.2 ServerHello, got: {tls12_err}"
    );

    let app_tls12 = build_oidc_sso_test_app(data_dir.path(), &tls12_url, None, None);
    let (state_12, cookie_12) = start_oidc_login_state_and_cookie(&app_tls12, "%2F").await;
    let cb_12 = app_tls12
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?code=code-12&state={state_12}"
                ))
                .header(header::HOST, "127.0.0.1:8090")
                .header(header::COOKIE, cookie_12)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb_12.status(), StatusCode::FOUND);
    let cb_12_loc = cb_12
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("Location header");
    assert_eq!(
        cb_12_loc, "/#sso_error=exchange_failed",
        "browser must only receive generic exchange_failed without leaking internal TLS details"
    );
    let _ = tls12_server.await;

    // Also verify typed error classification across TLS alerts and unrelated failures:
    // - ProtocolVersion alert (70 = 0x46) -> definite TLS 1.3 requirement hint
    // - HandshakeFailure alert (40 = 0x28) -> likely-cause TLS 1.3 hint
    // - UnrecognizedName alert (112 = 0x70), plaintext HTTP on HTTPS, and EOF -> neutral error
    //   with NO misleading TLS 1.3 or CA hint.
    let alert_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let alert_addr = alert_listener.local_addr().unwrap();
    let alert_server = tokio::spawn(async move {
        let responses: [&[u8]; 5] = [
            // 1. AlertDescription::ProtocolVersion (70 = 0x46)
            &[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x46],
            // 2. AlertDescription::HandshakeFailure (40 = 0x28)
            &[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x28],
            // 3. AlertDescription::UnrecognizedName (112 = 0x70)
            &[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x70],
            // 4. Plaintext HTTP response on an https:// endpoint (InvalidContentType)
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
            // 5. Immediate EOF after ClientHello
            b"",
        ];
        for payload in responses {
            let (mut sock, _) = alert_listener.accept().await.unwrap();
            let _ = read_full_tls_record(&mut sock).await;
            if !payload.is_empty() {
                let _ = sock.write_all(payload).await;
            }
            let _ = sock.shutdown().await;
        }
    });

    let alert_url = format!("https://127.0.0.1:{}/userinfo", alert_addr.port());
    let proto_err = sso_http_request("GET", &alert_url, &[], None, None)
        .await
        .unwrap_err();
    assert!(
        proto_err.contains("must support TLS 1.3") && proto_err.contains("TLS 1.2 is disabled"),
        "expected definite TLS 1.3 hint for protocol_version alert, got: {proto_err}"
    );

    let hsf_err = sso_http_request("GET", &alert_url, &[], None, None)
        .await
        .unwrap_err();
    assert!(
        hsf_err.contains("TLS 1.2 is disabled")
            && hsf_err.contains("check that the IAM token/userinfo endpoint supports TLS 1.3"),
        "expected likely-cause TLS 1.3 hint for handshake_failure alert, got: {hsf_err}"
    );

    for (label, err) in [
        (
            "UnrecognizedName alert",
            sso_http_request("GET", &alert_url, &[], None, None)
                .await
                .unwrap_err(),
        ),
        (
            "plaintext HTTP on HTTPS",
            sso_http_request("GET", &alert_url, &[], None, None)
                .await
                .unwrap_err(),
        ),
        (
            "immediate EOF",
            sso_http_request("GET", &alert_url, &[], None, None)
                .await
                .unwrap_err(),
        ),
    ] {
        assert!(
            err.starts_with("TLS 1.3 handshake with '127.0.0.1' failed: "),
            "expected neutral TLS handshake error prefix for {label}, got: {err}"
        );
        assert!(
            !err.contains("must support TLS 1.3")
                && !err.contains("TLS 1.2 is disabled")
                && !err.contains("XCAD_SSO_CA_CERT_PATH"),
            "unrelated failure ({label}) must NOT emit TLS 1.3 or CA hint, got: {err}"
        );
    }
    let _ = alert_server.await;

    // 3. A real TLS 1.3 server whose leaf cert chains to a private CA MUST fail without
    //    XCAD_SSO_CA_CERT_PATH and MUST succeed (negotiating TLS 1.3 + X25519MLKEM768) when
    //    XCAD_SSO_CA_CERT_PATH trusts that private CA—both via direct sso_http_request and via
    //    the full /api/v1/auth/sso/callback token + userinfo flow.
    let ca_path = data_dir.path().join("enterprise-test-ca.pem");
    std::fs::write(&ca_path, TEST_SSO_PRIVATE_CA_PEM).unwrap();

    let leaf_cert = CertificateDer::from(hex::decode(TEST_SSO_LEAF_CERT_DER_HEX).unwrap());
    let leaf_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        hex::decode(TEST_SSO_LEAF_KEY_PKCS8_DER_HEX).unwrap(),
    ));
    let mut server_provider = rustls::crypto::aws_lc_rs::default_provider();
    server_provider.kx_groups = vec![
        rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768,
        rustls::crypto::aws_lc_rs::kx_group::X25519,
        rustls::crypto::aws_lc_rs::kx_group::SECP256R1,
    ];
    let server_cfg = rustls::ServerConfig::builder_with_provider(Arc::new(server_provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![leaf_cert], leaf_key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(server_cfg));

    let tls13_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls13_addr = tls13_listener.local_addr().unwrap();
    let exp_future = now_unix_secs() + 3600;
    let id_token = build_unsigned_test_jwt(&format!(
        r#"{{"sub":"alice-tls13","aud":"xcad-tls13-client","exp":{exp_future},"name":"Alice TLS13"}}"#
    ));
    let negotiated = Arc::new(tokio::sync::Mutex::new(Vec::<(
        Option<rustls::ProtocolVersion>,
        Option<rustls::NamedGroup>,
    )>::new()));
    let negotiated_srv = Arc::clone(&negotiated);

    let tls13_server = tokio::spawn(async move {
        // Expect 4 connections: 1 untrusted (fails handshake), 1 direct GET /userinfo,
        // 1 callback POST /token, 1 callback GET /userinfo.
        let mut handles = Vec::with_capacity(4);
        for _ in 0..4 {
            let (tcp, _) = tls13_listener.accept().await.unwrap();
            let acceptor = acceptor.clone();
            let id_token = id_token.clone();
            let negotiated_srv = Arc::clone(&negotiated_srv);
            handles.push(tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let proto = tls.get_ref().1.protocol_version();
                let kx = tls
                    .get_ref()
                    .1
                    .negotiated_key_exchange_group()
                    .map(|g| g.name());
                negotiated_srv.lock().await.push((proto, kx));

                let req_bytes = read_full_http_request(&mut tls).await;
                let req_str = String::from_utf8_lossy(&req_bytes);
                let resp_body = if req_str.starts_with("POST /token ") {
                    format!(
                        r#"{{"access_token":"tls13-access-tok","token_type":"Bearer","id_token":"{id_token}"}}"#
                    )
                } else {
                    r#"{"sub":"alice-tls13","name":"Alice TLS13","groups":["cad-reviewers"]}"#
                        .to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = tls.write_all(resp.as_bytes()).await;
                let _ = tls.shutdown().await;
            }));
        }
        for handle in handles {
            let _ = handle.await;
        }
    });

    let token_https = format!("https://127.0.0.1:{}/token", tls13_addr.port());
    let userinfo_https = format!("https://127.0.0.1:{}/userinfo", tls13_addr.port());

    // 3a. Without XCAD_SSO_CA_CERT_PATH, the private-CA server MUST be rejected as untrusted.
    let untrusted_err = sso_http_request("GET", &userinfo_https, &[], None, None)
        .await
        .unwrap_err();
    assert!(
        untrusted_err.contains("XCAD_SSO_CA_CERT_PATH"),
        "expected certificate trust error pointing to XCAD_SSO_CA_CERT_PATH, got: {untrusted_err}"
    );

    // 3b. With ca_cert_path, direct sso_http_request succeeds over real TLS 1.3.
    let (ui_status, ui_body) = sso_http_request(
        "GET",
        &userinfo_https,
        &[("Authorization", "Bearer tls13-access-tok")],
        None,
        Some(&ca_path),
    )
    .await
    .expect("direct SSO HTTPS request with private CA must succeed");
    assert_eq!(ui_status, 200);
    let ui_json: Value = serde_json::from_slice(&ui_body).unwrap();
    assert_eq!(ui_json["sub"], "alice-tls13");

    // 3c. Full /api/v1/auth/sso/login -> /api/v1/auth/sso/callback against both HTTPS token and
    //     HTTPS userinfo endpoints succeeds and mints a v2. bearer token.
    let app_tls13 = build_oidc_sso_test_app(
        data_dir.path(),
        &token_https,
        Some(&userinfo_https),
        Some(&ca_path),
    );
    let (state_13, cookie_13) =
        start_oidc_login_state_and_cookie(&app_tls13, "%2F%3FdocId%3Dtls13_doc").await;
    let cb_13 = app_tls13
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?code=code-13&state={state_13}"
                ))
                .header(header::HOST, "127.0.0.1:8090")
                .header(header::COOKIE, cookie_13)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb_13.status(), StatusCode::FOUND);
    let cb_13_loc = cb_13
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("Location header");
    assert!(
        cb_13_loc.starts_with("/?docId=tls13_doc#xcad_token=v2."),
        "expected minted v2. bearer token redirect over TLS 1.3 private CA, got: {cb_13_loc}"
    );

    tls13_server.await.unwrap();
    let seen = negotiated.lock().await;
    assert_eq!(
        seen.len(),
        3,
        "expected 3 successful TLS 1.3 handshakes (direct userinfo + callback token + callback userinfo), got {seen:?}"
    );
    for (proto, kx) in seen.iter() {
        assert_eq!(*proto, Some(rustls::ProtocolVersion::TLSv1_3));
        assert_eq!(*kx, Some(rustls::NamedGroup::X25519MLKEM768));
    }
}

#[tokio::test]
async fn outbound_tls_compat_tls12_accepts_tls12_and_tls13_while_modern_rejects_tls12_and_invalid_fails_closed(
) {
    // 1. Invalid XCAD_OUTBOUND_TLS_COMPAT fails closed in SsoConfig::from_env_map.
    let invalid_cfg = SsoConfig::from_env_map(|k| match k {
        "XCAD_OUTBOUND_TLS_COMPAT" => Some("tls10".to_string()),
        _ => None,
    });
    assert!(
        invalid_cfg
            .unwrap_err()
            .contains("XCAD_OUTBOUND_TLS_COMPAT"),
        "invalid XCAD_OUTBOUND_TLS_COMPAT must fail closed"
    );

    // 2. Write the test private CA PEM and construct both TLS 1.2-only and TLS 1.3-only servers.
    let data_dir = TempDir::new().unwrap();
    let ca_path = data_dir.path().join("enterprise-compat-ca.pem");
    std::fs::write(&ca_path, TEST_SSO_PRIVATE_CA_PEM).unwrap();

    let make_acceptor = |version: &'static rustls::SupportedProtocolVersion| -> TlsAcceptor {
        let leaf_cert = CertificateDer::from(hex::decode(TEST_SSO_LEAF_CERT_DER_HEX).unwrap());
        let leaf_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            hex::decode(TEST_SSO_LEAF_KEY_PKCS8_DER_HEX).unwrap(),
        ));
        let mut provider = rustls::crypto::aws_lc_rs::default_provider();
        provider.kx_groups = vec![
            rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768,
            rustls::crypto::aws_lc_rs::kx_group::X25519,
            rustls::crypto::aws_lc_rs::kx_group::SECP256R1,
            rustls::crypto::aws_lc_rs::kx_group::SECP384R1,
        ];
        let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[version])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![leaf_cert], leaf_key)
            .unwrap();
        TlsAcceptor::from(Arc::new(cfg))
    };

    // Spawn TLS 1.2-only server (expect 2 connections: Modern rejected + Tls12 accepted).
    let tls12_acceptor = make_acceptor(&rustls::version::TLS12);
    let tls12_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls12_port = tls12_listener.local_addr().unwrap().port();
    let tls12_negotiated = Arc::new(tokio::sync::Mutex::new(Vec::<
        Option<rustls::ProtocolVersion>,
    >::new()));
    let tls12_neg_srv = Arc::clone(&tls12_negotiated);
    let tls12_srv = tokio::spawn(async move {
        for _ in 0..2 {
            let (tcp, _) = tls12_listener.accept().await.unwrap();
            let acc = tls12_acceptor.clone();
            let neg = Arc::clone(&tls12_neg_srv);
            if let Ok(mut tls) = acc.accept(tcp).await {
                neg.lock().await.push(tls.get_ref().1.protocol_version());
                let _ = read_full_http_request(&mut tls).await;
                let body = r#"{"sub":"legacy-iam-user","ok":true}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = tls.write_all(resp.as_bytes()).await;
                let _ = tls.shutdown().await;
            }
        }
    });

    let tls12_url = format!("https://127.0.0.1:{tls12_port}/userinfo");

    // Modern mode MUST reject TLS 1.2-only server.
    let modern_err = sso_http_request_with_tls_compat(
        "GET",
        &tls12_url,
        &[],
        None,
        Some(&ca_path),
        OutboundTlsCompat::Modern,
    )
    .await
    .unwrap_err();
    assert!(
        modern_err.contains("TLS 1.3") && modern_err.contains("TLS 1.2 is disabled"),
        "modern mode must reject TLS 1.2-only server, got: {modern_err}"
    );

    // Tls12 mode MUST succeed against TLS 1.2-only server.
    let (status_12, body_12) = sso_http_request_with_tls_compat(
        "GET",
        &tls12_url,
        &[],
        None,
        Some(&ca_path),
        OutboundTlsCompat::Tls12,
    )
    .await
    .expect("tls12 compat mode must connect to TLS 1.2-only IAM server");
    assert_eq!(status_12, 200);
    let json_12: Value = serde_json::from_slice(&body_12).unwrap();
    assert_eq!(json_12["sub"], "legacy-iam-user");
    tls12_srv.await.unwrap();
    assert_eq!(
        *tls12_negotiated.lock().await,
        vec![Some(rustls::ProtocolVersion::TLSv1_2)]
    );

    // Spawn TLS 1.3-only server (expect 1 connection: Tls12 mode negotiates TLS 1.3 + classical ECDHE).
    let tls13_acceptor = make_acceptor(&rustls::version::TLS13);
    let tls13_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls13_port = tls13_listener.local_addr().unwrap().port();
    let tls13_negotiated = Arc::new(tokio::sync::Mutex::new(Vec::<(
        Option<rustls::ProtocolVersion>,
        Option<rustls::NamedGroup>,
    )>::new()));
    let tls13_neg_srv = Arc::clone(&tls13_negotiated);
    let tls13_srv = tokio::spawn(async move {
        let (tcp, _) = tls13_listener.accept().await.unwrap();
        let mut tls = tls13_acceptor.accept(tcp).await.expect("accept TLS 1.3");
        let proto = tls.get_ref().1.protocol_version();
        let kx = tls
            .get_ref()
            .1
            .negotiated_key_exchange_group()
            .map(|g| g.name());
        tls13_neg_srv.lock().await.push((proto, kx));
        let _ = read_full_http_request(&mut tls).await;
        let body = r#"{"sub":"modern-iam-user","ok":true}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = tls.write_all(resp.as_bytes()).await;
        let _ = tls.shutdown().await;
    });

    let tls13_url = format!("https://127.0.0.1:{tls13_port}/userinfo");
    let (status_13, body_13) = sso_http_request_with_tls_compat(
        "GET",
        &tls13_url,
        &[],
        None,
        Some(&ca_path),
        OutboundTlsCompat::Tls12,
    )
    .await
    .expect("tls12 compat mode must also connect to TLS 1.3 IAM server");
    assert_eq!(status_13, 200);
    let json_13: Value = serde_json::from_slice(&body_13).unwrap();
    assert_eq!(json_13["sub"], "modern-iam-user");
    tls13_srv.await.unwrap();
    let seen_13 = tls13_negotiated.lock().await;
    assert_eq!(seen_13.len(), 1);
    assert_eq!(seen_13[0].0, Some(rustls::ProtocolVersion::TLSv1_3));
    assert!(
        matches!(
            seen_13[0].1,
            Some(
                rustls::NamedGroup::X25519
                    | rustls::NamedGroup::secp256r1
                    | rustls::NamedGroup::secp384r1
            )
        ),
        "tls12 compat mode must negotiate classical ECDHE (never PQ X25519MLKEM768), got: {:?}",
        seen_13[0].1
    );
}
