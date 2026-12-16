use super::{
    VIDEO,
    attempt::{Attempt, Stop},
    controlled_cycle,
    fallback::{self, Decision, Download, Experiment, Plan::*, Report},
    h3_tests::Fixture::{self, *},
    monitor,
    probe::{MEDIA_SIZE, Phase, Problem, Reading, Target, Transport},
    server::{self, BLOCK, Mode, bind},
    stream,
    tls::{Case, Http, Lab},
};
use axum::http::Version;
use brume_controller::health::{
    Change,
    CheckId::*,
    Cycle, Event, Failure, Monitor,
    Outcome::{self, Fail, Pass},
    Protocol, Raw, Series,
    ServiceId::Youtube,
    Status::{self, *},
    Transition, UnknownReason,
};
use h3::error::Code;

const QUIC: Series = Series::Service(Youtube, VideoQuic);
const OK: Fixture = Reply(Mode::Normal);
const RESET: Problem = Problem::ResponseReset(Code::H3_REQUEST_CANCELLED);
const FAILED: Outcome = Fail(Failure::Unspecified);
const MISSING: Outcome = Outcome::Unknown(UnknownReason::Missing);

fn media(h3: Fixture, h2: Mode) -> Experiment {
    Experiment::new(Target::Media, h3, h2)
}

fn check_starts(r: &Report, target: Target, second: bool) {
    let mut expected = vec![(Version::HTTP_3, target)];
    if second {
        expected.push((Version::HTTP_2, target));
    }
    assert_eq!(r.starts, expected);
    assert_eq!(r.h2.is_some(), second);
    for (a, (version, target)) in std::iter::once(&r.h3).chain(&r.h2).zip(expected) {
        let (actual, elapsed, progress) = match a {
            Attempt::Finished(reading) => (reading.target, reading.elapsed, &reading.progress),
            Attempt::Interrupted {
                target,
                elapsed,
                progress,
                ..
            } => (*target, *elapsed, progress),
        };
        assert_eq!(actual, target);
        assert_eq!(progress.requested, version);
        assert!(elapsed <= r.elapsed);
        if let Some(first) = progress.first {
            assert!(first <= elapsed);
        }
    }
}

fn publish(model: &mut Monitor, input: Cycle) -> Vec<Transition> {
    let seq = input.seq;
    let controls = input.controls;
    let changes = model.apply(input.observed_at, Event::Cycle(input)).unwrap();
    let snapshot = model.snapshot();
    assert_eq!(
        (snapshot.accepted_cycles, snapshot.ignored_cycles),
        (seq, 0)
    );
    let rows = &snapshot.streams[&stream()].series;
    assert_eq!(
        rows[&Series::Network].latest.unwrap().raw,
        Raw::Controls(controls)
    );
    for (&key, row) in rows {
        assert_eq!(row.latest.unwrap().stamp.seq, seq);
        if key != QUIC {
            assert!(row.active.is_none());
            assert_eq!(row.recovery_streak, 0);
        }
    }
    changes
}

fn check_row(
    model: &Monitor,
    key: Series,
    reading: Option<&Reading>,
    outcome: Outcome,
    status: Status,
) {
    let snapshot = model.snapshot();
    let row = &snapshot.streams[&stream()].series[&key];
    let sample = row.latest.unwrap();
    assert_eq!(
        sample.raw,
        Raw::Service(reading.and_then(Reading::measurement)),
        "{key:?}"
    );
    assert_eq!(sample.assessed, outcome, "{key:?}");
    assert_eq!(row.status, status, "{key:?}");
}

async fn single(r: &Report, controls: Mode) -> Monitor {
    let mut model = monitor();
    let input = controlled_cycle(&bind().await, 1, controls).await;
    for m in input.controls {
        assert_eq!(m.observed_protocol, Some(Protocol::Tcp));
        assert_eq!(
            m.outcome,
            if controls == Mode::Normal {
                Pass
            } else {
                FAILED
            }
        );
    }
    let input = fallback::assemble(input, &[r]).unwrap();
    assert!(publish(&mut model, input).is_empty());
    let rows = &model.snapshot().streams[&stream()].series;
    assert!(
        rows.values()
            .all(|row| row.window.len() == 1 && row.active.is_none() && row.recovery_streak == 0)
    );
    if controls == Mode::Normal {
        assert_eq!(rows[&Series::Network].latest.unwrap().assessed, Pass);
        assert_eq!(rows[&Series::Network].status, Healthy);
    }
    model
}

