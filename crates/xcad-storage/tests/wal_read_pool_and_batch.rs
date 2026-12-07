//! Integration tests for `StorageRepo` WAL read-only connection pool isolation,
//! `:memory:` fallback, `prepare_cached` consistency, and generation-guarded
//! micro-batched tile commits (`#26`).

use rusqlite::{Connection, TransactionBehavior};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use xcad_storage::{
    NewAnnotationInput, NewDocumentInput, NewLayoutTileInput, NewLayoutV3Input, NewRevisionInput,
    StorageRepo, TileReadySliceInput, ANNOTATION_KINDS, CURRENT_XCF_ENCODER_VERSION,
    DEFAULT_READ_POOL_SIZE,
};

fn seed_progressive_doc(
    repo: &StorageRepo,
    doc_id: &str,
    rev_id: &str,
    layout_id: &str,
    tiles: u16,
) {
    let doc = NewDocumentInput {
        doc_id: doc_id.to_string(),
        title: "pool_test_drawing.dxf".to_string(),
        created_at_ms: 1_765_100_000_000,
    };
    let rev = NewRevisionInput {
        rev_id: rev_id.to_string(),
        doc_id: doc_id.to_string(),
        rev_no: 1,
        source_sha256: "11".repeat(32),
        source_format: "DXF".to_string(),
        source_vol_seq: 1,
        source_offset: 32,
        source_stored_len: 8192,
        status: "ready".to_string(),
        created_at_ms: 1_765_100_000_000,
    };
    let layout = NewLayoutV3Input {
        layout_id: layout_id.to_string(),
        rev_id: rev_id.to_string(),
        layout_index: 0,
        name: "Model".to_string(),
        is_paper: false,
        xcf_vol_seq: 1,
        xcf_offset: 32,
        xcf_stored_len: 4096,
        xcf_raw_len: 16384,
        etag: "abcdef0123456789".to_string(),
        prim_count: 500_000,
        xcf_mode: 1,
        tile_count: u32::from(tiles),
        conversion_state: "ready".to_string(),
        layout_generation: 1,
        search_vol_seq: 0,
        search_offset: 0,
        search_stored_len: 0,
        search_raw_len: 0,
        search_etag: String::new(),
        encoder_version: CURRENT_XCF_ENCODER_VERSION,
    };
    let tile_inputs: Vec<NewLayoutTileInput> = (0..tiles)
        .map(|tid| NewLayoutTileInput {
            layout_id: layout_id.to_string(),
            tile_id: tid,
            rev_id: rev_id.to_string(),
            hilbert_code: u32::from(tid),
            bbox_rte: [0.0, 0.0, 100.0, 100.0],
            xcf_vol_seq: 0,
            xcf_offset: 0,
            xcf_stored_len: 0,
            xcf_raw_len: 0,
            etag_xxh3: 0,
            prim_count: 8_000,
            state: "building".to_string(),
        })
        .collect();

    repo.insert_document_bundle_v3(&doc, &rev, &[layout], &tile_inputs, &[], &[], &[])
        .expect("seed progressive doc");
}

