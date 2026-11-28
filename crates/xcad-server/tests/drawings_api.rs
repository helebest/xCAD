use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use flate2::read::GzDecoder;
use serde_json::Value;
use std::io::Read;
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_core::{
    compute_xcf_checksum, decode_header_and_raw_chunks, parse_chunks, XcfChunkHeader,
    XcfCompression, XcfHeader, XcfLayoutEntry, XcfMode, XcfScene, XcfSceneHead, XcfStringPool,
};
use xcad_server::{
    auth::{issue_bearer_token, now_unix_secs, AuthMode},
    build_app_router_with_config, ServerConfig,
};

fn build_multipart_body(
    boundary: &str,
    field_name: &str,
    filename: &str,
    content: &[u8],
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[tokio::test]
async fn healthz_and_upload_download_negotiation_and_etag_304() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // GET /healthz
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["status"], "ok");
    assert_eq!(json["xcfVersion"], 1);

    // POST /api/v1/drawings
    let boundary = "xcad-test-boundary-001";
    let dxf_bytes = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let mp = build_multipart_body(boundary, "file", "sample-plan.dxf", dxf_bytes);
    let upload_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(upload_resp.status(), StatusCode::CREATED);
    let upload_json: Value =
        serde_json::from_slice(&to_bytes(upload_resp.into_body(), 1024 * 64).await.unwrap())
            .unwrap();
    let doc_id = upload_json["docId"].as_str().unwrap().to_string();
    let layout_id = upload_json["layouts"][0]["layoutId"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(upload_json["title"], "sample-plan.dxf");
    assert_eq!(upload_json["sourceFormat"], "dxf");

    // GET /api/v1/drawings/{doc_id}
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
        serde_json::from_slice(&to_bytes(detail_resp.into_body(), 1024 * 64).await.unwrap())
            .unwrap();
    assert_eq!(detail_json["docId"], doc_id);
    assert_eq!(detail_json["layouts"][0]["layoutId"], layout_id);

    let xcf_uri = format!("/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf");

    // 1. Accept-Encoding: zstd -> zero-recompress passthrough + ETag suffix -zstd
    let zstd_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&xcf_uri)
                .header(header::ACCEPT_ENCODING, "zstd, gzip")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(zstd_resp.status(), StatusCode::OK);
    assert_eq!(
        zstd_resp
            .headers()
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok()),
        Some("zstd")
    );
    assert_eq!(
        zstd_resp
            .headers()
            .get(header::VARY)
            .and_then(|v| v.to_str().ok()),
        Some("Accept-Encoding")
    );
    let zstd_etag = zstd_resp
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_string();
    assert!(zstd_etag.ends_with("-zstd\""));
    let zstd_bytes = to_bytes(zstd_resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let raw_from_zstd = zstd::stream::decode_all(&zstd_bytes[..]).unwrap();
    let (hdr, scene) = XcfScene::decode(&raw_from_zstd).unwrap();
    assert!(hdr.is_valid());
    assert_eq!(hdr.compression().unwrap(), XcfCompression::Raw);
    assert_eq!(scene.lines.len(), 4);
    // Verify every primitive entity_idx points within scene.entities.
    for l in &scene.lines {
        assert!((l.entity_idx as usize) < scene.entities.len());
    }
    for t in &scene.tris {
        assert!((t.entity_idx as usize) < scene.entities.len());
    }
    for txt in &scene.texts {
        assert!((txt.entity_idx as usize) < scene.entities.len());
    }

    // 304 Not Modified on strong ETag and weak-prefixed W/ ETag
    for inm in [zstd_etag.clone(), format!("W/{zstd_etag}")] {
        let not_mod = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&xcf_uri)
                    .header(header::ACCEPT_ENCODING, "zstd")
                    .header(header::IF_NONE_MATCH, inm)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(not_mod.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(
            not_mod
                .headers()
                .get(header::ETAG)
                .and_then(|v| v.to_str().ok()),
            Some(zstd_etag.as_str())
        );
    }

    // 2. Accept-Encoding: gzip -> streaming gzip + ETag suffix -gzip
    let gzip_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&xcf_uri)
                .header(header::ACCEPT_ENCODING, "gzip")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(gzip_resp.status(), StatusCode::OK);
    assert_eq!(
        gzip_resp
            .headers()
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok()),
        Some("gzip")
    );
    let gzip_etag = gzip_resp
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_string();
    assert!(gzip_etag.ends_with("-gzip\""));
    assert_ne!(gzip_etag, zstd_etag);
    let gzip_bytes = to_bytes(gzip_resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let mut gz = GzDecoder::new(&gzip_bytes[..]);
    let mut raw_from_gzip = Vec::new();
    gz.read_to_end(&mut raw_from_gzip).unwrap();
    assert_eq!(raw_from_gzip, raw_from_zstd);

    // 3. Identity fallback -> no Content-Encoding + ETag suffix -raw
    let raw_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&xcf_uri)
                .header(header::ACCEPT_ENCODING, "identity")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(raw_resp.status(), StatusCode::OK);
    assert!(raw_resp.headers().get(header::CONTENT_ENCODING).is_none());
    let raw_etag = raw_resp
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_string();
    assert!(raw_etag.ends_with("-raw\""));
    let raw_bytes = to_bytes(raw_resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(raw_bytes.as_ref(), raw_from_zstd.as_slice());

    // 404 on unknown drawing/layout
    let missing = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings/nonexistent/layouts/none/xcf")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn multipart_ignores_non_file_fields_and_rejects_missing_file_field() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // (a) Metadata field `note` placed BEFORE `file` part must be skipped; `real.dxf` must be ingested.
    let boundary = "xcad-meta-first-boundary";
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"note\"\r\n\r\n");
    body.extend_from_slice(b"metadata-payload\r\n");
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"real.dxf\"\r\n",
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n");
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let json: Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    assert_eq!(json["title"], "real.dxf");
    assert_eq!(json["sourceFormat"], "dxf");

    // (b) Multipart containing ONLY non-file part (`foo="bar"`) must return 400 Bad Request.
    let only_meta_boundary = "xcad-only-meta-boundary";
    let mut only_meta = Vec::new();
    only_meta.extend_from_slice(format!("--{only_meta_boundary}\r\n").as_bytes());
    only_meta.extend_from_slice(b"Content-Disposition: form-data; name=\"foo\"\r\n\r\n");
    only_meta.extend_from_slice(b"bar\r\n");
    only_meta.extend_from_slice(format!("--{only_meta_boundary}--\r\n").as_bytes());

    let bad_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={only_meta_boundary}"),
                )
                .body(Body::from(only_meta))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    // (c) Malformed XCF1 upload must return 400 and NOT append an orphan slice to vol=1.
    let vol1_path = dir.path().join("packs").join("vol_1_000001.xcpk");
    let vol1_len_before = std::fs::metadata(&vol1_path).unwrap().len();
    let bad_xcf_mp = build_multipart_body("xcad-bad-xcf", "file", "corrupt.xcf", b"XCF1corrupt");
    let bad_xcf_resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=xcad-bad-xcf",
                )
                .body(Body::from(bad_xcf_mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_xcf_resp.status(), StatusCode::BAD_REQUEST);
    let vol1_len_after = std::fs::metadata(&vol1_path).unwrap().len();
    assert_eq!(vol1_len_before, vol1_len_after);
}

