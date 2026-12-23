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

fn build_dxf_multipart(boundary: &str, filename: &str) -> Vec<u8> {
    let dxf = "0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n100.0\r\n21\r\n50.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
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
async fn openapi_spec_declares_annotation_delete_operation() {
    let dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: b"xcad-openapi-ann-delete-spec-32!".to_vec(),
    };
    let app = build_app_router_with_config(cfg).unwrap();

    let resp = app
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
    let delete_op =
        &spec["paths"]["/openapi/v1/drawings/{docId}/annotations/{annotationId}"]["delete"];
    assert!(
        delete_op.is_object(),
        "OpenAPI 3.1 spec must declare DELETE under /openapi/v1/drawings/{{docId}}/annotations/{{annotationId}}"
    );
    assert!(delete_op["summary"].is_string());

    let params = delete_op["parameters"].as_array().unwrap();
    assert!(params
        .iter()
        .any(|p| p["name"] == "docId" && p["in"] == "path" && p["required"] == true));
    assert!(params
        .iter()
        .any(|p| p["name"] == "annotationId" && p["in"] == "path" && p["required"] == true));

    let responses = delete_op["responses"].as_object().unwrap();
    for code in ["204", "401", "403", "404", "409"] {
        assert!(
            responses.contains_key(code),
            "DELETE annotation OpenAPI spec missing response code {code}"
        );
    }
    assert_eq!(
        responses["401"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ApiError"
    );
    assert_eq!(
        responses["403"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ApiError"
    );
    assert_eq!(
        responses["404"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ApiError"
    );
    assert_eq!(
        responses["409"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ConflictResponse"
    );
}

#[tokio::test]
async fn openapi_delete_annotation_enforces_bearer_scope_ownership_and_soft_delete_lifecycle() {
    let dir = TempDir::new().unwrap();
    let secret = b"xcad-openapi-ann-delete-flow-32!".to_vec();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let app = build_app_router_with_config(cfg).unwrap();
    let exp = now_unix_secs() + 3600;

    let admin_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "admin-1".to_string(),
            display_name: "Host Admin".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        exp,
    )
    .unwrap();

    // 1. Upload two drawings (`doc_a` and `doc_b`) via /openapi/v1/drawings.
    let mut doc_ids = Vec::new();
    for name in ["doc-a.dxf", "doc-b.dxf"] {
        let mp = build_dxf_multipart("oa-del-bnd", name);
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/openapi/v1/drawings")
                    .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                    .header(
                        header::CONTENT_TYPE,
                        "multipart/form-data; boundary=oa-del-bnd",
                    )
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
    let doc_a = &doc_ids[0];
    let doc_b = &doc_ids[1];

    let designer_a_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "designer-a".to_string(),
            display_name: "Designer A".to_string(),
            role_label: Some("设计方".to_string()),
            capabilities: vec![
                Capability::DrawingRead,
                Capability::AnnotationCreate,
                Capability::AnnotationReply,
            ],
            watermark_enforced: false,
            doc_scope: Some(doc_a.clone()),
        },
        exp,
    )
    .unwrap();
    let designer_b_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "designer-b".to_string(),
            display_name: "Designer B".to_string(),
            role_label: Some("设计方".to_string()),
            capabilities: vec![
                Capability::DrawingRead,
                Capability::AnnotationCreate,
                Capability::AnnotationReply,
            ],
            watermark_enforced: false,
            doc_scope: Some(doc_a.clone()),
        },
        exp,
    )
    .unwrap();
    let viewer_a_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "viewer-a".to_string(),
            display_name: "Viewer A".to_string(),
            role_label: None,
            capabilities: vec![Capability::DrawingRead],
            watermark_enforced: false,
            doc_scope: Some(doc_a.clone()),
        },
        exp,
    )
    .unwrap();
    let other_doc_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "admin-b".to_string(),
            display_name: "Scoped Admin B".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: Some(doc_b.clone()),
        },
        exp,
    )
    .unwrap();

    // 2. Create two annotations on `doc_a` authored by `designer-a`.
    let mut ann_ids = Vec::new();
    for idx in 0..2 {
        let create_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/openapi/v1/drawings/{doc_a}/annotations"))
                    .header(header::AUTHORIZATION, format!("Bearer {designer_a_tok}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "layoutName": "Model",
                            "kind": "text",
                            "anchorMode": "manual_wcs",
                            "anchorWcs": [10.0 + (idx as f64) * 5.0, 20.0],
                            "geometry": { "x": 10.0, "y": 20.0, "fontSize": 14.0 },
                            "style": { "color": "red", "lineWidth": 2.0 },
                            "contentText": format!("Delete target {idx}")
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
    let ann_1 = &ann_ids[0];
    let ann_2 = &ann_ids[1];

    // 3. Unauthenticated and invalid Bearer token -> 401 Unauthorized.
    let no_auth = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/openapi/v1/drawings/{doc_a}/annotations/{ann_1}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_auth.status(), StatusCode::UNAUTHORIZED);

    let bad_auth = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/openapi/v1/drawings/{doc_a}/annotations/{ann_1}"))
                .header(header::AUTHORIZATION, "Bearer invalid.token.signature")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_auth.status(), StatusCode::UNAUTHORIZED);

    // 4. Mismatched doc_scope, viewer role, and non-author designer -> 403 Forbidden.
    for (label, token) in [
        ("mismatched doc_scope", &other_doc_tok),
        ("viewer role", &viewer_a_tok),
        ("non-author designer", &designer_b_tok),
    ] {
        let forbidden = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri(format!("/openapi/v1/drawings/{doc_a}/annotations/{ann_1}"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            forbidden.status(),
            StatusCode::FORBIDDEN,
            "expected 403 for {label}"
        );
    }

    // 5. Happy path: author designer deletes own annotation -> 204 No Content with empty body.
    let del_own = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/openapi/v1/drawings/{doc_a}/annotations/{ann_1}"))
                .header(header::AUTHORIZATION, format!("Bearer {designer_a_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_own.status(), StatusCode::NO_CONTENT);
    let del_body = to_bytes(del_own.into_body(), 1024).await.unwrap();
    assert!(
        del_body.is_empty(),
        "204 No Content must have an empty body"
    );

    // 6. GET after delete, repeat DELETE, and missing annotation ID -> 404 Not Found.
    let get_after = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/openapi/v1/drawings/{doc_a}/annotations/{ann_1}"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_after.status(), StatusCode::NOT_FOUND);

    let repeat_del = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/openapi/v1/drawings/{doc_a}/annotations/{ann_1}"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(repeat_del.status(), StatusCode::NOT_FOUND);

    let missing_del = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!(
                    "/openapi/v1/drawings/{doc_a}/annotations/non-existent-ann-id"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_del.status(), StatusCode::NOT_FOUND);

    // 7. Post-delete tombstone mutation edge case: PATCH soft-deleted annotation -> 409 Conflict (`deleted: true`).
    let patch_deleted = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/openapi/v1/drawings/{doc_a}/annotations/{ann_1}"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "baseRev": 1,
                        "patch": { "contentText": "stale edit after delete" }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(patch_deleted.status(), StatusCode::CONFLICT);
    let conflict_json: Value = serde_json::from_slice(
        &to_bytes(patch_deleted.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(conflict_json["deleted"], true);

    // 8. Admin can delete another author's annotation -> 204 No Content.
    let admin_del = app
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/openapi/v1/drawings/{doc_a}/annotations/{ann_2}"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(admin_del.status(), StatusCode::NO_CONTENT);
}
