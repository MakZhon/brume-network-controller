use super::*;
mod multi_service;
use crate::health::{CheckId, Cycle, Failure, Measurement, Outcome, Series, ServiceId, Status};

const TCP: Series = Series::Service(ServiceId::Youtube, CheckId::VideoTcp);

fn cycle(at: u64, seq: u64, outcome: Outcome) -> (u64, Event) {
    let stream = scenario::catalog()[0].clone();
    let checks = [(
        (ServiceId::Youtube, CheckId::VideoTcp),
        Measurement::new(outcome),
    )]
    .into();
    (
        at,
        Event::Cycle(Cycle {
            stream,
            revision: Revision(1),
            seq,
            observed_at: at,
            controls: [Measurement::new(Outcome::Pass); 2],
            checks,
        }),
    )
}

#[test]
fn delayed_wakeup_replays_at_original_times_then_expires() {
    let events = (1..=6).map(|seq| {
        cycle(
            seq,
            seq,
            if seq <= 3 {
                Outcome::Fail(Failure::Stall)
            } else {
                Outcome::Pass
            },
        )
    });
    let mut late = Replay::new(Scenario::Demo, Box::new(events.clone())).unwrap();
    let mut regular = Replay::new(Scenario::Demo, Box::new(events)).unwrap();
    for now in 1..=95 {
        regular.advance_to(now).unwrap();
    }
    let key = &scenario::catalog()[0];
    assert_eq!(
        regular.core.monitor.snapshot().streams[key].series[&TCP].status,
        Status::Healthy
    );
    regular.advance_to(96).unwrap();
    assert_eq!(
        regular.core.monitor.snapshot().streams[key].series[&TCP].status,
        Status::Stale
    );
    let expected = regular.publish(1000, 1).unwrap();
    let actual = late.publish(1000, 1).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(actual.incidents.completed[0].closed.at_s, 6);
    assert_eq!(actual.health.streams[key].last.unwrap().received_at, 6);
    let row = &actual.hour.streams[0].series[&TCP];
    assert_eq!(row.completed[0].unwrap().pass, 3);
    assert_eq!(row.completed[0].unwrap().fail, 3);
    assert!(row.completed.iter().skip(1).all(Option::is_none));
    assert!(row.current.is_none());
}

#[test]
fn half_open_intervals_skip_duplicates_and_preserve_missing_values() {
    use crate::health::UnknownReason;
    let pass = Outcome::Pass;
    let fail = Outcome::Fail(Failure::Timeout);
    let events = [
        cycle(0, 1, pass),
        cycle(1, 2, fail),
        cycle(2, 3, Outcome::Unknown(UnknownReason::ExpiredMedia)),
        cycle(59, 4, Outcome::UnsupportedTransport),
        cycle(60, 4, pass),
        cycle(60, 5, fail),
        cycle(61, 1, pass),
        cycle(180, 6, Outcome::UnsupportedTransport),
        cycle(599, 7, pass),
        cycle(600, 8, fail),
    ];
    let mut replay = Replay::new(Scenario::Demo, Box::new(events.into_iter())).unwrap();
    replay.advance_to(59).unwrap();
    assert!(
        replay.core.hour.streams[0].series[&TCP]
            .completed
            .is_empty()
    );
    replay.advance_to(600).unwrap();
    assert_eq!(replay.core.monitor.snapshot().ignored_cycles, 2);
    let hour = &replay.core.hour.streams[0].series[&TCP];
    assert_eq!(hour.completed.len(), 10);
    let first = hour.completed[0].unwrap();
    assert_eq!(
        (first.pass, first.fail, first.unknown, first.unsupported),
        (1, 1, 1, 1)
    );
    assert_eq!(first.success_percent(), Some(50.0));
    assert_eq!(hour.completed[1].unwrap().success_percent(), Some(0.0));
    assert_eq!(hour.completed[2], None);
    assert_eq!(hour.completed[3].unwrap().success_percent(), None);
    assert_eq!(hour.completed[9].unwrap().success_percent(), Some(100.0));
    let json = serde_json::to_value(hour).unwrap();
    assert_eq!(json["completed_total"]["valid"], 4);
    assert_eq!(json["completed_total"]["skipped"], 3);
    assert_eq!(json["completed_total"]["success_percent"], 50.0);
    let day = &replay.core.day.streams[0].series[&TCP];
    assert_eq!(day.completed.len(), 1);
    assert_eq!(day.completed[0].unwrap().success_percent(), Some(50.0));
    assert_eq!(day.current, hour.current);
    assert_eq!(day.current.unwrap().fail, 1);
    assert!(replay.core.day.streams[1].series[&TCP].completed[0].is_none());
}

#[test]
fn retention_boundary_and_large_jump_do_not_replay_or_fill_gaps() {
    let mut replay = Replay::new(
        Scenario::Demo,
        Box::new(std::iter::once(cycle(0, 1, Outcome::Pass))),
    )
    .unwrap();
    for (at, hour_has_vote, day_has_vote) in [
        (3600, true, true),
        (3660, false, true),
        (86400, false, true),
        (87000, false, false),
        (u64::MAX, false, false),
    ] {
        replay.advance_to(at).unwrap();
        for (grid, has_vote) in [
            (&replay.core.hour, hour_has_vote),
            (&replay.core.day, day_has_vote),
        ] {
            let row = &grid.streams[0].series[&TCP];
            assert_eq!(
                row.completed.iter().flatten().count(),
                usize::from(has_vote)
            );
            assert!(row.current.is_none());
        }
        assert_eq!(replay.core.monitor.snapshot().accepted_cycles, 1);
    }
}

#[test]
fn revision_does_not_mix_votes_or_close_another_stream() {
    let key = scenario::catalog()[0].clone();
    let mut other = cycle(0, 1, Outcome::Pass);
    if let Event::Cycle(cycle) = &mut other.1 {
        cycle.stream = scenario::catalog()[1].clone();
    }
    let mut new = cycle(90, 1, Outcome::Pass);
    if let Event::Cycle(cycle) = &mut new.1 {
        cycle.revision = Revision(2);
    }
    let stall = Outcome::Fail(Failure::Stall);
    let events = [
        other,
        cycle(0, 1, stall),
        cycle(30, 2, stall),
        cycle(60, 3, stall),
        (
            90,
            Event::Revision {
                stream: key.clone(),
                revision: Revision(2),
            },
        ),
        new,
        cycle(95, 4, stall),
    ];
    let mut replay = Replay::new(Scenario::Demo, Box::new(events.into_iter())).unwrap();
    replay.advance_to(95).unwrap();
    let snapshot = replay.core.monitor.snapshot();
    assert_eq!((snapshot.accepted_cycles, snapshot.ignored_cycles), (5, 1));
    assert_eq!(snapshot.streams[&key].series[&TCP].status, Status::Healthy);
    assert_eq!(replay.core.incidents.completed.len(), 1);
    let incident = &replay.core.incidents.completed[0];
    assert_eq!(incident.opened.id, incident.closed.id);
    assert_eq!(
        incident.closed.change,
        Change::Superseded { by: Revision(2) }
    );
    for grid in [&replay.core.hour, &replay.core.day] {
        let changed = &grid.streams[0];
        assert_eq!(changed.revision, Revision(2));
        let row = &changed.series[&TCP];
        assert!(row.completed.iter().all(Option::is_none));
        assert_eq!(row.current.unwrap().success_percent(), Some(100.0));
        let other = &grid.streams[1].series[&TCP];
        assert_eq!(
            other
                .completed
                .iter()
                .chain([&other.current])
                .flatten()
                .count(),
            1
        );
    }
}
