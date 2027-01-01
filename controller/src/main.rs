use brume_controller::{
    api,
    collector::{Collector, Internet, Mode, Scenario},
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
    #[error(
        "Expected BNC_MODE=mock, internet, manage-local, openwrt or lab (requires feature lab)"
    )]
    Mode,
    #[error("Internet mode (examples/internet.json, system CA): {0}")]
    Internet(&'static str),
    #[error("BNC_LISTEN must be 127.0.0.1:<port>")]
    Bind,
    #[error("Server error: {0}")]
    Io(#[from] std::io::Error),
    #[error(
        "Invalid BNC_SCENARIO: use demo, quic_only, network_only, revision_change, retention or multi_service"
    )]
    Scenario,
    #[error("Collector: {0}")]
    Model(#[from] ModelError),
    #[error("Collector task failed: {0}")]
    Task(#[from] tokio::task::JoinError),
    #[error("Collector stopped unexpectedly")]
    Stopped,
}

fn listen_address(mode: &str, address: &str) -> Result<SocketAddrV4, StartupError> {
    if !matches!(mode, "mock" | "openwrt" | "internet" | "manage-local")
        && !(cfg!(feature = "lab") && mode == "lab")
        && !(cfg!(all(feature = "probe-live", target_os = "linux")) && mode == "probe-live")
    {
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
    if env::args_os().nth(1).as_deref() == Some("--m3c-recover".as_ref()) {
        if brume_controller::management::recover().is_err() {
            std::process::exit(1);
        }
        return;
    }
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
    let (app, collector) = match mode.to_str() {
        #[cfg(all(feature = "probe-live", target_os = "linux"))]
        Some("probe-live") => {
            brume_controller::probe::live::serve(listener, addr, shutdown_signal()).await?;
            return Ok(());
        }
        Some("manage-local") => {
            let routes =
                tokio::task::spawn_blocking(move || brume_controller::management::start(addr))
                    .await??;
            tracing::info!("Local stand http://{addr} · read token privately: cat local/m3c/token");
            axum::serve(listener, api::manage(routes))
                .with_graceful_shutdown(shutdown_signal())
                .await?;
            return Ok(());
        }
        Some("internet") => {
            let sites = Internet::load().await.map_err(StartupError::Internet)?;
            (api::internet(sites.subscribe()), Worker::Sites(sites))
        }
        Some("mock") => {
            let name = env::var_os("BNC_SCENARIO").unwrap_or_else(|| "demo".into());
            monitor(Collector::new(
                Scenario::try_from(name.to_string_lossy().as_ref())
                    .map_err(|_| StartupError::Scenario)?,
            )?)
        }
        Some("openwrt") => {
            let device = Collector::live(Mode::Openwrt).await?;
            let sites = match env::var_os("BNC_SITES") {
                None => Ok(None),
                Some(path) => Internet::openwrt(path.into()).await.map(Some),
            };
            let feed = sites
                .as_ref()
                .map(|s| s.as_ref().map(Internet::subscribe))
                .map_err(|e| *e);
            let app = api::openwrt(device.subscribe(), feed);
            match sites {
                Ok(Some(sites)) => (app, Worker::Combined(Box::new(device), sites)),
                _ => (app, Worker::Monitor(Box::new(device))),
            }
        }
        #[cfg(feature = "lab")]
        Some("lab") => monitor(Collector::live(Mode::Lab).await?),
        _ => return Err(StartupError::Mode),
    };
    tracing::info!(?mode, "Read-only controller at http://{addr}");
    let (started, draining) = oneshot::channel();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown_signal().await;
        let _ = started.send(());
    });
    supervise(collector, server.into_future(), draining).await
}

enum Worker {
    Combined(Box<Collector>, Internet),
    Monitor(Box<Collector>),
    Sites(Internet),
}

fn monitor(collector: Collector) -> (axum::Router, Worker) {
    (
        api::with_snapshots(collector.subscribe()),
        Worker::Monitor(Box::new(collector)),
    )
}

async fn supervise(
    collector: Worker,
    server: impl Future<Output = std::io::Result<()>>,
    draining: oneshot::Receiver<()>,
) -> Result<(), StartupError> {
    let (stop, shutdown) = oneshot::channel();
    let mut worker = tokio::spawn(async move {
        match collector {
            Worker::Combined(monitor, sites) => {
                let (cancel, stop_sites) = oneshot::channel();
                let device = async move {
                    let result = monitor.run(shutdown).await;
                    let _ = cancel.send(());
                    result
                };
                tokio::join!(device, sites.run(stop_sites)).0
            }
            Worker::Monitor(monitor) => monitor.run(shutdown).await,
            Worker::Sites(sites) => {
                sites.run(shutdown).await;
                Ok(())
            }
        }
    });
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
        let job = tokio::spawn(supervise(
            Worker::Monitor(Box::new(collector)),
            server,
            draining,
        ));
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
        supervise(Worker::Monitor(Box::new(collector)), server, draining)
            .await
            .unwrap();
        assert_eq!(begin.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test]
    async fn early_http_error_stops_worker_and_is_propagated() {
        let (_start, draining) = oneshot::channel();
        let collector = Collector::new(Scenario::Demo).unwrap();
        let mut snapshots = collector.subscribe();
        let result = supervise(
            Worker::Monitor(Box::new(collector)),
            async { Err(std::io::Error::other("test")) },
            draining,
        )
        .await;
        assert!(matches!(result, Err(StartupError::Io(_))));
        assert!(snapshots.changed().await.is_err());
    }

    #[test]
    fn every_mode_requires_exact_loopback() {
        let local = "127.0.0.1:8787";
        assert!(listen_address("mock", local).is_ok());
        assert!(listen_address("openwrt", local).is_ok());
        assert_eq!(listen_address("lab", local).is_ok(), cfg!(feature = "lab"));
        for mode in ["linux-lab", "", "MOCK"] {
            assert!(listen_address(mode, local).is_err());
        }
        for addr in [
            "0.0.0.0:8787",
            "localhost:8787",
            "[::]:8787",
            "127.0.0.2:8787",
            "127.0.0.1:0",
        ] {
            for mode in ["mock", "lab", "openwrt", "internet"] {
                assert!(listen_address(mode, addr).is_err());
            }
        }
    }
}
