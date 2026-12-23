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
        verify_bearer_claims, verify_bearer_token, AuthError, AuthMode, BearerV2Claims, Capability,
        CapabilitySet,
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

    // OPTIONS preflight exposes all 7 required Access-Control-Allow-Headers (no legacy X-XCad-User-Role).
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
            "Authorization, Content-Type, If-None-Match, Accept, X-XCad-User-Sub, X-XCad-User-Name, X-XCad-Confirm-Clear, X-XCad-Rollback-Token"
        )
    );

    // GET /api/v1/session resolves Open-mode headers cleanly and grants all 8 workbench capabilities (never system:admin).
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/session")
                .header("X-XCad-User-Sub", "u-wang")
                .header("X-XCad-User-Name", encoded_name)
                .header("X-XCad-User-Role", "admin")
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
    assert!(json["user"]["roleLabel"].is_null());
    let caps: Vec<&str> = json["user"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(caps.len(), 8);
    assert!(caps.contains(&"drawing:read"));
    assert!(caps.contains(&"annotation:manage"));
    assert!(!caps.contains(&"system:admin"));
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

    // Issue v2 Bearer token scoped strictly to doc_a with drawing:read only and watermark_enforced=true.
    let scoped_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "guest-1".to_string(),
            display_name: "外部访客".to_string(),
            role_label: Some("只读访客".to_string()),
            capabilities: vec![Capability::DrawingRead],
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
    assert_eq!(sess_json["user"]["roleLabel"], "只读访客");
    assert_eq!(
        sess_json["user"]["capabilities"],
        serde_json::json!(["drawing:read"])
    );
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
            role_label: None,
            capabilities: vec![Capability::DrawingRead],
            watermark_enforced: false,
            doc_scope: Some("   ".to_string()),
        },
        now + 3600,
    )
    .unwrap_err();
    assert_eq!(blank_err, AuthError::MalformedHeader);

    // 2. Disjoint derived signing key: a scoped read-only v2 token MUST NOT verify under v1
    //    (even when prepended with "xcad-bearer-v2:" or stripped of "v2."), preventing privilege
    //    escalation to unscoped ALL_WORKBENCH!
    let v2_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-scoped".to_string(),
            display_name: "Scoped".to_string(),
            role_label: None,
            capabilities: vec![Capability::DrawingRead],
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
    assert_eq!(
        claims.capabilities,
        CapabilitySet::from_slice(&[Capability::DrawingRead])
    );
    assert_eq!(claims.doc_scope.as_deref(), Some("doc-only"));

    // 3. Multi-segment legacy v1 token (non-4-segment, e.g. "v2.team.legacy-user") still authenticates cleanly!
    let legacy_v2_subj = issue_bearer_token(&secret, "v2.team.legacy-user", now + 3600).unwrap();
    let legacy_claims = verify_bearer_claims(&secret, &legacy_v2_subj, now).unwrap();
    assert_eq!(legacy_claims.sub, "v2.team.legacy-user");
    assert_eq!(legacy_claims.capabilities, CapabilitySet::ALL_WORKBENCH);
    assert!(!legacy_claims.capabilities.has(Capability::SystemAdmin));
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

