//! End-to-end verification of `xcad-server` observability endpoints, headers & background error telemetry:
//!   - `Server-Timing` + `Timing-Allow-Origin: *` on `POST /api/v1/drawings` (`parse`, `vec`, `pack`)
//!   - `Server-Timing` + `Timing-Allow-Origin: *` on `GET /api/v1/drawings/{id}/layouts/{lid}/xcf` (`pack_read`)
//!   - Prometheus metrics exposition at `GET /api/v1/metrics` (`xcad_server_*` + `xcad_db_*`)
//!   - Auth & RBAC coverage (`401` missing/expired token, `403` Viewer role, `200` Admin role)
//!   - Sanitized background error counter (`xcad_server_bg_errors_total`) on corrupt startup recovery
//!   - Public-repo-safe external CAD corpus baseline harness via `XCAD_BENCH_CORPUS_DIR`
//!     (anonymized by `corpus-<sha256_12>`, zero filename/path leakage, synthetic fallback when unset)

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_server::{
    auth::{issue_bearer_token_v2, AuthMode, BearerV2Claims, Capability, CapabilitySet},
    build_app_router_with_config, ServerConfig,
};
use xcad_storage::{
    NewDocumentInput, NewLayoutV3Input, NewRevisionInput, StorageRepo, CURRENT_XCF_ENCODER_VERSION,
};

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

