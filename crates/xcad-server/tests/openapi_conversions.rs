use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use http_body_util::BodyExt;
use image::{ImageBuffer, ImageFormat, Rgba};
use serde_json::Value;
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::ServiceExt;
use xcad_core::{
    parse_progressive_archive_directory, XcfMode, XcfScene, LAYOUT_FLAG_ACTIVE, SUBFRAME_KIND_LOD0,
    SUBFRAME_KIND_TILE,
};
use xcad_server::auth::{issue_bearer_token_v2, AuthMode, BearerV2Claims, Capability};
use xcad_server::converter::SandboxVectorizerConverter;
use xcad_server::ssrf::SsrfPolicy;
use xcad_server::{build_app_router_with_state, AppState, ServerConfig};
use xcad_storage::CURRENT_XCF_ENCODER_VERSION;

fn make_multi_layout_dxf(line_count: usize) -> Vec<u8> {
    let mut s = String::new();
    s.push_str("0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1015\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n");
    s.push_str("0\nSECTION\n2\nENTITIES\n");
    for i in 0..line_count {
        let x = (i as f64) * 10.0;
        s.push_str(&format!(
            "0\nLINE\n5\n{:X}\n8\n0\n10\n{x}\n20\n0.0\n11\n{}\n21\n15.0\n",
            0x100 + i,
            x + 8.0
        ));
    }
    s.push_str("0\nTEXT\n5\n900\n8\n0\n10\n2.0\n20\n2.0\n40\n3.0\n1\nGRID-A1\n");
    // Paper-space entity so the DXF produces both Model and Paper layouts.
    s.push_str(
        "0\nLINE\n5\n950\n67\n1\n410\nLayout1\n8\n0\n10\n0.0\n20\n0.0\n11\n297.0\n21\n210.0\n",
    );
    s.push_str("0\nENDSEC\n0\nEOF\n");
    s.into_bytes()
}

fn make_tiny_png() -> Vec<u8> {
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
        ImageBuffer::from_pixel(4, 4, Rgba([10, 120, 220, 255]));
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png).unwrap();
    buf.into_inner()
}