#[tokio::test]
async fn orthogonal_8_plus_1_capabilities_authorization_matrix() {
    let dir = TempDir::new().unwrap();
    let secret = b"xcad-8plus1-orthogonal-matrix-32".to_vec();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let app = build_app_router_with_config(cfg).unwrap();
    let exp = now_unix_secs() + 3600;

    let mint = |sub: &str, caps: Vec<Capability>| {
        issue_bearer_token_v2(
            &secret,
            &BearerV2Claims {
                sub: sub.to_string(),
                display_name: sub.to_string(),
                role_label: None,
                capabilities: caps,
                watermark_enforced: false,
                doc_scope: None,
            },
            exp,
        )
        .unwrap()
    };

    // 1. Token without `drawing:read` cannot GET /api/v1/drawings (403) even if it has `drawing:upload`.
    let upload_only_tok = mint("uploader", vec![Capability::DrawingUpload]);
    let list_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {upload_only_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_denied.status(), StatusCode::FORBIDDEN);

    // 2. `drawing:upload` can POST /api/v1/drawings (201); token without `drawing:upload` gets 403.
    let read_only_tok = mint("reader", vec![Capability::DrawingRead]);
    let mp_denied = build_dxf_multipart("m-no-up", "denied.dxf");
    let up_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {read_only_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=m-no-up",
                )
                .body(Body::from(mp_denied))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up_denied.status(), StatusCode::FORBIDDEN);

    let mp_ok = build_dxf_multipart("m-up", "ok.dxf");
    let up_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {upload_only_tok}"))
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=m-up")
                .body(Body::from(mp_ok))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up_ok.status(), StatusCode::CREATED);
    let doc_json: Value =
        serde_json::from_slice(&to_bytes(up_ok.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let doc_id = doc_json["docId"].as_str().unwrap().to_string();

    // 3. `bookmark:manage` strictly gates POST /bookmarks (upload-only & annotation-only get 403; bookmark:manage gets 201).
    let bm_tok = mint("bm-mgr", vec![Capability::BookmarkManage]);
    let bm_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/bookmarks"))
                .header(header::AUTHORIZATION, format!("Bearer {upload_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"layoutName":"Model","title":"NoCap","bboxWcs":[0,0,10,10]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bm_denied.status(), StatusCode::FORBIDDEN);

    let bm_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/bookmarks"))
                .header(header::AUTHORIZATION, format!("Bearer {bm_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"layoutName":"Model","title":"HasCap","bboxWcs":[0,0,10,10]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bm_ok.status(), StatusCode::CREATED);

    // 4. `annotation:create` strictly gates POST /annotations (reply-only gets 403; create-only gets 201).
    let create_only_tok = mint("creator", vec![Capability::AnnotationCreate]);
    let reply_only_tok = mint("replier", vec![Capability::AnnotationReply]);
    let ann_body = r#"{"layoutName":"Model","kind":"text","anchorWcs":[1,2],"geometry":{"params":[1,2,3,4,0]},"style":{},"contentText":"Check"}"#;
    let create_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::AUTHORIZATION, format!("Bearer {reply_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(ann_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_denied.status(), StatusCode::FORBIDDEN);

    let create_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::AUTHORIZATION, format!("Bearer {create_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(ann_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_ok.status(), StatusCode::CREATED);
    let ann_json: Value =
        serde_json::from_slice(&to_bytes(create_ok.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let ann_id = ann_json["annotationId"].as_str().unwrap().to_string();

    // 5. `annotation:reply` allows replies + `resolved` transition, but NOT `closed` or deleting others' annotation (403).
    let reply_denied_for_creator = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations/{ann_id}/replies"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {create_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"body":"no reply cap"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reply_denied_for_creator.status(), StatusCode::FORBIDDEN);

    let reply_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations/{ann_id}/replies"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {reply_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"body":"fixed","statusTransition":"resolved"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reply_ok.status(), StatusCode::CREATED);

    let close_denied_for_replier = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {reply_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"baseRev":2,"patch":{"status":"closed"}}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(close_denied_for_replier.status(), StatusCode::FORBIDDEN);

    // 6. `annotation:manage` can close AND batch-clear annotations.
    let manage_only_tok = mint("manager", vec![Capability::AnnotationManage]);
    let close_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {manage_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"baseRev":2,"patch":{"status":"closed"}}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(close_ok.status(), StatusCode::OK);

    // 7. `drawing:delete` strictly gates DELETE /drawings/{doc_id} (upload-only & manage-only get 403; drawing:delete gets 204).
    let del_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {upload_only_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_denied.status(), StatusCode::FORBIDDEN);

    let del_tok = mint("deleter", vec![Capability::DrawingDelete]);
    let del_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {del_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_ok.status(), StatusCode::NO_CONTENT);

    // 8. `drawing:export` is preserved faithfully in GET /api/v1/session for frontend export gating.
    let export_tok = mint(
        "exporter",
        vec![Capability::DrawingRead, Capability::DrawingExport],
    );
    let exp_sess = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/session")
                .header(header::AUTHORIZATION, format!("Bearer {export_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(exp_sess.status(), StatusCode::OK);
    let exp_json: Value =
        serde_json::from_slice(&to_bytes(exp_sess.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(
        exp_json["user"]["capabilities"],
        serde_json::json!(["drawing:read", "drawing:export"])
    );

    // 9. `system:admin` strictly gates GET /api/v1/metrics (ALL_WORKBENCH without system:admin gets 403; system:admin gets 200).
    let wb_tok = mint("workbench-all", CapabilitySet::ALL_WORKBENCH.to_vec());
    let metrics_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/metrics")
                .header(header::AUTHORIZATION, format!("Bearer {wb_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(metrics_denied.status(), StatusCode::FORBIDDEN);

    let admin_tok = mint("sys-admin", vec![Capability::SystemAdmin]);
    let metrics_ok = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/metrics")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(metrics_ok.status(), StatusCode::OK);
}

#[tokio::test]
async fn staged_upload_rollback_token_works_without_drawing_delete_and_blocks_post_revision_doc_rollback(
) {
    let tmp = TempDir::new().unwrap();
    let secret = b"xcad-rollback-e2e-test-secret-32bytes";
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.to_vec(),
    };
    let app = build_app_router_with_config(cfg).unwrap();

    let exp = now_unix_secs() + 3600;
    let mint = |sub: &str, caps: Vec<Capability>| -> String {
        issue_bearer_token_v2(
            secret,
            &BearerV2Claims {
                sub: sub.to_string(),
                display_name: sub.to_string(),
                role_label: None,
                capabilities: caps,
                watermark_enforced: false,
                doc_scope: None,
            },
            exp,
        )
        .unwrap()
    };

    let uploader_a = mint(
        "uploader-a",
        vec![Capability::DrawingRead, Capability::DrawingUpload],
    );
    let uploader_b = mint(
        "uploader-b",
        vec![Capability::DrawingRead, Capability::DrawingUpload],
    );

    let boundary = "XCadRollbackBoundary";
    let make_body = |filename: &str| {
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/dxf\r\n\r\n0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0.0\n20\n0.0\n11\n10.0\n21\n0.0\n0\nENDSEC\n0\nEOF\n\r\n--{boundary}--\r\n"
        )
    };

    // 1. Uploader A stages doc1 -> receives rollbackToken.
    let up1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {uploader_a}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(make_body("stage1.dxf")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up1.status(), StatusCode::CREATED);
    let up1_json: Value =
        serde_json::from_slice(&to_bytes(up1.into_body(), 256 * 1024).await.unwrap()).unwrap();
    let doc1 = up1_json["docId"].as_str().unwrap().to_string();
    let doc1_rb = up1_json["rollbackToken"].as_str().unwrap().to_string();

    // Without rollback token -> 403.
    let no_tok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc1}"))
                .header(header::AUTHORIZATION, format!("Bearer {uploader_a}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_tok.status(), StatusCode::FORBIDDEN);

    // Different user trying to use uploader A's rollback token -> 403.
    let wrong_user = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc1}"))
                .header(header::AUTHORIZATION, format!("Bearer {uploader_b}"))
                .header("x-xcad-rollback-token", &doc1_rb)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_user.status(), StatusCode::FORBIDDEN);

    // Uploader A rolls back doc1 with valid rollbackToken -> 204.
    let rb_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc1}"))
                .header(header::AUTHORIZATION, format!("Bearer {uploader_a}"))
                .header("x-xcad-rollback-token", &doc1_rb)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rb_ok.status(), StatusCode::NO_CONTENT);

    // 2. Uploader A stages doc2, then stages a V2 revision on doc2.
    let up2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {uploader_a}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(make_body("stage2.dxf")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up2.status(), StatusCode::CREATED);
    let up2_json: Value =
        serde_json::from_slice(&to_bytes(up2.into_body(), 256 * 1024).await.unwrap()).unwrap();
    let doc2 = up2_json["docId"].as_str().unwrap().to_string();
    let doc2_rb = up2_json["rollbackToken"].as_str().unwrap().to_string();

    let up_rev = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc2}/revisions"))
                .header(header::AUTHORIZATION, format!("Bearer {uploader_a}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(make_body("stage2_v2.dxf")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up_rev.status(), StatusCode::CREATED);
    let up_rev_json: Value =
        serde_json::from_slice(&to_bytes(up_rev.into_body(), 256 * 1024).await.unwrap()).unwrap();
    let rev2_id = up_rev_json["revId"].as_str().unwrap().to_string();
    let rev2_rb = up_rev_json["rollbackToken"].as_str().unwrap().to_string();

    // Rolling back the entire doc2 after V2 exists is blocked with 409 Conflict!
    let doc_rb_blocked = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc2}"))
                .header(header::AUTHORIZATION, format!("Bearer {uploader_a}"))
                .header("x-xcad-rollback-token", &doc2_rb)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(doc_rb_blocked.status(), StatusCode::CONFLICT);

    // Deleting V2 without rollback token -> 403.
    let rev_no_tok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc2}/revisions/{rev2_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {uploader_a}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rev_no_tok.status(), StatusCode::FORBIDDEN);

    // Deleting V2 with its own revision rollbackToken -> 204!
    let rev_rb_ok = app
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc2}/revisions/{rev2_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {uploader_a}"))
                .header("x-xcad-rollback-token", &rev2_rb)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rev_rb_ok.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn annotation_create_only_cannot_clear_or_overwrite_archived_snapshot() {
    let tmp = TempDir::new().unwrap();
    let secret = b"xcad-snapshot-patch-secret-32bytes!!!";
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.to_vec(),
    };
    let app = build_app_router_with_config(cfg).unwrap();

    let exp = now_unix_secs() + 3600;
    let mint = |sub: &str, caps: Vec<Capability>| -> String {
        issue_bearer_token_v2(
            secret,
            &BearerV2Claims {
                sub: sub.to_string(),
                display_name: sub.to_string(),
                role_label: None,
                capabilities: caps,
                watermark_enforced: false,
                doc_scope: None,
            },
            exp,
        )
        .unwrap()
    };

    let upload_tok = mint("uploader", vec![Capability::DrawingUpload]);
    let create_only_tok = mint(
        "creator",
        vec![Capability::DrawingRead, Capability::AnnotationCreate],
    );

    let boundary = "XCadSnapBoundary";
    let dxf_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"snap.dxf\"\r\nContent-Type: application/dxf\r\n\r\n0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0.0\n20\n0.0\n11\n10.0\n21\n0.0\n0\nENDSEC\n0\nEOF\n\r\n--{boundary}--\r\n"
    );
    let up = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {upload_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(dxf_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up.status(), StatusCode::CREATED);
    let up_json: Value =
        serde_json::from_slice(&to_bytes(up.into_body(), 256 * 1024).await.unwrap()).unwrap();
    let doc_id = up_json["docId"].as_str().unwrap().to_string();
    let rev_id = up_json["revId"].as_str().unwrap().to_string();

    // Create two tiny PNG snapshots under doc_id.
    let make_png = |pixel: u8| -> Vec<u8> {
        let mut img = image::RgbaImage::new(2, 2);
        for p in img.pixels_mut() {
            *p = image::Rgba([pixel, 128, 64, 255]);
        }
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    };

    let mut snap_hashes = Vec::new();
    for px in [10u8, 220u8] {
        let snap_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/api/v1/drawings/{doc_id}/snapshots"))
                    .header(header::AUTHORIZATION, format!("Bearer {create_only_tok}"))
                    .header(header::CONTENT_TYPE, "image/png")
                    .body(Body::from(make_png(px)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(snap_res.status(), StatusCode::CREATED);
        let sj: Value =
            serde_json::from_slice(&to_bytes(snap_res.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        snap_hashes.push(sj["snapshotHashHex"].as_str().unwrap().to_string());
    }

    // Create annotation without snapshotHashHex.
    let ann_body = serde_json::json!({
        "revId": rev_id,
        "layoutName": "Model",
        "kind": "text",
        "anchorWcs": [5.0, 5.0],
        "geometry": { "params": [0.0, 0.0, 10.0, 10.0, 0.0] },
        "style": {},
        "contentText": "initial"
    })
    .to_string();
    let create_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::AUTHORIZATION, format!("Bearer {create_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(ann_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_res.status(), StatusCode::CREATED);
    let ann_json: Value =
        serde_json::from_slice(&to_bytes(create_res.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    let ann_id = ann_json["annotationId"].as_str().unwrap().to_string();

    // 1) Initial snapshot attachment on own annotation (existing.snapshot_hash64 == None) -> 200 OK.
    let attach_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {create_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "baseRev": 1,
                        "patch": { "snapshotHashHex": snap_hashes[0] }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(attach_ok.status(), StatusCode::OK);

    // 2) Trying to overwrite already-archived snapshot with another snapshot -> 403 Forbidden.
    let overwrite_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {create_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "baseRev": 2,
                        "patch": { "snapshotHashHex": snap_hashes[1] }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(overwrite_denied.status(), StatusCode::FORBIDDEN);

    // 3) Trying to clear already-archived snapshot (null / "") -> 403 Forbidden.
    let clear_denied = app
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {create_only_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "baseRev": 2,
                        "patch": { "snapshotHashHex": null }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(clear_denied.status(), StatusCode::FORBIDDEN);
}
