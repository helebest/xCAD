//! End-to-end progressive CAD corpus concurrency & SQLite telemetry benchmark (`#26`).
//!
//! Evaluates both:
//!   1. Single-client sequential upload + progressive Hilbert tile convergence (`converge_ms`,
//!      `db_tx_commits_delta`, `db_read_wait_p50/p95/p99_us`, `db_read_exec_p50_us`, `parse_ms`,
//!      `vec_ms`, `pack_ms`, `xcf_read_ms`).
//!   2. Multi-viewer concurrent collaborative read load (`12` concurrent readers polling
//!      drawing detail, tile manifests, XCF slices, and review annotations) simultaneously
//!      with progressive multi-drawing ingestion + tile persistence + live annotation writes.
//!
//! Public-repo safe:
//!   - Reads external `.dwg`/`.dxf` files from `XCAD_BENCH_CORPUS_DIR` when set, anonymizing
//!     every sample strictly as `corpus-<sha256_12>`.
//!   - Falls back to a deterministic in-memory multi-layout progressive DXF when unset (`0 skipped`).
//!   - Writes structured JSON to `XCAD_CORPUS_PERF_JSON_OUT` when set.

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_server::{
    build_app_router_with_state, converter::SandboxVectorizerConverter, AppState, ServerConfig,
};
use xcad_storage::{bucket_upper_bound_us, HistogramSnapshot, Log2Histogram, HIST_BUCKETS};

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

fn build_synthetic_progressive_dxf(entity_pairs: usize) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(entity_pairs * 160 + 512);
    s.push_str("0\nSECTION\n2\nENTITIES\n");
    for i in 0..entity_pairs {
        let x0 = (i % 32) as f64 * 25.0;
        let y0 = (i / 32) as f64 * 25.0;
        let _ = write!(
            s,
            "0\nLINE\n5\n{:X}\n8\nWALL\n10\n{x0:.1}\n20\n{y0:.1}\n11\n{:.1}\n21\n{:.1}\n",
            0x200 + i * 2,
            x0 + 20.0,
            y0 + 15.0
        );
        let _ = write!(
            s,
            "0\nLINE\n5\n{:X}\n67\n1\n8\nSHEET\n410\nPaper1\n10\n{x0:.1}\n20\n{y0:.1}\n11\n{:.1}\n21\n{:.1}\n",
            0x201 + i * 2,
            x0 + 10.0,
            y0 + 10.0
        );
    }
    s.push_str("0\nENDSEC\n0\nEOF\n");
    s.into_bytes()
}

