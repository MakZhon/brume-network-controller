use super::{
    VIDEO, cycle_via, monitor,
    probe::{self, MEDIA_SIZE, Problem, Reading, Target, Transport::TlsTcp},
    server::{self, BLOCK, Mode, WATCHDOG, bind, via},
    stream,
    tls::{self, Case, Lab},
};
use axum::http::Version;
use brume_controller::health::{
    CheckId, Event, Failure, Outcome, Protocol, Raw, Series, ServiceId, Status, UnknownReason,
};
use rustls::ProtocolVersion;
use tokio::{net::TcpListener, sync::oneshot, time::timeout};

fn confirmed(report: &Reading) {
    let p = &report.progress;
    assert!(matches!(
        p.tls_version,
        Some(ProtocolVersion::TLSv1_2 | ProtocolVersion::TLSv1_3)
    ));
    assert_eq!(p.alpn.as_deref(), Some("http/1.1"));
}

async fn full_download(listener: &TcpListener, lab: &Lab) {
    let report = via(listener, Target::Media, Mode::Normal, TlsTcp(lab)).await;
    assert_eq!(report.result, Ok(()));
    confirmed(&report);
    let p = &report.progress;
    assert_eq!(p.http_version, Some(Version::HTTP_11));
    assert_eq!(p.code, Some(200));
    assert_eq!(report.bytes(), 262144);
    let first = p.first.unwrap();
    assert!(p.tcp.unwrap() + p.tls.unwrap() + p.headers.unwrap() <= first);
    assert!(first <= report.elapsed);
    let m = report.measurement().unwrap();
    assert_eq!(m.ttfb_ms, Some(first.as_millis() as u32));
    assert_eq!(m.observed_protocol, Some(Protocol::Tcp));
    assert_eq!(m.outcome, Outcome::Pass);
}

#[tokio::test]
async fn trusted_chain_and_http11_still_require_valid_content() {
    let listener = bind().await;
    let lab = Lab::new(Case::Trusted);
    full_download(&listener, &lab).await;
    for (mode, reason, bytes, failure) in [
        (
            Mode::Corrupt,
            Problem::WrongContent,
            MEDIA_SIZE,
            Failure::Unspecified,
        ),
        (
            Mode::Oversize,
            Problem::TooLarge,
            MEDIA_SIZE + 1,
            Failure::Unspecified,
        ),
        (Mode::Stall, Problem::Idle, BLOCK, Failure::Stall),
    ] {
        let report = via(&listener, Target::Media, mode, TlsTcp(&lab)).await;
        confirmed(&report);
        assert_eq!(report.result, Err(reason));
        let m = report.measurement().unwrap();
        assert_eq!(m.http_code, Some(200));
        assert_eq!(m.media_bytes, Some(bytes as u64));
        assert!(m.ttfb_ms.is_some());
        assert_eq!(m.outcome, Outcome::Fail(failure));
    }
}

#[tokio::test]
async fn certificate_or_alpn_rejection_stops_before_http() {
    let listener = bind().await;
    for (case, reason) in [
        (Case::OtherCa, Problem::UntrustedCa),
        (Case::WrongName, Problem::WrongName),
        (Case::Expired, Problem::Expired),
        (Case::MissingAlpn, Problem::MissingAlpn),
        (Case::DisjointAlpn, Problem::NoCommonAlpn),
    ] {
        let lab = Lab::new(case);
        let report = via(&listener, Target::Media, Mode::Normal, TlsTcp(&lab)).await;
        assert_eq!(report.result, Err(reason));
        let p = &report.progress;
        assert!(p.tcp.is_some() && p.tls.is_some());
        assert_eq!(p.tls_version.is_some(), case == Case::MissingAlpn);
        assert_eq!(p.alpn, None);
        assert_eq!(p.headers, None);
        assert_eq!(p.http_version, None);
        assert_eq!(p.code, None);
        assert_eq!(p.first, None);
        assert_eq!(report.bytes(), 0);
        assert!(report.measurement().is_none());
    }
}

