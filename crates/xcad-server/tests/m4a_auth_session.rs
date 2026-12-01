use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_server::{
    auth::{
        decode_rfc3986_user_name, issue_bearer_token, issue_bearer_token_v2, now_unix_secs,
        verify_bearer_claims, verify_bearer_token, AuthError, AuthMode, BearerV2Claims, UserRole,
    },
    build_app_router_with_config, ServerConfig,
};

fn build_dxf_multipart(boundary: &str, filename: &str) -> Vec<u8> {
    let dxf = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n100.0\r\n21\r\n0.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(dxf);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[tokio::test]
async fn open_mode_session_rfc3986_headers_and_cors_allow_headers() {
    let dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.watermark_force = true;
    cfg.embed_allowed_origins = vec!["https://host.example.com".to_string()];
    let app = build_app_router_with_config(cfg).unwrap();

    // RFC 3986 percent-encoded Chinese reviewer name ("王工") + combining accent NFC normalization.
    let encoded_name = "%E7%8E%8B%E5%B7%A5%20Cafe%CC%81";
    assert_eq!(decode_rfc3986_user_name(encoded_name), "王工 Caf\u{00e9}");

    // OPTIONS preflight exposes all 8 required Access-Control-Allow-Headers.
    let preflight = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/api/v1/session")
                .header(header::ORIGIN, "http://localhost:5173")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        preflight
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
            .and_then(|v| v.to_str().ok()),
        Some(
            "Authorization, Content-Type, If-None-Match, Accept, X-XCad-User-Sub, X-XCad-User-Name, X-XCad-User-Role, X-XCad-Confirm-Clear"
        )
    );

    // GET /api/v1/session resolves Open-mode headers cleanly.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/session")
                .header("X-XCad-User-Sub", "u-wang")
                .header("X-XCad-User-Name", encoded_name)
                .header("X-XCad-User-Role", "designer")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json: Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(json["authMode"], "open");
    assert_eq!(json["user"]["sub"], "u-wang");
    assert_eq!(json["user"]["displayName"], "王工 Caf\u{00e9}");
    assert_eq!(json["user"]["role"], "designer");
    assert_eq!(json["watermarkEnforced"], true);
    assert_eq!(json["embedAllowedOrigins"][0], "https://host.example.com");
}

