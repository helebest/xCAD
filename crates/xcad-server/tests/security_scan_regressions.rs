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
    auth::{issue_bearer_token_v2, now_unix_secs, AuthMode, BearerV2Claims, UserRole},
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
    // Even in explicit open mode, X-XCad-User-Role: admin MUST NOT grant Admin role.
    let session_json: Value =
        serde_json::from_slice(&to_bytes(evil_get.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(session_json["user"]["role"], "reviewer");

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
            role: UserRole::Reviewer,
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
        groups.first().copied(),
        Some(0x11ec),
        "expected X25519MLKEM768 (0x11ec) first in supported_groups, got {groups:?}"
    );
    assert_eq!(
        key_shares.first().copied(),
        Some((0x11ec, 1216)),
        "expected X25519MLKEM768 (0x11ec, 1216 B) first in key_share, got {key_shares:?}"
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
