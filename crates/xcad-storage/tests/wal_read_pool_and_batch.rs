//! Integration tests for `StorageRepo` WAL read-only connection pool isolation,
//! SQLite filename/URI target compatibility, `prepare_cached` consistency, and
//! generation-guarded micro-batched tile commits (`#26`).

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use xcad_storage::{
    NewAnnotationInput, NewDocumentInput, NewLayoutTileInput, NewLayoutV3Input, NewRevisionInput,
    RasterAssetRecord, StorageRepo, TileReadySliceInput, ANNOTATION_KINDS,
    CURRENT_XCF_ENCODER_VERSION, DEFAULT_READ_POOL_SIZE, XCAD_SCHEMA_VERSION,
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
        source_raw_len: Some(8192),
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
        attachments_json: "[]".to_string(),
        created_at_ms: 1_765_100_001_000,
    })
    .expect("seed annotation");

    // Hold `repo`'s OWN writer mutex AND an active `BEGIN IMMEDIATE` transaction while
    // 8 threads read concurrently from the same `StorageRepo`. If `lock_read` ever
    // regresses to locking `repo.writer`, all 8 readers will block until `release_tx`
    // and `reader_done_rx.recv_timeout(...)` below will deterministically fail!
    let (writer_locked_tx, writer_locked_rx) = mpsc::channel::<()>();
    let (release_writer_tx, release_writer_rx) = mpsc::channel::<()>();

    let repo_w = Arc::clone(&repo);
    let writer_holder = thread::spawn(move || {
        repo_w
            .with_uncommitted_immediate_write(|tx| {
                tx.execute(
                    "INSERT INTO xcad_bookmarks (bookmark_id, doc_id, layout_name, title, bbox_wcs_json, author_name, created_at_ms)
                     VALUES ('bm-uncommitted', 'doc-p1', 'Model', 'Hold', '[0,0,10,10]', 'Writer', 1765100002000)",
                    [],
                )?;
                writer_locked_tx.send(()).expect("signal writer locked");
                // Keep `repo.writer` mutex + `BEGIN IMMEDIATE` held until main thread confirms
                // every reader finished (bounded 5s safety ceiling prevents hanging CI forever on regression).
                let _ = release_writer_rx.recv_timeout(Duration::from_secs(5));
                Ok(())
            })
            .expect("hold uncommitted immediate write on repo.writer");
    });

    writer_locked_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("writer thread failed to acquire immediate write tx");

    let (reader_done_tx, reader_done_rx) = mpsc::channel::<u16>();
    let mut reader_handles = Vec::with_capacity(8);
    for r in 0..8u16 {
        let repo_r = Arc::clone(&repo);
        let done_tx = reader_done_tx.clone();
        reader_handles.push(thread::spawn(move || {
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
                // Snapshot isolation: uncommitted bookmark on `repo.writer` must NOT be visible
                let bms = repo_r
                    .list_bookmarks("doc-p1", Some("Model"))
                    .expect("list_bookmarks");
                assert!(bms.is_empty());
            }
            let elapsed = t0.elapsed();
            assert!(
                elapsed < Duration::from_secs(2),
                "WAL read pool blocked on active repo.writer! took {elapsed:?}"
            );
            done_tx.send(r).expect("notify reader done");
        }));
    }
    drop(reader_done_tx);

    // Every single reader MUST complete while `repo.writer` is STILL locked!
    for _ in 0..8 {
        reader_done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("concurrent read blocked on StorageRepo writer mutex!");
    }

    release_writer_tx
        .send(())
        .expect("release repo.writer lock");
    for rh in reader_handles {
        rh.join().expect("reader thread join");
    }
    writer_holder.join().expect("writer holder join");
}

