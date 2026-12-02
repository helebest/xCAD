use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use serde_json::Value;
use std::fs;
use std::path::Path;
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_server::{
    auth::{issue_bearer_token, now_unix_secs, AuthMode},
    build_app_router_with_config,
    static_host::resolve_static_dir,
    ServerConfig,
};

fn build_multipart_upload(boundary: &str, filename: &str, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(payload);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[tokio::test]
async fn static_host_serves_spa_mimes_csp_and_bypasses_bearer_auth_for_assets() {
    let data_dir = TempDir::new().unwrap();
    let outer_dir = TempDir::new().unwrap();
    let web_dir_path = outer_dir.path().join("web");
    let secret_outside = outer_dir.path().join("xcad-outside-secret.txt");
    fs::write(&secret_outside, b"TOP_SECRET").unwrap();

    fs::create_dir_all(web_dir_path.join("assets")).unwrap();
    fs::create_dir_all(web_dir_path.join("fonts")).unwrap();
    fs::write(
        web_dir_path.join("index.html"),
        b"<!doctype html><html><body>xCAD SPA</body></html>",
    )
    .unwrap();
    fs::write(
        web_dir_path.join("assets/app-1234abcd.js"),
        b"console.log('xcad');",
    )
    .unwrap();
    fs::write(
        web_dir_path.join("assets/xcad_core_bg.wasm"),
        b"\0asm\x01\0\0\0",
    )
    .unwrap();
    fs::write(web_dir_path.join("fonts/noto-00.woff2"), b"wOF2mock").unwrap();

    let secret = b"xcad-static-host-bearer-secret-32".to_vec();
    let mut cfg = ServerConfig::new(data_dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    cfg.static_dir = Some(web_dir_path.clone());
    cfg.embed_allowed_origins = vec![
        "https://host.example.com".to_string(),
        "http://localhost:8080".to_string(),
        "http://[::1]:5173".to_string(),
        "http://[::1]".to_string(),
        "https://*.wildcard.example.com".to_string(),
        "https://user@host.example.com".to_string(),
        "https://host.example.com?q=1".to_string(),
        "https://host.example.com#frag".to_string(),
    ];
    let app = build_app_router_with_config(cfg).unwrap();
    let token = issue_bearer_token(&secret, "static-tester", now_unix_secs() + 3600).unwrap();

    // 1. Root `/` returns index.html with 200 (no 401 in Bearer mode) + CSP frame-ancestors.
    let root = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(root.status(), StatusCode::OK);
    assert_eq!(
        root.headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        root.headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("frame-ancestors 'self' https://host.example.com http://localhost:8080 http://[::1]:5173 http://[::1]")
    );
    let body = to_bytes(root.into_body(), 64 * 1024).await.unwrap();
    assert!(std::str::from_utf8(&body).unwrap().contains("xCAD SPA"));

    // 2. `.wasm` and `.woff2` serve explicit MIME + immutable cache without auth.
    let wasm = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/assets/xcad_core_bg.wasm")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wasm.status(), StatusCode::OK);
    assert_eq!(
        wasm.headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/wasm")
    );
    assert!(wasm
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("immutable"));

    let font = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/fonts/noto-00.woff2")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(font.status(), StatusCode::OK);
    assert_eq!(
        font.headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("font/woff2")
    );
    assert!(font
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("immutable"));

    // 3. Protected API still enforces Bearer 401!
    let api_unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(api_unauth.status(), StatusCode::UNAUTHORIZED);

    // Authenticated unknown `/api/v1/*` route must return 404 (NEVER SPA index.html).
    let api_missing = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/does-not-exist")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(api_missing.status(), StatusCode::NOT_FOUND);

    // 4. Extensionless SPA route falls back to index.html for GET and HEAD; extensioned missing file -> 404.
    let spa = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/drawings/doc-123/review")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(spa.status(), StatusCode::OK);
    assert_eq!(
        spa.headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/html; charset=utf-8")
    );

    let spa_head = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::HEAD)
                .uri("/drawings/doc-123/review")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(spa_head.status(), StatusCode::OK);
    assert!(to_bytes(spa_head.into_body(), 1024)
        .await
        .unwrap()
        .is_empty());

    for missing in [
        "/assets/missing.js",
        "/missing.wasm",
        "/api/unknown",
        "/openapi/unknown",
        "/ws/unknown",
        "/healthz/extra",
    ] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(missing).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "expected 404 for {missing}, got {}",
            resp.status()
        );
    }

    // 5. Traversal, Windows ADS/drive, backslash, and NUL injection are strictly blocked.
    for unsafe_path in [
        "/../xcad-outside-secret.txt",
        "/%2e%2e/xcad-outside-secret.txt",
        "/assets/%2e%2e/%2e%2e/xcad-outside-secret.txt",
        "/index.html%00.js",
        "/assets%5capp-1234abcd.js",
        "/index.html:zone.identifier",
        "/C:/Windows/win.ini",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(unsafe_path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(
            resp.status() == StatusCode::BAD_REQUEST || resp.status() == StatusCode::FORBIDDEN,
            "expected 400/403 for unsafe path '{unsafe_path}', got {}",
            resp.status()
        );
    }

    // 6. Auto-mount `./web-dist` helper resolves explicit override first, then `./web-dist`.
    let cwd = TempDir::new().unwrap();
    assert_eq!(resolve_static_dir(None, cwd.path()), None);
    let auto_dist = cwd.path().join("web-dist");
    fs::create_dir_all(&auto_dist).unwrap();
    assert_eq!(
        resolve_static_dir(None, cwd.path()),
        Some(auto_dist.clone())
    );
    let explicit = cwd.path().join("custom-dist");
    fs::create_dir_all(&explicit).unwrap();
    assert_eq!(
        resolve_static_dir(Some(explicit.to_str().unwrap()), cwd.path()),
        Some(explicit)
    );

    let _ = fs::remove_file(&secret_outside);
}

