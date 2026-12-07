//! Regression tests for progressive micro-batch tile visibility under stalled sibling
//! pack writes (`XCAD_MAX_CONCURRENCY=1`), independent interactive preemption of
//! clicked tiles inside an active micro-batch, and reserved-interactive-slot release (`#26` / PR `#27`).

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_server::{
    build_app_router_with_state, converter::SandboxVectorizerConverter, scheduler::TaskKey,
    AppState, ServerConfig,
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

async fn wait_layout_all_tiles_ready(app: &axum::Router, tiles_url: &str, require_search: bool) {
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
        let search_state = mf["searchState"].as_str().unwrap_or("building");
        let search_done = !require_search || search_state == "ready";
        if mf["conversionState"].as_str() == Some("ready")
            && tiles.iter().all(|t| t["state"].as_str() == Some("ready"))
            && search_done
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

    // Pause the 5th Xcf2d Pack data sync:
    //   #1 = Primary LOD0 XCF (`vol_2`), followed by 3 background Xcf2d slices,
    //   and #5 = PAUSED!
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

    // Wait on a blocking thread for the 5th Xcf2d Pack sync to pause.
    let (paused_kind, paused_n) = tokio::task::spawn_blocking(move || {
        fifth_paused_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("expected 5th pack sync to be reached")
    })
    .await
    .unwrap();
    assert_eq!(paused_kind, VolumeKind::Xcf2d);
    assert_eq!(paused_n, 5);

    // The background watchdog must publish the prefix even if nobody polls the manifest.
    // Wait for tile 0's post-commit notification before asserting the committed snapshot.
    let first_tile = TaskKey::Tile(layout_id.clone(), 0);
    tokio::time::timeout(Duration::from_secs(2), async {
        while state.scheduler.is_active(&first_tile) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("watchdog must publish tile 0 while sibling Pack sync is paused");

    // While the 5th Xcf2d Pack sync is paused:
    // 1. Reading the tile manifest MUST already show all previously written tiles as `"ready"`!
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
        "tile 0 must return 200 OK while later sibling tile sync is stalled"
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
    wait_layout_all_tiles_ready(&app, &tiles_url, false).await;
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
    // Exceed the 5s bounded pack gate so the background stall watchdog cannot pre-flush tile 0.
    cfg.tile_stall_flush_delay = Duration::from_secs(30);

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

    // Confirm via read-only repository lookup that tile 0 is still uncommitted (`building`)
    // before the direct tile GET exercises `flush_batch_if_tile_already_appended`.
    let (_, tile0_before) = state
        .repo
        .get_tile_for_document(&doc_id, &layout_id, 0)
        .unwrap()
        .unwrap();
    assert_eq!(tile0_before.state, "building");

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
    wait_layout_all_tiles_ready(&app, &tiles_url, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clicked_later_tile_preempts_earlier_batch_siblings_and_returns_200_independently() {
    let tmp = TempDir::new().expect("tempdir");
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.max_concurrent_conversions = 2;
    cfg.progressive_threshold_prims = 20;

    let mut state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();

    // Hold the single `bg_sem` slot during upload so we can complete `bg_search` deterministically
    // first, then arm bounded channel gates on the active 16-tile batch with zero timing sleeps!
    let tok_hold = state.scheduler.register_task(vec![TaskKey::Layout(
        "hold-bg-before-tile-gate".to_string(),
    )]);
    let bg_guard = state.scheduler.acquire_for_task(&tok_hold).await.unwrap();

    let gate_armed = Arc::new(AtomicBool::new(false));
    let tile_sync_seq = Arc::new(AtomicUsize::new(0));
    let (tile0_in_sync_tx, tile0_in_sync_rx) = mpsc::channel::<()>();
    let (release_tile0_tx, release_tile0_rx) = mpsc::channel::<()>();
    let release_tile0_rx = Arc::new(std::sync::Mutex::new(release_tile0_rx));
    let (checked_tile10_tx, checked_tile10_rx) = mpsc::channel::<()>();
    let checked_tile10_rx = Arc::new(std::sync::Mutex::new(checked_tile10_rx));

    let armed_hook = Arc::clone(&gate_armed);
    let seq_hook = Arc::clone(&tile_sync_seq);
    let rel_t0_hook = Arc::clone(&release_tile0_rx);
    let chk_t10_hook = Arc::clone(&checked_tile10_rx);
    state.pack = Arc::new(
        PackStore::open(tmp.path().join("packs"))
            .unwrap()
            .with_sync_hook(Arc::new(move |kind, _seq| {
                if kind != VolumeKind::Xcf2d || !armed_hook.load(Ordering::Acquire) {
                    return;
                }
                let k = seq_hook.fetch_add(1, Ordering::AcqRel) + 1;
                if k == 1 {
                    // Active append #1 = Tile 0: signal entry and hold until Tile 14 registers boost.
                    let _ = tile0_in_sync_tx.send(());
                    if let Ok(rx) = rel_t0_hook.lock() {
                        let _ = rx.recv_timeout(Duration::from_secs(3));
                    }
                } else if k == 3 {
                    // Active append #2 = preempted Tile 14 (passes freely);
                    // Active append #3 = Tile 1 (next unboosted sibling): hold until Tile 10 state is verified!
                    if let Ok(rx) = chk_t10_hook.lock() {
                        let _ = rx.recv_timeout(Duration::from_secs(3));
                    }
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
    assert_eq!(up_resp.status(), StatusCode::CREATED);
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
    let search_url = detail["layouts"][0]["searchUrl"]
        .as_str()
        .unwrap()
        .to_string();

    // Finish `bg_search` via interactive GET before arming the tile-only sync gate.
    let search_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(&search_url)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        search_resp.status() == StatusCode::OK || search_resp.status() == StatusCode::NOT_FOUND
    );

    gate_armed.store(true, Ordering::Release);
    drop(bg_guard);
    tok_hold.finish();

    // Wait for the active tile batch to enter Tile 0's pack sync.
    tokio::task::spawn_blocking(move || {
        tile0_in_sync_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("tile 0 must enter pack sync");
    })
    .await
    .unwrap();

    // Spawn `GET .../tiles/14/xcf`, wait until Tile 14's key is marked boosted, then release Tile 0!
    let app_t14 = app.clone();
    let uri_t14 = format!("/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles/14/xcf");
    let t14_task = tokio::spawn(async move {
        app_t14
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(uri_t14)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    });

    let key_t14 = TaskKey::Tile(layout_id.clone(), 14);
    let wait_boost_t0 = Instant::now();
    while !state.scheduler.is_key_boosted(&key_t14) {
        assert!(
            wait_boost_t0.elapsed() < Duration::from_secs(2),
            "timed out waiting for tile 14 boost registration"
        );
        tokio::task::yield_now().await;
    }
    release_tile0_tx.send(()).unwrap();

    let t14_resp = t14_task.await.unwrap();
    assert_eq!(
        t14_resp.status(),
        StatusCode::OK,
        "clicked tile 14 must preempt unboosted siblings 1..13 and return 200 OK"
    );

    // Unboosted siblings 1..13 are gated at sync #3, so tile 10 MUST still be `"building"`!
    let (_, tile10) = state
        .repo
        .get_tile_for_document(&doc_id, &layout_id, 10)
        .unwrap()
        .unwrap();
    assert_eq!(
        tile10.state, "building",
        "tile 14 must become ready independently before earlier unboosted sibling tile 10"
    );

    checked_tile10_tx.send(()).unwrap();
    wait_layout_all_tiles_ready(&app, &tiles_url, true).await;
    assert_eq!(
        state
            .telemetry
            .bg_errors_total
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn boosted_tile_releases_reserved_interactive_permit_before_unboosted_siblings() {
    let tmp = TempDir::new().expect("tempdir");
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.max_concurrent_conversions = 2; // 1 bg_sem + 1 reserved interactive slot
    cfg.progressive_threshold_prims = 20;

    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();

    // Saturate the single `bg_sem` slot for the entire first phase so the 16-tile batch stays queued.
    let tok_bg_hold = state
        .scheduler
        .register_task(vec![TaskKey::Layout("long-bg-holder".to_string())]);
    let bg_guard = state
        .scheduler
        .acquire_for_task(&tok_bg_hold)
        .await
        .unwrap();

    let app = build_app_router_with_state(state.clone());
    let boundary = "----xcadInteractiveReleaseBoundary";
    let body = build_multipart_upload(
        boundary,
        "release_slot.dxf",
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
    let doc_id = detail["docId"].as_str().unwrap().to_string();
    let layout_id = detail["layouts"][0]["layoutId"]
        .as_str()
        .unwrap()
        .to_string();
    let tiles_url = detail["layouts"][0]["tilesUrl"]
        .as_str()
        .unwrap()
        .to_string();

    // Click tile 14 while `bg_sem` is saturated: batch borrows the reserved interactive slot,
    // publishes tile 14 (`200 OK`), and MUST immediately release the reserved interactive slot
    // rather than holding it across the remaining 15 unboosted siblings!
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
    assert_eq!(t14_resp.status(), StatusCode::OK);

    // Foreground permit acquisition MUST succeed immediately while `bg_guard` is still held
    // and unboosted sibling tile 10 is still waiting on `bg_sem`!
    let fg_guard = tokio::time::timeout(
        Duration::from_millis(100),
        state.scheduler.acquire_foreground(),
    )
    .await
    .expect("reserved interactive slot must be released immediately after boosted tile completes")
    .unwrap();
    drop(fg_guard);

    let (_, tile10) = state
        .repo
        .get_tile_for_document(&doc_id, &layout_id, 10)
        .unwrap()
        .unwrap();
    assert_eq!(tile10.state, "building");

    drop(bg_guard);
    tok_bg_hold.finish();
    wait_layout_all_tiles_ready(&app, &tiles_url, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unstalled_16_tile_import_preserves_three_sqlite_commits() {
    let tmp = TempDir::new().expect("tempdir");
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.progressive_threshold_prims = 20;
    // Disable real-time stall-watchdog threshold sensitivity on heavily loaded CI runners;
    // real stall-triggered publication is tested dedicatedly above.
    cfg.tile_stall_flush_delay = Duration::from_secs(3600);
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

    let layout_id = layouts[0]["layoutId"].as_str().unwrap().to_string();
    for lay in layouts {
        wait_layout_all_tiles_ready(&app, lay["tilesUrl"].as_str().unwrap(), true).await;
    }
    // Wait until background search and tile-batch tasks finish retiring their tokens so all
    // post-commit `tx_commits_total` counter increments have completed before sampling.
    let retire_t0 = Instant::now();
    while state
        .scheduler
        .is_active(&TaskKey::Search(layout_id.clone()))
        || (0..16u16).any(|tid| {
            state
                .scheduler
                .is_active(&TaskKey::Tile(layout_id.clone(), tid))
        })
    {
        assert!(
            retire_t0.elapsed() < Duration::from_secs(2),
            "background tasks did not retire within 2s after manifest convergence"
        );
        tokio::task::yield_now().await;
    }

    // 1 initial upload commit + 1 search.xcf commit + 1 batched 16-tile commit = 3 commits (down from 18)!
    let commits = state.repo.telemetry().snapshot().tx_commits_total;
    assert_eq!(
        commits, 3,
        "expected 3 SQLite commits for unstalled 16-tile import, got {commits}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn manifest_returns_committed_wal_snapshot_before_paused_tile_wal_write_releases() {
    let tmp = TempDir::new().expect("tempdir");
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.max_concurrent_conversions = 1; // XCAD_MAX_CONCURRENCY=1
    cfg.progressive_threshold_prims = 20;

    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();

    // Pause the server's own next tile-batch metadata WAL write inside its `BEGIN IMMEDIATE`
    // transaction (`mark_tiles_ready_batch_for_gen`) and verify `GET .../tiles` returns the
    // already-committed WAL snapshot BEFORE the write lock is released.
    let paused_once = Arc::new(AtomicBool::new(false));
    let (wal_paused_tx, wal_paused_rx) = mpsc::channel::<()>();
    let (release_wal_tx, release_wal_rx) = mpsc::channel::<()>();
    let release_wal_rx = Arc::new(std::sync::Mutex::new(release_wal_rx));

    let paused_flag = Arc::clone(&paused_once);
    let rel_hook = Arc::clone(&release_wal_rx);
    state.repo.set_tile_batch_write_hook(Some(Arc::new(move || {
        if !paused_flag.swap(true, Ordering::AcqRel) {
            let _ = wal_paused_tx.send(());
            if let Ok(rx) = rel_hook.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
        }
    })));

    let app = build_app_router_with_state(state.clone());
    let boundary = "----xcadPausedWalManifestBoundary";
    let body = build_multipart_upload(
        boundary,
        "paused_wal_manifest.dxf",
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
    let tiles_url = detail["layouts"][0]["tilesUrl"]
        .as_str()
        .unwrap()
        .to_string();

    tokio::task::spawn_blocking(move || {
        wal_paused_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("tile batch WAL write must enter paused hook");
    })
    .await
    .unwrap();

    // While the server's tile metadata WAL write is paused (`release_wal_tx` NOT yet sent!),
    // `GET .../tiles` MUST complete quickly from the WAL read pool with the committed snapshot!
    let mf_start = Instant::now();
    let mf_resp = tokio::time::timeout(
        Duration::from_millis(200),
        app.clone().oneshot(
            Request::builder()
                .method("GET")
                .uri(&tiles_url)
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await
    .expect("manifest GET must complete before paused WAL write releases")
    .unwrap();
    assert_eq!(mf_resp.status(), StatusCode::OK);
    assert!(
        mf_start.elapsed() < Duration::from_millis(100),
        "manifest GET waited on paused WAL write: {:?}",
        mf_start.elapsed()
    );
    let mf: Value =
        serde_json::from_slice(&mf_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(mf["tileCount"].as_u64(), Some(16));
    assert!(mf["tiles"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["state"].as_str() == Some("building")));

    // Release the paused WAL write and verify background commit finishes cleanly.
    state.repo.set_tile_batch_write_hook(None);
    release_wal_tx.send(()).unwrap();
    wait_layout_all_tiles_ready(&app, &tiles_url, true).await;
    assert_eq!(state.telemetry.bg_errors_total.load(Ordering::Relaxed), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clicked_staged_tile_0_returns_202_before_independent_write_lock_releases() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("xcad_meta.sqlite3");
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.max_concurrent_conversions = 1; // XCAD_MAX_CONCURRENCY=1
    cfg.progressive_threshold_prims = 20;
    // Hold staged tiles in `ready_unflushed` while Pack sync #5 pauses so clicking tile 0
    // directly exercises `flush_batch_if_tile_already_appended` under a held external write lock.
    cfg.tile_stall_flush_delay = Duration::from_secs(30);

    let mut state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();

    // Exercise a real SQLITE_BUSY on the server connection before releasing the other writer.
    // Keep its timeout longer than the interactive budget and shorter than the Pack gate.
    state
        .repo
        .with_uncommitted_immediate_write(|tx| {
            tx.busy_timeout(Duration::from_millis(650))?;
            Ok(())
        })
        .unwrap();
    let sync_seq = Arc::new(AtomicUsize::new(0));
    let (fifth_paused_tx, fifth_paused_rx) = mpsc::channel::<()>();
    let (resume_pack_tx, resume_pack_rx) = mpsc::channel::<()>();
    let resume_pack_rx = Arc::new(std::sync::Mutex::new(resume_pack_rx));

    let seq_hook = Arc::clone(&sync_seq);
    let resume_hook = Arc::clone(&resume_pack_rx);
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

    let boundary = "----xcadStagedTile202Boundary";
    let body = build_multipart_upload(
        boundary,
        "staged_t0_locked.dxf",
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
    let doc_id = detail["docId"].as_str().unwrap().to_string();
    let layout_id = detail["layouts"][0]["layoutId"]
        .as_str()
        .unwrap()
        .to_string();
    let tiles_url = detail["layouts"][0]["tilesUrl"]
        .as_str()
        .unwrap()
        .to_string();

    // Wait until tile 0 is already appended to Pack (`ready_unflushed`) and metadata is uncommitted.
    tokio::task::spawn_blocking(move || {
        fifth_paused_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("5th Xcf2d pack sync must pause with tile 0 staged");
    })
    .await
    .unwrap();

    // Hold `BEGIN IMMEDIATE` on an independent SQLite connection so any flush of tile 0 blocks.
    let (ext_locked_tx, ext_locked_rx) = mpsc::channel::<()>();
    let (release_ext_tx, release_ext_rx) = mpsc::channel::<()>();
    let ext_lock_holder = std::thread::spawn(move || {
        let ext_repo = xcad_storage::StorageRepo::open_with_pool_size(&db_path, 0)
            .expect("open independent sqlite connection");
        ext_repo
            .with_uncommitted_immediate_write(|_tx| {
                ext_locked_tx.send(()).unwrap();
                let _ = release_ext_rx.recv_timeout(Duration::from_secs(5));
                Ok(())
            })
            .expect("external BEGIN IMMEDIATE");
    });
    tokio::task::spawn_blocking(move || {
        ext_locked_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("external BEGIN IMMEDIATE must lock");
    })
    .await
    .unwrap();

    // Clicking tile 0 while `BEGIN IMMEDIATE` is STILL held MUST return `202 Accepted` within the
    // single shared 250 ms interactive budget BEFORE `release_ext_tx` releases the write lock!
    let t0_uri = format!("/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles/0/xcf");
    let writes_before_click = state.repo.telemetry().snapshot().write_exec.count;
    let click_start = Instant::now();
    let click_resp = tokio::time::timeout(
        Duration::from_millis(800),
        app.clone().oneshot(
            Request::builder()
                .method("GET")
                .uri(&t0_uri)
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await
    .expect("tile 0 GET must complete within 250ms budget before write lock releases")
    .unwrap();
    let click_elapsed = click_start.elapsed();
    assert_eq!(
        click_resp.status(),
        StatusCode::ACCEPTED,
        "staged tile 0 click must return 202 when SQLite write lock exceeds 250ms budget"
    );
    // Allow scheduling jitter, but two full 250 ms waits must fail this assertion.
    assert!(
        click_elapsed >= Duration::from_millis(200) && click_elapsed < Duration::from_millis(475),
        "expected ~250ms bounded wait, got {click_elapsed:?}"
    );

    // A plain scheduler boost cannot finish a metadata write while the Pack gate is closed.
    // Observing the attempted transaction proves the direct flush ran and timed out on SQLite.
    tokio::time::timeout(Duration::from_secs(2), async {
        while state.repo.telemetry().snapshot().write_exec.count == writes_before_click {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("the staged tile must attempt its ready transaction before the writer releases");

    // Release external write lock + paused pack sync; background flush completes and tile 0 serves 200 OK.
    release_ext_tx.send(()).unwrap();
    resume_pack_tx.send(()).unwrap();
    tokio::task::spawn_blocking(move || {
        ext_lock_holder.join().expect("ext_lock_holder join");
    })
    .await
    .unwrap();

    wait_layout_all_tiles_ready(&app, &tiles_url, true).await;
    let ready_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(&t0_uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ready_resp.status(), StatusCode::OK);
    assert_eq!(state.telemetry.bg_errors_total.load(Ordering::Relaxed), 0);
}
