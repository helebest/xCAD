use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_core::{XcfCompression, XcfMode, XcfScene};
use xcad_dwg_sandbox::{CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadLayout};
use xcad_server::{
    build_app_router_with_state,
    converter::{
        ConversionOutput, ConvertError, DrawingConverter, ParsedDrawing, SandboxVectorizerConverter,
    },
    scheduler::TaskKey,
    AppState, ServerConfig,
};
use xcad_storage::{
    NewDocumentInput, NewLayoutV2Input, NewRevisionInput, PackStore, StorageRepo, VolumeKind,
    CURRENT_XCF_ENCODER_VERSION,
};

struct CountingConverter {
    inner: SandboxVectorizerConverter,
    parse_calls: Arc<AtomicUsize>,
    fail_mode: Arc<AtomicUsize>, // 0 = ok, 1 = BadInput, 2 = Internal
    resume_parse: Option<Mutex<mpsc::Receiver<()>>>,
}

impl DrawingConverter for CountingConverter {
    fn convert(
        &self,
        filename: &str,
        source_path: &Path,
    ) -> Result<ConversionOutput, ConvertError> {
        self.inner.convert(filename, source_path)
    }

    fn parse_source_bytes(
        &self,
        filename: &str,
        bytes: &[u8],
    ) -> Result<ParsedDrawing, ConvertError> {
        self.parse_calls.fetch_add(1, Ordering::SeqCst);
        match self.fail_mode.load(Ordering::SeqCst) {
            1 => return Err(ConvertError::BadInput("corrupt legacy stub".into())),
            2 => {
                return Err(ConvertError::Internal(
                    "transient parser sandbox timeout".into(),
                ))
            }
            _ => {}
        }
        if let Some(gate) = &self.resume_parse {
            gate.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .expect("test must release the successful parse after receiving the v1 frame");
        }
        // Build a synthetic 2-layout CadDocument with a Circle so v2 emits ARC0 + RNG0!
        if bytes == b"SYNTH_2LAYOUT_CAD" {
            let mut doc = CadDocument::new("dxf");
            doc.layouts = vec![
                CadLayout {
                    name: "Model".into(),
                    is_paper: false,
                    block_name: "*Model_Space".into(),
                    tab_order: 0,
                    entities: vec![CadEntity {
                        common: CadEntityCommon {
                            handle: 1,
                            layer: "0".into(),
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::Circle {
                            center: [10.0, 20.0, 0.0],
                            radius: 5.0,
                        },
                    }],
                },
                CadLayout {
                    name: "Layout1".into(),
                    is_paper: true,
                    block_name: "*Paper_Space".into(),
                    tab_order: 1,
                    entities: vec![CadEntity {
                        common: CadEntityCommon {
                            handle: 2,
                            layer: "0".into(),
                            ..CadEntityCommon::default()
                        },
                        kind: CadEntityKind::Circle {
                            center: [30.0, 40.0, 0.0],
                            radius: 8.0,
                        },
                    }],
                },
            ];
            return Ok(ParsedDrawing::Cad(Arc::new(doc)));
        }
        self.inner.parse_source_bytes(filename, bytes)
    }
}

fn seed_legacy_v1_drawing(
    data_dir: &Path,
    doc_id: &str,
    rev_id: &str,
    source_format: &str,
    source_bytes: &[u8],
    layout_ids: &[(&str, &str, bool)],
) {
    let repo = StorageRepo::open(data_dir.join("xcad_meta.sqlite3")).unwrap();
    let pack = PackStore::open(data_dir.join("packs")).unwrap();
    let src_slice = pack.append_raw(VolumeKind::Source, source_bytes).unwrap();
    let empty_xcf = XcfScene::empty_model()
        .encode(XcfMode::Compact, XcfCompression::Raw)
        .unwrap();

    let doc = NewDocumentInput {
        doc_id: doc_id.into(),
        title: format!("{doc_id}.{source_format}"),
        created_at_ms: 1_700_000_000_000,
    };
    let rev = NewRevisionInput {
        rev_id: rev_id.into(),
        doc_id: doc_id.into(),
        rev_no: 1,
        source_sha256: format!("sha-{rev_id}"),
        source_format: source_format.into(),
        source_vol_seq: src_slice.vol_seq,
        source_offset: src_slice.offset,
        source_stored_len: src_slice.stored_len,
        source_raw_len: Some(src_slice.raw_len),
        status: "ready".into(),
        created_at_ms: 1_700_000_000_000,
    };

    let mut layouts = Vec::new();
    for (idx, &(lay_id, lay_name, is_paper)) in layout_ids.iter().enumerate() {
        let xcf_slice = pack.append_zstd(VolumeKind::Xcf2d, &empty_xcf, 3).unwrap();
        let search_slice = pack
            .append_zstd(
                VolumeKind::Xcf2d,
                &XcfScene::empty_model()
                    .encode(XcfMode::SearchIndex, XcfCompression::Raw)
                    .unwrap(),
                3,
            )
            .unwrap();
        layouts.push(NewLayoutV2Input {
            layout_id: lay_id.into(),
            rev_id: rev_id.into(),
            layout_index: idx as i64,
            name: lay_name.into(),
            is_paper,
            xcf_vol_seq: xcf_slice.vol_seq,
            xcf_offset: xcf_slice.offset,
            xcf_stored_len: xcf_slice.stored_len,
            xcf_raw_len: xcf_slice.raw_len,
            etag: format!("{:016x}", xcf_slice.checksum_xxh3),
            prim_count: 0,
            xcf_mode: XcfMode::Compact as u8,
            tile_count: 0,
            conversion_state: "ready".into(),
            layout_generation: 1,
            search_vol_seq: search_slice.vol_seq,
            search_offset: search_slice.offset,
            search_stored_len: search_slice.stored_len,
            search_raw_len: search_slice.raw_len,
            search_etag: format!("{:016x}", search_slice.checksum_xxh3),
        });
    }

    repo.insert_document_bundle_v2(&doc, &rev, &layouts, &[], &[], &[], &[])
        .unwrap();
}

async fn wait_for_revision_upgrade(state: &AppState, rev_id: &str) {
    let key = TaskKey::RevisionUpgrade(rev_id.to_owned());
    tokio::time::timeout(Duration::from_secs(5), async {
        while state.scheduler.is_active(&key) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("background revision upgrade did not finish");
}

#[tokio::test]
async fn batches_revision_upgrade_in_single_parse_and_skips_xcf_passthrough() {
    let dir = TempDir::new().unwrap();
    // Seed a 2-layout CAD drawing (encoder_version = 1) and an XCF passthrough drawing (encoder_version = 1).
    seed_legacy_v1_drawing(
        dir.path(),
        "doc-cad",
        "rev-cad",
        "dxf",
        b"SYNTH_2LAYOUT_CAD",
        &[("lay-m", "Model", false), ("lay-p", "Layout1", true)],
    );
    let passthrough_xcf = XcfScene::empty_model()
        .encode(XcfMode::Compact, XcfCompression::Raw)
        .unwrap();
    seed_legacy_v1_drawing(
        dir.path(),
        "doc-xcf",
        "rev-xcf",
        "xcf",
        &passthrough_xcf,
        &[("lay-xcf", "Model", false)],
    );

    let parse_calls = Arc::new(AtomicUsize::new(0));
    let fail_mode = Arc::new(AtomicUsize::new(0));
    let conv = Arc::new(CountingConverter {
        inner: SandboxVectorizerConverter::default(),
        parse_calls: Arc::clone(&parse_calls),
        fail_mode: Arc::clone(&fail_mode),
        resume_parse: None,
    });

    let cfg = ServerConfig::new(dir.path());
    let state = AppState::from_config(cfg, conv).unwrap();
    wait_for_revision_upgrade(&state, "rev-cad").await;
    let app = build_app_router_with_state(state);

    // The startup upgrade committed both layouts in one parse.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings/doc-cad/layouts/lay-m/xcf")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let (_hdr, _scene, analytic) = XcfScene::decode_with_analytic(&body).unwrap();
    assert_eq!(
        analytic.arcs.len(),
        1,
        "upgraded v2 layout must contain ARC0"
    );
    assert_eq!(
        analytic.rings.len(),
        1,
        "upgraded v2 layout must contain RNG0"
    );

    // Verify detail DTO exposes encoderVersion == 2 and layoutGeneration == 2 for BOTH layouts.
    let detail_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings/doc-cad")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(detail_resp.status(), StatusCode::OK);
    let detail_json: serde_json::Value =
        serde_json::from_slice(&detail_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let layouts_arr = detail_json["layouts"].as_array().unwrap();
    assert_eq!(layouts_arr.len(), 2);
    for lay in layouts_arr {
        assert_eq!(
            lay["encoderVersion"].as_i64(),
            Some(CURRENT_XCF_ENCODER_VERSION)
        );
        assert_eq!(lay["layoutGeneration"].as_i64(), Some(2));
    }

    // Verify tiles manifest DTO also exposes encoderVersion == 2.
    let tiles_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings/doc-cad/layouts/lay-m/tiles")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tiles_resp.status(), StatusCode::OK);
    let tiles_json: serde_json::Value =
        serde_json::from_slice(&tiles_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(
        tiles_json["encoderVersion"].as_i64(),
        Some(CURRENT_XCF_ENCODER_VERSION)
    );

    // Strictly ONE parse call across both layouts of rev-cad, and ZERO parse calls for doc-xcf!
    assert_eq!(
        parse_calls.load(Ordering::SeqCst),
        1,
        "revision upgrade must parse source at most once and skip xcf passthrough"
    );

    // Verify doc-xcf was marked encoderVersion == 2 without touching its slice.
    let xcf_detail = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings/doc-xcf")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let xcf_json: serde_json::Value =
        serde_json::from_slice(&xcf_detail.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(
        xcf_json["layouts"][0]["encoderVersion"].as_i64(),
        Some(CURRENT_XCF_ENCODER_VERSION)
    );
}

#[tokio::test]
async fn separates_bad_input_from_transient_internal_error_and_respects_wait_budget() {
    // 1. BadInput with existing valid v1 slice: preserves v1 slice and marks encoder_version = 2.
    let dir_bad = TempDir::new().unwrap();
    seed_legacy_v1_drawing(
        dir_bad.path(),
        "doc-bad",
        "rev-bad",
        "dxf",
        b"STUB_BYTES",
        &[("lay-bad", "Model", false)],
    );
    let conv_bad = Arc::new(CountingConverter {
        inner: SandboxVectorizerConverter::default(),
        parse_calls: Arc::new(AtomicUsize::new(0)),
        fail_mode: Arc::new(AtomicUsize::new(1)), // BadInput
        resume_parse: None,
    });
    let state_bad = AppState::from_config(ServerConfig::new(dir_bad.path()), conv_bad).unwrap();
    let app_bad = build_app_router_with_state(state_bad.clone());
    let resp_bad = app_bad
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings/doc-bad/layouts/lay-bad/xcf")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_bad.status(), StatusCode::OK);
    wait_for_revision_upgrade(&state_bad, "rev-bad").await;
    let repo_bad = &state_bad.repo;
    let lay_bad = repo_bad
        .get_layout_for_document("doc-bad", "lay-bad")
        .unwrap()
        .unwrap();
    assert_eq!(lay_bad.encoder_version, CURRENT_XCF_ENCODER_VERSION);
    assert_eq!(lay_bad.conversion_state, "ready");

    // 2. Transient Internal error: preserves v1 slice and keeps encoder_version == 1 for safe retry.
    let dir_int = TempDir::new().unwrap();
    seed_legacy_v1_drawing(
        dir_int.path(),
        "doc-int",
        "rev-int",
        "dxf",
        b"SYNTH_2LAYOUT_CAD",
        &[("lay-int", "Model", false)],
    );
    let fail_mode_int = Arc::new(AtomicUsize::new(2)); // Internal
    let parse_calls = Arc::new(AtomicUsize::new(0));
    let (resume_parse, parse_gate) = mpsc::channel();
    let conv_int = Arc::new(CountingConverter {
        inner: SandboxVectorizerConverter::default(),
        parse_calls: Arc::clone(&parse_calls),
        fail_mode: Arc::clone(&fail_mode_int),
        resume_parse: Some(Mutex::new(parse_gate)),
    });
    let state_int = AppState::from_config(ServerConfig::new(dir_int.path()), conv_int).unwrap();
    let app_int = build_app_router_with_state(state_int.clone());
    let resp_int = app_int
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings/doc-int/layouts/lay-int/xcf")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_int.status(), StatusCode::OK);
    wait_for_revision_upgrade(&state_int, "rev-int").await;
    let repo_int = &state_int.repo;
    let lay_int = repo_int
        .get_layout_for_document("doc-int", "lay-int")
        .unwrap()
        .unwrap();
    assert_eq!(
        lay_int.encoder_version, 1,
        "transient Internal error must keep encoder_version == 1 for retry"
    );

    // Hold the successful retry past the interactive deadline. The same GET must start
    // the upgrade and return the valid old frame before the test releases the parser.
    let calls_before_retry = parse_calls.load(Ordering::SeqCst);
    let layout_request = || {
        Request::builder()
            .uri("/api/v1/drawings/doc-int/layouts/lay-int/xcf")
            .body(Body::empty())
            .unwrap()
    };
    fail_mode_int.store(0, Ordering::SeqCst);
    let start = std::time::Instant::now();
    let fallback = tokio::time::timeout(
        Duration::from_secs(2),
        app_int.clone().oneshot(layout_request()),
    )
    .await
    .expect("a blocked upgrade must yield the existing v1 frame")
    .unwrap();
    assert!(
        start.elapsed() >= Duration::from_millis(200),
        "GET returned without waiting for the upgrade"
    );
    assert_eq!(fallback.status(), StatusCode::OK);
    let bytes = fallback.into_body().collect().await.unwrap().to_bytes();
    let (_, _, old_frame) = XcfScene::decode_with_analytic(&bytes).unwrap();
    assert!(old_frame.arcs.is_empty());
    assert_eq!(
        repo_int
            .get_layout_for_document("doc-int", "lay-int")
            .unwrap()
            .unwrap()
            .encoder_version,
        1
    );

    resume_parse.send(()).unwrap();
    wait_for_revision_upgrade(&state_int, "rev-int").await;
    assert_eq!(parse_calls.load(Ordering::SeqCst), calls_before_retry + 1);
    assert_eq!(
        repo_int
            .get_layout_for_document("doc-int", "lay-int")
            .unwrap()
            .unwrap()
            .encoder_version,
        CURRENT_XCF_ENCODER_VERSION
    );
    let upgraded = app_int.oneshot(layout_request()).await.unwrap();
    assert_eq!(upgraded.status(), StatusCode::OK);
    let bytes = upgraded.into_body().collect().await.unwrap().to_bytes();
    let (_, _, new_frame) = XcfScene::decode_with_analytic(&bytes).unwrap();
    assert_eq!(new_frame.arcs.len(), 1);
    assert_eq!(new_frame.rings.len(), 1);
}
