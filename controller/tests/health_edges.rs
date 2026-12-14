use brume_controller::health::*;
use std::collections::BTreeMap;

const POLICY: Policy = Policy {
    window: 5,
    open_failures: 3,
    recovery_passes: 3,
    stale_after_s: 90,
};
const VIDEO: Series = Series::Service(ServiceId::Youtube, CheckId::VideoTcp);
const STALL: Outcome = Outcome::Fail(Failure::Stall);
const PASS: Outcome = Outcome::Pass;

fn pc() -> StreamKey {
    StreamKey {
        probe_id: "a".into(),
        path: Path::Forward,
        family: Family::V4,
    }
}

fn cycle(seq: u64, outcome: Outcome) -> Cycle {
    Cycle {
        stream: pc(),
        revision: Revision(1),
        seq,
        observed_at: seq,
        controls: [Measurement::new(PASS); 2],
        checks: BTreeMap::from([(
            (ServiceId::Youtube, CheckId::VideoTcp),
            Measurement::new(outcome),
        )]),
    }
}

fn monitor() -> Monitor {
    Monitor::new(POLICY, Revision(1), [pc()]).unwrap()
}

fn video(model: &Monitor) -> &SeriesState {
    &model.snapshot().streams[&pc()].series[&VIDEO]
}

fn feed(model: &mut Monitor, seq: u64, outcome: Outcome) -> Vec<Transition> {
    model.apply(seq, Event::Cycle(cycle(seq, outcome))).unwrap()
}

fn with_incident() -> (Monitor, IncidentId) {
    let mut model = monitor();
    assert!(feed(&mut model, 1, STALL).is_empty());
    assert!(feed(&mut model, 2, STALL).is_empty());
    let events = feed(&mut model, 3, STALL);
    assert_eq!(events.len(), 1);
    let opened = &events[0];
    assert_eq!(opened.change, Change::Opened(Failure::Stall));
    assert_eq!(opened.id.series, VIDEO);
    assert_eq!(opened.id.opened_seq, 3);
    assert_eq!(opened.seq, 3);
    assert_eq!(opened.evidence.len(), 3);
    (model, opened.id.clone())
}

#[test]
fn incident_survives_repeat_failures_and_is_not_reused_after_recovery() {
    let (mut model, id) = with_incident();
    assert!(feed(&mut model, 4, STALL).is_empty());
    for seq in 5..=6 {
        assert!(feed(&mut model, seq, PASS).is_empty());
        assert_eq!(video(&model).active.as_ref(), Some(&id));
        assert_eq!(video(&model).status, Status::Degraded);
    }
    let closed = feed(&mut model, 7, PASS);
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].change, Change::Recovered);
    assert_eq!(closed[0].id, id);
    assert_eq!(closed[0].evidence.len(), 5);
    assert_eq!(closed[0].evidence[0].stamp.seq, 3);
    assert!(video(&model).window.is_empty());
    assert_eq!(video(&model).status, Status::Healthy);
    for seq in 8..=9 {
        assert!(feed(&mut model, seq, STALL).is_empty());
    }
    assert_ne!(feed(&mut model, 10, STALL)[0].id, id);
}

#[test]
fn receipt_clock_expires_at_90_without_resetting_id_or_sequence() {
    let (mut model, id) = with_incident();
    model.apply(20, Event::Cycle(cycle(4, PASS))).unwrap();
    assert_eq!(video(&model).latest.unwrap().stamp.observed_at, 4);
    model.apply(109, Event::Tick).unwrap();
    assert_eq!(video(&model).status, Status::Degraded);
    assert_eq!(video(&model).recovery_streak, 1);
    // At 90 s even a duplicate must allow expiration but cannot refresh the stream.
    assert!(
        model
            .apply(110, Event::Cycle(cycle(4, PASS)))
            .unwrap()
            .is_empty()
    );
    assert_eq!(video(&model).status, Status::Stale);
    assert_eq!(video(&model).active.as_ref(), Some(&id));
    assert!(video(&model).window.is_empty());
    assert_eq!(video(&model).recovery_streak, 0);
    assert_eq!(model.snapshot().ignored_cycles, 1);
    assert_eq!(
        model.snapshot().streams[&pc()].last.unwrap().received_at,
        20
    );
    for seq in 5..=6 {
        assert!(
            model
                .apply(110, Event::Cycle(cycle(seq, PASS)))
                .unwrap()
                .is_empty()
        );
    }
    let events = model.apply(110, Event::Cycle(cycle(7, PASS))).unwrap();
    assert_eq!(events[0].id, id);
    assert_eq!(events[0].change, Change::Recovered);
}

