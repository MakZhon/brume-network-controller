//! M2D: local HTTP/1.1, HTTP/2 and HTTP/3 bytes, not playback.
//! Run with `cargo test --locked --test m2d_loopback -- --nocapture` in controller/.
#[path = "../src/measure/attempt.rs"]
mod attempt;
#[path = "../src/measure/driver.rs"]
mod driver;
#[path = "../src/measure/fallback.rs"]
mod fallback;
#[path = "m2d_loopback/fallback_tests.rs"]
mod fallback_tests;
#[path = "m2d_loopback/h2_tests.rs"]
mod h2_tests;
#[path = "m2d_loopback/h3_tests.rs"]
mod h3_tests;
#[path = "../src/measure/probe.rs"]
mod probe;
#[path = "../src/measure/quic.rs"]
mod quic;
#[path = "../src/measure/server.rs"]
mod server;
#[path = "../src/measure/tls.rs"]
mod tls;
#[path = "m2d_loopback/tls_tests.rs"]
mod tls_tests;

#[path = "../src/measure/h3_peer.rs"]
mod h3_peer;
use brume_controller::health;
use brume_controller::{
    collector::{PERIOD_S, POLICY},
    health::{
        Change, CheckId, Cycle, Event, Failure, Family, Measurement, Monitor, Outcome, Path,
        Protocol, Raw, Revision, Series, ServiceId, Status, StreamKey, UnknownReason,
    },
};
use probe::{MEDIA_SIZE, Problem, Target, Transport};
use server::{BLOCK, Mode, WATCHDOG, bind, get_reading};
use std::{io::ErrorKind, sync::Arc};
use tokio::{net::TcpListener, sync::oneshot, time::timeout};

#[tokio::test]
async fn status_200_is_not_a_payload_check() {
    let listener = bind().await;
    for (target, mode, reason) in [
        (Target::Page, Mode::Stub, Problem::WrongContent),
        (Target::Page, Mode::Oversize, Problem::TooLarge),
        (Target::Api, Mode::Stub, Problem::WrongContent),
        (Target::Media, Mode::Stub, Problem::WrongContent),
        (Target::Media, Mode::Corrupt, Problem::WrongContent),
        (Target::Media, Mode::Oversize, Problem::TooLarge),
        (Target::Media, Mode::Short, Problem::ShortBody),
        (Target::Media, Mode::Cut, Problem::BrokenBody),
    ] {
        let report = get_reading(&listener, target, mode).await;
        assert_eq!(report.result, Err(reason));
        let m = report.measurement().unwrap();
        assert_eq!(m.http_code, Some(200));
        assert!(m.ttfb_ms.is_some());
        assert_eq!(m.outcome, Outcome::Fail(Failure::Unspecified));
        match mode {
            Mode::Short | Mode::Cut => assert_eq!(m.media_bytes, Some(BLOCK as u64)),
            Mode::Corrupt => assert_eq!(report.bytes(), MEDIA_SIZE),
            Mode::Oversize if target == Target::Media => assert_eq!(report.bytes(), MEDIA_SIZE + 1),
            _ => {}
        }
    }
}

#[tokio::test]
async fn no_response_and_headers_alone_time_out_without_a_stall() {
    let listener = bind().await;
    for (mode, reason, status) in [
        (Mode::NoHeaders, Problem::FirstResponse, None),
        (Mode::HeadersOnly, Problem::FirstBody, Some(200)),
    ] {
        let report = get_reading(&listener, Target::Media, mode).await;
        assert_eq!(report.result, Err(reason));
        let m = report.measurement().unwrap();
        assert_eq!(m.http_code, status);
        assert_eq!(m.media_bytes, Some(0));
        assert_eq!(m.ttfb_ms, None);
        assert_eq!(m.outcome, Outcome::Fail(Failure::Timeout));
    }
}

#[tokio::test]
async fn frequent_small_transfers_do_not_extend_the_total_deadline() {
    let report = get_reading(&bind().await, Target::Media, Mode::Slow).await;
    assert_eq!(report.result, Err(Problem::Deadline));
    assert!((BLOCK + 1..MEDIA_SIZE).contains(&report.bytes()));
    let m = report.measurement().unwrap();
    assert_eq!(m.http_code, Some(200));
    assert_eq!(m.media_bytes, Some(report.bytes() as u64));
    assert_eq!(m.outcome, Outcome::Fail(Failure::Timeout));
}

