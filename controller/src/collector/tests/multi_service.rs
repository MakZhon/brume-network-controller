use super::*;
use crate::health::{
    CheckId::{self, *},
    Protocol, Raw,
    ServiceId::{self, *},
    UnknownReason,
};
use Outcome::{Fail, Pass, Unknown, UnsupportedTransport};

const STALL: Outcome = Fail(Failure::Stall);
const YT_API: Series = Series::Service(Youtube, ApiTcp);
const DC_API: Series = Series::Service(Discord, ApiTcp);
const VOICE: Series = Series::Service(Discord, VoiceMedia);

fn replay() -> Replay {
    Replay::new(Scenario::MultiService, Box::new(std::iter::empty())).unwrap()
}

fn input(seq: u64, results: &[(ServiceId, CheckId, Outcome)]) -> Cycle {
    Cycle {
        stream: scenario::catalog()[0].clone(),
        revision: Revision(1),
        seq,
        observed_at: seq,
        controls: [Measurement::new(Pass); 2],
        checks: results
            .iter()
            .map(|&(service, id, result)| ((service, id), Measurement::new(result)))
            .collect(),
    }
}

#[test]
fn same_api_check_is_independent_by_service_and_source() {
    let mut r = replay();
    let sources = scenario::catalog();
    for seq in 1..=6 {
        for (index, key) in sources.iter().take(3).enumerate() {
            // Invert the recovery for the second probe, keeping revision and seq identical.
            let recovered = if index == 2 { Discord } else { Youtube };
            let mut c = input(seq, &[(Youtube, ApiTcp, STALL), (Discord, ApiTcp, STALL)]);
            c.stream = key.clone();
            if seq > 3 {
                c.checks.insert((recovered, ApiTcp), Measurement::new(Pass));
            }
            r.core.apply(seq, Event::Cycle(c)).unwrap();
        }
        if seq == 3 {
            assert_eq!(r.core.incidents.active.len(), 6);
            for key in &sources[..3] {
                let rows = &r.core.monitor.snapshot().streams[key].series;
                let yt = rows[&YT_API].active.as_ref().unwrap();
                let dc = rows[&DC_API].active.as_ref().unwrap();
                assert_ne!(yt, dc);
                for id in [yt, dc] {
                    assert_eq!(
                        (&id.stream, id.revision, id.opened_seq),
                        (key, Revision(1), 3)
                    );
                    assert!(r.core.incidents.active.iter().any(|a| &a.id == id));
                }
            }
        }
    }
    assert_eq!(r.core.monitor.snapshot().accepted_cycles, 18);
    assert_eq!(r.core.incidents.completed.len(), 3);
    assert_eq!(r.core.incidents.active.len(), 3);
    for (index, key) in sources.iter().take(3).enumerate() {
        let (healthy, down) = if index == 2 {
            (DC_API, YT_API)
        } else {
            (YT_API, DC_API)
        };
        let rows = &r.core.monitor.snapshot().streams[key].series;
        assert!(rows[&healthy].window.is_empty());
        assert_eq!(rows[&healthy].status, Status::Healthy);
        assert!(rows[&healthy].active.is_none());
        assert_eq!(rows[&down].window.len(), 5);
        assert_eq!(rows[&down].status, Status::Degraded);
        let active = rows[&down].active.as_ref().unwrap();
        assert!(r.core.incidents.active.iter().any(|a| &a.id == active));
        assert!(
            r.core
                .incidents
                .completed
                .iter()
                .any(|c| c.closed.id.stream == *key
                    && c.closed.id.series == healthy
                    && c.closed.change == Change::Recovered)
        );
        for grid in [&r.core.hour, &r.core.day] {
            let series = &grid.streams[index].series;
            let up = series[&healthy].current.unwrap();
            let failed = series[&down].current.unwrap();
            assert_eq!((up.pass, up.fail, failed.pass, failed.fail), (3, 3, 0, 6));
            assert_eq!(series[&Series::Network].current.unwrap().pass, 6);
        }
    }
}