#[tokio::test]
async fn dws_and_dwt_uploads_and_revisions_succeed_via_magic_sniff() {
    let data_dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(data_dir.path())).unwrap();

    // Load real R2000 DWG fixture bytes and upload them as `.dws` (standards) and `.dwt` (template).
    let dwg_fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("xcad-dwg-sandbox")
        .join("tests")
        .join("fixtures")
        .join("sample_r2000_cp936.dwg");
    let dwg_bytes = fs::read(&dwg_fixture).expect("sample_r2000_cp936.dwg fixture must exist");

    // 1. Upload `.dws` drawing (rev 1).
    let mp_dws = build_multipart_upload("m4d-dws", "corp-standards.dws", &dwg_bytes);
    let resp_dws = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=m4d-dws",
                )
                .body(Body::from(mp_dws))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_dws.status(), StatusCode::CREATED);
    let dws_json: Value =
        serde_json::from_slice(&to_bytes(resp_dws.into_body(), 128 * 1024).await.unwrap()).unwrap();
    let doc_id = dws_json["docId"].as_str().unwrap().to_string();
    assert_eq!(dws_json["title"], "corp-standards.dws");
    assert_eq!(dws_json["revNo"], 1);
    assert_eq!(dws_json["sourceFormat"], "dwg");
    assert!(!dws_json["layouts"].as_array().unwrap().is_empty());

    // 2. Upload `.dwt` as revision 2 of the same drawing!
    let mp_dwt_rev = build_multipart_upload("m4d-dwt", "arch-template.dwt", &dwg_bytes);
    let resp_rev = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=m4d-dwt",
                )
                .body(Body::from(mp_dwt_rev))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_rev.status(), StatusCode::CREATED);
    let rev_json: Value =
        serde_json::from_slice(&to_bytes(resp_rev.into_body(), 128 * 1024).await.unwrap()).unwrap();
    assert_eq!(rev_json["docId"], doc_id.as_str());
    assert_eq!(rev_json["revNo"], 2);
    assert_eq!(rev_json["sourceFormat"], "dwg");
    let layout_id = rev_json["layouts"][0]["layoutId"].as_str().unwrap();

    // 3. Verify XCF stream for the `.dwt` revision downloads cleanly with XCF1 magic.
    let xcf_resp = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(xcf_resp.status(), StatusCode::OK);
    let xcf_bytes = to_bytes(xcf_resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(&xcf_bytes[0..4], b"XCF1");
}

#[tokio::test]
async fn embed_config_endpoint_is_public_in_bearer_mode_and_exposes_origins_and_watermark_force() {
    let data_dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(data_dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: b"m4d-embed-config-secret".to_vec(),
    };
    cfg.watermark_force = true;
    cfg.embed_allowed_origins = vec![
        "https://portal.example.com/".to_string(),
        "http://127.0.0.1:4173".to_string(),
        "*".to_string(),
    ];

    let app = build_app_router_with_config(cfg).unwrap();

    // Public pre-auth discovery endpoint MUST succeed with 200 OK even in Bearer mode without token.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/embed/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(body["authMode"], "bearer");
    assert_eq!(body["watermarkEnforced"], true);
    let origins: Vec<&str> = body["embedAllowedOrigins"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        origins,
        vec!["https://portal.example.com", "http://127.0.0.1:4173"]
    );

    // Meanwhile `/api/v1/session` still requires Bearer auth.
    let session_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/session")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(session_resp.status(), StatusCode::UNAUTHORIZED);
}
