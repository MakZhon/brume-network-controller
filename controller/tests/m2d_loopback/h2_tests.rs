use super::{
    driver,
    probe::{self, MEDIA_SIZE, Phase, Problem, Reading, Target, Transport::TlsTcp},
    server::{self, BLOCK, Mode, WATCHDOG, bind, via},
    tls::{Case, Http, Lab},
    video_recovery,
};
use axum::http::Version;
use brume_controller::health::{Failure, Outcome, Protocol};
use tokio::{net::TcpListener, sync::oneshot, time::timeout};

fn confirmed(report: &Reading) {
    let p = &report.progress;
    assert_eq!(p.requested, Version::HTTP_2);
    assert!(p.tls_version.is_some());
    assert_eq!(p.alpn.as_deref(), Some("h2"));
    assert_eq!(p.http_version, Some(Version::HTTP_2));
    assert_eq!(p.code, Some(200));
    assert_eq!(
        report.measurement().unwrap().observed_protocol,
        Some(Protocol::Http2)
    );
}

async fn download(listener: &TcpListener, lab: &Lab) {
    let report = via(listener, Target::Media, Mode::Normal, TlsTcp(lab)).await;
    confirmed(&report);
    assert_eq!(report.result, Ok(()));
    assert_eq!(report.progress.phase, Phase::Complete);
    let m = report.measurement().unwrap();
    assert_eq!(m.outcome, Outcome::Pass);
    assert_eq!(m.media_bytes, Some(262_144));
    let p = &report.progress;
    let first = p.first.unwrap();
    assert!(p.tcp.unwrap() + p.tls.unwrap() + p.headers.unwrap() <= first);
    assert!(first <= report.elapsed);
    assert_eq!(m.ttfb_ms, Some(first.as_millis() as u32));
}

#[tokio::test]
async fn h2_requires_alpn_and_trust_without_http11_fallback() {
    let listener = bind().await;
    for (case, reason) in [
        (Case::DisjointAlpn, Problem::NoCommonAlpn),
        (Case::MissingAlpn, Problem::MissingAlpn),
        (Case::OtherCa, Problem::UntrustedCa),
        (Case::WrongName, Problem::WrongName),
        (Case::Expired, Problem::Expired),
    ] {
        let lab = Lab::with_http(case, Http::H2);
        let report = via(&listener, Target::Media, Mode::Normal, TlsTcp(&lab)).await;
        assert_eq!(report.result, Err(reason));
        let p = &report.progress;
        assert_eq!(p.phase, Phase::Tls);
        assert_eq!(p.requested, Version::HTTP_2);
        assert_eq!(p.alpn, None);
        assert_eq!(p.headers, None);
        assert_eq!((p.http_version, p.code, p.first), (None, None, None));
        assert_eq!(report.measurement(), None);
    }
    let h1 = Lab::new(Case::Trusted);
    let report = via(&listener, Target::Media, Mode::Normal, TlsTcp(&h1)).await;
    assert_eq!(report.progress.alpn.as_deref(), Some("http/1.1"));
    assert_eq!(report.progress.http_version, Some(Version::HTTP_11));
    assert_eq!(report.bytes(), MEDIA_SIZE);
    let m = report.measurement().unwrap();
    assert_eq!(m.outcome, Outcome::Pass);
    assert_eq!(m.observed_protocol, Some(Protocol::Tcp));
    download(&listener, &Lab::with_http(Case::Trusted, Http::H2)).await;
}

#[tokio::test]
async fn tcp_interruption_and_h2_without_headers_only_confirm_tcp() {
    let listener = bind().await;
    let lab = Lab::with_http(Case::Trusted, Http::H2);
    for mode in [Mode::CloseAfterHello, Mode::NoHeaders] {
        let report = via(&listener, Target::Media, mode, TlsTcp(&lab)).await;
        let p = &report.progress;
        assert_eq!((p.http_version, p.code, p.first), (None, None, None));
        let m = report.measurement().unwrap();
        assert_eq!(m.observed_protocol, Some(Protocol::Tcp));
        assert_eq!(m.media_bytes, Some(0));
        if mode == Mode::CloseAfterHello {
            assert!(matches!(report.result, Err(Problem::TlsInterrupted(_))));
            assert_eq!(p.phase, Phase::Tls);
            assert_eq!(
                (p.tls_version, p.alpn.as_deref(), p.headers),
                (None, None, None)
            );
            assert_eq!(m.outcome, Outcome::Fail(Failure::Unspecified));
        } else {
            assert_eq!(p.alpn.as_deref(), Some("h2"));
            assert!(p.headers.is_some());
            assert_eq!(report.result, Err(Problem::FirstResponse));
            assert_eq!(p.phase, Phase::Headers);
            assert_eq!(m.outcome, Outcome::Fail(Failure::Timeout));
        }
    }
}

