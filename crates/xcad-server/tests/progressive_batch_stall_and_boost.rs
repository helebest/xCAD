//! Regression tests for progressive micro-batch tile visibility under stalled sibling
//! pack writes (`XCAD_MAX_CONCURRENCY=1`) and independent interactive preemption of
//! clicked tiles inside an active micro-batch (`#26` / PR `#27`).

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_server::{
    build_app_router_with_state, converter::SandboxVectorizerConverter, AppState, ServerConfig,
};
use xcad_storage::{PackStore, VolumeKind};

fn build_multipart_upload(boundary: &str, upload_name: &str, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(payload.len() + 256);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\n\
             Content-Disposition: form-data; name=\"file\"; filename=\"{upload_name}\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(payload);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// Generates a synthetic DXF distributed uniformly across an `8x8` spatial grid so
/// progressive `4x4` Hilbert partitioning deterministically produces `16` tiles.
fn build_16_tile_synthetic_dxf(include_paper_layout: bool) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(64 * 260);
    s.push_str("0\nSECTION\n2\nENTITIES\n");
    let mut handle = 0x400usize;
    // 256 entities uniformly populating all 16 cells of the 4x4 Hilbert grid.
    for idx in 0..256usize {
        let gx = (idx % 16) as f64 * 50.0;
        let gy = (idx / 16) as f64 * 50.0;
        let _ = write!(
            s,
            "0\nLINE\n5\n{handle:X}\n8\nGRID\n10\n{gx:.1}\n20\n{gy:.1}\n11\n{:.1}\n21\n{:.1}\n",
            gx + 30.0,
            gy + 20.0
        );
        handle += 1;
    }
    if include_paper_layout {
        for p in 0..8usize {
            let px = p as f64 * 20.0;
            let _ = write!(
                s,
                "0\nLINE\n5\n{handle:X}\n67\n1\n8\nSHEET\n410\nPaper1\n10\n{px:.1}\n20\n0.0\n11\n{:.1}\n21\n15.0\n",
                px + 10.0
            );
            handle += 1;
        }
    }
    s.push_str("0\nENDSEC\n0\nEOF\n");
    s.into_bytes()
}

