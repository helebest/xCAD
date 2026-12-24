use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use std::fs;
use std::io::{Read, Write};
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_server::{
    build_app_router_with_config,
    static_host::{resolve_sdk_umd_path_with_exe, resolve_static_dir_with_exe},
    ServerConfig,
};

#[test]
fn static_dir_and_sdk_self_discovery_resolves_exe_dir_and_parent_roots() {
    let tmp = TempDir::new().unwrap();
    let cwd = tmp.path().join("arbitrary-cwd");
    let install_root = tmp.path().join("install");
    let exe_bin = install_root.join("bin");
    let parent_web_dist = install_root.join("web-dist");
    let exe_web_dist = exe_bin.join("web-dist");
    let cwd_web_dist = cwd.join("web-dist");
    let custom_exe_dist = exe_bin.join("custom-static");

    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&exe_bin).unwrap();

    // 1. Nothing exists -> None.
    assert_eq!(
        resolve_static_dir_with_exe(None, &cwd, Some(&exe_bin)),
        None
    );

    // 2. <exe_dir>/../web-dist exists -> found.
    fs::create_dir_all(&parent_web_dist).unwrap();
    assert_eq!(
        resolve_static_dir_with_exe(None, &cwd, Some(&exe_bin)),
        Some(parent_web_dist.clone())
    );

    // 3. <exe_dir>/web-dist exists -> beats <exe_dir>/../web-dist.
    fs::create_dir_all(&exe_web_dist).unwrap();
    assert_eq!(
        resolve_static_dir_with_exe(None, &cwd, Some(&exe_bin)),
        Some(exe_web_dist.clone())
    );

    // 4. <cwd>/web-dist exists -> beats <exe_dir>/web-dist.
    fs::create_dir_all(&cwd_web_dist).unwrap();
    assert_eq!(
        resolve_static_dir_with_exe(None, &cwd, Some(&exe_bin)),
        Some(cwd_web_dist.clone())
    );

    // 5. Explicit relative env resolved against exe_dir when not under cwd.
    fs::create_dir_all(&custom_exe_dist).unwrap();
    assert_eq!(
        resolve_static_dir_with_exe(Some("custom-static"), &cwd, Some(&exe_bin)),
        Some(custom_exe_dist.clone())
    );

    // 6. SDK UMD self-discovery via exe_dir (<exe_dir>/statics/XCadSDK.js and <exe_dir>/web-dist/statics/XCadSDK.js).
    let sdk_exe_direct = exe_bin.join("statics").join("XCadSDK.js");
    fs::create_dir_all(sdk_exe_direct.parent().unwrap()).unwrap();
    fs::write(&sdk_exe_direct, b"// direct").unwrap();
    assert_eq!(
        resolve_sdk_umd_path_with_exe(None, None, &cwd, Some(&exe_bin)),
        Some(sdk_exe_direct)
    );

    let sdk_exe_webdist = exe_web_dist.join("statics").join("XCadSDK.js");
    fs::create_dir_all(sdk_exe_webdist.parent().unwrap()).unwrap();
    fs::write(&sdk_exe_webdist, b"// web-dist").unwrap();
    assert_eq!(
        resolve_sdk_umd_path_with_exe(None, None, &cwd, Some(&exe_bin)),
        Some(sdk_exe_webdist)
    );
}