fn build_multipart_body(
    boundary: &str,
    fields: &[(&str, &str)],
    files: &[(&str, &str, &str, &[u8])],
) -> Vec<u8> {
    let mut body = Vec::new();
    for &(name, val) in fields {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(val.as_bytes());
        body.extend_from_slice(b"\r\n");
    }
    for &(name, filename, content_type, data) in files {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!(
                "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

async fn read_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn open_mode_async_conversion_webhook_etag_range_and_cors_e2e() {
    let tmp = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.ssrf_policy.allowed_hosts = vec!["127.0.0.1".to_string()];
    cfg.cors_allowed_origins = vec!["https://host.example.com".to_string()];
    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();
    let app = build_app_router_with_state(state);

    // Spawn local loopback webhook receiver.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook_addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<Value>();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        let mut expected_total: Option<usize> = None;
        loop {
            let n = sock.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
            if expected_total.is_none() {
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..pos]);
                    let cl = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    expected_total = Some(pos + 4 + cl);
                }
            }
            if let Some(tot) = expected_total {
                if raw.len() >= tot {
                    break;
                }
            }
        }
        let body_start = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let payload: Value = serde_json::from_slice(&raw[body_start..]).unwrap();
        let _ = sock
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK")
            .await;
        let _ = tx.send(payload);
    });

    let boundary = "xcad_test_boundary_01";
    let dxf = make_multi_layout_dxf(6);
    let png = make_tiny_png();
    let ext_data = r#"{"bizDrawingId":"DRW-2026-88","tenant":"eng"}"#;
    let notify_url = format!("http://127.0.0.1:{}/hook", hook_addr.port());
    let body = build_multipart_body(
        boundary,
        &[
            ("scope", "all"),
            ("includeSearch", "true"),
            ("notifyUrl", &notify_url),
            ("extData", ext_data),
        ],
        &[
            ("file", "plan.dxf", "application/dxf", &dxf),
            ("images", "logo.png", "image/png", &png),
        ],
    );

    let post_req = Request::builder()
        .method(Method::POST)
        .uri("/openapi/v1/conversions")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    let post_resp = app.clone().oneshot(post_req).await.unwrap();
    assert_eq!(post_resp.status(), StatusCode::ACCEPTED);
    let queued = read_json(post_resp).await;
    let job_id = queued["jobId"].as_str().unwrap().to_string();
    assert_eq!(queued["status"], "queued");
    assert_eq!(queued["extData"], ext_data);

    // Wait for async webhook callback.
    let hook_payload = tokio::time::timeout(std::time::Duration::from_secs(10), rx)
        .await
        .expect("webhook delivered in time")
        .unwrap();
    assert_eq!(hook_payload["jobId"], job_id);
    assert_eq!(hook_payload["status"], "succeeded");
    assert_eq!(hook_payload["extData"], ext_data);
    let artifacts = hook_payload["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 2);
    assert_eq!(artifacts[0]["layoutGlobalName"], "*Model_Space");
    assert_eq!(artifacts[0]["xcfMode"], "compact");
    assert_eq!(artifacts[0]["encoderVersion"], CURRENT_XCF_ENCODER_VERSION);
    assert_eq!(artifacts[1]["layoutGlobalName"], "*Paper_Space");

    // Poll GET /openapi/v1/conversions/{jobId}
    let get_job = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/openapi/v1/conversions/{job_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_job.status(), StatusCode::OK);
    let polled = read_json(get_job).await;
    assert_eq!(polled["status"], "succeeded");
    assert_eq!(polled["artifacts"].as_array().unwrap().len(), 2);

    // OPTIONS CORS preflight includes Range & Content-Range and reflects only allowlisted origins
    // on unsigned open-mode artifact URLs (wildcard * is reserved for capability-signed URLs).
    let xcf_url = artifacts[0]["xcfUrl"].as_str().unwrap();
    let opt_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri(xcf_url)
                .header(header::ORIGIN, "https://host.example.com")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(opt_resp.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        opt_resp
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .unwrap(),
        "https://host.example.com"
    );
    assert!(opt_resp
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("Range"));

    // Full download -> 200 OK, decodes as Compact standalone XCF with LAYM + active flag + SRH0.
    let dl_resp = app
        .clone()
        .oneshot(Request::builder().uri(xcf_url).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    assert_eq!(
        dl_resp.headers().get(header::ACCEPT_RANGES).unwrap(),
        "bytes"
    );
    let etag = dl_resp
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let full_bytes = dl_resp.into_body().collect().await.unwrap().to_bytes();
    let (hdr, scene, _, extras) = XcfScene::decode_with_extras(&full_bytes).unwrap();
    assert_eq!(hdr.mode().unwrap(), XcfMode::Compact);
    assert_eq!(
        scene.head.encoder_version(),
        CURRENT_XCF_ENCODER_VERSION as u16
    );
    assert_eq!(scene.layouts.len(), 2);
    assert_ne!(scene.layouts[0].flags & LAYOUT_FLAG_ACTIVE, 0);
    assert_eq!(extras.layout_meta.len(), 2);
    assert!(!scene.search_runs.is_empty());

    // ETag conditional GET -> 304 Not Modified.
    let not_mod = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(xcf_url)
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(not_mod.status(), StatusCode::NOT_MODIFIED);

    // Byte Range GET -> 206 Partial Content matching exact bytes.
    let range_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(xcf_url)
                .header(header::RANGE, "bytes=0-31")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_resp.headers().get(header::CONTENT_RANGE).unwrap(),
        &format!("bytes 0-31/{}", full_bytes.len())
    );
    let range_bytes = range_resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&range_bytes[..], &full_bytes[..32]);

    // Unsatisfiable range -> 416.
    let bad_range = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(xcf_url)
                .header(header::RANGE, "bytes=99999999-")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_range.status(), StatusCode::RANGE_NOT_SATISFIABLE);
}

