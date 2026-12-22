//! Baseline verification and mixed-workload contention benchmark for `xcad-storage`
//! lock-free database telemetry (`DbTelemetry` / `Log2Histogram`).
//!
//! Environment overrides for reproducible full-scale A/B benchmarking:
//!   - `XCAD_BENCH_READERS`: concurrent reader threads (default `8`)
//!   - `XCAD_BENCH_ROUNDS`:  write rounds × (64 tile commits + 8 annotations) (default `3`)
//!   - `XCAD_BENCH_JSON_OUT`: optional file path to write structured JSON baseline summary

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Instant;
use tempfile::TempDir;
use xcad_storage::{
    Log2Histogram, NewAnnotationInput, NewDocumentInput, NewLayoutTileInput, NewLayoutV3Input,
    NewRevisionInput, StorageRepo, ANNOTATION_KINDS, CURRENT_XCF_ENCODER_VERSION,
};

fn env_usize(key: &str, default_val: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(default_val)
}

fn make_annotation_input(
    annotation_id: String,
    doc_id: &str,
    rev_id: &str,
    idx: usize,
) -> NewAnnotationInput {
    NewAnnotationInput {
        annotation_id,
        doc_id: doc_id.to_string(),
        created_rev_id: rev_id.to_string(),
        layout_name: "Model".to_string(),
        kind: ANNOTATION_KINDS[0].to_string(),
        anchor_mode: "entity".to_string(),
        entity_handle: 0x1000 + idx as u64,
        viewport_id: 0,
        entity_geom_hash32: 0xABCD_0000u32.wrapping_add(idx as u32),
        entity_bbox_wcs_json: Some("[100.0,200.0,320.0,450.0]".to_string()),
        anchor_wcs_json: "[100.0,200.0]".to_string(),
        geometry_json: r#"{"kind":3,"params":[100.0,200.0,320.0,450.0]}"#.to_string(),
        style_json: r##"{"color":"#ef4444","strokeWidth":2}"##.to_string(),
        content_text: format!("review-note-{idx}"),
        status: "open".to_string(),
        severity: "major".to_string(),
        assignee: "reviewer-b".to_string(),
        author_sub: "reviewer-a".to_string(),
        author_name: "Reviewer A".to_string(),
        author_role: "reviewer".to_string(),
        snapshot_hash64: None,
        attachments_json: "[]".to_string(),
        created_at_ms: 1_765_000_001_000 + idx as i64,
    }
}

fn seed_progressive_drawing(repo: &StorageRepo, doc_id: &str, rev_id: &str, layout_id: &str) {
    let doc = NewDocumentInput {
        doc_id: doc_id.to_string(),
        title: "synthetic_progressive_baseline.dxf".to_string(),
        created_at_ms: 1_765_000_000_000,
    };
    let rev = NewRevisionInput {
        rev_id: rev_id.to_string(),
        doc_id: doc_id.to_string(),
        rev_no: 1,
        source_sha256: "ab".repeat(32),
        source_format: "DXF".to_string(),
        source_vol_seq: 1,
        source_offset: 32,
        source_stored_len: 52_428_800,
        source_raw_len: Some(52_428_800),
        status: "ready".to_string(),
        created_at_ms: 1_765_000_000_000,
    };
    let layout = NewLayoutV3Input {
        layout_id: layout_id.to_string(),
        rev_id: rev_id.to_string(),
        layout_index: 0,
        name: "Model".to_string(),
        is_paper: false,
        xcf_vol_seq: 1,
        xcf_offset: 32,
        xcf_stored_len: 1_048_576,
        xcf_raw_len: 4_194_304,
        etag: "0123456789abcdef".to_string(),
        prim_count: 1_250_000,
        xcf_mode: 1,
        tile_count: 64,
        conversion_state: "ready".to_string(),
        layout_generation: 1,
        search_vol_seq: 0,
        search_offset: 0,
        search_stored_len: 0,
        search_raw_len: 0,
        search_etag: String::new(),
        encoder_version: CURRENT_XCF_ENCODER_VERSION,
    };
    let tiles: Vec<NewLayoutTileInput> = (0..64u16)
        .map(|tid| NewLayoutTileInput {
            layout_id: layout_id.to_string(),
            tile_id: tid,
            rev_id: rev_id.to_string(),
            hilbert_code: u32::from(tid) * 4,
            bbox_rte: [
                f32::from(tid) * 10.0,
                0.0,
                f32::from(tid) * 10.0 + 10.0,
                10.0,
            ],
            xcf_vol_seq: 0,
            xcf_offset: 0,
            xcf_stored_len: 0,
            xcf_raw_len: 0,
            etag_xxh3: 0,
            prim_count: 18_000,
            state: "building".to_string(),
        })
        .collect();

    repo.insert_document_bundle_v3(&doc, &rev, &[layout], &tiles, &[], &[], &[])
        .expect("seed progressive bundle");

    for idx in 0..24 {
        let ann = make_annotation_input(format!("ann-seed-{idx:03}"), doc_id, rev_id, idx);
        repo.create_annotation(&ann).expect("seed annotation");
    }
}

