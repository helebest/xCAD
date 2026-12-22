use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use proptest::prelude::*;
use serde_json::{json, Value};
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_core::{
    XcfCompression, XcfEntityRecord, XcfLayoutEntry, XcfMode, XcfScene, XcfSceneHead, XcfStringPool,
};
use xcad_server::{
    build_app_router_with_config,
    drift::{
        build_entity_index, classify_annotation_drift, extract_entity_snapshots_from_xcf,
        translate_geometry_json, DriftState, EntitySnapshot,
    },
    ServerConfig,
};
use xcad_storage::{NewLayoutTileInput, NewLayoutV3Input, NewRevisionInput, StorageRepo};

fn encode_xcf_with_entities(
    layout_name: &str,
    origin_f64: [f64; 2],
    entities: Vec<XcfEntityRecord>,
    is_paper: bool,
) -> Vec<u8> {
    let mut pool = XcfStringPool::new();
    let (name_off, name_len) = pool.push(layout_name).unwrap();
    let scene = XcfScene {
        head: XcfSceneHead {
            wcs_extents: [
                origin_f64[0] - 1000.0,
                origin_f64[1] - 1000.0,
                origin_f64[0] + 1000.0,
                origin_f64[1] + 1000.0,
            ],
            origin_f64,
            ltscale: 1.0,
            ins_units: 4,
            measurement: 1,
            layout_kind: u8::from(is_paper),
            psltscale: 1,
            bg_hint: 0,
            reserved: [0; 6],
        },
        strings: pool.into_bytes(),
        layouts: vec![XcfLayoutEntry {
            extents_f64: [0.0, 0.0, 1000.0, 1000.0],
            name_off,
            name_len,
            prim_count: 0,
            layout_id: 0,
            is_paper: u8::from(is_paper),
            flags: 0,
        }],
        layers: Vec::new(),
        viewports: Vec::new(),
        clip_verts: Vec::new(),
        lines: Vec::new(),
        tris: Vec::new(),
        texts: Vec::new(),
        entities,
        images: Vec::new(),
        tiles: Vec::new(),
        search_runs: Vec::new(),
        char_boxes: Vec::new(),
    };
    scene.encode(XcfMode::Compact, XcfCompression::Raw).unwrap()
}