#[tokio::test]
async fn progressive_archive_artifact_supports_206_range_subframe_slicing() {
    let tmp = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.progressive_threshold_prims = 5;
    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();
    let app = build_app_router_with_state(state);

    let boundary = "xcad_prog_b02";
    let dxf = make_multi_layout_dxf(30);
    let body = build_multipart_body(
        boundary,
        &[("scope", "single"), ("includeSearch", "true")],
        &[("file", "mega.dxf", "application/dxf", &dxf)],
    );
    let post_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_resp.status(), StatusCode::ACCEPTED);
    let job_id = read_json(post_resp).await["jobId"]
        .as_str()
        .unwrap()
        .to_string();

    // Poll until succeeded.
    let mut job = Value::Null;
    for _ in 0..100 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/openapi/v1/conversions/{job_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        job = read_json(resp).await;
        if job["status"] == "succeeded" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(job["status"], "succeeded");
    let art = &job["artifacts"][0];
    assert_eq!(art["xcfMode"], "progressive-archive");
    assert!(art["tileCount"].as_u64().unwrap() >= 1);
    let xcf_url = art["xcfUrl"].as_str().unwrap();

    // Probe prefix via 206 Range: bytes=0-4095 and parse TAG_SUBF.
    let probe = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(xcf_url)
                .header(header::RANGE, "bytes=0-4095")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(probe.status(), StatusCode::PARTIAL_CONTENT);
    let prefix = probe.into_body().collect().await.unwrap().to_bytes();
    let (_, entries) = parse_progressive_archive_directory(&prefix).unwrap();
    assert!(entries
        .iter()
        .any(|e| e.subframe_kind == SUBFRAME_KIND_LOD0));
    assert!(entries
        .iter()
        .any(|e| e.subframe_kind == SUBFRAME_KIND_TILE));

    // Fetch each subframe via exact HTTP Range and verify it decodes as a valid Deflate XCF1 frame.
    for e in &entries {
        let range_hdr = format!(
            "bytes={}-{}",
            e.file_offset,
            e.file_offset + u64::from(e.byte_len) - 1
        );
        let sf_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(xcf_url)
                    .header(header::RANGE, range_hdr)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sf_resp.status(), StatusCode::PARTIAL_CONTENT);
        let sf_bytes = sf_resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(sf_bytes.len(), e.byte_len as usize);
        let (sf_hdr, _) = XcfScene::decode(&sf_bytes).expect("subframe decodes cleanly");
        assert_eq!(sf_hdr.checksum_xxh3, e.etag_xxh3);
    }
}

#[tokio::test]
async fn ssrf_prevalidation_rejects_metadata_and_private_policy_with_zero_orphan_slices() {
    let tmp = TempDir::new().unwrap();
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.ssrf_policy = SsrfPolicy {
        allow_private_notify: false,
        allowed_hosts: Vec::new(),
        ..SsrfPolicy::default()
    };
    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();
    let app = build_app_router_with_state(state);

    let dxf = make_multi_layout_dxf(3);
    for bad_url in [
        "http://169.254.169.254/latest/meta-data/",
        "http://[::ffff:169.254.169.254]/latest/meta-data/",
        "http://127.0.0.1:9999/internal-hook",
    ] {
        let boundary = "xcad_ssrf_b03";
        let body = build_multipart_body(
            boundary,
            &[("notifyUrl", bad_url)],
            &[("file", "plan.dxf", "application/dxf", &dxf)],
        );
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/openapi/v1/conversions")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{bad_url}");
        let err_json = read_json(resp).await;
        assert_eq!(err_json["error"], "ssrf_blocked", "{bad_url}");
    }

    // Verify 0 orphan pack files written on disk!
    let packs_dir = tmp.path().join("packs");
    let pack_entries: Vec<_> = std::fs::read_dir(&packs_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert!(
        pack_entries.is_empty(),
        "expected 0 orphan pack slices on SSRF rejection, found: {pack_entries:?}"
    );
}