fn parse_server_timing_ms(header_val: &str, metric: &str) -> Option<f64> {
    let prefix = format!("{metric};dur=");
    for part in header_val.split(',') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix(&prefix) {
            let num_str = rest.split(';').next().unwrap_or(rest).trim();
            if let Ok(v) = num_str.parse::<f64>() {
                if v.is_finite() && v >= 0.0 {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn percentile_from_delta_buckets(buckets: &[u64; HIST_BUCKETS], total: u64, pct: u64) -> u64 {
    if total == 0 {
        return 0;
    }
    let target = (total.saturating_mul(pct)).div_ceil(100).max(1);
    let mut highest_nonempty_hi = 0u64;
    for (i, &cnt) in buckets.iter().enumerate() {
        if cnt > 0 {
            highest_nonempty_hi = if i < HIST_BUCKETS - 1 {
                bucket_upper_bound_us(i)
            } else {
                bucket_upper_bound_us(HIST_BUCKETS - 2) * 2
            };
        }
    }
    let mut cum = 0u64;
    for (i, &cnt) in buckets.iter().enumerate() {
        if cnt == 0 {
            continue;
        }
        let prev_cum = cum;
        cum = cum.saturating_add(cnt);
        if cum >= target {
            let lo = if i == 0 {
                0
            } else {
                bucket_upper_bound_us(i - 1)
            };
            let hi = if i < HIST_BUCKETS - 1 {
                bucket_upper_bound_us(i)
            } else {
                highest_nonempty_hi.max(lo)
            };
            let rank = target.saturating_sub(prev_cum);
            let span = hi.saturating_sub(lo);
            return lo.saturating_add(span.saturating_mul(rank) / cnt.max(1));
        }
    }
    highest_nonempty_hi
}

fn histogram_delta_percentiles(
    before: &HistogramSnapshot,
    after: &HistogramSnapshot,
) -> (u64, u64, u64, u64) {
    let mut delta_buckets = [0u64; HIST_BUCKETS];
    let mut total = 0u64;
    for (i, slot) in delta_buckets.iter_mut().enumerate() {
        let d = after.buckets[i].saturating_sub(before.buckets[i]);
        *slot = d;
        total = total.saturating_add(d);
    }
    if total == 0 {
        return (0, 0, 0, 0);
    }
    if total == 1 {
        let exact = after.sum_us.saturating_sub(before.sum_us);
        return (1, exact, exact, exact);
    }
    let p50 = percentile_from_delta_buckets(&delta_buckets, total, 50);
    let p95 = percentile_from_delta_buckets(&delta_buckets, total, 95);
    let p99 = percentile_from_delta_buckets(&delta_buckets, total, 99);
    (total, p50, p95, p99)
}

fn load_samples_from_dir(dir: &std::path::Path) -> Vec<(String, String, Vec<u8>)> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("failed reading configured corpus directory")
        .filter_map(|e| e.ok().map(|d| d.path()))
        .filter(|p| {
            p.is_file()
                && p.extension().and_then(|s| s.to_str()).is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("dwg") || ext.eq_ignore_ascii_case("dxf")
                })
        })
        .collect();
    paths.sort();
    let mut samples = Vec::with_capacity(paths.len());
    for p in paths {
        let raw = std::fs::read(&p).expect("read corpus drawing");
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("dwg")
            .to_ascii_lowercase();
        let digest = hex::encode(Sha256::digest(&raw));
        let anon_id = format!("corpus-{}", &digest[..12]);
        samples.push((anon_id, ext, raw));
    }
    samples.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        !samples.is_empty(),
        "XCAD_BENCH_CORPUS_DIR contained zero top-level .dwg/.dxf drawings"
    );
    samples
}

fn load_corpus_or_synthetic() -> (Vec<(String, String, Vec<u8>)>, bool) {
    if let Ok(dir_str) = std::env::var("XCAD_BENCH_CORPUS_DIR") {
        let trimmed = dir_str.trim();
        if !trimmed.is_empty() {
            return (load_samples_from_dir(std::path::Path::new(trimmed)), true);
        }
    }

    let synth = build_synthetic_progressive_dxf(160);
    let digest = hex::encode(Sha256::digest(&synth));
    (
        vec![(format!("synth-{}", &digest[..12]), "dxf".to_string(), synth)],
        false,
    )
}

