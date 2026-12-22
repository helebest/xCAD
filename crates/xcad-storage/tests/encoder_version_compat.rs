use tempfile::TempDir;
use xcad_storage::{
    NewDocumentInput, NewLayoutTileInput, NewLayoutV2Input, NewLayoutV3Input, NewRevisionInput,
    StorageRepo, CURRENT_XCF_ENCODER_VERSION, XCAD_SCHEMA_VERSION,
};

#[test]
fn idempotent_encoder_version_column_and_generation_guarded_writes() {
    assert_eq!(XCAD_SCHEMA_VERSION, 2);
    const { assert!(CURRENT_XCF_ENCODER_VERSION >= 7) };

    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("legacy_v2.sqlite3");

    // 1. Open and insert a v2 layout via untouched NewLayoutV2Input (defaults encoder_version to 1).
    let repo = StorageRepo::open(&db_path).unwrap();
    assert_eq!(repo.schema_version().unwrap(), 2);

    let doc = NewDocumentInput {
        doc_id: "doc-u1".into(),
        title: "plan.dxf".into(),
        created_at_ms: 1_700_000_000_000,
    };
    let rev = NewRevisionInput {
        rev_id: "rev-u1".into(),
        doc_id: "doc-u1".into(),
        rev_no: 1,
        source_sha256: "sha-u1".into(),
        source_format: "dxf".into(),
        source_vol_seq: 1,
        source_offset: 0,
        source_stored_len: 128,
        source_raw_len: Some(128),
        status: "ready".into(),
        created_at_ms: 1_700_000_000_000,
    };
    let lay_v2 = NewLayoutV2Input {
        layout_id: "lay-u1".into(),
        rev_id: "rev-u1".into(),
        layout_index: 0,
        name: "Model".into(),
        is_paper: false,
        xcf_vol_seq: 1,
        xcf_offset: 0,
        xcf_stored_len: 64,
        xcf_raw_len: 128,
        etag: "etag-v1".into(),
        prim_count: 10,
        xcf_mode: 1,
        tile_count: 1,
        conversion_state: "ready".into(),
        layout_generation: 1,
        search_vol_seq: 0,
        search_offset: 0,
        search_stored_len: 0,
        search_raw_len: 0,
        search_etag: String::new(),
    };
    let tile_0 = NewLayoutTileInput {
        layout_id: "lay-u1".into(),
        tile_id: 0,
        rev_id: "rev-u1".into(),
        hilbert_code: 0,
        bbox_rte: [0.0, 0.0, 10.0, 10.0],
        xcf_vol_seq: 0,
        xcf_offset: 0,
        xcf_stored_len: 0,
        xcf_raw_len: 0,
        etag_xxh3: 0,
        prim_count: 5,
        state: "building".into(),
    };

    repo.insert_document_bundle_v2(
        &doc,
        &rev,
        &[lay_v2],
        std::slice::from_ref(&tile_0),
        &[],
        &[],
        &[],
    )
    .unwrap();

    let fetched = repo
        .get_layout_for_document("doc-u1", "lay-u1")
        .unwrap()
        .unwrap();
    assert_eq!(fetched.encoder_version, 1);
    assert_eq!(fetched.layout_generation, 1);

    // 2. Generation-guarded tile & search ready succeed for matching generation 1.
    let updated_tile = repo
        .mark_tile_ready_for_gen("lay-u1", 0, 1, 2, 100, 50, 100, 0x1111)
        .unwrap();
    assert!(updated_tile);
    let updated_search = repo
        .mark_layout_search_ready_for_gen("lay-u1", 1, 2, 200, 60, 120, "search-gen1")
        .unwrap();
    assert!(updated_search);

    // 3. Upgrade atomically via replace_layout_v3_atomically -> generation becomes 2, encoder_version becomes 2.
    let lay_v3 = NewLayoutV3Input {
        layout_id: "lay-u1".into(),
        rev_id: "rev-u1".into(),
        layout_index: 0,
        name: "Model".into(),
        is_paper: false,
        xcf_vol_seq: 2,
        xcf_offset: 300,
        xcf_stored_len: 90,
        xcf_raw_len: 180,
        etag: "etag-v2".into(),
        prim_count: 10,
        xcf_mode: 1,
        tile_count: 1,
        conversion_state: "ready".into(),
        layout_generation: 2,
        search_vol_seq: 2,
        search_offset: 400,
        search_stored_len: 70,
        search_raw_len: 140,
        search_etag: "search-gen2".into(),
        encoder_version: CURRENT_XCF_ENCODER_VERSION,
    };
    let tile_0_v2 = NewLayoutTileInput {
        xcf_vol_seq: 2,
        xcf_offset: 500,
        xcf_stored_len: 55,
        xcf_raw_len: 110,
        etag_xxh3: 0x2222,
        state: "ready".into(),
        ..tile_0
    };
    let new_gen = repo
        .replace_layout_v3_atomically(&lay_v3, &[tile_0_v2], true)
        .unwrap();
    assert_eq!(new_gen, 2);

    // 4. Stale generation 1 background task MUST NOT overwrite generation 2 tile or search!
    let stale_tile = repo
        .mark_tile_ready_for_gen("lay-u1", 0, 1, 9, 999, 10, 20, 0xDEAD)
        .unwrap();
    assert!(!stale_tile, "stale generation tile update must be rejected");
    let stale_search = repo
        .mark_layout_search_ready_for_gen("lay-u1", 1, 9, 999, 10, 20, "stale-search")
        .unwrap();
    assert!(
        !stale_search,
        "stale generation search update must be rejected"
    );

    let (after_lay, after_tile) = repo
        .get_tile_for_document("doc-u1", "lay-u1", 0)
        .unwrap()
        .unwrap();
    assert_eq!(after_lay.layout_generation, 2);
    assert_eq!(after_lay.encoder_version, CURRENT_XCF_ENCODER_VERSION);
    assert_eq!(after_lay.search_etag, "search-gen2");
    assert_eq!(after_tile.etag_xxh3, 0x2222);

    // 5. Reopening DB is 100% idempotent.
    drop(repo);
    let reopened = StorageRepo::open(&db_path).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), 2);
    assert_eq!(
        reopened
            .get_layout_for_document("doc-u1", "lay-u1")
            .unwrap()
            .unwrap()
            .encoder_version,
        CURRENT_XCF_ENCODER_VERSION
    );
}
