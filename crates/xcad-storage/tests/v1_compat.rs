use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use tempfile::TempDir;
use xcad_core::{XcfCompression, XcfScene};
use xcad_storage::{PackStore, StorageRepo, VolumeKind, XcpkCodec, XCAD_SCHEMA_VERSION};

#[test]
fn opens_committed_v1_fixture_in_isolated_tempdir_without_mutating_repo() {
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("v1");
    assert!(
        fixture_dir.is_dir(),
        "missing committed v1 fixture directory: {}",
        fixture_dir.display()
    );

    // Ensure no SQLite WAL/SHM sidecar files exist inside the committed fixture directory.
    for entry in fs::read_dir(&fixture_dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(
            !name.ends_with("-wal") && !name.ends_with("-shm"),
            "unexpected SQLite WAL/SHM file inside repo fixtures: {name}"
        );
    }

    // Copy every fixture file into an isolated TempDir before opening in WAL mode.
    let work_dir = TempDir::new().unwrap();
    for entry in fs::read_dir(&fixture_dir).unwrap() {
        let entry = entry.unwrap();
        let src = entry.path();
        if src.is_file() {
            fs::copy(&src, work_dir.path().join(entry.file_name())).unwrap();
        }
    }

    let repo = StorageRepo::open(work_dir.path().join("xcad_v1.sqlite3")).unwrap();
    assert_eq!(repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);
    assert_eq!(repo.journal_mode().unwrap().to_lowercase(), "wal");

    let docs = repo.list_documents().unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].doc_id, "doc-v1-compat-0001");
    assert_eq!(docs[0].title, "compat-sample.dxf");

    let detail = repo
        .get_document_detail("doc-v1-compat-0001")
        .unwrap()
        .expect("expected v1 compat document");
    let rev = detail.revision.expect("expected v1 compat revision");
    assert_eq!(rev.rev_id, "rev-v1-compat-0001");
    assert_eq!(rev.source_format, "dxf");
    assert_eq!(detail.layouts.len(), 1);

    let layout = &detail.layouts[0];
    assert_eq!(layout.layout_id, "lay-v1-compat-model");
    assert_eq!(layout.name, "Model");
    assert!(!layout.is_paper);

    let pack = PackStore::open(work_dir.path()).unwrap();

    // Verify vol=1 source slice and its SHA-256 digest matches xcad_revisions.source_sha256
    let (src_hdr, src_bytes) = pack
        .read_slice_at(VolumeKind::Source, rev.source_vol_seq, rev.source_offset)
        .unwrap();
    assert_eq!(src_hdr.stored_len, rev.source_stored_len);
    assert_eq!(docs[0].file_size_bytes, Some(src_hdr.raw_len));
    assert_eq!(rev.file_size_bytes, Some(src_hdr.raw_len));
    assert_eq!(XcpkCodec::from_u8(src_hdr.codec).unwrap(), XcpkCodec::Raw);
    assert!(std::str::from_utf8(&src_bytes).unwrap().contains("SECTION"));
    let expected_sha256 = hex::encode(Sha256::digest(&src_bytes));
    assert_eq!(rev.source_sha256, expected_sha256);

    // Verify vol=2 XCF Raw(0) wrapped in XCPK Zstd(1)
    let (xcf_hdr, xcf_stored) = pack
        .read_slice_at(VolumeKind::Xcf2d, layout.xcf_vol_seq, layout.xcf_offset)
        .unwrap();
    assert_eq!(XcpkCodec::from_u8(xcf_hdr.codec).unwrap(), XcpkCodec::Zstd);
    assert_eq!(xcf_hdr.stored_len, layout.xcf_stored_len);
    assert_eq!(xcf_hdr.raw_len, layout.xcf_raw_len);
    assert_eq!(xcf_stored.len() as u64, layout.xcf_stored_len);

    let xcf_raw = pack
        .read_slice_decoded(VolumeKind::Xcf2d, layout.xcf_vol_seq, layout.xcf_offset)
        .unwrap();
    let (hdr, scene) = XcfScene::decode(&xcf_raw).unwrap();
    assert!(hdr.is_valid());
    assert_eq!(hdr.compression().unwrap(), XcfCompression::Raw);
    assert_eq!(scene.layouts.len(), 1);
    assert_eq!(scene.layers.len(), 1);
    assert_eq!(scene.lines.len(), 1);

    // Double-check the repo fixture directory remained completely untouched (no -wal/-shm created).
    for entry in fs::read_dir(&fixture_dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(
            !name.ends_with("-wal") && !name.ends_with("-shm"),
            "repo fixture directory was polluted with {name}"
        );
    }
}
