//! Strict, one-shot H3 client. The peer fixture is not visible to the reader.
use super::{
    attempt::{Attempt, Limits},
    probe::{self, Budget, FIRST, HANDSHAKE, Phase, Problem, Progress, Target},
};
#[cfg(any(test, feature = "lab"))]
use super::{driver::Scoped, tls};
use axum::http::{HeaderMap, Request, StatusCode, Version, header::CONTENT_LENGTH};
use bytes::Buf;
use h3::error::{Code, ConnectionError as H3ConnectionError, LocalError, StreamError};
#[cfg(any(test, feature = "lab"))]
use quinn::{
    AsyncUdpSocket, Runtime,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
};
use quinn::{Connection, ConnectionError, Endpoint, crypto::rustls::HandshakeData};
use std::net::SocketAddr;
#[cfg(any(test, feature = "lab"))]
use std::{
    net::{Ipv4Addr, UdpSocket},
    sync::{Arc, Weak},
};
use tokio::{
    sync::oneshot,
    time::{Duration, Instant},
};

pub const TOTAL: Duration = Duration::from_millis(1300);
const H3: &[u8] = b"h3";

#[cfg(any(test, feature = "lab"))]
pub struct Pair {
    pub server: Endpoint,
    pub client: Endpoint,
    pub sockets: [Weak<dyn AsyncUdpSocket>; 2],
}

#[cfg(any(test, feature = "lab"))]
impl Pair {
    pub fn bind(case: tls::Case, scope: Scoped, server_window: Option<u32>) -> Self {
        let runtime = Arc::new(scope);
        let bind = |config| {
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            socket.set_nonblocking(true).unwrap();
            let udp = runtime.wrap_udp_socket(socket).unwrap();
            let weak = Arc::downgrade(&udp);
            let endpoint = Endpoint::new_with_abstract_socket(
                Default::default(),
                config,
                udp,
                runtime.clone(),
            )
            .unwrap();
            (endpoint, weak)
        };
        let (client, server) = tls::configs(case, H3, &[&rustls::version::TLS13]);
        assert!(!client.enable_early_data);
        assert_eq!(server.max_early_data_size, 0);
        // Bound the draining period even if TLS fails before an RTT sample.
        let transport = |window: Option<u32>| {
            let mut config = quinn::TransportConfig::default();
            config.initial_rtt(Duration::from_millis(50));
            if let Some(size) = window {
                config.stream_receive_window(size.into());
            }
            Arc::new(config)
        };
        let mut server_config =
            quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(server).unwrap()));
        server_config.transport_config(transport(server_window));
        let mut client_config =
            quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(client).unwrap()));
        client_config.transport_config(transport(None));
        let (server, a) = bind(Some(server_config));
        let (mut client, b) = bind(None);
        client.set_default_client_config(client_config);
        Self {
            server,
            client,
            sockets: [a, b],
        }
    }

    pub async fn close(&self) {
        self.client.close(0u32.into(), b"");
        self.server.close(0u32.into(), b"");
        tokio::join!(self.client.wait_idle(), self.server.wait_idle());
        assert_eq!(self.client.open_connections(), 0);
        assert_eq!(self.server.open_connections(), 0);
    }

    pub async fn read(
        &self,
        requested: SocketAddr,
        target: Target,
        received: oneshot::Sender<()>,
        limits: Limits,
    ) -> Option<Attempt> {
        let bound = self.server.local_addr().unwrap();
        if requested != bound || bound.ip() != Ipv4Addr::LOCALHOST {
            return None;
        }
        Some(request(&self.client, bound, tls::NAME, target, received, limits).await)
    }
}