#[tokio::test]
async fn xcf_passthrough_preserves_layout_name_and_unknown_chunks() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // Construct a valid XCF v1 Deflate frame with a custom layout name AND an unknown future chunk `EXT9`.
    let mut pool = XcfStringPool::new();
    let (name_off, name_len) = pool.push("Floor-01").unwrap();
    let scene = XcfScene {
        head: XcfSceneHead {
            wcs_extents: [0.0, 0.0, 50.0, 50.0],
            origin_f64: [0.0, 0.0],
            ltscale: 1.0,
            ins_units: 4,
            measurement: 1,
            layout_kind: 0,
            psltscale: 1,
            bg_hint: 0,
            reserved: [0; 6],
        },
        strings: pool.into_bytes(),
        layouts: vec![XcfLayoutEntry {
            extents_f64: [0.0, 0.0, 50.0, 50.0],
            name_off,
            name_len,
            prim_count: 0,
            layout_id: 0,
            is_paper: 0,
            flags: 0,
        }],
        layers: Vec::new(),
        viewports: Vec::new(),
        clip_verts: Vec::new(),
        lines: Vec::new(),
        tris: Vec::new(),
        texts: Vec::new(),
        entities: Vec::new(),
    };
    let base_raw = scene.encode(XcfMode::Compact, XcfCompression::Raw).unwrap();
    let (base_hdr, base_chunks) = decode_header_and_raw_chunks(&base_raw).unwrap();

    let mut extended_chunks = base_chunks.into_owned();
    let custom_tag = *b"EXT9";
    let custom_payload = b"future-ext";
    let custom_hdr = XcfChunkHeader {
        tag: custom_tag,
        payload_len: custom_payload.len() as u32,
    };
    extended_chunks.extend_from_slice(bytemuck::bytes_of(&custom_hdr));
    extended_chunks.extend_from_slice(custom_payload);
    extended_chunks.extend_from_slice(&[0u8; 6]); // align 10 -> 16

    let mut ext_hdr = XcfHeader::new(
        XcfHeader::pack_mode_flags(XcfMode::Compact, XcfCompression::Raw),
        base_hdr.chunk_count + 1,
        extended_chunks.len() as u32,
        0,
    );
    ext_hdr.checksum_xxh3 = compute_xcf_checksum(&ext_hdr, &extended_chunks);
    let mut xcf_with_unknown = Vec::new();
    xcf_with_unknown.extend_from_slice(bytemuck::bytes_of(&ext_hdr));
    xcf_with_unknown.extend_from_slice(&extended_chunks);

    let boundary = "xcad-xcf-passthrough";
    let mp = build_multipart_body(boundary, "file", "floor01.xcf", &xcf_with_unknown);
    let upload_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(upload_resp.status(), StatusCode::CREATED);
    let upload_json: Value =
        serde_json::from_slice(&to_bytes(upload_resp.into_body(), 1024 * 64).await.unwrap())
            .unwrap();
    assert_eq!(upload_json["layouts"][0]["name"], "Floor-01");

    let doc_id = upload_json["docId"].as_str().unwrap();
    let layout_id = upload_json["layouts"][0]["layoutId"].as_str().unwrap();
    let dl_resp = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf"))
                .header(header::ACCEPT_ENCODING, "identity")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    let dl_bytes = to_bytes(dl_resp.into_body(), 1024 * 1024).await.unwrap();
    let (dl_hdr, dl_chunks) = decode_header_and_raw_chunks(&dl_bytes).unwrap();
    let parsed = parse_chunks(&dl_chunks, dl_hdr.chunk_count).unwrap();
    assert!(parsed
        .iter()
        .any(|c| c.tag == custom_tag && c.payload == custom_payload));
}

