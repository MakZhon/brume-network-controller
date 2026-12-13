use crate::{
    domain::{EngineState, QueueState},
    platform::Scenario,
};
use serde::Serialize;
use std::{collections::VecDeque, sync::Mutex};

const CAPACITY: usize = 32;

#[derive(Clone, Copy, Serialize)]
pub struct Event {
    pub timestamp: u64,
    pub scenario: Scenario,
    pub engine: EngineState,
    pub firewall: QueueState,
}

#[derive(Default)]
pub struct History(Mutex<VecDeque<Event>>);

impl History {
    pub fn record(&self, event: Event) -> Vec<Event> {
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if entries.len() == CAPACITY {
            entries.pop_back();
        }
        entries.push_front(event);
        entries.iter().copied().collect()
    }
}
