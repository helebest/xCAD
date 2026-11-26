use std::net::SocketAddr;
use tokio::net::TcpListener;
use xcad_server::build_app_router;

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
    let listener = TcpListener::bind(addr).await?;
    println!("xcad-server listening on http://{addr}");
    axum::serve(listener, build_app_router())
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}
