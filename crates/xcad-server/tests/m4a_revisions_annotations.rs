use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use image::{ImageBuffer, ImageFormat, Rgba};
use serde_json::{json, Value};
use std::io::Cursor;
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_core::{XcfCompression, XcfLayoutEntry, XcfMode, XcfScene, XcfSceneHead, XcfStringPool};
use xcad_server::{
    auth::{
        issue_bearer_token_v2, now_unix_secs, AuthMode, BearerV2Claims, Capability, CapabilitySet,
    },
    build_app_router_with_config, ServerConfig,
};

fn encode_minimal_xcf(layout_name: &str) -> Vec<u8> {
    let mut pool = XcfStringPool::new();
    let (name_off, name_len) = pool.push(layout_name).unwrap();
    let scene = XcfScene {
        head: XcfSceneHead {
            wcs_extents: [0.0, 0.0, 100.0, 100.0],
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
            extents_f64: [0.0, 0.0, 100.0, 100.0],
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
        images: Vec::new(),
        tiles: Vec::new(),
        search_runs: Vec::new(),
        char_boxes: Vec::new(),
    };
    scene.encode(XcfMode::Compact, XcfCompression::Raw).unwrap()
}

fn build_dxf_multipart(boundary: &str, filename: &str, dxf: &[u8]) -> Vec<u8> {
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

fn make_sample_png(r: u8, g: u8, b: u8) -> Vec<u8> {
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_pixel(16, 12, Rgba([r, g, b, 255]));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

#[tokio::test]
async fn multi_revision_upload_history_and_historical_query() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let dxf_v1 = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n5\r\n100\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n100.0\r\n21\r\n0.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let dxf_v2 = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n5\r\n100\r\n8\r\n0\r\n10\r\n50.0\r\n20\r\n0.0\r\n11\r\n150.0\r\n21\r\n0.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";

    // Upload V1
    let mp1 = build_dxf_multipart("rev-v1", "floor.dxf", dxf_v1);
    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=rev-v1")
                .body(Body::from(mp1))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::CREATED);
    let j1: Value =
        serde_json::from_slice(&to_bytes(r1.into_body(), 1024 * 64).await.unwrap()).unwrap();
    let doc_id = j1["docId"].as_str().unwrap().to_string();
    let rev1_id = j1["revId"].as_str().unwrap().to_string();
    assert_eq!(j1["revNo"], 1);

    // Upload V2 revision under same doc_id
    let mp2 = build_dxf_multipart("rev-v2", "floor_v2.dxf", dxf_v2);
    let r2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions"))
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=rev-v2")
                .body(Body::from(mp2))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::CREATED);
    let j2: Value =
        serde_json::from_slice(&to_bytes(r2.into_body(), 1024 * 64).await.unwrap()).unwrap();
    let rev2_id = j2["revId"].as_str().unwrap().to_string();
    assert_eq!(j2["revNo"], 2);
    assert_ne!(rev1_id, rev2_id);

    // List revisions -> [V2, V1]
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
    assert_eq!(revs_resp.status(), StatusCode::OK);
    let revs: Value =
        serde_json::from_slice(&to_bytes(revs_resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    let arr = revs.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["revId"], rev2_id);
    assert_eq!(arr[0]["revNo"], 2);
    assert_eq!(arr[1]["revId"], rev1_id);
    assert_eq!(arr[1]["revNo"], 1);

    // Query historical V1 via ?revId= AND via /revisions/{rev_id}
    for uri in [
        format!("/api/v1/drawings/{doc_id}?revId={rev1_id}"),
        format!("/api/v1/drawings/{doc_id}/revisions/{rev1_id}"),
    ] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(&uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "failed GET {uri}");
        let detail: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
        assert_eq!(detail["revId"], rev1_id);
        assert_eq!(detail["revNo"], 1);
    }
}

