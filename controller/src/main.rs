use brume_controller::api;
use std::{
    env,
    net::{Ipv4Addr, SocketAddrV4},
};
use thiserror::Error;
use tokio::net::TcpListener;

#[derive(Debug, Error)]
enum StartupError {
    #[error("Only BNC_MODE=mock is enabled. linux-lab and openwrt are disabled.")]
    Mode,
    #[error("BNC_LISTEN must be 127.0.0.1:<port>")]
    Bind,
    #[error("Server error: {0}")]
    Io(#[from] std::io::Error),
}

fn listen_address(mode: &str, address: &str) -> Result<SocketAddrV4, StartupError> {
    if mode != "mock" {
        return Err(StartupError::Mode);
    }
    let addr: SocketAddrV4 = address.parse().map_err(|_| StartupError::Bind)?;
    if *addr.ip() != Ipv4Addr::LOCALHOST || addr.port() == 0 {
        return Err(StartupError::Bind);
    }
    Ok(addr)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    tracing_subscriber::fmt().with_target(false).init();
    if let Err(error) = serve().await {
        tracing::error!("{error}");
        std::process::exit(1);
    }
}

async fn serve() -> Result<(), StartupError> {
    let mode = env::var_os("BNC_MODE").unwrap_or_else(|| "mock".into());
    let address = env::var_os("BNC_LISTEN").unwrap_or_else(|| "127.0.0.1:8787".into());
    let addr = listen_address(&mode.to_string_lossy(), &address.to_string_lossy())?;
    let listener = TcpListener::bind(addr).await?;
    tracing::info!("MOCK read-only controller at http://{addr}");
    axum::serve(listener, api::router())
        .with_graceful_shutdown(async {
            if let Err(error) = tokio::signal::ctrl_c().await {
                tracing::error!("Shutdown signal unavailable: {error}");
            }
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mock_and_exact_loopback_are_allowed() {
        let local = "127.0.0.1:8787";
        assert!(listen_address("mock", local).is_ok());
        for mode in ["openwrt", "linux-lab", "", "MOCK"] {
            assert!(listen_address(mode, local).is_err());
        }
        for addr in [
            "0.0.0.0:8787",
            "localhost:8787",
            "[::]:8787",
            "127.0.0.2:8787",
            "127.0.0.1:0",
        ] {
            assert!(listen_address("mock", addr).is_err());
        }
    }
}