#[tokio::test]
async fn unknown_destination_and_redirect_never_reach_another_listener() {
    let listener = bind().await;
    let trap = bind().await;
    let other = trap.local_addr().unwrap();
    let lab = tls::Lab::new(tls::Case::Trusted);
    let h2 = tls::Lab::with_http(tls::Case::Trusted, tls::Http::H2);
    for transport in [
        Transport::PlainTcp,
        Transport::TlsTcp(&lab),
        Transport::TlsTcp(&h2),
    ] {
        let (tx, _) = oneshot::channel();
        assert!(
            probe::read(&listener, other, Target::Page, transport, tx)
                .await
                .is_none()
        );
        let report = server::via(&listener, Target::Page, Mode::Redirect(other), transport).await;
        assert_eq!(report.result, Err(Problem::Status));
        assert_eq!(report.measurement().unwrap().http_code, Some(307));
        if transport.http() == tls::Http::H2 {
            assert_eq!(
                report.measurement().unwrap().observed_protocol,
                Some(Protocol::Http2)
            );
        }
    }
    // Both binds are loopback-only. A connection, even if already closed by
    // the client, would be queued on the second nonblocking listener.
    assert_eq!(
        trap.into_std().unwrap().accept().unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn cancelling_after_first_data_joins_the_task_and_closes_the_socket() {
    let listener = Arc::new(bind().await);
    let bound = listener.local_addr().unwrap();
    let (first_tx, first_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let client = Arc::clone(&listener);
    let task = tokio::spawn(async move {
        probe::read(&client, bound, Target::Media, Transport::PlainTcp, first_tx).await
    });
    let cancel = async {
        first_rx.await.unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        release_tx.send(()).unwrap();
    };
    timeout(WATCHDOG, async {
        tokio::join!(
            cancel,
            server::serve(&listener, Mode::Stall, Transport::PlainTcp, release_rx)
        );
    })
    .await
    .expect("client did not close or server did not stop");
    // No listener retained by the cancelled task; reuse it for a fresh exchange.
    let listener = Arc::try_unwrap(listener).unwrap();
    assert_eq!(
        get_reading(&listener, Target::Page, Mode::Normal)
            .await
            .result,
        Ok(())
    );
}

// Test-only adapter. The YouTube keys are slots in the existing v1 catalog,
// never destinations. Both controls share the same local server.
fn stream() -> StreamKey {
    StreamKey {
        probe_id: "lab_loopback".into(),
        path: Path::Output,
        family: Family::V4,
    }
}

const VIDEO: Series = Series::Service(ServiceId::Youtube, CheckId::VideoTcp);

async fn cycle(listener: &TcpListener, seq: u64, mode: impl Fn(Target) -> Mode) -> Cycle {
    cycle_via(listener, seq, mode, Transport::PlainTcp).await
}

async fn cycle_via(
    listener: &TcpListener,
    seq: u64,
    mode: impl Fn(Target) -> Mode,
    transport: Transport<'_>,
) -> Cycle {
    let read = async |target| {
        server::via(listener, target, mode(target), transport)
            .await
            .measurement()
    };
    let controls = [read(Target::ControlA).await, read(Target::ControlB).await]
        .map(|m| m.unwrap_or_else(|| Measurement::new(Outcome::Unknown(UnknownReason::Missing))));
    let mut cycle = local_cycle(seq, controls);
    for (target, check) in [
        (Target::Page, CheckId::WebTcp),
        (Target::Api, CheckId::ApiTcp),
        (Target::Media, CheckId::VideoTcp),
    ] {
        if let Some(measured) = read(target).await {
            cycle.checks.insert((ServiceId::Youtube, check), measured);
        }
    }
    cycle
}

fn local_cycle(seq: u64, controls: [Measurement; 2]) -> Cycle {
    Cycle {
        stream: stream(),
        revision: Revision(1),
        seq,
        // Model seconds only. No sleeps or conversion of real probe durations.
        observed_at: (seq - 1) * PERIOD_S,
        controls,
        checks: Default::default(),
    }
}

async fn controlled_cycle(listener: &TcpListener, seq: u64, mode: Mode) -> Cycle {
    let control = async |target| {
        get_reading(listener, target, mode)
            .await
            .measurement()
            .unwrap()
    };
    local_cycle(
        seq,
        [
            control(Target::ControlA).await,
            control(Target::ControlB).await,
        ],
    )
}

fn monitor() -> Monitor {
    Monitor::new(POLICY, Revision(1), [stream()]).unwrap()
}

#[tokio::test]
async fn adapter_maps_only_measured_tcp_targets() {
    let mut model = monitor();
    let input = cycle(&bind().await, 1, |_| Mode::Normal).await;
    assert_eq!(input.checks.len(), 3);
    for m in input.controls.iter().chain(input.checks.values()) {
        assert_eq!(m.outcome, Outcome::Pass);
        assert_eq!(m.observed_protocol, Some(Protocol::Tcp));
        assert_eq!(m.http_code, Some(200));
        assert!(m.ttfb_ms.unwrap() <= m.duration_ms.unwrap());
    }
    assert!(model.apply(0, Event::Cycle(input)).unwrap().is_empty());
    let rows = &model.snapshot().streams[&stream()].series;
    assert_eq!(rows[&Series::Network].status, Status::Healthy);
    for check in [CheckId::WebTcp, CheckId::ApiTcp, CheckId::VideoTcp] {
        let row = &rows[&Series::Service(ServiceId::Youtube, check)];
        assert_eq!(row.status, Status::Healthy);
        let Raw::Service(Some(m)) = row.latest.unwrap().raw else {
            panic!("missing local measurement");
        };
        assert_eq!(
            m.media_bytes,
            (check == CheckId::VideoTcp).then_some(MEDIA_SIZE as u64)
        );
    }
    for check in [CheckId::WebQuic, CheckId::ApiQuic, CheckId::VideoQuic] {
        let sample = rows[&Series::Service(ServiceId::Youtube, check)]
            .latest
            .unwrap();
        assert_eq!(sample.raw, Raw::Service(None));
        assert_eq!(sample.assessed, Outcome::Unknown(UnknownReason::Missing));
    }
}

#[tokio::test]
async fn adapter_keeps_the_api_stub_and_partial_download_separate_from_the_page() {
    let input = cycle(&bind().await, 1, |target| match target {
        Target::Api => Mode::Stub,
        Target::Media => Mode::Cut,
        _ => Mode::Normal,
    })
    .await;
    let mut model = monitor();
    assert!(model.apply(0, Event::Cycle(input)).unwrap().is_empty());
    let rows = &model.snapshot().streams[&stream()].series;
    let sample = |check| {
        rows[&Series::Service(ServiceId::Youtube, check)]
            .latest
            .unwrap()
    };
    assert_eq!(sample(CheckId::WebTcp).assessed, Outcome::Pass);
    assert_eq!(
        sample(CheckId::ApiTcp).assessed,
        Outcome::Fail(Failure::Unspecified)
    );
    let video = sample(CheckId::VideoTcp);
    assert_eq!(video.assessed, Outcome::Fail(Failure::Unspecified));
    assert!(matches!(video.raw, Raw::Service(Some(m)) if m.media_bytes == Some(BLOCK as u64)));
}

#[tokio::test]
async fn three_stalls_open_only_video_then_three_full_downloads_recover_it() {
    video_recovery(Transport::PlainTcp, Mode::Stall, Failure::Stall).await;
}

async fn video_recovery(transport: Transport<'_>, fault: Mode, failure: Failure) {
    let listener = bind().await;
    let protocol = match transport.http() {
        tls::Http::H1 => Protocol::Tcp,
        tls::Http::H2 => Protocol::Http2,
    };
    check_recovery(protocol, failure, async |seq| {
        cycle_via(
            &listener,
            seq,
            |target| match target {
                Target::Media if seq <= 3 => fault,
                _ => Mode::Normal,
            },
            transport,
        )
        .await
    })
    .await;
}

async fn check_recovery(protocol: Protocol, failure: Failure, sample: impl AsyncFn(u64) -> Cycle) {
    let tcp = [CheckId::WebTcp, CheckId::ApiTcp, CheckId::VideoTcp];
    let quic = [CheckId::WebQuic, CheckId::ApiQuic, CheckId::VideoQuic];
    let ([page, api, media], missing, control) = if protocol == Protocol::Http3 {
        (quic, tcp, Protocol::Tcp)
    } else {
        (tcp, quic, protocol)
    };
    let video_key = Series::Service(ServiceId::Youtube, media);
    let mut model = monitor();
    let mut incident = None;
    for seq in 1..=6 {
        let (bytes, outcome) = if seq <= 3 {
            (BLOCK, Outcome::Fail(failure))
        } else {
            (MEDIA_SIZE, Outcome::Pass)
        };
        let input = sample(seq).await;
        assert_eq!(input.checks.len(), 3);
        for m in input.controls {
            assert_eq!(m.observed_protocol, Some(control));
            assert_eq!(m.outcome, Outcome::Pass);
        }
        for m in input.checks.values() {
            assert_eq!(m.observed_protocol, Some(protocol));
            assert_eq!(m.http_code, Some(200));
        }
        let video = input.checks[&(ServiceId::Youtube, media)];
        assert_eq!(video.media_bytes, Some(bytes as u64));
        assert!(video.ttfb_ms.unwrap() <= video.duration_ms.unwrap());
        assert_eq!(video.outcome, outcome);
        let changes = model.apply(input.observed_at, Event::Cycle(input)).unwrap();
        let rows = &model.snapshot().streams[&stream()].series;
        for check in missing {
            let sample = rows[&Series::Service(ServiceId::Youtube, check)]
                .latest
                .unwrap();
            assert_eq!(sample.raw, Raw::Service(None));
            assert_eq!(sample.assessed, Outcome::Unknown(UnknownReason::Missing));
        }
        for key in [
            Series::Network,
            Series::Service(ServiceId::Youtube, page),
            Series::Service(ServiceId::Youtube, api),
        ] {
            assert_eq!(rows[&key].status, Status::Healthy);
            assert!(rows[&key].active.is_none());
        }
        let row = &rows[&video_key];
        assert_eq!(row.latest.unwrap().assessed, outcome);
        assert_eq!(row.recovery_streak, [0, 0, 0, 1, 2, 0][seq as usize - 1]);
        match seq {
            3 => {
                assert_eq!(changes.len(), 1);
                let opened = &changes[0];
                assert_eq!(opened.id.series, video_key);
                assert_eq!(opened.change, Change::Opened(failure));
                assert_eq!(opened.evidence.len(), 3);
                incident = Some(opened.id.clone());
            }
            6 => {
                assert_eq!(changes.len(), 1);
                assert_eq!(changes[0].change, Change::Recovered);
                assert_eq!(Some(&changes[0].id), incident.as_ref());
                assert!(row.window.is_empty());
                incident = None;
            }
            _ => assert!(changes.is_empty()),
        }
        assert_eq!(row.active, incident);
        assert_eq!(
            row.status,
            match seq {
                1 | 2 => Status::Suspect,
                3..=5 => Status::Degraded,
                _ => Status::Healthy,
            }
        );
        println!(
            "seq={seq} {media:?}={:?} streak={} transitions={}",
            row.status,
            row.recovery_streak,
            changes.len()
        );
    }
    assert_eq!(model.snapshot().accepted_cycles, 6);
}

#[tokio::test]
async fn failed_local_controls_exclude_service_failures() {
    let mut model = monitor();
    let input = cycle(&bind().await, 1, |_| Mode::Unavailable).await;
    assert!(model.apply(0, Event::Cycle(input)).unwrap().is_empty());
    let rows = &model.snapshot().streams[&stream()].series;
    assert_eq!(
        rows[&Series::Network].latest.unwrap().assessed,
        Outcome::Fail(Failure::BaselineDown)
    );
    for check in [CheckId::WebTcp, CheckId::ApiTcp, CheckId::VideoTcp] {
        let sample = rows[&Series::Service(ServiceId::Youtube, check)]
            .latest
            .unwrap();
        assert!(matches!(sample.raw, Raw::Service(Some(m)) if m.http_code == Some(503)));
        assert_eq!(
            sample.assessed,
            Outcome::Unknown(UnknownReason::BaselineDown)
        );
    }
}