#[tokio::test]
async fn bearer_auth_cors_preflight_and_error_paths_cover_200_304_400_401_403_404() {
    let dir = TempDir::new().unwrap();
    let secret = b"xcad-test-hmac-secret-key-32bytes!".to_vec();
    let mut config = ServerConfig::new(dir.path());
    config.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    config.max_upload_bytes = 64; // Small cap for fast 413 test
    let app = build_app_router_with_config(config).unwrap();

    // OPTIONS preflight with Authorization request header must NEVER hit 401 and must expose explicit CORS headers.
    let preflight = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/api/v1/drawings")
                .header(header::ORIGIN, "http://localhost:5173")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .header(
                    header::ACCESS_CONTROL_REQUEST_HEADERS,
                    "Authorization, Content-Type, If-None-Match",
                )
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
        Some("Authorization, Content-Type, If-None-Match, Accept")
    );
    assert_eq!(
        preflight
            .headers()
            .get(header::ACCESS_CONTROL_EXPOSE_HEADERS)
            .and_then(|v| v.to_str().ok()),
        Some("ETag")
    );

    // 401 when missing Authorization header
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    assert!(unauth.headers().get(header::WWW_AUTHENTICATE).is_some());

    // 401 on tampered token signature
    let bad_sig = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, "Bearer user.9999999999.deadbeef")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_sig.status(), StatusCode::UNAUTHORIZED);

    // 401 on expired token (with WWW-Authenticate)
    let expired_token =
        issue_bearer_token(&secret, "alice", now_unix_secs().saturating_sub(60)).unwrap();
    let expired = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {expired_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(expired.status(), StatusCode::UNAUTHORIZED);
    assert!(expired.headers().get(header::WWW_AUTHENTICATE).is_some());

    // 403 on insufficient scope (`denied:guest`)
    let forbidden_token =
        issue_bearer_token(&secret, "denied:guest", now_unix_secs() + 3600).unwrap();
    let forbidden = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {forbidden_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // Valid token with dotted email subject (`eng@corp.com`) -> 200 on list
    let valid_token = issue_bearer_token(&secret, "eng@corp.com", now_unix_secs() + 3600).unwrap();
    let ok_list = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {valid_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_list.status(), StatusCode::OK);

    // 400 malformed multipart body
    let bad_upload = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {valid_token}"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=broken-boundary",
                )
                .body(Body::from("not-valid-multipart"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_upload.status(), StatusCode::BAD_REQUEST);

    // 413 oversized file (> max_upload_bytes = 64)
    let boundary = "xcad-oversize-boundary";
    let mp_big = build_multipart_body(boundary, "file", "too-big.dxf", &[b'X'; 128]);
    let too_big = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {valid_token}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(mp_big))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(too_big.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 404 on unknown doc_id
    let not_found = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings/does-not-exist")
                .header(header::AUTHORIZATION, format!("Bearer {valid_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
}
