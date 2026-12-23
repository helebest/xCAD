use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use serde_json::Value;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::ServiceExt;
use xcad_server::{
    auth::{issue_bearer_token_v2, now_unix_secs, AuthMode, BearerV2Claims, CapabilitySet},
    build_app_router_with_config, build_app_router_with_state,
    converter::SandboxVectorizerConverter,
    ssrf::{post_json_webhook, SsrfError, SsrfPolicy},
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