#[tokio::test]
async fn negotiated_alpn_cannot_override_the_http_response_version() {
    let lab = Lab::new(Case::Trusted);
    let report = via(&bind().await, Target::Page, Mode::Http10, TlsTcp(&lab)).await;
    confirmed(&report);
    assert_eq!(report.progress.http_version, Some(Version::HTTP_10));
    assert_eq!(report.progress.code, Some(200));
    assert_eq!(report.result, Err(Problem::HttpVersion));
    assert!(report.measurement().is_none());
}

// Parse a real ClientHello without sending a ServerHello. The peer must
// close its TCP socket even though no TLS response was ever received.
async fn silent_peer(listener: &TcpListener, started: oneshot::Sender<()>) {
    let (mut socket, _) = listener.accept().await.unwrap();
    tls::read_hello(&mut socket, tls::Http::H1).await;
    started.send(()).unwrap();
    assert_eq!(socket.peek(&mut [0]).await.unwrap(), 0);
}

#[tokio::test]
async fn silent_peer_times_out_in_tls_after_tcp_connect() {
    let listener = bind().await;
    let lab = Lab::new(Case::Trusted);
    let (first, _) = oneshot::channel();
    let (started, mut hello) = oneshot::channel();
    let read = probe::read(
        &listener,
        listener.local_addr().unwrap(),
        Target::Media,
        TlsTcp(&lab),
        first,
    );
    let (report, ()) = timeout(WATCHDOG, async {
        tokio::join!(read, silent_peer(&listener, started))
    })
    .await
    .unwrap();
    hello.try_recv().unwrap();
    let report = report.unwrap();
    println!("silent TLS peer: {report:?}");
    assert_eq!(report.result, Err(Problem::TlsTimeout));
    let p = &report.progress;
    assert!(p.tls.unwrap() >= probe::HANDSHAKE);
    assert_eq!(p.tls_version, None);
    assert_eq!(p.alpn, None);
    assert_eq!(p.headers, None);
    assert_eq!(p.http_version, None);
    let m = report.measurement().unwrap();
    assert_eq!(m.observed_protocol, Some(Protocol::Tcp));
    assert_eq!(m.http_code, None);
    assert_eq!(m.ttfb_ms, None);
    assert_eq!(m.outcome, Outcome::Fail(Failure::Timeout));
}

#[tokio::test]
async fn headers_first_data_and_total_have_distinct_deadlines() {
    let listener = bind().await;
    let lab = Lab::new(Case::Trusted);
    for (mode, reason, code) in [
        (Mode::NoHeaders, Problem::FirstResponse, None),
        (Mode::HeadersOnly, Problem::FirstBody, Some(200)),
        (Mode::Slow, Problem::Deadline, Some(200)),
    ] {
        let report = via(&listener, Target::Media, mode, TlsTcp(&lab)).await;
        confirmed(&report);
        assert_eq!(report.result, Err(reason));
        let m = report.measurement().unwrap();
        assert_eq!(m.http_code, code);
        assert_eq!(m.outcome, Outcome::Fail(Failure::Timeout));
        assert_eq!(m.ttfb_ms.is_some(), mode == Mode::Slow);
        if mode == Mode::Slow {
            assert!((BLOCK + 1..MEDIA_SIZE).contains(&report.bytes()));
        } else {
            assert_eq!(report.bytes(), 0);
        }
    }
}

#[tokio::test]
async fn cancellation_during_tls_and_body_closes_socket_before_reuse() {
    let listener = bind().await;
    let lab = Lab::new(Case::Trusted);
    let transport = TlsTcp(&lab);
    for during_tls in [true, false] {
        let (first, body) = oneshot::channel();
        let (started, hello) = oneshot::channel();
        let (release, stop) = oneshot::channel();
        let reached = if during_tls { hello } else { body };
        let client = async {
            // select! drops the losing read future, including the TLS socket
            // and any Hyper driver, before the server is released.
            tokio::select! {
                result = probe::read(&listener, listener.local_addr().unwrap(), Target::Media, transport, first) =>
                    panic!("probe finished before cancellation: {result:?}"),
                signal = reached => signal.unwrap(),
            }
            if !during_tls {
                release.send(()).unwrap();
            }
        };
        let server = async {
            if during_tls {
                silent_peer(&listener, started).await;
            } else {
                assert_eq!(
                    server::serve(&listener, Mode::Stall, transport, stop).await,
                    1
                );
            }
        };
        timeout(WATCHDOG, async { tokio::join!(client, server) })
            .await
            .expect("peer did not observe EOF");
        full_download(&listener, &lab).await;
    }
}

