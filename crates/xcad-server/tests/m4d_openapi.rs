use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use serde_json::{json, Value};
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_server::{
    auth::{
        issue_bearer_token_v2, now_unix_secs, AuthMode, BearerV2Claims, Capability, CapabilitySet,
    },
    build_app_router_with_config, ServerConfig,
};

fn build_dxf_multipart(boundary: &str, filename: &str, x2: f64) -> Vec<u8> {
    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n{x2:.1}\r\n21\r\n50.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n"
    );
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(dxf.as_bytes());
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[tokio::test]
async fn openapi_spec_is_valid_3_1_0_and_public_under_bearer_mode() {
    let dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: b"xcad-openapi-spec-bearer-secret-32".to_vec(),
    };
    let app = build_app_router_with_config(cfg).unwrap();

    // Unauthenticated GET /openapi/v1/openapi.json MUST return 200 OK.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/openapi/v1/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let spec: Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 256 * 1024).await.unwrap()).unwrap();
    assert_eq!(spec["openapi"], "3.1.0");
    assert!(spec["info"]["title"].is_string());
    assert!(spec["info"]["version"].is_string());
    assert!(spec["components"]["securitySchemes"]["bearerAuth"].is_object());
    let paths = spec["paths"].as_object().unwrap();
    for expected in [
        "/openapi/v1/drawings",
        "/openapi/v1/drawings/{docId}",
        "/openapi/v1/drawings/{docId}/revisions",
        "/openapi/v1/drawings/{docId}/layouts",
        "/openapi/v1/drawings/{docId}/annotations",
        "/openapi/v1/drawings/{docId}/annotations/{annotationId}/status",
        "/openapi/v1/drawings/{docId}/snapshots/{snapshotHashHex}",
        "/openapi/v1/sessions/token",
    ] {
        assert!(
            paths.contains_key(expected),
            "OpenAPI 3.1.0 spec missing path {expected}"
        );
    }

    // Protected OpenAPI routes MUST enforce Bearer auth (401 without token).
    let unauth = app
        .oneshot(
            Request::builder()
                .uri("/openapi/v1/drawings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn openapi_drawings_pagination_layouts_annotations_status_and_session_token() {
    let dir = TempDir::new().unwrap();
    let secret = b"xcad-openapi-full-flow-secret-32!".to_vec();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    cfg.watermark_force = true;
    let app = build_app_router_with_config(cfg).unwrap();

    let admin_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "admin-1".to_string(),
            display_name: "Host Admin".to_string(),
            role_label: Some("系统管理员".to_string()),
            capabilities: CapabilitySet::ALL.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        now_unix_secs() + 3600,
    )
    .unwrap();

    // 1. Upload 3 drawings via /openapi/v1/drawings.
    let mut doc_ids = Vec::new();
    for (i, name) in ["d1.dxf", "d2.dxf", "d3.dxf"].iter().enumerate() {
        let mp = build_dxf_multipart("oa-bnd", name, 100.0 + (i as f64) * 50.0);
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/openapi/v1/drawings")
                    .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                    .header(header::CONTENT_TYPE, "multipart/form-data; boundary=oa-bnd")
                    .body(Body::from(mp))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let json: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 128 * 1024).await.unwrap()).unwrap();
        doc_ids.push(json["docId"].as_str().unwrap().to_string());
    }

    // 2. Paginate drawings with limit=2 + cursor -> 2 + 1 = 3 unique doc_ids.
    let page1 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/openapi/v1/drawings?limit=2")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page1.status(), StatusCode::OK);
    let p1: Value =
        serde_json::from_slice(&to_bytes(page1.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(p1["items"].as_array().unwrap().len(), 2);
    let next_cursor = p1["nextCursor"].as_str().unwrap().to_string();

    let page2 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/openapi/v1/drawings?limit=2&cursor={next_cursor}"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page2.status(), StatusCode::OK);
    let p2: Value =
        serde_json::from_slice(&to_bytes(page2.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(p2["items"].as_array().unwrap().len(), 1);
    assert!(p2["nextCursor"].is_null());

    let mut seen_ids = std::collections::HashSet::new();
    for item in p1["items"]
        .as_array()
        .unwrap()
        .iter()
        .chain(p2["items"].as_array().unwrap())
    {
        seen_ids.insert(item["docId"].as_str().unwrap().to_string());
    }
    assert_eq!(seen_ids.len(), 3);

    let target_doc = &doc_ids[0];

    // 3. Upload revision 2 via /openapi/v1/drawings/{doc_id}/revisions.
    let mp_rev = build_dxf_multipart("oa-rev", "d1-v2.dxf", 250.0);
    let rev_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/openapi/v1/drawings/{target_doc}/revisions"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=oa-rev")
                .body(Body::from(mp_rev))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rev_resp.status(), StatusCode::CREATED);
    let rev_json: Value =
        serde_json::from_slice(&to_bytes(rev_resp.into_body(), 128 * 1024).await.unwrap()).unwrap();
    assert_eq!(rev_json["revNo"], 2);

    // 4. GET /openapi/v1/drawings/{doc_id}/layouts returns layout extents metadata (bboxWcs & originWcs).
    let lay_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/openapi/v1/drawings/{target_doc}/layouts"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lay_resp.status(), StatusCode::OK);
    let lay_json: Value =
        serde_json::from_slice(&to_bytes(lay_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(lay_json["docId"], target_doc.as_str());
    let first_lay = &lay_json["layouts"][0];
    let bbox = first_lay["bboxWcs"].as_array().unwrap();
    assert_eq!(bbox.len(), 4);
    assert!((bbox[2].as_f64().unwrap() - 250.0).abs() < 1e-3);
    assert!((bbox[3].as_f64().unwrap() - 50.0).abs() < 1e-3);

    // 5. Issue a short-lived host session token scoped strictly to `target_doc` with designer-like capabilities.
    let tok_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/sessions/token")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "sub": "host-designer-1",
                        "displayName": "张设计师",
                        "roleLabel": "结构专业设计",
                        "capabilities": ["drawing:read", "annotation:create", "annotation:reply"],
                        "docScope": target_doc,
                        "watermarkEnforced": false,
                        "ttlSecs": 600
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tok_resp.status(), StatusCode::CREATED);
    let tok_json: Value =
        serde_json::from_slice(&to_bytes(tok_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let designer_tok = tok_json["token"].as_str().unwrap().to_string();
    // Server watermark_force=true MUST force watermarkEnforced=true on issued token!
    assert_eq!(tok_json["watermarkEnforced"], true);
    assert_eq!(tok_json["docScope"], target_doc.as_str());
    assert_eq!(tok_json["roleLabel"], "结构专业设计");
    assert_eq!(
        tok_json["capabilities"],
        json!(["drawing:read", "annotation:create", "annotation:reply"])
    );

    // Scoped designer token cannot access doc_ids[1] (403) and cannot mint new tokens (403).
    let cross_doc = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/openapi/v1/drawings/{}", doc_ids[1]))
                .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_doc.status(), StatusCode::FORBIDDEN);

    let mint_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/sessions/token")
                .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "sub": "x", "displayName": "X", "capabilities": ["drawing:read"] })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mint_denied.status(), StatusCode::FORBIDDEN);

    // 6. Create 3 annotations via /openapi/v1/drawings/{doc_id}/annotations, paginate with limit=2,
    //    and exercise status transitions with role guards.
    let mut ann_ids = Vec::new();
    for i in 0..3 {
        let create_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/openapi/v1/drawings/{target_doc}/annotations"))
                    .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "layoutName": "Model",
                            "kind": "text",
                            "anchorMode": "manual_wcs",
                            "anchorWcs": [10.0 * (i as f64), 5.0],
                            "geometry": { "x": 10.0 * (i as f64), "y": 5.0, "fontSize": 14.0 },
                            "style": { "color": "red", "lineWidth": 2.0 },
                            "contentText": format!("OpenAPI note {i}")
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let ann: Value =
            serde_json::from_slice(&to_bytes(create_resp.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        ann_ids.push(ann["annotationId"].as_str().unwrap().to_string());
    }

    let ann_p1_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/openapi/v1/drawings/{target_doc}/annotations?limit=2"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ann_p1_resp.status(), StatusCode::OK);
    let ann_p1: Value =
        serde_json::from_slice(&to_bytes(ann_p1_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(ann_p1["items"].as_array().unwrap().len(), 2);
    let ann_cursor = ann_p1["nextCursor"].as_str().unwrap().to_string();

    let ann_p2_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/openapi/v1/drawings/{target_doc}/annotations?limit=2&cursor={ann_cursor}"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ann_p2_resp.status(), StatusCode::OK);
    let ann_p2: Value =
        serde_json::from_slice(&to_bytes(ann_p2_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(ann_p2["items"].as_array().unwrap().len(), 1);
    assert!(ann_p2["nextCursor"].is_null());

    // Designer may transition to `resolved`, NOT `closed` (403); Admin may transition to `closed`!
    let ann0 = &ann_ids[0];
    let designer_close = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/openapi/v1/drawings/{target_doc}/annotations/{ann0}/status"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "status": "closed", "baseRev": 1 }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(designer_close.status(), StatusCode::FORBIDDEN);

    let designer_resolve = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/openapi/v1/drawings/{target_doc}/annotations/{ann0}/status"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "status": "resolved",
                        "baseRev": 1,
                        "comment": "Fixed in V2"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(designer_resolve.status(), StatusCode::OK);
    let resolved_json: Value = serde_json::from_slice(
        &to_bytes(designer_resolve.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(resolved_json["status"], "resolved");
    assert_eq!(resolved_json["itemRev"], 2);
    assert_eq!(resolved_json["replies"].as_array().unwrap().len(), 1);

    let admin_close = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/openapi/v1/drawings/{target_doc}/annotations/{ann0}/status"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "status": "closed", "baseRev": 2 }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(admin_close.status(), StatusCode::OK);
    let closed_json: Value =
        serde_json::from_slice(&to_bytes(admin_close.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(closed_json["status"], "closed");
    assert_eq!(closed_json["itemRev"], 3);
}

#[tokio::test]
async fn openapi_snapshot_read_and_invalid_cursor_or_open_token_guards() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // Open mode rejects session token minting cleanly with 400.
    let open_tok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/sessions/token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "sub": "u1", "displayName": "U1", "capabilities": ["drawing:read"] })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(open_tok.status(), StatusCode::BAD_REQUEST);

    // Invalid cursor / limit=0 return 400 Bad Request.
    let bad_limit = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/openapi/v1/drawings?limit=0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_limit.status(), StatusCode::BAD_REQUEST);

    let bad_cursor = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/openapi/v1/drawings?cursor=not-a-valid-cursor")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_cursor.status(), StatusCode::BAD_REQUEST);

    // Upload a drawing + a 1x1 PNG snapshot, then fetch via `/openapi/v1/drawings/{doc_id}/snapshots/{hash}`.
    let mp = build_dxf_multipart("oa-snap", "snap-doc.dxf", 40.0);
    let up = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=oa-snap",
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up.status(), StatusCode::CREATED);
    let doc_json: Value =
        serde_json::from_slice(&to_bytes(up.into_body(), 128 * 1024).await.unwrap()).unwrap();
    let doc_id = doc_json["docId"].as_str().unwrap();

    // Minimal valid 1x1 red PNG.
    let mut png_bytes = Vec::new();
    {
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([220, 40, 40, 255]));
        img.write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    }
    let snap_up = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/snapshots"))
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(png_bytes.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(snap_up.status(), StatusCode::CREATED);
    let snap_json: Value =
        serde_json::from_slice(&to_bytes(snap_up.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let hash_hex = snap_json["snapshotHashHex"].as_str().unwrap();

    let snap_get = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/openapi/v1/drawings/{doc_id}/snapshots/{hash_hex}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(snap_get.status(), StatusCode::OK);
    assert_eq!(
        snap_get
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    let got_bytes = to_bytes(snap_get.into_body(), 64 * 1024).await.unwrap();
    assert_eq!(got_bytes.as_ref(), png_bytes.as_slice());
}

#[tokio::test]
async fn session_token_minting_enforces_admin_only_watermark_inheritance_exp_cap_and_sub_validation(
) {
    let data_dir = TempDir::new().unwrap();
    let secret = b"xcad-m4d-token-security-secret-32".to_vec();
    let mut cfg = ServerConfig::new(data_dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    // Server watermark_force is FALSE to prove caller identity.watermark_enforced is still inherited!
    cfg.watermark_force = false;
    let app = build_app_router_with_config(cfg).unwrap();

    let now = now_unix_secs();

    // 1. Unscoped non-admin caller (even with ALL 8 workbench capabilities) MUST receive 403 Forbidden.
    let reviewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "reviewer-1".to_string(),
            display_name: "Reviewer One".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        now + 3600,
    )
    .unwrap();
    let rev_mint = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/sessions/token")
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "sub": "victim-reviewer", "capabilities": ["drawing:read"] })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rev_mint.status(), StatusCode::FORBIDDEN);

    // 2. system:admin with watermark_enforced=true & short remaining exp (now + 120) minting with ttlSeconds=600:
    //    - Must inherit watermarkEnforced=true even though body sets watermarkEnforced=false and server watermark_force=false.
    //    - Must cap child exp_unix_secs at parent's exp (now + 120) and report effective ttlSecs <= 120.
    //    - Must honor `ttlSeconds` alias.
    //    - Must reject privilege escalation (minting `system:admin` or any capability caller doesn't hold).
    let parent_exp = now + 120;
    let admin_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "admin-wm".to_string(),
            display_name: "Admin Locked".to_string(),
            role_label: None,
            capabilities: vec![
                Capability::SystemAdmin,
                Capability::DrawingRead,
                Capability::AnnotationReply,
            ],
            watermark_enforced: true,
            doc_scope: None,
        },
        parent_exp,
    )
    .unwrap();
    // 2a. Privilege escalation: minting `system:admin` -> 403 Forbidden!
    let esc_admin = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/sessions/token")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "sub": "child-admin",
                        "capabilities": ["drawing:read", "system:admin"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(esc_admin.status(), StatusCode::FORBIDDEN);

    // 2b. Privilege escalation: minting `drawing:delete` not held by caller -> 403 Forbidden!
    let esc_cap = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/sessions/token")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "sub": "child-deleter",
                        "capabilities": ["drawing:read", "drawing:delete"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(esc_cap.status(), StatusCode::FORBIDDEN);

    // 2c. Valid subset mint succeeds with watermark inheritance & exp cap!
    let child_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/sessions/token")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "sub": "child-viewer-1",
                        "capabilities": ["drawing:read"],
                        "watermarkEnforced": false,
                        "ttlSeconds": 600
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(child_resp.status(), StatusCode::CREATED);
    let child_json: Value =
        serde_json::from_slice(&to_bytes(child_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(child_json["watermarkEnforced"], true);
    assert_eq!(child_json["capabilities"], json!(["drawing:read"]));
    let child_exp = child_json["expiresAtUnixSecs"].as_u64().unwrap();
    assert!(child_exp <= parent_exp);
    assert!(child_json["ttlSecs"].as_u64().unwrap() <= 120);

    // 3. Invalid `sub` (> 128 bytes or containing control chars, including trailing '\n') MUST return 400.
    let long_sub = "a".repeat(129);
    for bad_sub in [
        long_sub.as_str(),
        "victim\n",
        "user\nnewline",
        "user\0nul",
        "   ",
    ] {
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/openapi/v1/sessions/token")
                    .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({ "sub": bad_sub, "capabilities": ["drawing:read"] }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            bad_resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for invalid sub '{bad_sub:?}'"
        );
    }

    // 4. OpenAPI 3.1.0 spec exposes requestBody & responses.*.content['application/json'].schema $refs.
    let spec_resp = app
        .oneshot(
            Request::builder()
                .uri("/openapi/v1/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(spec_resp.status(), StatusCode::OK);
    let spec: Value =
        serde_json::from_slice(&to_bytes(spec_resp.into_body(), 256 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(
        spec["paths"]["/openapi/v1/sessions/token"]["post"]["requestBody"]["content"]
            ["application/json"]["schema"]["$ref"],
        "#/components/schemas/SessionTokenRequest"
    );
    assert_eq!(
        spec["paths"]["/openapi/v1/sessions/token"]["post"]["responses"]["201"]["content"]
            ["application/json"]["schema"]["$ref"],
        "#/components/schemas/SessionTokenResponse"
    );
    assert_eq!(
        spec["paths"]["/openapi/v1/drawings"]["get"]["responses"]["200"]["content"]
            ["application/json"]["schema"]["$ref"],
        "#/components/schemas/PaginatedDrawings"
    );
    assert_eq!(
        spec["paths"]["/openapi/v1/drawings/{docId}/annotations/{annotationId}"]["patch"]
            ["responses"]["409"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ConflictResponse"
    );
    assert_eq!(
        spec["paths"]["/openapi/v1/drawings/{docId}/annotations/{annotationId}/status"]["post"]
            ["responses"]["409"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ConflictResponse"
    );
    assert_eq!(
        spec["components"]["schemas"]["CreateAnnotationRequest"]["required"],
        json!(["kind", "anchorWcs", "geometry"])
    );
    assert_eq!(
        spec["components"]["schemas"]["SessionTokenRequest"]["properties"]["ttlSecs"]["minimum"],
        60
    );
    assert_eq!(
        spec["components"]["schemas"]["SessionTokenRequest"]["properties"]["ttlSecs"]["maximum"],
        3600
    );
    assert!(
        spec["paths"]["/openapi/v1/drawings"]["post"]["requestBody"]["content"]
            ["multipart/form-data"]["schema"]["properties"]["images"]
            .is_object()
    );
}
