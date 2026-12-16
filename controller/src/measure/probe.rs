//! One bounded request to an explicitly selected address. No URL resolver or connection pool.
use super::{
    attempt::{Attempt, Limits},
    driver, tls,
};
use crate::health::{Failure, Measurement, Outcome, Protocol};
use axum::{
    body::{Body, Bytes},
    http::{Request, StatusCode, Version, header::HOST},
};
use futures_util::{Stream, StreamExt, future::Either, stream};
use http_body_util::BodyExt;
use hyper::client::conn::{http1, http2};
use hyper_util::rt::TokioIo;
use rustls::{
    AlertDescription, CertificateError, Error as TlsError, ProtocolVersion, pki_types::ServerName,
};
use std::{error::Error, net::SocketAddr};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::oneshot,
    time::{Duration, Instant, timeout_at},
};
#[cfg(any(test, feature = "lab"))]
use {std::net::Ipv4Addr, tokio::net::TcpListener};

pub const MEDIA_SIZE: usize = 256 * 1024;
const SMALL_LIMIT: usize = 1024;
pub const FIRST: Duration = Duration::from_millis(500);
pub const IDLE: Duration = Duration::from_millis(250);
const TOTAL: Duration = Duration::from_millis(900);
pub const HANDSHAKE: Duration = Duration::from_millis(750);
const TLS_TOTAL: Duration = Duration::from_millis(1300);

#[derive(Clone, Copy)]
pub enum Transport<'a> {
    #[cfg(any(test, feature = "lab"))]
    PlainTcp,
    Https(&'a str, &'a tokio_rustls::TlsConnector, tls::Http),
    #[cfg(any(test, feature = "lab"))]
    TlsTcp(&'a tls::Lab),
}

impl Transport<'_> {
    pub fn http(self) -> tls::Http {
        match self {
            #[cfg(any(test, feature = "lab"))]
            Self::PlainTcp => tls::Http::H1,
            Self::Https(_, _, http) => http,
            #[cfg(any(test, feature = "lab"))]
            Self::TlsTcp(lab) => lab.http,
        }
    }
}

// Offset-based so a repeated, missing or reordered block isn't a valid prefix.
pub fn reference(offset: usize) -> u8 {
    (offset ^ (offset >> 8) ^ (offset >> 16)) as u8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    ControlA,
    ControlB,
    #[cfg(any(test, feature = "lab"))]
    Page,
    #[cfg(any(test, feature = "lab"))]
    Api,
    Media,
}