#[tokio::test]
async fn bearer_v2_claims_doc_scope_isolation_and_middleware_boundary() {
    let dir = TempDir::new().unwrap();
    let secret = b"xcad-m4a-auth-secret-32-bytes-ok!".to_vec();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let app = build_app_router_with_config(cfg).unwrap();

    // Non-API path (e.g. /ws/v1/collab or future static route) MUST NOT be blocked by auth_middleware with 401!
    let non_api = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/not-an-api-path")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(non_api.status(), StatusCode::NOT_FOUND);

    // Upload two drawings using legacy v1 Bearer token (defaults to role=reviewer, doc_scope=None).
    let admin_tok = issue_bearer_token(&secret, "lead-reviewer", now_unix_secs() + 3600).unwrap();
    let mut doc_ids = Vec::new();
    for name in ["a.dxf", "b.dxf"] {
        let mp = build_dxf_multipart("m4a-bnd", name);
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/drawings")
                    .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                    .header(
                        header::CONTENT_TYPE,
                        "multipart/form-data; boundary=m4a-bnd",
                    )
                    .body(Body::from(mp))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let body: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
        doc_ids.push(body["docId"].as_str().unwrap().to_string());
    }
    let doc_a = &doc_ids[0];
    let doc_b = &doc_ids[1];

    // Issue v2 Bearer token scoped strictly to doc_a with role=viewer and watermark_enforced=true.
    let scoped_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "guest-1".to_string(),
            display_name: "外部访客".to_string(),
            role: UserRole::Viewer,
            watermark_enforced: true,
            doc_scope: Some(doc_a.clone()),
        },
        now_unix_secs() + 3600,
    )
    .unwrap();

    // Session reflects v2 claims accurately.
    let sess = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/session")
                .header(header::AUTHORIZATION, format!("Bearer {scoped_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sess.status(), StatusCode::OK);
    let sess_json: Value =
        serde_json::from_slice(&to_bytes(sess.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(sess_json["authMode"], "bearer");
    assert_eq!(sess_json["user"]["role"], "viewer");
    assert_eq!(sess_json["user"]["displayName"], "外部访客");
    assert_eq!(sess_json["watermarkEnforced"], true);
    assert_eq!(sess_json["docScope"], doc_a.as_str());

    // GET /api/v1/drawings only returns doc_a (filters out doc_b!).
    let list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {scoped_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json: Value =
        serde_json::from_slice(&to_bytes(list_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(list_json.as_array().unwrap().len(), 1);
    assert_eq!(list_json[0]["docId"], doc_a.as_str());

    // GET doc_a -> 200 OK; GET doc_b -> 403 Forbidden!
    let ok_a = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_a}"))
                .header(header::AUTHORIZATION, format!("Bearer {scoped_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_a.status(), StatusCode::OK);

    let denied_b = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_b}"))
                .header(header::AUTHORIZATION, format!("Bearer {scoped_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied_b.status(), StatusCode::FORBIDDEN);

    // Viewer cannot upload drawings -> 403 Forbidden!
    let mp = build_dxf_multipart("m4a-viewer", "blocked.dxf");
    let viewer_upload = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {scoped_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=m4a-viewer",
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(viewer_upload.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn bearer_v2_domain_separation_legacy_v2_prefix_and_blank_doc_scope_rejection() {
    let secret = b"xcad-domain-sep-secret-32-bytes!".to_vec();
    let now = now_unix_secs();

    // 1. Explicit blank doc_scope must fail issuance instead of silently widening to global access.
    let blank_err = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-blank".to_string(),
            display_name: "Blank Scope".to_string(),
            role: UserRole::Viewer,
            watermark_enforced: false,
            doc_scope: Some("   ".to_string()),
        },
        now + 3600,
    )
    .unwrap_err();
    assert_eq!(blank_err, AuthError::MalformedHeader);

    // 2. Disjoint derived signing key: a scoped Viewer v2 token MUST NOT verify under v1
    //    (even when prepended with "xcad-bearer-v2:" or stripped of "v2."), preventing privilege
    //    escalation to unscoped Reviewer!
    let v2_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-scoped".to_string(),
            display_name: "Scoped".to_string(),
            role: UserRole::Viewer,
            watermark_enforced: true,
            doc_scope: Some("doc-only".to_string()),
        },
        now + 3600,
    )
    .unwrap();
    let v2_parts: Vec<&str> = v2_tok.split('.').collect();
    assert_eq!(v2_parts.len(), 4);
    let same_subject_v1 =
        issue_bearer_token(&secret, &format!("v2.{}", v2_parts[1]), now + 3600).unwrap();
    assert_ne!(
        v2_tok, same_subject_v1,
        "v2 HMAC must use a disjoint derived key from v1 HMAC"
    );
    // 4-segment `v2.<seg>.<exp>.<sig>` is strictly reserved to v2 (never falls back to v1).
    assert_eq!(
        verify_bearer_claims(&secret, &same_subject_v1, now).unwrap_err(),
        AuthError::InvalidSignature
    );
    // Prefixing `"xcad-bearer-v2:"` onto a valid v2 token MUST NOT pass v1 verification!
    let prefixed_escalation = format!("xcad-bearer-v2:{v2_tok}");
    assert_eq!(
        verify_bearer_claims(&secret, &prefixed_escalation, now).unwrap_err(),
        AuthError::InvalidSignature
    );
    // Stripping the v2. prefix must NOT pass v1 verification either.
    let stripped = v2_tok.strip_prefix("v2.").unwrap();
    assert_eq!(
        verify_bearer_token(&secret, stripped, now).unwrap_err(),
        AuthError::InvalidSignature
    );
    let claims = verify_bearer_claims(&secret, &v2_tok, now).unwrap();
    assert_eq!(claims.sub, "u-scoped");
    assert_eq!(claims.role, UserRole::Viewer);
    assert_eq!(claims.doc_scope.as_deref(), Some("doc-only"));

    // 3. Multi-segment legacy v1 token (non-4-segment, e.g. "v2.team.legacy-user") still authenticates cleanly!
    let legacy_v2_subj = issue_bearer_token(&secret, "v2.team.legacy-user", now + 3600).unwrap();
    let legacy_claims = verify_bearer_claims(&secret, &legacy_v2_subj, now).unwrap();
    assert_eq!(legacy_claims.sub, "v2.team.legacy-user");
    assert_eq!(legacy_claims.role, UserRole::Reviewer);
    assert_eq!(legacy_claims.doc_scope, None);

    // Verify end-to-end through /api/v1/session too.
    let dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let app = build_app_router_with_config(cfg).unwrap();
    let sess = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/session")
                .header(header::AUTHORIZATION, format!("Bearer {legacy_v2_subj}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sess.status(), StatusCode::OK);
    let sess_json: Value =
        serde_json::from_slice(&to_bytes(sess.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(sess_json["user"]["sub"], "v2.team.legacy-user");

    let escalated_http = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/session")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {prefixed_escalation}"),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(escalated_http.status(), StatusCode::UNAUTHORIZED);
}
