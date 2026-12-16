//! A single exchange at a time; the test owns both ends.
use super::{
    attempt::{Attempt, Limits},
    driver,
    probe::{self, MEDIA_SIZE, Reading, Target, Transport},
    tls,
};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    http::{Request, StatusCode, Version, header::HOST},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use futures_util::stream;
use hyper::server::conn::{http1, http2};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use std::{
    convert::Infallible,
    future::pending,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpListener,
    sync::oneshot,
    time::{Duration, sleep, timeout},
};

pub const BLOCK: usize = 8192;
pub const WATCHDOG: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "Negative cases exercised in the integration target"
)]
pub enum Mode {
    Normal,
    Stub,
    Corrupt,
    Oversize,
    Short,
    Cut,
    ResetBeforeHeaders(h2::Reason),
    ResetStream,
    TcpReset,
    Stall,
    EmptyData,
    CloseAfterHello,
    NoHeaders,
    HeadersOnly,
    Http10,
    Slow,
    Unavailable,
    Redirect(SocketAddr),
}

fn media(mode: Mode) -> Body {
    let chunks = stream::unfold(0, move |offset| async move {
        if mode == Mode::EmptyData {
            sleep(Duration::from_millis(50)).await;
            return Some((Ok(Vec::new()), offset));
        }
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

pub async fn reply(target: Target, mode: Mode) -> Response {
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
    let mut response = match target {
        Target::ControlA => "control-a".into_response(),
        Target::ControlB => "control-b".into_response(),
        Target::Page => Html("<html><h1>lab_loopback</h1></html>").into_response(),
        Target::Api => Json(serde_json::json!({"lab": true})).into_response(),
        Target::Media => media(mode).into_response(),
    };
    if mode == Mode::Http10 {
        *response.version_mut() = Version::HTTP_10;
    }
    response
}

pub async fn bind() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}

pub fn check_get<B>(request: &Request<B>, host: &str, target: Target, version: Version) {
    assert_eq!(request.version(), version);
    assert_eq!(request.method(), "GET");
    let uri = request.uri();
    assert_eq!(uri.scheme_str(), Some("https"));
    assert_eq!(uri.authority().unwrap().as_str(), host);
    assert_eq!(uri.path_and_query().unwrap().as_str(), target.path());
}

// Control the exact point of failure. Hyper's service API doesn't expose
// the h2 handles needed to reset a stream before or after response headers.
async fn interrupt_h2(
    socket: impl AsyncRead + AsyncWrite + Unpin,
    host: &str,
    first: oneshot::Receiver<()>,
    mode: Mode,
    calls: &AtomicUsize,
) {
    let mut conn = h2::server::handshake(socket).await.unwrap();
    let (request, mut respond) = conn.accept().await.unwrap().unwrap();
    check_get(&request, host, Target::Media, Version::HTTP_2);
    calls.fetch_add(1, Ordering::Relaxed);
    if let Mode::ResetBeforeHeaders(reason) = mode {
        respond.send_reset(reason);
        // Keep driving the connection so the peer can observe the reset.
        assert!(
            !matches!(conn.accept().await, Some(Ok(_))),
            "unexpected retry"
        );
        return;
    }
    let mut body = respond
        .send_response(axum::http::Response::new(()), false)
        .unwrap();
    let block: Bytes = (0..BLOCK).map(probe::reference).collect();
    body.send_data(block, false).unwrap();
    tokio::select! {
        received = first => received.expect("client must observe DATA before reset"),
        _ = conn.accept() => panic!("connection ended or another stream arrived before reset"),
    }
    if mode == Mode::TcpReset {
        return; // drop the zero-linger socket; do not send an H2 frame
    }
    body.send_reset(h2::Reason::CANCEL);
    println!(
        "server: queued RST_STREAM(CANCEL) on {:?}",
        body.stream_id()
    );
    // Flush RST_STREAM and keep the TCP connection alive until the peer closes.
    assert!(
        !matches!(conn.accept().await, Some(Ok(_))),
        "unexpected second request"
    );
}

pub async fn serve(
    listener: &TcpListener,
    mode: Mode,
    transport: Transport<'_>,
    release: oneshot::Receiver<()>,
) -> usize {
    driver::run(async |exec| serve_scoped(listener, mode, transport, release, exec, None).await)
        .await
}

async fn serve_scoped(
    listener: &TcpListener,
    mode: Mode,
    transport: Transport<'_>,
    release: oneshot::Receiver<()>,
    exec: driver::Scoped,
    expected: Option<Target>,
) -> usize {
    let calls = Arc::new(AtomicUsize::new(0));
    let bound = listener.local_addr().unwrap();
    let http = transport.http();
    let host = match transport {
        Transport::Https(..) => unreachable!(),
        Transport::PlainTcp => bound.to_string(),
        Transport::TlsTcp(_) => format!("{}:{}", tls::NAME, bound.port()),
    };
    let mut router = Router::new();
    for target in [
        Target::ControlA,
        Target::ControlB,
        Target::Page,
        Target::Api,
        Target::Media,
    ] {
        let host = host.clone();
        let calls = calls.clone();
        router = router.route(
            target.path(),
            get(move |request: Request<Body>| {
                if let Some(expected) = expected {
                    assert_eq!(target, expected);
                }
                calls.fetch_add(1, Ordering::Relaxed);
                match http {
                    tls::Http::H1 => assert_eq!(request.headers()[HOST], host),
                    tls::Http::H2 => check_get(&request, &host, target, Version::HTTP_2),
                }
                reply(target, mode)
            }),
        );
    }
    let (mut socket, _) = listener.accept().await.unwrap();
    if mode == Mode::TcpReset {
        socket.set_zero_linger().unwrap();
    }
    match transport {
        Transport::Https(..) => unreachable!(),
        Transport::PlainTcp => {
            assert_ne!(mode, Mode::CloseAfterHello);
            serve_http(&mut socket, router, mode, release).await;
        }
        Transport::TlsTcp(_) if mode == Mode::CloseAfterHello => {
            tls::read_hello(&mut socket, http).await;
        }
        Transport::TlsTcp(lab) => {
            // A client rejecting the certificate can close during accept.
            if let Ok(mut stream) = lab.server.accept(&mut socket).await {
                let session = stream.get_ref().1;
                assert_eq!(session.server_name(), Some(tls::NAME));
                if let Some(alpn) = session.alpn_protocol() {
                    assert_eq!(alpn, http.alpn());
                    match http {
                        tls::Http::H1 => serve_http(&mut stream, router, mode, release).await,
                        tls::Http::H2
                            if matches!(
                                mode,
                                Mode::ResetBeforeHeaders(_) | Mode::ResetStream | Mode::TcpReset
                            ) =>
                        {
                            interrupt_h2(&mut stream, &host, release, mode, &calls).await;
                        }
                        tls::Http::H2 => {
                            let connection = http2::Builder::new(exec).serve_connection(
                                TokioIo::new(&mut stream),
                                TowerToHyperService::new(router),
                            );
                            tokio::select! {
                                biased;
                                signal = release => signal.expect("test must release the server"),
                                result = connection => result.expect("serve HTTP/2"),
                            }
                        }
                    }
                }
            }
        }
    }
    if mode == Mode::Stall {
        // After timeout or explicit cancellation, the client end must be closed.
        assert_eq!(socket.peek(&mut [0]).await.unwrap(), 0);
    }
    calls.load(Ordering::Relaxed)
}

async fn serve_http(
    socket: impl AsyncRead + AsyncWrite + Unpin,
    router: Router,
    mode: Mode,
    release: oneshot::Receiver<()>,
) {
    let connection = http1::Builder::new()
        .keep_alive(false)
        .serve_connection(TokioIo::new(socket), TowerToHyperService::new(router));
    tokio::select! {
        biased;
        signal = release => signal.expect("test must release the server"),
        result = connection => {
            result.expect("serve HTTP/1.1");
            assert!(!matches!(mode, Mode::Stall | Mode::Cut | Mode::NoHeaders | Mode::HeadersOnly));
        }
    }
}

pub async fn get_reading(listener: &TcpListener, target: Target, mode: Mode) -> Reading {
    via(listener, target, mode, Transport::PlainTcp).await
}

// Release the peer before waiting for scoped I/O tasks. Otherwise Hyper
// can see the client's socket close while the peer still serves the body.
async fn read_releasing_peer<T>(
    release: oneshot::Sender<()>,
    read: impl AsyncFnOnce(driver::Scoped) -> T,
) -> T {
    driver::run(async |scope| {
        let result = read(scope).await;
        let _ = release.send(());
        result
    })
    .await
}

#[tokio::test]
async fn release_reaches_peer_before_driver_cleanup_finishes() {
    use futures_util::FutureExt;
    let (release, mut stop) = oneshot::channel();
    let (hold, mut held) = oneshot::channel();
    // Keep a registration handle alive. Cleanup cannot finish until it drops.
    let mut op = std::pin::pin!(read_releasing_peer(release, async |scope| {
        hold.send(scope).unwrap();
    }));
    assert!(op.as_mut().now_or_never().is_none());
    let scope = held.try_recv().unwrap();
    stop.try_recv().expect("stop must precede driver cleanup");
    drop(scope);
    timeout(WATCHDOG, op).await.unwrap();
}

pub async fn via(
    listener: &TcpListener,
    target: Target,
    mode: Mode,
    transport: Transport<'_>,
) -> Reading {
    let bound = listener.local_addr().unwrap();
    let (first_tx, mut first_rx) = oneshot::channel();
    // Keep the large Hyper/TLS state machines out of the enclosing cycle's
    // stack frame, especially in unoptimized test builds. No task is spawned.
    let peer = |release| Box::pin(serve(listener, mode, transport, release));
    let exchange = async {
        // Interrupt only after the client observes the first nonempty DATA.
        if matches!(mode, Mode::Cut | Mode::ResetStream | Mode::TcpReset) {
            let read = Box::pin(probe::read(listener, bound, target, transport, first_tx));
            tokio::join!(read, peer(first_rx))
        } else {
            let (release_tx, release_rx) = oneshot::channel();
            let client = read_releasing_peer(release_tx, async |exec| {
                let report =
                    probe::read_scoped(listener, bound, target, transport, first_tx, exec).await;
                if mode == Mode::Stall {
                    first_rx.try_recv().expect("reader actually received data");
                }
                report
            });
            tokio::join!(Box::pin(client), peer(release_rx))
        }
    };
    let (report, calls) = timeout(WATCHDOG, exchange)
        .await
        .expect("stuck test exchange");
    let report = report.expect("bound address");
    #[cfg(test)]
    println!("{mode:?}: {report:?}, handler_calls={calls}");
    // Each fixture either stops before HTTP or reaches exactly one handler
    // (even NoHeaders, where waiting for the response times out).
    assert_eq!(calls, usize::from(report.progress.headers.is_some()));
    report
}

// The outer budget can expire even before accept. Keep both task scopes
// outside the race, including the peer's Hyper handlers.
pub(super) async fn h2_attempt(
    listener: &TcpListener,
    target: Target,
    mode: Mode,
    lab: &tls::Lab,
    limits: Limits,
) -> Attempt {
    assert_eq!(lab.http, tls::Http::H2);
    let transport = Transport::TlsTcp(lab);
    let bound = listener.local_addr().unwrap();
    let (prefix, received) = oneshot::channel();
    let (release, stop) = oneshot::channel();
    let reset_after_prefix = matches!(mode, Mode::ResetStream | Mode::TcpReset);
    let stop = if reset_after_prefix {
        assert_eq!(target, Target::Media);
        received
    } else {
        stop
    };
    let (abort, aborted) = oneshot::channel();
    let client = driver::run(async |exec| {
        let attempt = probe::read_limited(listener, bound, target, transport, prefix, exec, limits)
            .await
            .expect("owned address");
        // A cancelled reader can own the prefix signal instead of the reset
        // fixture. Stop that peer before it polls the closed prefix channel.
        // Keep normal completion strict and keep Stall's EOF check.
        if matches!(&attempt, Attempt::Interrupted { progress, .. }
            if progress.first.is_none() || reset_after_prefix)
        {
            let _ = abort.send(());
        } else {
            let _ = release.send(());
        }
        attempt
    });
    let peer = driver::run(async |exec| {
        tokio::select! {
            biased;
            Ok(()) = aborted => None,
            calls = serve_scoped(listener, mode, transport, stop, exec, Some(target)) => Some(calls),
        }
    });
    let (attempt, calls) = tokio::join!(Box::pin(client), Box::pin(peer));
    if let Some(calls) = calls {
        assert_eq!(
            calls,
            usize::from(
                attempt
                    .reading()
                    .is_none_or(|r| r.progress.headers.is_some())
            )
        );
    }
    attempt
}