pub(super) async fn request(
    client: &Endpoint,
    bound: SocketAddr,
    hostname: &str,
    target: Target,
    received: oneshot::Sender<()>,
    limits: Limits,
) -> Attempt {
    let budget = Budget::phased(TOTAL);

    limits
        .observe(
            budget,
            target,
            Version::HTTP_3,
            received,
            async |progress, signal| {
                progress.phase = Phase::Quic;
                let connecting = client
                    .connect(bound, hostname)
                    .map_err(|_| Problem::Handshake)?;
                let connected = budget
                    .before(
                        budget.start + HANDSHAKE,
                        Problem::ConnectTimeout,
                        connecting,
                    )
                    .await;
                progress.quic = Some(budget.start.elapsed());
                let conn = connected?.map_err(handshake_problem)?;
                // Both Rustls configs permit TLS 1.3 only. Quinn exposes ALPN
                // but no standalone TLS duration or version in HandshakeData.
                progress.tls_version = Some(rustls::ProtocolVersion::TLSv1_3);
                let data = conn
                    .handshake_data()
                    .and_then(|d| d.downcast::<HandshakeData>().ok())
                    .ok_or(Problem::Handshake)?;
                let alpn = data.protocol.ok_or(Problem::MissingAlpn)?;
                progress.alpn = Some(String::from_utf8_lossy(&alpn).into_owned());
                if alpn != H3 {
                    return Err(Problem::NoCommonAlpn);
                }
                get(
                    conn,
                    format!("{hostname}:{}", bound.port()),
                    target,
                    budget,
                    progress,
                    signal,
                )
                .await
            },
        )
        .await
}

#[cfg(any(test, feature = "lab"))]
pub fn handshake(conn: &Connection) -> Box<HandshakeData> {
    conn.handshake_data()
        .unwrap()
        .downcast::<HandshakeData>()
        .unwrap()
}

pub(super) fn handshake_problem(error: ConnectionError) -> Problem {
    match error {
        ConnectionError::TransportError(e) => Problem::LocalQuicHandshake(e.code.into()),
        ConnectionError::ConnectionClosed(e) => Problem::PeerQuicHandshake(e.error_code.into()),
        ConnectionError::TimedOut => Problem::ConnectTimeout,
        _ => Problem::Handshake,
    }
}

// h3-quinn collapses ReadError::Reset and WriteError::Stopped into
// RemoteTerminate. Only the operation that failed establishes the direction.
fn stream_problem(
    error: StreamError,
    conn: &Connection,
    terminated: fn(h3::error::Code) -> Problem,
    fallback: Problem,
) -> Problem {
    if let StreamError::RemoteTerminate { code, .. } = error {
        return terminated(code);
    }
    connection_problem(conn, fallback)
}

fn connection_problem(conn: &Connection, fallback: Problem) -> Problem {
    match conn.close_reason() {
        Some(ConnectionError::ApplicationClosed(e)) => {
            Problem::PeerApplicationClose(e.error_code.into_inner())
        }
        Some(ConnectionError::ConnectionClosed(e)) => {
            Problem::PeerTransportClose(e.error_code.into())
        }
        _ => fallback,
    }
}

// Only one decimal length is accepted. An absent length is valid in H3.
// Check after FIN so a reset, timeout or corrupt payload keeps its own cause.
fn validate_length(headers: &HeaderMap, received: usize) -> Result<(), Problem> {
    let mut values = headers.get_all(CONTENT_LENGTH).iter();
    let Some(value) = values.next() else {
        return Ok(());
    };
    if values.next().is_some() || !value.as_bytes().iter().all(u8::is_ascii_digit) {
        return Err(Problem::InvalidLength);
    }
    let declared = value.to_str().ok().and_then(|s| s.parse::<usize>().ok());
    if declared != Some(received) {
        return Err(Problem::InvalidLength);
    }
    Ok(())
}