#[test]
fn writer_fallback_pool_size_zero_blocks_reads_until_repo_writer_releases() {
    let dir = TempDir::new().expect("tempdir");
    let repo = Arc::new(
        StorageRepo::open_with_pool_size(dir.path().join("fallback_zero.sqlite3"), 0)
            .expect("open pool_size=0 repo"),
    );
    assert_eq!(repo.read_pool_size(), 0);
    seed_progressive_doc(&repo, "doc-z1", "rev-z1", "lay-z1", 2);

    let (locked_tx, locked_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let repo_w = Arc::clone(&repo);
    let writer_holder = thread::spawn(move || {
        repo_w
            .with_uncommitted_immediate_write(|_tx| {
                locked_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                Ok(())
            })
            .unwrap();
    });
    locked_rx.recv_timeout(Duration::from_secs(1)).unwrap();

    let (read_done_tx, read_done_rx) = mpsc::channel::<()>();
    let repo_r = Arc::clone(&repo);
    let reader = thread::spawn(move || {
        let _ = repo_r.get_document_detail("doc-z1").unwrap();
        read_done_tx.send(()).unwrap();
    });

    // When reads share `repo.writer` (`pool_size == 0`), the read MUST block until writer releases!
    assert_eq!(
        read_done_rx.recv_timeout(Duration::from_millis(60)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    release_tx.send(()).unwrap();
    read_done_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("read completes once writer releases");
    reader.join().unwrap();
    writer_holder.join().unwrap();
}

struct SqliteFileCleanupGuard(Vec<PathBuf>);
impl Drop for SqliteFileCleanupGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
            let mut wal = p.as_os_str().to_os_string();
            wal.push("-wal");
            let _ = std::fs::remove_file(PathBuf::from(wal));
            let mut shm = p.as_os_str().to_os_string();
            shm.push("-shm");
            let _ = std::fs::remove_file(PathBuf::from(shm));
        }
    }
}

