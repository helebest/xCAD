use std::sync::Arc;
use tempfile::TempDir;
use xcad_core::{XcfCompression, XcfMode, XcfScene};
use xcad_server::scheduler::{ConversionScheduler, TaskKey};
use xcad_storage::{
    NewDocumentInput, NewLayoutV2Input, NewRevisionInput, PackStore, StorageRepo, VolumeKind,
};

#[test]
fn mark_layout_failed_does_not_overwrite_ready_layout_and_scheduler_coordinates_revision_upgrade() {
    let dir = TempDir::new().expect("tempdir");
    let repo = StorageRepo::open(dir.path().join("meta.sqlite3")).expect("open repo");
    let pack = PackStore::open(dir.path().join("packs")).expect("open pack");

    let src = pack
        .append_raw(VolumeKind::Source, b"0\nEOF\n")
        .expect("append src");
    let frame = XcfScene::empty_model()
        .encode(XcfMode::Compact, XcfCompression::Raw)
        .expect("encode frame");
    let xcf = pack
        .append_zstd(VolumeKind::Xcf2d, &frame, 3)
        .expect("append xcf");

    let doc = NewDocumentInput {
        doc_id: "doc-coord".into(),
        title: "coord.dxf".into(),
        created_at_ms: 1_700_000_000_000,
    };
    let rev = NewRevisionInput {
        rev_id: "rev-coord".into(),
        doc_id: "doc-coord".into(),
        rev_no: 1,
        source_sha256: "abc".into(),
        source_format: "dxf".into(),
        source_vol_seq: src.vol_seq,
        source_offset: src.offset,
        source_stored_len: src.stored_len,
        source_raw_len: Some(src.raw_len),
        status: "ready".into(),
        created_at_ms: 1_700_000_000_000,
    };
    let layout = NewLayoutV2Input {
        layout_id: "lay-ready".into(),
        rev_id: "rev-coord".into(),
        layout_index: 0,
        name: "Model".into(),
        is_paper: false,
        xcf_vol_seq: xcf.vol_seq,
        xcf_offset: xcf.offset,
        xcf_stored_len: xcf.stored_len,
        xcf_raw_len: xcf.raw_len,
        etag: "etag-1".into(),
        prim_count: 1,
        xcf_mode: XcfMode::Compact as u8,
        tile_count: 0,
        conversion_state: "ready".into(),
        layout_generation: 1,
        search_vol_seq: 0,
        search_offset: 0,
        search_stored_len: 0,
        search_raw_len: 0,
        search_etag: String::new(),
    };
    repo.insert_document_bundle_v2(&doc, &rev, &[layout], &[], &[], &[], &[])
        .expect("insert bundle");

    // Older recovery calling mark_layout_failed MUST NOT downgrade a `'ready'` layout to `'failed'`.
    repo.mark_layout_failed("lay-ready")
        .expect("mark_layout_failed");
    let detail = repo
        .get_document_detail("doc-coord")
        .expect("get detail")
        .expect("detail exists");
    assert_eq!(detail.layouts[0].conversion_state, "ready");

    // Scheduler registration of RevisionUpgrade + Layout/Search blocks duplicate recovery registration.
    let scheduler = Arc::new(ConversionScheduler::new(2));
    let upg_token = scheduler
        .try_register_task(vec![
            TaskKey::RevisionUpgrade("rev-coord".into()),
            TaskKey::Layout("lay-ready".into()),
            TaskKey::Search("lay-ready".into()),
        ])
        .expect("register revision upgrade");
    assert!(
        scheduler
            .try_register_task(vec![
                TaskKey::Layout("lay-ready".into()),
                TaskKey::Search("lay-ready".into()),
            ])
            .is_none(),
        "startup recovery must not double-register a layout already owned by RevisionUpgrade"
    );
    upg_token.finish();
    assert!(
        scheduler
            .try_register_task(vec![TaskKey::Layout("lay-ready".into())])
            .is_some(),
        "keys must be released after RevisionUpgrade finishes"
    );
}
