use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::net::TcpListener;
use xcad_server::{
    auth::AuthMode, build_app_router_with_config, run_local_healthcheck, ServerConfig,
    BUILD_GIT_SHA, DEFAULT_MAX_CONCURRENCY,
};

// Use MIT-licensed mimalloc on static musl x86_64/aarch64 builds for high-concurrency throughput,
// while automatically falling back to the standard allocator on other architectures (e.g. loongarch64).
#[cfg(all(
    target_env = "musl",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn parse_dotenv_line(raw_line: &str) -> Option<(&str, String)> {
    let trimmed = raw_line.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let body = trimmed
        .strip_prefix("export ")
        .map(str::trim_start)
        .unwrap_or(trimmed);
    let (raw_key, raw_val) = body.split_once('=')?;
    let key = raw_key.trim();
    if key.is_empty() || key.bytes().any(|b| b.is_ascii_whitespace() || b == 0) {
        return None;
    }
    let val_trimmed = raw_val.trim();
    let val = if let Some(inner) = val_trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
    {
        inner.to_string()
    } else if let Some(inner) = val_trimmed
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
    {
        inner.to_string()
    } else {
        // Strip inline `# comment` only when preceded by whitespace.
        let mut end = val_trimmed.len();
        let bytes = val_trimmed.as_bytes();
        for i in 1..bytes.len() {
            if bytes[i] == b'#' && bytes[i - 1].is_ascii_whitespace() {
                end = i;
                break;
            }
        }
        val_trimmed[..end].trim_end().to_string()
    };
    Some((key, val))
}

fn load_dotenv_file_if_present(path: &Path) {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return;
    };
    for line in contents.lines() {
        if let Some((key, val)) = parse_dotenv_line(line) {
            if std::env::var_os(key).is_none() {
                std::env::set_var(key, val);
            }
        }
    }
}

fn bootstrap_dotenv(cwd: &Path, exe_dir: Option<&Path>) {
    load_dotenv_file_if_present(&cwd.join(".env"));
    if let Some(ed) = exe_dir {
        if ed != cwd {
            load_dotenv_file_if_present(&ed.join(".env"));
        }
    }
}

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

async fn run_server(
    cwd: PathBuf,
    exe_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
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
    config.allow_insecure_open = allow_insecure_open;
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
    let explicit_static = std::env::var("XCAD_STATIC_DIR").ok();
    config.static_dir = xcad_server::static_host::resolve_static_dir_with_exe(
        explicit_static.as_deref(),
        &cwd,
        exe_dir.as_deref(),
    );
    config.sdk_umd_path = std::env::var("XCAD_SDK_UMD_PATH")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    config.ssrf_policy =
        xcad_server::ssrf::SsrfPolicy::from_env_strict().map_err(std::io::Error::other)?;
    config.sso = xcad_server::sso::SsoConfig::from_env().map_err(std::io::Error::other)?;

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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!(
            "xcad-server {} ({})",
            env!("CARGO_PKG_VERSION"),
            BUILD_GIT_SHA
        );
        return Ok(());
    }

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));

    // Load `.env` from `<cwd>/.env` or `<exe_dir>/.env` before Tokio runtime startup so
    // `std::env::set_var` executes strictly single-threaded and never overwrites explicit env vars.
    bootstrap_dotenv(&cwd, exe_dir.as_deref());

    if let Some(pos) = args
        .iter()
        .position(|a| a == "--healthcheck" || a.starts_with("--healthcheck="))
    {
        let explicit_url = args[pos]
            .strip_prefix("--healthcheck=")
            .map(str::to_string)
            .or_else(|| {
                args.get(pos + 1)
                    .filter(|next| next.starts_with("http://") || next.starts_with("HTTP://"))
                    .cloned()
            });
        let addr_env = std::env::var("XCAD_ADDR").ok();
        match run_local_healthcheck(
            addr_env.as_deref(),
            explicit_url.as_deref(),
            Duration::from_secs(5),
        ) {
            Ok(()) => return Ok(()),
            Err(err) => {
                eprintln!("xcad-server healthcheck failed: {err}");
                std::process::exit(1);
            }
        }
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(run_server(cwd, exe_dir))
}