fn build_xcf_multipart(boundary: &str, filename: &str, xcf: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(xcf);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[test]
fn five_state_drift_multi_insert_viewport_origin_shift_and_text_edit() {
    // 50 identical INSERT block instances sharing handle = 0x500, spaced 100 units apart;
    // ONLY instance #17 shifts by (18.5, -7.25) in V2, while HEAD.origin_f64 ALSO shifts by +100_000.0!
    let origin_v1 = [1000.0, 2000.0];
    let origin_v2 = [101_000.0, 102_000.0];
    let mut v2_entities = Vec::new();
    for i in 0..50usize {
        let base_x = (i as f64) * 100.0;
        let (dx, dy) = if i == 17 { (18.5, -7.25) } else { (0.0, 0.0) };
        let wcs = [
            origin_v1[0] + base_x + dx,
            origin_v1[1] + dy,
            origin_v1[0] + base_x + 20.0 + dx,
            origin_v1[1] + 10.0 + dy,
        ];
        v2_entities.push(XcfEntityRecord {
            handle: 0x500,
            bbox_rte: [
                (wcs[0] - origin_v2[0]) as f32,
                (wcs[1] - origin_v2[1]) as f32,
                (wcs[2] - origin_v2[0]) as f32,
                (wcs[3] - origin_v2[1]) as f32,
            ],
            geom_hash32: 0xAABB_0001,
            layer_id: 0,
            entity_kind: 1,
            viewport_id: 0,
        });
    }

    // In-place text edit ("DN100" -> "DN200"): same bbox, different geom_hash32, inside viewport_id = 2!
    v2_entities.push(XcfEntityRecord {
        handle: 0x777,
        bbox_rte: [
            (origin_v1[0] + 50.0 - origin_v2[0]) as f32,
            (origin_v1[1] + 50.0 - origin_v2[1]) as f32,
            (origin_v1[0] + 90.0 - origin_v2[0]) as f32,
            (origin_v1[1] + 62.0 - origin_v2[1]) as f32,
        ],
        geom_hash32: 0x2222_0200, // changed from 0x2222_0100
        layer_id: 0,
        entity_kind: 3,
        viewport_id: 2,
    });

    let xcf_v2 = encode_xcf_with_entities("Model", origin_v2, v2_entities, false);
    let snaps = extract_entity_snapshots_from_xcf(&xcf_v2).unwrap();
    let idx = build_entity_index(snaps);

    // Instance #10 did not move -> intact despite 100,000-unit origin shift!
    let prev_10 = [
        origin_v1[0] + 1000.0,
        origin_v1[1],
        origin_v1[0] + 1020.0,
        origin_v1[1] + 10.0,
    ];
    let d10 = classify_annotation_drift(
        "entity",
        0x500,
        0,
        0xAABB_0001,
        Some(prev_10),
        1020.0,
        &idx,
        "rev-2",
    );
    assert_eq!(d10.state, DriftState::Intact);

    // Instance #17 moved by (18.5, -7.25) -> moved with accurate Layout-World delta!
    let prev_17 = [
        origin_v1[0] + 1700.0,
        origin_v1[1],
        origin_v1[0] + 1720.0,
        origin_v1[1] + 10.0,
    ];
    let d17 = classify_annotation_drift(
        "entity",
        0x500,
        0,
        0xAABB_0001,
        Some(prev_17),
        1720.0,
        &idx,
        "rev-2",
    );
    assert_eq!(d17.state, DriftState::Moved);
    let delta = d17.suggested_delta_wcs.unwrap();
    assert!((delta[0] - 18.5).abs() < 0.02, "dx={}", delta[0]);
    assert!((delta[1] - (-7.25)).abs() < 0.02, "dy={}", delta[1]);

    // Text entity 0x777 in viewport 2 edited in place -> reshaped!
    let prev_txt = [
        origin_v1[0] + 50.0,
        origin_v1[1] + 50.0,
        origin_v1[0] + 90.0,
        origin_v1[1] + 62.0,
    ];
    let d_txt = classify_annotation_drift(
        "entity",
        0x777,
        2,
        0x2222_0100,
        Some(prev_txt),
        90.0,
        &idx,
        "rev-2",
    );
    assert_eq!(d_txt.state, DriftState::Reshaped);

    // Missing entity -> missing_entity
    let d_miss =
        classify_annotation_drift("entity", 0x999, 0, 0x1, Some(prev_10), 100.0, &idx, "rev-2");
    assert_eq!(d_miss.state, DriftState::MissingEntity);

    // Manual WCS -> manual_wcs
    let d_man = classify_annotation_drift("manual_wcs", 0, 0, 0, None, 1.0, &idx, "rev-2");
    assert_eq!(d_man.state, DriftState::ManualWcs);
}

#[tokio::test]
async fn end_to_end_drift_reanchor_and_building_tile_guard() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // Upload V1 XCF with entity handle 0x100 at [0, 0, 40, 20] in paper viewport 1.
    let xcf_v1 = encode_xcf_with_entities(
        "Sheet1",
        [0.0, 0.0],
        vec![XcfEntityRecord {
            handle: 0x100,
            bbox_rte: [0.0, 0.0, 40.0, 20.0],
            geom_hash32: 0x1111_0001,
            layer_id: 0,
            entity_kind: 1,
            viewport_id: 1,
        }],
        true,
    );
    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=d-v1")
                .body(Body::from(build_xcf_multipart(
                    "d-v1",
                    "sheet.xcf",
                    &xcf_v1,
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::CREATED);
    let j1: Value =
        serde_json::from_slice(&to_bytes(r1.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let doc_id = j1["docId"].as_str().unwrap().to_string();
    let rev1_id = j1["revId"].as_str().unwrap().to_string();

    // Create entity-anchored annotation on V1.
    let c_ann = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "revId": rev1_id,
                        "layoutName": "Sheet1",
                        "kind": "leader-arrow",
                        "anchorMode": "entity",
                        "entityHandleHex": "0000000000000100",
                        "viewportId": 1,
                        "entityGeomHash32": 0x1111_0001u32,
                        "entityBboxWcs": [0.0, 0.0, 40.0, 20.0],
                        "anchorWcs": [20.0, 10.0],
                        "geometry": {"points": [[20.0, 10.0], [50.0, 35.0]]},
                        "style": {"color": "red"},
                        "contentText": "Move duct"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(c_ann.status(), StatusCode::CREATED);
    let ann1: Value =
        serde_json::from_slice(&to_bytes(c_ann.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let ann_id = ann1["annotationId"].as_str().unwrap().to_string();

    // Upload V2 where entity 0x100 shifted by (+30.0, -15.0) in Layout World.
    let xcf_v2 = encode_xcf_with_entities(
        "Sheet1",
        [0.0, 0.0],
        vec![XcfEntityRecord {
            handle: 0x100,
            bbox_rte: [30.0, -15.0, 70.0, 5.0],
            geom_hash32: 0x1111_0001,
            layer_id: 0,
            entity_kind: 1,
            viewport_id: 1,
        }],
        true,
    );
    let r2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions"))
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=d-v2")
                .body(Body::from(build_xcf_multipart(
                    "d-v2",
                    "sheet_v2.xcf",
                    &xcf_v2,
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::CREATED);
    let j2: Value =
        serde_json::from_slice(&to_bytes(r2.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let rev2_id = j2["revId"].as_str().unwrap().to_string();

    // Query annotations with ?targetRevId=rev2 -> drift.state == "moved", delta == [30.0, -15.0]
    let list_v2 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations?layoutName=Sheet1&targetRevId={rev2_id}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_v2.status(), StatusCode::OK);
    let arr: Value =
        serde_json::from_slice(&to_bytes(list_v2.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(arr[0]["drift"]["state"], "moved");
    assert_eq!(arr[0]["drift"]["driftPending"], false);
    let delta = arr[0]["drift"]["suggestedDeltaWcs"].as_array().unwrap();
    assert!((delta[0].as_f64().unwrap() - 30.0).abs() < 1e-5);
    assert!((delta[1].as_f64().unwrap() - (-15.0)).abs() < 1e-5);

    // Reanchor onto rev2: createdRevId stays rev1, anchoredRevId becomes rev2, points shift by (+30, -15)!
    let re = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations/{ann_id}/reanchor"
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"targetRevId": rev2_id, "baseRev": 1}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(re.status(), StatusCode::OK);
    let ann_re: Value =
        serde_json::from_slice(&to_bytes(re.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(ann_re["createdRevId"], rev1_id);
    assert_eq!(ann_re["anchoredRevId"], rev2_id);
    assert_eq!(ann_re["itemRev"], 2);
    assert!((ann_re["anchorWcs"][0].as_f64().unwrap() - 50.0).abs() < 1e-5);
    assert!((ann_re["anchorWcs"][1].as_f64().unwrap() - (-5.0)).abs() < 1e-5);
    assert!((ann_re["geometry"]["points"][1][0].as_f64().unwrap() - 80.0).abs() < 1e-5);
    assert!((ann_re["geometry"]["points"][1][1].as_f64().unwrap() - 20.0).abs() < 1e-5);

    // Re-query drift on rev2 -> now `intact`!
    let after_re = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations?layoutName=Sheet1&targetRevId={rev2_id}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let arr2: Value =
        serde_json::from_slice(&to_bytes(after_re.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(arr2[0]["drift"]["state"], "intact");

    // Building secondary layout / building tile guard -> driftPending == true!
    let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
    let rev3_id = "rev-building-3";
    repo.insert_revision_bundle_v3(
        &doc_id,
        &NewRevisionInput {
            rev_id: rev3_id.to_string(),
            doc_id: doc_id.clone(),
            rev_no: 3,
            source_sha256: "sha-3".to_string(),
            source_format: "dxf".to_string(),
            source_vol_seq: 1,
            source_offset: 0,
            source_stored_len: 10,
            source_raw_len: Some(10),
            status: "ready".to_string(),
            created_at_ms: 9_999,
        },
        &[NewLayoutV3Input {
            layout_id: "lay-b3".to_string(),
            rev_id: rev3_id.to_string(),
            layout_index: 0,
            name: "Sheet1".to_string(),
            is_paper: true,
            xcf_vol_seq: 0,
            xcf_offset: 0,
            xcf_stored_len: 0,
            xcf_raw_len: 0,
            etag: String::new(),
            prim_count: 0,
            xcf_mode: 1,
            tile_count: 1,
            conversion_state: "building".to_string(),
            layout_generation: 1,
            search_vol_seq: 0,
            search_offset: 0,
            search_stored_len: 0,
            search_raw_len: 0,
            search_etag: String::new(),
            encoder_version: 2,
        }],
        &[NewLayoutTileInput {
            layout_id: "lay-b3".to_string(),
            tile_id: 0,
            rev_id: rev3_id.to_string(),
            hilbert_code: 0,
            bbox_rte: [0.0, 0.0, 10.0, 10.0],
            xcf_vol_seq: 0,
            xcf_offset: 0,
            xcf_stored_len: 0,
            xcf_raw_len: 0,
            etag_xxh3: 1,
            prim_count: 1,
            state: "building".to_string(),
        }],
        &[],
        &[],
        &[],
    )
    .unwrap();

    let pending_resp = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations?layoutName=Sheet1&targetRevId={rev3_id}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pending_resp.status(), StatusCode::OK);
    let pending_arr: Value =
        serde_json::from_slice(&to_bytes(pending_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(pending_arr[0]["drift"]["driftPending"], true);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn p16_five_state_drift_exhaustive_and_reanchor_residual_under_1e5(
        cx in -5000.0f64..5000.0,
        cy in -5000.0f64..5000.0,
        w in 1.0f64..500.0,
        h in 1.0f64..500.0,
        dx in -200.0f64..200.0,
        dy in -200.0f64..200.0,
        dw in -20.0f64..20.0,
        dh in -20.0f64..20.0,
        same_hash in any::<bool>(),
        viewport_id in 0u8..=4,
    ) {
        let prev_bbox = [cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5];
        let cand_w = (w + dw).max(0.1);
        let cand_h = (h + dh).max(0.1);
        let cand_cx = cx + dx;
        let cand_cy = cy + dy;
        let cand_bbox = [
            cand_cx - cand_w * 0.5,
            cand_cy - cand_h * 0.5,
            cand_cx + cand_w * 0.5,
            cand_cy + cand_h * 0.5,
        ];
        let prev_hash = 0x1234_5678u32;
        let cand_hash = if same_hash { prev_hash } else { prev_hash ^ 1 };

        let snap = EntitySnapshot {
            handle: 0x42,
            viewport_id,
            geom_hash32: cand_hash,
            bbox_wcs: cand_bbox,
            max_rte_abs: 100.0,
        };
        let idx = build_entity_index(vec![snap]);
        let diag = classify_annotation_drift(
            "entity",
            0x42,
            viewport_id,
            prev_hash,
            Some(prev_bbox),
            100.0,
            &idx,
            "rev-target",
        );

        let d = dx.hypot(dy);
        let eps_pos = 2e-3f64;
        let eps_size = 4e-3f64;
        let size_eq = (cand_w - w).abs() <= eps_size && (cand_h - h).abs() <= eps_size;

        if d <= eps_pos && size_eq && same_hash {
            prop_assert_eq!(diag.state, DriftState::Intact);
        } else if d > eps_pos && size_eq {
            prop_assert_eq!(diag.state, DriftState::Moved);
            let delta = diag.suggested_delta_wcs.unwrap();
            let geom = format!(r#"{{"points":[[{cx},{cy}]]}}"#);
            let moved_geom = translate_geometry_json("polyline", &geom, delta).unwrap();
            let parsed: Value = serde_json::from_str(&moved_geom).unwrap();
            let rx = (parsed["points"][0][0].as_f64().unwrap() - cand_cx).abs();
            let ry = (parsed["points"][0][1].as_f64().unwrap() - cand_cy).abs();
            prop_assert!(rx < 1e-5 && ry < 1e-5, "residual too large: ({rx}, {ry})");
        } else {
            prop_assert_eq!(diag.state, DriftState::Reshaped);
        }
    }
}

#[test]
fn translate_geometry_json_covers_all_16_markup_kinds_and_rejects_untranslatable() {
    let delta = [10.0, -5.0];
    let cases: Vec<(&str, Vec<f64>, Vec<f64>)> = vec![
        // text: [x0, y0, x1, y1, bordered] -> (0,1),(2,3)
        (
            "text",
            vec![1.0, 2.0, 21.0, 12.0, 1.0],
            vec![11.0, -3.0, 31.0, 7.0, 1.0],
        ),
        // leader-arrow: [arrow_size, shoulder_len, x0, y0, ...] -> pairs from index 2
        (
            "leader-arrow",
            vec![12.0, 18.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            vec![12.0, 18.0, 11.0, -3.0, 13.0, -1.0, 15.0, 1.0],
        ),
        // leader-ortho: [arrow_size, shoulder_len, x0, y0, x1, y1] -> (2,3),(4,5)
        (
            "leader-ortho",
            vec![12.0, 18.0, 1.0, 2.0, 5.0, 6.0],
            vec![12.0, 18.0, 11.0, -3.0, 15.0, 1.0],
        ),
        // rev-cloud-rect: [chord_len, x0, y0, x1, y1] -> (1,2),(3,4)
        (
            "rev-cloud-rect",
            vec![4.5, 0.0, 0.0, 20.0, 10.0],
            vec![4.5, 10.0, -5.0, 30.0, 5.0],
        ),
        // rev-cloud-poly: [chord_len, x0, y0, ...] -> pairs from index 1
        (
            "rev-cloud-poly",
            vec![4.5, 0.0, 0.0, 20.0, 0.0, 20.0, 10.0],
            vec![4.5, 10.0, -5.0, 30.0, -5.0, 30.0, 5.0],
        ),
        // rev-cloud-leader: [chord_len, arrow_size, shoulder_len, x0, y0, x1, y1, lx, ly] -> from index 3
        (
            "rev-cloud-leader",
            vec![4.5, 8.0, 15.0, 0.0, 0.0, 20.0, 10.0, 25.0, 15.0],
            vec![4.5, 8.0, 15.0, 10.0, -5.0, 30.0, 5.0, 35.0, 10.0],
        ),
        // line, rect, polyline, polygon: [x0, y0, ...] -> pairs from index 0
        (
            "line",
            vec![0.0, 0.0, 50.0, 50.0],
            vec![10.0, -5.0, 60.0, 45.0],
        ),
        // arrow: [arrow_size, x0, y0, x1, y1] -> (1,2),(3,4)
        (
            "arrow",
            vec![10.0, 0.0, 0.0, 50.0, 50.0],
            vec![10.0, 10.0, -5.0, 60.0, 45.0],
        ),
        (
            "polyline",
            vec![0.0, 0.0, 10.0, 20.0, 30.0, 40.0],
            vec![10.0, -5.0, 20.0, 15.0, 40.0, 35.0],
        ),
        (
            "rect",
            vec![1.0, 2.0, 3.0, 4.0],
            vec![11.0, -3.0, 13.0, -1.0],
        ),
        // circle, ellipse, stamp -> ONLY (0,1)
        ("circle", vec![5.0, 6.0, 25.0], vec![15.0, 1.0, 25.0]),
        (
            "ellipse",
            vec![5.0, 6.0, 25.0, 12.0],
            vec![15.0, 1.0, 25.0, 12.0],
        ),
        (
            "polygon",
            vec![0.0, 0.0, 10.0, 0.0, 5.0, 10.0],
            vec![10.0, -5.0, 20.0, -5.0, 15.0, 5.0],
        ),
        // highlighter, freehand: [scalar0, x0, y0, ...] -> pairs from index 1
        (
            "highlighter",
            vec![14.0, 2.0, 3.0, 4.0, 5.0],
            vec![14.0, 12.0, -2.0, 14.0, 0.0],
        ),
        (
            "freehand",
            vec![1.5, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0],
            vec![1.5, 12.0, -2.0, 14.0, 0.0, 16.0, 2.0],
        ),
        (
            "stamp",
            vec![100.0, 200.0, 40.0, 0.25, 2.0],
            vec![110.0, 195.0, 40.0, 0.25, 2.0],
        ),
    ];

    for (kind, input, expected) in cases {
        let geom = json!({ "params": input }).to_string();
        let moved = translate_geometry_json(kind, &geom, delta)
            .unwrap_or_else(|e| panic!("kind={kind} failed: {e}"));
        let parsed: Value = serde_json::from_str(&moved).unwrap();
        let out: Vec<f64> = parsed["params"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        assert_eq!(out, expected, "kind={kind} params mismatch");
    }

    // Untranslatable geometry with non-zero delta MUST return Err!
    let err = translate_geometry_json("line", "{}", delta).unwrap_err();
    assert!(err.contains("no translatable coordinates"), "err={err}");

    // Partial, non-numeric, or wrong-arity/parity params MUST return Err!
    assert!(translate_geometry_json("line", r#"{"params":[0.0,0.0,10.0,null]}"#, delta).is_err());
    assert!(translate_geometry_json("line", r#"{"params":[0.0,0.0,10.0]}"#, delta).is_err());
    assert!(translate_geometry_json("circle", r#"{"params":[1.0,2.0]}"#, delta).is_err());
    assert!(translate_geometry_json(
        "rev-cloud-poly",
        r#"{"params":[4.0,0.0,0.0,1.0,1.0]}"#,
        delta
    )
    .is_err());
}

#[tokio::test]
async fn reanchor_rejects_reshaped_untranslatable_tombstone_and_failed_target_layout() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // V1 with entity 0x100 (moved in V2) and entity 0x200 (reshaped in V2).
    let xcf_v1 = encode_xcf_with_entities(
        "Model",
        [500.0, 500.0],
        vec![
            XcfEntityRecord {
                handle: 0x100,
                bbox_rte: [0.0, 0.0, 40.0, 20.0],
                geom_hash32: 0xAAAA_0001,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
            },
            XcfEntityRecord {
                handle: 0x200,
                bbox_rte: [100.0, 0.0, 140.0, 20.0],
                geom_hash32: 0xBBBB_0001,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
            },
        ],
        false,
    );
    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=rr-v1")
                .body(Body::from(build_xcf_multipart("rr-v1", "m.xcf", &xcf_v1)))
                .unwrap(),
        )
        .await
        .unwrap();
    let j1: Value =
        serde_json::from_slice(&to_bytes(r1.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let doc_id = j1["docId"].as_str().unwrap().to_string();
    let rev1_id = j1["revId"].as_str().unwrap().to_string();

    // V2: 0x100 moved by (+20, +10), 0x200 reshaped (geom_hash32 changed + stretched).
    let xcf_v2 = encode_xcf_with_entities(
        "Model",
        [500.0, 500.0],
        vec![
            XcfEntityRecord {
                handle: 0x100,
                bbox_rte: [20.0, 10.0, 60.0, 30.0],
                geom_hash32: 0xAAAA_0001,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
            },
            XcfEntityRecord {
                handle: 0x200,
                bbox_rte: [100.0, 0.0, 180.0, 40.0],
                geom_hash32: 0xBBBB_0002,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
            },
        ],
        false,
    );
    let r2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/revisions"))
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=rr-v2")
                .body(Body::from(build_xcf_multipart("rr-v2", "m2.xcf", &xcf_v2)))
                .unwrap(),
        )
        .await
        .unwrap();
    let j2: Value =
        serde_json::from_slice(&to_bytes(r2.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let rev2_id = j2["revId"].as_str().unwrap().to_string();

    // Annotation A on 0x200 (will be Reshaped on V2).
    let a_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "revId": rev1_id,
                        "layoutName": "Model",
                        "kind": "circle",
                        "anchorMode": "entity",
                        "entityHandleHex": "0000000000000200",
                        "viewportId": 0,
                        "entityGeomHash32": 0xBBBB_0001u32,
                        "entityBboxWcs": [600.0, 500.0, 640.0, 520.0],
                        "anchorWcs": [620.0, 510.0],
                        "geometry": {"params": [620.0, 510.0, 15.0]},
                        "style": {},
                        "contentText": "Reshaped target"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let ann_a: Value =
        serde_json::from_slice(&to_bytes(a_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let ann_a_id = ann_a["annotationId"].as_str().unwrap().to_string();

    // Reanchor on Reshaped with current baseRev=1 MUST return 400 Bad Request!
    let re_reshaped = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations/{ann_a_id}/reanchor"
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"targetRevId": rev2_id, "baseRev": 1}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(re_reshaped.status(), StatusCode::BAD_REQUEST);

    // Advance annotation A's geometry via PATCH (itemRev -> 2, field_revs.geometry = 2),
    // then send stale baseRev=1 to reanchor -> MUST return 409 Conflict BEFORE 400 Reshaped!
    let patch_geom = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_a_id}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"baseRev": 1, "patch": {"geometry": {"params": [625.0, 515.0, 15.0]}}})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(patch_geom.status(), StatusCode::OK);

    let re_stale = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations/{ann_a_id}/reanchor"
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"targetRevId": rev2_id, "baseRev": 1}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(re_stale.status(), StatusCode::CONFLICT);
    let stale_body: Value =
        serde_json::from_slice(&to_bytes(re_stale.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(stale_body["conflictingFields"][0], "geometry");

    // Annotation B on 0x100 (Moved in V2) with untranslatable `{}` geometry -> 400 (NOT 500!).
    let b_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "revId": rev1_id,
                        "layoutName": "Model",
                        "kind": "line",
                        "anchorMode": "entity",
                        "entityHandleHex": "0000000000000100",
                        "viewportId": 0,
                        "entityGeomHash32": 0xAAAA_0001u32,
                        "entityBboxWcs": [500.0, 500.0, 540.0, 520.0],
                        "anchorWcs": [520.0, 510.0],
                        "geometry": {},
                        "style": {},
                        "contentText": "Empty geometry"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let ann_b: Value =
        serde_json::from_slice(&to_bytes(b_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let ann_b_id = ann_b["annotationId"].as_str().unwrap().to_string();

    let re_empty = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations/{ann_b_id}/reanchor"
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"targetRevId": rev2_id, "baseRev": 1}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(re_empty.status(), StatusCode::BAD_REQUEST);

    // Soft-delete B -> reanchor returns 409 { deleted: true }!
    let del_b = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/drawings/{doc_id}/annotations/{ann_b_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_b.status(), StatusCode::OK);

    let re_tomb = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations/{ann_b_id}/reanchor"
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"targetRevId": rev2_id, "baseRev": 1}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(re_tomb.status(), StatusCode::CONFLICT);
    let tomb_body: Value =
        serde_json::from_slice(&to_bytes(re_tomb.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(tomb_body["deleted"], true);

    // Failed target layout MUST surface an error rather than silently returning missing_entity or infinite driftPending!
    let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
    let rev_fail = "rev-failed-layout";
    repo.insert_revision_bundle_v3(
        &doc_id,
        &NewRevisionInput {
            rev_id: rev_fail.to_string(),
            doc_id: doc_id.clone(),
            rev_no: 3,
            source_sha256: "sha-fail".to_string(),
            source_format: "dxf".to_string(),
            source_vol_seq: 1,
            source_offset: 0,
            source_stored_len: 10,
            source_raw_len: Some(10),
            status: "ready".to_string(),
            created_at_ms: 10_000,
        },
        &[NewLayoutV3Input {
            layout_id: "lay-failed".to_string(),
            rev_id: rev_fail.to_string(),
            layout_index: 0,
            name: "Model".to_string(),
            is_paper: false,
            xcf_vol_seq: 0,
            xcf_offset: 0,
            xcf_stored_len: 0,
            xcf_raw_len: 0,
            etag: String::new(),
            prim_count: 0,
            xcf_mode: 1,
            tile_count: 0,
            conversion_state: "failed".to_string(),
            layout_generation: 1,
            search_vol_seq: 0,
            search_offset: 0,
            search_stored_len: 0,
            search_raw_len: 0,
            search_etag: String::new(),
            encoder_version: 2,
        }],
        &[],
        &[],
        &[],
        &[],
    )
    .unwrap();

    let fail_resp = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/annotations?layoutName=Model&targetRevId={rev_fail}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fail_resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
}
