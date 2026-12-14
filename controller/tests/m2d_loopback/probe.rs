//! One HTTP/1.1 request on a test-owned socket. No URL resolver or connection pool.
use axum::{
    body::Body,
    http::{Request, StatusCode, Version, header::HOST},
};
use brume_controller::health::{Failure, Measurement, Outcome, Protocol};
use http_body_util::BodyExt;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use std::net::{Ipv4Addr, SocketAddr};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::{Duration, Instant, timeout_at},
};

pub const MEDIA_SIZE: usize = 256 * 1024;
const SMALL_LIMIT: usize = 1024;
const FIRST: Duration = Duration::from_millis(500);
const IDLE: Duration = Duration::from_millis(250);
const TOTAL: Duration = Duration::from_millis(900);

// Offset-based so a repeated, missing or reordered block isn't a valid prefix.
pub fn reference(offset: usize) -> u8 {
    (offset ^ (offset >> 8) ^ (offset >> 16)) as u8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    ControlA,
    ControlB,
    Page,
    Api,
    Media,
}

impl Target {
    pub fn path(self) -> &'static str {
        match self {
            Self::ControlA => "/control/a",
            Self::ControlB => "/control/b",
            Self::Page => "/page",
            Self::Api => "/api",
            Self::Media => "/media",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Connect,
    Http,
    Status,
    FirstResponse,
    FirstBody,
    Idle,
    Deadline,
    BrokenBody,
    ShortBody,
    TooLarge,
    WrongContent,
}

#[derive(Debug, Default)]
struct Progress {
    connected: bool,
    code: Option<u16>,
    first: Option<Duration>,
    bytes: usize,
}

#[derive(Debug)]
pub struct Reading {
    pub target: Target,
    pub result: Result<(), Problem>,
    pub elapsed: Duration,
    progress: Progress,
}

impl Reading {
    pub fn bytes(&self) -> usize {
        self.progress.bytes
    }

