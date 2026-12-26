//! Page observations are independent of file checks, fallback votes and incidents.
use super::{
    driver,
    paired::{self, PathKind},
    probe::{self, Problem},
    profile, quic, tls,
};
use axum::http::{Request, StatusCode, Version};
use bytes::Buf;
use http_body_util::BodyExt;
use quinn::crypto::rustls::HandshakeData;
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use serde::Serialize;
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::TcpSocket,
    process::Command,
    time::{Instant, timeout},
};
use tokio_rustls::TlsConnector;

const PREFIX: usize = 4096;
const ATTEMPT: Duration = Duration::from_secs(10);
type Result<T> = std::result::Result<T, &'static str>;

pub(crate) struct Page {
    pub host: String,
    path: String,
}

impl Page {
    // Narrow URL grammar: no userinfo, escapes, query strings, fragments or IP literals.
    pub fn parse(url: &str) -> Option<Self> {
        let rest = url.strip_prefix("https://")?;
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let host = authority
            .strip_suffix(":443")
            .unwrap_or(authority)
            .to_ascii_lowercase();
        let (_, suffix) = host.rsplit_once('.')?;
        if host.len() > 253
            || suffix.len() < 2
            || !(suffix.bytes().all(|c| c.is_ascii_alphabetic()) || suffix.starts_with("xn--"))
            || matches!(
                suffix,
                "localhost"
                    | "local"
                    | "internal"
                    | "lan"
                    | "home"
                    | "corp"
                    | "invalid"
                    | "test"
                    | "example"
                    | "onion"
                    | "arpa"
                    | "localdomain"
            )
            || host.split('.').any(|part| {
                part.is_empty()
                    || part.len() > 63
                    || part.starts_with('-')
                    || part.ends_with('-')
                    || !part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
            || path.len() > 1024
            || path.starts_with("//")
            || !path
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/-._~".contains(&c))
        {
            return None;
        }
        Some(Self {
            host,
            path: if path.is_empty() { "/" } else { path }.into(),
        })
    }
}

fn public(ip: Ipv4Addr) -> bool {
    // Conservative exclusions for special-use IPv4, including shared space,
    // benchmarking, documentation, link-local metadata and reserved networks.
    !matches!(
        ip.octets(),
        [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 168, ..]
            | [192, 0, 0 | 2, _]
            | [192, 88, 99, _]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
            | [168, 63, 129, 16]
    )
}

fn select_address(output: &[u8]) -> Result<Ipv4Addr> {
    let lines = std::str::from_utf8(output).map_err(|_| "dns_error")?;
    let mut reason = "no_ipv4";
    for line in lines.lines() {
        let ip = line
            .split_whitespace()
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or("dns_error")?;
        if public(ip) {
            return Ok(ip);
        }
        reason = "non_public";
    }
    Err(reason)
}

fn dig_address(output: &[u8]) -> Result<Ipv4Addr> {
    let lines = std::str::from_utf8(output).map_err(|_| "dns_error")?;
    let header = lines
        .lines()
        .find(|line| line.starts_with(";; ->>HEADER<<-"));
    if !header.is_some_and(|line| line.contains("status: NOERROR,")) {
        return Err("dns_error");
    }
    let mut reason = "no_ipv4";
    for line in lines.lines().filter(|line| !line.starts_with(';')) {
        let mut fields = line.split_whitespace().skip(2);
        if fields.next() == Some("IN") && fields.next() == Some("A") {
            let ip = fields
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or("dns_error")?;
            if public(ip) {
                return Ok(ip);
            }
            reason = "non_public";
        }
    }
    Err(reason)
}

#[test]
fn dig_requires_success_and_selects_only_public_a_records() {
    let answer = b";; ->>HEADER<<- opcode: QUERY, status: NOERROR, id: 1\nx. 60 IN CNAME y.\ny. 30 IN A 127.0.0.1\ny. 30 IN A 8.8.8.8";
    assert_eq!(dig_address(answer), Ok(Ipv4Addr::new(8, 8, 8, 8)));
    assert_eq!(
        dig_address(b";; ->>HEADER<<- status: SERVFAIL,\nx. 30 IN A 8.8.8.8"),
        Err("dns_error")
    );
    assert_eq!(
        dig_address(b";; ->>HEADER<<- status: NOERROR,\nx. 30 IN A 10.0.0.1"),
        Err("non_public")
    );
}

// Only fall back on a missing executable, never retry a failed DNS lookup.
async fn resolve(host: &str) -> Result<Ipv4Addr> {
    let name = format!("{host}.");
    let spawn = |cmd: &mut Command| {
        cmd.env_clear()
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
    };
    let (mut child, dig) = match spawn(Command::new("/usr/bin/getent").args(["ahostsv4", &name])) {
        Ok(child) => (child, false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let child = spawn(Command::new("/usr/bin/dig").args([
                "-r",
                "+time=2",
                "+tries=1",
                "+noall",
                "+comments",
                "+answer",
                "-q",
                &name,
                "-t",
                "A",
            ]))
            .map_err(|_| "resolver_unavailable")?;
            (child, true)
        }
        Err(_) => return Err("getent_unavailable"),
    };
    let mut pipe = child
        .stdout
        .take()
        .ok_or("resolver_unavailable")?
        .take(16385);
    let result = timeout(Duration::from_secs(3), async {
        let mut output = Vec::new();
        pipe.read_to_end(&mut output)
            .await
            .map_err(|_| "dns_error")?;
        if output.len() > 16384 {
            return Err("dns_error");
        }
        match child.wait().await.map_err(|_| "dns_error")?.code() {
            Some(0) if dig => dig_address(&output),
            Some(0) => select_address(&output),
            Some(2) if !dig => Err("no_ipv4"),
            _ => Err("dns_error"),
        }
    })
    .await
    .unwrap_or(Err("dns_timeout"));
    if result.is_err() {
        let _ = child.kill().await;
    }
    result
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Report {
    dns_ms: u64,
    dns_error: Option<&'static str>,
    address: Option<Ipv4Addr>,
    tcp: Option<Attempt>,
    h3: Option<Attempt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine: Option<EngineReport>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum EngineReport {
    Skipped { reason: &'static str },
    Measured(Box<EnginePair>),
}

#[derive(Clone, Debug, Serialize)]
struct EnginePair {
    tcp: Attempt,
    h3: Attempt,
    tcp_evidence: &'static str,
    h3_evidence: &'static str,
}

#[derive(Clone, Debug, Default, Serialize)]
struct Attempt {
    requested: &'static str,
    alpn: Option<&'static str>,
    version: Option<&'static str>,
    status: Option<u16>,
    error: Option<&'static str>,
    tcp_ms: Option<u64>,
    tls_ms: Option<u64>,
    quic_ms: Option<u64>,
    headers_ms: Option<u64>,
    total_ms: u64,
    prefix_bytes: Option<usize>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Summary {
    dns_ms: u64,
    dns_error: Option<&'static str>,
    tcp: Option<AttemptSummary>,
    h3: Option<AttemptSummary>,
}

#[derive(Clone, Serialize)]
struct AttemptSummary {
    version: Option<&'static str>,
    status: Option<u16>,
    error: Option<&'static str>,
    headers_ms: Option<u64>,
}

impl Report {
    pub(crate) fn summary(&self) -> Summary {
        let brief = |a: &Attempt| AttemptSummary {
            version: a.version,
            status: a.status,
            error: a.error,
            headers_ms: a.headers_ms,
        };
        Summary {
            dns_ms: self.dns_ms,
            dns_error: self.dns_error,
            tcp: self.tcp.as_ref().map(brief),
            h3: self.h3.as_ref().map(brief),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture(dns_failure: bool) -> Self {
        Self {
            engine: None,
            dns_ms: 3,
            dns_error: dns_failure.then_some("dns_timeout"),
            address: (!dns_failure).then_some(Ipv4Addr::LOCALHOST),
            tcp: (!dns_failure).then_some(Attempt {
                requested: "h2,http/1.1",
                alpn: Some("h2"),
                version: Some("h2"),
                status: Some(200),
                tcp_ms: Some(1),
                tls_ms: Some(1),
                headers_ms: Some(5),
                total_ms: 6,
                prefix_bytes: Some(8),
                ..Default::default()
            }),
            h3: (!dns_failure).then_some(Attempt {
                requested: "h3",
                error: Some("quic_timeout"),
                total_ms: 10000,
                ..Default::default()
            }),
        }
    }
}

fn ms(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

impl Attempt {
    fn headers(&mut self, start: Instant, version: Version, code: StatusCode) -> Result<()> {
        self.headers_ms = Some(ms(start));
        self.status = Some(code.as_u16());
        self.version = Some(match version {
            Version::HTTP_10 => "http/1.0",
            Version::HTTP_11 => "http/1.1",
            Version::HTTP_2 => "h2",
            Version::HTTP_3 => "h3",
            _ => return Err("version"),
        });
        if (self.requested == "h3") != (version == Version::HTTP_3)
            || (self.alpn == Some("h2")) != (version == Version::HTTP_2)
        {
            return Err("version");
        }
        Ok(())
    }

    fn timeout(&self) -> &'static str {
        if self.status.is_some() {
            "body_timeout"
        } else if self.requested == "h3" && self.quic_ms.is_none() {
            "quic_timeout"
        } else if self.requested != "h3" && self.tcp_ms.is_none() {
            "tcp_timeout"
        } else if self.requested != "h3" && self.tls_ms.is_none() {
            "tls_timeout"
        } else {
            "headers_timeout"
        }
    }
}

pub(crate) struct Client {
    pub(crate) compare: bool,
    tcp: TlsConnector,
    h3: quinn::ClientConfig,
}

impl Client {
    pub fn system() -> Result<Self> {
        let pem = std::fs::read("/etc/ssl/certs/ca-certificates.crt")
            .or_else(|_| std::fs::read("/etc/ssl/cert.pem"))
            .map_err(|_| "no_roots")?;
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(CertificateDer::pem_slice_iter(&pem).flatten());
        if roots.is_empty() {
            return Err("invalid_roots");
        }
        Self::new(&roots)
    }

    pub(crate) fn new(roots: &RootCertStore) -> Result<Self> {
        let cfg = profile::client(roots, &[tls::H2, tls::HTTP11], rustls::DEFAULT_VERSIONS)?;
        Ok(Self {
            compare: false,
            tcp: TlsConnector::from(Arc::new(cfg)),
            h3: profile::h3_client(roots)?,
        })
    }

    pub async fn check(&self, page: &Page) -> Report {
        let start = Instant::now();
        let resolved = resolve(&page.host)
            .await
            .map(|ip| SocketAddrV4::new(ip, 443));
        self.after_dns(page, ms(start), resolved).await
    }

    async fn after_dns(&self, page: &Page, dns_ms: u64, resolved: Result<SocketAddrV4>) -> Report {
        let addr = match resolved {
            Ok(addr) => addr,
            Err(error) => {
                return Report {
                    dns_ms,
                    dns_error: Some(error),
                    address: None,
                    tcp: None,
                    h3: None,
                    engine: self
                        .compare
                        .then_some(EngineReport::Skipped { reason: "dns" }),
                };
            }
        };
        let before = if self.compare {
            Some(paired::inspect().await)
        } else {
            None
        };
        // The same immutable Page and pinned address feed fresh, independent sockets.
        // No retry of an engine attempt over the unmarked path.
        let direct = self.pair(page, addr, PathKind::Default);
        let ((tcp, h3), engine) = match before {
            Some(Ok(window)) => {
                let (direct, (tcp, h3)) = tokio::join!(
                    Box::pin(direct),
                    Box::pin(self.pair(page, addr, PathKind::Engine))
                );
                let after = paired::inspect().await;
                (
                    direct,
                    Some(EngineReport::Measured(Box::new(EnginePair {
                        tcp,
                        h3,
                        tcp_evidence: window.evidence(&after, false),
                        h3_evidence: window.evidence(&after, true),
                    }))),
                )
            }
            Some(Err(reason)) => (direct.await, Some(EngineReport::Skipped { reason })),
            None => (direct.await, None),
        };
        Report {
            dns_ms,
            dns_error: None,
            address: Some(*addr.ip()),
            tcp: Some(tcp),
            h3: Some(h3),
            engine,
        }
    }

    async fn pair(&self, page: &Page, addr: SocketAddrV4, path: PathKind) -> (Attempt, Attempt) {
        tokio::join!(
            Box::pin(self.attempt(page, addr, false, path)),
            Box::pin(self.attempt(page, addr, true, path))
        )
    }

    async fn attempt(&self, page: &Page, addr: SocketAddrV4, h3: bool, path: PathKind) -> Attempt {
        let start = Instant::now();
        let mut result = Attempt {
            requested: if h3 { "h3" } else { "h2,http/1.1" },
            ..Default::default()
        };
        driver::run(async |scope| {
            let exchange = async {
                if h3 {
                    self.quic(page, addr, scope, start, &mut result, path).await
                } else {
                    self.tcp(page, addr, scope, start, &mut result, path).await
                }
            };
            result.error = match timeout(ATTEMPT, Box::pin(exchange)).await {
                Ok(outcome) => outcome.err(),
                Err(_) => Some(result.timeout()),
            };
            result.total_ms = ms(start);
        })
        .await;
        result
    }

    async fn tcp(
        &self,
        page: &Page,
        addr: SocketAddrV4,
        scope: driver::Scoped,
        start: Instant,
        result: &mut Attempt,
        path: PathKind,
    ) -> Result<()> {
        let name = ServerName::try_from(page.host.clone()).map_err(|_| "wrong_name")?;
        let socket = TcpSocket::new_v4().map_err(|_| "tcp_connect")?;
        path.prepare(&socket).map_err(|_| "socket_mark")?;
        let socket = socket
            .connect(addr.into())
            .await
            .map_err(|_| "tcp_connect")?;
        result.tcp_ms = Some(ms(start));
        let tls_start = Instant::now();
        let stream =
            self.tcp
                .connect(name, socket)
                .await
                .map_err(|e| match probe::tls_problem(e) {
                    Problem::UntrustedCa => "untrusted",
                    Problem::WrongName => "wrong_name",
                    Problem::Expired => "expired",
                    Problem::NoCommonAlpn => "alpn",
                    _ => "tls_handshake",
                })?;
        result.tls_ms = Some(ms(tls_start));
        result.alpn = match stream.get_ref().1.alpn_protocol() {
            Some(tls::H2) => Some("h2"),
            Some(tls::HTTP11) => Some("http/1.1"),
            None => None, // HTTPS without ALPN can still answer HTTP/1.1.
            _ => return Err("alpn"),
        };
        let version = if result.alpn == Some("h2") {
            Version::HTTP_2
        } else {
            Version::HTTP_11
        };
        let (sent, connection) = probe::http_setup(stream, &page.host, &page.path, version, scope)
            .await
            .map_err(|_| "http")?;
        let receive = async {
            let mut response = sent.await.map_err(|_| "headers")?;
            result.headers(start, response.version(), response.status())?;
            let mut bytes = 0;
            while let Some(frame) = response.body_mut().frame().await {
                if let Ok(data) = frame.map_err(|_| "body")?.into_data()
                    && !data.is_empty()
                {
                    bytes = data.len().min(PREFIX);
                    break;
                }
            }
            result.prefix_bytes = Some(bytes);
            Ok(())
        };
        tokio::pin!(receive);
        tokio::select! {
            outcome = &mut receive => outcome,
            _ = connection => receive.await,
        }
    }

    async fn quic(
        &self,
        page: &Page,
        addr: SocketAddrV4,
        scope: driver::Scoped,
        start: Instant,
        result: &mut Attempt,
        path: PathKind,
    ) -> Result<()> {
        let endpoint = profile::endpoint(*addr.ip(), &self.h3, scope, path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::Other
                && e.get_ref()
                    .is_some_and(|inner| inner.is::<super::paired::MarkFailed>())
            {
                "socket_mark"
            } else {
                "udp"
            }
        })?;
        let conn = endpoint
            .connect(addr.into(), &page.host)
            .map_err(|_| "quic_handshake")?
            .await
            .map_err(|e| match quic::handshake_problem(e) {
                Problem::ConnectTimeout => "quic_timeout",
                Problem::PeerQuicHandshake(0x178) | Problem::LocalQuicHandshake(0x178) => "alpn",
                _ => "quic_handshake",
            })?;
        result.quic_ms = Some(ms(start));
        let data = conn
            .handshake_data()
            .and_then(|d| d.downcast::<HandshakeData>().ok())
            .ok_or("alpn")?;
        if data.protocol.as_deref() != Some(b"h3") {
            return Err("alpn");
        }
        result.alpn = Some("h3");
        let (mut driver, mut sender) = h3::client::builder()
            .max_field_section_size(16 * 1024)
            .build::<_, _, bytes::Bytes>(h3_quinn::Connection::new(conn))
            .await
            .map_err(|_| "http")?;
        let request = Request::get(format!("https://{}{}", page.host, page.path))
            .body(())
            .map_err(|_| "http")?;
        let receive = async {
            let mut stream = sender.send_request(request).await.map_err(|_| "headers")?;
            stream.finish().await.map_err(|_| "headers")?;
            loop {
                let response = stream.recv_response().await.map_err(|_| "headers")?;
                if response.status() == StatusCode::SWITCHING_PROTOCOLS {
                    return Err("http");
                }
                if response.status().is_informational() {
                    continue;
                }
                result.headers(start, response.version(), response.status())?;
                break;
            }
            let data = stream.recv_data().await.map_err(|_| "body")?;
            result.prefix_bytes = Some(data.map_or(0, |chunk| chunk.remaining().min(PREFIX)));
            Ok(())
        };
        tokio::pin!(receive);
        tokio::select! {
            outcome = &mut receive => outcome,
            _ = driver.wait_idle() => receive.await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::server;
    use axum::{body::Body, http::Response};
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use quinn::{Endpoint, crypto::rustls::QuicServerConfig};
    use tokio_rustls::TlsAcceptor;

    #[tokio::test]
    async fn paired_dns_failure_never_sends_or_fakes_an_attempt() {
        let mut c = Client::new(&RootCertStore::empty()).unwrap();
        let page = Page::parse("https://example.org/").unwrap();
        let result = c.after_dns(&page, 1, Err("dns_timeout")).await;
        assert!(
            serde_json::to_value(result)
                .unwrap()
                .get("engine")
                .is_none()
        );
        c.compare = true;
        let result = c.after_dns(&page, 1, Err("dns_timeout")).await;
        assert!(result.tcp.is_none() && result.h3.is_none());
        assert!(matches!(
            result.engine.as_ref(),
            Some(EngineReport::Skipped { reason: "dns" })
        ));
    }

    #[test]
    fn paired_wire_format_keeps_direct_results_separate() {
        let mut report = Report::fixture(false);
        let mut tcp = report.tcp.clone().unwrap();
        tcp.error = Some("body_timeout");
        tcp.prefix_bytes = None;
        report.engine = Some(EngineReport::Measured(Box::new(EnginePair {
            tcp,
            h3: report.h3.clone().unwrap(),
            tcp_evidence: "counter_grew",
            h3_evidence: "window_lost",
        })));
        let frame = serde_json::to_value(report).unwrap();
        assert_eq!(frame["engine"]["state"], "measured");
        assert_eq!(frame["engine"]["tcp"]["error"], "body_timeout");
        assert!(frame["tcp"]["error"].is_null());
        assert_eq!(frame["engine"]["h3_evidence"], "window_lost");
    }

    #[test]
    fn only_plain_https_names_and_public_destinations() {
        assert!(Page::parse("https://www.example.org:443/news/").is_some());
        for url in [
            "http://www.example.org/",
            "https://user@www.example.org/",
            "https://example.org:8443",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://router.local/",
            "https://localhost/",
            "https://example.org/?token=x",
            "https://example.org/#x",
            "https://example.org/%0a",
            "https://example.org:443:443/",
            "https://bad..example.org/",
        ] {
            assert!(Page::parse(url).is_none());
        }
        for ip in [
            "10.0.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "172.31.0.1",
            "192.168.0.1",
            "192.0.2.1",
            "198.18.0.0",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert_eq!(select_address(ip.as_bytes()), Err("non_public"));
        }
        assert_eq!(
            select_address(b"127.0.0.1 STREAM\n93.184.216.34 STREAM\n"),
            Ok(Ipv4Addr::new(93, 184, 216, 34))
        );
    }

    #[tokio::test]
    async fn pinned_pair_reports_redirect_and_http_error_without_following_or_echoing() {
        let listener = server::bind().await;
        let std::net::SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let (_, tcp, ca1) = tls::with_root(tls::Case::Trusted, b"h2", rustls::DEFAULT_VERSIONS);
        let (_, h3, ca2) = tls::with_root(tls::Case::Trusted, b"h3", &[&rustls::version::TLS13]);
        let mut roots = RootCertStore::empty();
        for cert in [ca1, ca2] {
            roots.add(cert.der().clone()).unwrap();
        }
        let client = Client::new(&roots).unwrap();
        let page = Page {
            host: tls::NAME.into(),
            path: "/news".into(),
        };
        let skipped = client.after_dns(&page, 3, Err("dns_timeout")).await;
        assert!(skipped.tcp.is_none() && skipped.h3.is_none());
        let crypto = QuicServerConfig::try_from(h3).unwrap();
        let peer = Endpoint::server(
            quinn::ServerConfig::with_crypto(Arc::new(crypto)),
            addr.into(),
        )
        .unwrap();
        let serve_tcp = async {
            let (socket, _) = listener.accept().await.unwrap();
            let stream = TlsAcceptor::from(Arc::new(tcp))
                .accept(socket)
                .await
                .unwrap();
            let service =
                hyper::service::service_fn(async |req: Request<hyper::body::Incoming>| {
                    assert_eq!(req.uri().host(), Some(tls::NAME));
                    assert_eq!(req.uri().path(), "/news");
                    Ok::<_, std::convert::Infallible>(
                        Response::builder()
                            .status(307)
                            .header("location", "/never")
                            .header("set-cookie", "private-marker")
                            .body(Body::from("private-marker"))
                            .unwrap(),
                    )
                });
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(stream), service)
                .await;
        };
        let serve_h3 = async {
            let conn = peer.accept().await.unwrap().await.unwrap();
            let mut driver =
                h3::server::Connection::<_, bytes::Bytes>::new(h3_quinn::Connection::new(conn))
                    .await
                    .unwrap();
            let (request, mut stream) = driver
                .accept()
                .await
                .unwrap()
                .unwrap()
                .resolve_request()
                .await
                .unwrap();
            assert_eq!(request.uri().path(), "/news");
            stream
                .send_response(Response::builder().status(429).body(()).unwrap())
                .await
                .unwrap();
            stream
                .send_data(bytes::Bytes::from_static(b"private-marker"))
                .await
                .unwrap();
            stream.finish().await.unwrap();
            let _ = driver.accept().await;
        };
        let report = tokio::select! {
            report = Box::pin(client.after_dns(&page, 2, Ok(addr))) => report,
            _ = Box::pin(async { tokio::join!(serve_tcp, serve_h3); std::future::pending::<()>().await }) => unreachable!(),
        };
        peer.close(0u32.into(), b"");
        assert!(
            !serde_json::to_string(&report)
                .unwrap()
                .contains("private-marker")
        );
        let (tcp, h3) = (report.tcp.unwrap(), report.h3.unwrap());
        assert_eq!(
            (tcp.status, tcp.version, tcp.error),
            (Some(307), Some("h2"), None)
        );
        assert_eq!(
            (h3.status, h3.version, h3.error, h3.tls_ms),
            (Some(429), Some("h3"), None, None)
        );
    }
}