fn check_response(r: &Reading, protocol: Protocol, bytes: usize) {
    let m = r.measurement().unwrap();
    assert_eq!(
        r.progress.alpn.as_deref(),
        Some(if protocol == Protocol::Http3 {
            "h3"
        } else {
            "h2"
        })
    );
    assert_eq!(m.observed_protocol, Some(protocol));
    assert_eq!(m.http_code, Some(200));
    assert_eq!(m.media_bytes, Some(bytes as u64));
    assert!(m.ttfb_ms.unwrap() <= m.duration_ms.unwrap());
    assert_eq!(r.bytes(), bytes);
}

#[tokio::test]
async fn comparison_measures_both_even_when_h3_succeeds_or_has_no_vote() {
    for (h3, h2, q, tcp) in [
        (OK, Mode::Normal, Pass, Pass),
        (OK, Mode::Corrupt, Pass, FAILED),
        (ResetAfter, Mode::Normal, FAILED, Pass),
        (ResetAfter, Mode::Corrupt, FAILED, FAILED),
    ] {
        let r = media(h3, h2).run(Compare).await;
        check_starts(&r, Target::Media, true);
        assert_eq!(r.decision, Decision::Compare);
        assert_eq!(r.download(), None);
        let a = r.h3.reading().unwrap();
        let b = r.h2.as_ref().unwrap().reading().unwrap();
        check_response(
            a,
            Protocol::Http3,
            if q == Pass { MEDIA_SIZE } else { BLOCK },
        );
        check_response(b, Protocol::Http2, MEDIA_SIZE);
        let model = single(&r, Mode::Normal).await;
        check_row(
            &model,
            QUIC,
            Some(a),
            q,
            if q == Pass { Healthy } else { Suspect },
        );
        check_row(
            &model,
            VIDEO,
            Some(b),
            tcp,
            if tcp == Pass { Healthy } else { Suspect },
        );
    }
    let mut experiment = media(OK, Mode::Normal);
    experiment.quic_trust = Case::OtherCa;
    let r = experiment.run(Compare).await;
    check_starts(&r, Target::Media, true);
    let model = single(&r, Mode::Normal).await;
    check_row(&model, QUIC, None, MISSING, Unknown);
    check_row(
        &model,
        VIDEO,
        r.h2.as_ref().unwrap().reading(),
        Pass,
        Healthy,
    );
}

#[tokio::test]
async fn three_pairs_share_one_control_pair_and_one_cycle() {
    let input = controlled_cycle(&bind().await, 1, Mode::Normal).await;
    for m in input.controls {
        assert_eq!(
            (m.outcome, m.observed_protocol, m.http_code),
            (Pass, Some(Protocol::Tcp), Some(200))
        );
    }
    let page = Experiment::new(Target::Page, OK, Mode::Normal)
        .run(Compare)
        .await;
    let api = Experiment::new(Target::Api, OK, Mode::Normal)
        .run(Compare)
        .await;
    let video = media(OK, Mode::Normal).run(Compare).await;
    let input = fallback::assemble(input, &[&page, &api, &video]).unwrap();
    assert_eq!(input.checks.len(), 6);
    let mut model = monitor();
    assert!(publish(&mut model, input).is_empty());
    for (r, target, quic, tcp) in [
        (&page, Target::Page, WebQuic, WebTcp),
        (&api, Target::Api, ApiQuic, ApiTcp),
        (&video, Target::Media, VideoQuic, VideoTcp),
    ] {
        check_starts(r, target, true);
        for (check, protocol, a) in [
            (quic, Protocol::Http3, &r.h3),
            (tcp, Protocol::Http2, r.h2.as_ref().unwrap()),
        ] {
            let reading = a.reading().unwrap();
            let m = reading.measurement().unwrap();
            assert_eq!(m.observed_protocol, Some(protocol));
            assert_eq!(
                m.media_bytes,
                (target == Target::Media).then_some(MEDIA_SIZE as u64)
            );
            check_row(
                &model,
                Series::Service(Youtube, check),
                Some(reading),
                Pass,
                Healthy,
            );
        }
    }
    assert!(
        model.snapshot().streams[&stream()]
            .series
            .values()
            .all(|row| row.status == Healthy && row.window.len() == 1 && row.active.is_none())
    );
}

