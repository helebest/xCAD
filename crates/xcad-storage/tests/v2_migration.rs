use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use tempfile::TempDir;
use xcad_storage::{StorageRepo, XCAD_SCHEMA_VERSION};

fn copy_v1_fixture_to_tempdir() -> (TempDir, std::path::PathBuf) {
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("v1");
    let work_dir = TempDir::new().unwrap();
    for entry in fs::read_dir(&fixture_dir).unwrap() {
        let entry = entry.unwrap();
        let src = entry.path();
        if src.is_file() {
            fs::copy(&src, work_dir.path().join(entry.file_name())).unwrap();
        }
    }
    let db_path = work_dir.path().join("xcad_v1.sqlite3");
    (work_dir, db_path)
}

#[test]
fn v1_to_v2_migration_is_idempotent_under_repeated_and_concurrent_opens() {
    assert_eq!(XCAD_SCHEMA_VERSION, 2);
    let (_work_dir, db_path) = copy_v1_fixture_to_tempdir();

    // Confirm the copied fixture genuinely starts at schema version 1 before migration.
    {
        let raw_conn = rusqlite::Connection::open(&db_path).unwrap();
        let initial_ver: i64 = raw_conn
            .query_row(
                "SELECT MAX(version) FROM xcad_schema_migrations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(initial_ver, 1, "copied fixture must start at schema v1");
    }

    // Concurrent opens against the same unmigrated v1 SQLite database must not fail
    // with "duplicate column" or lock errors.
    let db_arc = Arc::new(db_path.clone());
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let p = Arc::clone(&db_arc);
            thread::spawn(move || {
                let repo = StorageRepo::open(p.as_path()).unwrap();
                assert_eq!(repo.schema_version().unwrap(), 2);
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }

    // Repeated open after migration must remain idempotent and preserve v1 rows with v2 defaults.
    let repo = StorageRepo::open(&db_path).unwrap();
    assert_eq!(repo.schema_version().unwrap(), 2);

    let detail = repo
        .get_document_detail("doc-v1-compat-0001")
        .unwrap()
        .expect("v1 document must survive migration");
    assert_eq!(detail.layouts.len(), 1);
    let lay = &detail.layouts[0];
    assert_eq!(lay.xcf_mode, 0);
    assert_eq!(lay.tile_count, 0);
    assert_eq!(lay.conversion_state, "ready");
    assert_eq!(lay.layout_generation, 1);
    assert_eq!(lay.search_vol_seq, 0);
    assert_eq!(lay.search_offset, 0);
    assert_eq!(lay.search_stored_len, 0);
    assert_eq!(lay.search_raw_len, 0);
    assert_eq!(lay.search_etag, "");
}

#[test]
fn tiles_and_raster_u64_hashes_above_i64_max_roundtrip_and_enforce_doc_isolation() {
    use xcad_storage::{
        NewDocumentInput, NewLayoutTileInput, NewLayoutV2Input, NewRevisionInput, PackStore,
        RasterAssetRecord, VolumeKind,
    };

    let work_dir = TempDir::new().unwrap();
    let repo = StorageRepo::open(work_dir.path().join("meta.sqlite3")).unwrap();
    let pack = PackStore::open(work_dir.path().join("packs")).unwrap();

    // Verify VolumeKind::RASTER maps to vol=4 cleanly.
    assert_eq!(VolumeKind::RASTER.volume_id(), 4);
    let raster_bytes = b"synthetic-png-bytes";
    let raster_slice = pack.append_raw(VolumeKind::RASTER, raster_bytes).unwrap();
    assert_eq!(raster_slice.volume_kind.volume_id(), 4);
    assert_eq!(
        pack.read_slice_decoded(
            VolumeKind::RASTER,
            raster_slice.vol_seq,
            raster_slice.offset
        )
        .unwrap(),
        raster_bytes
    );

    let high_tile_etag: u64 = 0xFEDC_BA98_7654_3210; // > i64::MAX
    let high_asset_hash: u64 = u64::MAX - 7; // > i64::MAX
    assert!(high_tile_etag > i64::MAX as u64);
    assert!(high_asset_hash > i64::MAX as u64);

    let doc_a = NewDocumentInput {
        doc_id: "doc-a".to_string(),
        title: "plan-a.dxf".to_string(),
        created_at_ms: 1000,
    };
    let rev_a = NewRevisionInput {
        rev_id: "rev-a".to_string(),
        doc_id: "doc-a".to_string(),
        rev_no: 1,
        source_sha256: "sha-a".to_string(),
        source_format: "dxf".to_string(),
        source_vol_seq: 1,
        source_offset: 0,
        source_stored_len: 100,
        source_raw_len: Some(100),
        status: "ready".to_string(),
        created_at_ms: 1000,
    };
    let lay_a = NewLayoutV2Input {
        layout_id: "lay-a-0".to_string(),
        rev_id: "rev-a".to_string(),
        layout_index: 0,
        name: "Model".to_string(),
        is_paper: false,
        xcf_vol_seq: 1,
        xcf_offset: 0,
        xcf_stored_len: 200,
        xcf_raw_len: 400,
        etag: "aaaa".to_string(),
        prim_count: 500,
        xcf_mode: 1,
        tile_count: 1,
        conversion_state: "ready".to_string(),
        layout_generation: 1,
        search_vol_seq: 0,
        search_offset: 0,
        search_stored_len: 0,
        search_raw_len: 0,
        search_etag: String::new(),
    };
    let tile_a = NewLayoutTileInput {
        layout_id: "lay-a-0".to_string(),
        tile_id: 0,
        rev_id: "rev-a".to_string(),
        hilbert_code: 3,
        bbox_rte: [-10.5, -20.25, 30.75, 40.5],
        xcf_vol_seq: 0,
        xcf_offset: 0,
        xcf_stored_len: 0,
        xcf_raw_len: 0,
        etag_xxh3: high_tile_etag,
        prim_count: 120,
        state: "building".to_string(),
    };
    let asset = RasterAssetRecord {
        asset_hash64: high_asset_hash,
        mime_type: "image/png".to_string(),
        width: 64,
        height: 32,
        vol_seq: raster_slice.vol_seq,
        offset: raster_slice.offset,
        stored_len: raster_slice.stored_len,
    };

    repo.insert_document_bundle_v2(
        &doc_a,
        &rev_a,
        std::slice::from_ref(&lay_a),
        &[tile_a],
        &["site.png".to_string(), "missing.jpg".to_string()],
        std::slice::from_ref(&asset),
        &[("site.png".to_string(), high_asset_hash)],
    )
    .unwrap();

    // Document B has no raster ref to high_asset_hash (IDOR isolation check).
    let doc_b = NewDocumentInput {
        doc_id: "doc-b".to_string(),
        title: "plan-b.dxf".to_string(),
        created_at_ms: 2000,
    };
    let rev_b = NewRevisionInput {
        rev_id: "rev-b".to_string(),
        doc_id: "doc-b".to_string(),
        rev_no: 1,
        source_sha256: "sha-b".to_string(),
        source_format: "dxf".to_string(),
        source_vol_seq: 1,
        source_offset: 100,
        source_stored_len: 50,
        source_raw_len: Some(50),
        status: "ready".to_string(),
        created_at_ms: 2000,
    };
    repo.insert_document_bundle_v2(&doc_b, &rev_b, &[], &[], &[], &[], &[])
        .unwrap();

    // Lossless u64 hash round-trip on tile and raster asset.
    let (_lay_rec, tiles) = repo
        .list_tiles_for_layout("doc-a", "lay-a-0")
        .unwrap()
        .expect("tiles manifest must exist");
    assert_eq!(tiles.len(), 1);
    assert_eq!(tiles[0].etag_xxh3, high_tile_etag);
    assert_eq!(tiles[0].state, "building");

    // Incomplete layout scan must detect lay-a-0 because tile 0 is still building.
    let incomplete = repo.list_incomplete_layouts().unwrap();
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].layout_id, "lay-a-0");

    // Atomic replacement increments layout_generation and clears incomplete status.
    let mut replaced_lay = lay_a;
    replaced_lay.search_vol_seq = 1;
    replaced_lay.search_offset = 64;
    replaced_lay.search_stored_len = 80;
    replaced_lay.search_raw_len = 120;
    replaced_lay.search_etag = "5ea7ch".to_string();
    let ready_tile = NewLayoutTileInput {
        layout_id: "lay-a-0".to_string(),
        tile_id: 0,
        rev_id: "rev-a".to_string(),
        hilbert_code: 3,
        bbox_rte: [-10.5, -20.25, 30.75, 40.5],
        xcf_vol_seq: 1,
        xcf_offset: 256,
        xcf_stored_len: 128,
        xcf_raw_len: 256,
        etag_xxh3: high_tile_etag,
        prim_count: 120,
        state: "ready".to_string(),
    };
    let new_gen = repo
        .replace_layout_atomically(&replaced_lay, &[ready_tile], true)
        .unwrap();
    assert_eq!(new_gen, 2);
    assert!(repo.list_incomplete_layouts().unwrap().is_empty());

    let (_lay_after, tile_after) = repo
        .get_tile_for_document("doc-a", "lay-a-0", 0)
        .unwrap()
        .unwrap();
    assert_eq!(tile_after.state, "ready");
    assert_eq!(tile_after.etag_xxh3, high_tile_etag);

    // Raster asset lookup succeeds for doc-a and is blocked (None) for doc-b.
    let found_asset = repo
        .get_raster_asset_for_document("doc-a", high_asset_hash)
        .unwrap()
        .expect("doc-a owns raster ref");
    assert_eq!(found_asset.asset_hash64, high_asset_hash);
    assert_eq!(found_asset.mime_type, "image/png");
    assert!(repo
        .get_raster_asset_for_document("doc-b", high_asset_hash)
        .unwrap()
        .is_none());

    let bindings = repo.get_raster_bindings_for_revision("rev-a").unwrap();
    assert_eq!(bindings.get("site.png"), Some(&high_asset_hash));
    let expected = repo.get_expected_rasters_for_revision("rev-a").unwrap();
    assert_eq!(
        expected,
        vec!["missing.jpg".to_string(), "site.png".to_string()]
    );

    // Rebinding "site.png" to a newer hash updates raster_bindings while keeping the original
    // embedded IMG0 hash (high_asset_hash) reachable for doc-a via xcad_rev_raster_access.
    let replaced_hash: u64 = 0x8000_0000_0000_1234;
    let new_asset = RasterAssetRecord {
        asset_hash64: replaced_hash,
        mime_type: "image/png".to_string(),
        width: 32,
        height: 32,
        vol_seq: raster_slice.vol_seq,
        offset: raster_slice.offset,
        stored_len: raster_slice.stored_len,
    };
    repo.upsert_raster_assets_and_refs(
        "rev-a",
        &[new_asset],
        &[("site.png".to_string(), replaced_hash)],
    )
    .unwrap();
    assert_eq!(
        repo.get_raster_bindings_for_revision("rev-a")
            .unwrap()
            .get("site.png"),
        Some(&replaced_hash)
    );
    assert!(repo
        .get_raster_asset_for_document("doc-a", high_asset_hash)
        .unwrap()
        .is_some());
    assert!(repo
        .get_raster_asset_for_document("doc-a", replaced_hash)
        .unwrap()
        .is_some());
    assert!(repo
        .get_raster_asset_for_document("doc-b", replaced_hash)
        .unwrap()
        .is_none());
}
