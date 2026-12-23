use std::net::SocketAddr;
use std::path::PathBuf;
use tokio::net::TcpListener;
use xcad_server::{
    auth::AuthMode, build_app_router_with_config, ServerConfig, DEFAULT_MAX_CONCURRENCY,
};

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let addr_str = std::env::var("XCAD_ADDR").unwrap_or_else(|_| String::from("127.0.0.1:8090"));
    let addr: SocketAddr = addr_str.parse()?;

    let data_dir = std::env::var("XCAD_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("./data"));
    let auth_mode = AuthMode::from_env().map_err(std::io::Error::other)?;
    let allow_insecure_open = std::env::var("XCAD_ALLOW_INSECURE_OPEN")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    if auth_mode == AuthMode::Open {
        if !addr.ip().is_loopback() && !allow_insecure_open {
            return Err(std::io::Error::other(format!(
                "refusing to start with XCAD_AUTH_MODE=open on non-loopback address {addr}; configure XCAD_AUTH_MODE=bearer + XCAD_AUTH_SECRET (>= 16 bytes), bind XCAD_ADDR to 127.0.0.1, or set XCAD_ALLOW_INSECURE_OPEN=1 (and XCAD_ALLOWED_HOSTS=<host:port,...> for LAN Host headers) to override"
            ))
            .into());
        }
        eprintln!(
            "WARNING: xcad-server starting with XCAD_AUTH_MODE=open on http://{addr} (local development only; system:admin is never granted in open mode, API CORS is restricted to configured allowlists, and Host validation allows loopback + XCAD_ALLOWED_HOSTS)"
        );
    }
    let max_concurrency = std::env::var("XCAD_MAX_CONCURRENCY")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENCY);

    let mut config = ServerConfig::new(data_dir);
    config.auth_mode = auth_mode;
    config.max_concurrent_conversions = max_concurrency;
    config.watermark_force = std::env::var("XCAD_WATERMARK_FORCE")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    config.embed_allowed_origins = std::env::var("XCAD_EMBED_ALLOWED_ORIGINS")
        .map(|raw| {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    config.cors_allowed_origins = std::env::var("XCAD_CORS_ALLOWED_ORIGINS")
        .map(|raw| {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    config.allowed_hosts = std::env::var("XCAD_ALLOWED_HOSTS")
        .map(|raw| {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    config.public_origin = std::env::var("XCAD_PUBLIC_ORIGIN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let explicit_static = std::env::var("XCAD_STATIC_DIR").ok();
    config.static_dir =
        xcad_server::static_host::resolve_static_dir(explicit_static.as_deref(), &cwd);
    config.sdk_umd_path = std::env::var("XCAD_SDK_UMD_PATH")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    config.ssrf_policy = xcad_server::ssrf::SsrfPolicy::from_env();

    let listener = TcpListener::bind(addr).await?;
    let bound_addr = listener.local_addr()?;
    config.listen_addr = Some(bound_addr);
    let app = build_app_router_with_config(config)?;
    println!("xcad-server listening on http://{bound_addr}");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}
