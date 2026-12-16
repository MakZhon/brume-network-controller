//! Deterministic M2A classifier. No clock, scheduler, HTTP or retained event log.
mod catalog;
mod model;

pub use catalog::{Catalog, Check, CheckId, Protocol, ServiceId};
pub use model::*;
use std::collections::{BTreeMap, btree_map::Entry};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("thresholds must be positive and opening must fit in the window")]
    InvalidPolicy,
    #[error("stream is not in the initial catalog")]
    UnknownStream,
    #[error("duplicate stream key in the initial catalog")]
    DuplicateStream,
    #[error("the catalog requires exactly one shared network check")]
    InvalidNetwork,
    #[error("duplicate check in the catalog: {0:?}")]
    DuplicateCheck(Series),
    #[error("duplicate external series name: {0}")]
    DuplicateName(&'static str),
    #[error("check is not in the active catalog: {0:?}")]
    UnknownCheck(Series),
    #[error("collector time cannot move backwards")]
    TimeReversed,
}

pub struct Monitor {
    policy: Policy,
    now: u64,
    state: Snapshot,
}

impl Monitor {
    pub fn new(
        policy: Policy,
        initial_revision: Revision,
        streams: impl IntoIterator<Item = StreamKey>,
    ) -> Result<Self, ModelError> {
        Self::with_catalog(policy, initial_revision, streams, Catalog::Youtube)
    }

    pub fn with_catalog(
        policy: Policy,
        initial_revision: Revision,
        streams: impl IntoIterator<Item = StreamKey>,
        checks: Catalog,
    ) -> Result<Self, ModelError> {
        if policy.open_failures == 0
            || policy.open_failures > policy.window
            || policy.recovery_passes == 0
            || policy.stale_after_s == 0
        {
            return Err(ModelError::InvalidPolicy);
        }
        catalog::validate(catalog::CHECKS)?;
        let mut catalog = BTreeMap::new();
        for key in streams {
            // Sharing a key would also merge sequence numbers and incident windows.
            let Entry::Vacant(slot) = catalog.entry(key) else {
                return Err(ModelError::DuplicateStream);
            };
            slot.insert(StreamState::new(initial_revision, checks));
        }
        Ok(Self {
            policy,
            now: 0,
            state: Snapshot {
                streams: catalog,
                ..Snapshot::default()
            },
        })
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.state
    }

    /// `now` is monotonic receipt time in virtual seconds, not the probe's clock.
    pub fn apply(&mut self, now: u64, event: Event) -> Result<Vec<Transition>, ModelError> {
        if now < self.now {
            return Err(ModelError::TimeReversed);
        }
        match &event {
            Event::Revision { stream, .. } if !self.state.streams.contains_key(stream) => {
                return Err(ModelError::UnknownStream);
            }
            Event::Cycle(cycle) => {
                let state = self
                    .state
                    .streams
                    .get(&cycle.stream)
                    .ok_or(ModelError::UnknownStream)?;
                for &(service, check) in cycle.checks.keys() {
                    let key = Series::Service(service, check);
                    if !state.series.contains_key(&key) {
                        return Err(ModelError::UnknownCheck(key));
                    }
                }
            }
            _ => {}
        }

        self.now = now;
        for stream in self.state.streams.values_mut() {
            stream.expire(now, self.policy.stale_after_s);
        }
        let mut changes = Vec::new();
        match event {
            Event::Tick => {}
            Event::Revision { stream, revision } => {
                let state = self
                    .state
                    .streams
                    .get_mut(&stream)
                    .ok_or(ModelError::UnknownStream)?;
                if revision > state.revision {
                    state.supersede(now, revision, &mut changes);
                }
            }
            Event::Cycle(cycle) => {
                let state = self
                    .state
                    .streams
                    .get_mut(&cycle.stream)
                    .ok_or(ModelError::UnknownStream)?;
                if cycle.revision != state.revision
                    || state.last.is_some_and(|s| cycle.seq <= s.seq)
                {
                    self.state.ignored_cycles += 1;
                } else {
                    state.accept(now, &cycle, self.policy, &mut changes);
                    self.state.accepted_cycles += 1;
                }
            }
        }
        Ok(changes)
    }
}

impl Measurement {
    fn assessed(self, series: Series) -> Outcome {
        // Legacy fixtures already provide normalized outcomes. Never infer a
        // negotiated protocol from the requested check. A transfer on a
        // different protocol can neither open nor recover this incident.
        if let (Outcome::Pass | Outcome::Fail(_), Some(actual)) =
            (self.outcome, self.observed_protocol)
            && let Some(expected) = series.definition().and_then(|d| d.expected_protocol)
            && !actual.satisfies(expected)
        {
            // Before response headers a strict H2 attempt may confirm only TCP.
            // Retain that raw evidence and count the failure of the attempt.
            // A successful TCP exchange alone can never confirm H2 recovery.
            if expected == Protocol::Http2
                && actual == Protocol::Tcp
                && matches!(self.outcome, Outcome::Fail(_))
                && self.http_code.is_none()
            {
                return self.outcome;
            }
            return Outcome::Unknown(UnknownReason::ProtocolMismatch);
        }
        self.outcome
    }
}

