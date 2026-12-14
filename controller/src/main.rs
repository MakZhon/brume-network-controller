use brume_controller::{
    api,
    collector::{Collector, Scenario},
    health::ModelError,
};
use std::{
    env,
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};
use thiserror::Error;
use tokio::{net::TcpListener, sync::oneshot, time};

const HTTP_DRAIN: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
enum StartupError {
    #[error("Only BNC_MODE=mock is enabled. linux-lab and openwrt are disabled.")]
    Mode,
    #[error("BNC_LISTEN must be 127.0.0.1:<port>")]
    Bind,
    #[error("Server error: {0}")]
    Io(#[from] std::io::Error),
    #[error(
        "Invalid BNC_SCENARIO: use demo, quic_only, network_only, revision_change, retention or multi_service"
    )]
    Scenario,
    #[error("Mock collector: {0}")]
    Model(#[from] ModelError),
    #[error("Mock collector task failed: {0}")]
    Task(#[from] tokio::task::JoinError),
    #[error("Mock collector stopped unexpectedly")]
    Stopped,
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
    let name = env::var_os("BNC_SCENARIO").unwrap_or_else(|| "demo".into());
    let scenario =
        Scenario::try_from(name.to_string_lossy().as_ref()).map_err(|_| StartupError::Scenario)?;
    let listener = TcpListener::bind(addr).await?;
    let collector = Collector::new(scenario)?;
    let app = api::with_snapshots(collector.subscribe());
    tracing::info!(?scenario, "MOCK read-only controller at http://{addr}");
    let (started, draining) = oneshot::channel();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown_signal().await;
        let _ = started.send(());
    });
    supervise(collector, server.into_future(), draining).await
}

async fn supervise(
    collector: Collector,
    server: impl Future<Output = std::io::Result<()>>,
    draining: oneshot::Receiver<()>,
) -> Result<(), StartupError> {
    let (stop, shutdown) = oneshot::channel();
    let mut worker = tokio::spawn(collector.run(shutdown));
    tokio::pin!(server);
    let result = tokio::select! {
        result = &mut server => Some(result),
        result = &mut worker => {
            result??;
            return Err(StartupError::Stopped);
        }
        _ = draining => None,
    };

    // A client may stop reading midway through a response. Stop sampling
    // immediately and allow a bounded drain before the binary exits.
    let _ = stop.send(());
    worker.await??;
    if let Some(result) = result {
        result?;
    } else {
        match time::timeout(HTTP_DRAIN, server).await {
            Ok(result) => result?,
            Err(_) => tracing::warn!("HTTP shutdown deadline reached, closing pending responses"),
        }
    }
    Ok(())
}

async fn shutdown_signal() {
    let interrupt = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!("Ctrl+C unavailable: {error}");
        }
    };
    #[cfg(unix)]
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(mut term) => {
            return tokio::select! {
                _ = term.recv() => (),
                _ = interrupt => (),
            };
        }
        Err(error) => tracing::warn!("SIGTERM unavailable: {error}"),
    }
    interrupt.await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn stalled_http_drain_does_not_keep_sampling_or_block_exit() {
        let collector = Collector::new(Scenario::Demo).unwrap();
        let mut snapshots = collector.subscribe();
        let (start, draining) = oneshot::channel();
        let server = async move {
            start.send(()).unwrap();
            std::future::pending().await
        };
        let begin = time::Instant::now();
        let job = tokio::spawn(supervise(collector, server, draining));
        assert!(snapshots.changed().await.is_err());
        assert!(!job.is_finished());
        job.await.unwrap().unwrap();
        assert_eq!(begin.elapsed(), HTTP_DRAIN);
    }

    #[tokio::test(start_paused = true)]
    async fn pending_response_can_finish_before_deadline() {
        let (start, draining) = oneshot::channel();
        let server = async move {
            start.send(()).unwrap();
            time::sleep(Duration::from_secs(1)).await;
            Ok(())
        };
        let begin = time::Instant::now();
        let collector = Collector::new(Scenario::Demo).unwrap();
        supervise(collector, server, draining).await.unwrap();
        assert_eq!(begin.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test]
    async fn early_http_error_stops_worker_and_is_propagated() {
        let (_start, draining) = oneshot::channel();
        let collector = Collector::new(Scenario::Demo).unwrap();
        let mut snapshots = collector.subscribe();
        let result = supervise(
            collector,
            async { Err(std::io::Error::other("test")) },
            draining,
        )
        .await;
        assert!(matches!(result, Err(StartupError::Io(_))));
        assert!(snapshots.changed().await.is_err());
    }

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