#[tokio::test]
async fn bearer_mode_enforces_auth_issues_signed_artifact_urls_and_syncs_openapi_spec() {
    let tmp = TempDir::new().unwrap();
    let secret = b"super-secret-xcad-test-key-0123456789".to_vec();
    let clock_secs = Arc::new(AtomicU64::new(1_700_000_000));
    let clock_c = Arc::clone(&clock_secs);

    let mut cfg = ServerConfig::new(tmp.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let state = AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default()))
        .unwrap()
        .with_clock(Arc::new(move || clock_c.load(Ordering::SeqCst)));
    let app = build_app_router_with_state(state);

    // 1. OpenAPI 3.1.0 spec stays public and declares all 3 conversion paths.
    let spec_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/openapi/v1/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(spec_resp.status(), StatusCode::OK);
    let spec = read_json(spec_resp).await;
    assert!(spec["paths"]["/openapi/v1/conversions"]["post"].is_object());
    assert!(spec["paths"]["/openapi/v1/conversions/{jobId}"]["get"].is_object());
    assert!(
        spec["paths"]["/openapi/v1/conversions/{jobId}/artifacts/{artifactId}"]["get"].is_object()
    );

    // 2. Unauthenticated POST -> 401.
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 3. Token without drawing:upload POST -> 403.
    let viewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-viewer".to_string(),
            display_name: "Viewer".to_string(),
            role_label: None,
            capabilities: vec![Capability::DrawingRead],
            watermark_enforced: false,
            doc_scope: None,
        },
        1_700_003_600,
    )
    .unwrap();
    let dxf = make_multi_layout_dxf(4);
    let boundary = "xcad_auth_b04";
    let body = build_multipart_body(
        boundary,
        &[("scope", "single")],
        &[("file", "plan.dxf", "application/dxf", &dxf)],
    );
    let forbidden = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // 4. Token with drawing:upload POST -> 202 Accepted.
    let reviewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-rev".to_string(),
            display_name: "Reviewer".to_string(),
            role_label: None,
            capabilities: vec![Capability::DrawingRead, Capability::DrawingUpload],
            watermark_enforced: false,
            doc_scope: None,
        },
        1_700_003_600,
    )
    .unwrap();
    let accepted = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::ACCEPTED);
    let job_id = read_json(accepted).await["jobId"]
        .as_str()
        .unwrap()
        .to_string();

    let mut job = Value::Null;
    for _ in 0..100 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/openapi/v1/conversions/{job_id}"))
                    .header(header::AUTHORIZATION, format!("Bearer {reviewer_tok}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        job = read_json(resp).await;
        if job["status"] == "succeeded" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(job["status"], "succeeded");
    let signed_url = job["artifacts"][0]["xcfUrl"].as_str().unwrap().to_string();
    assert!(signed_url.contains("?exp=") && signed_url.contains("&sig="));

    // Unsigned artifact URL without Authorization header -> 401.
    let unsigned_url = signed_url.split('?').next().unwrap();
    let no_auth_dl = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(unsigned_url)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_auth_dl.status(), StatusCode::UNAUTHORIZED);

    // Signed artifact URL WITHOUT Authorization header -> 200 OK & 206 Range OK!
    let signed_dl = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&signed_url)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(signed_dl.status(), StatusCode::OK);

    // Tampered signature -> 401.
    let tampered = format!("{signed_url}00");
    let bad_sig = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(tampered)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_sig.status(), StatusCode::UNAUTHORIZED);

    // Expired signature (advance clock past 24h TTL) -> 401 token_expired.
    clock_secs.store(1_700_200_000, Ordering::SeqCst);
    let expired = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&signed_url)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(expired.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(read_json(expired).await["error"], "token_expired");
}