#[test]
fn reads_and_replayed_cycles_do_not_produce_votes() {
    let (mut model, _) = with_incident();
    let mut before = model.snapshot().clone();
    for _ in 0..100 {
        assert_eq!(model.snapshot(), &before);
    }
    for seq in [3, 2, 1] {
        assert!(
            model
                .apply(6, Event::Cycle(cycle(seq, PASS)))
                .unwrap()
                .is_empty()
        );
        before.ignored_cycles += 1;
        assert_eq!(model.snapshot(), &before);
    }
}

#[test]
fn only_explicit_newer_revision_supersedes_even_when_stale() {
    let (mut model, id) = with_incident();
    let revision = |n| Event::Revision {
        stream: pc(),
        revision: Revision(n),
    };
    let mut next = cycle(1, STALL);
    next.revision = Revision(2);
    assert!(model.apply(5, Event::Cycle(next)).unwrap().is_empty());
    assert_eq!(model.snapshot().ignored_cycles, 1);
    assert!(model.apply(5, revision(1)).unwrap().is_empty());
    let changes = model.apply(93, revision(2)).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].id, id);
    assert_eq!(changes[0].change, Change::Superseded { by: Revision(2) });
    assert_eq!(changes[0].seq, 3);
    assert_eq!(changes[0].evidence.last().unwrap().stamp.received_at, 3);
    assert_eq!(video(&model), &SeriesState::default());
    for seq in 1..=3 {
        let mut next = cycle(seq, STALL);
        next.revision = Revision(2);
        model.apply(94, Event::Cycle(next)).unwrap();
    }
    assert!(model.apply(95, revision(1)).unwrap().is_empty());
    let new_id = video(&model).active.as_ref().unwrap();
    assert_eq!(new_id.revision, Revision(2));
    assert_ne!(new_id, &id);
}

#[test]
fn same_probe_different_paths_expire_independently_on_other_events() {
    let output = StreamKey {
        path: Path::Output,
        ..pc()
    };
    let mut model = Monitor::new(POLICY, Revision(1), [pc(), output.clone()]).unwrap();
    feed(&mut model, 1, STALL);
    assert_eq!(
        model.snapshot().streams[&output].series[&VIDEO].status,
        Status::Unknown
    );
    let mut other = cycle(1, PASS);
    other.stream = output.clone();
    model.apply(91, Event::Cycle(other)).unwrap();
    assert_eq!(video(&model).status, Status::Stale);
    assert_eq!(
        model.snapshot().streams[&output].series[&VIDEO].status,
        Status::Healthy
    );
    assert_eq!(model.snapshot().accepted_cycles, 2);
}

#[test]
fn suppressed_raw_measurement_and_optional_metrics_survive_classification() {
    let mut model = monitor();
    let mut input = cycle(1, STALL);
    input.controls = [Measurement::new(Outcome::Fail(Failure::Timeout)); 2];
    let raw = Measurement {
        http_code: Some(403),
        media_bytes: Some(0),
        duration_ms: Some(500),
        ..Measurement::new(Outcome::Unknown(UnknownReason::ExpiredMedia))
    };
    input
        .checks
        .insert((ServiceId::Youtube, CheckId::VideoTcp), raw);
    model.apply(1, Event::Cycle(input)).unwrap();
    let sample = video(&model).latest.unwrap();
    assert_eq!(
        sample.assessed,
        Outcome::Unknown(UnknownReason::BaselineDown)
    );
    assert_eq!(sample.raw, Raw::Service(Some(raw)));
    assert_eq!(raw.ttfb_ms, None);
}

#[test]
fn missing_and_unsupported_break_streak_without_closing_incident() {
    let (mut model, id) = with_incident();
    for seq in [4, 5] {
        feed(&mut model, seq, PASS);
    }
    feed(&mut model, 6, Outcome::UnsupportedTransport);
    assert_eq!(video(&model).status, Status::Unsupported);
    assert_eq!(video(&model).recovery_streak, 0);
    feed(&mut model, 7, PASS);
    let mut missing = cycle(8, PASS);
    missing.checks.clear();
    model.apply(8, Event::Cycle(missing)).unwrap();
    assert_eq!(video(&model).active.as_ref(), Some(&id));
    assert_eq!(video(&model).recovery_streak, 0);
    assert_eq!(video(&model).latest.unwrap().raw, Raw::Service(None));
    assert_eq!(
        video(&model).latest.unwrap().assessed,
        Outcome::Unknown(UnknownReason::Missing)
    );
}

