use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use image::{ImageBuffer, ImageFormat, Rgba};
use serde_json::Value;
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_core::{XcfCompression, XcfMode, XcfScene, XcfSceneHead};
use xcad_dwg_sandbox::CadDocument;
use xcad_server::{
    build_app_router_with_config, build_app_router_with_state,
    converter::{
        ConversionOutput, ConvertError, ConvertedLayoutBundle, DrawingConverter, ParsedDrawing,
        SandboxVectorizerConverter,
    },
    AppState, ServerConfig,
};
use xcad_vectorizer::VectorizeOptions;

fn build_multi_part(boundary: &str, parts: &[(&str, &str, &str, &[u8])]) -> Vec<u8> {
    let mut body = Vec::new();
    for (field, filename, content_type, data) in parts {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!(
                "Content-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(format!("Content-Type: {content_type}\r\n\r\n").as_bytes());
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

fn encode_test_image(width: u32, height: u32, fmt: ImageFormat) -> Vec<u8> {
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
        Rgba([((x * 17) & 0xFF) as u8, ((y * 31) & 0xFF) as u8, 128, 255])
    });
    let mut out = Cursor::new(Vec::new());
    match fmt {
        ImageFormat::Jpeg => {
            image::DynamicImage::ImageRgba8(img)
                .to_rgb8()
                .write_to(&mut out, fmt)
                .unwrap();
        }
        _ => {
            img.write_to(&mut out, fmt).unwrap();
        }
    }
    out.into_inner()
}

fn dxf_with_two_images() -> String {
    // First IMAGEDEF uses NFD decomposed "Cafe\u{0301}_Plan.PNG" with Windows backslashes.
    // Second IMAGEDEF uses POSIX path "/ref/Missing_Bg.jpg".
    "0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n1000.0\r\n21\r\n0.0\r\n\
0\r\nIMAGE\r\n5\r\nA1\r\n8\r\n0\r\n\
10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
11\r\n1.0\r\n21\r\n0.0\r\n31\r\n0.0\r\n\
12\r\n0.0\r\n22\r\n1.0\r\n32\r\n0.0\r\n\
13\r\n500.0\r\n23\r\n200.0\r\n\
340\r\n701\r\n70\r\n12\r\n280\r\n0\r\n283\r\n0\r\n\
0\r\nIMAGE\r\n5\r\nA2\r\n8\r\n0\r\n\
10\r\n600.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
11\r\n1.0\r\n21\r\n0.0\r\n31\r\n0.0\r\n\
12\r\n0.0\r\n22\r\n1.0\r\n32\r\n0.0\r\n\
13\r\n320.0\r\n23\r\n240.0\r\n\
340\r\n702\r\n70\r\n12\r\n280\r\n0\r\n283\r\n0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
0\r\nIMAGEDEF\r\n5\r\n701\r\n1\r\nC:\\Site\\Cafe\u{0301}_Plan.PNG\r\n\
0\r\nIMAGEDEF\r\n5\r\n702\r\n1\r\n/ref/Missing_Bg.jpg\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n"
        .to_string()
}

#[tokio::test]
async fn companion_raster_two_stage_zero_reencode_downscale_and_idor_block() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // Oversized > 4096 px wide image (4200x40) must downscale proportionally to <= 4096 px PNG.
    let wide_png = encode_test_image(4200, 40, ImageFormat::Png);
    let dxf = dxf_with_two_images();

    // Stage 1: upload drawing + 1 companion image (NFC composed "Caf\u{00e9}_Plan.png").
    let boundary = "xcad-raster-s1";
    let body = build_multi_part(
        boundary,
        &[
            (
                "file",
                "site.dxf",
                "application/octet-stream",
                dxf.as_bytes(),
            ),
            ("images", "Caf\u{00e9}_Plan.png", "image/png", &wide_png),
        ],
    );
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
    let s1_json: Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 64).await.unwrap()).unwrap();

    let doc_a = s1_json["docId"].as_str().unwrap().to_string();
    let layout_id = s1_json["layouts"][0]["layoutId"]
        .as_str()
        .unwrap()
        .to_string();
    let missing = s1_json["missingImages"].as_array().unwrap();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].as_str().unwrap(), "missing_bg.jpg");

    let bindings = s1_json["rasterBindings"].as_object().unwrap();
    let hash_a_hex = bindings
        .get("caf\u{00e9}_plan.png")
        .and_then(|v| v.as_str())
        .expect("NFC normalized basename binding must exist")
        .to_string();
    assert_eq!(hash_a_hex.len(), 16);
    let hash_a_u64 = u64::from_str_radix(&hash_a_hex, 16).unwrap();
    assert_ne!(hash_a_u64, 0);

    // Fetch layout XCF and verify IMG0 has hash_a_u64 for matched image and 0 for missing image.
    let xcf_uri = format!("/api/v1/drawings/{doc_a}/layouts/{layout_id}/xcf");
    let xcf_resp1 = app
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
    assert_eq!(xcf_resp1.status(), StatusCode::OK);
    let etag_before = xcf_resp1
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let xcf_bytes_before = to_bytes(xcf_resp1.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let (_, scene) = XcfScene::decode(&xcf_bytes_before).unwrap();
    assert_eq!(scene.images.len(), 2);
    assert!(scene.images.iter().any(|im| im.asset_hash64 == hash_a_u64));
    assert!(scene.images.iter().any(|im| im.asset_hash64 == 0));

    // GET /api/v1/drawings/{doc_a}/images/{hash_a_hex} -> 200 OK with immutable private headers + downscaled <= 4096 px.
    let img_uri = format!("/api/v1/drawings/{doc_a}/images/{hash_a_hex}");
    let img_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&img_uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(img_resp.status(), StatusCode::OK);
    assert_eq!(
        img_resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/png"
    );
    assert_eq!(
        img_resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "private, max-age=31536000, immutable"
    );
    assert_eq!(
        img_resp.headers().get(header::VARY).unwrap(),
        "Authorization"
    );
    let img_etag = img_resp
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let img_bytes = to_bytes(img_resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let decoded = image::load_from_memory(&img_bytes).unwrap();
    assert!(decoded.width() <= 4096 && decoded.height() <= 4096);
    assert_eq!(decoded.width(), 4096);

    // ETag 304 on image route.
    let img_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&img_uri)
                .header(header::IF_NONE_MATCH, img_etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(img_304.status(), StatusCode::NOT_MODIFIED);

    // Upload a second unrelated document doc_b and verify cross-document IDOR attempt returns 404.
    let simple_dxf = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n10\r\n21\r\n0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let body_b = build_multi_part(
        "xcad-doc-b",
        &[("file", "other.dxf", "application/octet-stream", simple_dxf)],
    );
    let resp_b = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=xcad-doc-b",
                )
                .body(Body::from(body_b))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_b.status(), StatusCode::CREATED);
    let doc_b =
        serde_json::from_slice::<Value>(&to_bytes(resp_b.into_body(), 1024 * 64).await.unwrap())
            .unwrap()["docId"]
            .as_str()
            .unwrap()
            .to_string();

    let idor_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_b}/images/{hash_a_hex}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(idor_resp.status(), StatusCode::NOT_FOUND);

    // Stage 2: POST /api/v1/drawings/{doc_a}/images uploads Missing_Bg.JPG WITHOUT rewriting XCF!
    let vol2_path = dir.path().join("packs").join("vol_2_000001.xcpk");
    let vol2_len_before = std::fs::metadata(&vol2_path).unwrap().len();

    let jpeg_bytes = encode_test_image(64, 48, ImageFormat::Jpeg);
    let s2_body = build_multi_part(
        "xcad-raster-s2",
        &[("images", "Missing_Bg.JPG", "image/jpeg", &jpeg_bytes)],
    );
    let s2_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_a}/images"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=xcad-raster-s2",
                )
                .body(Body::from(s2_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(s2_resp.status(), StatusCode::OK);
    let s2_json: Value =
        serde_json::from_slice(&to_bytes(s2_resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    assert!(s2_json["missingImages"].as_array().unwrap().is_empty());
    let hash_b_hex = s2_json["rasterBindings"]["missing_bg.jpg"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(hash_b_hex.len(), 16);

    // Verify vol=2 did NOT grow and layout XCF ETag + bytes remained 100% immutable!
    let vol2_len_after = std::fs::metadata(&vol2_path).unwrap().len();
    assert_eq!(vol2_len_before, vol2_len_after);

    let xcf_resp2 = app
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
    assert_eq!(
        xcf_resp2
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap(),
        etag_before
    );
    let xcf_bytes_after = to_bytes(xcf_resp2.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(xcf_bytes_before, xcf_bytes_after);

    // Verify newly uploaded JPEG is immediately downloadable for doc_a with Content-Type: image/jpeg.
    let img_b_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_a}/images/{hash_b_hex}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(img_b_resp.status(), StatusCode::OK);
    assert_eq!(
        img_b_resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/jpeg"
    );

    // Stage-2 rebinding of an existing basename ("Caf\u{00e9}_Plan.png") must keep the original
    // immutable IMG0 hash (`hash_a_hex`) reachable (200 OK, never 404) alongside the new hash!
    let updated_png = encode_test_image(32, 32, ImageFormat::Png);
    let rebind_body = build_multi_part(
        "xcad-raster-rebind",
        &[("images", "Caf\u{00e9}_Plan.png", "image/png", &updated_png)],
    );
    let rebind_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/drawings/{doc_a}/images"))
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=xcad-raster-rebind",
                )
                .body(Body::from(rebind_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rebind_resp.status(), StatusCode::OK);
    let rebind_json: Value =
        serde_json::from_slice(&to_bytes(rebind_resp.into_body(), 1024 * 64).await.unwrap())
            .unwrap();
    let new_hash_a_hex = rebind_json["rasterBindings"]["caf\u{00e9}_plan.png"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new_hash_a_hex, hash_a_hex);

    for expected_ok_hash in [&hash_a_hex, &new_hash_a_hex] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/drawings/{doc_a}/images/{expected_ok_hash}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    // Uploading a real DXF disguised as `wrong.png` on `file` must still sniff as DXF (201 Created).
    let disguised_body = build_multi_part(
        "xcad-wrong-png",
        &[("file", "wrong.png", "application/octet-stream", simple_dxf)],
    );
    let disguised_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=xcad-wrong-png",
                )
                .body(Body::from(disguised_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disguised_resp.status(), StatusCode::CREATED);
    let disguised_json: Value = serde_json::from_slice(
        &to_bytes(disguised_resp.into_body(), 1024 * 64)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(disguised_json["sourceFormat"], "dxf");

    // Uploading a non-Compact XCF1 frame (e.g. ProgressiveLod0) directly must return 400 Bad Request.
    let non_compact_scene = XcfScene {
        head: XcfSceneHead {
            wcs_extents: [0.0, 0.0, 10.0, 10.0],
            origin_f64: [0.0, 0.0],
            ltscale: 1.0,
            ins_units: 4,
            measurement: 1,
            layout_kind: 0,
            psltscale: 1,
            bg_hint: 0,
            reserved: [0; 6],
        },
        strings: Vec::new(),
        layouts: Vec::new(),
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
    let lod0_only_bytes = non_compact_scene
        .encode(XcfMode::ProgressiveLod0, XcfCompression::Raw)
        .unwrap();
    let bad_xcf_body = build_multi_part(
        "xcad-noncompact",
        &[(
            "file",
            "lod0_only.xcf",
            "application/octet-stream",
            &lod0_only_bytes,
        )],
    );
    let bad_xcf_resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=xcad-noncompact",
                )
                .body(Body::from(bad_xcf_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_xcf_resp.status(), StatusCode::BAD_REQUEST);
}

fn build_multi_layout_progressive_dxf(line_count: usize) -> Vec<u8> {
    let mut s = String::from("0\r\nSECTION\r\n2\r\nENTITIES\r\n");
    for i in 0..line_count {
        let col = (i % 8) as f64;
        let row = (i / 8) as f64;
        let x0 = col * 100.0 + 1.0;
        let y0 = row * 100.0 + 1.0;
        // Small segments (< 0.2% of extents diagonal) so they spill into spatial Hilbert tiles,
        // while a large outer frame stays in LOD0.
        s.push_str(&format!(
            "0\r\nLINE\r\n8\r\nDETAIL\r\n10\r\n{x0:.1}\r\n20\r\n{y0:.1}\r\n11\r\n{:.1}\r\n21\r\n{:.1}\r\n",
            x0 + 0.5,
            y0 + 0.5
        ));
    }
    // Large structural wall frame on layer A-WALL (enters LOD0 Tier-1).
    s.push_str(
        "0\r\nLINE\r\n8\r\nA-WALL\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n1000.0\r\n21\r\n0.0\r\n\
         0\r\nLINE\r\n8\r\nA-WALL\r\n10\r\n1000.0\r\n20\r\n0.0\r\n11\r\n1000.0\r\n21\r\n1000.0\r\n",
    );
    // Searchable text run in Model space.
    s.push_str(
        "0\r\nTEXT\r\n8\r\nA-TEXT\r\n10\r\n50.0\r\n20\r\n50.0\r\n40\r\n18.0\r\n1\r\n客厅 Living\r\n",
    );
    // Paper space viewport so DXF produces 2 layouts: Model + Paper.
    s.push_str(
        "0\r\nVIEWPORT\r\n67\r\n1\r\n68\r\n1\r\n69\r\n1\r\n10\r\n100.0\r\n20\r\n100.0\r\n40\r\n297.0\r\n41\r\n210.0\r\n\
         0\r\nVIEWPORT\r\n67\r\n1\r\n68\r\n2\r\n69\r\n2\r\n10\r\n120.0\r\n20\r\n90.0\r\n40\r\n100.0\r\n41\r\n80.0\r\n12\r\n500.0\r\n22\r\n500.0\r\n45\r\n1000.0\r\n51\r\n0.0\r\n",
    );
    s.push_str("0\r\nENDSEC\r\n0\r\nEOF\r\n");
    s.into_bytes()
}

#[tokio::test]
async fn progressive_lod0_tiles_search_and_default_compact_continuity() {
    let dir = TempDir::new().unwrap();
    let default_cfg = ServerConfig::new(dir.path());
    assert_eq!(
        default_cfg.progressive_threshold_prims,
        xcad_vectorizer::COMPACT_PRIMITIVE_THRESHOLD,
        "M2d activates default 300_000 progressive threshold now that TileStreamer lands"
    );

    let mut cfg = default_cfg;
    cfg.progressive_threshold_prims = 20;
    cfg.max_concurrent_conversions = 2;
    let app = build_app_router_with_config(cfg).unwrap();

    let dxf_bytes = build_multi_layout_progressive_dxf(64);
    let body = build_multi_part(
        "xcad-prog-01",
        &[("file", "tower.dxf", "application/octet-stream", &dxf_bytes)],
    );
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=xcad-prog-01",
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let json: Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    let doc_id = json["docId"].as_str().unwrap().to_string();
    let layouts = json["layouts"].as_array().unwrap();
    assert_eq!(layouts.len(), 2);

    let model_lay = layouts.iter().find(|l| l["isPaper"] == false).unwrap();
    let paper_lay = layouts.iter().find(|l| l["isPaper"] == true).unwrap();
    let model_id = model_lay["layoutId"].as_str().unwrap().to_string();
    let paper_id = paper_lay["layoutId"].as_str().unwrap().to_string();
    assert_eq!(
        model_lay["xcfMode"].as_u64(),
        Some(XcfMode::ProgressiveLod0 as u64)
    );
    assert_eq!(model_lay["conversionState"].as_str(), Some("ready"));
    let tile_count = model_lay["tileCount"].as_u64().unwrap();
    assert!(tile_count >= 2, "expected multiple Hilbert tiles");

    // Fetch LOD0 immediately (200 OK).
    let lod0_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}/layouts/{model_id}/xcf"))
                .header(header::ACCEPT_ENCODING, "identity")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lod0_resp.status(), StatusCode::OK);
    let lod0_bytes = to_bytes(lod0_resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let (lod0_hdr, lod0_scene) = XcfScene::decode(&lod0_bytes).unwrap();
    assert_eq!(lod0_hdr.mode().unwrap(), XcfMode::ProgressiveLod0);
    assert_eq!(lod0_scene.tiles.len() as u64, tile_count);

    // Poll /tiles manifest until all tiles and search.xcf finish background persistence.
    let manifest = loop {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/drawings/{doc_id}/layouts/{model_id}/tiles"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let m: Value =
            serde_json::from_slice(&to_bytes(r.into_body(), 1024 * 256).await.unwrap()).unwrap();
        let all_ready = m["tiles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["state"] == "ready");
        if all_ready && m["searchState"] == "ready" {
            break m;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    };

    assert_eq!(manifest["layoutGeneration"].as_i64(), Some(1));
    for (idx, tile_entry) in lod0_scene.tiles.iter().enumerate() {
        let tile_url = format!(
            "/api/v1/drawings/{doc_id}/layouts/{model_id}/tiles/{}/xcf",
            tile_entry.tile_id
        );
        let tile_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&tile_url)
                    .header(header::ACCEPT_ENCODING, "identity")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tile_resp.status(), StatusCode::OK);
        let tile_etag = tile_resp
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(
            tile_etag,
            format!("\"{:016x}-raw\"", tile_entry.etag_xxh3),
            "tile {idx} ETag must match TIL0.etag_xxh3"
        );
        let tile_bytes = to_bytes(tile_resp.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        let (t_hdr, _t_scene) = XcfScene::decode(&tile_bytes).unwrap();
        assert_eq!(t_hdr.mode().unwrap(), XcfMode::ProgressiveTile);
        assert_eq!(t_hdr.checksum_xxh3, tile_entry.etag_xxh3);

        // Verify 304 on tile ETag.
        let tile_304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&tile_url)
                    .header(header::ACCEPT_ENCODING, "identity")
                    .header(header::IF_NONE_MATCH, tile_etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tile_304.status(), StatusCode::NOT_MODIFIED);
    }

    // Fetch search.xcf and verify XcfMode::SearchIndex with SRH0 + CHR0.
    let search_url = format!("/api/v1/drawings/{doc_id}/layouts/{model_id}/search.xcf");
    let search_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&search_url)
                .header(header::ACCEPT_ENCODING, "identity")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(search_resp.status(), StatusCode::OK);
    let search_etag = search_resp
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let search_bytes = to_bytes(search_resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let (s_hdr, s_scene) = XcfScene::decode(&search_bytes).unwrap();
    assert_eq!(s_hdr.mode().unwrap(), XcfMode::SearchIndex);
    assert!(!s_scene.search_runs.is_empty());
    assert!(!s_scene.char_boxes.is_empty());
    assert!(s_scene.search_runs.iter().any(|r| {
        xcad_core::read_str(&s_scene.strings, r.text_off, r.text_len)
            .map(|t| t.contains("客厅 Living"))
            .unwrap_or(false)
    }));

    // Verify 304 on search.xcf.
    let search_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&search_url)
                .header(header::ACCEPT_ENCODING, "identity")
                .header(header::IF_NONE_MATCH, search_etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(search_304.status(), StatusCode::NOT_MODIFIED);

    // Secondary paper layout completes and serves 200 OK.
    let paper_url = format!("/api/v1/drawings/{doc_id}/layouts/{paper_id}/xcf");
    let paper_bytes = loop {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&paper_url)
                    .header(header::ACCEPT_ENCODING, "identity")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        if r.status() == StatusCode::OK {
            break to_bytes(r.into_body(), 4 * 1024 * 1024).await.unwrap();
        }
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let (_, paper_scene) = XcfScene::decode(&paper_bytes).unwrap();
    assert_eq!(paper_scene.head.layout_kind, 1);
}

struct TestGate {
    released: Mutex<bool>,
    cvar: Condvar,
}

impl TestGate {
    fn new() -> Self {
        Self {
            released: Mutex::new(false),
            cvar: Condvar::new(),
        }
    }

    fn wait_bounded(&self, max_wait: Duration) {
        let Ok(mut guard) = self.released.lock() else {
            return;
        };
        let deadline = Instant::now() + max_wait;
        while !*guard {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            match self.cvar.wait_timeout(guard, rem) {
                Ok((g, res)) => {
                    guard = g;
                    if res.timed_out() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }

    fn release(&self) {
        if let Ok(mut guard) = self.released.lock() {
            *guard = true;
            self.cvar.notify_all();
        }
    }
}

struct GateReleaseGuard(Arc<TestGate>);

impl Drop for GateReleaseGuard {
    fn drop(&mut self) {
        self.0.release();
    }
}

struct GatedSecondaryConverter {
    inner: SandboxVectorizerConverter,
    gate: Arc<TestGate>,
}

impl DrawingConverter for GatedSecondaryConverter {
    fn convert(
        &self,
        filename: &str,
        source_path: &Path,
    ) -> Result<ConversionOutput, ConvertError> {
        self.inner.convert(filename, source_path)
    }

    fn parse_source(
        &self,
        filename: &str,
        source_path: &Path,
    ) -> Result<ParsedDrawing, ConvertError> {
        self.inner.parse_source(filename, source_path)
    }

    fn parse_source_bytes(
        &self,
        filename: &str,
        bytes: &[u8],
    ) -> Result<ParsedDrawing, ConvertError> {
        self.inner.parse_source_bytes(filename, bytes)
    }

    fn vectorize_layout(
        &self,
        doc: &CadDocument,
        layout_idx: usize,
        opts: &VectorizeOptions,
    ) -> Result<ConvertedLayoutBundle, ConvertError> {
        // Hold secondary layout (layout_idx == 1) until the test releases the gate (bounded timeout
        // ensures test panics never hang the Tokio blocking pool).
        if layout_idx == 1 {
            self.gate.wait_bounded(Duration::from_secs(5));
        }
        self.inner.vectorize_layout(doc, layout_idx, opts)
    }
}

#[tokio::test]
async fn unified_202_contract_on_all_three_routes_and_interactive_non_starvation() {
    let dir = TempDir::new().unwrap();
    let gate = Arc::new(TestGate::new());
    let _release_on_drop = GateReleaseGuard(Arc::clone(&gate));
    let converter = Arc::new(GatedSecondaryConverter {
        inner: SandboxVectorizerConverter::default(),
        gate: Arc::clone(&gate),
    });

    let mut cfg = ServerConfig::new(dir.path());
    cfg.progressive_threshold_prims = 20;
    cfg.max_concurrent_conversions = 2; // 1 background permit + 1 reserved interactive permit
    let state = AppState::from_config(cfg, converter).unwrap();
    let app = build_app_router_with_state(state.clone());

    // 1. Upload a 2-layout drawing; secondary Paper layout blocks on `gate` holding the single bg permit!
    let dxf_bytes = build_multi_layout_progressive_dxf(64);
    let body = build_multi_part(
        "xcad-202-01",
        &[("file", "gated.dxf", "application/octet-stream", &dxf_bytes)],
    );
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=xcad-202-01",
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let json: Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    let doc_id = json["docId"].as_str().unwrap().to_string();
    let layouts = json["layouts"].as_array().unwrap();
    let paper_id = layouts.iter().find(|l| l["isPaper"] == true).unwrap()["layoutId"]
        .as_str()
        .unwrap()
        .to_string();
    let model_id = layouts.iter().find(|l| l["isPaper"] == false).unwrap()["layoutId"]
        .as_str()
        .unwrap()
        .to_string();

    // Seed a deterministic building tile (0 placeholder offsets) under paper_id so we verify
    // ALL THREE routes (layout xcf, tile xcf, search.xcf) return 202 + Retry-After + no-store + NO ETag!
    let rev_id = json["revId"].as_str().unwrap().to_string();
    state
        .repo
        .upsert_layout_tiles(
            &paper_id,
            &[xcad_storage::NewLayoutTileInput {
                layout_id: paper_id.clone(),
                tile_id: 0,
                rev_id,
                hilbert_code: 0,
                bbox_rte: [0.0, 0.0, 10.0, 10.0],
                xcf_vol_seq: 0,
                xcf_offset: 0,
                xcf_stored_len: 0,
                xcf_raw_len: 0,
                etag_xxh3: 0xABCD_1234_5678_90EF,
                prim_count: 5,
                state: "building".to_string(),
            }],
        )
        .unwrap();

    for uri in [
        format!("/api/v1/drawings/{doc_id}/layouts/{paper_id}/xcf"),
        format!("/api/v1/drawings/{doc_id}/layouts/{paper_id}/tiles/0/xcf"),
        format!("/api/v1/drawings/{doc_id}/layouts/{paper_id}/search.xcf"),
    ] {
        let r = app
            .clone()
            .oneshot(Request::builder().uri(&uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::ACCEPTED, "expected 202 for {uri}");
        assert_eq!(
            r.headers()
                .get(header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()),
            Some("1"),
            "missing Retry-After: 1 for {uri}"
        );
        assert_eq!(
            r.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store"),
            "missing Cache-Control: no-store for {uri}"
        );
        assert!(
            r.headers().get(header::ETAG).is_none(),
            "202 response must NEVER include ETag for {uri}"
        );
        assert_eq!(
            r.headers()
                .get(header::ACCESS_CONTROL_EXPOSE_HEADERS)
                .and_then(|v| v.to_str().ok()),
            Some("ETag, Retry-After"),
            "202 layout response must expose Retry-After in CORS headers for {uri}"
        );
    }

    // 2. While the single background permit is still blocked on `gate`, a foreground upload
    // MUST succeed immediately via the reserved interactive permit without starving!
    let simple_dxf = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n10\r\n21\r\n0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let fg_body = build_multi_part(
        "xcad-fg-fast",
        &[("file", "fast.dxf", "application/octet-stream", simple_dxf)],
    );
    let fg_start = Instant::now();
    let fg_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=xcad-fg-fast",
                )
                .body(Body::from(fg_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fg_resp.status(), StatusCode::CREATED);
    assert!(
        fg_start.elapsed() < Duration::from_secs(2),
        "foreground upload must not starve behind blocked background task"
    );

    // 3. Release gate and verify Paper layout transitions from 202 -> 200 OK with strong ETag.
    let _ = model_id;
    gate.release();

    // Paper layout transitions from 202 -> 200 OK with strong ETag.
    let paper_ok = loop {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/drawings/{doc_id}/layouts/{paper_id}/xcf"))
                    .header(header::ACCEPT_ENCODING, "identity")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        if r.status() == StatusCode::OK {
            break r;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    };
    assert!(paper_ok.headers().get(header::ETAG).is_some());
}

#[tokio::test]
async fn atomic_startup_crash_recovery_rebuilds_layout_and_marks_corrupt_source_failed() {
    let dir = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(dir.path());
    cfg.progressive_threshold_prims = 20;

    // Step 1: Upload a progressive drawing normally and wait until ready.
    let (doc_id, model_id, rev_id) = {
        let app = build_app_router_with_config(cfg.clone()).unwrap();
        let dxf_bytes = build_multi_layout_progressive_dxf(64);
        let body = build_multi_part(
            "xcad-rec-01",
            &[(
                "file",
                "recover.dxf",
                "application/octet-stream",
                &dxf_bytes,
            )],
        );
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/drawings")
                    .header(
                        header::CONTENT_TYPE,
                        "multipart/form-data; boundary=xcad-rec-01",
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let json: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
        let doc_id = json["docId"].as_str().unwrap().to_string();
        let rev_id = json["revId"].as_str().unwrap().to_string();
        let model_id = json["layouts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["isPaper"] == false)
            .unwrap()["layoutId"]
            .as_str()
            .unwrap()
            .to_string();

        let paper_id = json["layouts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["isPaper"] == true)
            .unwrap()["layoutId"]
            .as_str()
            .unwrap()
            .to_string();

        // Wait for ALL app1 background tasks (Model tiles/search + secondary Paper layout)
        // to finish so app1 is completely quiescent before simulating a crash & server restart.
        loop {
            let r_m = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!(
                            "/api/v1/drawings/{doc_id}/layouts/{model_id}/tiles"
                        ))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let mm: Value =
                serde_json::from_slice(&to_bytes(r_m.into_body(), 1024 * 256).await.unwrap())
                    .unwrap();
            let r_p = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!(
                            "/api/v1/drawings/{doc_id}/layouts/{paper_id}/tiles"
                        ))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let mp: Value =
                serde_json::from_slice(&to_bytes(r_p.into_body(), 1024 * 256).await.unwrap())
                    .unwrap();
            let model_done = mm["searchState"] == "ready"
                && mm["tiles"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["state"] == "ready");
            let paper_done = mp["conversionState"] == "ready"
                && mp["searchState"] == "ready"
                && mp["tiles"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["state"] == "ready");
            if model_done && paper_done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        (doc_id, model_id, rev_id)
    };

    // Step 2: Simulate a mid-write crash by reverting tile 0 to `building` with 0 offsets.
    {
        let repo = xcad_storage::StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.upsert_layout_tiles(
            &model_id,
            &[xcad_storage::NewLayoutTileInput {
                layout_id: model_id.clone(),
                tile_id: 0,
                rev_id: rev_id.clone(),
                hilbert_code: 0,
                bbox_rte: [0.0; 4],
                xcf_vol_seq: 0,
                xcf_offset: 0,
                xcf_stored_len: 0,
                xcf_raw_len: 0,
                etag_xxh3: 0,
                prim_count: 0,
                state: "building".to_string(),
            }],
        )
        .unwrap();
    }

    // Step 3: Restart server on the same data_dir -> automatic atomic recovery must run,
    // increment layout_generation from 1 -> 2, and keep LOD0 TIL0.etag_xxh3 == tile checksum_xxh3!
    {
        let app = build_app_router_with_config(cfg.clone()).unwrap();
        let manifest = loop {
            let r = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!(
                            "/api/v1/drawings/{doc_id}/layouts/{model_id}/tiles"
                        ))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let m: Value =
                serde_json::from_slice(&to_bytes(r.into_body(), 1024 * 256).await.unwrap())
                    .unwrap();
            if m["layoutGeneration"].as_i64() == Some(2)
                && m["conversionState"] == "ready"
                && m["searchState"] == "ready"
                && m["tiles"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["state"] == "ready")
            {
                break m;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(manifest["layoutGeneration"].as_i64(), Some(2));

        let lod0_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/drawings/{doc_id}/layouts/{model_id}/xcf"))
                    .header(header::ACCEPT_ENCODING, "identity")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(lod0_resp.status(), StatusCode::OK);
        let lod0_bytes = to_bytes(lod0_resp.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        let (lod0_hdr, lod0_scene) = XcfScene::decode(&lod0_bytes).unwrap();
        assert!(
            !lod0_scene.tiles.is_empty(),
            "expected tiles in recovered LOD0; hdr_mode={:?} lines={} manifest={manifest}",
            lod0_hdr.mode(),
            lod0_scene.lines.len()
        );

        let t0 = &lod0_scene.tiles[0];
        let tile0_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/drawings/{doc_id}/layouts/{model_id}/tiles/{}/xcf",
                        t0.tile_id
                    ))
                    .header(header::ACCEPT_ENCODING, "identity")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tile0_resp.status(), StatusCode::OK);
        let tile0_bytes = to_bytes(tile0_resp.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        let (t0_hdr, _) = XcfScene::decode(&tile0_bytes).unwrap();
        assert_eq!(t0_hdr.checksum_xxh3, t0.etag_xxh3);
    }

    // Step 4: Corrupt vol_1 source slice and mark layout `building` -> restart must mark layout `failed`!
    {
        let vol1_path = dir.path().join("packs").join("vol_1_000001.xcpk");
        let mut bytes = std::fs::read(&vol1_path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        std::fs::write(&vol1_path, bytes).unwrap();

        let repo = xcad_storage::StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        let lay = repo
            .get_layout_for_document(&doc_id, &model_id)
            .unwrap()
            .unwrap();
        let broken = xcad_storage::NewLayoutV2Input {
            layout_id: lay.layout_id,
            rev_id: lay.rev_id,
            layout_index: lay.layout_index,
            name: lay.name,
            is_paper: lay.is_paper,
            xcf_vol_seq: 0,
            xcf_offset: 0,
            xcf_stored_len: 0,
            xcf_raw_len: 0,
            etag: String::new(),
            prim_count: 0,
            xcf_mode: 0,
            tile_count: 0,
            conversion_state: "building".to_string(),
            layout_generation: lay.layout_generation,
            search_vol_seq: 0,
            search_offset: 0,
            search_stored_len: 0,
            search_raw_len: 0,
            search_etag: String::new(),
        };
        repo.replace_layout_atomically(&broken, &[], false).unwrap();
    }

    let app_corrupt = build_app_router_with_config(cfg).unwrap();
    loop {
        let r = app_corrupt
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/drawings/{doc_id}/layouts/{model_id}/tiles"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let m: Value =
            serde_json::from_slice(&to_bytes(r.into_body(), 1024 * 64).await.unwrap()).unwrap();
        if m["conversionState"] == "failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let failed_xcf = app_corrupt
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{doc_id}/layouts/{model_id}/xcf"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(failed_xcf.status(), StatusCode::INTERNAL_SERVER_ERROR);
}