#[tokio::test]
async fn fallback_restarts_from_zero_without_replacing_the_h3_failure() {
    for (fixture, reason, mode, tcp, download) in [
        (
            Reply(Mode::NoHeaders),
            Problem::FirstResponse,
            Mode::Normal,
            Pass,
            Download::ViaH2(MEDIA_SIZE),
        ),
        (
            ResetAfter,
            RESET,
            Mode::Normal,
            Pass,
            Download::ViaH2(MEDIA_SIZE),
        ),
        (
            ResetAfter,
            RESET,
            Mode::ResetStream,
            FAILED,
            Download::BothFailed,
        ),
    ] {
        let r = media(fixture, mode).run(Fallback).await;
        check_starts(&r, Target::Media, true);
        assert_eq!(r.decision, Decision::Retry(reason));
        assert_eq!(r.download(), Some(download));
        let a = r.h3.reading().unwrap();
        let b = r.h2.as_ref().unwrap().reading().unwrap();
        assert_eq!(a.result, Err(reason));
        let q = if reason == RESET {
            check_response(a, Protocol::Http3, BLOCK);
            FAILED
        } else {
            let m = a.measurement().unwrap();
            assert_eq!(a.progress.alpn.as_deref(), Some("h3"));
            assert_eq!(a.progress.phase, Phase::Headers);
            assert_eq!(
                (m.observed_protocol, m.http_code, m.ttfb_ms, m.media_bytes),
                (None, None, None, Some(0))
            );
            Fail(Failure::Timeout)
        };
        if tcp == Pass {
            assert_eq!(b.progress.phase, Phase::Complete);
            check_response(b, Protocol::Http2, MEDIA_SIZE);
        } else {
            assert_eq!(b.result, Err(Problem::StreamReset(h2::Reason::CANCEL)));
            check_response(b, Protocol::Http2, BLOCK);
        }
        let model = single(&r, Mode::Normal).await;
        check_row(&model, QUIC, Some(a), q, Suspect);
        check_row(
            &model,
            VIDEO,
            Some(b),
            tcp,
            if tcp == Pass { Healthy } else { Suspect },
        );
    }
}