#[test]
fn sqlite_filename_and_uri_targets_preserve_baseline_compatibility() {
    // 1. Empty filename `""` (SQLite private temporary on-disk database)
    let empty_repo = StorageRepo::open("").expect("open empty filename temp db");
    assert_eq!(empty_repo.read_pool_size(), 0);
    assert_eq!(
        empty_repo.schema_version().expect("empty schema_version"),
        XCAD_SCHEMA_VERSION
    );
    seed_progressive_doc(&empty_repo, "doc-empty", "rev-empty", "lay-empty", 2);
    assert!(empty_repo
        .get_document_detail("doc-empty")
        .unwrap()
        .is_some());

    // 2. `":memory:"`
    let mem_repo = StorageRepo::open(":memory:").expect("open :memory:");
    assert_eq!(mem_repo.read_pool_size(), 0);
    assert_eq!(
        mem_repo.schema_version().expect(":memory: schema_version"),
        XCAD_SCHEMA_VERSION
    );
    seed_progressive_doc(&mem_repo, "doc-mem", "rev-mem", "lay-mem", 4);
    assert_eq!(
        mem_repo
            .get_document_detail("doc-mem")
            .unwrap()
            .unwrap()
            .layouts[0]
            .tile_count,
        4
    );

    // 3. `"file:mem?mode=memory"` (URI in-memory private DB) & shared-cache variant
    for uri_mem in [
        "file:mem?mode=memory",
        "file:mem_shared_xcad?mode=memory&cache=shared",
        "file::memory:",
    ] {
        let uri_mem_repo = StorageRepo::open(uri_mem).unwrap_or_else(|e| panic!("{uri_mem}: {e}"));
        assert_eq!(uri_mem_repo.read_pool_size(), 0);
        assert_eq!(
            uri_mem_repo
                .schema_version()
                .expect("uri mem schema_version"),
            XCAD_SCHEMA_VERSION
        );
        seed_progressive_doc(&uri_mem_repo, "doc-um", "rev-um", "lay-um", 2);
        assert!(uri_mem_repo
            .get_document_detail("doc-um")
            .unwrap()
            .is_some());
    }

    // 4. Relative disk URI `"file:<name>.db?mode=rwc"` (exact `mode=rwc` compatibility check)
    let rel_filename = format!("xcad_uri_rwc_test_{}.db", std::process::id());
    let _cleanup = SqliteFileCleanupGuard(vec![PathBuf::from(&rel_filename)]);
    let rel_uri = format!("file:{rel_filename}?mode=rwc");
    {
        let uri_disk_repo = StorageRepo::open(&rel_uri).expect("open relative file:...?mode=rwc");
        assert_eq!(uri_disk_repo.read_pool_size(), DEFAULT_READ_POOL_SIZE);
        assert_eq!(
            uri_disk_repo
                .schema_version()
                .expect("disk uri schema_version"),
            XCAD_SCHEMA_VERSION
        );
        seed_progressive_doc(&uri_disk_repo, "doc-uri", "rev-uri", "lay-uri", 4);
        assert_eq!(
            uri_disk_repo
                .get_document_detail("doc-uri")
                .unwrap()
                .unwrap()
                .layouts[0]
                .tile_count,
            4
        );
    }

    // 5. Nested tempdir disk URI with `?mode=rwc` and custom pool size
    let dir = TempDir::new().expect("tempdir");
    let nested_db = dir.path().join("nested_uri").join("uri.db");
    let nested_slashes = nested_db.to_string_lossy().replace('\\', "/");
    let nested_uri = if nested_slashes.starts_with('/') {
        format!("file://{nested_slashes}?mode=rwc")
    } else {
        format!("file:///{nested_slashes}?mode=rwc")
    };
    let custom_repo =
        StorageRepo::open_with_pool_size(&nested_uri, 4).expect("open nested disk URI");
    assert_eq!(custom_repo.read_pool_size(), 4);
    assert_eq!(custom_repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);

    // 6. Partially and fully percent-encoded `file:disk.db?mode=%72wc`, `file:disk.db?mo%64e=rwc`,
    //    and `mode=%72%77` (`rw`) disk URIs
    let rel_pct_val = format!("xcad_pct_val_{}.db", std::process::id());
    let rel_pct_key = format!("xcad_pct_key_{}.db", std::process::id());
    let _pct_cleanup = SqliteFileCleanupGuard(vec![
        PathBuf::from(&rel_pct_val),
        PathBuf::from(&rel_pct_key),
    ]);
    for rel_pct_uri in [
        format!("file:{rel_pct_val}?mode=%72wc"),
        format!("file:{rel_pct_key}?mo%64e=rwc"),
    ] {
        let r = StorageRepo::open(&rel_pct_uri).unwrap_or_else(|e| panic!("{rel_pct_uri}: {e}"));
        assert_eq!(r.read_pool_size(), DEFAULT_READ_POOL_SIZE);
        assert_eq!(r.schema_version().unwrap(), XCAD_SCHEMA_VERSION);
    }

    for options in [
        "mode=rw%00unused",
        "mode%00unused=rwc",
        "mode=memory&mode=rwc",
    ] {
        let uri = format!("file:{rel_pct_val}?{options}");
        let repo = StorageRepo::open(&uri).unwrap_or_else(|e| panic!("{uri}: {e}"));
        assert_eq!(repo.read_pool_size(), DEFAULT_READ_POOL_SIZE, "{uri}");
        assert_eq!(repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);
    }
    let memory_last = format!("file:{rel_pct_val}?mode=rwc&mode=memory");
    let memory_repo = StorageRepo::open(memory_last).unwrap();
    assert_eq!(memory_repo.read_pool_size(), 0);
    assert_eq!(memory_repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);

    let pct_db = dir.path().join("pct_encoded.db");
    let pct_slashes = pct_db.to_string_lossy().replace('\\', "/");
    let pct_uri = if pct_slashes.starts_with('/') {
        format!("file://{pct_slashes}?%6d%6f%64%65=%72%77%63#frag")
    } else {
        format!("file:///{pct_slashes}?%6d%6f%64%65=%72%77%63#frag")
    };
    let pct_repo =
        StorageRepo::open_with_pool_size(&pct_uri, 4).expect("open percent-encoded mode=rwc URI");
    assert_eq!(pct_repo.read_pool_size(), 4);
    assert_eq!(pct_repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);

    // 6b. Non-UTF-8 Unix filename bytes preserve full `DEFAULT_READ_POOL_SIZE` (`16`) WAL read pool
    //     on Unix filesystems that accept raw non-UTF-8 filenames (Linux ext4/tmpfs/xfs; macOS APFS
    //     rejects invalid UTF-8 filenames at the kernel level with EILSEQ).
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let non_utf8_file = dir
            .path()
            .join(OsStr::from_bytes(b"xcad_raw_\xFF\xFE.sqlite3"));
        let fs_allows_non_utf8 = match std::fs::File::create(&non_utf8_file) {
            Ok(_) => {
                let _ = std::fs::remove_file(&non_utf8_file);
                true
            }
            Err(_) => false,
        };
        #[cfg(target_os = "linux")]
        assert!(
            fs_allows_non_utf8,
            "Linux tempdir filesystem should accept raw non-UTF-8 filename bytes"
        );
        if fs_allows_non_utf8 {
            let non_utf8_repo =
                StorageRepo::open(&non_utf8_file).expect("open non-UTF-8 Unix disk path");
            assert_eq!(non_utf8_repo.read_pool_size(), DEFAULT_READ_POOL_SIZE);
            assert_eq!(non_utf8_repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);
            seed_progressive_doc(&non_utf8_repo, "doc-nu8", "rev-nu8", "lay-nu8", 2);
            assert!(non_utf8_repo
                .get_document_detail("doc-nu8")
                .unwrap()
                .is_some());
        }
    }

    // 7. Disk `cache=shared` URI under concurrent uncommitted write must never return SQLITE_LOCKED
    let shared_disk_db = dir.path().join("disk_shared_cache.db");
    let shared_slashes = shared_disk_db.to_string_lossy().replace('\\', "/");
    let shared_disk_uri = if shared_slashes.starts_with('/') {
        format!("file://{shared_slashes}?mode=rwc&cache=shared")
    } else {
        format!("file:///{shared_slashes}?mode=rwc&cache=shared")
    };
    let shared_repo = Arc::new(
        StorageRepo::open_with_pool_size(&shared_disk_uri, 4).expect("open disk cache=shared URI"),
    );
    seed_progressive_doc(&shared_repo, "doc-sc", "rev-sc", "lay-sc", 2);
    let (sc_locked_tx, sc_locked_rx) = mpsc::channel::<()>();
    let (sc_rel_tx, sc_rel_rx) = mpsc::channel::<()>();
    let sr_w = Arc::clone(&shared_repo);
    let sc_writer = thread::spawn(move || {
        sr_w.with_uncommitted_immediate_write(|tx| {
            tx.execute(
                "INSERT INTO xcad_bookmarks (bookmark_id, doc_id, layout_name, title, bbox_wcs_json, author_name, created_at_ms)
                 VALUES ('bm-sc', 'doc-sc', 'Model', 'SharedHold', '[0,0,5,5]', 'Writer', 1765100009000)",
                [],
            )?;
            sc_locked_tx.send(()).unwrap();
            let _ = sc_rel_rx.recv_timeout(Duration::from_secs(3));
            Ok(())
        })
        .unwrap();
    });
    sc_locked_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let sr_r = Arc::clone(&shared_repo);
    let sc_reader = thread::spawn(move || {
        for _ in 0..10 {
            let bms = sr_r
                .list_bookmarks("doc-sc", Some("Model"))
                .expect("pooled read on cache=shared disk URI must not fail with SQLITE_LOCKED");
            assert!(bms.is_empty());
        }
    });
    sc_reader.join().expect("cache=shared reader join");
    sc_rel_tx.send(()).unwrap();
    sc_writer.join().expect("cache=shared writer join");

    assert!(
        !Path::new("file:").exists(),
        "URI open must never create a literal 'file:' directory"
    );
}