#[test]
fn controls_vote_once_across_both_services() {
    let mut r = replay();
    let key = &scenario::catalog()[0];
    for seq in 1..=5 {
        let mut c = input(seq, &[(Youtube, ApiTcp, STALL), (Discord, ApiTcp, STALL)]);
        c.controls = [Measurement::new(Fail(Failure::Timeout)); 2];
        if seq >= 4 {
            c.checks.insert((Discord, ApiTcp), Measurement::new(Pass));
        }
        if seq == 5 {
            c.controls[1] = Measurement::new(Pass);
        }
        r.core.apply(seq, Event::Cycle(c)).unwrap();
        let rows = &r.core.monitor.snapshot().streams[key].series;
        if seq == 3 {
            assert_eq!(r.core.incidents.active.len(), 1);
            assert_eq!(r.core.incidents.active[0].id.series, Series::Network);
            assert_eq!(rows[&Series::Network].status, Status::NetworkOutage);
            for row in [YT_API, DC_API] {
                assert_eq!(
                    rows[&row].latest.unwrap().assessed,
                    Unknown(UnknownReason::BaselineDown)
                );
            }
        } else if seq == 4 {
            for row in [Series::Network, YT_API, DC_API] {
                assert_eq!(
                    rows[&row].latest.unwrap().assessed,
                    Unknown(UnknownReason::BaselineConflict)
                );
            }
        } else if seq == 5 {
            assert_eq!(rows[&YT_API].status, Status::Suspect);
            assert_eq!(rows[&DC_API].status, Status::Healthy);
        }
    }
    let net = r.core.hour.streams[0].series[&Series::Network]
        .current
        .unwrap();
    assert_eq!((net.pass, net.fail, net.unknown), (1, 3, 1));
    assert_eq!(r.core.monitor.snapshot().accepted_cycles, 5);
}

#[test]
fn missing_media_unsupported_and_duplicates_cannot_recover_voice() {
    let mut r = replay();
    let key = &scenario::catalog()[0];
    for seq in 1..=11 {
        let mut c = input(
            seq,
            &[
                (Discord, GatewayWs, Pass),
                (Discord, VoiceSignaling, Pass),
                (Youtube, ApiTcp, Pass),
            ],
        );
        let voice = match seq {
            1..=3 => Some(STALL),
            6 => None,
            8 => Some(UnsupportedTransport),
            _ => Some(Pass),
        };
        if let Some(result) = voice {
            c.checks
                .insert((Discord, VoiceMedia), Measurement::new(result));
        }
        r.core.apply(seq, Event::Cycle(c.clone())).unwrap();
        r.core.apply(seq, Event::Cycle(c)).unwrap();
        let rows = &r.core.monitor.snapshot().streams[key].series;
        assert_eq!(rows[&YT_API].status, Status::Healthy);
        assert_eq!(
            rows[&Series::Service(Discord, GatewayWs)].status,
            Status::Healthy
        );
        if seq == 6 || seq == 8 {
            assert_eq!(rows[&VOICE].recovery_streak, 0);
            assert_eq!(
                rows[&VOICE].status,
                if seq == 6 {
                    Status::Unknown
                } else {
                    Status::Unsupported
                }
            );
        }
        assert_eq!(rows[&VOICE].active.is_some(), (3..=10).contains(&seq));
    }
    assert_eq!(r.core.monitor.snapshot().ignored_cycles, 11);
    assert_eq!(r.core.incidents.completed[0].closed.at_s, 11);
    let voice = r.core.day.streams[0].series[&VOICE].current.unwrap();
    assert_eq!(
        (voice.pass, voice.fail, voice.unknown, voice.unsupported),
        (6, 3, 1, 1)
    );
    assert_eq!(voice.success_percent(), Some(600.0 / 9.0));
}

#[test]
fn fallback_preserves_actual_protocol_without_crediting_http3() {
    let mut r = replay();
    for seq in 1..=6 {
        let mut c = input(
            seq,
            &[(Youtube, VideoTcp, Pass), (Youtube, VideoQuic, STALL)],
        );
        if seq > 3 {
            let fallback = Measurement {
                observed_protocol: Some(Protocol::Http2),
                ..Measurement::new(Pass)
            };
            c.checks.insert((Youtube, VideoQuic), fallback);
            c.checks.insert((Youtube, VideoTcp), fallback);
        }
        r.core.apply(seq, Event::Cycle(c)).unwrap();
    }
    let quic = Series::Service(Youtube, VideoQuic);
    let rows = &r.core.monitor.snapshot().streams[&scenario::catalog()[0]].series;
    let sample = rows[&quic].latest.unwrap();
    assert_eq!(sample.assessed, Unknown(UnknownReason::ProtocolMismatch));
    assert!(matches!(
        sample.raw,
        Raw::Service(Some(Measurement {
            observed_protocol: Some(Protocol::Http2),
            outcome: Pass,
            ..
        }))
    ));
    assert_eq!(rows[&quic].recovery_streak, 0);
    assert!(rows[&quic].active.is_some());
    assert_eq!(rows[&TCP].status, Status::Healthy);
    let counts = r.core.hour.streams[0].series[&quic].current.unwrap();
    assert_eq!((counts.pass, counts.fail, counts.unknown), (0, 3, 3));
}