#[test]
fn simultaneous_incidents_have_distinct_ids_and_bounded_windows() {
    let mut model = monitor();
    for seq in 1..=1_000 {
        let mut input = cycle(seq, STALL);
        input.checks.insert(
            (ServiceId::Youtube, CheckId::ApiQuic),
            Measurement::new(STALL),
        );
        let changes = model.apply(seq, Event::Cycle(input)).unwrap();
        if seq == 3 {
            assert_eq!(changes.len(), 2);
            assert_ne!(changes[0].id, changes[1].id);
        } else {
            assert!(changes.is_empty());
        }
    }
    let rows = &model.snapshot().streams[&pc()].series;
    assert_eq!(rows.len(), 7);
    for row in rows.values() {
        assert_eq!(row.window.len(), POLICY.window);
        assert_eq!(row.window[0].stamp.seq, 996);
    }
}

#[test]
fn invalid_policy_stream_and_backwards_time_are_rejected_atomically() {
    let invalid = Policy {
        open_failures: 6,
        ..POLICY
    };
    assert!(matches!(
        Monitor::new(invalid, Revision(1), [pc()]),
        Err(ModelError::InvalidPolicy)
    ));
    let mut model = monitor();
    feed(&mut model, 2, PASS);
    let before = model.snapshot().clone();
    let mut unlisted = cycle(3, STALL);
    unlisted.stream.family = Family::V6;
    assert_eq!(
        model.apply(100, Event::Cycle(unlisted)),
        Err(ModelError::UnknownStream)
    );
    assert_eq!(model.apply(1, Event::Tick), Err(ModelError::TimeReversed));
    assert_eq!(model.snapshot(), &before);
    assert!(model.apply(2, Event::Tick).unwrap().is_empty());
}

#[test]
fn duplicate_stream_keys_are_rejected_before_sampling() {
    // Two aliases for one key would share a single sequence counter.
    let other = StreamKey {
        family: Family::V6,
        ..pc()
    };
    assert!(matches!(
        Monitor::new(POLICY, Revision(1), [pc(), other, pc()]),
        Err(ModelError::DuplicateStream)
    ));
}

#[test]
fn same_probe_and_sequence_are_independent_across_ip_families() {
    let ipv6 = StreamKey {
        family: Family::V6,
        ..pc()
    };
    let mut model = Monitor::new(POLICY, Revision(1), [pc(), ipv6.clone()]).unwrap();
    for seq in 1..=3 {
        assert!(feed(&mut model, seq, PASS).is_empty());
        let mut v6 = cycle(seq, STALL);
        v6.stream = ipv6.clone();
        model.apply(seq, Event::Cycle(v6)).unwrap();
    }
    let snap = model.snapshot();
    assert_eq!((snap.accepted_cycles, snap.ignored_cycles), (6, 0));
    assert_eq!(video(&model).status, Status::Healthy);
    let v6 = &snap.streams[&ipv6].series[&VIDEO];
    assert_eq!(v6.status, Status::Degraded);
    assert_eq!(v6.active.as_ref().unwrap().stream, ipv6);
}

#[test]
fn network_and_video_incidents_recover_independently() {
    let (mut model, video_id) = with_incident();
    for seq in 4..=6 {
        let mut outage = cycle(seq, STALL);
        outage.controls = [Measurement::new(Outcome::Fail(Failure::Timeout)); 2];
        let changes = model.apply(seq, Event::Cycle(outage)).unwrap();
        assert_eq!(changes.len(), usize::from(seq == 6));
    }
    assert_eq!(video(&model).status, Status::Unknown);
    assert_eq!(video(&model).active.as_ref(), Some(&video_id));
    let network_id = model.snapshot().streams[&pc()].series[&Series::Network]
        .active
        .clone()
        .unwrap();
    assert!(feed(&mut model, 7, STALL).is_empty());
    assert!(feed(&mut model, 8, PASS).is_empty());
    let recovered = feed(&mut model, 9, PASS);
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].id, network_id);
    assert_eq!(recovered[0].change, Change::Recovered);
    assert_eq!(video(&model).recovery_streak, 2);
    let recovered = feed(&mut model, 10, PASS);
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].id, video_id);
    assert_eq!(recovered[0].change, Change::Recovered);
}