#[test]
fn upsert_raster_assets_and_refs_batches_cached_statements_cleanly() {
    let dir = TempDir::new().expect("tempdir");
    let repo = StorageRepo::open(dir.path().join("rasters.sqlite3")).expect("open repo");
    seed_progressive_doc(&repo, "doc-r1", "rev-r1", "lay-r1", 2);

    let assets = vec![
        RasterAssetRecord {
            asset_hash64: 0x1111_2222_3333_4444,
            mime_type: "image/png".to_string(),
            width: 64,
            height: 64,
            vol_seq: 1,
            offset: 32,
            stored_len: 512,
        },
        RasterAssetRecord {
            asset_hash64: 0x5555_6666_7777_8888,
            mime_type: "image/jpeg".to_string(),
            width: 128,
            height: 96,
            vol_seq: 1,
            offset: 600,
            stored_len: 1024,
        },
    ];
    let refs = vec![
        ("logo.png".to_string(), 0x1111_2222_3333_4444),
        ("site.jpg".to_string(), 0x5555_6666_7777_8888),
    ];
    repo.upsert_raster_assets_and_refs("rev-r1", &assets, &refs)
        .expect("upsert initial rasters");

    // Rebind `logo.png` to the second hash; both hashes must remain authorized in `xcad_rev_raster_access`.
    repo.upsert_raster_assets_and_refs(
        "rev-r1",
        &[],
        &[("logo.png".to_string(), 0x5555_6666_7777_8888)],
    )
    .expect("rebind raster ref");

    let bindings = repo
        .get_raster_bindings_for_revision("rev-r1")
        .expect("get bindings");
    assert_eq!(bindings.get("logo.png"), Some(&0x5555_6666_7777_8888));
    assert_eq!(bindings.get("site.jpg"), Some(&0x5555_6666_7777_8888));
    assert!(repo
        .get_raster_asset_for_document("doc-r1", 0x1111_2222_3333_4444)
        .unwrap()
        .is_some());
    assert!(repo
        .get_raster_asset_for_document("doc-r1", 0x5555_6666_7777_8888)
        .unwrap()
        .is_some());
}

