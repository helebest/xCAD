use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use xcad_server::{
    auth::{issue_bearer_token_v2, AuthMode, BearerV2Claims, Capability, CapabilitySet},
    build_app_router_with_state,
    converter::SandboxVectorizerConverter,
    AppState, ServerConfig,
};

struct TestWsClient {
    stream: TcpStream,
    read_buf: Vec<u8>,
}

enum WsFrame {
    Text(String),
    Close(Option<u16>),
}

impl TestWsClient {
    async fn connect(addr: SocketAddr, path: &str, auth_header: Option<&str>) -> Self {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let mut req = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {addr}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n"
        );
        if let Some(auth) = auth_header {
            req.push_str(&format!("Authorization: {auth}\r\n"));
        }
        req.push_str("\r\n");
        stream.write_all(req.as_bytes()).await.unwrap();

        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        let header_end = loop {
            let n = stream.read(&mut chunk).await.unwrap();
            assert!(n > 0, "EOF during WS upgrade handshake");
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let status_line = String::from_utf8_lossy(&buf[..header_end]);
        assert!(
            status_line.starts_with("HTTP/1.1 101"),
            "expected 101 Switching Protocols, got: {status_line}"
        );
        let remaining = buf.split_off(header_end);
        Self {
            stream,
            read_buf: remaining,
        }
    }

    async fn send_text(&mut self, text: &str) {
        self.send_masked_frame(0x1, text.as_bytes()).await;
    }

    async fn send_masked_frame(&mut self, opcode: u8, payload: &[u8]) {
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0F));
        if payload.len() < 126 {
            frame.push(0x80 | (payload.len() as u8));
        } else if payload.len() <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn ensure_bytes(&mut self, needed: usize) -> std::io::Result<()> {
        let mut tmp = [0u8; 4096];
        while self.read_buf.len() < needed {
            let n = self.stream.read(&mut tmp).await?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "ws closed",
                ));
            }
            self.read_buf.extend_from_slice(&tmp[..n]);
        }
        Ok(())
    }

    async fn recv_frame(&mut self) -> std::io::Result<WsFrame> {
        loop {
            self.ensure_bytes(2).await?;
            let opcode = self.read_buf[0] & 0x0F;
            let masked = (self.read_buf[1] & 0x80) != 0;
            let len7 = (self.read_buf[1] & 0x7F) as usize;
            let mut offset = 2usize;
            let payload_len = if len7 < 126 {
                len7
            } else if len7 == 126 {
                self.ensure_bytes(4).await?;
                offset = 4;
                u16::from_be_bytes([self.read_buf[2], self.read_buf[3]]) as usize
            } else {
                self.ensure_bytes(10).await?;
                offset = 10;
                u64::from_be_bytes(self.read_buf[2..10].try_into().unwrap()) as usize
            };
            let mask_len = if masked { 4 } else { 0 };
            self.ensure_bytes(offset + mask_len + payload_len).await?;
            let payload =
                self.read_buf[offset + mask_len..offset + mask_len + payload_len].to_vec();
            self.read_buf.drain(..offset + mask_len + payload_len);

            match opcode {
                0x1 => {
                    return Ok(WsFrame::Text(
                        String::from_utf8_lossy(&payload).into_owned(),
                    ))
                }
                0x8 => {
                    let code = if payload.len() >= 2 {
                        Some(u16::from_be_bytes([payload[0], payload[1]]))
                    } else {
                        None
                    };
                    return Ok(WsFrame::Close(code));
                }
                0x9 => {
                    // Ping -> reply Pong
                    self.send_masked_frame(0xA, &payload).await;
                }
                _ => {}
            }
        }
    }

    async fn recv_json(&mut self) -> Value {
        let frame = tokio::time::timeout(Duration::from_secs(3), self.recv_frame())
            .await
            .expect("timed out waiting for WS frame")
            .expect("WS closed unexpectedly");
        match frame {
            WsFrame::Text(s) => serde_json::from_str(&s).unwrap(),
            WsFrame::Close(code) => panic!("expected text frame, got Close({code:?})"),
        }
    }
}

struct TestServer {
    _dir: TempDir,
    addr: SocketAddr,
    state: AppState,
    clock: Arc<AtomicU64>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    server_task: Option<tokio::task::JoinHandle<()>>,
}