#[tokio::test]
async fn h2_checks_bytes_even_after_200() {
    let listener = bind().await;
    let lab = Lab::with_http(Case::Trusted, Http::H2);
    for (mode, reason, bytes) in [
        (Mode::Corrupt, Problem::WrongContent, MEDIA_SIZE),
        (Mode::Short, Problem::ShortBody, BLOCK),
        (Mode::Oversize, Problem::TooLarge, MEDIA_SIZE + 1),
    ] {
        let report = via(&listener, Target::Media, mode, TlsTcp(&lab)).await;
        confirmed(&report);
        assert_eq!(report.result, Err(reason));
        let m = report.measurement().unwrap();
        assert_eq!(m.media_bytes, Some(bytes as u64));
        assert!(m.ttfb_ms.is_some());
        assert_eq!(m.outcome, Outcome::Fail(Failure::Unspecified));
    }
}

#[tokio::test]
async fn h2_deadlines_keep_only_observed_data() {
    let listener = bind().await;
    let lab = Lab::with_http(Case::Trusted, Http::H2);
    for (mode, reason, failure) in [
        (Mode::HeadersOnly, Problem::FirstBody, Failure::Timeout),
        (Mode::EmptyData, Problem::FirstBody, Failure::Timeout),
        (Mode::Stall, Problem::Idle, Failure::Stall),
        (Mode::Slow, Problem::Deadline, Failure::Timeout),
    ] {
        let report = via(&listener, Target::Media, mode, TlsTcp(&lab)).await;
        confirmed(&report);
        assert_eq!(report.result, Err(reason));
        let m = report.measurement().unwrap();
        assert_eq!(m.outcome, Outcome::Fail(failure));
        assert_eq!(m.ttfb_ms.is_some(), reason != Problem::FirstBody);
        assert_eq!(
            report.progress.phase,
            if reason == Problem::FirstBody {
                Phase::FirstBody
            } else {
                Phase::Body
            }
        );
        assert_eq!(m.media_bytes, Some(report.bytes() as u64));
        match mode {
            Mode::Stall => assert_eq!(report.bytes(), BLOCK),
            Mode::Slow => assert!((BLOCK + 1..MEDIA_SIZE).contains(&report.bytes())),
            _ => assert_eq!(report.bytes(), 0),
        }
    }
}

#[tokio::test]
async fn remote_reset_before_headers_keeps_reason_without_claiming_http_response() {
    let lab = Lab::with_http(Case::Trusted, Http::H2);
    let listener = bind().await;
    for reason in [h2::Reason::CANCEL, h2::Reason::REFUSED_STREAM] {
        let mode = Mode::ResetBeforeHeaders(reason);
        let report = via(&listener, Target::Media, mode, TlsTcp(&lab)).await;
        assert_eq!(report.result, Err(Problem::StreamReset(reason)));
        let p = &report.progress;
        assert_eq!(p.phase, Phase::Headers);
        assert_eq!(p.alpn.as_deref(), Some("h2"));
        assert_eq!((p.http_version, p.code, p.first), (None, None, None));
        let m = report.measurement().unwrap();
        assert_eq!(m.observed_protocol, Some(Protocol::Tcp));
        assert_eq!(m.outcome, Outcome::Fail(Failure::Unspecified));
        assert_eq!(
            (m.http_code, m.ttfb_ms, m.media_bytes),
            (None, None, Some(0))
        );
    }
}

#[tokio::test]
async fn remote_rst_stream_is_distinct_from_tcp_reset_after_first_data() {
    let lab = Lab::with_http(Case::Trusted, Http::H2);
    let listener = bind().await;
    for (mode, reason) in [
        (Mode::ResetStream, Problem::StreamReset(h2::Reason::CANCEL)),
        (Mode::TcpReset, Problem::BrokenBody),
    ] {
        let report = via(&listener, Target::Media, mode, TlsTcp(&lab)).await;
        confirmed(&report);
        assert_eq!(report.result, Err(reason));
        assert_eq!(report.progress.phase, Phase::Body);
        let m = report.measurement().unwrap();
        assert_eq!(m.outcome, Outcome::Fail(Failure::Unspecified));
        assert_eq!(m.media_bytes, Some(BLOCK as u64));
        assert!(m.ttfb_ms.unwrap() <= m.duration_ms.unwrap());
    }
}

#[tokio::test]
async fn cancellation_stops_h2_driver_and_handler_before_next_download() {
    let listener = bind().await;
    let lab = Lab::with_http(Case::Trusted, Http::H2);
    let transport = TlsTcp(&lab);
    let (first, received) = oneshot::channel();
    let (release, stop) = oneshot::channel();
    let client = driver::run(async |exec| {
        let addr = listener.local_addr().unwrap();
        tokio::select! {
            result = probe::read_scoped(&listener, addr, Target::Media, transport, first, exec) =>
                panic!("probe finished before cancellation: {result:?}"),
            signal = received => signal.unwrap(),
        }
        release.send(()).unwrap();
    });
    let server = server::serve(&listener, Mode::Stall, transport, stop);
    let ((), calls) = timeout(WATCHDOG, async { tokio::join!(client, server) })
        .await
        .expect("driver, handler or TCP socket retained");
    assert_eq!(calls, 1);
    download(&listener, &lab).await;
}

#[tokio::test]
async fn stream_resets_open_only_video_and_full_h2_transfers_recover_it() {
    let lab = Lab::with_http(Case::Trusted, Http::H2);
    video_recovery(TlsTcp(&lab), Mode::ResetStream, Failure::Unspecified).await;
}
