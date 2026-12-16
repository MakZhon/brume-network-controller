use super::{
    attempt::{Attempt, Limits, Stop},
    driver,
    probe::{
        self, Budget, FIRST, HANDSHAKE, IDLE, MEDIA_SIZE, Phase, Problem, Progress, Reading, Target,
    },
    quic::{self, Pair},
    server::{self, BLOCK, Mode, WATCHDOG},
    tls::{self, Case},
};
use axum::http::{HeaderMap, Version, header::LOCATION};
use brume_controller::health::{
    CheckId, Cycle, Event, Failure, Outcome, Protocol, Raw, Series, ServiceId, UnknownReason,
};
use bytes::Bytes;
use h3::error::Code;
use http_body_util::BodyExt;
use std::{future::pending, net::UdpSocket};
use tokio::{sync::oneshot, time::timeout};

#[derive(Clone, Copy, Debug)]
pub(super) enum Fixture {
    Reply(Mode),
    EarlyHints(Mode),
    Length(&'static str),
    Silent,
    StopRequest,
    ResetBefore(Code),
    ResetAfter,
    Close,
    NoFin,
    TrailersNoFin,
    Trailers,
    EmptyNoFin,
    EmptyThenData(usize),
    Cancel,
}

use Fixture::*;

async fn serve(
    pair: &Pair,
    target: Target,
    fixture: Fixture,
    prefix: oneshot::Receiver<()>,
    calls: &mut usize,
) {
    let incoming = pair.server.accept().await.unwrap();
    assert_eq!(incoming.remote_address(), pair.client.local_addr().unwrap());
    if matches!(fixture, Silent) {
        return pending().await;
    }
    let Ok(conn) = incoming.await else { return }; // TLS rejection
    let data = quic::handshake(&conn);
    assert_eq!(data.protocol.as_deref(), Some(b"h3".as_slice()));
    assert_eq!(data.server_name.as_deref(), Some(tls::NAME));
    if matches!(fixture, StopRequest) {
        // A tiny receive window holds the GET mid-HEADERS. Drain the
        // client's first unidirectional stream so SETTINGS can complete.
        let mut control = conn.accept_uni().await.unwrap();
        let drain = async { while control.read_chunk(1024, true).await.unwrap().is_some() {} };
        let (_response, mut request) = tokio::select! {
            stream = conn.accept_bi() => stream.unwrap(),
            () = drain => panic!("control stream ended before GET"),
        };
        request
            .stop(Code::H3_REQUEST_CANCELLED.value().try_into().unwrap())
            .unwrap();
        return pending().await;
    }
    let mut driver =
        h3::server::Connection::<_, Bytes>::new(h3_quinn::Connection::new(conn.clone()))
            .await
            .unwrap();
    let resolver = driver.accept().await.unwrap().unwrap();
    let (request, mut stream) = resolver.resolve_request().await.unwrap();
    let host = format!("{}:{}", tls::NAME, pair.server.local_addr().unwrap().port());
    server::check_get(&request, &host, target, Version::HTTP_3);
    *calls += 1;
    let respond = async {
        if let ResetBefore(code) = fixture {
            stream.stop_stream(code);
            return pending().await;
        }
        let mode = match fixture {
            EarlyHints(mode) => {
                for _ in 0..2 {
                    let hints = axum::http::Response::builder()
                        .status(103)
                        .body(())
                        .unwrap();
                    stream.send_response(hints).await.unwrap();
                }
                mode
            }
            Reply(mode) => mode,
            ResetAfter | Close | Cancel => Mode::Short,
            EmptyNoFin => Mode::HeadersOnly,
            _ => Mode::Normal,
        };
        let (mut parts, mut body) = server::reply(target, mode).await.into_parts();
        if let Length(value) = fixture {
            parts
                .headers
                .insert(axum::http::header::CONTENT_LENGTH, value.parse().unwrap());
        }
        if let Mode::Redirect(addr) = mode {
            parts
                .headers
                .insert(LOCATION, format!("https://{addr}/trap").parse().unwrap());
        }
        stream
            .send_response(axum::http::Response::from_parts(parts, ()))
            .await
            .unwrap();
        if let EmptyThenData(split) = fixture {
            assert_eq!(target, Target::Api);
            let mut data = body.collect().await.unwrap().to_bytes();
            if split != 0 {
                stream.send_data(data.split_to(split)).await.unwrap();
            }
            stream.send_data(Bytes::new()).await.unwrap();
            stream.send_data(data).await.unwrap();
            stream.finish().await.unwrap();
            return pending().await;
        }
        if matches!(fixture, EmptyNoFin) {
            stream.send_data(Bytes::new()).await.unwrap();
            return pending().await;
        }
        while let Some(frame) = body.frame().await {
            stream
                .send_data(frame.unwrap().into_data().unwrap())
                .await
                .unwrap();
        }
        match fixture {
            ResetAfter | Close => {
                prefix
                    .await
                    .expect("client must have validated the first block");
                if matches!(fixture, ResetAfter) {
                    stream.stop_stream(Code::H3_REQUEST_CANCELLED);
                } else {
                    conn.close(Code::H3_INTERNAL_ERROR.value().try_into().unwrap(), b"");
                }
            }
            TrailersNoFin | Trailers => {
                let mut trailers = HeaderMap::new();
                trailers.insert("x-lab", "end".parse().unwrap());
                stream.send_trailers(trailers).await.unwrap();
                if matches!(fixture, Trailers) {
                    stream.finish().await.unwrap();
                }
            }
            NoFin | Cancel => {}
            _ => stream.finish().await.unwrap(),
        }
        // Keep the stream alive (Drop can send FIN) and keep driving H3.
        pending::<()>().await
    };
    tokio::select! {
        () = respond => unreachable!(),
        second = driver.accept() => assert!(!matches!(second, Ok(Some(_))), "second request"),
    }
}

async fn attempt(case: Case, target: Target, fixture: Fixture) -> Option<Reading> {
    let limits = Limits {
        cancel_on_prefix: matches!(fixture, Cancel),
        ..Limits::default()
    };
    match exchange(case, target, fixture, limits).await.1 {
        Attempt::Finished(r) => Some(r),
        Attempt::Interrupted {
            reason: Stop::Cancelled,
            ..
        } => None,
        other => panic!("unexpected interruption: {other:?}"),
    }
}

pub(super) async fn exchange(
    case: Case,
    target: Target,
    fixture: Fixture,
    limits: Limits,
) -> (u16, Attempt) {
    let run = driver::run(async |scope| {
        let window = matches!(fixture, StopRequest).then_some(8);
        let pair = Pair::bind(case, scope, window);
        let bound = pair.server.local_addr().unwrap();
        let (signal, validated) = oneshot::channel();
        let mut calls = 0;
        let report = {
            let mut client = Box::pin(pair.read(bound, target, signal, limits));
            let peer = Box::pin(serve(&pair, target, fixture, validated, &mut calls));
            tokio::select! {
                result = &mut client => result,
                () = peer => client.await,
            }
            .expect("owned address")
        };
        let handshakes = pair.client.stats().outgoing_handshakes;
        pair.close().await;
        if matches!(
            &report,
            Attempt::Interrupted {
                reason: Stop::BudgetExpired,
                ..
            }
        ) {
            assert!(handshakes <= 1 && calls <= 1);
        } else {
            assert_eq!(handshakes, 1);
            assert_eq!(
                calls,
                usize::from(case == Case::Trusted && !matches!(fixture, Silent | StopRequest))
            );
        }
        ((bound.port(), report), pair.sockets)
    });
    let (report, sockets) = timeout(WATCHDOG, Box::pin(run)).await.expect("H3 watchdog");
    assert!(
        sockets.iter().all(|s| s.upgrade().is_none()),
        "UDP socket retained"
    );
    println!("{fixture:?}: {report:?}");
    report
}

async fn media(fixture: Fixture) -> Reading {
    let report = attempt(Case::Trusted, Target::Media, fixture)
        .await
        .unwrap();
    let p = &report.progress;
    assert_eq!(p.requested, Version::HTTP_3);
    assert_eq!((p.tcp, p.tls), (None, None));
    assert!(p.quic.is_some());
    if !matches!(fixture, Silent) {
        assert_eq!(p.tls_version, Some(rustls::ProtocolVersion::TLSv1_3));
        assert_eq!(p.alpn.as_deref(), Some("h3"));
        assert!(p.headers.is_some());
    }
    let m = report.measurement().unwrap();
    assert_eq!(m.media_bytes, Some(report.bytes() as u64));
    assert_eq!(m.http_code, p.code);
    if p.code.is_some() {
        assert_eq!(p.http_version, Some(Version::HTTP_3));
        assert_eq!(m.observed_protocol, Some(Protocol::Http3));
    } else {
        assert_eq!(
            (p.http_version, p.first, m.observed_protocol),
            (None, None, None)
        );
        assert_eq!(report.bytes(), 0);
    }
    if report.bytes() > 0 {
        let first = p.first.unwrap();
        assert!(p.quic.unwrap() + p.headers.unwrap() <= first && first <= report.elapsed);
        assert_eq!(m.ttfb_ms, Some(first.as_millis() as u32));
    } else {
        assert_eq!((p.first, m.ttfb_ms), (None, None));
    }
    report
}

async fn download() {
    let report = media(Reply(Mode::Normal)).await;
    assert_eq!(report.result, Ok(()));
    assert_eq!(report.progress.phase, Phase::Complete);
    assert_eq!(report.progress.code, Some(200));
    assert_eq!(report.bytes(), 262_144);
    assert_eq!(report.measurement().unwrap().outcome, Outcome::Pass);
}

#[tokio::test]
async fn verified_download_and_invalid_bodies() {
    download().await;
    for (mode, problem, bytes) in [
        (Mode::Corrupt, Problem::WrongContent, MEDIA_SIZE),
        (Mode::Short, Problem::ShortBody, BLOCK),
        (Mode::Oversize, Problem::TooLarge, MEDIA_SIZE + 1),
    ] {
        let r = media(Reply(mode)).await;
        assert_eq!(r.progress.code, Some(200));
        assert_eq!(r.result, Err(problem));
        assert_eq!(r.bytes(), bytes);
        assert_eq!(
            r.measurement().unwrap().outcome,
            Outcome::Fail(Failure::Unspecified)
        );
    }
}

#[tokio::test]
async fn early_hints_wait_for_the_final_status() {
    let r = media(EarlyHints(Mode::Normal)).await;
    assert_eq!(r.result, Ok(()));
    assert_eq!(r.progress.code, Some(200));
    assert_eq!(r.bytes(), MEDIA_SIZE);
    assert_eq!(r.measurement().unwrap().outcome, Outcome::Pass);

    let r = media(EarlyHints(Mode::Unavailable)).await;
    assert_eq!(r.result, Err(Problem::Status));
    assert_eq!(r.progress.code, Some(503));
}

#[tokio::test]
async fn early_hints_alone_are_not_final_headers() {
    let r = media(EarlyHints(Mode::NoHeaders)).await;
    assert_eq!(r.result, Err(Problem::FirstResponse));
    assert_eq!(r.progress.phase, Phase::Headers);
    assert_eq!(r.progress.code, None);
    assert_eq!(
        r.measurement().unwrap().outcome,
        Outcome::Fail(Failure::Timeout)
    );
}

#[tokio::test]
async fn declared_length_must_match_complete_data() {
    let r = media(Length("262144")).await;
    assert_eq!(r.result, Ok(()));
    for size in ["262143", "262145"] {
        let r = media(Length(size)).await;
        assert_eq!(r.progress.code, Some(200));
        assert_eq!(r.bytes(), MEDIA_SIZE);
        assert_eq!(
            r.measurement().unwrap().outcome,
            Outcome::Fail(Failure::Unspecified)
        );
        assert_eq!(r.result, Err(Problem::InvalidLength));
    }
}

#[tokio::test]
async fn invalid_length_cannot_pass_even_with_valid_content() {
    for size in ["xyz", "262144, 7"] {
        let r = media(Length(size)).await;
        assert_eq!(r.progress.code, Some(200));
        assert_eq!(
            r.measurement().unwrap().outcome,
            Outcome::Fail(Failure::Unspecified)
        );
        assert_eq!(r.result, Err(Problem::InvalidLength));
    }
}

#[tokio::test]
async fn empty_data_followed_by_payload_must_not_vote_for_an_outage() {
    for split in [0, 3] {
        let r = attempt(Case::Trusted, Target::Api, EmptyThenData(split))
            .await
            .unwrap();
        assert_eq!(r.progress.code, Some(200));
        match r.result {
            // A future h3 release may expose the complete sequence correctly.
            Ok(()) => assert_eq!(r.measurement().unwrap().outcome, Outcome::Pass),
            Err(Problem::AmbiguousH3End) => {
                assert_eq!(r.bytes(), split);
                assert_eq!(r.progress.first.is_some(), split > 0);
                assert_eq!(r.measurement(), None);
            }
            Err(other) => panic!("unexpected failure on valid DATA: {other:?}"),
        }
    }
}

#[tokio::test]
async fn handshake_rejections_do_not_vote() {
    use rustls::AlertDescription::*;
    let local = |alert: rustls::AlertDescription| {
        Problem::LocalQuicHandshake(quinn::TransportErrorCode::crypto(alert.into()).into())
    };
    for (case, expected) in [
        (Case::OtherCa, local(UnknownCA)),
        (Case::WrongName, local(BadCertificate)),
        (
            Case::DisjointAlpn,
            Problem::PeerQuicHandshake(
                quinn::TransportErrorCode::crypto(NoApplicationProtocol.into()).into(),
            ),
        ),
    ] {
        let r = attempt(case, Target::Media, Reply(Mode::Normal))
            .await
            .unwrap();
        assert_eq!(r.result, Err(expected));
        assert_eq!(r.progress.phase, Phase::Quic);
        assert_eq!(r.measurement(), None);
        let p = &r.progress;
        assert_eq!(
            (p.alpn.as_ref(), p.headers, p.http_version, p.code, p.first),
            (None, None, None, None, None)
        );
        assert_eq!(r.bytes(), 0);
    }
}

#[tokio::test]
async fn wrong_port_and_redirect_send_nothing_to_trap() {
    let trap = UdpSocket::bind("127.0.0.1:0").unwrap();
    trap.set_nonblocking(true).unwrap();
    let other = trap.local_addr().unwrap();
    timeout(
        WATCHDOG,
        driver::run(async |scope| {
            let pair = Pair::bind(Case::Trusted, scope, None);
            let (signal, _) = oneshot::channel();
            assert!(
                pair.read(other, Target::Media, signal, Limits::default())
                    .await
                    .is_none()
            );
            assert_eq!(pair.client.stats().outgoing_handshakes, 0);
            pair.close().await;
        }),
    )
    .await
    .unwrap();
    for (mode, status) in [(Mode::Redirect(other), 307), (Mode::Unavailable, 503)] {
        let r = media(Reply(mode)).await;
        assert_eq!(r.result, Err(Problem::Status));
        assert_eq!(r.progress.code, Some(status));
        assert_eq!(
            r.measurement().unwrap().outcome,
            Outcome::Fail(Failure::Unspecified)
        );
    }
    assert_eq!(
        trap.recv(&mut [0]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn stop_sending_during_request_is_not_a_response_reset() {
    let r = media(StopRequest).await;
    assert_eq!(
        r.result,
        Err(Problem::RequestStopped(Code::H3_REQUEST_CANCELLED))
    );
    assert_eq!(r.progress.phase, Phase::HttpSetup);
    assert_eq!(r.progress.code, None);
    assert_eq!(
        r.measurement().unwrap().outcome,
        Outcome::Fail(Failure::Unspecified)
    );
}

#[tokio::test]
async fn response_reset_before_headers_and_after_prefix_vs_connection_close() {
    for code in [Code::H3_REQUEST_REJECTED, Code::H3_REQUEST_CANCELLED] {
        let r = media(ResetBefore(code)).await;
        assert_eq!(r.result, Err(Problem::ResponseReset(code)));
        assert_eq!(r.progress.phase, Phase::Headers);
        assert_eq!(r.progress.code, None);
        assert_eq!(
            r.measurement().unwrap().outcome,
            Outcome::Fail(Failure::Unspecified)
        );
    }
    for (fixture, reason) in [
        (
            ResetAfter,
            Problem::ResponseReset(Code::H3_REQUEST_CANCELLED),
        ),
        (
            Close,
            Problem::PeerApplicationClose(Code::H3_INTERNAL_ERROR.value()),
        ),
    ] {
        let r = media(fixture).await;
        assert_eq!(r.result, Err(reason));
        assert_eq!(r.progress.phase, Phase::Body);
        assert_eq!(r.progress.code, Some(200));
        assert_eq!(r.bytes(), BLOCK);
        assert_eq!(
            r.measurement().unwrap().outcome,
            Outcome::Fail(Failure::Unspecified)
        );
    }
}

#[tokio::test]
async fn cancellation_releases_both_sockets_before_next_download() {
    assert!(
        attempt(Case::Trusted, Target::Media, Cancel)
            .await
            .is_none()
    );
    download().await;
}

#[tokio::test]
async fn deadlines_cover_connect_headers_first_idle_and_slow_body() {
    for (fixture, phase, reason, status) in [
        (Silent, Phase::Quic, Problem::ConnectTimeout, None),
        (
            Reply(Mode::NoHeaders),
            Phase::Headers,
            Problem::FirstResponse,
            None,
        ),
        (
            Reply(Mode::HeadersOnly),
            Phase::FirstBody,
            Problem::FirstBody,
            Some(200),
        ),
        (EmptyNoFin, Phase::FirstBody, Problem::FirstBody, Some(200)),
        (Reply(Mode::Stall), Phase::Body, Problem::Idle, Some(200)),
    ] {
        let r = media(fixture).await;
        assert_eq!(r.result, Err(reason));
        assert_eq!(r.progress.phase, phase);
        assert_eq!(r.progress.code, status);
        let failure = if reason == Problem::Idle {
            Failure::Stall
        } else {
            Failure::Timeout
        };
        assert_eq!(r.measurement().unwrap().outcome, Outcome::Fail(failure));
        match reason {
            Problem::Idle => assert_eq!(r.bytes(), BLOCK),
            _ => assert_eq!(r.bytes(), 0),
        }
    }

    // A real producer scheduled every 50 ms can miss an entire idle window.
    // The last nonempty read determines which clock must expire first.
    let slow = media(Reply(Mode::Slow)).await;
    check_slow_body(&slow);
}

fn check_slow_body(r: &Reading) {
    assert_eq!(r.progress.phase, Phase::Body);
    assert_eq!(r.progress.code, Some(200));
    assert!((1..MEDIA_SIZE).contains(&r.bytes()));
    let last = r.progress.last_data.expect("nonempty body");
    assert!(r.progress.first.unwrap() <= last);
    let idle_by = last + IDLE;
    let (due, problem, failure) = if idle_by < quic::TOTAL {
        (idle_by, Problem::Idle, Failure::Stall)
    } else {
        assert!(r.bytes() > BLOCK);
        (quic::TOTAL, Problem::Deadline, Failure::Timeout)
    };
    assert!(r.elapsed >= due);
    assert_eq!(r.result, Err(problem));
    assert_eq!(r.measurement().unwrap().outcome, Outcome::Fail(failure));
}

#[tokio::test(start_paused = true)]
async fn slow_h3_body_uses_the_earlier_clock_even_with_buffered_data() {
    use futures_util::{FutureExt, stream};
    use tokio::time::{Duration, advance};

    // Last block at 1000, 1050 or 1200 ms. Idle expires at 1250,
    // 1300 or 1450 ms. The total deadline wins a tie at 1300 ms.
    for (last_ms, expected_ms, expected) in [
        (1000, 1250, Problem::Idle),
        (1050, 1300, Problem::Deadline),
        (1200, 1300, Problem::Deadline),
    ] {
        let budget = Budget::phased(quic::TOTAL);
        let mut p = Progress::new(Version::HTTP_3);
        p.http_version = Some(Version::HTTP_3);
        p.code = Some(200);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let chunks = stream::poll_fn(move |cx| rx.poll_recv(cx));
        let (signal, _) = oneshot::channel();
        let result = {
            let mut read = std::pin::pin!(probe::consume(
                chunks,
                Target::Media,
                budget,
                &mut p,
                signal,
                BLOCK
            ));
            for (i, ms) in [0, 200, 400, 600, 800, 1000, last_ms]
                .into_iter()
                .enumerate()
            {
                advance(Duration::from_millis(ms) - budget.start.elapsed()).await;
                let data = (i * BLOCK..(i + 1) * BLOCK).map(probe::reference).collect();
                tx.try_send(Ok(data)).unwrap();
                assert!(read.as_mut().now_or_never().is_none());
            }
            advance(Duration::from_millis(expected_ms - last_ms)).await;
            tx.try_send(Ok(Bytes::from(vec![probe::reference(7 * BLOCK)])))
                .unwrap();
            drop(tx);
            read.await
        };
        let report = budget.finish(Target::Media, p, result);
        assert_eq!(report.result, Err(expected));
        assert_eq!(
            report.progress.last_data,
            Some(Duration::from_millis(last_ms))
        );
        assert_eq!(report.bytes(), 7 * BLOCK);
        check_slow_body(&report);
    }
}

#[tokio::test]
async fn full_size_without_fin_hits_idle_deadline_even_with_trailers() {
    let complete = media(Trailers).await;
    assert_eq!(complete.result, Ok(()));
    assert_eq!(complete.bytes(), MEDIA_SIZE);
    for fixture in [NoFin, TrailersNoFin] {
        let r = media(fixture).await;
        assert_eq!(r.result, Err(Problem::Idle));
        assert_eq!(r.progress.phase, Phase::Body);
        assert_eq!(r.progress.code, Some(200));
        assert_eq!(r.bytes(), MEDIA_SIZE);
        assert_eq!(
            r.measurement().unwrap().outcome,
            Outcome::Fail(Failure::Stall)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn ready_at_phase_or_total_deadline_never_passes() {
    use futures_util::{FutureExt, stream};
    use tokio::time::advance;

    for (limit, problem) in [
        (HANDSHAKE, Problem::ConnectTimeout),
        (FIRST, Problem::FirstResponse),
        (FIRST, Problem::FirstBody),
        (IDLE, Problem::Idle),
    ] {
        for tied in [false, true] {
            let budget = Budget::phased(quic::TOTAL);
            if tied {
                advance(quic::TOTAL - limit).await;
            }
            let (tx, rx) = oneshot::channel();
            let mut ready =
                std::pin::pin!(budget.before(tokio::time::Instant::now() + limit, problem, rx));
            assert!(ready.as_mut().now_or_never().is_none());
            advance(limit).await;
            tx.send(()).unwrap();
            assert_eq!(
                ready.await.unwrap_err(),
                if tied { Problem::Deadline } else { problem }
            );
        }
    }

    // The full reference is already validated. Hold FIN while the reader
    // is unscheduled; an empty chunk cannot buy another idle interval.
    for tied in [false, true] {
        let budget = Budget::phased(quic::TOTAL);
        if tied {
            advance(quic::TOTAL - IDLE).await;
        }
        let mut p = Progress::new(Version::HTTP_3);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let chunks = stream::poll_fn(move |cx| rx.poll_recv(cx));
        let (signal, _) = oneshot::channel();
        tx.try_send(Ok((0..MEDIA_SIZE).map(probe::reference).collect()))
            .unwrap();
        let result = {
            let mut body = std::pin::pin!(probe::consume(
                chunks,
                Target::Media,
                budget,
                &mut p,
                signal,
                BLOCK
            ));
            assert!(body.as_mut().now_or_never().is_none());
            advance(IDLE / 2).await;
            tx.try_send(Ok(Bytes::new())).unwrap();
            assert!(body.as_mut().now_or_never().is_none());
            advance(IDLE / 2).await;
            drop(tx);
            body.await
        };
        let r = budget.finish(Target::Media, p, result);
        assert_eq!(r.bytes(), MEDIA_SIZE);
        assert_eq!(
            r.result,
            Err(if tied {
                Problem::Deadline
            } else {
                Problem::Idle
            })
        );
    }
    let budget = Budget::phased(quic::TOTAL);
    advance(quic::TOTAL).await;
    let late = budget.finish(Target::Media, Progress::new(Version::HTTP_3), Ok(()));
    assert_eq!(late.result, Err(Problem::Deadline));
}

async fn cycle(listener: &tokio::net::TcpListener, seq: u64, video: Reading) -> Cycle {
    let mut cycle = super::controlled_cycle(listener, seq, Mode::Normal).await;
    for (check, report) in [
        (
            CheckId::WebQuic,
            attempt(Case::Trusted, Target::Page, Reply(Mode::Normal))
                .await
                .unwrap(),
        ),
        (
            CheckId::ApiQuic,
            attempt(Case::Trusted, Target::Api, Reply(Mode::Normal))
                .await
                .unwrap(),
        ),
        (CheckId::VideoQuic, video),
    ] {
        if let Some(m) = report.measurement() {
            cycle.checks.insert((ServiceId::Youtube, check), m);
        }
    }
    cycle
}

#[tokio::test]
async fn only_video_quic_opens_and_recovers_on_the_same_id() {
    let listener = server::bind().await;
    super::check_recovery(Protocol::Http3, Failure::Unspecified, async |seq| {
        let r = if seq <= 3 {
            let r = media(ResetAfter).await;
            assert_eq!(
                r.result,
                Err(Problem::ResponseReset(Code::H3_REQUEST_CANCELLED))
            );
            r
        } else {
            media(Reply(Mode::Normal)).await
        };
        cycle(&listener, seq, r).await
    })
    .await;
}

#[tokio::test]
async fn missing_trust_and_measured_failure_without_version_are_distinct() {
    let listener = server::bind().await;
    let mut model = super::monitor();
    let rejected = attempt(Case::OtherCa, Target::Media, Reply(Mode::Normal))
        .await
        .unwrap();
    let timeout = media(Reply(Mode::NoHeaders)).await;
    let sample = timeout.measurement().unwrap();
    assert_eq!(sample.observed_protocol, None);
    for (seq, video, raw, expected) in [
        (1, rejected, None, Outcome::Unknown(UnknownReason::Missing)),
        (2, timeout, Some(sample), Outcome::Fail(Failure::Timeout)),
    ] {
        let input = cycle(&listener, seq, video).await;
        assert!(
            model
                .apply(input.observed_at, Event::Cycle(input))
                .unwrap()
                .is_empty()
        );
        let rows = &model.snapshot().streams[&super::stream()].series;
        let row = &rows[&Series::Service(ServiceId::Youtube, CheckId::VideoQuic)];
        assert_eq!(row.latest.unwrap().raw, Raw::Service(raw));
        assert_eq!(row.latest.unwrap().assessed, expected);
    }
}
