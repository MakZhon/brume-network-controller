use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Output,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    V4,
    V6,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct StreamKey {
    pub probe_id: String,
    pub path: Path,
    pub family: Family,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Revision(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Web,
    Api,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Transport {
    Tcp,
    Quic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Series {
    Network,
    Service(Target, Transport),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Unspecified,
    Timeout,
    Stall,
    BaselineDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownReason {
    Missing,
    ExpiredMedia,
    BaselineDown,
    BaselineMissing,
    BaselineConflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail(Failure),
    Unknown(UnknownReason),
    UnsupportedTransport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Measurement {
    #[serde(flatten)]
    pub outcome: Outcome,
    pub http_code: Option<u16>,
    pub ttfb_ms: Option<u32>,
    pub duration_ms: Option<u32>,
    pub media_bytes: Option<u64>,
}

impl Measurement {
    pub fn new(outcome: Outcome) -> Self {
        Self {
            outcome,
            http_code: None,
            ttfb_ms: None,
            duration_ms: None,
            media_bytes: None,
        }
    }
}

/// One final result per check. Missing controls use Unknown(Missing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cycle {
    pub stream: StreamKey,
    pub revision: Revision,
    pub seq: u64,
    pub observed_at: u64,
    pub controls: [Measurement; 2],
    pub checks: BTreeMap<(Target, Transport), Measurement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Cycle(Cycle),
    Revision {
        stream: StreamKey,
        revision: Revision,
    },
    Tick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub window: usize,
    pub open_failures: usize,
    pub recovery_passes: usize,
    pub stale_after_s: u64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Unknown,
    Unsupported,
    Stale,
    Healthy,
    Suspect,
    Degraded,
    NetworkOutage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Stamp {
    pub seq: u64,
    pub observed_at: u64,
    pub received_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Raw {
    Controls([Measurement; 2]),
    Service(Option<Measurement>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Sample {
    pub stamp: Stamp,
    pub raw: Raw,
    /// Only this outcome may vote in the incident window.
    pub assessed: Outcome,
}

/// Unique by construction: revisions and accepted sequence numbers only advance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IncidentId {
    pub stream: StreamKey,
    pub revision: Revision,
    pub series: Series,
    pub opened_seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "event", content = "detail", rename_all = "snake_case")]
pub enum Change {
    Opened(Failure),
    Recovered,
    Superseded { by: Revision },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Transition {
    pub id: IncidentId,
    pub change: Change,
    pub at_s: u64,
    /// Supersession references the last accepted cycle of the old revision.
    pub seq: u64,
    pub evidence: Vec<Sample>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct SeriesState {
    pub status: Status,
    pub active: Option<IncidentId>,
    pub recovery_streak: usize,
    /// Retained for diagnosis even after the voting window is cleared.
    pub latest: Option<Sample>,
    pub window: VecDeque<Sample>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamState {
    pub revision: Revision,
    pub last: Option<Stamp>,
    pub series: BTreeMap<Series, SeriesState>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub streams: BTreeMap<StreamKey, StreamState>,
    pub accepted_cycles: u64,
    pub ignored_cycles: u64,
}