#[test]
fn wal_read_pool_serves_concurrent_reads_without_blocking_on_active_write_tx() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("xcad_wal_pool.sqlite3");
    let repo = Arc::new(StorageRepo::open(&db_path).expect("open repo"));
    assert_eq!(repo.read_pool_size(), DEFAULT_READ_POOL_SIZE);

    seed_progressive_doc(&repo, "doc-p1", "rev-p1", "lay-p1", 16);
    repo.create_annotation(&NewAnnotationInput {
        annotation_id: "ann-p1".to_string(),
        doc_id: "doc-p1".to_string(),
        created_rev_id: "rev-p1".to_string(),
        layout_name: "Model".to_string(),
        kind: ANNOTATION_KINDS[0].to_string(),
        anchor_mode: "manual_wcs".to_string(),
        entity_handle: 0,
        viewport_id: 0,
        entity_geom_hash32: 0,
        entity_bbox_wcs_json: None,
        anchor_wcs_json: "[10.0,20.0]".to_string(),
        geometry_json: r#"{"text":"note"}"#.to_string(),
        style_json: r#"{"color":"red"}"#.to_string(),
        content_text: "hello".to_string(),
        status: "open".to_string(),
        severity: "minor".to_string(),
        assignee: String::new(),
        author_sub: "u1".to_string(),
        author_name: "User 1".to_string(),
        author_role: "reviewer".to_string(),
        snapshot_hash64: None,
        created_at_ms: 1_765_100_001_000,
    })
    .expect("seed annotation");

    // Hold an uncommitted `BEGIN IMMEDIATE` write lock on a separate connection while 8 threads read!
    let tx_held = Arc::new(Barrier::new(9));
    let readers_finished = Arc::new(Barrier::new(9));

    let db_path_w = db_path.clone();
    let tx_held_w = Arc::clone(&tx_held);
    let readers_finished_w = Arc::clone(&readers_finished);
    let writer_holder = thread::spawn(move || {
        let mut ext_writer = Connection::open(&db_path_w).expect("open external writer");
        ext_writer
            .busy_timeout(Duration::from_millis(5000))
            .expect("busy timeout");
        let tx = ext_writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .expect("begin immediate");
        tx.execute(
            "INSERT INTO xcad_bookmarks (bookmark_id, doc_id, layout_name, title, bbox_wcs_json, author_name, created_at_ms)
             VALUES ('bm-uncommitted', 'doc-p1', 'Model', 'Hold', '[0,0,10,10]', 'Writer', 1765100002000)",
            [],
        )
        .expect("uncommitted insert");
        tx_held_w.wait();
        // Wait until all 8 reader threads complete their concurrent WAL reads before rolling back!
        readers_finished_w.wait();
        drop(tx);
    });

    struct BarrierDropGuard(Arc<Barrier>);
    impl Drop for BarrierDropGuard {
        fn drop(&mut self) {
            self.0.wait();
        }
    }

    let mut reader_handles = Vec::with_capacity(8);
    for r in 0..8u16 {
        let repo_r = Arc::clone(&repo);
        let h1 = Arc::clone(&tx_held);
        let h2 = Arc::clone(&readers_finished);
        reader_handles.push(thread::spawn(move || {
            h1.wait();
            let _finish_on_exit = BarrierDropGuard(h2);
            let t0 = Instant::now();
            for step in 0..25u16 {
                let detail = repo_r
                    .get_document_detail("doc-p1")
                    .expect("get_document_detail")
                    .expect("doc exists");
                assert_eq!(detail.layouts.len(), 1);
                let (_, tiles) = repo_r
                    .list_tiles_for_layout("doc-p1", "lay-p1")
                    .expect("list_tiles")
                    .expect("layout exists");
                assert_eq!(tiles.len(), 16);
                let _ = repo_r
                    .get_tile_for_document("doc-p1", "lay-p1", (r + step) % 16)
                    .expect("get_tile")
                    .expect("tile exists");
                let anns = repo_r
                    .list_annotations("doc-p1", Some("Model"))
                    .expect("list_annotations");
                assert_eq!(anns.len(), 1);
                // Snapshot isolation: uncommitted bookmark must NOT be visible to WAL readers
                let bms = repo_r
                    .list_bookmarks("doc-p1", Some("Model"))
                    .expect("list_bookmarks");
                assert!(bms.is_empty());
            }
            let elapsed = t0.elapsed();
            assert!(
                elapsed < Duration::from_secs(2),
                "WAL read pool blocked on active writer! took {elapsed:?}"
            );
        }));
    }

    for rh in reader_handles {
        rh.join().expect("reader thread join");
    }
    writer_holder.join().expect("writer holder join");
}

#[test]
fn in_memory_and_custom_pool_size_work_cleanly() {
    let mem_repo = StorageRepo::open(":memory:").expect("open in-memory repo");
    assert_eq!(mem_repo.read_pool_size(), 0);
    seed_progressive_doc(&mem_repo, "doc-mem", "rev-mem", "lay-mem", 4);
    let detail = mem_repo
        .get_document_detail("doc-mem")
        .expect("query mem")
        .expect("exists");
    assert_eq!(detail.layouts[0].tile_count, 4);

    let dir = TempDir::new().expect("tempdir");
    let custom_repo =
        StorageRepo::open_with_pool_size(dir.path().join("custom.sqlite3"), 4).expect("custom");
    assert_eq!(custom_repo.read_pool_size(), 4);
}