async fn get(
    conn: Connection,
    authority: String,
    target: Target,
    budget: Budget,
    progress: &mut Progress,
    received: oneshot::Sender<()>,
) -> Result<(), Problem> {
    progress.phase = Phase::HttpSetup;
    let start = Instant::now();
    let by = start + FIRST;
    let mut builder = h3::client::builder();
    let setup = builder
        .max_field_section_size(16 * 1024)
        .build::<_, _, bytes::Bytes>(h3_quinn::Connection::new(conn.clone()));
    let ready = budget.before(by, Problem::FirstResponse, setup).await;
    progress.headers = Some(start.elapsed());
    let (mut driver, mut sender) = ready?.map_err(|_| connection_problem(&conn, Problem::Http))?;
    let request = Request::get(format!("https://{authority}{}", target.path()))
        .body(())
        .unwrap();
    let transfer = async {
        let send_error = |e| stream_problem(e, &conn, Problem::RequestStopped, Problem::Http);
        let headers = async {
            let mut stream = budget
                .before(by, Problem::FirstResponse, sender.send_request(request))
                .await?
                .map_err(send_error)?;
            budget
                .before(by, Problem::FirstResponse, stream.finish())
                .await?
                .map_err(send_error)?;
            progress.phase = Phase::Headers;
            // Interim responses must not restart the original header deadline.
            loop {
                let response = budget
                    .before(by, Problem::FirstResponse, stream.recv_response())
                    .await?
                    .map_err(|e| stream_problem(e, &conn, Problem::ResponseReset, Problem::Http))?;
                if !response.status().is_informational() {
                    break Ok::<_, Problem>((stream, response));
                }
                // HTTP/3 has no protocol upgrade (RFC 9114, section 4.5).
                if response.status() == StatusCode::SWITCHING_PROTOCOLS {
                    return Err(Problem::Http);
                }
            }
        };
        let response = headers.await;
        progress.headers = Some(start.elapsed());
        let (stream, response) = response?;
        progress.http_version = Some(response.version());
        progress.code = Some(response.status().as_u16());
        if response.version() != progress.requested {
            return Err(Problem::HttpVersion);
        }
        if response.status() != StatusCode::OK {
            return Err(Problem::Status);
        }
        let connection = &conn;
        let chunks = futures_util::stream::unfold(stream, |mut stream| async move {
            let result = match stream.recv_data().await {
                Ok(Some(mut data)) => Ok(data.copy_to_bytes(data.remaining())),
                // None may mean HEADERS (trailers), not FIN. Keep the same
                // first/idle deadline until the stream has actually ended.
                Ok(None) => match stream.recv_trailers().await {
                    Ok(_) => return None,
                    Err(e) => {
                        let cause = stream_problem(
                            e,
                            connection,
                            Problem::ResponseReset,
                            Problem::BrokenTrailers,
                        );
                        return Some((Err(cause), stream));
                    }
                },
                Err(e) => Err(e),
            };
            let chunk = result.map_err(|e| {
                stream_problem(e, connection, Problem::ResponseReset, Problem::BrokenBody)
            });
            Some((chunk, stream))
        });
        probe::consume(chunks, target, budget, progress, received, 8192).await?;
        validate_length(response.headers(), progress.bytes())
    };
    tokio::pin!(transfer);
    // h3 0.0.9 returns None for zero-length DATA too. Subsequent DATA then
    // looks like a frame after trailers. Check the typed local driver error
    // only in this phase, without waiting for a peer to close the connection.
    use futures_util::FutureExt;
    let (result, closed) = tokio::select! {
        result = &mut transfer => {
            if result != Err(Problem::BrokenTrailers) {
                return result;
            }
            (result, driver.wait_idle().now_or_never())
        }
        error = driver.wait_idle() => (transfer.await, Some(error)),
    };
    match (result, closed) {
        (
            Err(Problem::BrokenTrailers),
            Some(H3ConnectionError::Local {
                error:
                    LocalError::Application {
                        code: Code::H3_FRAME_UNEXPECTED,
                        ..
                    },
                ..
            }),
        ) => Err(Problem::AmbiguousH3End),
        _ => result,
    }
}