#[test]
fn log2_histogram_percentiles_and_prometheus_exposition_are_accurate() {
    let hist = Log2Histogram::new();
    for _ in 0..50 {
        hist.record_us(1);
    }
    for _ in 0..45 {
        hist.record_us(64);
    }
    for _ in 0..5 {
        hist.record_us(4_000);
    }

    let snap = hist.snapshot();
    assert_eq!(snap.count, 100);
    assert_eq!(snap.max_us, 4_000);
    assert_eq!(snap.p50_us, 1);
    assert!(
        snap.p95_us >= 32 && snap.p95_us <= 64,
        "got p95={}",
        snap.p95_us
    );
    assert!(
        snap.p99_us >= 2_048 && snap.p99_us <= 4_000,
        "got p99={}",
        snap.p99_us
    );

    let mut prom = String::new();
    hist.write_prometheus(&mut prom, "xcad_test_latency_us", "Test histogram.");
    assert!(prom.contains("# TYPE xcad_test_latency_us histogram"));
    assert!(prom.contains("xcad_test_latency_us_bucket{le=\"1\"} 50"));
    assert!(prom.contains("xcad_test_latency_us_bucket{le=\"64\"} 95"));
    assert!(prom.contains("xcad_test_latency_us_bucket{le=\"+Inf\"} 100"));
    assert!(prom.contains("xcad_test_latency_us_count 100"));

    hist.reset();
    assert_eq!(hist.snapshot().count, 0);
}

#[test]
fn concurrent_histogram_scrape_preserves_inf_bucket_equals_count_invariant() {
    let hist = Arc::new(Log2Histogram::new());
    let done = Arc::new(AtomicBool::new(false));
    let barrier = Arc::new(Barrier::new(5));

    let mut writers = Vec::with_capacity(4);
    for t in 0..4u64 {
        let h = Arc::clone(&hist);
        let b = Arc::clone(&barrier);
        let d = Arc::clone(&done);
        writers.push(thread::spawn(move || {
            b.wait();
            let mut v = 1u64 + t * 17;
            while !d.load(Ordering::Relaxed) {
                h.record_us(v & 0xFFFF);
                v = v.wrapping_mul(6364136223846793005).wrapping_add(1);
            }
        }));
    }

    barrier.wait();
    let mut prom = String::with_capacity(1024);
    for _ in 0..5_000 {
        let snap = hist.snapshot();
        let sum_buckets: u64 = snap.buckets.iter().sum();
        assert_eq!(snap.count, sum_buckets);

        prom.clear();
        hist.write_prometheus(&mut prom, "m", "concurrent");
        let mut inf_val = None;
        let mut cnt_val = None;
        for line in prom.lines() {
            if let Some(rest) = line.strip_prefix("m_bucket{le=\"+Inf\"} ") {
                inf_val = rest.parse::<u64>().ok();
            } else if let Some(rest) = line.strip_prefix("m_count ") {
                cnt_val = rest.parse::<u64>().ok();
            }
        }
        assert_eq!(inf_val, cnt_val, "mismatch in scrape:\n{prom}");
    }
    done.store(true, Ordering::Relaxed);
    for w in writers {
        w.join().expect("writer join");
    }
}