impl TestServer {
    async fn spawn(auth_mode: AuthMode, initial_unix_secs: u64) -> Self {
        let dir = TempDir::new().unwrap();
        let mut cfg = ServerConfig::new(dir.path());
        cfg.auth_mode = auth_mode;
        let clock = Arc::new(AtomicU64::new(initial_unix_secs));
        let clock_fn = Arc::clone(&clock);
        let state = AppState::from_config(cfg, Arc::new(SandboxVectorizerConverter::default()))
            .unwrap()
            .with_clock(Arc::new(move || clock_fn.load(Ordering::SeqCst)));
        let app = build_app_router_with_state(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });
        Self {
            _dir: dir,
            addr,
            state,
            clock,
            shutdown_tx: Some(shutdown_tx),
            server_task: Some(server_task),
        }
    }

    async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.server_task.take() {
            let _ = handle.await;
        }
        drop(self.state);
    }
}

#[tokio::test]
async fn ws_collab_bearer_hello_auth_doc_scope_64kib_cap_expiry_and_sub_15ms_broadcast() {
    let secret = b"xcad-ws-test-secret-32-bytes-ok!!".to_vec();
    let t0 = 1_750_000_000u64;
    let srv = TestServer::spawn(
        AuthMode::Bearer {
            secret: secret.clone(),
        },
        t0,
    )
    .await;
    let addr = srv.addr;

    // 0. Query-string token (?token= / ?access_token= / percent-encoded ?%74oken=) MUST close with 4401!
    for forbidden_path in [
        "/ws/v1/collab?token=secret-leak",
        "/ws/v1/collab?%74oken=secret-leak",
        "/ws/v1/collab?foo=1&access_token=secret-leak",
        "/ws/v1/collab?access%5Ftoken=secret-leak",
    ] {
        let mut qws = TestWsClient::connect(addr, forbidden_path, None).await;
        let close = tokio::time::timeout(Duration::from_secs(2), qws.recv_frame())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(close, WsFrame::Close(Some(4401))),
            "expected Close(4401) for {forbidden_path}"
        );
    }

    // 0b. Oversized docId (>128 bytes) in hello frame -> Close 4401!
    let mut long_room_ws = TestWsClient::connect(addr, "/ws/v1/collab", None).await;
    long_room_ws
        .send_text(
            &json!({
                "type": "hello",
                "docId": "d".repeat(200),
                "layoutName": "Model"
            })
            .to_string(),
        )
        .await;
    let long_close = tokio::time::timeout(Duration::from_secs(2), long_room_ws.recv_frame())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(long_close, WsFrame::Close(Some(4401))));

    // 1. Bad doc_scope in hello frame -> Close 4401!
    let scoped_a = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u1".to_string(),
            display_name: "Alice".to_string(),
            role_label: Some("校审工程师".to_string()),
            capabilities: CapabilitySet::ALL_WORKBENCH.to_vec(),
            watermark_enforced: false,
            doc_scope: Some("doc-A".to_string()),
        },
        t0 + 3600,
    )
    .unwrap();
    let mut bad_scope_ws = TestWsClient::connect(addr, "/ws/v1/collab", None).await;
    bad_scope_ws
        .send_text(
            &json!({
                "type": "hello",
                "token": scoped_a,
                "docId": "doc-B",
                "layoutName": "Model"
            })
            .to_string(),
        )
        .await;
    let close_frame = tokio::time::timeout(Duration::from_secs(2), bad_scope_ws.recv_frame())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(close_frame, WsFrame::Close(Some(4401))));

    // 2. Two valid clients join ("doc-A", "Model"):
    //    Client 1 authenticates via first-frame `hello.token`;
    //    Client 2 authenticates via HTTP `Authorization: Bearer ...` header!
    let tok2 = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "u2".to_string(),
            display_name: "Bob".to_string(),
            role_label: None,
            capabilities: vec![Capability::DrawingRead, Capability::AnnotationReply],
            watermark_enforced: false,
            doc_scope: Some("doc-A".to_string()),
        },
        t0 + 3600,
    )
    .unwrap();

    let mut c1 = TestWsClient::connect(addr, "/ws/v1/collab", None).await;
    c1.send_text(
        &json!({
            "type": "hello",
            "token": scoped_a,
            "docId": "doc-A",
            "layoutName": "Model"
        })
        .to_string(),
    )
    .await;
    let sync1 = c1.recv_json().await;
    assert_eq!(sync1["type"], "presence.sync");
    assert_eq!(sync1["users"].as_array().unwrap().len(), 1);

    let mut c2 =
        TestWsClient::connect(addr, "/ws/v1/collab", Some(&format!("Bearer {tok2}"))).await;
    c2.send_text(
        &json!({
            "type": "hello",
            "docId": "doc-A",
            "layoutName": "Model"
        })
        .to_string(),
    )
    .await;
    let sync2 = c2.recv_json().await;
    assert_eq!(sync2["type"], "presence.sync");
    assert_eq!(sync2["users"].as_array().unwrap().len(), 2);

    // c1 receives presence.join for Bob.
    let join_ev = c1.recv_json().await;
    assert_eq!(join_ev["type"], "presence.join");
    assert_eq!(join_ev["user"]["displayName"], "Bob");

    // 3. Measure cursor.move broadcast latency across 1 warmup + 5 timed samples (median < 15 ms!).
    c1.send_text(
        &json!({
            "type": "cursor.move",
            "x": 0.0,
            "y": 0.0,
            "viewportId": 0
        })
        .to_string(),
    )
    .await;
    let _ = c2.recv_json().await;

    let mut samples = Vec::with_capacity(5);
    for i in 0..5usize {
        let start = Instant::now();
        c1.send_text(
            &json!({
                "type": "cursor.move",
                "x": 123.5 + i as f64,
                "y": 456.25,
                "viewportId": 0
            })
            .to_string(),
        )
        .await;
        let cur_ev = c2.recv_json().await;
        let elapsed = start.elapsed();
        assert_eq!(cur_ev["type"], "cursor.move");
        assert_eq!(cur_ev["x"], 123.5 + i as f64);
        samples.push(elapsed);
    }
    samples.sort();
    let median = samples[samples.len() / 2];
    assert!(
        median < Duration::from_millis(15),
        "room broadcast median latency {median:?} (samples={samples:?}) exceeded 15ms budget"
    );

    // 3b. Outbound > 64 KiB broadcast MUST degrade cleanly to `resync_required` without dropping peers!
    srv.state.collab.broadcast_room_event(
        "doc-A",
        "Model",
        &json!({
            "type": "annotation.updated",
            "blob": "B".repeat(72 * 1024)
        }),
    );
    let degraded = c2.recv_json().await;
    assert_eq!(degraded["type"], "resync_required");
    assert_eq!(degraded["docId"], "doc-A");
    assert_eq!(degraded["layoutName"], "Model");
    let _ = c1.recv_json().await; // drain matching resync_required on c1

    // 4. Slow consumer Lagged -> unicast `resync_required`!
    // Pump 300 messages directly into room while c2 doesn't read (buffer capacity 256).
    for i in 0..300usize {
        srv.state.collab.broadcast_room_event(
            "doc-A",
            "Model",
            &json!({"type": "cursor.move", "seq": i}),
        );
    }
    let mut saw_resync = false;
    for _ in 0..310 {
        let msg = c2.recv_json().await;
        if msg["type"] == "resync_required" {
            saw_resync = true;
            break;
        }
    }
    assert!(saw_resync, "lagged consumer must receive resync_required");

    // 5. Oversized > 64 KiB client frame MUST be rejected/closed by max_message_size/max_frame_size!
    let huge_payload = "x".repeat(70 * 1024);
    c1.send_text(&huge_payload).await;
    let closed_huge = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match c1.recv_frame().await {
                Ok(WsFrame::Close(_)) | Err(_) => return true,
                Ok(WsFrame::Text(_)) => continue,
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(closed_huge, "oversized >64KiB frame must close connection");

    // 6. Passive subscriber token expiry -> Close 4401 WITHOUT client sending another frame!
    let short_tok = issue_bearer_token_v2(
        &secret,
        &BearerV2Claims {
            sub: "passive-u".to_string(),
            display_name: "Passive".to_string(),
            role_label: None,
            capabilities: vec![Capability::DrawingRead],
            watermark_enforced: false,
            doc_scope: None,
        },
        t0 + 60,
    )
    .unwrap();
    let mut c3 = TestWsClient::connect(addr, "/ws/v1/collab", None).await;
    c3.send_text(
        &json!({
            "type": "hello",
            "token": short_tok,
            "docId": "doc-A",
            "layoutName": "Model"
        })
        .to_string(),
    )
    .await;
    let _ = c3.recv_json().await; // presence.sync

    // Advance injectable server clock past exp (t0 + 60) and trigger clock tick notification!
    srv.clock.store(t0 + 61, Ordering::SeqCst);
    srv.state.collab.notify_clock_tick();

    let mut saw_4401 = false;
    for _ in 0..10 {
        match tokio::time::timeout(Duration::from_secs(2), c3.recv_frame()).await {
            Ok(Ok(WsFrame::Close(Some(4401)))) => {
                saw_4401 = true;
                break;
            }
            Ok(Ok(WsFrame::Text(_))) => continue,
            _ => break,
        }
    }
    assert!(saw_4401, "passive expired subscriber must close with 4401");

    // Drop remaining clients and confirm room ref-count cleans up to 0, then cleanly shut down server.
    drop(c1);
    drop(c2);
    drop(c3);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(srv.state.collab.active_room_count(), 0);
    srv.shutdown().await;
}
