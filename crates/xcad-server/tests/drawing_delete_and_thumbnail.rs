use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use image::{ImageBuffer, ImageFormat, Rgba};
use serde_json::Value;
use std::io::Cursor;
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_server::{
    auth::{
        issue_bearer_token_v2, now_unix_secs, AuthMode, BearerV2Claims, Capability, CapabilitySet,
    },
    build_app_router_with_config, ServerConfig,
};

fn build_dxf_multipart(boundary: &str, filename: &str) -> Vec<u8> {
    let dxf = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n100.0\r\n21\r\n0.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    build_multipart_field(boundary, "file", filename, "application/octet-stream", dxf)
}

fn build_multipart_field(
    boundary: &str,
    field_name: &str,
    filename: &str,
    content_type: &str,
    payload: &[u8],
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(format!("Content-Type: {content_type}\r\n\r\n").as_bytes());
    body.extend_from_slice(payload);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn encode_test_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let img = ImageBuffer::from_pixel(width, height, Rgba(rgba));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

#[tokio::test]
async fn thumbnail_put_get_etag_validation_and_delete_drawing_lifecycle() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // 1. Upload drawing via POST /api/v1/drawings
    let mp = build_dxf_multipart("bnd-thumb-1", "site-plan.dxf");
    let up = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=bnd-thumb-1",
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up.status(), StatusCode::CREATED);
    let up_json: Value =
        serde_json::from_slice(&to_bytes(up.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let doc_id = up_json["docId"].as_str().unwrap().to_string();
    assert!(up_json.get("thumbnailUrl").is_none());

    // 2. GET thumbnail before upload -> 404
    let miss_thumb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}/thumbnail"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(miss_thumb.status(), StatusCode::NOT_FOUND);

    // 3. Invalid PNG bytes -> 400 Bad Request
    let bad_png = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/v1/drawings/{doc_id}/thumbnail"))
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(b"not-a-valid-png".to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_png.status(), StatusCode::BAD_REQUEST);

    // 4. Oversized payload (> 2 MiB) -> 413 Payload Too Large
    let huge = vec![0u8; 2 * 1024 * 1024 + 16];
    let too_big = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/v1/drawings/{doc_id}/thumbnail"))
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(huge))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(too_big.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 5. PNG exceeding 2048px dimension -> 400 Bad Request
    let oversized_dim_png = encode_test_png(2049, 4, [10, 20, 30, 255]);
    let bad_dim = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/v1/drawings/{doc_id}/thumbnail"))
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(oversized_dim_png))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_dim.status(), StatusCode::BAD_REQUEST);

    // 6. Valid raw PNG PUT -> 200 OK with docId, thumbnailHashHex, thumbnailUrl
    let png1 = encode_test_png(320, 200, [24, 27, 34, 255]);
    let put_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/v1/drawings/{doc_id}/thumbnail"))
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(png1.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_resp.status(), StatusCode::OK);
    let put_json: Value =
        serde_json::from_slice(&to_bytes(put_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(put_json["docId"], doc_id);
    let hash1 = put_json["thumbnailHashHex"].as_str().unwrap().to_string();
    assert_eq!(hash1.len(), 16);
    let expected_url1 = format!("/api/v1/drawings/{doc_id}/thumbnail?v={hash1}");
    assert_eq!(put_json["thumbnailUrl"], expected_url1);

    // 7. List & detail DTOs expose thumbnailUrl
    let list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json: Value =
        serde_json::from_slice(&to_bytes(list_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(list_json[0]["thumbnailUrl"], expected_url1);

    let detail_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(detail_resp.status(), StatusCode::OK);
    let detail_json: Value =
        serde_json::from_slice(&to_bytes(detail_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(detail_json["thumbnailUrl"], expected_url1);

    // 8. GET thumbnail returns PNG bytes, ETag, Cache-Control; If-None-Match -> 304
    let get_thumb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&expected_url1)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_thumb.status(), StatusCode::OK);
    assert_eq!(
        get_thumb
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    assert_eq!(
        get_thumb
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("private, max-age=3600")
    );
    let etag1 = get_thumb
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_string();
    assert_eq!(etag1, format!("\"{hash1}\""));
    let got_bytes = to_bytes(get_thumb.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(got_bytes.as_ref(), png1.as_slice());

    let not_mod = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&expected_url1)
                .header(header::IF_NONE_MATCH, &etag1)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(not_mod.status(), StatusCode::NOT_MODIFIED);

    // 9. Multipart PUT updates thumbnail to a new hash
    let png2 = encode_test_png(160, 100, [245, 158, 11, 255]);
    let mp_thumb = build_multipart_field("bnd-mp-t", "thumbnail", "thumb.png", "image/png", &png2);
    let put_mp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/v1/drawings/{doc_id}/thumbnail"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=bnd-mp-t",
                )
                .body(Body::from(mp_thumb))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_mp.status(), StatusCode::OK);
    let put_mp_json: Value =
        serde_json::from_slice(&to_bytes(put_mp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let hash2 = put_mp_json["thumbnailHashHex"].as_str().unwrap();
    assert_ne!(hash2, hash1);

    // 10. DELETE /api/v1/drawings/{doc_id} -> 204, second DELETE -> 404, list empty
    let del1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del1.status(), StatusCode::NO_CONTENT);

    let del2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del2.status(), StatusCode::NOT_FOUND);

    let gone_detail = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(gone_detail.status(), StatusCode::NOT_FOUND);

    let gone_thumb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}/thumbnail"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(gone_thumb.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn delete_and_thumbnail_enforce_bearer_auth_roles_and_doc_scope() {
    let dir = TempDir::new().unwrap();
    let secret = b"xcad-delete-thumb-secret-32bytes".to_vec();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let app = build_app_router_with_config(cfg).unwrap();

    let unscoped_reviewer = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "rev-1".to_string(),
            display_name: "Reviewer".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        now_unix_secs() + 3600,
    )
    .unwrap();
    let viewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "view-1".to_string(),
            display_name: "Viewer".to_string(),
            role_label: None,
            capabilities: vec![Capability::DrawingRead],
            watermark_enforced: false,
            doc_scope: None,
        },
        now_unix_secs() + 3600,
    )
    .unwrap();

    // Upload two drawings as unscoped reviewer.
    let mut ids = Vec::new();
    for name in ["a.dxf", "b.dxf"] {
        let mp = build_dxf_multipart("bnd-sec", name);
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/drawings")
                    .header(header::AUTHORIZATION, format!("Bearer {unscoped_reviewer}"))
                    .header(
                        header::CONTENT_TYPE,
                        "multipart/form-data; boundary=bnd-sec",
                    )
                    .body(Body::from(mp))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let j: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
        ids.push(j["docId"].as_str().unwrap().to_string());
    }
    let doc_a = &ids[0];
    let doc_b = &ids[1];

    let scoped_reviewer = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "scoped-1".to_string(),
            display_name: "Scoped Reviewer".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: Some(doc_a.clone()),
        },
        now_unix_secs() + 3600,
    )
    .unwrap();

    let png = encode_test_png(64, 40, [52, 211, 153, 255]);

    // Unauthenticated requests -> 401
    for (method, uri) in [
        (Method::DELETE, format!("/api/v1/drawings/{doc_a}")),
        (Method::PUT, format!("/api/v1/drawings/{doc_a}/thumbnail")),
        (Method::GET, format!("/api/v1/drawings/{doc_a}/thumbnail")),
    ] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }

    // Viewer cannot PUT thumbnail or DELETE drawing -> 403
    let viewer_put = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/v1/drawings/{doc_a}/thumbnail"))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(png.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(viewer_put.status(), StatusCode::FORBIDDEN);

    let viewer_del = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_a}"))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(viewer_del.status(), StatusCode::FORBIDDEN);

    // Scoped reviewer CAN upload thumbnail for doc_a, CANNOT upload/read for doc_b, and CANNOT DELETE doc_a!
    let scoped_put_a = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/v1/drawings/{doc_a}/thumbnail"))
                .header(header::AUTHORIZATION, format!("Bearer {scoped_reviewer}"))
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(png.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(scoped_put_a.status(), StatusCode::OK);

    let scoped_put_b = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/v1/drawings/{doc_b}/thumbnail"))
                .header(header::AUTHORIZATION, format!("Bearer {scoped_reviewer}"))
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(png.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(scoped_put_b.status(), StatusCode::FORBIDDEN);

    let scoped_del_a = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_a}"))
                .header(header::AUTHORIZATION, format!("Bearer {scoped_reviewer}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(scoped_del_a.status(), StatusCode::FORBIDDEN);

    // Viewer CAN GET thumbnail for doc_a once uploaded; scoped reviewer CANNOT GET doc_b.
    let viewer_get_a = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_a}/thumbnail"))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(viewer_get_a.status(), StatusCode::OK);

    let scoped_get_b = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_b}/thumbnail"))
                .header(header::AUTHORIZATION, format!("Bearer {scoped_reviewer}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(scoped_get_b.status(), StatusCode::FORBIDDEN);

    // Unscoped reviewer CAN DELETE doc_a -> 204
    let ok_del = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_a}"))
                .header(header::AUTHORIZATION, format!("Bearer {unscoped_reviewer}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_del.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn file_size_bytes_persists_backfills_on_restart_and_delete_revision_rolls_back_safely() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let dxf_v1 = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n100.0\r\n21\r\n0.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let dxf_v2 = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n200.0\r\n21\r\n0.0\r\n0\r\nLINE\r\n8\r\n0\r\n10\r\n200.0\r\n20\r\n0.0\r\n11\r\n200.0\r\n21\r\n150.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    assert_ne!(dxf_v1.len(), dxf_v2.len());

    // 1. Upload V1 -> fileSizeBytes matches dxf_v1.len() across POST, list, detail, revisions, and openapi list.
    let mp1 = build_multipart_field(
        "bnd-fs-1",
        "file",
        "tower-v1.dxf",
        "application/octet-stream",
        dxf_v1,
    );
    let up1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=bnd-fs-1",
                )
                .body(Body::from(mp1))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up1.status(), StatusCode::CREATED);
    let j1: Value =
        serde_json::from_slice(&to_bytes(up1.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let doc_id = j1["docId"].as_str().unwrap().to_string();
    let rev1_id = j1["revId"].as_str().unwrap().to_string();
    assert_eq!(j1["fileSizeBytes"], dxf_v1.len() as u64);

    let list_v1 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let list_v1_json: Value =
        serde_json::from_slice(&to_bytes(list_v1.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(list_v1_json[0]["fileSizeBytes"], dxf_v1.len() as u64);

    let openapi_list = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/openapi/v1/drawings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(openapi_list.status(), StatusCode::OK);
    let openapi_json: Value =
        serde_json::from_slice(&to_bytes(openapi_list.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(
        openapi_json["items"][0]["fileSizeBytes"],
        dxf_v1.len() as u64
    );

    // Deleting the sole revision V1 -> 409 Conflict.
    let del_sole = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions/{rev1_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_sole.status(), StatusCode::CONFLICT);

    // 2. Upload V2 -> fileSizeBytes updates to dxf_v2.len() for latest while V1 keeps dxf_v1.len().
    let mp2 = build_multipart_field(
        "bnd-fs-2",
        "file",
        "tower-v2.dxf",
        "application/octet-stream",
        dxf_v2,
    );
    let up2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=bnd-fs-2",
                )
                .body(Body::from(mp2))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up2.status(), StatusCode::CREATED);
    let j2: Value =
        serde_json::from_slice(&to_bytes(up2.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let rev2_id = j2["revId"].as_str().unwrap().to_string();
    assert_eq!(j2["revNo"], 2);
    assert_eq!(j2["fileSizeBytes"], dxf_v2.len() as u64);

    let revs_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}/revisions"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let revs_json: Value =
        serde_json::from_slice(&to_bytes(revs_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(revs_json[0]["revId"], rev2_id);
    assert_eq!(revs_json[0]["fileSizeBytes"], dxf_v2.len() as u64);
    assert_eq!(revs_json[1]["revId"], rev1_id);
    assert_eq!(revs_json[1]["fileSizeBytes"], dxf_v1.len() as u64);

    let hist_v1 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}?revId={rev1_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let hist_v1_json: Value =
        serde_json::from_slice(&to_bytes(hist_v1.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(hist_v1_json["fileSizeBytes"], dxf_v1.len() as u64);

    // 3. Roll back unconfirmed V2 via DELETE /api/v1/drawings/{doc_id}/revisions/{rev2_id} -> 204!
    let del_v2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions/{rev2_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_v2.status(), StatusCode::NO_CONTENT);

    // Second DELETE returns 404 Not Found.
    let del_v2_again = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions/{rev2_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_v2_again.status(), StatusCode::NOT_FOUND);

    // Drawing latestRevId and fileSizeBytes reverted cleanly to V1.
    let detail_after_rb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let detail_rb_json: Value = serde_json::from_slice(
        &to_bytes(detail_after_rb.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(detail_rb_json["revId"], rev1_id);
    assert_eq!(detail_rb_json["fileSizeBytes"], dxf_v1.len() as u64);

    // 4. Upload V2 again, attach an annotation on it, then DELETE must fail with 409 Conflict.
    let mp2b = build_multipart_field(
        "bnd-fs-2b",
        "file",
        "tower-v2b.dxf",
        "application/octet-stream",
        dxf_v2,
    );
    let up2b = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=bnd-fs-2b",
                )
                .body(Body::from(mp2b))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up2b.status(), StatusCode::CREATED);
    let j2b: Value =
        serde_json::from_slice(&to_bytes(up2b.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let rev2b_id = j2b["revId"].as_str().unwrap().to_string();

    let create_ann = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "revId": rev2b_id,
                        "layoutName": "Model",
                        "kind": "text",
                        "anchorMode": "manual_wcs",
                        "anchorWcs": [10.0, 20.0],
                        "geometry": { "point": [10.0, 20.0] },
                        "style": { "stroke": "#ef4444" },
                        "contentText": "Referenced on V2"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_ann.status(), StatusCode::CREATED);

    let del_referenced = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions/{rev2b_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_referenced.status(), StatusCode::CONFLICT);

    // 5. Seed a legacy revision with `source_raw_len: None` pointing to a real PackStore slice,
    //    then restart the server -> auto-backfills `fileSizeBytes` from the 32-byte XCPK header!
    drop(app);
    {
        let repo = xcad_storage::StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        let pack = xcad_storage::PackStore::open(dir.path().join("packs")).unwrap();
        let legacy_src = pack
            .append_raw(xcad_storage::VolumeKind::Source, dxf_v1)
            .unwrap();
        repo.insert_document_bundle_v3(
            &xcad_storage::NewDocumentInput {
                doc_id: "doc-legacy-null-size".to_string(),
                title: "legacy-null-size.dxf".to_string(),
                created_at_ms: i64::MAX - 10,
            },
            &xcad_storage::NewRevisionInput {
                rev_id: "rev-legacy-null-size".to_string(),
                doc_id: "doc-legacy-null-size".to_string(),
                rev_no: 1,
                source_sha256: "legacy-sha".to_string(),
                source_format: "dxf".to_string(),
                source_vol_seq: legacy_src.vol_seq,
                source_offset: legacy_src.offset,
                source_stored_len: legacy_src.stored_len,
                source_raw_len: None,
                status: "ready".to_string(),
                created_at_ms: i64::MAX - 10,
            },
            &[],
            &[],
            &[],
            &[],
            &[],
        )
        .unwrap();
    }
    let restarted = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();
    let list_after_restart = restarted
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_after_restart.status(), StatusCode::OK);
    let restarted_json: Value = serde_json::from_slice(
        &to_bytes(list_after_restart.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    let legacy_entry = restarted_json
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["docId"] == "doc-legacy-null-size")
        .expect("legacy document must appear in list after restart");
    assert_eq!(legacy_entry["fileSizeBytes"], dxf_v1.len() as u64);
}

#[tokio::test]
async fn delete_revision_enforces_bearer_auth_roles_and_doc_scope() {
    let dir = TempDir::new().unwrap();
    let secret = b"xcad-del-rev-secret-32-bytes-key".to_vec();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let app = build_app_router_with_config(cfg).unwrap();

    let reviewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "rev-1".to_string(),
            display_name: "Reviewer".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        now_unix_secs() + 3600,
    )
    .unwrap();
    let viewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "view-1".to_string(),
            display_name: "Viewer".to_string(),
            role_label: None,
            capabilities: vec![Capability::DrawingRead],
            watermark_enforced: false,
            doc_scope: None,
        },
        now_unix_secs() + 3600,
    )
    .unwrap();

    let mp1 = build_dxf_multipart("bnd-auth-1", "a.dxf");
    let up1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=bnd-auth-1",
                )
                .body(Body::from(mp1))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up1.status(), StatusCode::CREATED);
    let doc_a =
        serde_json::from_slice::<Value>(&to_bytes(up1.into_body(), 64 * 1024).await.unwrap())
            .unwrap()["docId"]
            .as_str()
            .unwrap()
            .to_string();

    let scoped_other_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "scoped-other".to_string(),
            display_name: "Other Scope".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: Some("doc-other".to_string()),
        },
        now_unix_secs() + 3600,
    )
    .unwrap();
    let scoped_same_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "scoped-a".to_string(),
            display_name: "Same Scope".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: Some(doc_a.clone()),
        },
        now_unix_secs() + 3600,
    )
    .unwrap();

    // Scoped token for doc_a uploads V2.
    let mp2 = build_dxf_multipart("bnd-auth-2", "a-v2.dxf");
    let up2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_a}/revisions"))
                .header(header::AUTHORIZATION, format!("Bearer {scoped_same_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=bnd-auth-2",
                )
                .body(Body::from(mp2))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up2.status(), StatusCode::CREATED);
    let rev2 =
        serde_json::from_slice::<Value>(&to_bytes(up2.into_body(), 64 * 1024).await.unwrap())
            .unwrap()["revId"]
            .as_str()
            .unwrap()
            .to_string();

    // Unauthenticated -> 401
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_a}/revisions/{rev2}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Viewer -> 403
    let viewer_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_a}/revisions/{rev2}"))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(viewer_res.status(), StatusCode::FORBIDDEN);

    // Wrong doc_scope -> 403
    let wrong_scope = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_a}/revisions/{rev2}"))
                .header(header::AUTHORIZATION, format!("Bearer {scoped_other_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_scope.status(), StatusCode::FORBIDDEN);

    // Matching doc_scope reviewer rolls back V2 -> 204 No Content
    let ok_scoped = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_a}/revisions/{rev2}"))
                .header(header::AUTHORIZATION, format!("Bearer {scoped_same_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_scoped.status(), StatusCode::NO_CONTENT);
}