#[tokio::test]
async fn bookmarks_vol3_snapshots_annotations_role_matrix_409_and_a09_clear() {
    let dir = TempDir::new().unwrap();
    let secret = b"xcad-m4a-rev-ann-secret-32-bytes".to_vec();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let app = build_app_router_with_config(cfg).unwrap();
    let exp = now_unix_secs() + 3600;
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
        exp,
    )
    .unwrap();
    let designer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "des-1".to_string(),
            display_name: "Designer".to_string(),
            role_label: Some("结构设计".to_string()),
            capabilities: vec![
                Capability::DrawingRead,
                Capability::AnnotationCreate,
                Capability::AnnotationReply,
            ],
            watermark_enforced: false,
            doc_scope: None,
        },
        exp,
    )
    .unwrap();
    let reviewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "rev-lead".to_string(),
            display_name: "Lead Reviewer".to_string(),
            role_label: Some("总图校审".to_string()),
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        exp,
    )
    .unwrap();

    let dxf = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n5\r\n1A\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n100.0\r\n21\r\n0.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let mut docs = Vec::new();
    for name in ["doc_a.dxf", "doc_b.dxf"] {
        let mp = build_dxf_multipart("bnd-x", name, dxf);
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/drawings")
                    .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                    .header(header::CONTENT_TYPE, "multipart/form-data; boundary=bnd-x")
                    .body(Body::from(mp))
                    .unwrap(),
            )
            .await
            .unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
        docs.push((
            body["docId"].as_str().unwrap().to_string(),
            body["revId"].as_str().unwrap().to_string(),
            body["layouts"][0]["layoutId"].as_str().unwrap().to_string(),
        ));
    }
    let (doc_a, rev_a, lay_a) = &docs[0];
    let (doc_b, _, _) = &docs[1];

    // 1. Upload PNG snapshot into vol=3 for doc_a; verify doc_a reads it with ETag/304 and doc_b gets 404.
    let png = make_sample_png(255, 0, 128);
    let snap_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_a}/snapshots"))
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(png.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(snap_resp.status(), StatusCode::CREATED);
    let snap_json: Value =
        serde_json::from_slice(&to_bytes(snap_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let snap_hex = snap_json["snapshotHashHex"].as_str().unwrap().to_string();
    assert_eq!(snap_hex.len(), 16);
    assert_eq!(snap_json["width"], 16);
    assert_eq!(snap_json["height"], 12);

    let get_snap = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_a}/snapshots/{snap_hex}"))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_snap.status(), StatusCode::OK);
    let etag = get_snap
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(
        to_bytes(get_snap.into_body(), 64 * 1024)
            .await
            .unwrap()
            .as_ref(),
        png.as_slice()
    );

    let not_mod = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_a}/snapshots/{snap_hex}"))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .header(header::IF_NONE_MATCH, etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(not_mod.status(), StatusCode::NOT_MODIFIED);

    // Cross-doc isolation: doc_b cannot fetch doc_a's snapshot!
    let cross_snap = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_b}/snapshots/{snap_hex}"))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_snap.status(), StatusCode::NOT_FOUND);

    // 2. Bookmarks CRUD + missing bookmark:manage blocked (403).
    let viewer_bm = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_a}/bookmarks"))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"layoutName":"Model","title":"Blocked","bboxWcs":[0,0,10,10]})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(viewer_bm.status(), StatusCode::FORBIDDEN);

    let create_bm = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_a}/bookmarks"))
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"layoutName":"Model","title":"Core Area","bboxWcs":[0,0,100,50]})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_bm.status(), StatusCode::CREATED);
    let bm_json: Value =
        serde_json::from_slice(&to_bytes(create_bm.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let bm_id = bm_json["bookmarkId"].as_str().unwrap().to_string();

    let list_bm = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/drawings/{doc_a}/bookmarks?layoutName=Model"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_bm.status(), StatusCode::OK);
    let bms: Value =
        serde_json::from_slice(&to_bytes(list_bm.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(bms.as_array().unwrap().len(), 1);

    let del_bm = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_a}/bookmarks/{bm_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_bm.status(), StatusCode::OK);

    // 3. Create annotation as reviewer with 64-bit entityHandleHex > 2^53.
    let create_ann = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_a}/annotations"))
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "revId": rev_a,
                        "layoutName": "Model",
                        "kind": "leader-arrow",
                        "anchorMode": "entity",
                        "entityHandleHex": "f00000000000001a",
                        "viewportId": 0,
                        "entityGeomHash32": 12345,
                        "entityBboxWcs": [0.0, 0.0, 100.0, 0.0],
                        "anchorWcs": [50.0, 0.0],
                        "geometry": {"points": [[50.0, 0.0], [70.0, 20.0]]},
                        "style": {"color": "red", "lineWidth": 2},
                        "contentText": "Relocate wall",
                        "severity": "major",
                        "assignee": "des-1"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_ann.status(), StatusCode::CREATED);
    let ann1: Value =
        serde_json::from_slice(&to_bytes(create_ann.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    let ann_id = ann1["annotationId"].as_str().unwrap().to_string();
    assert_eq!(ann1["entityHandleHex"], "f00000000000001a");
    assert_eq!(ann1["authorRole"], "总图校审");
    assert_eq!(ann1["itemRev"], 1);

    // List by layoutId resolves layoutName cleanly!
    let list_by_lid = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/drawings/{doc_a}/annotations?layoutId={lay_a}"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_by_lid.status(), StatusCode::OK);
    let list_arr: Value =
        serde_json::from_slice(&to_bytes(list_by_lid.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(list_arr.as_array().unwrap().len(), 1);

    // 4. Capability matrix checks:
    // Designer (annotation:create + annotation:reply, no annotation:manage) CANNOT close (403) or edit others' geometry (403).
    let des_close = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_a}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"baseRev": 1, "patch": {"status": "closed"}}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(des_close.status(), StatusCode::FORBIDDEN);

    let des_edit_other = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_a}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"baseRev": 1, "patch": {"contentText": "Hijack"}}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(des_edit_other.status(), StatusCode::FORBIDDEN);

    // Designer CAN reply with statusTransition = "resolved" (201), advancing itemRev -> 2!
    let des_reply = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/{doc_a}/annotations/{ann_id}/replies"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"body": "Updated in CAD", "statusTransition": "resolved"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(des_reply.status(), StatusCode::CREATED);
    let rep_json: Value =
        serde_json::from_slice(&to_bytes(des_reply.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(rep_json["annotation"]["status"], "resolved");
    assert_eq!(rep_json["annotation"]["itemRev"], 2);
    assert_eq!(rep_json["reply"]["authorRole"], "结构设计");

    // 5. Optimistic merge + 409 Conflict:
    // Reviewer with stale baseRev=1 binds snapshotHashHex -> disjoint field, 200 OK (itemRev -> 3)!
    let bind_snap = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_a}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"baseRev": 1, "patch": {"snapshotHashHex": snap_hex}}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bind_snap.status(), StatusCode::OK);
    let ann3: Value =
        serde_json::from_slice(&to_bytes(bind_snap.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(ann3["itemRev"], 3);
    assert_eq!(ann3["snapshotHashHex"], snap_hex);

    // Reviewer with stale baseRev=1 tries to set status="closed" (conflicts with rev 2!) -> 409!
    let conflict_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_a}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"baseRev": 1, "patch": {"status": "closed"}}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);
    let conf_json: Value = serde_json::from_slice(
        &to_bytes(conflict_resp.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(conf_json["conflictingFields"][0], "status");
    assert_eq!(conf_json["latest"]["itemRev"], 3);

    // 6. A-09 batch clear: without annotation:manage gets 403; with annotation:manage without confirm header gets 400; with confirm header gets 200!
    let des_clear = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!(
                    "/api/v1/drawings/{doc_a}/annotations?layoutName=Model"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {designer_tok}"))
                .header("X-XCad-Confirm-Clear", "true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(des_clear.status(), StatusCode::FORBIDDEN);

    let no_confirm = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!(
                    "/api/v1/drawings/{doc_a}/annotations?layoutName=Model"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_confirm.status(), StatusCode::BAD_REQUEST);

    let ok_clear = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!(
                    "/api/v1/drawings/{doc_a}/annotations?layoutName=Model"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header("X-XCad-Confirm-Clear", "true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_clear.status(), StatusCode::OK);
    let clear_json: Value =
        serde_json::from_slice(&to_bytes(ok_clear.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(clear_json["deletedCount"], 1);
}

#[tokio::test]
async fn audit_regression_app_json_400_bounds_reply_409_tombstones_and_layout_checks() {
    let dir = TempDir::new().unwrap();
    let secret = b"xcad-m4a-audit-reg-secret-32byte".to_vec();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let app = build_app_router_with_config(cfg).unwrap();
    let exp = now_unix_secs() + 3600;
    let rev_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "rev-1".to_string(),
            display_name: "Reviewer".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        exp,
    )
    .unwrap();
    let des_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "des-1".to_string(),
            display_name: "Designer".to_string(),
            role_label: None,
            capabilities: vec![
                Capability::DrawingRead,
                Capability::AnnotationCreate,
                Capability::AnnotationReply,
            ],
            watermark_enforced: false,
            doc_scope: None,
        },
        exp,
    )
    .unwrap();

    // Upload V1 (layout "SheetV1") and V2 (layout "SheetV2") under the same doc so historical
    // revision default-layout selection is genuinely distinct from latest revision!
    let xcf_v1 = encode_minimal_xcf("SheetV1");
    let xcf_v2 = encode_minimal_xcf("SheetV2");
    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=reg-1")
                .body(Body::from(build_dxf_multipart("reg-1", "a.xcf", &xcf_v1)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::CREATED);
    let j1: Value =
        serde_json::from_slice(&to_bytes(r1.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let doc_id = j1["docId"].as_str().unwrap().to_string();
    let rev1_id = j1["revId"].as_str().unwrap().to_string();
    let lay1_id = j1["layouts"][0]["layoutId"].as_str().unwrap().to_string();

    let r2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions"))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=reg-2")
                .body(Body::from(build_dxf_multipart(
                    "reg-2", "a_v2.xcf", &xcf_v2,
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::CREATED);
    let j2: Value =
        serde_json::from_slice(&to_bytes(r2.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let rev2_id = j2["revId"].as_str().unwrap().to_string();

    // 1a. Non-JSON Content-Type returns structured 415 Unsupported Media Type.
    let bad_ct = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_ct.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // 1b. Malformed JSON / missing required field returns structured 400 ApiError (never plain 422).
    let bad_json = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{not-valid-json"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_json.status(), StatusCode::BAD_REQUEST);
    let bad_body: Value =
        serde_json::from_slice(&to_bytes(bad_json.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(bad_body["error"], "bad_request");

    // 2. Bookmarks list with nonexistent explicit layoutId returns 404.
    let bad_bm = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/bookmarks?layoutId=lay-missing"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_bm.status(), StatusCode::NOT_FOUND);

    // 3. Snapshot upload to nonexistent doc returns 404 without writing to vol=3.
    let png = make_sample_png(10, 20, 30);
    let bad_snap = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings/doc-nonexistent/snapshots")
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(png))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_snap.status(), StatusCode::NOT_FOUND);
    assert!(
        !dir.path().join("packs").join("vol_3_000001.xcpk").exists(),
        "nonexistent doc snapshot upload must not append to packs/vol_3_000001.xcpk"
    );

    // 4. Create annotation: mismatched layoutId + revId returns 400.
    let mismatch_rev = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "revId": rev2_id,
                        "layoutId": lay1_id,
                        "kind": "text",
                        "anchorWcs": [10.0, 20.0],
                        "geometry": {"params": [10.0, 20.0, 30.0, 30.0, 0.0]},
                        "style": {},
                        "contentText": "Mismatch"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mismatch_rev.status(), StatusCode::BAD_REQUEST);
    let mismatch_body: Value =
        serde_json::from_slice(&to_bytes(mismatch_rev.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert!(
        mismatch_body["message"]
            .as_str()
            .unwrap_or("")
            .contains("does not match layoutId"),
        "unexpected mismatch body: {mismatch_body}"
    );

    // 5. Create annotation: caller without annotation:manage cannot pre-create with status = "closed" (403).
    let des_closed = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::AUTHORIZATION, format!("Bearer {des_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "revId": rev1_id,
                        "layoutName": "Model",
                        "kind": "text",
                        "anchorWcs": [10.0, 20.0],
                        "geometry": {"params": [10.0, 20.0, 30.0, 30.0, 0.0]},
                        "style": {},
                        "contentText": "Cannot pre-close",
                        "status": "closed"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(des_closed.status(), StatusCode::FORBIDDEN);

    // 6. Create valid annotation (revId-only defaults layoutName from rev1), then test baseRev bounds + reply 409!
    let created = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "revId": rev1_id,
                        "kind": "text",
                        "anchorWcs": [10.0, 20.0],
                        "geometry": {"params": [10.0, 20.0, 30.0, 30.0, 0.0]},
                        "style": {},
                        "contentText": "Check bolt"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let ann: Value =
        serde_json::from_slice(&to_bytes(created.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let ann_id = ann["annotationId"].as_str().unwrap().to_string();
    assert_eq!(
        ann["layoutName"], "SheetV1",
        "revId-only create must default layoutName from rev1 (SheetV1), not latest rev2 (SheetV2)"
    );

    // PATCH with baseRev == 0 -> 400; future baseRev == 99 -> 409.
    let zero_patch = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"baseRev": 0, "patch": {"contentText": "bad"}}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(zero_patch.status(), StatusCode::BAD_REQUEST);

    let future_patch = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"baseRev": 99, "patch": {"contentText": "future"}}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(future_patch.status(), StatusCode::CONFLICT);

    // Advance status via PATCH (itemRev -> 2, field_revs.status = 2).
    let adv = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"baseRev": 1, "patch": {"status": "resolved"}}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(adv.status(), StatusCode::OK);

    // Reply with baseRev == 0 -> 400.
    let zero_reply = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations/{ann_id}/replies"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"body": "bad base", "baseRev": 0, "statusTransition": "closed"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(zero_reply.status(), StatusCode::BAD_REQUEST);

    // Reply with stale baseRev == 1 attempting statusTransition -> 409 Conflict (no reply inserted!).
    let stale_reply = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations/{ann_id}/replies"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"body": "stale close", "baseRev": 1, "statusTransition": "closed"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stale_reply.status(), StatusCode::CONFLICT);
    let stale_json: Value =
        serde_json::from_slice(&to_bytes(stale_reply.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(stale_json["conflictingFields"][0], "status");
    assert_eq!(stale_json["latest"]["replies"].as_array().unwrap().len(), 0);

    // 7. Unknown targetRevId on GET annotations returns 404.
    let bad_target = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations?targetRevId=rev-does-not-exist"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_target.status(), StatusCode::NOT_FOUND);

    // 8. Soft-delete annotation -> unauthorized designer gets 403, authorized manager gets 409 { deleted: true }!
    let del = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del.status(), StatusCode::OK);

    let des_patch_deleted = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {des_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"baseRev": 2, "patch": {"contentText": "hijack"}}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(des_patch_deleted.status(), StatusCode::FORBIDDEN);

    let rev_patch_deleted = app
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {rev_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"baseRev": 2, "patch": {"contentText": "after delete"}}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rev_patch_deleted.status(), StatusCode::CONFLICT);
    let tomb_json: Value = serde_json::from_slice(
        &to_bytes(rev_patch_deleted.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(tomb_json["deleted"], true);
}

#[tokio::test]
async fn photo_pin_17th_kind_attachments_snapshot_auth_and_openapi_schema() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // Seed two drawings so we can test cross-doc snapshot authorization on attachments.
    let dxf = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n5\r\n100\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n100.0\r\n21\r\n0.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let up1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=p1")
                .body(Body::from(build_dxf_multipart("p1", "site_a.dxf", dxf)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up1.status(), StatusCode::CREATED);
    let doc1: Value =
        serde_json::from_slice(&to_bytes(up1.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let doc1_id = doc1["docId"].as_str().unwrap().to_string();

    let up2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=p2")
                .body(Body::from(build_dxf_multipart("p2", "site_b.dxf", dxf)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up2.status(), StatusCode::CREATED);
    let doc2: Value =
        serde_json::from_slice(&to_bytes(up2.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let doc2_id = doc2["docId"].as_str().unwrap().to_string();

    // Upload a real PNG snapshot on doc1 (VolumeKind::Snapshot).
    let png_bytes = make_sample_png(220, 40, 40);
    let snap_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc1_id}/snapshots"))
                .header("X-XCad-User-Sub", "rev-1")
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from(png_bytes))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(snap_resp.status(), StatusCode::CREATED);
    let snap_json: Value =
        serde_json::from_slice(&to_bytes(snap_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let snap_hex = snap_json["snapshotHashHex"].as_str().unwrap().to_string();

    // 1. Reject unsafe javascript: imageUrl in attachments (400).
    let bad_url = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc1_id}/annotations"))
                .header("X-XCad-User-Sub", "rev-1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "kind": "photo-pin",
                        "anchorWcs": [512000.0, 3450000.0],
                        "geometry": {"params": [512000.0, 3450000.0, 16.0]},
                        "attachments": [{"imageUrl": "javascript:alert(1)"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_url.status(), StatusCode::BAD_REQUEST);

    // 2. Reject cross-doc snapshot reference on doc2 (400).
    let cross_doc = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc2_id}/annotations"))
                .header("X-XCad-User-Sub", "rev-1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "kind": "photo-pin",
                        "anchorWcs": [10.0, 20.0],
                        "geometry": {"params": [10.0, 20.0, 12.0]},
                        "attachments": [{"snapshotHashHex": snap_hex}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_doc.status(), StatusCode::BAD_REQUEST);

    // 3. Create photo-pin annotation on doc1 with both snapshotHashHex (hydrated imageUrl) and external imageUrl.
    let create_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc1_id}/annotations"))
                .header("X-XCad-User-Sub", "rev-1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "kind": "photo-pin",
                        "anchorWcs": [512000.0, 3450000.0],
                        "geometry": {"params": [512000.0, 3450000.0, 16.0]},
                        "contentText": "Site rebar splice check",
                        "attachments": [
                            {"snapshotHashHex": snap_hex, "caption": "On-site snapshot"},
                            {"imageUrl": "https://cdn.example.com/site-photo-2.jpg", "caption": "Wide shot"}
                        ]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let created: Value =
        serde_json::from_slice(&to_bytes(create_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(created["kind"], "photo-pin");
    let ann_id = created["annotationId"].as_str().unwrap().to_string();
    let atts = created["attachments"].as_array().unwrap();
    assert_eq!(atts.len(), 2);
    assert_eq!(atts[0]["snapshotHashHex"], snap_hex);
    assert_eq!(
        atts[0]["imageUrl"],
        format!("/api/v1/drawings/{doc1_id}/snapshots/{snap_hex}")
    );
    assert_eq!(atts[0]["caption"], "On-site snapshot");
    assert_eq!(
        atts[1]["imageUrl"],
        "https://cdn.example.com/site-photo-2.jpg"
    );

    // 4. PATCH attachments cleanly increments itemRev and persists on GET.
    let patch_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc1_id}/annotations/{ann_id}"))
                .header("X-XCad-User-Sub", "rev-1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "baseRev": 1,
                        "patch": {
                            "attachments": [
                                {"snapshotHashHex": snap_hex, "caption": "Verified after fix"}
                            ]
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(patch_resp.status(), StatusCode::OK);
    let patched: Value =
        serde_json::from_slice(&to_bytes(patch_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(patched["itemRev"], 2);
    assert_eq!(patched["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(patched["attachments"][0]["caption"], "Verified after fix");
    assert_eq!(patched["fieldRevs"]["snapshot"], 2);

    // 4b. GET -> PATCH round-trip with unchanged hydrated attachments MUST be idempotent
    // (must NOT bump itemRev or fieldRevs.snapshot, including /openapi/v1 derived URL form).
    let get_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc1_id}/annotations/{ann_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    let fetched: Value =
        serde_json::from_slice(&to_bytes(get_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(
        fetched["attachments"][0]["imageUrl"],
        format!("/api/v1/drawings/{doc1_id}/snapshots/{snap_hex}")
    );

    let noop_patch = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc1_id}/annotations/{ann_id}"))
                .header("X-XCad-User-Sub", "rev-1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "baseRev": 2,
                        "patch": {
                            "attachments": fetched["attachments"]
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(noop_patch.status(), StatusCode::OK);
    let noop_json: Value =
        serde_json::from_slice(&to_bytes(noop_patch.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(
        noop_json["itemRev"], 2,
        "unchanged GET->PATCH hydrated attachments must not bump itemRev"
    );
    assert_eq!(
        noop_json["fieldRevs"]["snapshot"], 2,
        "unchanged GET->PATCH hydrated attachments must not bump fieldRevs.snapshot"
    );

    // Also verify /openapi/v1 derived URL canonicalization does not bump itemRev.
    let noop_openapi_patch = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc1_id}/annotations/{ann_id}"))
                .header("X-XCad-User-Sub", "rev-1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "baseRev": 2,
                        "patch": {
                            "attachments": [{
                                "snapshotHashHex": snap_hex,
                                "imageUrl": format!("/openapi/v1/drawings/{doc1_id}/snapshots/{snap_hex}"),
                                "caption": "Verified after fix"
                            }]
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(noop_openapi_patch.status(), StatusCode::OK);
    let noop_oa_json: Value = serde_json::from_slice(
        &to_bytes(noop_openapi_patch.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(noop_oa_json["itemRev"], 2);
    assert_eq!(noop_oa_json["fieldRevs"]["snapshot"], 2);

    // 5. OpenAPI 3.1.0 schema advertises photo-pin and AnnotationAttachment.
    let oa_resp = app
        .oneshot(
            Request::builder()
                .uri("/openapi/v1/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(oa_resp.status(), StatusCode::OK);
    let oa: Value =
        serde_json::from_slice(&to_bytes(oa_resp.into_body(), 512 * 1024).await.unwrap()).unwrap();
    assert!(oa["components"]["schemas"]["AnnotationAttachment"].is_object());
    let kinds = oa["components"]["schemas"]["Annotation"]["properties"]["kind"]["enum"]
        .as_array()
        .unwrap();
    assert_eq!(kinds.len(), 17);
    assert!(kinds.iter().any(|v| v == "photo-pin"));
    assert_eq!(
        oa["components"]["schemas"]["Annotation"]["properties"]["attachments"]["items"]["$ref"],
        "#/components/schemas/AnnotationAttachment"
    );
}