#[tokio::test]
async fn static_host_serves_precompressed_gz_sidecars_with_original_mime_and_blocks_direct_gz() {
    let data_dir = TempDir::new().unwrap();
    let web_dir = TempDir::new().unwrap();
    let assets_dir = web_dir.path().join("assets");
    fs::create_dir_all(&assets_dir).unwrap();

    fs::write(
        web_dir.path().join("index.html"),
        b"<html><body>ok</body></html>",
    )
    .unwrap();

    let raw_js = "export const message = 'hello xcad precompressed bundle';\n".repeat(40);
    let js_path = assets_dir.join("app-abc123.js");
    fs::write(&js_path, raw_js.as_bytes()).unwrap();

    let mut enc = GzEncoder::new(Vec::new(), Compression::best());
    enc.write_all(raw_js.as_bytes()).unwrap();
    let gz_js = enc.finish().unwrap();
    fs::write(assets_dir.join("app-abc123.js.gz"), &gz_js).unwrap();

    let mut cfg = ServerConfig::new(data_dir.path());
    cfg.static_dir = Some(web_dir.path().to_path_buf());
    let app = build_app_router_with_config(cfg).unwrap();

    // 1. Client accepting gzip receives sidecar .gz bytes with original JS MIME, immutable cache,
    //    Content-Encoding: gzip, and Vary: Accept-Encoding.
    let resp_gz = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/assets/app-abc123.js")
                .header(header::ACCEPT_ENCODING, "br, gzip, deflate")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_gz.status(), StatusCode::OK);
    assert_eq!(
        resp_gz
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/javascript; charset=utf-8")
    );
    assert_eq!(
        resp_gz
            .headers()
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok()),
        Some("gzip")
    );
    assert!(resp_gz
        .headers()
        .get(header::VARY)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("Accept-Encoding"));
    assert!(resp_gz
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("immutable"));
    let gz_body = to_bytes(resp_gz.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(&gz_body[..], &gz_js[..]);
    let mut dec = GzDecoder::new(&gz_body[..]);
    let mut decoded = String::new();
    dec.read_to_string(&mut decoded).unwrap();
    assert_eq!(decoded, raw_js);

    // 2. Client NOT accepting gzip receives raw JS bytes, NO Content-Encoding, still Vary: Accept-Encoding.
    let resp_raw = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/assets/app-abc123.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_raw.status(), StatusCode::OK);
    assert!(resp_raw.headers().get(header::CONTENT_ENCODING).is_none());
    assert!(resp_raw
        .headers()
        .get(header::VARY)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("Accept-Encoding"));
    let raw_body = to_bytes(resp_raw.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(&raw_body[..], raw_js.as_bytes());

    // 3. HEAD request with Accept-Encoding: gzip returns compressed Content-Length and empty body.
    let resp_head = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::HEAD)
                .uri("/assets/app-abc123.js")
                .header(header::ACCEPT_ENCODING, "gzip")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_head.status(), StatusCode::OK);
    assert_eq!(
        resp_head
            .headers()
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok()),
        Some("gzip")
    );
    assert_eq!(
        resp_head
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()),
        Some(gz_js.len().to_string().as_str())
    );
    assert!(to_bytes(resp_head.into_body(), 1024)
        .await
        .unwrap()
        .is_empty());

    // 4. Direct request to `.gz` sidecar URL MUST be blocked with 404.
    let resp_direct_gz = app
        .oneshot(
            Request::builder()
                .uri("/assets/app-abc123.js.gz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_direct_gz.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn open_mode_allow_insecure_open_permits_lan_literal_ips_while_blocking_domains_and_bad_loopback_ports(
) {
    let data_dir = TempDir::new().unwrap();

    // 1. With allow_insecure_open = true on 0.0.0.0:8090: non-loopback literal IPs (any mapped port) pass,
    //    while domains, wrong loopback ports, and missing Host remain 403 forbidden_host.
    let mut cfg = ServerConfig::new(data_dir.path());
    cfg.auth_mode = xcad_server::auth::AuthMode::Open;
    cfg.allow_insecure_open = true;
    cfg.listen_addr = Some("0.0.0.0:8090".parse().unwrap());
    let app = build_app_router_with_config(cfg).unwrap();

    for ok_ip_host in [
        "192.168.10.50:8090",
        "192.168.10.50:18090",
        "10.0.12.34",
        "[fd12:3456:789a::1]:18090",
        "[::ffff:192.168.10.50]:18090",
        "[::ffff:127.0.0.1]:8090",
        "127.0.0.1:8090",
        "localhost:8090",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings")
                    .header(header::HOST, ok_ip_host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "expected 200 for allowed literal IP / loopback host '{ok_ip_host}'"
        );
    }

    for bad_host in [
        "rebind.attacker.example:8090",
        "localhost.attacker.example:8090",
        "127.0.0.1:9999",
        "[::1]:9999",
        "[::ffff:127.0.0.1]:9999",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings")
                    .header(header::HOST, bad_host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "expected 403 forbidden_host for '{bad_host}'"
        );
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 16 * 1024).await.unwrap()).unwrap();
        assert_eq!(body["error"], "forbidden_host");
    }

    // Missing Host header on a bound listener must still return 403.
    let missing_host = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_host.status(), StatusCode::FORBIDDEN);

    // 2. Default allow_insecure_open = false on 0.0.0.0:8090 MUST still block unallowlisted LAN IPs.
    let mut strict_cfg = ServerConfig::new(data_dir.path());
    strict_cfg.auth_mode = xcad_server::auth::AuthMode::Open;
    strict_cfg.listen_addr = Some("0.0.0.0:8090".parse().unwrap());
    assert!(!strict_cfg.allow_insecure_open);
    let strict_app = build_app_router_with_config(strict_cfg).unwrap();
    let blocked_lan = strict_app
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .header(header::HOST, "192.168.10.50:8090")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(blocked_lan.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn local_healthcheck_and_binary_cli_version_healthcheck_and_dotenv_bootstrap() {
    use std::process::Command;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // 1. Live xcad-server router on ephemeral localhost port.
    let data_dir = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bound_addr = listener.local_addr().unwrap();
    let mut cfg = ServerConfig::new(data_dir.path());
    cfg.listen_addr = Some(bound_addr);
    let app = build_app_router_with_config(cfg).unwrap();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Convert 0.0.0.0:<port> -> 127.0.0.1:<port> succeeds against live /healthz.
    let wildcard_addr = format!("0.0.0.0:{}", bound_addr.port());
    let hc_ok = tokio::task::spawn_blocking(move || {
        xcad_server::run_local_healthcheck(Some(&wildcard_addr), None, Duration::from_secs(3))
    })
    .await
    .unwrap();
    assert!(hc_ok.is_ok(), "expected healthcheck Ok, got {hc_ok:?}");

    // 2. Non-200 / bad JSON endpoint fails healthcheck.
    let bad_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bad_addr = bad_listener.local_addr().unwrap();
    let bad_handle = tokio::spawn(async move {
        if let Ok((mut sock, _)) = bad_listener.accept().await {
            let mut buf = [0u8; 512];
            let _ = sock.read(&mut buf).await;
            let _ = sock
                .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\n\r\nno")
                .await;
        }
    });
    let bad_str = bad_addr.to_string();
    let hc_err = tokio::task::spawn_blocking(move || {
        xcad_server::run_local_healthcheck(Some(&bad_str), None, Duration::from_secs(3))
    })
    .await
    .unwrap();
    assert!(hc_err.is_err());
    let _ = bad_handle.await;

    // 3. Binary `--version` and `-V` print `xcad-server <version> (<sha>)` and exit 0.
    let bin = env!("CARGO_BIN_EXE_xcad-server");
    for flag in ["--version", "-V"] {
        let out = Command::new(bin)
            .arg(flag)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .output()
            .expect("spawn xcad-server --version");
        assert!(out.status.success(), "{flag} failed: {out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(&format!("xcad-server {}", env!("CARGO_PKG_VERSION")))
                && stdout.contains('(')
                && stdout.contains(')'),
            "unexpected version output for {flag}: {stdout}"
        );
    }

    // 4. Binary `--healthcheck` loads XCAD_ADDR from `<cwd>/.env` when unset, without overwriting
    //    explicit process env vars.
    let dotenv_dir = TempDir::new().unwrap();
    fs::write(
        dotenv_dir.path().join(".env"),
        format!("# comment\nXCAD_ADDR=0.0.0.0:{}\n", bound_addr.port()),
    )
    .unwrap();

    let dotenv_path = dotenv_dir.path().to_path_buf();
    let out_hc_ok = tokio::task::spawn_blocking(move || {
        let mut hc_ok_cmd = Command::new(bin);
        hc_ok_cmd
            .arg("--healthcheck")
            .current_dir(&dotenv_path)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default());
        if let Ok(sysroot) = std::env::var("SYSTEMROOT") {
            hc_ok_cmd.env("SYSTEMROOT", sysroot);
        }
        hc_ok_cmd.output().expect("spawn xcad-server --healthcheck")
    })
    .await
    .unwrap();
    assert!(
        out_hc_ok.status.success(),
        "expected --healthcheck via .env to exit 0, stderr={}",
        String::from_utf8_lossy(&out_hc_ok.stderr)
    );

    // Explicit XCAD_ADDR pointing to closed port overrides .env and exits 1.
    let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = dead_listener.local_addr().unwrap();
    drop(dead_listener);
    let dotenv_path2 = dotenv_dir.path().to_path_buf();
    let out_hc_fail = tokio::task::spawn_blocking(move || {
        let mut hc_fail_cmd = Command::new(bin);
        hc_fail_cmd
            .arg("--healthcheck")
            .current_dir(&dotenv_path2)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("XCAD_ADDR", dead_addr.to_string());
        if let Ok(sysroot) = std::env::var("SYSTEMROOT") {
            hc_fail_cmd.env("SYSTEMROOT", sysroot);
        }
        hc_fail_cmd
            .output()
            .expect("spawn xcad-server --healthcheck dead")
    })
    .await
    .unwrap();
    assert!(
        !out_hc_fail.status.success(),
        "expected --healthcheck against dead port to exit non-zero"
    );

    server_handle.abort();
}