#[test]
fn foreign_pairs_cannot_advance_time_register_rows_or_influence_baseline() {
    for (scenario, service, id) in [
        (Scenario::Demo, Discord, ApiTcp),
        (Scenario::MultiService, Discord, VideoQuic),
        (Scenario::MultiService, Youtube, VoiceMedia),
        (Scenario::MultiService, Discord, Network),
    ] {
        let mut r = Replay::new(scenario, Box::new(std::iter::empty())).unwrap();
        r.core
            .apply(1, Event::Cycle(input(1, &[(Youtube, ApiTcp, Pass)])))
            .unwrap();
        let before = r.core.monitor.snapshot().clone();
        let mut invalid = input(2, &[(service, id, Pass)]);
        invalid.controls = [Measurement::new(STALL); 2];
        assert_eq!(
            r.core.apply(1000, Event::Cycle(invalid)),
            Err(ModelError::UnknownCheck(Series::Service(service, id)))
        );
        assert_eq!(r.core.monitor.snapshot(), &before);
        r.advance_to(2).unwrap();
        assert_eq!(r.core.hour.current_start_s, 0);
    }
}

#[test]
fn one_revision_supersedes_both_services_and_rejects_late_votes() {
    let mut r = replay();
    let key = &scenario::catalog()[0];
    let failures = [(Youtube, ApiTcp, STALL), (Discord, ApiTcp, STALL)];
    for seq in 1..=3 {
        r.core
            .apply(seq, Event::Cycle(input(seq, &failures)))
            .unwrap();
    }
    r.core
        .apply(
            70,
            Event::Revision {
                stream: key.clone(),
                revision: Revision(2),
            },
        )
        .unwrap();
    r.core.apply(71, Event::Cycle(input(4, &failures))).unwrap();
    assert_eq!(r.core.monitor.snapshot().ignored_cycles, 1);
    assert!(r.core.incidents.active.is_empty());
    assert_eq!(r.core.incidents.completed.len(), 2);
    for series in [YT_API, DC_API] {
        let incident = r
            .core
            .incidents
            .completed
            .iter()
            .find(|c| c.opened.id.series == series)
            .unwrap();
        assert_eq!(incident.opened.id, incident.closed.id);
        assert_eq!(
            incident.closed.change,
            Change::Superseded { by: Revision(2) }
        );
        assert_eq!(
            r.core.monitor.snapshot().streams[key].series[&series].status,
            Status::Unknown
        );
        for grid in [&r.core.hour, &r.core.day] {
            let row = &grid.streams[0].series[&series];
            assert!(row.completed.iter().all(Option::is_none));
            assert!(row.current.is_none());
        }
    }
}

#[test]
fn late_multi_service_wakeup_matches_regular_replay_including_both_transitions() {
    let scenario = Scenario::MultiService;
    let new = || Replay::new(scenario, Box::new(scenario.timeline())).unwrap();
    let mut regular = new();
    let mut delayed = new();
    for at in (0..=330).step_by(30) {
        regular.advance_to(at).unwrap();
    }
    let expected = regular.publish(1000, 1).unwrap();
    let actual = delayed.publish(1000, 1).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(actual.health.accepted_cycles, 9);
    assert_eq!(
        actual.health.streams[&scenario::catalog()[0]].series[&VOICE].status,
        Status::Stale
    );
    assert_eq!(actual.incidents.completed.len(), 2);
    assert!(actual.hour.streams[0].series[&VOICE].current.is_none());
}