#[test]
fn storage_telemetry_captures_mixed_read_write_baseline_metrics() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("xcad_obs_baseline.sqlite3");
    let repo = Arc::new(StorageRepo::open(&db_path).expect("open repo"));

    let doc_id = "doc-obs-001";
    let rev_id = "rev-obs-001";
    let layout_id = "lay-obs-001";
    seed_progressive_drawing(&repo, doc_id, rev_id, layout_id);
    repo.telemetry().reset();

    let num_readers = env_usize("XCAD_BENCH_READERS", 8);
    let rounds = env_usize("XCAD_BENCH_ROUNDS", 3);
    let barrier = Arc::new(Barrier::new(num_readers + 1));
    let writers_done = Arc::new(AtomicBool::new(false));

    let mut handles = Vec::with_capacity(num_readers);
    for r in 0..num_readers {
        let repo_r = Arc::clone(&repo);
        let bar = Arc::clone(&barrier);
        let done = Arc::clone(&writers_done);
        handles.push(thread::spawn(move || {
            bar.wait();
            let mut step = r as u16;
            let mut completed_reads = 0u64;
            while !done.load(Ordering::Acquire) || completed_reads < 16 {
                let tid = step % 64;
                let _ = repo_r
                    .get_tile_for_document(doc_id, layout_id, tid)
                    .expect("read tile");
                if step.is_multiple_of(4) {
                    let _ = repo_r
                        .list_tiles_for_layout(doc_id, layout_id)
                        .expect("list tiles");
                }
                if step.is_multiple_of(8) {
                    let _ = repo_r
                        .list_annotations(doc_id, Some("Model"))
                        .expect("list annotations");
                }
                step = step.wrapping_add(1);
                completed_reads += 1;
            }
        }));
    }

    barrier.wait();
    let t0 = Instant::now();
    for round in 0..rounds {
        for tid in 0..64u16 {
            repo.mark_tile_ready_for_gen(
                layout_id,
                tid,
                1,
                1,
                4096 + u64::from(tid) * 512,
                16_384,
                65_536,
                0xCAFE_0000_0000_0000u64 | u64::from(tid) | ((round as u64) << 16),
            )
            .expect("mark tile ready");
        }
        for a in 0..8usize {
            let idx = 1000 + round * 16 + a;
            let ann = make_annotation_input(format!("ann-live-{idx}"), doc_id, rev_id, idx);
            repo.create_annotation(&ann)
                .expect("create live annotation");
        }
    }
    let writer_ms = t0.elapsed().as_secs_f64() * 1000.0;
    writers_done.store(true, Ordering::Release);

    for h in handles {
        h.join().expect("reader thread join");
    }
    let wall_s = t0.elapsed().as_secs_f64().max(1e-6);

    // Exercise a stale-generation write that acquires the write lock & runs a check,
    // but rolls back without committing: write_exec increments while tx_commits_total does not.
    let stale_committed = repo
        .mark_tile_ready_for_gen(layout_id, 0, 999, 1, 4096, 16_384, 65_536, 0xDEAD)
        .expect("stale gen check");
    assert!(!stale_committed);

    let snap = repo.telemetry().snapshot();
    let expected_commits = (rounds * (64 + 8)) as u64;
    assert_eq!(snap.tx_commits_total, expected_commits);
    assert_eq!(snap.write_exec.count, expected_commits + 1);
    assert_eq!(snap.write_lock_wait.count, expected_commits + 1);
    assert!(snap.read_exec.count >= (num_readers * 16) as u64);
    assert_eq!(snap.read_exec.count, snap.read_lock_wait.count);

    let read_qps = snap.read_exec.count as f64 / wall_s;
    println!(
        "\n[xcad-storage baseline] readers={num_readers} rounds={rounds} | read_qps={read_qps:.0} | \
         read_wait_p95={}us p99={}us | read_exec_p50={}us | writes={} writer_ms={writer_ms:.2}",
        snap.read_lock_wait.p95_us,
        snap.read_lock_wait.p99_us,
        snap.read_exec.p50_us,
        snap.write_exec.count
    );

    let mut prom = String::new();
    repo.telemetry().write_prometheus(&mut prom);
    assert!(prom.contains("xcad_db_read_lock_wait_us_count"));
    assert!(prom.contains("xcad_db_write_exec_us_count"));
    assert!(prom.contains(&format!("xcad_db_tx_commits_total {expected_commits}")));

    if let Ok(json_path) = std::env::var("XCAD_BENCH_JSON_OUT") {
        let payload = format!(
            "{{\"readers\":{num_readers},\"rounds\":{rounds},\"read_qps\":{read_qps:.2},\
             \"read_wait_p50_us\":{},\"read_wait_p95_us\":{},\"read_wait_p99_us\":{},\
             \"read_exec_p50_us\":{},\"write_ops\":{},\"writer_ms\":{writer_ms:.3}}}\n",
            snap.read_lock_wait.p50_us,
            snap.read_lock_wait.p95_us,
            snap.read_lock_wait.p99_us,
            snap.read_exec.p50_us,
            snap.write_exec.count,
        );
        if let Some(parent) = std::path::Path::new(&json_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(json_path, payload).expect("write XCAD_BENCH_JSON_OUT");
    }
}