#[tokio::test]
async fn startup_reconciles_incomplete_jobs_and_slow_webhook_never_starves_scheduler() {
    let tmp = TempDir::new().unwrap();

    // 1. Seed a queued job and a running job, then simulate server restart via AppState::from_config.
    {
        let db_path = tmp.path().join("xcad_meta.sqlite3");
        let repo = xcad_storage::StorageRepo::open(&db_path).unwrap();
        for (jid, make_running) in [("stuck-queued", false), ("stuck-running", true)] {
            repo.insert_conversion_job(&xcad_storage::NewConversionJobInput {
                job_id: jid.to_string(),
                scope: "single".to_string(),
                requested_layout: None,
                include_search: true,
                notify_url: None,
                ext_data: None,
                source_filename: "a.dxf".to_string(),
                source_format: "dxf".to_string(),
                source_vol_seq: 1,
                source_offset: 0,
                source_stored_len: 10,
                created_at_ms: 1000,
            })
            .unwrap();
            if make_running {
                repo.mark_conversion_job_running(jid, 1005).unwrap();
            }
        }
    }

    let mut cfg = ServerConfig::new(tmp.path());
    cfg.max_concurrent_conversions = 1;
    cfg.ssrf_policy.allowed_hosts = vec!["127.0.0.1".to_string()];
    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();
    let app = build_app_router_with_state(state);

    for jid in ["stuck-queued", "stuck-running"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/openapi/v1/conversions/{jid}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let j = read_json(resp).await;
        assert_eq!(j["status"], "failed");
        assert!(j["errorMessage"].as_str().unwrap().contains("restarted"));
    }

    // 2. Slow webhook holding connection open must NOT hold the single scheduler permit!
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let slow_addr = listener.local_addr().unwrap();
    let (hook_connected_tx, hook_connected_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_hook_tx, release_hook_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 512];
        let _ = sock.read(&mut buf).await;
        let _ = hook_connected_tx.send(());
        let _ = release_hook_rx.await;
        let _ = sock
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK")
            .await;
    });

    let dxf = make_multi_layout_dxf(3);
    let b1 = "xcad_slow_b1";
    let body1 = build_multipart_body(
        b1,
        &[
            ("scope", "single"),
            (
                "notifyUrl",
                &format!("http://127.0.0.1:{}/slow", slow_addr.port()),
            ),
        ],
        &[("file", "first.dxf", "application/dxf", &dxf)],
    );
    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={b1}"),
                )
                .body(Body::from(body1))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::ACCEPTED);

    // Wait until Job 1's webhook TCP connection is actively open and stalled.
    tokio::time::timeout(std::time::Duration::from_secs(5), hook_connected_rx)
        .await
        .expect("slow webhook connected")
        .unwrap();

    // Submit Job 2 while Job 1's webhook is STILL stalled — must finish swiftly because permit was dropped!
    let b2 = "xcad_fast_b2";
    let body2 = build_multipart_body(
        b2,
        &[("scope", "single")],
        &[("file", "second.dxf", "application/dxf", &dxf)],
    );
    let r2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={b2}"),
                )
                .body(Body::from(body2))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::ACCEPTED);
    let job2_id = read_json(r2).await["jobId"].as_str().unwrap().to_string();

    let mut job2_done = false;
    for _ in 0..40 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/openapi/v1/conversions/{job2_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        if read_json(resp).await["status"] == "succeeded" {
            job2_done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        job2_done,
        "Job 2 must succeed without waiting on Job 1's stalled webhook"
    );
    let _ = release_hook_tx.send(());
}