#[tokio::test(start_paused = true)]
async fn full_catalog_retains_bounded_history_for_48h_and_repeated_reads() {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    // Test-only load: keep the public nine-cycle scenario finite.
    let events = Scenario::Retention.timeline().map(|(at, mut event)| {
        if let Event::Cycle(c) = &mut event {
            for check in [WebTcp, ApiTcp, GatewayWs, VoiceSignaling, VoiceMedia] {
                let result = if check == VoiceMedia && (c.seq - 1) % 6 < 3 {
                    STALL
                } else {
                    Pass
                };
                c.checks.insert((Discord, check), Measurement::new(result));
            }
        }
        (at, event)
    });
    let mut r = Replay::new(Scenario::MultiService, Box::new(events)).unwrap();
    for step in 1..=5760 {
        r.advance_to(step * 30).unwrap();
        assert!(r.core.incidents.completed.len() <= 100);
        assert!(r.core.incidents.active.len() <= 48);
        if step % 120 == 0 {
            for (grid, limit) in [(&r.core.hour, 60), (&r.core.day, 144)] {
                assert_eq!(grid.streams.len(), 4);
                for stream in &grid.streams {
                    assert_eq!(stream.series.len(), 12);
                    for row in stream.series.values() {
                        assert_eq!(
                            row.completed.len(),
                            limit.min((step * 30 / grid.interval_s) as usize)
                        );
                        assert!(row.completed.capacity() <= limit);
                    }
                }
            }
        }
    }
    let view = r.publish(172800, 5761).unwrap();
    assert_eq!(view.health.accepted_cycles, 23040);
    assert_eq!(view.incidents.completed.len(), 100);
    assert_eq!(view.incidents.active.len(), 1);
    assert_eq!(view.incidents.active[0].at_s, 60);
    assert!(
        view.incidents
            .completed
            .iter()
            .any(|c| c.opened.id.series == VOICE)
    );
    for (grid, n) in [(&view.hour, 2), (&view.day, 20)] {
        for stream in &grid.streams {
            for row in stream.series.values() {
                assert!(row.current.is_none());
                for slot in &row.completed {
                    let c = slot.expect("a check per row and cycle");
                    assert_eq!(c.pass + c.fail + c.unknown + c.unsupported, n);
                }
            }
        }
    }
    let (writer, rx) = watch::channel(view.clone());
    let app = crate::api::with_snapshots(rx);
    let baseline = Arc::strong_count(&view);
    let mut sizes = [0; 2];
    for round in 0..5 {
        for (i, window) in ["1h", "24h"].iter().enumerate() {
            let req = Request::builder()
                .uri(format!("/api/v1/metrics?window={window}"))
                .body(Body::empty())
                .unwrap();
            let response = app.clone().oneshot(req).await.unwrap();
            assert_eq!(response.status(), 200);
            let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            if round == 0 {
                sizes[i] = bytes.len();
                println!("48h, 48 rows, {window}: {} JSON bytes", bytes.len());
            }
            assert_eq!(bytes.len(), sizes[i]);
            assert_eq!(Arc::strong_count(&view), baseline);
        }
    }
    assert!(Arc::ptr_eq(&view, &writer.borrow()));
    assert_eq!(r.core.monitor.snapshot().accepted_cycles, 23040);
}

#[test]
fn alternating_api_failures_do_not_accumulate_across_services() {
    let mut r = replay();
    let key = &scenario::catalog()[0];
    for seq in 1..=5 {
        let at = (seq - 1) * 30;
        let mut c = input(seq, &[]);
        c.observed_at = at;
        for check in crate::health::Catalog::MultiService.checks() {
            if let Some(service) = check.service_id {
                let failed = match check.key() {
                    YT_API => matches!(seq, 1 | 3),
                    DC_API => matches!(seq, 2 | 4),
                    _ => false,
                };
                c.checks.insert(
                    (service, check.check_id),
                    Measurement::new(if failed { STALL } else { Pass }),
                );
            }
        }
        r.core.apply(at, Event::Cycle(c)).unwrap();
        assert_eq!(r.core.monitor.snapshot().accepted_cycles, seq);
        assert!(r.core.incidents.active.is_empty());
        assert!(r.core.incidents.completed.is_empty());
    }
    for series in [YT_API, DC_API] {
        let row = &r.core.monitor.snapshot().streams[key].series[&series];
        assert_eq!(row.window.len(), 5);
        assert_eq!(row.status, Status::Healthy);
        for grid in [&r.core.hour, &r.core.day] {
            let b = &grid.streams[0].series[&series];
            let totals = b
                .completed
                .iter()
                .chain([&b.current])
                .flatten()
                .fold((0, 0), |(p, f), counts| (p + counts.pass, f + counts.fail));
            assert_eq!(totals, (3, 2));
        }
    }
}

