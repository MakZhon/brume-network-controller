//! A single HTTP/1.1 exchange at a time; the test owns both ends.
use super::probe::{self, MEDIA_SIZE, Reading, Target};
use axum::{
    Json, Router,
    body::Body,
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use futures_util::stream;
use hyper::server::conn::http1;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use std::{convert::Infallible, future::pending, net::SocketAddr};
use tokio::{
    net::TcpListener,
    sync::oneshot,
    time::{Duration, sleep, timeout},
};

pub const BLOCK: usize = 8192;
pub const WATCHDOG: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Stub,
    Corrupt,
    Oversize,
    Short,
    Cut,
    Stall,
    NoHeaders,
    HeadersOnly,
    Slow,
    Unavailable,
    Redirect(SocketAddr),
}

fn media(mode: Mode) -> Body {
    let chunks = stream::unfold(0, move |offset| async move {
        if mode == Mode::HeadersOnly || (offset == BLOCK && matches!(mode, Mode::Stall | Mode::Cut))
        {
            // The test releases the connection, not a guessed sleep duration.
            pending::<()>().await;
        }
        let size = match mode {
            Mode::Short => BLOCK,
            Mode::Oversize => MEDIA_SIZE + 1,
            _ => MEDIA_SIZE,
        };
        if offset == size {
            return None;
        }
        if mode == Mode::Slow && offset > 0 {
            sleep(Duration::from_millis(50)).await;
        }
        let end = (offset + BLOCK).min(size);
        let mut data: Vec<_> = (offset..end).map(probe::reference).collect();
        if mode == Mode::Corrupt && end == MEDIA_SIZE {
            *data.last_mut().unwrap() ^= 1;
        }
        Some((Ok::<_, Infallible>(data), end))
    });
    Body::from_stream(chunks)
}

async fn reply(target: Target, mode: Mode) -> Response {
    match mode {
        Mode::NoHeaders => return pending().await,
        Mode::Stub if target == Target::Api => {
            return Json(serde_json::json!({"lab": false})).into_response();
        }
        Mode::Stub => return Html("<h1>placeholder</h1>").into_response(),
        Mode::Oversize if target == Target::Page => {
            return Html(format!("<h1>lab_loopback</h1>{}", " ".repeat(1024))).into_response();
        }
        Mode::Unavailable => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Mode::Redirect(addr) => {
            return Redirect::temporary(&format!("http://{addr}/trap")).into_response();
        }
        _ => {}
    }
    match target {
        Target::ControlA => "control-a".into_response(),
        Target::ControlB => "control-b".into_response(),
        Target::Page => Html("<html><h1>lab_loopback</h1></html>").into_response(),
        Target::Api => Json(serde_json::json!({"lab": true})).into_response(),
        Target::Media => media(mode).into_response(),
    }
}

pub async fn bind() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}

pub async fn serve(listener: &TcpListener, mode: Mode, release: oneshot::Receiver<()>) {
    let mut router = Router::new();
    for target in [
        Target::ControlA,
        Target::ControlB,
        Target::Page,
        Target::Api,
        Target::Media,
    ] {
        router = router.route(target.path(), get(move || reply(target, mode)));
    }
    let (mut socket, _) = listener.accept().await.unwrap();
    {
        let connection = http1::Builder::new()
            .keep_alive(false)
            .serve_connection(TokioIo::new(&mut socket), TowerToHyperService::new(router));
        tokio::select! {
            biased;
            signal = release => signal.expect("test must release the server"),
            result = connection => {
                result.expect("serve HTTP/1.1");
                assert!(!matches!(mode, Mode::Stall | Mode::Cut | Mode::NoHeaders | Mode::HeadersOnly));
                return;
            }
        }
    }
    if mode == Mode::Stall {
        // After timeout or explicit cancellation, the client end must be closed.
        assert_eq!(socket.peek(&mut [0]).await.unwrap(), 0);
    }
}

pub async fn get_reading(listener: &TcpListener, target: Target, mode: Mode) -> Reading {
    let bound = listener.local_addr().unwrap();
    let (first_tx, mut first_rx) = oneshot::channel();
    let read = probe::read(listener, bound, target, first_tx);
    let exchange = async {
        // An abrupt cut omits the HTTP chunk terminator. Wait until the first
        // data arrived before dropping the socket, even on a busy machine.
        if mode == Mode::Cut {
            tokio::join!(read, serve(listener, mode, first_rx)).0
        } else {
            let (release_tx, release_rx) = oneshot::channel();
            let client = async {
                let report = read.await;
                if mode == Mode::Stall {
                    first_rx.try_recv().expect("reader actually received data");
                }
                let _ = release_tx.send(());
                report
            };
            tokio::join!(client, serve(listener, mode, release_rx)).0
        }
    };
    let report = timeout(WATCHDOG, exchange)
        .await
        .expect("stuck test exchange")
        .expect("bound address");
    println!(
        "{mode:?} {:?}: {:?}, HTTP {:?}, {} bytes, {:?}, TTFB {:?} ms",
        report.target,
        report.result,
        report.measurement().http_code,
        report.bytes(),
        report.elapsed,
        report.measurement().ttfb_ms
    );
    report
}