#[tokio::test]
async fn excluded_results_never_enter_h2_even_before_tls() {
    let trap = bind().await;
    for (fixture, reason, status) in [
        (OK, None, 200),
        (Reply(Mode::Unavailable), Some(Problem::Status), 503),
        (
            Reply(Mode::Redirect(trap.local_addr().unwrap())),
            Some(Problem::Status),
            307,
        ),
        (Reply(Mode::Corrupt), Some(Problem::WrongContent), 200),
        (Length("262145"), Some(Problem::InvalidLength), 200),
    ] {
        let r = media(fixture, Mode::Normal).run(Fallback).await;
        check_starts(&r, Target::Media, false);
        let a = r.h3.reading().unwrap();
        assert_eq!(a.progress.code, Some(status));
        assert_eq!(
            r.decision,
            reason.map_or(Decision::Direct, Decision::Excluded)
        );
        let model = single(&r, Mode::Normal).await;
        check_row(&model, VIDEO, None, MISSING, Unknown);
        if reason.is_some() {
            assert_eq!(r.download(), Some(Download::H3Failed));
            check_row(&model, QUIC, Some(a), FAILED, Suspect);
        } else {
            assert_eq!(r.download(), Some(Download::Direct(MEDIA_SIZE)));
            check_row(&model, QUIC, Some(a), Pass, Healthy);
        }
    }
    assert_eq!(
        trap.into_std().unwrap().accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn local_rejections_and_ambiguity_have_no_vote_or_implicit_retry() {
    for (target, case, fixture, key, other) in [
        (Target::Media, Case::OtherCa, OK, VideoQuic, VideoTcp),
        (Target::Media, Case::DisjointAlpn, OK, VideoQuic, VideoTcp),
        (
            Target::Api,
            Case::Trusted,
            EmptyThenData(1),
            ApiQuic,
            ApiTcp,
        ),
    ] {
        let mut experiment = Experiment::new(target, fixture, Mode::Normal);
        experiment.quic_trust = case;
        let r = experiment.run(Fallback).await;
        check_starts(&r, target, false);
        let a = r.h3.reading().unwrap();
        let reason = a.result.unwrap_err();
        match case {
            Case::OtherCa => assert!(matches!(reason, Problem::LocalQuicHandshake(_))),
            Case::DisjointAlpn => assert!(matches!(reason, Problem::PeerQuicHandshake(_))),
            _ => assert_eq!(reason, Problem::AmbiguousH3End),
        }
        assert_eq!(r.decision, Decision::Excluded(reason));
        assert_eq!(r.download(), Some(Download::Inconclusive));
        let model = single(&r, Mode::Normal).await;
        for check in [key, other] {
            check_row(
                &model,
                Series::Service(Youtube, check),
                None,
                MISSING,
                Unknown,
            );
        }
    }
    // Positive control for the entry counter: TLS fails before the H2 handler.
    let mut experiment = media(ResetAfter, Mode::Normal);
    experiment.tcp_trust = Case::OtherCa;
    let r = experiment.run(Fallback).await;
    check_starts(&r, Target::Media, true);
    assert_eq!(
        r.h2.as_ref().unwrap().reading().unwrap().result,
        Err(Problem::UntrustedCa)
    );
    assert_eq!(r.download(), Some(Download::Inconclusive));
    let model = single(&r, Mode::Normal).await;
    check_row(&model, QUIC, r.h3.reading(), FAILED, Suspect);
    check_row(&model, VIDEO, None, MISSING, Unknown);
}

#[tokio::test]
async fn failed_controls_distinguish_conflict_from_baseline_down_without_losing_raw() {
    for (mode, tcp, baseline, status, reason) in [
        (
            Mode::Normal,
            Pass,
            Outcome::Unknown(UnknownReason::BaselineConflict),
            Unknown,
            UnknownReason::BaselineConflict,
        ),
        (
            Mode::Unavailable,
            FAILED,
            Fail(Failure::BaselineDown),
            Suspect,
            UnknownReason::BaselineDown,
        ),
    ] {
        let r = media(ResetAfter, mode).run(Fallback).await;
        check_starts(&r, Target::Media, true);
        let a = r.h3.reading().unwrap();
        let b = r.h2.as_ref().unwrap().reading().unwrap();
        assert_eq!(a.measurement().unwrap().outcome, FAILED);
        assert_eq!(b.measurement().unwrap().outcome, tcp);
        let model = single(&r, Mode::Unavailable).await;
        let network = &model.snapshot().streams[&stream()].series[&Series::Network];
        assert_eq!(network.latest.unwrap().assessed, baseline);
        assert_eq!(network.status, status);
        check_row(&model, QUIC, Some(a), Outcome::Unknown(reason), Unknown);
        check_row(&model, VIDEO, Some(b), Outcome::Unknown(reason), Unknown);
    }
}

#[tokio::test]
async fn cancel_after_body_signal_discards_whole_cycle_and_permits_fresh_download() {
    let listener = bind().await;
    for branch in [Version::HTTP_3, Version::HTTP_2] {
        let mut model = monitor();
        let input = controlled_cycle(&listener, 1, Mode::Normal).await;
        let second = branch == Version::HTTP_2;
        let mut experiment = media(if second { ResetAfter } else { Cancel }, Mode::Stall);
        experiment.cancel = Some(branch);
        let r = experiment.run(Fallback).await;
        check_starts(&r, Target::Media, second);
        assert_eq!(r.download(), Some(Download::Stopped(Stop::Cancelled)));
        let interrupted = if second {
            assert_eq!(r.decision, Decision::Retry(RESET));
            assert_eq!(r.h3.reading().unwrap().result, Err(RESET));
            r.h2.as_ref().unwrap()
        } else {
            assert_eq!(r.decision, Decision::Stopped(Stop::Cancelled));
            &r.h3
        };
        let Attempt::Interrupted { progress, .. } = interrupted else {
            panic!("expected cancellation")
        };
        assert_eq!(progress.phase, Phase::Body);
        assert_eq!(
            (progress.http_version, progress.code),
            (Some(branch), Some(200))
        );
        assert!(progress.first.is_some());
        assert!((1..=BLOCK).contains(&progress.bytes()));
        if !second {
            assert_eq!(progress.bytes(), BLOCK);
        }
        assert!(fallback::assemble(input, &[&r]).is_none());
        assert_eq!(model.snapshot().accepted_cycles, 0);

        let fresh = media(if second { ResetAfter } else { OK }, Mode::Normal)
            .run(Fallback)
            .await;
        check_starts(&fresh, Target::Media, second);
        assert_eq!(
            fresh.download(),
            Some(if second {
                Download::ViaH2(MEDIA_SIZE)
            } else {
                Download::Direct(MEDIA_SIZE)
            })
        );
        let input = controlled_cycle(&listener, 1, Mode::Normal).await;
        assert!(publish(&mut model, fallback::assemble(input, &[&fresh]).unwrap()).is_empty());
    }
}

#[tokio::test]
async fn cancellation_preempts_pending_h2_resets() {
    for mode in [Mode::ResetStream, Mode::TcpReset] {
        let mut experiment = media(ResetAfter, mode);
        experiment.cancel = Some(Version::HTTP_2);
        let r = experiment.run(Fallback).await;
        check_starts(&r, Target::Media, true);
        assert_eq!(r.decision, Decision::Retry(RESET));
        assert_eq!(r.download(), Some(Download::Stopped(Stop::Cancelled)));
        let Some(Attempt::Interrupted {
            reason: Stop::Cancelled,
            progress,
            ..
        }) = &r.h2
        else {
            panic!("expected H2 cancellation after the prefix")
        };
        assert_eq!(progress.http_version, Some(Version::HTTP_2));
        assert!((1..=BLOCK).contains(&progress.bytes()));
        let input = controlled_cycle(&bind().await, 1, Mode::Normal).await;
        assert!(fallback::assemble(input, &[&r]).is_none());
        let next = media(ResetAfter, Mode::Normal).run(Fallback).await;
        assert_eq!(next.download(), Some(Download::ViaH2(MEDIA_SIZE)));
    }
}

#[tokio::test]
async fn shared_budget_stops_slow_h2_but_keeps_completed_h3() {
    // Cleanup after H3 can consume all the remaining time on a busy host.
    let r = media(Reply(Mode::Slow), Mode::Slow).run(Fallback).await;
    assert_eq!(r.h3.reading().unwrap().result, Err(Problem::Deadline));
    assert_eq!(r.download(), Some(Download::Stopped(Stop::BudgetExpired)));
    assert!(r.elapsed >= fallback::TOTAL);
    match (&r.decision, &r.h2) {
        (Decision::Stopped(Stop::BudgetExpired), None) => {
            check_starts(&r, Target::Media, false);
        }
        (
            Decision::Retry(Problem::Deadline),
            Some(Attempt::Interrupted {
                reason: Stop::BudgetExpired,
                progress,
                ..
            }),
        ) => {
            check_starts(&r, Target::Media, true);
            assert!(progress.bytes() < MEDIA_SIZE);
            if progress.bytes() > 0 {
                assert_eq!(progress.http_version, Some(Version::HTTP_2));
                assert!(progress.first.is_some());
            }
        }
        _ => panic!("unexpected budget decision: {r:?}"),
    }
    let model = single(&r, Mode::Normal).await;
    check_row(
        &model,
        QUIC,
        r.h3.reading(),
        Fail(Failure::Timeout),
        Suspect,
    );
    check_row(&model, VIDEO, None, MISSING, Unknown);
    let fresh = media(ResetAfter, Mode::Normal).run(Fallback).await;
    assert_eq!(fresh.download(), Some(Download::ViaH2(MEDIA_SIZE)));
}

#[tokio::test]
async fn nine_cycles_only_three_consecutive_h3_passes_recover_the_same_incident() {
    let listener = bind().await;
    let mut model = monitor();
    let mut active = None;
    let expected = [
        (FAILED, Suspect, 0, Healthy),
        (FAILED, Suspect, 0, Healthy),
        (FAILED, Degraded, 0, Healthy),
        (Pass, Degraded, 1, Unknown),
        (MISSING, Unknown, 0, Healthy),
        (Pass, Degraded, 1, Unknown),
        (Pass, Degraded, 2, Unknown),
        (Pass, Healthy, 0, Unknown),
        (Fail(Failure::Timeout), Suspect, 0, Healthy),
    ];
    for (seq, (assessed, status, streak, tcp_status)) in (1..=9).zip(expected) {
        let mut input = controlled_cycle(&listener, seq, Mode::Normal).await;
        assert!(input.controls.iter().all(|m| m.outcome == Pass));
        let report;
        let standalone;
        let (quic, tcp) = if seq == 5 {
            let lab = Lab::with_http(Case::Trusted, Http::H2);
            standalone = server::via(
                &listener,
                Target::Media,
                Mode::Normal,
                Transport::TlsTcp(&lab),
            )
            .await;
            fallback::insert(&mut input, &standalone);
            (None, Some(&standalone))
        } else {
            let fixture = match seq {
                1..=3 => ResetAfter,
                9 => Reply(Mode::NoHeaders),
                _ => OK,
            };
            report = media(fixture, Mode::Normal).run(Fallback).await;
            let retry = matches!(seq, 1..=3 | 9);
            check_starts(&report, Target::Media, retry);
            assert_eq!(
                report.download(),
                Some(if retry {
                    Download::ViaH2(MEDIA_SIZE)
                } else {
                    Download::Direct(MEDIA_SIZE)
                })
            );
            let a = report.h3.reading().unwrap();
            match seq {
                1..=3 => {
                    assert_eq!(a.result, Err(RESET));
                    check_response(a, Protocol::Http3, BLOCK);
                }
                9 => {
                    assert_eq!(a.result, Err(Problem::FirstResponse));
                    assert_eq!(a.measurement().unwrap().observed_protocol, None);
                }
                _ => check_response(a, Protocol::Http3, MEDIA_SIZE),
            }
            input = fallback::assemble(input, &[&report]).unwrap();
            (Some(a), report.h2.as_ref().and_then(Attempt::reading))
        };
        if let Some(b) = tcp {
            check_response(b, Protocol::Http2, MEDIA_SIZE);
        }
        assert_eq!(
            input.checks.len(),
            usize::from(quic.is_some()) + usize::from(tcp.is_some())
        );
        let changes = publish(&mut model, input);
        check_row(&model, QUIC, quic, assessed, status);
        check_row(
            &model,
            VIDEO,
            tcp,
            if tcp_status == Healthy { Pass } else { MISSING },
            tcp_status,
        );
        let rows = &model.snapshot().streams[&stream()].series;
        assert_eq!(rows[&Series::Network].status, Healthy);
        let row = &rows[&QUIC];
        match seq {
            3 => {
                assert_eq!(changes.len(), 1);
                let opened = &changes[0];
                assert_eq!(opened.change, Change::Opened(Failure::Unspecified));
                assert_eq!((opened.id.series, opened.id.opened_seq), (QUIC, 3));
                assert_eq!(opened.evidence.len(), 3);
                active = Some(opened.id.clone());
            }
            8 => {
                assert_eq!(changes.len(), 1);
                assert_eq!(changes[0].change, Change::Recovered);
                assert_eq!(Some(&changes[0].id), active.as_ref());
                assert!(row.window.is_empty());
                active = None;
            }
            _ => assert!(changes.is_empty()),
        }
        assert_eq!(row.active, active);
        assert_eq!(row.recovery_streak, streak);
        println!(
            "cycle={seq} quic={:?}/{:?} tcp={:?}/{:?} active={:?} streak={} change={:?}",
            row.latest.unwrap().assessed,
            row.status,
            rows[&VIDEO].latest.unwrap().assessed,
            rows[&VIDEO].status,
            row.active.as_ref().map(|id| id.opened_seq),
            row.recovery_streak,
            changes.first().map(|t| t.change)
        );
    }
}