#[test]
fn failed_http2_transfer_cannot_open_an_http3_incident() {
    let mut r = replay();
    let quic = Series::Service(Youtube, VideoQuic);
    let fallback = Measurement {
        observed_protocol: Some(Protocol::Http2),
        ..Measurement::new(STALL)
    };
    for seq in 1..=3 {
        let mut c = input(seq, &[]);
        c.checks.insert((Youtube, VideoQuic), fallback);
        c.checks.insert((Youtube, VideoTcp), fallback);
        r.core.apply(seq, Event::Cycle(c)).unwrap();
    }
    let rows = &r.core.monitor.snapshot().streams[&scenario::catalog()[0]].series;
    assert!(rows[&quic].active.is_none());
    assert_eq!(r.core.incidents.active.len(), 1);
    assert_eq!(r.core.incidents.active[0].id.series, TCP);
    let last = rows[&quic].latest.unwrap();
    assert_eq!(last.raw, Raw::Service(Some(fallback)));
    assert_eq!(last.assessed, Unknown(UnknownReason::ProtocolMismatch));
    for grid in [&r.core.hour, &r.core.day] {
        let counts = grid.streams[0].series[&quic].current.unwrap();
        assert_eq!((counts.pass, counts.fail, counts.unknown), (0, 0, 3));
        assert_eq!(counts.success_percent(), None);
    }
}

#[test]
fn controls_must_match_the_declared_network_protocol() {
    let mut r = replay();
    let wrong = Measurement {
        observed_protocol: Some(Protocol::Http3),
        ..Measurement::new(Pass)
    };
    for seq in 1..=3 {
        let mut c = input(seq, &[(Discord, ApiTcp, STALL)]);
        c.controls = [wrong, Measurement::new(Fail(Failure::Timeout))];
        r.core.apply(seq, Event::Cycle(c)).unwrap();
    }
    let rows = &r.core.monitor.snapshot().streams[&scenario::catalog()[0]].series;
    assert_eq!(rows[&Series::Network].status, Status::Unknown);
    assert_eq!(
        rows[&DC_API].latest.unwrap().assessed,
        Unknown(UnknownReason::BaselineMissing)
    );
    assert!(r.core.incidents.active.is_empty());
    for grid in [&r.core.hour, &r.core.day] {
        for series in [Series::Network, DC_API] {
            let counts = grid.streams[0].series[&series].current.unwrap();
            assert_eq!((counts.pass, counts.fail, counts.unknown), (0, 0, 3));
        }
    }
    // A compatible second control is sufficient.
    let mut c = input(4, &[(Discord, ApiTcp, STALL)]);
    c.controls = [
        wrong,
        Measurement {
            observed_protocol: Some(Protocol::Http2),
            ..Measurement::new(Pass)
        },
    ];
    r.core.apply(4, Event::Cycle(c)).unwrap();
    let rows = &r.core.monitor.snapshot().streams[&scenario::catalog()[0]].series;
    assert_eq!(rows[&Series::Network].status, Status::Healthy);
    assert_eq!(rows[&DC_API].status, Status::Suspect);
}

#[test]
fn successful_fallback_still_contradicts_a_total_outage() {
    let mut r = replay();
    for seq in 1..=3 {
        let mut c = input(seq, &[(Youtube, VideoQuic, Pass)]);
        c.controls = [Measurement::new(Fail(Failure::Timeout)); 2];
        c.checks
            .get_mut(&(Youtube, VideoQuic))
            .unwrap()
            .observed_protocol = Some(Protocol::Http2);
        r.core.apply(seq, Event::Cycle(c)).unwrap();
    }
    let rows = &r.core.monitor.snapshot().streams[&scenario::catalog()[0]].series;
    for series in [Series::Network, Series::Service(Youtube, VideoQuic)] {
        assert_eq!(
            rows[&series].latest.unwrap().assessed,
            Unknown(UnknownReason::BaselineConflict)
        );
    }
    assert!(r.core.incidents.active.is_empty());
}