    // v1 has no distinct failures for HTTP status, framing or payload integrity.
    // Keep those distinctions in the test report, outside the public contract.
    pub fn measurement(&self) -> Measurement {
        let outcome = match self.result {
            Ok(()) => Outcome::Pass,
            Err(Problem::Idle) => Outcome::Fail(Failure::Stall),
            Err(Problem::FirstResponse | Problem::FirstBody | Problem::Deadline) => {
                Outcome::Fail(Failure::Timeout)
            }
            Err(_) => Outcome::Fail(Failure::Unspecified),
        };
        let millis = |d: Duration| u32::try_from(d.as_millis()).ok();
        Measurement {
            outcome,
            observed_protocol: self.progress.connected.then_some(Protocol::Tcp),
            http_code: self.progress.code,
            ttfb_ms: self.progress.first.and_then(millis),
            duration_ms: millis(self.elapsed),
            media_bytes: (self.target == Target::Media).then_some(self.bytes() as u64),
        }
    }
}

// Tokio may return a ready value when the timer is ready too. Our budget
// ends when the reader observes the value, including any scheduling delay.
async fn before<T>(
    by: Instant,
    expired: Problem,
    operation: impl Future<Output = T>,
) -> Result<T, Problem> {
    let value = timeout_at(by, operation).await.map_err(|_| expired)?;
    (Instant::now() < by).then_some(value).ok_or(expired)
}

// Borrow the listener until the request ends. Only its actual bound port is valid.
pub async fn read(
    listener: &TcpListener,
    requested: SocketAddr,
    target: Target,
    first_block: oneshot::Sender<()>,
) -> Option<Reading> {
    let bound = listener.local_addr().unwrap();
    if requested != bound || bound.ip() != Ipv4Addr::LOCALHOST {
        return None;
    }
    let start = Instant::now();
    let mut progress = Progress::default();
    let exchange = exchange(bound, target, start, &mut progress, first_block);
    let result = timeout_at(start + TOTAL, exchange)
        .await
        .unwrap_or(Err(Problem::Deadline));
    let elapsed = start.elapsed();
    // Include final validation in the total budget. Keep earlier failures.
    let result = match result {
        Ok(()) if elapsed >= TOTAL => Err(Problem::Deadline),
        other => other,
    };
    Some(Reading {
        target,
        result,
        elapsed,
        progress,
    })
}

async fn exchange(
    bound: SocketAddr,
    target: Target,
    start: Instant,
    progress: &mut Progress,
    first_block: oneshot::Sender<()>,
) -> Result<(), Problem> {
    let first_by = start + FIRST;
    let connect = async {
        let socket = TcpStream::connect(bound)
            .await
            .map_err(|_| Problem::Connect)?;
        progress.connected = true;
        http1::Builder::new()
            .max_buf_size(16 * 1024)
            .handshake(TokioIo::new(socket))
            .await
            .map_err(|_| Problem::Http)
    };
    let (mut sender, connection) = before(first_by, Problem::FirstResponse, connect).await??;
    let request = Request::get(target.path())
        .header(HOST, bound.to_string())
        .body(Body::empty())
        .unwrap();
    let receive = async {
        let response = before(
            first_by,
            Problem::FirstResponse,
            sender.send_request(request),
        )
        .await?
        .map_err(|_| Problem::Http)?;
        progress.code = Some(response.status().as_u16());
        if response.version() != Version::HTTP_11 {
            return Err(Problem::Http);
        }
        if response.status() != StatusCode::OK {
            return Err(Problem::Status);
        }
        read_body(response.into_body(), target, start, progress, first_block).await
    };
    // Poll Hyper's driver in this future. Cancellation drops the socket too.
    // A completed driver may still leave a final frame or an error to drain.
    tokio::pin!(receive);
    tokio::select! {
        result = &mut receive => result,
        _ = connection => receive.await,
    }
}

async fn read_body(
    mut body: impl hyper::body::Body<Data = axum::body::Bytes> + Unpin,
    target: Target,
    start: Instant,
    progress: &mut Progress,
    first_block: oneshot::Sender<()>,
) -> Result<(), Problem> {
    let limit = if target == Target::Media {
        MEDIA_SIZE
    } else {
        SMALL_LIMIT
    };
    let mut small = Vec::new();
    let mut signal = Some(first_block);
    let mut next_by = start + FIRST;
    let total_by = start + TOTAL;
    loop {
        let (by, expired) = if total_by <= next_by {
            (total_by, Problem::Deadline)
        } else if progress.first.is_none() {
            (next_by, Problem::FirstBody)
        } else {
            (next_by, Problem::Idle)
        };
        let frame = before(by, expired, body.frame()).await?;
        let Some(frame) = frame else { break };
        let frame = frame.map_err(|_| Problem::BrokenBody)?;
        let Some(data) = frame.data_ref().filter(|data| !data.is_empty()) else {
            continue;
        };
        // TTFB here means delivery of the first nonempty body data to the
        // reader, measured from before TCP connect. Headers do not count.
        if let Some(tx) = signal.take() {
            progress.first = Some(start.elapsed());
            let _ = tx.send(());
        }
        next_by = Instant::now() + IDLE;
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
            small.extend_from_slice(data);
        }
    }
    let valid = match target {
        Target::ControlA => small == b"control-a",
        Target::ControlB => small == b"control-b",
        Target::Page => {
            std::str::from_utf8(&small).is_ok_and(|s| s.contains("<h1>lab_loopback</h1>"))
        }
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

// Hold the reader while time advances, then make a frame ready *before*
// polling it again. A runnable task may wait this long for the executor.
async fn buffered(parts: &[(u64, &'static [u8])]) -> (Result<(), Problem>, usize) {
    use futures_util::{FutureExt, stream};
    use std::convert::Infallible;
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let body = Body::from_stream(stream::poll_fn(move |cx| rx.poll_recv(cx)));
    let (first, _) = oneshot::channel();
    let mut progress = Progress::default();
    let start = Instant::now();
    let result = {
        let read = read_body(body, Target::ControlA, start, &mut progress, first);
        let mut read = std::pin::pin!(timeout_at(start + TOTAL, read));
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