async fn wait_all_layouts_converged(app: &axum::Router, layouts: &[Value], anon_id: &str) {
    for lay_val in layouts {
        let lay_tiles_url = lay_val["tilesUrl"].as_str().expect("layout tilesUrl");
        let mut converged = false;
        for _ in 0..2_500 {
            let mf_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("GET")
                        .uri(lay_tiles_url)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(mf_resp.status(), StatusCode::OK);
            let mf_bytes = mf_resp.into_body().collect().await.unwrap().to_bytes();
            let mf: Value = serde_json::from_slice(&mf_bytes).unwrap();
            let conv_ready = mf["conversionState"].as_str() == Some("ready");
            let tiles_arr = mf["tiles"].as_array().unwrap();
            let all_tiles_ready = tiles_arr
                .iter()
                .all(|t| t["state"].as_str() == Some("ready"));
            let search_state = mf["searchState"].as_str().unwrap_or("building");
            let search_ok = search_state == "ready" || search_state == "none";
            if conv_ready && all_tiles_ready && search_ok {
                converged = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(
            converged,
            "layout {lay_tiles_url} did not converge to ready within polling budget for {anon_id}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn progressive_corpus_sequential_and_concurrent_viewer_telemetry_audit() {
    let (samples, is_external_corpus) = load_corpus_or_synthetic();
    let boundary = "----xcadSqlitePerfBoundary2026";

    // --- Phase 1: Single-Client Sequential Upload + Progressive Convergence ---
    let tmp_seq = TempDir::new().expect("tempdir seq");
    let mut cfg_seq = ServerConfig::new(tmp_seq.path());
    if !is_external_corpus {
        cfg_seq.progressive_threshold_prims = 20;
    }
    let state_seq = AppState::from_config(cfg_seq, Arc::new(SandboxVectorizerConverter::default()))
        .expect("state seq");
    state_seq.repo.telemetry().reset();
    let app_seq = build_app_router_with_state(state_seq.clone());

    let mut seq_json = Vec::with_capacity(samples.len());
    let mut total_seq_commits = 0u64;
    let mut total_seq_converge_ms = 0.0f64;

    for (anon_id, ext, bytes) in &samples {
        let before_snap = state_seq.repo.telemetry().snapshot();
        let upload_name = format!("{anon_id}.{ext}");
        let body = build_multipart_upload(boundary, &upload_name, bytes);

        let resp = app_seq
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
        assert_eq!(resp.status(), StatusCode::CREATED);
        let st_hdr = resp
            .headers()
            .get("server-timing")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let parse_ms = parse_server_timing_ms(&st_hdr, "parse").expect("parse dur");
        let vec_ms = parse_server_timing_ms(&st_hdr, "vec").expect("vec dur");
        let pack_ms = parse_server_timing_ms(&st_hdr, "pack").expect("pack dur");

        let resp_bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let detail: Value = serde_json::from_slice(&resp_bytes).unwrap();
        let layouts = detail["layouts"].as_array().expect("layouts").clone();
        let primary = &layouts[0];
        let prim_count = primary["primCount"].as_u64().unwrap_or(0);
        let tile_count = primary["tileCount"].as_u64().unwrap_or(0);
        let xcf_url = primary["xcfUrl"].as_str().unwrap().to_string();

        let conv_t0 = Instant::now();
        wait_all_layouts_converged(&app_seq, &layouts, anon_id).await;
        let converge_ms = conv_t0.elapsed().as_secs_f64() * 1000.0;

        let xcf_resp = app_seq
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(&xcf_url)
                    .header("accept-encoding", "zstd")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(xcf_resp.status(), StatusCode::OK);
        let xcf_st = xcf_resp
            .headers()
            .get("server-timing")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let xcf_read_ms = parse_server_timing_ms(xcf_st, "pack_read").expect("pack_read dur");

        let after_snap = state_seq.repo.telemetry().snapshot();
        let commits_delta = after_snap
            .tx_commits_total
            .saturating_sub(before_snap.tx_commits_total);
        let (sample_reads, sample_wait_p50, sample_wait_p95, sample_wait_p99) =
            histogram_delta_percentiles(&before_snap.read_lock_wait, &after_snap.read_lock_wait);
        let (_, sample_exec_p50, _, _) =
            histogram_delta_percentiles(&before_snap.read_exec, &after_snap.read_exec);
        total_seq_commits += commits_delta;
        total_seq_converge_ms += converge_ms;

        seq_json.push(json!({
            "sample_id": anon_id,
            "source_bytes": bytes.len(),
            "layouts": layouts.len(),
            "primary_prims": prim_count,
            "tile_count": tile_count,
            "parse_ms": (parse_ms * 1000.0).round() / 1000.0,
            "vec_ms": (vec_ms * 1000.0).round() / 1000.0,
            "pack_ms": (pack_ms * 1000.0).round() / 1000.0,
            "converge_ms": (converge_ms * 1000.0).round() / 1000.0,
            "xcf_read_ms": (xcf_read_ms * 1000.0).round() / 1000.0,
            "db_tx_commits": commits_delta,
            "db_read_count": sample_reads,
            "db_read_wait_p50_us": sample_wait_p50,
            "db_read_wait_p95_us": sample_wait_p95,
            "db_read_wait_p99_us": sample_wait_p99,
            "db_read_exec_p50_us": sample_exec_p50,
        }));
    }

    assert_eq!(
        state_seq.telemetry.bg_errors_total.load(Ordering::Relaxed),
        0
    );
    let seq_db_snap = state_seq.repo.telemetry().snapshot();

    // --- Phase 2: 12 Concurrent Viewers Reading Metadata/Tiles/Annotations During Corpus Ingest ---
    let tmp_conc = TempDir::new().expect("tempdir conc");
    let mut cfg_conc = ServerConfig::new(tmp_conc.path());
    if !is_external_corpus {
        cfg_conc.progressive_threshold_prims = 20;
    }
    let state_conc =
        AppState::from_config(cfg_conc, Arc::new(SandboxVectorizerConverter::default()))
            .expect("state conc");
    let app_conc = build_app_router_with_state(state_conc.clone());

    let largest = samples
        .iter()
        .max_by_key(|s| s.2.len())
        .expect("at least one sample");
    let seed_body = build_multipart_upload(
        boundary,
        &format!("{}.{}", largest.0, largest.1),
        &largest.2,
    );
    let seed_resp = app_conc
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/drawings")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(seed_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(seed_resp.status(), StatusCode::CREATED);
    let seed_detail: Value =
        serde_json::from_slice(&seed_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let seed_doc_id = seed_detail["docId"].as_str().unwrap().to_string();
    let seed_layouts = seed_detail["layouts"].as_array().unwrap().clone();
    wait_all_layouts_converged(&app_conc, &seed_layouts, &largest.0).await;
    let seed_layout_id = seed_layouts[0]["layoutId"].as_str().unwrap().to_string();
    let seed_tile_count = seed_layouts[0]["tileCount"].as_u64().unwrap_or(0) as u16;

    for i in 0..12 {
        let ann_payload = serde_json::to_vec(&json!({
            "layoutId": seed_layout_id,
            "kind": "rect",
            "anchorMode": "manual_wcs",
            "anchorWcs": [10.0 + i as f64, 20.0 + i as f64],
            "geometry": { "min": [10.0, 20.0], "max": [120.0, 90.0] },
            "contentText": format!("seed-check-{i}")
        }))
        .unwrap();
        let ar = app_conc
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/drawings/{seed_doc_id}/annotations"))
                    .header("content-type", "application/json")
                    .body(Body::from(ann_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ar.status(), StatusCode::CREATED);
    }

    let stop = Arc::new(AtomicBool::new(false));
    let http_read_hist = Arc::new(Log2Histogram::new());
    let num_viewers = if is_external_corpus { 12usize } else { 6usize };
    // Warm-up barrier + start barrier guarantee all viewers establish active read load
    // BEFORE telemetry resets and ingestion begins, and only overlap requests are recorded.
    let warmup_done = Arc::new(tokio::sync::Barrier::new(num_viewers + 1));
    let measure_go = Arc::new(tokio::sync::Barrier::new(num_viewers + 1));

    let mut viewer_tasks = Vec::with_capacity(num_viewers);
    for v in 0..num_viewers {
        let app_v = app_conc.clone();
        let doc_v = seed_doc_id.clone();
        let lay_v = seed_layout_id.clone();
        let stop_v = Arc::clone(&stop);
        let hist_v = Arc::clone(&http_read_hist);
        let warmup_v = Arc::clone(&warmup_done);
        let go_v = Arc::clone(&measure_go);
        viewer_tasks.push(tokio::spawn(async move {
            // 1. Uncounted warm-up read establishing active reader task readiness.
            // Reach both barriers before asserting so a warm-up failure never hangs peers.
            let warm_res = app_v
                .clone()
                .oneshot(
                    Request::builder()
                        .method("GET")
                        .uri(format!("/api/v1/drawings/{doc_v}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await;
            let (warm_status, warm_body_ok) = match warm_res {
                Ok(resp) => {
                    let st = resp.status();
                    let body_ok = resp.into_body().collect().await.is_ok();
                    (Some(st), body_ok)
                }
                Err(_) => (None, false),
            };
            warmup_v.wait().await;
            go_v.wait().await;
            assert_eq!(warm_status, Some(StatusCode::OK), "viewer warm-up status");
            assert!(warm_body_ok, "viewer warm-up body read failed");

            // 2. Overlap measurement loop: record strictly while ingestion is active (`!stop_v`)
            let mut iter = v as u16;
            while !stop_v.load(Ordering::Acquire) {
                let uri = match iter % 4 {
                    0 => format!("/api/v1/drawings/{doc_v}/layouts/{lay_v}/tiles"),
                    1 if seed_tile_count > 0 => {
                        let tid = iter % seed_tile_count;
                        format!("/api/v1/drawings/{doc_v}/layouts/{lay_v}/tiles/{tid}/xcf")
                    }
                    2 => format!("/api/v1/drawings/{doc_v}/annotations"),
                    _ => format!("/api/v1/drawings/{doc_v}"),
                };
                let t0 = Instant::now();
                let resp = app_v
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method("GET")
                            .uri(&uri)
                            .header("accept-encoding", "zstd")
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(resp.status(), StatusCode::OK);
                let _ = resp.into_body().collect().await.unwrap();
                if !stop_v.load(Ordering::Acquire) {
                    let elapsed_us = u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX);
                    hist_v.record_us(elapsed_us);
                }
                iter = iter.wrapping_add(1);
                tokio::task::yield_now().await;
            }
        }));
    }

    warmup_done.wait().await;
    state_conc.repo.telemetry().reset();
    let ingest_t0 = Instant::now();
    measure_go.wait().await;

    for (idx, (anon_id, ext, bytes)) in samples.iter().enumerate() {
        let upload_name = format!("conc-{idx}-{anon_id}.{ext}");
        let body = build_multipart_upload(boundary, &upload_name, bytes);
        let resp = app_conc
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
        assert_eq!(resp.status(), StatusCode::CREATED);
        let detail: Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        let new_doc_id = detail["docId"].as_str().unwrap().to_string();
        let layouts = detail["layouts"].as_array().unwrap().clone();
        let primary_lid = layouts[0]["layoutId"].as_str().unwrap().to_string();

        for a in 0..4 {
            let ann_payload = serde_json::to_vec(&json!({
                "layoutId": primary_lid,
                "kind": "rect",
                "anchorMode": "manual_wcs",
                "anchorWcs": [50.0 + a as f64, 60.0],
                "geometry": { "min": [50.0, 60.0], "max": [150.0, 120.0] },
                "contentText": format!("live-note-{idx}-{a}")
            }))
            .unwrap();
            let ar = app_conc
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/v1/drawings/{new_doc_id}/annotations"))
                        .header("content-type", "application/json")
                        .body(Body::from(ann_payload))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(ar.status(), StatusCode::CREATED);
        }

        wait_all_layouts_converged(&app_conc, &layouts, anon_id).await;
    }

    // Snapshot overlap interval and telemetry immediately when ingestion completes,
    // before draining viewer shutdown tasks.
    stop.store(true, Ordering::Release);
    let ingest_wall_s = ingest_t0.elapsed().as_secs_f64().max(1e-6);
    let http_snap = http_read_hist.snapshot();
    let db_snap = state_conc.repo.telemetry().snapshot();

    for vt in viewer_tasks {
        vt.await.expect("viewer task join");
    }

    assert_eq!(
        state_conc.telemetry.bg_errors_total.load(Ordering::Relaxed),
        0
    );

    let db_read_qps = db_snap.read_exec.count as f64 / ingest_wall_s;
    let viewer_http_qps = http_snap.count as f64 / ingest_wall_s;

    println!(
        "\n[xcad-corpus-perf] seq_commits={total_seq_commits} seq_converge_ms={total_seq_converge_ms:.2} \
         seq_db_read_wait_p95={}us p99={}us (reads={}) | \
         conc_wall_ms={:.2} viewer_http_qps={viewer_http_qps:.0} viewer_p95_us={} viewer_p99_us={} | \
         db_read_qps={db_read_qps:.0} db_read_wait_p95={}us p99={}us db_commits={}",
        seq_db_snap.read_lock_wait.p95_us,
        seq_db_snap.read_lock_wait.p99_us,
        seq_db_snap.read_exec.count,
        ingest_wall_s * 1000.0,
        http_snap.p95_us,
        http_snap.p99_us,
        db_snap.read_lock_wait.p95_us,
        db_snap.read_lock_wait.p99_us,
        db_snap.tx_commits_total,
    );

    if let Ok(out_path) = std::env::var("XCAD_CORPUS_PERF_JSON_OUT") {
        let summary = json!({
            "sequential": {
                "total_tx_commits": total_seq_commits,
                "total_converge_ms": (total_seq_converge_ms * 1000.0).round() / 1000.0,
                "db_read_count": seq_db_snap.read_exec.count,
                "db_read_wait_p50_us": seq_db_snap.read_lock_wait.p50_us,
                "db_read_wait_p95_us": seq_db_snap.read_lock_wait.p95_us,
                "db_read_wait_p99_us": seq_db_snap.read_lock_wait.p99_us,
                "db_read_wait_max_us": seq_db_snap.read_lock_wait.max_us,
                "db_read_exec_p50_us": seq_db_snap.read_exec.p50_us,
                "db_write_exec_p50_us": seq_db_snap.write_exec.p50_us,
                "samples": seq_json,
            },
            "concurrent": {
                "viewers": num_viewers,
                "ingest_wall_ms": (ingest_wall_s * 1_000_000.0).round() / 1000.0,
                "viewer_http_reqs": http_snap.count,
                "viewer_http_qps": (viewer_http_qps * 100.0).round() / 100.0,
                "viewer_http_p50_us": http_snap.p50_us,
                "viewer_http_p95_us": http_snap.p95_us,
                "viewer_http_p99_us": http_snap.p99_us,
                "db_read_count": db_snap.read_exec.count,
                "db_read_qps": (db_read_qps * 100.0).round() / 100.0,
                "db_read_wait_p50_us": db_snap.read_lock_wait.p50_us,
                "db_read_wait_p95_us": db_snap.read_lock_wait.p95_us,
                "db_read_wait_p99_us": db_snap.read_lock_wait.p99_us,
                "db_read_exec_p50_us": db_snap.read_exec.p50_us,
                "db_write_exec_p50_us": db_snap.write_exec.p50_us,
                "db_tx_commits_total": db_snap.tx_commits_total,
            }
        });
        if let Some(parent) = std::path::Path::new(&out_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(out_path, serde_json::to_string_pretty(&summary).unwrap())
            .expect("write XCAD_CORPUS_PERF_JSON_OUT");
    }
}

#[test]
#[should_panic(expected = "XCAD_BENCH_CORPUS_DIR contained zero top-level .dwg/.dxf drawings")]
fn explicit_empty_corpus_dir_is_rejected() {
    let empty_dir = TempDir::new().expect("empty tempdir");
    let _ = load_samples_from_dir(empty_dir.path());
}
