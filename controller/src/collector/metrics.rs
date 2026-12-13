use crate::health::{Outcome, Revision, Series, Snapshot, StreamKey, StreamState};
use serde::{Serialize, Serializer};
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub pass: u32,
    pub fail: u32,
    pub unknown: u32,
    pub unsupported: u32,
}

impl Counts {
    fn add(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Pass => self.pass += 1,
            Outcome::Fail(_) => self.fail += 1,
            Outcome::Unknown(_) => self.unknown += 1,
            Outcome::UnsupportedTransport => self.unsupported += 1,
        }
    }

    pub fn success_percent(&self) -> Option<f64> {
        let valid = self.pass + self.fail;
        (valid != 0).then(|| 100.0 * f64::from(self.pass) / f64::from(valid))
    }
}

impl Serialize for Counts {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut row = serializer.serialize_struct("Counts", 7)?;
        row.serialize_field("pass", &self.pass)?;
        row.serialize_field("fail", &self.fail)?;
        row.serialize_field("unknown", &self.unknown)?;
        row.serialize_field("unsupported", &self.unsupported)?;
        row.serialize_field("valid", &(self.pass + self.fail))?;
        row.serialize_field("skipped", &(self.unknown + self.unsupported))?;
        row.serialize_field("success_percent", &self.success_percent())?;
        row.end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Buckets {
    pub completed: VecDeque<Option<Counts>>,
    pub current: Option<Counts>,
}

impl Serialize for Buckets {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        // Weight checks equally, not bucket percentages. Exclude the open interval.
        let total = self
            .completed
            .iter()
            .flatten()
            .copied()
            .reduce(|a, b| Counts {
                pass: a.pass + b.pass,
                fail: a.fail + b.fail,
                unknown: a.unknown + b.unknown,
                unsupported: a.unsupported + b.unsupported,
            });
        let mut row = serializer.serialize_struct("Buckets", 3)?;
        row.serialize_field("completed", &self.completed)?;
        row.serialize_field("completed_total", &total)?;
        row.serialize_field("current", &self.current)?;
        row.end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StreamMetrics {
    pub key: StreamKey,
    pub revision: Revision,
    pub series: BTreeMap<Series, Buckets>,
}

/// All rows share one aligned virtual time axis. `None` is a gap, not 0% success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Grid {
    pub interval_s: u64,
    pub from_s: u64,
    pub current_start_s: u64,
    pub streams: Vec<StreamMetrics>,
    #[serde(rename = "max_completed")]
    capacity: usize,
}

impl Grid {
    pub(super) fn new(state: &Snapshot, interval_s: u64, capacity: usize) -> Self {
        let streams = state
            .streams
            .iter()
            .map(|(key, stream)| StreamMetrics {
                key: key.clone(),
                revision: stream.revision,
                series: stream
                    .series
                    .keys()
                    .map(|&series| {
                        (
                            series,
                            Buckets {
                                completed: VecDeque::with_capacity(capacity),
                                current: None,
                            },
                        )
                    })
                    .collect(),
            })
            .collect();
        Self {
            interval_s,
            from_s: 0,
            current_start_s: 0,
            streams,
            capacity,
        }
    }

    pub(super) fn advance(&mut self, now: u64) {
        let start = now - now % self.interval_s;
        let steps = (start - self.current_start_s) / self.interval_s;
        if steps == 0 {
            return;
        }
        for row in self.streams.iter_mut().flat_map(|s| s.series.values_mut()) {
            if steps > self.capacity as u64 {
                // Even a very long suspension costs at most one retention window.
                row.completed.clear();
                row.completed.resize(self.capacity, None);
                row.current = None;
                continue;
            }
            for _ in 0..steps {
                if row.completed.len() == self.capacity {
                    row.completed.pop_front();
                }
                row.completed.push_back(row.current.take());
            }
        }
        self.current_start_s = start;
        self.from_s = start.saturating_sub(self.capacity as u64 * self.interval_s);
    }

    pub(super) fn update(&mut self, key: &StreamKey, state: &StreamState, accepted: bool) {
        let stream = self
            .streams
            .iter_mut()
            .find(|s| s.key == *key)
            .expect("fixed monitor catalog");
        if stream.revision != state.revision {
            stream.revision = state.revision;
            for row in stream.series.values_mut() {
                row.completed.iter_mut().for_each(|slot| *slot = None);
                row.current = None;
            }
        }
        if accepted {
            for (series, row) in &mut stream.series {
                let sample = state.series[series]
                    .latest
                    .expect("accepted cycle supplies all rows");
                row.current.get_or_insert_default().add(sample.assessed);
            }
        }
    }
}