async fn wait_layout_all_tiles_ready(app: &axum::Router, tiles_url: &str) {
    for _ in 0..1_500 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(tiles_url)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let mf: Value = serde_json::from_slice(&bytes).unwrap();
        let tiles = mf["tiles"].as_array().unwrap();
        if mf["conversionState"].as_str() == Some("ready")
            && tiles.iter().all(|t| t["state"].as_str() == Some("ready"))
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("layout {tiles_url} failed to converge to ready");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stalled_fifth_pack_sync_publishes_already_written_tiles_and_serves_tile_0_200() {
    let tmp = TempDir::new().expect("tempdir");
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.max_concurrent_conversions = 1; // XCAD_MAX_CONCURRENCY=1
    cfg.progressive_threshold_prims = 20;

    let mut state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();

    // Pause the 5th Pack data sync:
    //   #1 = Source DXF (`vol_1`), #2 = Primary LOD0 XCF (`vol_2`),
    //   #3 = Tile 0 (`vol_2`), #4 = Tile 1 (`vol_2`), #5 = Tile 2 (`vol_2`, PAUSED!).
    let sync_seq = Arc::new(AtomicUsize::new(0));
    let (fifth_paused_tx, fifth_paused_rx) = mpsc::channel::<(VolumeKind, usize)>();
    let (resume_fifth_tx, resume_fifth_rx) = mpsc::channel::<()>();
    let resume_fifth_rx = Arc::new(std::sync::Mutex::new(resume_fifth_rx));

    let seq_hook = Arc::clone(&sync_seq);
    let resume_hook = Arc::clone(&resume_fifth_rx);
    let pack_with_hook = PackStore::open(tmp.path().join("packs"))
        .expect("open pack")
        .with_sync_hook(Arc::new(move |kind, _vol_seq| {
            if kind != VolumeKind::Xcf2d {
                return;
            }
            let n = seq_hook.fetch_add(1, Ordering::AcqRel) + 1;
            if n == 5 {
                let _ = fifth_paused_tx.send((kind, n));
                if let Ok(rx) = resume_hook.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
            }
        }));
    state.pack = Arc::new(pack_with_hook);
    let app = build_app_router_with_state(state.clone());

    let boundary = "----xcadBatchStallTestBoundary";
    let dxf = build_16_tile_synthetic_dxf(false);
    let body = build_multipart_upload(boundary, "synth_16_tiles.dxf", &dxf);

    let up_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/drawings")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up_resp.status(), StatusCode::CREATED);
    let detail: Value =
        serde_json::from_slice(&up_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let doc_id = detail["docId"].as_str().unwrap().to_string();
    let layout = &detail["layouts"][0];
    let layout_id = layout["layoutId"].as_str().unwrap().to_string();
    assert_eq!(layout["tileCount"].as_u64(), Some(16));
    let tiles_url = layout["tilesUrl"].as_str().unwrap().to_string();

    // Wait on a blocking thread for the 5th Pack sync (Tile 2) to pause.
    let (paused_kind, paused_n) = tokio::task::spawn_blocking(move || {
        fifth_paused_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("expected 5th pack sync to be reached")
    })
    .await
    .unwrap();
    assert_eq!(paused_kind, VolumeKind::Xcf2d);
    assert_eq!(paused_n, 5);

    // While the 5th Pack sync (Tile 2) is paused:
    // 1. Reading the tile manifest MUST already show tiles 0 and 1 as `"ready"` (2 ready tiles)!
    let mf_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(&tiles_url)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mf_resp.status(), StatusCode::OK);
    let mf: Value =
        serde_json::from_slice(&mf_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let tiles_arr = mf["tiles"].as_array().unwrap();
    let ready_ids: Vec<u64> = tiles_arr
        .iter()
        .filter(|t| t["state"].as_str() == Some("ready"))
        .filter_map(|t| t["tileId"].as_u64())
        .collect();
    // Exactly 4 Xcf2d slices completed before the 5th Xcf2d sync paused:
    //   1 primary LOD0 XCF + (1 if bg_search ran first else 0) + ready_ids.len() == 4!
    let expected_ready: Vec<u64> = if mf["searchState"].as_str() == Some("ready") {
        vec![0, 1]
    } else {
        vec![0, 1, 2]
    };
    assert_eq!(
        ready_ids, expected_ready,
        "all tiles appended prior to paused 5th XCF pack sync must be ready in manifest"
    );

    // 2. Requesting tile 0 (`GET .../tiles/0/xcf`) MUST immediately return `200 OK` (NOT 202)!
    let t0_start = Instant::now();
    let t0_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles/0/xcf"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        t0_resp.status(),
        StatusCode::OK,
        "tile 0 must return 200 OK while sibling tile 2 is stalled"
    );
    assert!(
        t0_start.elapsed() < Duration::from_millis(100),
        "tile 0 read took too long: {:?}",
        t0_start.elapsed()
    );
    let t0_bytes = t0_resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&t0_bytes[..4], b"XCF1");

    // Resume the 5th Pack sync and verify clean convergence across all 16 tiles.
    resume_fifth_tx.send(()).unwrap();
    wait_layout_all_tiles_ready(&app, &tiles_url).await;
    assert_eq!(
        state
            .telemetry
            .bg_errors_total
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn direct_tile_0_request_during_stalled_sibling_flushes_without_manifest_poll() {
    let tmp = TempDir::new().expect("tempdir");
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.max_concurrent_conversions = 1;
    cfg.progressive_threshold_prims = 20;

    let mut state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();

    let sync_seq = Arc::new(AtomicUsize::new(0));
    let (fifth_paused_tx, fifth_paused_rx) = mpsc::channel::<()>();
    let (resume_tx, resume_rx) = mpsc::channel::<()>();
    let resume_rx = Arc::new(std::sync::Mutex::new(resume_rx));

    let seq_hook = Arc::clone(&sync_seq);
    let resume_hook = Arc::clone(&resume_rx);
    state.pack = Arc::new(
        PackStore::open(tmp.path().join("packs"))
            .unwrap()
            .with_sync_hook(Arc::new(move |kind, _seq| {
                if kind != VolumeKind::Xcf2d {
                    return;
                }
                let n = seq_hook.fetch_add(1, Ordering::AcqRel) + 1;
                if n == 5 {
                    let _ = fifth_paused_tx.send(());
                    if let Ok(rx) = resume_hook.lock() {
                        let _ = rx.recv_timeout(Duration::from_secs(5));
                    }
                }
            })),
    );
    let app = build_app_router_with_state(state.clone());

    let boundary = "----xcadDirectTile0Boundary";
    let body = build_multipart_upload(
        boundary,
        "direct_t0.dxf",
        &build_16_tile_synthetic_dxf(false),
    );
    let up_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/drawings")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let detail: Value =
        serde_json::from_slice(&up_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let doc_id = detail["docId"].as_str().unwrap().to_string();
    let layout_id = detail["layouts"][0]["layoutId"]
        .as_str()
        .unwrap()
        .to_string();
    let tiles_url = detail["layouts"][0]["tilesUrl"]
        .as_str()
        .unwrap()
        .to_string();

    tokio::task::spawn_blocking(move || {
        fifth_paused_rx
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
    })
    .await
    .unwrap();

    // Immediately call `GET .../tiles/0/xcf` WITHOUT polling the manifest first.
    let t0 = Instant::now();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles/0/xcf"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(t0.elapsed() < Duration::from_millis(80));

    resume_tx.send(()).unwrap();
    wait_layout_all_tiles_ready(&app, &tiles_url).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clicked_later_tile_preempts_earlier_batch_siblings_and_returns_200_independently() {
    let tmp = TempDir::new().expect("tempdir");
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.max_concurrent_conversions = 1;
    cfg.progressive_threshold_prims = 20;

    let mut state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();

    // Slow down every tile pack sync (`n >= 3`) by 35 ms so a full 16-tile batch takes ~560 ms
    // (> 250 ms INTERACTIVE_WAIT_BUDGET), proving tile 14 only returns 200 if preempted & flushed early!
    let sync_seq = Arc::new(AtomicUsize::new(0));
    let (tile0_started_tx, tile0_started_rx) = mpsc::channel::<()>();
    let seq_hook = Arc::clone(&sync_seq);
    state.pack = Arc::new(
        PackStore::open(tmp.path().join("packs"))
            .unwrap()
            .with_sync_hook(Arc::new(move |_kind, _seq| {
                let n = seq_hook.fetch_add(1, Ordering::AcqRel) + 1;
                if n == 3 {
                    let _ = tile0_started_tx.send(());
                }
                if n >= 3 {
                    std::thread::sleep(Duration::from_millis(35));
                }
            })),
    );
    let app = build_app_router_with_state(state.clone());

    let boundary = "----xcadClickPreemptBoundary";
    let body = build_multipart_upload(
        boundary,
        "click_t14.dxf",
        &build_16_tile_synthetic_dxf(false),
    );
    let up_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/drawings")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let detail: Value =
        serde_json::from_slice(&up_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let doc_id = detail["docId"].as_str().unwrap().to_string();
    let layout_id = detail["layouts"][0]["layoutId"]
        .as_str()
        .unwrap()
        .to_string();
    let tiles_url = detail["layouts"][0]["tilesUrl"]
        .as_str()
        .unwrap()
        .to_string();

    tokio::task::spawn_blocking(move || {
        tile0_started_rx
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
    })
    .await
    .unwrap();

    // Request tile 14 while tile 0 is still writing: tile 14 must jump ahead of tiles 1..13,
    // flush immediately upon write, and return `200 OK` well within the 250 ms interactive budget!
    let req_start = Instant::now();
    let t14_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles/14/xcf"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        t14_resp.status(),
        StatusCode::OK,
        "clicked tile 14 must preempt unboosted siblings and return 200 OK"
    );
    assert!(req_start.elapsed() < Duration::from_millis(240));

    // Confirm unclicked middle tiles (e.g. tile 10) are still `"building"` right after tile 14 succeeded!
    let (_, tile10) = state
        .repo
        .get_tile_for_document(&doc_id, &layout_id, 10)
        .unwrap()
        .unwrap();
    assert_eq!(
        tile10.state, "building",
        "tile 14 must become ready independently before earlier unboosted sibling tile 10"
    );

    wait_layout_all_tiles_ready(&app, &tiles_url).await;
    assert_eq!(
        state
            .telemetry
            .bg_errors_total
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unstalled_16_tile_import_preserves_three_sqlite_commits() {
    let tmp = TempDir::new().expect("tempdir");
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.progressive_threshold_prims = 20;
    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();
    state.repo.telemetry().reset();
    let app = build_app_router_with_state(state.clone());

    let boundary = "----xcadThreeCommitsBoundary";
    let body = build_multipart_upload(
        boundary,
        "single_layout_16.dxf",
        &build_16_tile_synthetic_dxf(false),
    );
    let up_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/drawings")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up_resp.status(), StatusCode::CREATED);
    let detail: Value =
        serde_json::from_slice(&up_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let layouts = detail["layouts"].as_array().unwrap();
    assert_eq!(layouts.len(), 1);
    assert_eq!(layouts[0]["tileCount"].as_u64(), Some(16));

    for lay in layouts {
        wait_layout_all_tiles_ready(&app, lay["tilesUrl"].as_str().unwrap()).await;
    }

    // 1 initial upload commit + 1 search.xcf commit + 1 batched 16-tile commit = 3 commits (down from 18)!
    let commits = state.repo.telemetry().snapshot().tx_commits_total;
    assert_eq!(
        commits, 3,
        "expected 3 SQLite commits for unstalled 16-tile import, got {commits}"
    );
}
