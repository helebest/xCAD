use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xcad_server::ssrf::{post_json_webhook_with_resolver, SsrfPolicy};

/// Regression test for Docker Desktop / dual-stack `host.docker.internal` webhook delivery:
/// Inside Linux containers, `host.docker.internal` often resolves an IPv6 ULA (`fdc4:...::254`)
/// or IPv6 loopback (`::1`) address FIRST (`addrs[0]`) and an IPv4 address SECOND (`addrs[1]`),
/// while the Docker bridge network or host service only accepts IPv4 connections.
/// `post_json_webhook_with_resolver` must fall back across all SSRF-validated addresses instead
/// of failing immediately on `addrs[0]`.
#[tokio::test]
async fn dual_stack_host_docker_internal_webhook_falls_back_to_second_validated_ipv4_addr() {
    // Bind an IPv4-only webhook receiver on 127.0.0.1:0 so IPv6 [::1]:port is guaranteed closed.
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind IPv4 ephemeral webhook receiver");
    let port = listener.local_addr().expect("local_addr").port();

    let server_task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept webhook POST");
        let mut buf = vec![0u8; 4096];
        let n = socket.read(&mut buf).await.expect("read request");
        let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .expect("write 200 OK");
        req_text
    });

    let allowlist = format!("host.docker.internal:{port}");
    let policy = SsrfPolicy::from_env_values(Some("0"), Some(&allowlist));
    let notify_url = format!("http://host.docker.internal:{port}/biz-api/webhook/xcad");
    let payload = br#"{"jobId":"job-docker-1","status":"succeeded"}"#;

    let resolver = move |_host: String, resolved_port: u16| async move {
        Ok(vec![
            // First address: IPv6 loopback on the same port where NO IPv6 listener is bound.
            SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), resolved_port),
            // Second address: IPv4 loopback where our receiver IS listening.
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), resolved_port),
        ])
    };

    let status = post_json_webhook_with_resolver(&notify_url, payload, &policy, &resolver)
        .await
        .expect("webhook must fall back from unreachable IPv6 addrs[0] to reachable IPv4 addrs[1]");
    assert_eq!(status, 200);

    let received_req = server_task.await.expect("join webhook receiver");
    assert!(received_req.starts_with("POST /biz-api/webhook/xcad HTTP/1.1\r\n"));
    assert!(received_req
        .to_ascii_lowercase()
        .contains(&format!("host: host.docker.internal:{port}")));
}
