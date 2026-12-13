//! Adapter for the documentation format. Only this test embeds the JSON.
use brume_controller::health::*;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Suite {
    schema_version: u32,
    initial_revision: String,
    stale_after_s: u64,
    window: usize,
    open_failures: usize,
    recovery_passes: usize,
    streams: BTreeMap<String, Source>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Source {
    probe_id: String,
    path: String,
    family: String,
}

impl Source {
    fn key(&self) -> StreamKey {
        StreamKey {
            probe_id: self.probe_id.clone(),
            path: match self.path.as_str() {
                "forward" => Path::Forward,
                "output" => Path::Output,
                other => panic!("invalid path: {other}"),
            },
            family: match self.family.as_str() {
                "v4" => Family::V4,
                "v6" => Family::V6,
                other => panic!("invalid family: {other}"),
            },
        }
    }
}

#[derive(Deserialize)]
struct Case {
    id: String,
    events: Vec<Step>,
    expect: Expected,
}

#[derive(Deserialize)]
struct Step {
    at_s: u64,
    #[serde(flatten)]
    input: Input,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Input {
    Tick,
    Revision {
        stream: String,
        revision: String,
    },
    Cycle {
        stream: String,
        revision: String,
        seq: u64,
        controls: [String; 2],
        checks: BTreeMap<String, String>,
        #[serde(default)]
        reasons: BTreeMap<String, String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    accepted_cycles: u64,
    ignored_cycles: u64,
    series: BTreeMap<String, ExpectedState>,
    transitions: Vec<ExpectedTransition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedState {
    status: String,
    active: bool,
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedTransition {
    at_s: u64,
    series: String,
    event: String,
}

fn revision(value: &str) -> Revision {
    Revision(value.strip_prefix('r').unwrap().parse().unwrap())
}

fn check(name: &str) -> (Target, Transport) {
    let (target, transport) = name.split_once('_').unwrap();
    let target = match target {
        "web" => Target::Web,
        "api" => Target::Api,
        "video" => Target::Video,
        _ => panic!("invalid target: {target}"),
    };
    let transport = match transport {
        "tcp" => Transport::Tcp,
        "quic" => Transport::Quic,
        _ => panic!("invalid transport: {transport}"),
    };
    (target, transport)
}

fn measurement(value: &str, reason: Option<&str>) -> Measurement {
    Measurement::new(match (value, reason) {
        ("pass", None) => Outcome::Pass,
        ("fail", None) => Outcome::Fail(Failure::Unspecified),
        ("fail", Some("timeout")) => Outcome::Fail(Failure::Timeout),
        ("fail", Some("stall")) => Outcome::Fail(Failure::Stall),
        ("unknown", None | Some("missing")) => Outcome::Unknown(UnknownReason::Missing),
        ("unknown", Some("expired_media")) => Outcome::Unknown(UnknownReason::ExpiredMedia),
        ("unsupported", None | Some("unsupported_transport")) => Outcome::UnsupportedTransport,
        _ => panic!("invalid outcome: {value}, {reason:?}"),
    })
}

impl Suite {
    fn event(&self, step: &Step) -> Event {
        match &step.input {
            Input::Tick => Event::Tick,
            Input::Revision {
                stream,
                revision: rev,
            } => Event::Revision {
                stream: self.streams[stream].key(),
                revision: revision(rev),
            },
            Input::Cycle {
                stream,
                revision: rev,
                seq,
                controls,
                checks,
                reasons,
            } => {
                assert!(reasons.keys().all(|key| checks.contains_key(key)));
                Event::Cycle(Cycle {
                    stream: self.streams[stream].key(),
                    revision: revision(rev),
                    seq: *seq,
                    observed_at: step.at_s,
                    controls: controls.each_ref().map(|value| measurement(value, None)),
                    checks: checks
                        .iter()
                        .map(|(key, value)| {
                            (
                                check(key),
                                measurement(value, reasons.get(key).map(String::as_str)),
                            )
                        })
                        .collect(),
                })
            }
        }
    }

    fn series_key(&self, name: &str) -> (StreamKey, Series) {
        let (source, row) = name.split_once('.').unwrap();
        let series = if row == "network" {
            Series::Network
        } else {
            let (target, transport) = check(row);
            Series::Service(target, transport)
        };
        (self.streams[source].key(), series)
    }

    fn replay(&self, case: &Case) -> (Snapshot, Vec<Transition>) {
        let policy = Policy {
            window: self.window,
            open_failures: self.open_failures,
            recovery_passes: self.recovery_passes,
            stale_after_s: self.stale_after_s,
        };
        let mut monitor = Monitor::new(
            policy,
            revision(&self.initial_revision),
            self.streams.values().map(Source::key),
        )
        .unwrap();
        let mut transitions = Vec::new();
        for step in &case.events {
            transitions.extend(monitor.apply(step.at_s, self.event(step)).unwrap());
        }
        (monitor.snapshot().clone(), transitions)
    }
}

fn status_name(status: Status) -> &'static str {
    match status {
        Status::Unknown => "unknown",
        Status::Unsupported => "unsupported",
        Status::Stale => "stale",
        Status::Healthy => "healthy",
        Status::Suspect => "suspect",
        Status::Degraded => "degraded",
        Status::NetworkOutage => "network_outage",
    }
}

fn reason_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Unknown(UnknownReason::Missing) => "missing",
        Outcome::Unknown(UnknownReason::ExpiredMedia) => "expired_media",
        Outcome::Unknown(UnknownReason::BaselineConflict) => "baseline_conflict",
        Outcome::Unknown(UnknownReason::BaselineMissing) => "baseline_missing",
        Outcome::Unknown(UnknownReason::BaselineDown) | Outcome::Fail(Failure::BaselineDown) => {
            "baseline_down"
        }
        Outcome::UnsupportedTransport => "unsupported_transport",
        Outcome::Fail(Failure::Stall) => "stall",
        Outcome::Fail(Failure::Timeout) => "timeout",
        Outcome::Fail(Failure::Unspecified) => "unspecified",
        Outcome::Pass => "pass",
    }
}

#[test]
fn replay_all_documented_cases_twice() {
    let suite: Suite = serde_json::from_str(include_str!("../../docs/M2_CASES.json")).unwrap();
    assert_eq!(suite.schema_version, 1);
    assert_eq!(suite.cases.len(), 20);
    let mut ids = BTreeSet::new();
    for case in &suite.cases {
        let id = &case.id;
        println!("replaying {id}");
        assert!(ids.insert(id), "duplicate case: {id}");
        let run = suite.replay(case);
        assert_eq!(run, suite.replay(case), "non-deterministic replay: {id}");
        let (snapshot, transitions) = run;
        let expected = &case.expect;
        assert_eq!(snapshot.accepted_cycles, expected.accepted_cycles, "{id}");
        assert_eq!(snapshot.ignored_cycles, expected.ignored_cycles, "{id}");
        for (name, want) in &expected.series {
            let (key, series) = suite.series_key(name);
            let row = &snapshot.streams[&key].series[&series];
            assert_eq!(status_name(row.status), want.status, "{id}: {name}");
            assert_eq!(row.active.is_some(), want.active, "{id}: {name}");
            if let Some(reason) = &want.reason {
                assert_eq!(
                    reason_name(row.latest.unwrap().assessed),
                    reason,
                    "{id}: {name}"
                );
            }
        }
        // Keep duplicates and chronological order; normalize only simultaneous changes.
        let mut actual: Vec<_> = transitions
            .into_iter()
            .map(|t| {
                let event = match t.change {
                    Change::Opened(_) => "opened",
                    Change::Recovered => "recovered",
                    Change::Superseded { .. } => "superseded",
                };
                (t.at_s, (t.id.stream, t.id.series), event)
            })
            .collect();
        let mut wanted: Vec<_> = expected
            .transitions
            .iter()
            .map(|t| (t.at_s, suite.series_key(&t.series), t.event.as_str()))
            .collect();
        assert!(actual.windows(2).all(|pair| pair[0].0 <= pair[1].0), "{id}");
        actual.sort();
        wanted.sort();
        assert_eq!(actual, wanted, "transition mismatch: {id}");
    }
}