impl Cycle {
    fn baseline(&self) -> Outcome {
        use Outcome::*;
        match self.controls.map(|m| m.assessed(Series::Network)) {
            [Pass, _] | [_, Pass] => Pass,
            // Even a successful fallback contradicts a total outage, though
            // it cannot satisfy the originally requested service protocol.
            [Fail(_), Fail(_)] if self.checks.values().any(|m| m.outcome == Pass) => {
                Unknown(UnknownReason::BaselineConflict)
            }
            [Fail(_), Fail(_)] => Fail(Failure::BaselineDown),
            _ => Unknown(UnknownReason::BaselineMissing),
        }
    }

    fn sample(&self, stamp: Stamp, series: Series, baseline: Outcome) -> Sample {
        match series {
            Series::Network => Sample {
                stamp,
                raw: Raw::Controls(self.controls),
                assessed: baseline,
            },
            Series::Service(service, check) => {
                let raw = self.checks.get(&(service, check)).copied();
                let assessed = match baseline {
                    Outcome::Pass => raw.map_or(Outcome::Unknown(UnknownReason::Missing), |m| {
                        m.assessed(series)
                    }),
                    Outcome::Fail(_) => Outcome::Unknown(UnknownReason::BaselineDown),
                    other => other,
                };
                Sample {
                    stamp,
                    raw: Raw::Service(raw),
                    assessed,
                }
            }
        }
    }
}

impl StreamState {
    fn new(revision: Revision, checks: Catalog) -> Self {
        let series = checks
            .checks()
            .map(|check| (check.key(), SeriesState::default()))
            .collect();
        Self {
            revision,
            last: None,
            series,
        }
    }

    fn expire(&mut self, now: u64, stale_after_s: u64) {
        if self
            .last
            .is_some_and(|s| now - s.received_at >= stale_after_s)
        {
            for row in self.series.values_mut() {
                row.status = Status::Stale;
                row.window.clear();
                row.recovery_streak = 0;
            }
        }
    }

    fn supersede(&mut self, now: u64, revision: Revision, changes: &mut Vec<Transition>) {
        for row in self.series.values_mut() {
            if let (Some(id), Some(last)) = (row.active.take(), self.last) {
                changes.push(row.transition(
                    id,
                    Change::Superseded { by: revision },
                    now,
                    last.seq,
                ));
            }
            *row = SeriesState::default();
        }
        self.revision = revision;
        self.last = None;
    }

    fn accept(&mut self, now: u64, cycle: &Cycle, policy: Policy, changes: &mut Vec<Transition>) {
        let gap = self.last.is_some_and(|s| cycle.seq - s.seq > 1);
        let stamp = Stamp {
            seq: cycle.seq,
            observed_at: cycle.observed_at,
            received_at: now,
        };
        let baseline = cycle.baseline();
        for (&series, row) in &mut self.series {
            if gap {
                row.recovery_streak = 0;
            }
            let sample = cycle.sample(stamp, series, baseline);
            if let Some(change) = row.record(cycle, series, sample, policy) {
                changes.push(change);
            }
        }
        self.last = Some(stamp);
    }
}

impl SeriesState {
    fn transition(&self, id: IncidentId, change: Change, at_s: u64, seq: u64) -> Transition {
        // A revision can supersede an incident after expiry. Retain the last
        // dated sample as context without putting it back into the voting window.
        let evidence = if self.window.is_empty() {
            self.latest.into_iter().collect()
        } else {
            self.window.iter().copied().collect()
        };
        Transition {
            id,
            change,
            at_s,
            seq,
            evidence,
        }
    }

    fn record(
        &mut self,
        cycle: &Cycle,
        series: Series,
        sample: Sample,
        policy: Policy,
    ) -> Option<Transition> {
        if self.window.len() == policy.window {
            self.window.pop_front();
        }
        self.window.push_back(sample);
        self.latest = Some(sample);
        if sample.assessed != Outcome::Pass {
            self.recovery_streak = 0;
        }
        let outage = match series {
            Series::Network => Status::NetworkOutage,
            Series::Service(..) => Status::Degraded,
        };
        let now = sample.stamp.received_at;
        match sample.assessed {
            Outcome::Unknown(_) => self.status = Status::Unknown,
            Outcome::UnsupportedTransport => self.status = Status::Unsupported,
            Outcome::Fail(_) if self.active.is_some() => self.status = outage,
            Outcome::Fail(reason) => {
                let failures = self
                    .window
                    .iter()
                    .filter(|s| matches!(s.assessed, Outcome::Fail(_)))
                    .count();
                if failures >= policy.open_failures {
                    let id = IncidentId {
                        stream: cycle.stream.clone(),
                        revision: cycle.revision,
                        series,
                        opened_seq: cycle.seq,
                    };
                    self.active = Some(id.clone());
                    self.status = outage;
                    return Some(self.transition(id, Change::Opened(reason), now, cycle.seq));
                }
                self.status = Status::Suspect;
            }
            Outcome::Pass if self.active.is_none() => self.status = Status::Healthy,
            Outcome::Pass => {
                self.recovery_streak += 1;
                self.status = outage;
                if self.recovery_streak == policy.recovery_passes {
                    let id = self.active.take()?;
                    let change = self.transition(id, Change::Recovered, now, cycle.seq);
                    self.status = Status::Healthy;
                    self.recovery_streak = 0;
                    self.window.clear();
                    return Some(change);
                }
            }
        }
        None
    }
}