fn build_minimal_dxf_multipart(boundary: &str) -> Vec<u8> {
    let dxf = b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0.0\n20\n0.0\n11\n100.0\n21\n50.0\n0\nENDSEC\n0\nEOF\n";
    build_multipart_upload(boundary, "obs_test.dxf", dxf)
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

#[tokio::test]
async fn server_timing_headers_and_prometheus_metrics_endpoint_work_end_to_end() {
    let tmp = TempDir::new().expect("tempdir");
    let app = build_app_router_with_config(ServerConfig::new(tmp.path())).expect("router");

    let boundary = "----xcadObsBoundary777";
    let body = build_minimal_dxf_multipart(boundary);
    let upload_resp = app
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

    assert_eq!(upload_resp.status(), StatusCode::CREATED);
    assert_eq!(
        upload_resp
            .headers()
            .get("timing-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );
    let upload_st = upload_resp
        .headers()
        .get("server-timing")
        .expect("POST /api/v1/drawings must include Server-Timing header")
        .to_str()
        .unwrap()
        .to_string();
    assert!(upload_st.contains("parse;dur="), "got: {upload_st}");
    assert!(upload_st.contains("vec;dur="), "got: {upload_st}");
    assert!(upload_st.contains("pack;dur="), "got: {upload_st}");

    let upload_bytes = upload_resp.into_body().collect().await.unwrap().to_bytes();
    let detail: Value = serde_json::from_slice(&upload_bytes).unwrap();
    let xcf_url = detail["layouts"][0]["xcfUrl"].as_str().unwrap();

    let xcf_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(xcf_url)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(xcf_resp.status(), StatusCode::OK);
    assert_eq!(
        xcf_resp
            .headers()
            .get("timing-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );
    let xcf_st = xcf_resp
        .headers()
        .get("server-timing")
        .expect("GET .../xcf must include Server-Timing header")
        .to_str()
        .unwrap();
    assert!(xcf_st.contains("pack_read;dur="), "got: {xcf_st}");

    let metrics_resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(metrics_resp.status(), StatusCode::OK);
    let metrics_text = String::from_utf8(
        metrics_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(metrics_text.contains("xcad_server_upload_parse_us_count 1"));
    assert!(metrics_text.contains("xcad_server_upload_vectorize_us_count 1"));
    assert!(metrics_text.contains("xcad_server_xcf_pack_read_us_bucket"));
    assert!(metrics_text.contains("xcad_server_bg_errors_total 0"));
    assert!(metrics_text.contains("xcad_db_read_lock_wait_us_bucket"));
    assert!(metrics_text.contains("xcad_db_write_exec_us_count"));
}

#[tokio::test]
async fn bearer_mode_enforces_401_and_403_and_allows_admin_on_metrics_endpoint() {
    let tmp = TempDir::new().expect("tempdir");
    let secret = b"test-only-hmac-key-for-metrics-rbac-check".to_vec();
    let mut cfg = ServerConfig::new(tmp.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    let app = build_app_router_with_config(cfg).expect("router");

    // 1. Missing Authorization header -> 401 Unauthorized
    let missing_auth = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_auth.status(), StatusCode::UNAUTHORIZED);

    // 2. Expired Bearer token -> 401 Unauthorized
    let expired_admin_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-admin-expired".to_string(),
            display_name: "Expired Admin".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        1_000_000, // expired epoch seconds
    )
    .unwrap();
    let expired_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/metrics")
                .header("authorization", format!("Bearer {expired_admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(expired_resp.status(), StatusCode::UNAUTHORIZED);

    // 3. Valid non-admin Bearer token (even with all 8 workbench capabilities) -> 403 Forbidden
    let future_exp = 4_102_444_800u64;
    let viewer_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-viewer".to_string(),
            display_name: "Viewer".to_string(),
            role_label: None,
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: None,
        },
        future_exp,
    )
    .unwrap();
    let forbidden = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/metrics")
                .header("authorization", format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // 4. Valid system:admin Bearer token -> 200 OK
    let admin_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u-admin".to_string(),
            display_name: "Admin".to_string(),
            role_label: None,
            capabilities: vec![Capability::SystemAdmin],
            watermark_enforced: false,
            doc_scope: None,
        },
        future_exp,
    )
    .unwrap();
    let allowed = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/metrics")
                .header("authorization", format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(allowed.status(), StatusCode::OK);
}

#[tokio::test]
async fn startup_recovery_failure_increments_sanitized_bg_errors_counter() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("xcad_meta.sqlite3");
    {
        let repo = StorageRepo::open(&db_path).expect("open repo");
        repo.insert_document_bundle_v3(
            &NewDocumentInput {
                doc_id: "doc-corrupt-rec".to_string(),
                title: "confidential_project_plan.dwg".to_string(),
                created_at_ms: 1_765_000_000_000,
            },
            &NewRevisionInput {
                rev_id: "rev-corrupt-rec".to_string(),
                doc_id: "doc-corrupt-rec".to_string(),
                rev_no: 1,
                source_sha256: "cd".repeat(32),
                source_format: "DXF".to_string(),
                source_vol_seq: 99, // missing volume triggers startup_recovery_read_source error
                source_offset: 32,
                source_stored_len: 1024,
                source_raw_len: Some(1024),
                status: "ready".to_string(),
                created_at_ms: 1_765_000_000_000,
            },
            &[NewLayoutV3Input {
                layout_id: "lay-corrupt-rec".to_string(),
                rev_id: "rev-corrupt-rec".to_string(),
                layout_index: 0,
                name: "Paper1".to_string(),
                is_paper: true,
                xcf_vol_seq: 0,
                xcf_offset: 0,
                xcf_stored_len: 0,
                xcf_raw_len: 0,
                etag: String::new(),
                prim_count: 0,
                xcf_mode: 0,
                tile_count: 0,
                conversion_state: "building".to_string(),
                layout_generation: 1,
                search_vol_seq: 0,
                search_offset: 0,
                search_stored_len: 0,
                search_raw_len: 0,
                search_etag: String::new(),
                encoder_version: CURRENT_XCF_ENCODER_VERSION,
            }],
            &[],
            &[],
            &[],
            &[],
        )
        .expect("seed incomplete layout");
    }

    let app = build_app_router_with_config(ServerConfig::new(tmp.path())).expect("router");
    let mut text = String::new();
    for _ in 0..50 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/metrics")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        text = String::from_utf8(
            resp.into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        if text.contains("xcad_server_bg_errors_total 1") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        text.contains("xcad_server_bg_errors_total 1"),
        "expected bg_errors_total=1, got:\n{text}"
    );
    assert!(
        !text.contains("confidential_project_plan"),
        "metrics must never leak drawing titles"
    );
}

#[tokio::test]
async fn optional_external_corpus_end_to_end_benchmark_and_telemetry_audit() {
    let tmp = TempDir::new().expect("tempdir");
    let app = build_app_router_with_config(ServerConfig::new(tmp.path())).expect("router");

    // Collect external `.dwg`/`.dxf` files from `XCAD_BENCH_CORPUS_DIR` when provided;
    // otherwise run a deterministic in-memory synthetic sample so public CI never skips (`0 skipped`).
    let mut samples: Vec<(String, String, Vec<u8>)> = Vec::new();
    if let Ok(dir_str) = std::env::var("XCAD_BENCH_CORPUS_DIR") {
        let trimmed = dir_str.trim();
        if !trimmed.is_empty() {
            let mut paths: Vec<PathBuf> = std::fs::read_dir(trimmed)
                .expect("failed reading XCAD_BENCH_CORPUS_DIR")
                .filter_map(|e| e.ok().map(|d| d.path()))
                .filter(|p| {
                    p.is_file()
                        && p.extension().and_then(|s| s.to_str()).is_some_and(|ext| {
                            ext.eq_ignore_ascii_case("dwg") || ext.eq_ignore_ascii_case("dxf")
                        })
                })
                .collect();
            paths.sort();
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
        }
    }

    if samples.is_empty() {
        let synth = b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0.0\n20\n0.0\n11\n250.0\n21\n125.0\n0\nCIRCLE\n8\n0\n10\n50.0\n20\n50.0\n40\n25.0\n0\nENDSEC\n0\nEOF\n".to_vec();
        let digest = hex::encode(Sha256::digest(&synth));
        samples.push((format!("synth-{}", &digest[..12]), "dxf".to_string(), synth));
    }

    let boundary = "----xcadCorpusBenchBoundary901";
    let mut json_rows = Vec::with_capacity(samples.len());

    println!(
        "\n[xcad-corpus-bench] sample_id          | fmt | size_kib | layouts | prims    | tiles | parse_ms | vec_ms   | pack_ms  | xcf_read_ms"
    );
    for (anon_id, ext, bytes) in &samples {
        let upload_name = format!("{anon_id}.{ext}");
        let body = build_multipart_upload(boundary, &upload_name, bytes);
        let resp = app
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
        assert_eq!(
            resp.status(),
            StatusCode::CREATED,
            "corpus upload failed for {anon_id}"
        );
        let st_hdr = resp
            .headers()
            .get("server-timing")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let parse_ms = parse_server_timing_ms(&st_hdr, "parse")
            .unwrap_or_else(|| panic!("missing valid parse Server-Timing for {anon_id}: {st_hdr}"));
        let vec_ms = parse_server_timing_ms(&st_hdr, "vec")
            .unwrap_or_else(|| panic!("missing valid vec Server-Timing for {anon_id}: {st_hdr}"));
        let pack_ms = parse_server_timing_ms(&st_hdr, "pack")
            .unwrap_or_else(|| panic!("missing valid pack Server-Timing for {anon_id}: {st_hdr}"));

        let resp_bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let detail: Value = serde_json::from_slice(&resp_bytes).unwrap();
        let layouts = detail["layouts"].as_array().expect("layouts array");
        assert!(!layouts.is_empty());

        let primary = &layouts[0];
        let prim_count = primary["primCount"].as_u64().unwrap_or(0);
        let tile_count = primary["tileCount"].as_u64().unwrap_or(0);
        let xcf_mode = primary["xcfMode"].as_u64().unwrap_or(0);
        let xcf_url = primary["xcfUrl"].as_str().unwrap();
        let tiles_url = primary["tilesUrl"].as_str().unwrap();

        // Fetch primary XCF slice (Zstd negotiated) and capture pack_read;dur
        let xcf_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(xcf_url)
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
        let xcf_read_ms = parse_server_timing_ms(xcf_st, "pack_read").unwrap_or_else(|| {
            panic!("missing valid pack_read Server-Timing for {anon_id}: {xcf_st}")
        });
        let _ = tiles_url;

        // Wait for every uploaded layout (primary + secondary), its tiles, and search index to finish
        for lay_val in layouts {
            let lay_tiles_url = lay_val["tilesUrl"].as_str().expect("layout tilesUrl");
            let mut converged = false;
            for _ in 0..400 {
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
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            assert!(
                converged,
                "layout {lay_tiles_url} did not converge to ready within polling budget for {anon_id}"
            );
        }

        let detected_fmt = detail["sourceFormat"]
            .as_str()
            .unwrap_or(ext.as_str())
            .to_ascii_lowercase();
        let size_kib = bytes.len() as f64 / 1024.0;
        println!(
            "[xcad-corpus-bench] {:<18} | {:<3} | {:>8.1} | {:>7} | {:>8} | {:>5} | {:>8.2} | {:>8.2} | {:>8.2} | {:>11.3}",
            anon_id,
            detected_fmt,
            size_kib,
            layouts.len(),
            prim_count,
            tile_count,
            parse_ms,
            vec_ms,
            pack_ms,
            xcf_read_ms,
        );

        json_rows.push(format!(
            "{{\"sample_id\":\"{anon_id}\",\"source_format\":\"{detected_fmt}\",\"source_bytes\":{},\
             \"layouts\":{},\"primary_prims\":{prim_count},\"xcf_mode\":{xcf_mode},\"tile_count\":{tile_count},\
             \"parse_ms\":{parse_ms:.3},\"vec_ms\":{vec_ms:.3},\"pack_ms\":{pack_ms:.3},\"xcf_read_ms\":{xcf_read_ms:.3}}}",
            bytes.len(),
            layouts.len(),
        ));
    }

    // Verify zero background errors across the entire corpus run
    let metrics_resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(metrics_resp.status(), StatusCode::OK);
    let metrics_text = String::from_utf8(
        metrics_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(
        metrics_text.contains("xcad_server_bg_errors_total 0"),
        "corpus run must complete with zero background errors:\n{metrics_text}"
    );

    if let Ok(json_out) = std::env::var("XCAD_BENCH_JSON_OUT") {
        let doc = format!("{{\"samples\":[{}]}}\n", json_rows.join(","));
        if let Some(parent) = std::path::Path::new(&json_out).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(json_out, doc).expect("write XCAD_BENCH_JSON_OUT");
    }
}