#[tokio::test]
async fn only_media_fails_in_a_trusted_cycle() {
    let lab = Lab::new(Case::Trusted);
    let input = cycle_via(
        &bind().await,
        1,
        |target| match target {
            Target::Media => Mode::Corrupt,
            _ => Mode::Normal,
        },
        TlsTcp(&lab),
    )
    .await;
    for control in input.controls {
        assert_eq!(control.outcome, Outcome::Pass);
    }
    let mut model = monitor();
    assert!(model.apply(0, Event::Cycle(input)).unwrap().is_empty());
    let rows = &model.snapshot().streams[&stream()].series;
    for key in [
        Series::Network,
        Series::Service(ServiceId::Youtube, CheckId::WebTcp),
        Series::Service(ServiceId::Youtube, CheckId::ApiTcp),
    ] {
        assert_eq!(rows[&key].latest.unwrap().assessed, Outcome::Pass);
    }
    assert_eq!(rows[&VIDEO].status, Status::Suspect);
    assert_eq!(
        rows[&VIDEO].latest.unwrap().assessed,
        Outcome::Fail(Failure::Unspecified)
    );
    let quic = rows[&Series::Service(ServiceId::Youtube, CheckId::VideoQuic)]
        .latest
        .unwrap();
    assert_eq!(quic.assessed, Outcome::Unknown(UnknownReason::Missing));
}

#[tokio::test]
async fn untrusted_lab_cannot_vote_against_network_or_services() {
    let lab = Lab::new(Case::OtherCa);
    let input = cycle_via(&bind().await, 1, |_| Mode::Normal, TlsTcp(&lab)).await;
    assert!(input.checks.is_empty());
    for control in input.controls {
        assert_eq!(control.outcome, Outcome::Unknown(UnknownReason::Missing));
    }
    let mut model = monitor();
    assert!(model.apply(0, Event::Cycle(input)).unwrap().is_empty());
    let rows = &model.snapshot().streams[&stream()].series;
    assert_eq!(rows[&VIDEO].latest.unwrap().raw, Raw::Service(None));
    for row in rows.values() {
        assert_eq!(
            row.latest.unwrap().assessed,
            Outcome::Unknown(UnknownReason::BaselineMissing)
        );
    }
}

#[tokio::test]
async fn closing_after_client_hello_is_a_measured_media_failure() {
    let lab = Lab::new(Case::Trusted);
    let listener = bind().await;
    let mut model = monitor();
    for seq in 1..=3 {
        let input = cycle_via(
            &listener,
            seq,
            |target| match target {
                Target::Media => Mode::CloseAfterHello,
                _ => Mode::Normal,
            },
            TlsTcp(&lab),
        )
        .await;
        let media = input
            .checks
            .get(&(ServiceId::Youtube, CheckId::VideoTcp))
            .expect("lost transport error during TLS");
        assert_eq!(media.outcome, Outcome::Fail(Failure::Unspecified));
        assert_eq!(media.observed_protocol, Some(Protocol::Tcp));
        assert_eq!((media.http_code, media.ttfb_ms), (None, None));
        assert_eq!(media.media_bytes, Some(0));
        let changes = model.apply(input.observed_at, Event::Cycle(input)).unwrap();
        assert_eq!(changes.len(), usize::from(seq == 3));
    }
    let snapshot = model.snapshot();
    let rows = &snapshot.streams[&stream()].series;
    assert_eq!(rows[&VIDEO].status, Status::Degraded);
    assert!(rows[&VIDEO].active.is_some());
    for key in [
        Series::Network,
        Series::Service(ServiceId::Youtube, CheckId::WebTcp),
        Series::Service(ServiceId::Youtube, CheckId::ApiTcp),
    ] {
        assert_eq!(rows[&key].status, Status::Healthy);
    }
}