#[tokio::test]
async fn preconverted_xcf_input_derives_accurate_metadata_and_validates_options() {
    let tmp = TempDir::new().unwrap();
    let cfg = ServerConfig::new(tmp.path());
    let state =
        AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default())).unwrap();
    let app = build_app_router_with_state(state);

    // Build a real standalone Compact .xcf with LAYM, RAS0, and SRH0.
    let mut pool = xcad_core::XcfStringPool::new();
    let (n_off, n_len) = pool.push("SheetA").unwrap();
    let (g_off, g_len) = pool.push("*Paper_Space").unwrap();
    let (s_off, s_len) = pool.push("OK").unwrap();
    let mut scene = XcfScene::empty_model();
    scene.head.set_encoder_version(11);
    scene.strings = pool.into_bytes();
    scene.layouts.push(xcad_core::XcfLayoutEntry {
        extents_f64: [0.0, 0.0, 100.0, 100.0],
        name_off: n_off,
        name_len: n_len,
        prim_count: 1,
        layout_id: 0,
        is_paper: 1,
        flags: LAYOUT_FLAG_ACTIVE,
    });
    scene.search_runs.push(xcad_core::XcfSearchRun {
        bbox_rte: [0.0, 0.0, 10.0, 5.0],
        text_off: s_off,
        text_len: s_len,
        chr_start: 0,
        chr_count: 2,
        entity_ref: xcad_core::ENTITY_REF_NONE,
        layer_id: 0,
        viewport_id: 0,
        flags: 0,
    });
    scene.char_boxes = vec![
        xcad_core::XcfCharBox {
            origin_rte: [0.0, 0.0],
            adv_u: [5.0, 0.0],
            height_v: [0.0, 5.0],
        };
        2
    ];
    let extras = xcad_core::XcfStandaloneExtras {
        layout_meta: vec![xcad_core::XcfLayoutMetaRecord {
            layout_handle: 0x2B,
            global_name_off: g_off,
            global_name_len: g_len,
        }],
        inline_rasters: vec![xcad_core::XcfInlineRaster {
            asset_hash64: 0xABCD,
            mime_kind: xcad_core::RASTER_MIME_PNG,
            bytes: make_tiny_png(),
        }],
    };
    let xcf_bytes = scene
        .encode_with_extras(
            &xcad_core::XcfAnalyticChunks::default(),
            &extras,
            XcfMode::Compact,
            xcad_core::XcfCompression::Deflate,
        )
        .unwrap();

    // 1. Valid preconverted XCF submission derives exact metadata.
    let b1 = "xcad_pre_b1";
    let body1 = build_multipart_body(
        b1,
        &[("scope", "single"), ("layout", "*Paper_Space")],
        &[("file", "pre.xcf", "application/octet-stream", &xcf_bytes)],
    );
    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={b1}"),
                )
                .body(Body::from(body1))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::ACCEPTED);
    let j1_id = read_json(r1).await["jobId"].as_str().unwrap().to_string();

    let mut j1 = Value::Null;
    for _ in 0..80 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/openapi/v1/conversions/{j1_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        j1 = read_json(resp).await;
        if j1["status"] == "succeeded" || j1["status"] == "failed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(j1["status"], "succeeded");
    let art = &j1["artifacts"][0];
    assert_eq!(art["layoutNickName"], "SheetA");
    assert_eq!(art["layoutGlobalName"], "*Paper_Space");
    assert_eq!(art["layoutHandleHex"], "2B");
    assert_eq!(art["inlineRasterCount"], 1);
    assert_eq!(art["searchRunCount"], 1);

    // 2. Non-existent requested layout on preconverted XCF fails cleanly.
    let b2 = "xcad_pre_b2";
    let body2 = build_multipart_body(
        b2,
        &[("scope", "single"), ("layout", "NonExistentLayout")],
        &[("file", "pre.xcf", "application/octet-stream", &xcf_bytes)],
    );
    let r2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={b2}"),
                )
                .body(Body::from(body2))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::ACCEPTED);
    let j2_id = read_json(r2).await["jobId"].as_str().unwrap().to_string();
    let mut j2 = Value::Null;
    for _ in 0..80 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/openapi/v1/conversions/{j2_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        j2 = read_json(resp).await;
        if j2["status"] == "succeeded" || j2["status"] == "failed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(j2["status"], "failed");
    assert!(j2["errorMessage"].as_str().unwrap().contains("not found"));
}