impl Target {
    pub fn path(self) -> &'static str {
        match self {
            Self::ControlA => "/control/a",
            Self::ControlB => "/control/b",
            #[cfg(any(test, feature = "lab"))]
            Self::Page => "/page",
            #[cfg(any(test, feature = "lab"))]
            Self::Api => "/api",
            Self::Media => "/media",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Connect,
    ConnectTimeout,
    TlsTimeout,
    TlsInterrupted(std::io::ErrorKind),
    UntrustedCa,
    WrongName,
    Expired,
    Handshake,
    LocalQuicHandshake(u64),
    PeerQuicHandshake(u64),
    MissingAlpn,
    NoCommonAlpn,
    HttpVersion,
    Http,
    Status,
    FirstResponse,
    FirstBody,
    Idle,
    Deadline,
    StreamReset(h2::Reason),
    ResponseReset(h3::error::Code),
    RequestStopped(h3::error::Code),
    PeerApplicationClose(u64),
    PeerTransportClose(u64),
    BrokenBody,
    BrokenTrailers,
    AmbiguousH3End,
    InvalidLength,
    ShortBody,
    TooLarge,
    WrongContent,
}

// A peer can reset the stream while we await headers or read the body.
fn stream_problem(error: &(dyn Error + 'static), fallback: Problem) -> Problem {
    let mut cause = Some(error);
    while let Some(err) = cause {
        if let Some(h2) = err.downcast_ref::<h2::Error>()
            && h2.is_reset()
            && h2.is_remote()
            && let Some(reason) = h2.reason()
        {
            return Problem::StreamReset(reason);
        }
        cause = err.source();
    }
    fallback
}

pub(super) fn tls_problem(error: std::io::Error) -> Problem {
    use CertificateError::*;
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    match error.get_ref().and_then(|e| e.downcast_ref::<TlsError>()) {
        Some(TlsError::InvalidCertificate(UnknownIssuer)) => Problem::UntrustedCa,
        Some(TlsError::InvalidCertificate(NotValidForName | NotValidForNameContext { .. })) => {
            Problem::WrongName
        }
        Some(TlsError::InvalidCertificate(Expired | ExpiredContext { .. })) => Problem::Expired,
        Some(
            TlsError::AlertReceived(AlertDescription::NoApplicationProtocol)
            | TlsError::NoApplicationProtocol,
        ) => Problem::NoCommonAlpn,
        // Preserve concrete transport failures while TLS is in progress.
        // Never reinterpret a rustls rejection as a failed network probe.
        None if matches!(
            error.kind(),
            UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe
        ) =>
        {
            Problem::TlsInterrupted(error.kind())
        }
        _ => Problem::Handshake,
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Connect,
    Quic,
    Tls,
    HttpSetup,
    Headers,
    FirstBody,
    Body,
    Complete,
}

#[derive(Debug, Default)]
pub struct Progress {
    pub phase: Phase,
    pub requested: Version,
    tcp_connected: bool,
    pub tcp: Option<Duration>,
    pub quic: Option<Duration>,
    pub tls: Option<Duration>,
    pub headers: Option<Duration>,
    pub tls_version: Option<ProtocolVersion>,
    pub alpn: Option<String>,
    pub http_version: Option<Version>,
    pub code: Option<u16>,
    pub first: Option<Duration>,
    pub last_data: Option<Duration>,
    bytes: usize,
}

#[derive(Debug)]
pub struct Reading {
    pub target: Target,
    pub result: Result<(), Problem>,
    pub elapsed: Duration,
    pub progress: Progress,
}

impl Progress {
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn new(requested: Version) -> Self {
        Self {
            requested,
            ..Self::default()
        }
    }
}

impl Reading {
    pub fn bytes(&self) -> usize {
        self.progress.bytes()
    }

    // v1 has no distinct failures for HTTP status, framing or payload integrity.
    // Keep those distinctions in the test report, outside the public contract.
    pub fn measurement(&self) -> Option<Measurement> {
        let outcome = match self.result {
            Ok(()) => Outcome::Pass,
            // Local trust and protocol failures cannot vote against a service.
            Err(
                Problem::UntrustedCa
                | Problem::WrongName
                | Problem::Expired
                | Problem::Handshake
                | Problem::LocalQuicHandshake(_)
                | Problem::PeerQuicHandshake(_)
                | Problem::MissingAlpn
                | Problem::NoCommonAlpn
                | Problem::AmbiguousH3End
                | Problem::HttpVersion,
            ) => return None,
            Err(Problem::Idle) => Outcome::Fail(Failure::Stall),
            Err(
                Problem::ConnectTimeout
                | Problem::TlsTimeout
                | Problem::FirstResponse
                | Problem::FirstBody
                | Problem::Deadline,
            ) => Outcome::Fail(Failure::Timeout),
            Err(
                Problem::Connect
                | Problem::TlsInterrupted(_)
                | Problem::Http
                | Problem::Status
                | Problem::StreamReset(_)
                | Problem::ResponseReset(_)
                | Problem::RequestStopped(_)
                | Problem::PeerApplicationClose(_)
                | Problem::PeerTransportClose(_)
                | Problem::BrokenBody
                | Problem::BrokenTrailers
                | Problem::InvalidLength
                | Problem::ShortBody
                | Problem::TooLarge
                | Problem::WrongContent,
            ) => Outcome::Fail(Failure::Unspecified),
        };
        let millis = |d: Duration| u32::try_from(d.as_millis()).ok();
        Some(Measurement {
            outcome,
            observed_protocol: match self.progress.http_version {
                Some(Version::HTTP_2) => Some(Protocol::Http2),
                Some(Version::HTTP_3) => Some(Protocol::Http3),
                _ => self.progress.tcp_connected.then_some(Protocol::Tcp),
            },
            http_code: self.progress.code,
            ttfb_ms: self.progress.first.and_then(millis),
            duration_ms: millis(self.elapsed),
            media_bytes: (self.target == Target::Media).then_some(self.bytes() as u64),
        })
    }
}

#[derive(Clone, Copy)]
pub struct Budget {
    pub start: Instant,
    pub total_by: Instant,
    plain: bool,
}

impl Budget {
    fn new(_transport: Transport<'_>) -> Self {
        #[cfg(any(test, feature = "lab"))]
        let plain = matches!(_transport, Transport::PlainTcp);
        #[cfg(not(any(test, feature = "lab")))]
        let plain = false;
        Self {
            plain,
            ..Self::phased(if plain { TOTAL } else { TLS_TOTAL })
        }
    }

    pub fn phased(total: Duration) -> Self {
        let start = Instant::now();
        Self {
            start,
            total_by: start + total,
            plain: false,
        }
    }

    fn first_by(self, phase_start: Instant) -> Instant {
        // M2D.1 shares FIRST from connect through first body data. TLS gets a
        // separate FIRST for headers and for data, both capped by total_by.
        if self.plain {
            self.start + FIRST
        } else {
            phase_start + FIRST
        }
    }

    pub async fn before<T>(
        self,
        by: Instant,
        expired: Problem,
        operation: impl Future<Output = T>,
    ) -> Result<T, Problem> {
        let (by, expired) = if self.total_by <= by {
            (self.total_by, Problem::Deadline)
        } else {
            (by, expired)
        };
        if Instant::now() >= by {
            return Err(expired);
        }
        // R1: a ready future can win even when the timer is already ready.
        let value = timeout_at(by, operation).await.map_err(|_| expired)?;
        (Instant::now() < by).then_some(value).ok_or(expired)
    }

    pub fn finish(
        self,
        target: Target,
        mut progress: Progress,
        result: Result<(), Problem>,
    ) -> Reading {
        let elapsed = self.start.elapsed();
        // Include final validation in the total budget. Keep earlier failures.
        let result = match result {
            Ok(()) if elapsed >= self.total_by - self.start => Err(Problem::Deadline),
            Ok(()) => {
                progress.phase = Phase::Complete;
                Ok(())
            }
            other => other,
        };
        Reading {
            target,
            result,
            elapsed,
            progress,
        }
    }
}

// Borrow the listener until the request ends. Only its actual bound port is valid.
#[cfg(any(test, feature = "lab"))]
pub async fn read(
    listener: &TcpListener,
    requested: SocketAddr,
    target: Target,
    transport: Transport<'_>,
    first_block: oneshot::Sender<()>,
) -> Option<Reading> {
    driver::run(async |exec| {
        read_scoped(listener, requested, target, transport, first_block, exec).await
    })
    .await
}

#[cfg(any(test, feature = "lab"))]
pub async fn read_scoped(
    listener: &TcpListener,
    requested: SocketAddr,
    target: Target,
    transport: Transport<'_>,
    first_block: oneshot::Sender<()>,
    exec: driver::Scoped,
) -> Option<Reading> {
    match read_limited(
        listener,
        requested,
        target,
        transport,
        first_block,
        exec,
        Limits::default(),
    )
    .await?
    {
        Attempt::Finished(reading) => Some(reading),
        Attempt::Interrupted { .. } => unreachable!("no external limit"),
    }
}

#[cfg(any(test, feature = "lab"))]
pub(super) async fn read_limited(
    listener: &TcpListener,
    requested: SocketAddr,
    target: Target,
    transport: Transport<'_>,
    first_block: oneshot::Sender<()>,
    exec: driver::Scoped,
    limits: Limits,
) -> Option<Attempt> {
    let bound = listener.local_addr().unwrap();
    if requested != bound || bound.ip() != Ipv4Addr::LOCALHOST {
        return None;
    }
    let transport = match transport {
        Transport::TlsTcp(lab) => Transport::Https(tls::NAME, &lab.client, lab.http),
        plain => plain,
    };
    Some(request(bound, target, transport, first_block, exec, limits).await)
}

pub(super) async fn request(
    bound: SocketAddr,
    target: Target,
    transport: Transport<'_>,
    first_block: oneshot::Sender<()>,
    exec: driver::Scoped,
    limits: Limits,
) -> Attempt {
    let budget = Budget::new(transport);
    limits
        .observe(
            budget,
            target,
            transport.http().version(),
            first_block,
            async |progress, signal| {
                exchange(bound, target, transport, budget, progress, signal, exec).await
            },
        )
        .await
}

async fn exchange(
    bound: SocketAddr,
    target: Target,
    transport: Transport<'_>,
    budget: Budget,
    progress: &mut Progress,
    first_block: oneshot::Sender<()>,
    exec: driver::Scoped,
) -> Result<(), Problem> {
    let socket = budget
        .before(
            budget.start + FIRST,
            Problem::ConnectTimeout,
            TcpStream::connect(bound),
        )
        .await;
    progress.tcp = Some(budget.start.elapsed());
    let socket = socket?.map_err(|_| Problem::Connect)?;
    progress.tcp_connected = true;
    match transport {
        #[cfg(any(test, feature = "lab"))]
        Transport::PlainTcp => {
            http(
                socket,
                bound.to_string(),
                target,
                budget,
                progress,
                first_block,
                exec,
            )
            .await
        }
        #[cfg(any(test, feature = "lab"))]
        Transport::TlsTcp(lab) => {
            unreachable!("lab client normalized before exchange: {:?}", lab.http)
        }
        Transport::Https(hostname, connector, http_kind) => {
            progress.phase = Phase::Tls;
            let name = ServerName::try_from(hostname.to_owned()).map_err(|_| Problem::WrongName)?;
            let start = Instant::now();
            let negotiated = budget
                .before(
                    start + HANDSHAKE,
                    Problem::TlsTimeout,
                    connector.connect(name, socket),
                )
                .await;
            progress.tls = Some(start.elapsed());
            let stream = negotiated?.map_err(tls_problem)?;
            let session = stream.get_ref().1;
            progress.tls_version = session.protocol_version();
            progress.alpn = session
                .alpn_protocol()
                .map(|p| String::from_utf8_lossy(p).into_owned());
            match session.alpn_protocol() {
                None => return Err(Problem::MissingAlpn),
                Some(selected) if selected == http_kind.alpn() => {}
                Some(_) => return Err(Problem::NoCommonAlpn),
            }
            let host = format!("{hostname}:{}", bound.port());
            http(stream, host, target, budget, progress, first_block, exec).await
        }
    }
}

async fn http(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    host: String,
    target: Target,
    budget: Budget,
    progress: &mut Progress,
    first_block: oneshot::Sender<()>,
    exec: driver::Scoped,
) -> Result<(), Problem> {
    progress.phase = Phase::HttpSetup;
    let header_start = Instant::now();
    let first_by = budget.first_by(header_start);
    // Both driver setup and the response share one absolute header deadline.
    let setup = http_setup(stream, &host, target.path(), progress.requested, exec);
    let ready = budget.before(first_by, Problem::FirstResponse, setup).await;
    progress.headers = Some(header_start.elapsed());
    let (sent, connection) = ready??;
    progress.phase = Phase::Headers;
    let receive = async {
        let response = budget.before(first_by, Problem::FirstResponse, sent).await;
        progress.headers = Some(header_start.elapsed());
        let response = response?.map_err(|e| stream_problem(&e, Problem::Http))?;
        progress.http_version = Some(response.version());
        progress.code = Some(response.status().as_u16());
        if response.version() != progress.requested {
            return Err(Problem::HttpVersion);
        }
        if response.status() != StatusCode::OK {
            return Err(Problem::Status);
        }
        read_body(response.into_body(), target, budget, progress, first_block).await
    };
    // Poll the dispatcher here. Scoped also owns Hyper's internal H2 I/O task.
    // A completed driver may still leave a final frame or an error to drain.
    tokio::pin!(receive);
    tokio::select! {
        result = &mut receive => result,
        _ = connection => receive.await,
    }
}

// Shared one-shot GET. Each caller drives the connection under its own deadline
// and decides how much of the response to consume.
pub(super) async fn http_setup(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    host: &str,
    path: &str,
    version: Version,
    exec: driver::Scoped,
) -> Result<
    (
        impl Future<Output = hyper::Result<hyper::Response<hyper::body::Incoming>>>,
        impl Future<Output = hyper::Result<()>>,
    ),
    Problem,
> {
    let io = TokioIo::new(stream);
    if version == Version::HTTP_2 {
        let (mut sender, connection) = http2::Builder::new(exec)
            .max_header_list_size(16 * 1024)
            .handshake(io)
            .await
            .map_err(|_| Problem::Http)?;
        let request = Request::get(format!("https://{host}{path}"))
            .version(version)
            .body(Body::empty())
            .map_err(|_| Problem::Http)?;
        Ok((
            Either::Left(sender.send_request(request)),
            Either::Left(connection),
        ))
    } else {
        let (mut sender, connection) = http1::Builder::new()
            .max_buf_size(16 * 1024)
            .handshake(io)
            .await
            .map_err(|_| Problem::Http)?;
        let request = Request::get(path)
            .header(HOST, host)
            .body(Body::empty())
            .map_err(|_| Problem::Http)?;
        Ok((
            Either::Right(sender.send_request(request)),
            Either::Right(connection),
        ))
    }
}

async fn read_body<B>(
    body: B,
    target: Target,
    budget: Budget,
    progress: &mut Progress,
    first_block: oneshot::Sender<()>,
) -> Result<(), Problem>
where
    B: hyper::body::Body<Data = axum::body::Bytes> + Unpin,
    B::Error: Error + 'static,
{
    let next = stream::unfold(body, |mut body| async move {
        let frame = body.frame().await?;
        let data = frame
            .map(|f| f.into_data().unwrap_or_default())
            .map_err(|e| stream_problem(&e, Problem::BrokenBody));
        Some((data, body))
    });
    consume(next, target, budget, progress, first_block, 1).await
}

// Signal after the requested prefix, independent of transport chunk sizes.
// TTFB always uses the first nonempty chunk, never the signal threshold.
pub async fn consume(
    chunks: impl Stream<Item = Result<Bytes, Problem>>,
    target: Target,
    budget: Budget,
    progress: &mut Progress,
    received: oneshot::Sender<()>,
    prefix: usize,
) -> Result<(), Problem> {
    tokio::pin!(chunks);
    let limit = if target == Target::Media {
        MEDIA_SIZE
    } else {
        SMALL_LIMIT
    };
    let mut small = Vec::new();
    let mut signal = Some(received);
    progress.phase = Phase::FirstBody;
    let mut next_by = budget.first_by(Instant::now());
    loop {
        let expired = if progress.first.is_none() {
            Problem::FirstBody
        } else {
            Problem::Idle
        };
        let Some(data) = budget.before(next_by, expired, chunks.next()).await? else {
            break;
        };
        let data = data?;
        if data.is_empty() {
            continue;
        }
        if progress.first.is_none() {
            progress.phase = Phase::Body;
            progress.first = Some(budget.start.elapsed());
        }
        let received_at = Instant::now();
        progress.last_data = Some(received_at - budget.start);
        next_by = received_at + IDLE;
        let offset = progress.bytes;
        progress.bytes += data.len();
        if progress.bytes > limit {
            return Err(Problem::TooLarge);
        }
        if target == Target::Media {
            if data
                .iter()
                .enumerate()
                .any(|(i, b)| *b != reference(offset + i))
            {
                return Err(Problem::WrongContent);
            }
        } else {
            small.extend_from_slice(&data);
        }
        if progress.bytes >= prefix
            && let Some(tx) = signal.take()
        {
            let _ = tx.send(());
        }
    }
    let valid = match target {
        Target::ControlA => small == b"control-a",
        Target::ControlB => small == b"control-b",
        #[cfg(any(test, feature = "lab"))]
        Target::Page => {
            std::str::from_utf8(&small).is_ok_and(|s| s.contains("<h1>lab_loopback</h1>"))
        }
        #[cfg(any(test, feature = "lab"))]
        Target::Api => serde_json::from_slice::<serde_json::Value>(&small)
            .is_ok_and(|v| v == serde_json::json!({"lab": true})),
        Target::Media => {
            return (progress.bytes == MEDIA_SIZE)
                .then_some(())
                .ok_or(Problem::ShortBody);
        }
    };
    valid.then_some(()).ok_or(Problem::WrongContent)
}

#[tokio::test(start_paused = true)]
async fn ready_tls_phases_cannot_win_at_the_deadline() {
    use futures_util::FutureExt;
    use tokio::time::advance;

    let lab = tls::Lab::new(tls::Case::Trusted);
    let budget = Budget::new(Transport::TlsTcp(&lab));
    let (tx, rx) = oneshot::channel();
    let mut handshake =
        std::pin::pin!(budget.before(budget.start + HANDSHAKE, Problem::TlsTimeout, rx));
    assert!(handshake.as_mut().now_or_never().is_none());
    advance(HANDSHAKE).await;
    tx.send(()).unwrap();
    assert_eq!(handshake.await.unwrap_err(), Problem::TlsTimeout);

    // Simulate entering HTTP with exactly FIRST left, then with less.
    // Both cases must use the original total deadline, even for ready data.
    for remaining in [FIRST, FIRST - Duration::from_millis(1)] {
        let budget = Budget::new(Transport::TlsTcp(&lab));
        advance(TLS_TOTAL - remaining).await;
        let by = budget.first_by(Instant::now());
        let (tx, rx) = oneshot::channel();
        let mut headers = std::pin::pin!(budget.before(by, Problem::FirstResponse, rx));
        assert!(headers.as_mut().now_or_never().is_none());
        advance(remaining).await;
        tx.send(()).unwrap();
        assert_eq!(headers.await.unwrap_err(), Problem::Deadline);
    }
}

// Hold the reader while time advances, then make a frame ready *before*
// polling it again. A runnable task may wait this long for the executor.
#[cfg(test)]
async fn buffered(parts: &[(u64, &'static [u8])]) -> (Result<(), Problem>, usize) {
    use futures_util::{FutureExt, stream};
    use std::convert::Infallible;
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let body = Body::from_stream(stream::poll_fn(move |cx| rx.poll_recv(cx)));
    let (first, _) = oneshot::channel();
    let mut progress = Progress::default();
    let budget = Budget::new(Transport::PlainTcp);
    let result = {
        let read = read_body(body, Target::ControlA, budget, &mut progress, first);
        let mut read = std::pin::pin!(timeout_at(budget.total_by, read));
        for &(delay_ms, data) in parts {
            assert!(read.as_mut().now_or_never().is_none());
            tokio::time::advance(Duration::from_millis(delay_ms)).await;
            tx.try_send(Ok::<_, Infallible>(data)).unwrap();
        }
        drop(tx);
        read.await.unwrap_or(Err(Problem::Deadline))
    };
    (result, progress.bytes)
}

#[tokio::test(start_paused = true)]
async fn buffered_first_body_still_has_a_deadline() {
    assert_eq!(buffered(&[(499, b"control-a")]).await, (Ok(()), 9));
    for delay in [501, 500] {
        assert_eq!(
            buffered(&[(delay, b"control-a")]).await,
            (Err(Problem::FirstBody), 0)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn buffered_tail_cannot_hide_a_stall() {
    let parts = |gap| [(0, b"control".as_slice()), (gap, b"-a".as_slice())];
    assert_eq!(buffered(&parts(249)).await, (Ok(()), 9));
    for gap in [310, 250] {
        assert_eq!(buffered(&parts(gap)).await, (Err(Problem::Idle), 7));
    }
}

#[tokio::test(start_paused = true)]
async fn empty_data_resets_neither_first_body_nor_idle_deadline() {
    assert_eq!(
        buffered(&[(300, b""), (200, b"control-a")]).await,
        (Err(Problem::FirstBody), 0)
    );
    assert_eq!(
        buffered(&[(0, b"control"), (150, b""), (100, b"-a")]).await,
        (Err(Problem::Idle), 7)
    );
}

#[tokio::test(start_paused = true)]
async fn empty_data_and_trailers_do_not_establish_ttfb() {
    use axum::{body::Bytes, http::HeaderMap};
    use hyper::body::Frame;
    let frames = [Frame::data(Bytes::new()), Frame::trailers(HeaderMap::new())];
    let body = http_body_util::StreamBody::new(futures_util::stream::iter(
        frames.map(Ok::<_, std::convert::Infallible>),
    ));
    let lab = tls::Lab::with_http(tls::Case::Trusted, tls::Http::H2);
    let budget = Budget::new(Transport::TlsTcp(&lab));
    let mut progress = Progress::default();
    let (first, mut received) = oneshot::channel();
    let result = read_body(body, Target::Media, budget, &mut progress, first).await;
    assert_eq!(result, Err(Problem::ShortBody));
    assert_eq!((progress.first, progress.bytes), (None, 0));
    assert_eq!(
        received.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    );
}

#[tokio::test(start_paused = true)]
async fn buffered_tail_cannot_extend_the_total_deadline() {
    // The first frame arrives at 400 ms. All later gaps are below IDLE.
    let parts = |gap| -> [(u64, &'static [u8]); 4] {
        [(400, b"con"), (200, b"tro"), (200, b"l-"), (gap, b"a")]
    };
    assert_eq!(buffered(&parts(99)).await, (Ok(()), 9));
    for gap in [110, 100] {
        assert_eq!(buffered(&parts(gap)).await, (Err(Problem::Deadline), 8));
    }
}

#[test]
fn handshake_preserves_io_breaks_but_not_ambiguous_failures_as_transport() {
    use std::io::{Error, ErrorKind::*};
    for kind in [
        UnexpectedEof,
        ConnectionReset,
        ConnectionAborted,
        BrokenPipe,
    ] {
        assert_eq!(
            tls_problem(Error::from(kind)),
            Problem::TlsInterrupted(kind)
        );
    }
    assert_eq!(tls_problem(Error::from(InvalidData)), Problem::Handshake);
    let rejected = TlsError::InvalidCertificate(CertificateError::UnknownIssuer);
    assert_eq!(
        tls_problem(Error::new(ConnectionReset, rejected)),
        Problem::UntrustedCa
    );
}