#[test]
fn micro_batched_tile_commits_preserve_generation_guard_and_commit_accounting() {
    let dir = TempDir::new().expect("tempdir");
    let repo = StorageRepo::open(dir.path().join("batch_tiles.sqlite3")).expect("open repo");
    seed_progressive_doc(&repo, "doc-b1", "rev-b1", "lay-b1", 64);
    repo.telemetry().reset();

    // Commit 64 tiles in 4 micro-batches of 16 -> exactly 4 SQLite transactions!
    for chunk_idx in 0..4u16 {
        let base = chunk_idx * 16;
        let updates: Vec<TileReadySliceInput> = (0..16u16)
            .map(|i| {
                let tid = base + i;
                TileReadySliceInput {
                    tile_id: tid,
                    vol_seq: 2,
                    offset: 64 + u64::from(tid) * 1024,
                    stored_len: 512,
                    raw_len: 2048,
                    etag_xxh3: 0xBEEF_0000_0000_0000u64 | u64::from(tid),
                }
            })
            .collect();
        let updated = repo
            .mark_tiles_ready_batch_for_gen("lay-b1", 1, &updates)
            .expect("batch ready");
        assert_eq!(updated, 16);
    }

    // Stale generation batch must roll back without incrementing tx_commits_total or overwriting
    let stale_updated = repo
        .mark_tiles_ready_batch_for_gen(
            "lay-b1",
            999,
            &[TileReadySliceInput {
                tile_id: 0,
                vol_seq: 9,
                offset: 9999,
                stored_len: 1,
                raw_len: 1,
                etag_xxh3: 0xDEAD,
            }],
        )
        .expect("stale batch ready");
    assert_eq!(stale_updated, 0);

    let stale_failed = repo
        .mark_tiles_failed_batch_for_gen("lay-b1", 999, &[0, 1, 2])
        .expect("stale batch failed");
    assert_eq!(stale_failed, 0);

    let snap = repo.telemetry().snapshot();
    assert_eq!(snap.tx_commits_total, 4);
    assert_eq!(snap.write_exec.count, 6);

    let (_, tiles) = repo
        .list_tiles_for_layout("doc-b1", "lay-b1")
        .expect("list tiles")
        .expect("exists");
    assert_eq!(tiles.len(), 64);
    assert!(tiles
        .iter()
        .all(|t| t.state == "ready" && t.xcf_vol_seq == 2));
    assert_eq!(tiles[0].etag_xxh3, 0xBEEF_0000_0000_0000);
    assert_eq!(tiles[63].etag_xxh3, 0xBEEF_0000_0000_003F);
}

#[test]
fn multi_query_reads_preserve_single_wal_snapshot_across_concurrent_replacement() {
    let dir = TempDir::new().expect("tempdir");
    let repo = Arc::new(
        StorageRepo::open(dir.path().join("snapshot_consistency.sqlite3")).expect("open repo"),
    );
    seed_progressive_doc(&repo, "doc-s1", "rev-s1", "lay-s1", 4);

    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut readers = Vec::with_capacity(6);
    for _ in 0..6 {
        let repo_r = Arc::clone(&repo);
        let done_r = Arc::clone(&done);
        readers.push(thread::spawn(move || {
            while !done_r.load(std::sync::atomic::Ordering::Acquire) {
                let (layout, tiles) = repo_r
                    .list_tiles_for_layout("doc-s1", "lay-s1")
                    .expect("list_tiles_for_layout")
                    .expect("layout exists");
                assert_eq!(
                    usize::try_from(layout.tile_count).unwrap(),
                    tiles.len(),
                    "torn read between layout.tile_count ({}) and tiles.len() ({}) at gen {}",
                    layout.tile_count,
                    tiles.len(),
                    layout.layout_generation
                );
                let detail = repo_r
                    .get_document_detail("doc-s1")
                    .expect("get_document_detail")
                    .expect("doc exists");
                assert_eq!(detail.layouts.len(), 1);
                assert!(detail.layouts[0].tile_count == 4 || detail.layouts[0].tile_count == 12);
            }
        }));
    }

    for step in 0..60u16 {
        let k: u16 = if step % 2 == 0 { 12 } else { 4 };
        let tiles: Vec<NewLayoutTileInput> = (0..k)
            .map(|tid| NewLayoutTileInput {
                layout_id: "lay-s1".to_string(),
                tile_id: tid,
                rev_id: "rev-s1".to_string(),
                hilbert_code: u32::from(tid),
                bbox_rte: [0.0, 0.0, 100.0, 100.0],
                xcf_vol_seq: 2,
                xcf_offset: 64 + u64::from(tid) * 512,
                xcf_stored_len: 256,
                xcf_raw_len: 1024,
                etag_xxh3: 0xABCD_0000 | u64::from(tid),
                prim_count: 4_000,
                state: "ready".to_string(),
            })
            .collect();
        let lay = NewLayoutV3Input {
            layout_id: "lay-s1".to_string(),
            rev_id: "rev-s1".to_string(),
            layout_index: 0,
            name: "Model".to_string(),
            is_paper: false,
            xcf_vol_seq: 1,
            xcf_offset: 32,
            xcf_stored_len: 4096,
            xcf_raw_len: 16384,
            etag: format!("{:016x}", step + 1),
            prim_count: 500_000,
            xcf_mode: 1,
            tile_count: u32::from(k),
            conversion_state: "ready".to_string(),
            layout_generation: 1,
            search_vol_seq: 0,
            search_offset: 0,
            search_stored_len: 0,
            search_raw_len: 0,
            search_etag: String::new(),
            encoder_version: CURRENT_XCF_ENCODER_VERSION,
        };
        repo.replace_layout_v3_atomically(&lay, &tiles, true)
            .expect("replace layout atomically");
    }

    done.store(true, std::sync::atomic::Ordering::Release);
    for rh in readers {
        rh.join().expect("reader join");
    }
}