fn base64url_encode_test(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if i + 2 < input.len() {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        }
        i += 3;
    }
    out
}

fn make_unsigned_jwt_test(payload: &serde_json::Value) -> String {
    let hdr = base64url_encode_test(br#"{"alg":"RS256","typ":"JWT"}"#);
    let body = base64url_encode_test(&serde_json::to_vec(payload).unwrap());
    format!("{hdr}.{body}.mock_sig")
}

fn parse_query_params_test(query: &str) -> std::collections::HashMap<String, String> {
    fn hex_val(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    fn pct_decode(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
            } else if bytes[i] == b'+' {
                out.push(b' ');
                i += 1;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    let mut map = std::collections::HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(pct_decode(k), pct_decode(v));
        }
    }
    map
}

#[tokio::test]
async fn sso_embed_config_exposes_oidc_and_external_only_in_bearer_mode() {
    use xcad_server::auth::AuthMode;
    use xcad_server::sso::SsoConfig;

    let data_dir = TempDir::new().unwrap();
    let secret = b"sso-embed-config-test-secret-32b!".to_vec();

    // 1. Bearer + External SSO -> ssoMode="external", ssoLoginUrl, ssoLogoutUrl present.
    let ext_sso = SsoConfig::from_env_map(|k| match k {
        "XCAD_SSO_LOGIN_URL" => Some("https://portal.corp.example/sso/login".to_string()),
        "XCAD_SSO_LOGOUT_URL" => Some("https://portal.corp.example/sso/logout".to_string()),
        _ => None,
    })
    .unwrap();
    let mut cfg_ext = ServerConfig::new(data_dir.path());
    cfg_ext.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    cfg_ext.sso = ext_sso.clone();
    let app_ext = build_app_router_with_config(cfg_ext).unwrap();
    let resp_ext = app_ext
        .oneshot(
            Request::builder()
                .uri("/api/v1/embed/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ext.status(), StatusCode::OK);
    let body_ext: serde_json::Value =
        serde_json::from_slice(&to_bytes(resp_ext.into_body(), 16 * 1024).await.unwrap()).unwrap();
    assert_eq!(body_ext["authMode"], "bearer");
    assert_eq!(body_ext["ssoMode"], "external");
    assert_eq!(
        body_ext["ssoLoginUrl"],
        "https://portal.corp.example/sso/login"
    );
    assert_eq!(
        body_ext["ssoLogoutUrl"],
        "https://portal.corp.example/sso/logout"
    );

    // 2. Open mode + External SSO configured -> SSO fields MUST be omitted.
    let mut cfg_open = ServerConfig::new(data_dir.path());
    cfg_open.auth_mode = AuthMode::Open;
    cfg_open.sso = ext_sso;
    let app_open = build_app_router_with_config(cfg_open).unwrap();
    let resp_open = app_open
        .oneshot(
            Request::builder()
                .uri("/api/v1/embed/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body_open: serde_json::Value =
        serde_json::from_slice(&to_bytes(resp_open.into_body(), 16 * 1024).await.unwrap()).unwrap();
    assert!(body_open.get("ssoMode").is_none());
    assert!(body_open.get("ssoLoginUrl").is_none());
    assert!(body_open.get("ssoLogoutUrl").is_none());

    // 3. Bearer + OIDC -> ssoMode="oidc", ssoLoginUrl="/api/v1/auth/sso/login".
    let oidc_sso = SsoConfig::from_env_map(|k| match k {
        "XCAD_SSO_AUTH_URL" => Some("https://iam.corp.example/oauth/authorize".to_string()),
        "XCAD_SSO_TOKEN_URL" => Some("https://iam.corp.example/oauth/token".to_string()),
        "XCAD_SSO_CLIENT_ID" => Some("xcad-web".to_string()),
        "XCAD_SSO_LOGOUT_URL" => Some("https://iam.corp.example/oauth/logout".to_string()),
        _ => None,
    })
    .unwrap();
    let mut cfg_oidc = ServerConfig::new(data_dir.path());
    cfg_oidc.auth_mode = AuthMode::Bearer { secret };
    cfg_oidc.sso = oidc_sso;
    let app_oidc = build_app_router_with_config(cfg_oidc).unwrap();
    let resp_oidc = app_oidc
        .oneshot(
            Request::builder()
                .uri("/api/v1/embed/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body_oidc: serde_json::Value =
        serde_json::from_slice(&to_bytes(resp_oidc.into_body(), 16 * 1024).await.unwrap()).unwrap();
    assert_eq!(body_oidc["ssoMode"], "oidc");
    assert_eq!(body_oidc["ssoLoginUrl"], "/api/v1/auth/sso/login");
    assert_eq!(
        body_oidc["ssoLogoutUrl"],
        "https://iam.corp.example/oauth/logout"
    );
}

#[test]
fn sso_oidc_02_pure_capability_mapping_rules_and_admin_anti_escalation() {
    use xcad_server::auth::{Capability, CapabilitySet};
    use xcad_server::sso::{resolve_sso_identity, SsoConfig, SsoMode};

    let oidc_from = |extra: &[(&str, &str)]| {
        let mut map = std::collections::HashMap::<&str, &str>::new();
        map.insert("XCAD_SSO_AUTH_URL", "http://127.0.0.1:9999/authorize");
        map.insert("XCAD_SSO_TOKEN_URL", "http://127.0.0.1:9999/token");
        map.insert("XCAD_SSO_CLIENT_ID", "xcad-client");
        for &(k, v) in extra {
            map.insert(k, v);
        }
        let cfg = SsoConfig::from_env_map(|k| map.get(k).map(|v| (*v).to_string())).unwrap();
        match cfg.mode {
            SsoMode::Oidc(o) => o,
            other => panic!("expected OIDC mode, got {other:?}"),
        }
    };

    // 1. Direct XCAD_SSO_CAPABILITIES_CLAIM (array) + custom role_label claim.
    let cfg_direct = oidc_from(&[("XCAD_SSO_ROLE_LABEL_CLAIM", "title")]);
    let claims_direct: serde_json::Map<String, serde_json::Value> =
        serde_json::from_value(serde_json::json!({
            "sub": "u-1001",
            "name": "张工",
            "title": "高级结构工程师",
            "xcad_capabilities": ["drawing:read", "annotation:create", "annotation:reply"]
        }))
        .unwrap();
    let id1 = resolve_sso_identity(&claims_direct, &cfg_direct.claim_mapping).unwrap();
    assert_eq!(id1.sub, "u-1001");
    assert_eq!(id1.display_name, "张工");
    assert_eq!(id1.role_label.as_deref(), Some("高级结构工程师"));
    assert_eq!(
        id1.capabilities,
        CapabilitySet::from_slice(&[
            Capability::DrawingRead,
            Capability::AnnotationCreate,
            Capability::AnnotationReply
        ])
    );

    // 2. Multi-group union via XCAD_SSO_CAPABILITY_MAP (`*` = 9, `workbench` = 8, granular caps).
    let cfg_groups = oidc_from(&[(
        "XCAD_SSO_CAPABILITY_MAP",
        "cad-admins=*;cad-reviewers=workbench;cad-archive=drawing:read,drawing:export;cad-annot=annotation:reply",
    )]);
    let claims_union: serde_json::Map<String, serde_json::Value> =
        serde_json::from_value(serde_json::json!({
            "sub": "u-archive",
            "preferred_username": "ArchiveBot",
            "groups": ["cad-archive", "cad-annot"]
        }))
        .unwrap();
    let id2 = resolve_sso_identity(&claims_union, &cfg_groups.claim_mapping).unwrap();
    assert_eq!(id2.display_name, "ArchiveBot");
    assert_eq!(
        id2.capabilities,
        CapabilitySet::from_slice(&[
            Capability::DrawingRead,
            Capability::DrawingExport,
            Capability::AnnotationReply
        ])
    );

    // Admin group `*` grants all 9 capabilities including SystemAdmin.
    let claims_admin: serde_json::Map<String, serde_json::Value> =
        serde_json::from_value(serde_json::json!({
            "sub": "u-admin",
            "groups": "cad-admins"
        }))
        .unwrap();
    let id_admin = resolve_sso_identity(&claims_admin, &cfg_groups.claim_mapping).unwrap();
    assert_eq!(id_admin.capabilities, CapabilitySet::ALL);

    // 3. XCAD_SSO_DEFAULT_CAPABILITIES fallback ALWAYS strips `system:admin` even if operator writes `*` or `system:admin`.
    let cfg_default_esc = oidc_from(&[("XCAD_SSO_DEFAULT_CAPABILITIES", "*,system:admin")]);
    let claims_unmatched: serde_json::Map<String, serde_json::Value> =
        serde_json::from_value(serde_json::json!({
            "id": "u-plain",
            "groups": ["unmapped-dept"]
        }))
        .unwrap();
    let id_def = resolve_sso_identity(&claims_unmatched, &cfg_default_esc.claim_mapping).unwrap();
    assert_eq!(id_def.sub, "u-plain");
    assert_eq!(id_def.capabilities, CapabilitySet::ALL_WORKBENCH);
    assert!(!id_def.capabilities.has(Capability::SystemAdmin));

    // 4. Empty XCAD_SSO_DEFAULT_CAPABILITIES="" + unmatched group yields empty CapabilitySet.
    let cfg_deny_default = oidc_from(&[("XCAD_SSO_DEFAULT_CAPABILITIES", "")]);
    let id_empty =
        resolve_sso_identity(&claims_unmatched, &cfg_deny_default.claim_mapping).unwrap();
    assert!(id_empty.capabilities.is_empty());

    // 5. Explicit empty `"xcad_capabilities": []` and matched empty group rule (`guests=`) MUST
    //    NOT fall back to non-empty XCAD_SSO_DEFAULT_CAPABILITIES (`workbench`).
    let cfg_explicit_empty = oidc_from(&[
        ("XCAD_SSO_CAPABILITY_MAP", "guests=;cad-reviewers=workbench"),
        ("XCAD_SSO_DEFAULT_CAPABILITIES", "workbench"),
    ]);
    let claims_empty_cap_claim: serde_json::Map<String, serde_json::Value> =
        serde_json::from_value(serde_json::json!({
            "sub": "u-explicit-empty-caps",
            "xcad_capabilities": []
        }))
        .unwrap();
    let id_explicit_empty_claim =
        resolve_sso_identity(&claims_empty_cap_claim, &cfg_explicit_empty.claim_mapping).unwrap();
    assert!(
        id_explicit_empty_claim.capabilities.is_empty(),
        "explicit empty xcad_capabilities claim must not fall back to default capabilities"
    );

    let claims_empty_group_rule: serde_json::Map<String, serde_json::Value> =
        serde_json::from_value(serde_json::json!({
            "sub": "u-empty-group-rule",
            "groups": ["guests"]
        }))
        .unwrap();
    let id_empty_group =
        resolve_sso_identity(&claims_empty_group_rule, &cfg_explicit_empty.claim_mapping).unwrap();
    assert!(
        id_empty_group.capabilities.is_empty(),
        "matched empty group rule 'guests=' must not fall back to default capabilities"
    );
}

#[tokio::test]
async fn sso_oidc_01_and_03_full_pkce_loop_and_security_defenses_against_mock_iam() {
    use sha2::{Digest, Sha256};
    use std::sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use xcad_server::{
        auth::AuthMode, build_app_router_with_state, converter::SandboxVectorizerConverter,
        sso::SsoConfig, AppState,
    };

    // Start ephemeral Mock OIDC IAM server validating PKCE code_verifier & Bearer access_token.
    let iam_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let iam_addr = iam_listener.local_addr().unwrap();
    let recorded_token_body = Arc::new(Mutex::new(String::new()));
    let recorded_token_auth = Arc::new(Mutex::new(Option::<String>::None));
    let recorded_token_body_srv = Arc::clone(&recorded_token_body);
    let recorded_token_auth_srv = Arc::clone(&recorded_token_auth);

    let iam_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = iam_listener.accept().await else {
                break;
            };
            let rec = Arc::clone(&recorded_token_body_srv);
            let rec_auth = Arc::clone(&recorded_token_auth_srv);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut target_len: Option<usize> = None;
                loop {
                    let Ok(n) = sock.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if target_len.is_none() {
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
                            target_len = Some(pos + 4 + cl);
                        }
                    }
                    if target_len.is_some_and(|tot| raw.len() >= tot) {
                        break;
                    }
                }
                let head_end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(0);
                let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
                let body =
                    String::from_utf8_lossy(&raw[(head_end + 4).min(raw.len())..]).to_string();
                let first_line = head.lines().next().unwrap_or("");

                let (status_line, resp_json) = if first_line.starts_with("POST /token ") {
                    *rec.lock().unwrap() = body.clone();
                    let req_auth = head.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("authorization") {
                            Some(v.trim().to_string())
                        } else {
                            None
                        }
                    });
                    *rec_auth.lock().unwrap() = req_auth;
                    let params = parse_query_params_test(&body);
                    match params.get("code").map(String::as_str) {
                        Some("good_code_reviewer") => {
                            let id_token = make_unsigned_jwt_test(&serde_json::json!({
                                "sub": "iam-user-77",
                                "name": "李审图",
                                "aud": "xcad-enterprise-web",
                                "exp": 1_800_003_600u64,
                                "nbf": 1_799_999_990u64
                            }));
                            (
                                "HTTP/1.1 200 OK",
                                serde_json::json!({
                                    "access_token": "tok-reviewer-xyz",
                                    "token_type": "Bearer",
                                    "id_token": id_token
                                })
                                .to_string(),
                            )
                        }
                        Some("good_code_no_caps") => {
                            let id_token = make_unsigned_jwt_test(&serde_json::json!({
                                "sub": "iam-unmapped",
                                "name": "外部访客",
                                "groups": ["guest-none"],
                                "aud": ["other-client", "xcad-enterprise-web"],
                                "exp": 1_800_003_600u64
                            }));
                            (
                                "HTTP/1.1 200 OK",
                                serde_json::json!({
                                    "access_token": "tok-nocaps-xyz",
                                    "token_type": "Bearer",
                                    "id_token": id_token
                                })
                                .to_string(),
                            )
                        }
                        Some("bad_id_token_malformed") => (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "access_token": "tok-reviewer-xyz",
                                "token_type": "Bearer",
                                "id_token": "not-a-jwt"
                            })
                            .to_string(),
                        ),
                        Some("bad_id_token_aud") => {
                            let id_token = make_unsigned_jwt_test(&serde_json::json!({
                                "sub": "iam-user-77",
                                "aud": "wrong-client-id",
                                "exp": 1_800_003_600u64
                            }));
                            (
                                "HTTP/1.1 200 OK",
                                serde_json::json!({
                                    "access_token": "tok-reviewer-xyz",
                                    "token_type": "Bearer",
                                    "id_token": id_token
                                })
                                .to_string(),
                            )
                        }
                        Some("bad_id_token_exp") => {
                            let id_token = make_unsigned_jwt_test(&serde_json::json!({
                                "sub": "iam-user-77",
                                "aud": "xcad-enterprise-web",
                                "exp": 1_799_999_999u64
                            }));
                            (
                                "HTTP/1.1 200 OK",
                                serde_json::json!({
                                    "access_token": "tok-reviewer-xyz",
                                    "token_type": "Bearer",
                                    "id_token": id_token
                                })
                                .to_string(),
                            )
                        }
                        Some("bad_id_token_nbf") => {
                            let id_token = make_unsigned_jwt_test(&serde_json::json!({
                                "sub": "iam-user-77",
                                "aud": "xcad-enterprise-web",
                                "exp": 1_800_003_600u64,
                                "nbf": 1_800_000_120u64
                            }));
                            (
                                "HTTP/1.1 200 OK",
                                serde_json::json!({
                                    "access_token": "tok-reviewer-xyz",
                                    "token_type": "Bearer",
                                    "id_token": id_token
                                })
                                .to_string(),
                            )
                        }
                        Some("bad_sub_mismatch") => {
                            let id_token = make_unsigned_jwt_test(&serde_json::json!({
                                "sub": "iam-different-account",
                                "aud": "xcad-enterprise-web",
                                "exp": 1_800_003_600u64
                            }));
                            (
                                "HTTP/1.1 200 OK",
                                serde_json::json!({
                                    "access_token": "tok-reviewer-xyz",
                                    "token_type": "Bearer",
                                    "id_token": id_token
                                })
                                .to_string(),
                            )
                        }
                        Some("bad_id_token_missing_sub") => {
                            let id_token = make_unsigned_jwt_test(&serde_json::json!({
                                "name": "NoSub",
                                "aud": "xcad-enterprise-web",
                                "exp": 1_800_003_600u64
                            }));
                            (
                                "HTTP/1.1 200 OK",
                                serde_json::json!({
                                    "access_token": "tok-reviewer-xyz",
                                    "token_type": "Bearer",
                                    "id_token": id_token
                                })
                                .to_string(),
                            )
                        }
                        Some("bad_userinfo_missing_sub") => {
                            let id_token = make_unsigned_jwt_test(&serde_json::json!({
                                "sub": "iam-user-77",
                                "aud": "xcad-enterprise-web",
                                "exp": 1_800_003_600u64
                            }));
                            (
                                "HTTP/1.1 200 OK",
                                serde_json::json!({
                                    "access_token": "tok-missing-sub-xyz",
                                    "token_type": "Bearer",
                                    "id_token": id_token
                                })
                                .to_string(),
                            )
                        }
                        _ => (
                            "HTTP/1.1 500 Internal Server Error",
                            r#"{"error":"server_error"}"#.to_string(),
                        ),
                    }
                } else if first_line.starts_with("GET /userinfo ") {
                    let auth_hdr = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("authorization") {
                                Some(v.trim().to_string())
                            } else {
                                None
                            }
                        })
                        .unwrap_or_default();
                    if auth_hdr == "Bearer tok-reviewer-xyz" {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "sub": "iam-user-77",
                                "name": "李审图",
                                "job_title": "电气专业总工",
                                "groups": ["cad-reviewers"]
                            })
                            .to_string(),
                        )
                    } else if auth_hdr == "Bearer tok-nocaps-xyz" {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "sub": "iam-unmapped",
                                "groups": ["guest-none"]
                            })
                            .to_string(),
                        )
                    } else if auth_hdr == "Bearer tok-missing-sub-xyz" {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "name": "MissingSub",
                                "groups": ["cad-reviewers"]
                            })
                            .to_string(),
                        )
                    } else {
                        (
                            "HTTP/1.1 401 Unauthorized",
                            r#"{"error":"invalid_token"}"#.to_string(),
                        )
                    }
                } else {
                    ("HTTP/1.1 404 Not Found", "{}".to_string())
                };

                let reply = format!(
                    "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_json}",
                    resp_json.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            });
        }
    });

    let data_dir = TempDir::new().unwrap();
    let secret = b"sso-oidc-integration-secret-32-b!".to_vec();
    let now_clock = Arc::new(AtomicU64::new(1_800_000_000));
    let clock_clone = Arc::clone(&now_clock);

    let sso_cfg = SsoConfig::from_env_map(|k| match k {
        "XCAD_SSO_AUTH_URL" => Some(format!("http://{iam_addr}/authorize")),
        "XCAD_SSO_TOKEN_URL" => Some(format!("http://{iam_addr}/token")),
        "XCAD_SSO_USERINFO_URL" => Some(format!("http://{iam_addr}/userinfo")),
        "XCAD_SSO_CLIENT_ID" => Some("xcad-enterprise-web".to_string()),
        "XCAD_SSO_CLIENT_SECRET" => Some("iam-client-secret-99".to_string()),
        "XCAD_SSO_ROLE_LABEL_CLAIM" => Some("job_title".to_string()),
        "XCAD_SSO_CAPABILITY_MAP" => Some(
            "cad-admins=*;cad-reviewers=drawing:read,annotation:create,annotation:reply"
                .to_string(),
        ),
        "XCAD_SSO_DEFAULT_CAPABILITIES" => Some(String::new()),
        _ => None,
    })
    .unwrap();

    let mut cfg = ServerConfig::new(data_dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    cfg.sso = sso_cfg;
    let state = AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default()))
        .unwrap()
        .with_clock(Arc::new(move || clock_clone.load(Ordering::SeqCst)));
    let app = build_app_router_with_state(state);

    // --- SSO-OIDC-03 (Part A): Open Redirect defense on /api/v1/auth/sso/login ---
    for evil_return in [
        "https://evil.example/steal",
        "//evil.example/steal",
        "/\\evil.example/steal",
        "javascript:alert(1)",
        "/ok%0d%0aX-Injected:1",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/auth/sso/login?return_to={evil_return}"))
                    .header(header::HOST, "127.0.0.1:8090")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "evil return_to '{evil_return}' must return 400"
        );
    }

    // --- SSO-OIDC-01: Full Login -> PKCE -> Token/UserInfo -> v2. Token -> /api/v1/session ---
    let login_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/sso/login?return_to=%2F%3FdocId%3Ddoc_42")
                .header(header::HOST, "cad.corp.local:8090")
                .header("X-Forwarded-Proto", "https")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::FOUND);
    let set_cookie = login_resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("xcad_sso_nonce cookie set")
        .to_string();
    assert!(set_cookie.starts_with("xcad_sso_nonce="));
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));
    assert!(set_cookie.contains("Path=/api/v1/auth/sso"));
    assert!(set_cookie.contains("Secure"));
    let cookie_kv = set_cookie.split(';').next().unwrap().to_string();

    let authorize_loc = login_resp
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("authorize Location header")
        .to_string();
    assert!(authorize_loc.starts_with(&format!("http://{iam_addr}/authorize?")));
    let auth_params = parse_query_params_test(authorize_loc.split_once('?').unwrap().1);
    assert_eq!(
        auth_params.get("response_type").map(String::as_str),
        Some("code")
    );
    assert_eq!(
        auth_params.get("client_id").map(String::as_str),
        Some("xcad-enterprise-web")
    );
    assert_eq!(
        auth_params.get("redirect_uri").map(String::as_str),
        Some("https://cad.corp.local:8090/api/v1/auth/sso/callback")
    );
    assert_eq!(
        auth_params.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    let state_param = auth_params.get("state").expect("state param").clone();
    let challenge_param = auth_params
        .get("code_challenge")
        .expect("code_challenge param")
        .clone();

    // --- SSO-OIDC-03 (Part B): CSRF cookie missing / wrong, tampered state, expired state, IAM error ---
    // Missing cookie -> 401
    let no_cookie_cb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?code=good_code_reviewer&state={state_param}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_cookie_cb.status(), StatusCode::UNAUTHORIZED);

    // Wrong cookie -> 401
    let bad_cookie_cb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?code=good_code_reviewer&state={state_param}"
                ))
                .header(header::COOKIE, "xcad_sso_nonce=forged_nonce_value")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_cookie_cb.status(), StatusCode::UNAUTHORIZED);

    // Tampered state HMAC -> 401
    let tampered_state = format!("{state_param}x");
    let tampered_cb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?code=good_code_reviewer&state={tampered_state}"
                ))
                .header(header::COOKIE, &cookie_kv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tampered_cb.status(), StatusCode::UNAUTHORIZED);

    // IAM error=... without state/cookie -> 302 /#sso_error=iam_denied
    let denied_cb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/sso/callback?error=access_denied")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied_cb.status(), StatusCode::FOUND);
    assert_eq!(
        denied_cb
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some("/#sso_error=iam_denied")
    );

    // IAM error=... WITH verified state + matching cookie preserves return_to (`/?docId=doc_42#sso_error=iam_denied`)
    let denied_with_state_cb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?error=access_denied&state={state_param}"
                ))
                .header(header::COOKIE, &cookie_kv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied_with_state_cb.status(), StatusCode::FOUND);
    assert_eq!(
        denied_with_state_cb
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some("/?docId=doc_42#sso_error=iam_denied")
    );

    // Upstream token exchange failure AND invalid id_token / sub mismatch -> 302 <return_to>#sso_error=exchange_failed
    for bad_code in [
        "trigger_500",
        "bad_id_token_malformed",
        "bad_id_token_aud",
        "bad_id_token_exp",
        "bad_id_token_nbf",
        "bad_sub_mismatch",
        "bad_id_token_missing_sub",
        "bad_userinfo_missing_sub",
    ] {
        let fail_exchange_cb = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/auth/sso/callback?code={bad_code}&state={state_param}"
                    ))
                    .header(header::COOKIE, &cookie_kv)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            fail_exchange_cb.status(),
            StatusCode::FOUND,
            "bad_code={bad_code} must redirect with exchange_failed"
        );
        assert_eq!(
            fail_exchange_cb
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("/?docId=doc_42#sso_error=exchange_failed"),
            "bad_code={bad_code} must redirect to exchange_failed"
        );
    }

    // Empty resulting capabilities -> 403 Forbidden JSON
    let no_caps_cb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?code=good_code_no_caps&state={state_param}"
                ))
                .header(header::COOKIE, &cookie_kv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_caps_cb.status(), StatusCode::FORBIDDEN);

    // Valid callback -> 302 /?docId=doc_42#xcad_token=v2.... + clears cookie!
    let ok_cb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?code=good_code_reviewer&state={state_param}"
                ))
                .header(header::COOKIE, &cookie_kv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_cb.status(), StatusCode::FOUND);
    let clear_cookie = ok_cb
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(clear_cookie.contains("Max-Age=0"));
    let final_loc = ok_cb
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("final redirect Location");
    let v2_token = final_loc
        .strip_prefix("/?docId=doc_42#xcad_token=")
        .expect("redirect must preserve return_to and append #xcad_token=");
    assert!(v2_token.starts_with("v2."));

    // Verify PKCE S256 verifier sent to Mock IAM matches code_challenge from /login AND never leaked into front-channel state!
    let token_req_body = recorded_token_body.lock().unwrap().clone();
    let token_form = parse_query_params_test(&token_req_body);
    let verifier = token_form
        .get("code_verifier")
        .expect("code_verifier sent to token endpoint");
    let expected_challenge = base64url_encode_test(&Sha256::digest(verifier.as_bytes()));
    assert_eq!(expected_challenge, challenge_param);
    assert!(
        !state_param.contains(verifier),
        "PKCE code_verifier must never appear in front-channel state"
    );
    let state_payload_b64 = state_param.split('.').next().unwrap();
    assert!(
        !state_payload_b64.contains(&base64url_encode_test(b"code_verifier")),
        "state payload must not serialize code_verifier"
    );
    // Default token auth method is `client_secret_basic`: Basic Authorization header sent, client_secret omitted from form body!
    assert!(
        !token_form.contains_key("client_secret"),
        "default client_secret_basic must omit client_secret from POST form body"
    );
    let token_auth_hdr = recorded_token_auth.lock().unwrap().clone();
    assert!(
        token_auth_hdr
            .as_deref()
            .is_some_and(|h| h.starts_with("Basic ")),
        "default client_secret_basic must send Authorization: Basic header, got {token_auth_hdr:?}"
    );

    // Verify the minted v2. token authenticates GET /api/v1/session cleanly!
    let session_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/session")
                .header(header::AUTHORIZATION, format!("Bearer {v2_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(session_resp.status(), StatusCode::OK);
    let session_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(session_resp.into_body(), 16 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(session_json["authMode"], "bearer");
    assert_eq!(session_json["user"]["sub"], "iam-user-77");
    assert_eq!(session_json["user"]["displayName"], "李审图");
    assert_eq!(session_json["user"]["roleLabel"], "电气专业总工");
    assert_eq!(
        session_json["user"]["capabilities"],
        serde_json::json!(["drawing:read", "annotation:create", "annotation:reply"])
    );

    // Expired state (clock + 601s) -> 401 Unauthorized!
    now_clock.fetch_add(601, Ordering::SeqCst);
    let expired_cb = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?code=good_code_reviewer&state={state_param}"
                ))
                .header(header::COOKIE, &cookie_kv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(expired_cb.status(), StatusCode::UNAUTHORIZED);

    iam_task.abort();
}

#[tokio::test]
async fn sso_oidc_client_state_binding_token_auth_methods_and_chunked_iam_responses() {
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use xcad_server::{
        auth::AuthMode,
        sso::{SsoConfig, SsoMode, SsoTokenAuthMethod},
    };

    // 1. Validate XCAD_SSO_TOKEN_AUTH_METHOD parsing.
    let err = SsoConfig::from_env_map(|k| match k {
        "XCAD_SSO_AUTH_URL" => Some("http://127.0.0.1:9000/auth".to_string()),
        "XCAD_SSO_TOKEN_URL" => Some("http://127.0.0.1:9000/token".to_string()),
        "XCAD_SSO_CLIENT_ID" => Some("c1".to_string()),
        "XCAD_SSO_TOKEN_AUTH_METHOD" => Some("invalid_method".to_string()),
        _ => None,
    });
    assert!(err.is_err());

    let post_cfg = SsoConfig::from_env_map(|k| match k {
        "XCAD_SSO_AUTH_URL" => Some("http://127.0.0.1:9000/auth".to_string()),
        "XCAD_SSO_TOKEN_URL" => Some("http://127.0.0.1:9000/token".to_string()),
        "XCAD_SSO_CLIENT_ID" => Some("c1".to_string()),
        "XCAD_SSO_TOKEN_AUTH_METHOD" => Some("client_secret_post".to_string()),
        _ => None,
    })
    .unwrap();
    match post_cfg.mode {
        SsoMode::Oidc(o) => assert_eq!(o.token_auth_method, SsoTokenAuthMethod::ClientSecretPost),
        other => panic!("expected OIDC mode, got {other:?}"),
    }

    // 2. Ephemeral Mock IAM returning Transfer-Encoding: chunked JSON responses & recording token auth headers/body.
    let iam_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let iam_addr = iam_listener.local_addr().unwrap();
    let last_req = Arc::new(Mutex::new((Option::<String>::None, String::new())));
    let last_req_srv = Arc::clone(&last_req);

    let iam_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = iam_listener.accept().await else {
                break;
            };
            let rec = Arc::clone(&last_req_srv);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut target_len: Option<usize> = None;
                loop {
                    let Ok(n) = sock.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if target_len.is_none() {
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
                            target_len = Some(pos + 4 + cl);
                        }
                    }
                    if target_len.is_some_and(|tot| raw.len() >= tot) {
                        break;
                    }
                }
                let head_end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(0);
                let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
                let body =
                    String::from_utf8_lossy(&raw[(head_end + 4).min(raw.len())..]).to_string();
                let auth_hdr = head.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    if k.trim().eq_ignore_ascii_case("authorization") {
                        Some(v.trim().to_string())
                    } else {
                        None
                    }
                });
                *rec.lock().unwrap() = (auth_hdr, body);

                let exp = xcad_server::auth::now_unix_secs() + 3600;
                let id_token = make_unsigned_jwt_test(&serde_json::json!({
                    "sub": "u-chunked",
                    "name": "Chunked User",
                    "aud": "xcad-post-client",
                    "exp": exp
                }));
                let payload = serde_json::json!({
                    "access_token": "tok-chunked",
                    "token_type": "Bearer",
                    "id_token": id_token
                })
                .to_string();
                let chunked = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                    payload.len(),
                    payload
                );
                let _ = sock.write_all(chunked.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });

    // Test (a): client_secret_post + client_state -> oidc_state roundtrip + invalid client_state 400.
    let data_dir = TempDir::new().unwrap();
    let secret = b"sso-oidc-client-state-secret-32b!".to_vec();
    let sso_post = SsoConfig::from_env_map(|k| match k {
        "XCAD_SSO_AUTH_URL" => Some(format!("http://{iam_addr}/authorize")),
        "XCAD_SSO_TOKEN_URL" => Some(format!("http://{iam_addr}/token")),
        "XCAD_SSO_CLIENT_ID" => Some("xcad-post-client".to_string()),
        "XCAD_SSO_CLIENT_SECRET" => Some("post-secret-123".to_string()),
        "XCAD_SSO_TOKEN_AUTH_METHOD" => Some("client_secret_post".to_string()),
        _ => None,
    })
    .unwrap();
    let mut cfg = ServerConfig::new(data_dir.path());
    cfg.auth_mode = AuthMode::Bearer {
        secret: secret.clone(),
    };
    cfg.sso = sso_post;
    let app = build_app_router_with_config(cfg).unwrap();

    // Invalid client_state -> 400 Bad Request.
    for bad_cs in ["bad/slash", "bad%20space", &"a".repeat(129)] {
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/auth/sso/login?return_to=%2F&client_state={bad_cs}"
                    ))
                    .header(header::HOST, "127.0.0.1:8090")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST, "{bad_cs}");
    }

    // Valid client_state -> returned as &oidc_state=<cs> in callback fragment!
    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(
                    "/api/v1/auth/sso/login?return_to=%2F%3FdocId%3Ddoc_9&client_state=tx_01.ab-CD",
                )
                .header(header::HOST, "127.0.0.1:8090")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::FOUND);
    let cookie_kv = login
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let auth_loc = login
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let st = parse_query_params_test(auth_loc.split_once('?').unwrap().1)
        .remove("state")
        .unwrap();

    let cb = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/auth/sso/callback?code=c_ok&state={st}"))
                .header(header::COOKIE, &cookie_kv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb.status(), StatusCode::FOUND);
    let cb_loc = cb
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        cb_loc.starts_with("/?docId=doc_9#xcad_token=v2.")
            && cb_loc.ends_with("&oidc_state=tx_01.ab-CD"),
        "expected &oidc_state=tx_01.ab-CD in fragment, got: {cb_loc}"
    );
    let (auth_hdr, form_body) = last_req.lock().unwrap().clone();
    assert!(
        auth_hdr.is_none(),
        "client_secret_post must not send Authorization: Basic header"
    );
    assert_eq!(
        parse_query_params_test(&form_body)
            .get("client_secret")
            .map(String::as_str),
        Some("post-secret-123")
    );

    // Test (b): Public PKCE (no client_secret) sends neither Basic header nor client_secret.
    let sso_pub = SsoConfig::from_env_map(|k| match k {
        "XCAD_SSO_AUTH_URL" => Some(format!("http://{iam_addr}/authorize")),
        "XCAD_SSO_TOKEN_URL" => Some(format!("http://{iam_addr}/token")),
        "XCAD_SSO_CLIENT_ID" => Some("xcad-post-client".to_string()),
        _ => None,
    })
    .unwrap();
    let mut cfg_pub = ServerConfig::new(data_dir.path());
    cfg_pub.auth_mode = AuthMode::Bearer { secret };
    cfg_pub.sso = sso_pub;
    let app_pub = build_app_router_with_config(cfg_pub).unwrap();
    let login_pub = app_pub
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/sso/login?return_to=%2F")
                .header(header::HOST, "127.0.0.1:8090")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie_pub = login_pub
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let st_pub = parse_query_params_test(
        login_pub
            .headers()
            .get(header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap()
            .split_once('?')
            .unwrap()
            .1,
    )
    .remove("state")
    .unwrap();
    let cb_pub = app_pub
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/sso/callback?code=c_pub&state={st_pub}"
                ))
                .header(header::COOKIE, &cookie_pub)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb_pub.status(), StatusCode::FOUND);
    let cb_pub_loc = cb_pub
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        cb_pub_loc.starts_with("/#xcad_token=v2.") && !cb_pub_loc.contains("oidc_state="),
        "omitted client_state must not append oidc_state, got: {cb_pub_loc}"
    );
    let (pub_auth_hdr, pub_form_body) = last_req.lock().unwrap().clone();
    assert!(pub_auth_hdr.is_none());
    assert!(!parse_query_params_test(&pub_form_body).contains_key("client_secret"));

    iam_task.abort();
}