#[test]
fn panicking_tile_write_hook_rolls_back_and_leaves_writer_usable() {
    let dir = TempDir::new().unwrap();
    let repo = StorageRepo::open(dir.path().join("hook.sqlite3")).unwrap();
    seed_progressive_doc(&repo, "doc-hook", "rev-hook", "lay-hook", 1);
    let tile = TileReadySliceInput {
        tile_id: 0,
        vol_seq: 2,
        offset: 64,
        stored_len: 512,
        raw_len: 2048,
        etag_xxh3: 42,
    };
    let commits = repo.telemetry().snapshot().tx_commits_total;
    repo.set_tile_batch_write_hook(Some(Arc::new(|| panic!("injected hook failure"))));
    let write = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        repo.mark_tiles_ready_batch_for_gen("lay-hook", 1, &[tile])
    }));
    assert_eq!(repo.telemetry().snapshot().tx_commits_total, commits);
    let (_, row) = repo
        .get_tile_for_document("doc-hook", "lay-hook", 0)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, "building");

    repo.set_tile_batch_write_hook(None);
    assert_eq!(
        repo.mark_tiles_ready_batch_for_gen("lay-hook", 1, &[tile])
            .unwrap(),
        1
    );
    assert_eq!(repo.telemetry().snapshot().tx_commits_total, commits + 1);
    assert!(write.expect("hook panic escaped the transaction").is_err());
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
