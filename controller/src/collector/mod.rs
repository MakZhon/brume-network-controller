//! One writer for the monitor, incident history and both metric resolutions.
mod internet;
mod live;
pub use internet::{Internet, Sites};
pub mod metrics;
pub use live::{Live, Mode};
mod scenario;

use crate::health::{Change, Event, ModelError, Monitor, Policy, Revision, Snapshot, Transition};
use metrics::Grid;
pub use scenario::{PERIOD_S, Scenario};
use serde::Serialize;
use std::{collections::VecDeque, iter::Peekable, sync::Arc, time::Duration};
use tokio::{
    sync::{oneshot, watch},
    time::{self, Instant, MissedTickBehavior},
};

pub const POLICY: Policy = Policy {
    window: 5,
    open_failures: 3,
    recovery_passes: 3,
    stale_after_s: 90,
};
const HISTORY_LIMIT: usize = 100;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ClosedIncident {
    pub opened: Arc<Transition>,
    pub closed: Transition,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Incidents {
    pub active: Vec<Arc<Transition>>,
    pub completed: VecDeque<Arc<ClosedIncident>>,
}

impl Incidents {
    fn record(&mut self, transition: Transition) {
        match transition.change {
            Change::Opened(_) => self.active.push(Arc::new(transition)),
            Change::Recovered | Change::Superseded { .. } => {
                let index = self
                    .active
                    .iter()
                    .position(|t| t.id == transition.id)
                    .expect("every closing transition follows an opening in the same monitor");
                let opened = self.active.remove(index);
                if self.completed.len() == HISTORY_LIMIT {
                    self.completed.pop_back();
                }
                self.completed.push_front(Arc::new(ClosedIncident {
                    opened,
                    closed: transition,
                }));
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Published {
    pub snapshot_id: u64,
    pub at_s: u64,
    pub scenario: Option<Scenario>,
    pub live: Option<Live>,
    pub finished: bool,
    pub health: Snapshot,
    pub incidents: Incidents,
    pub hour: Grid,
    pub day: Grid,
}

pub type Snapshots<T = Published> = watch::Receiver<Arc<T>>;
impl Published {
    pub fn source(&self) -> &'static str {
        self.live.as_ref().map_or("mock", |l| l.mode.source())
    }
}
type Timeline = Box<dyn Iterator<Item = (u64, Event)> + Send>;

struct Replay {
    scenario: Scenario,
    events: Peekable<Timeline>,
    core: Core,
}

struct Core {
    monitor: Monitor,
    incidents: Incidents,
    hour: Grid,
    day: Grid,
}

impl Replay {
    fn new(scenario: Scenario, events: Timeline) -> Result<Self, ModelError> {
        let monitor = Monitor::with_catalog(
            POLICY,
            Revision(1),
            scenario::catalog(),
            scenario.check_catalog(),
        )?;
        Ok(Self {
            scenario,
            events: events.peekable(),
            core: Core::new(monitor),
        })
    }

    fn advance_to(&mut self, now: u64) -> Result<(), ModelError> {
        // A late wakeup must not turn old observations into fresh recovery votes.
        while let Some((at, event)) = self.events.next_if(|(at, _)| *at <= now) {
            self.core.apply(at, event)?;
        }
        self.core.apply(now, Event::Tick)
    }

    fn publish(&mut self, now: u64, snapshot_id: u64) -> Result<Arc<Published>, ModelError> {
        self.advance_to(now)?;
        Ok(self.core.publish(
            now,
            snapshot_id,
            Some(self.scenario),
            self.events.peek().is_none(),
            None,
        ))
    }
}

impl Core {
    fn new(monitor: Monitor) -> Self {
        Self {
            hour: Grid::new(monitor.snapshot(), 60, 60),
            day: Grid::new(monitor.snapshot(), 600, 144),
            monitor,
            incidents: Incidents::default(),
        }
    }

    fn apply(&mut self, at: u64, event: Event) -> Result<(), ModelError> {
        let key = match &event {
            Event::Cycle(cycle) => Some(cycle.stream.clone()),
            Event::Revision { stream, .. } => Some(stream.clone()),
            Event::Tick => None,
        };
        let previous = self.monitor.snapshot().accepted_cycles;
        for transition in self.monitor.apply(at, event)? {
            self.incidents.record(transition);
        }
        let snapshot = self.monitor.snapshot();
        for grid in [&mut self.hour, &mut self.day] {
            grid.advance(at);
            if let Some(key) = &key {
                grid.update(
                    key,
                    &snapshot.streams[key],
                    snapshot.accepted_cycles != previous,
                );
            }
        }
        Ok(())
    }

    fn publish(
        &self,
        now: u64,
        snapshot_id: u64,
        scenario: Option<Scenario>,
        finished: bool,
        live: Option<Live>,
    ) -> Arc<Published> {
        Arc::new(Published {
            snapshot_id,
            at_s: now,
            scenario,
            finished,
            live,
            health: self.monitor.snapshot().clone(),
            incidents: self.incidents.clone(),
            hour: self.hour.clone(),
            day: self.day.clone(),
        })
    }
}

enum Source {
    Replay(Replay),
    Live(live::Worker),
}

pub struct Collector {
    start: Instant,
    source: Source,
    sender: watch::Sender<Arc<Published>>,
}

impl Collector {
    pub fn new(scenario: Scenario) -> Result<Self, ModelError> {
        let mut replay = Replay::new(scenario, Box::new(scenario.timeline()))?;
        let initial = replay.publish(0, 1)?;
        Ok(Self {
            start: Instant::now(),
            source: Source::Replay(replay),
            sender: watch::Sender::new(initial),
        })
    }

    pub fn subscribe(&self) -> Snapshots {
        self.sender.subscribe()
    }

    /// Consuming `self` prevents two tasks from driving the same replay.
    pub async fn run(self, mut stop: oneshot::Receiver<()>) -> Result<(), ModelError> {
        let mut replay = match self.source {
            Source::Replay(replay) => replay,
            Source::Live(worker) => {
                return Box::pin(worker.run(self.start, self.sender, stop)).await;
            }
        };
        let period = Duration::from_secs(PERIOD_S);
        let mut interval = time::interval_at(self.start + period, period);
        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut id = 1;
        loop {
            tokio::select! {
                biased;
                _ = &mut stop => return Ok(()),
                _ = interval.tick() => {
                    id += 1;
                    let now = self.start.elapsed().as_secs();
                    let view = replay.publish(now, id)?;
                    self.sender.send_replace(view);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
