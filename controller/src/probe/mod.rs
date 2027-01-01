//! Strict offline replay and shared observation model.
mod classify;
#[cfg(any(feature = "lab", feature = "probe-live"))]
pub mod live;
mod model;

use classify::{Status, Verdict};
use model::{Direction, Error, Flow, Session};
use serde::Serialize;
use std::collections::HashSet;

pub const MAX_BYTES: usize = 512 * 1024;

#[derive(Serialize)]
pub struct Report {
    schema: u8,
    dataset: &'static str,
    window_ms: u32,
    wait_ms: u32,
    tested: bool,
    rows: Vec<Row>,
    summary: Summary,
}
#[derive(Default, Serialize)]
struct Summary {
    flows: usize,
    remote_ips: usize,
    observed: usize,
    failed: usize,
    unknown: usize,
}
#[derive(Serialize)]
struct Row {
    flow: Flow,
    packets_out: u32,
    packets_in: u32,
    bytes_out: u64,
    bytes_in: u64,
    first_reverse_ms: Option<u32>,
    first_inbound_payload_ms: Option<u32>,
    result: Verdict,
}
fn analyze(flow: Flow, window: u32, wait: u32) -> Row {
    let result = classify::classify(&flow, window, wait);
    let mut r = Row {
        flow,
        packets_out: 0,
        packets_in: 0,
        bytes_out: 0,
        bytes_in: 0,
        first_reverse_ms: None,
        first_inbound_payload_ms: None,
        result,
    };
    let mut start = None;
    for e in &r.flow.events {
        match e.kind.direction() {
            Direction::Out => {
                r.packets_out += 1;
                r.bytes_out += u64::from(e.bytes);
                start.get_or_insert(e.ms);
            }
            Direction::In => {
                r.packets_in += 1;
                r.bytes_in += u64::from(e.bytes);
                if let Some(t) = start {
                    r.first_reverse_ms.get_or_insert(e.ms - t);
                    if e.kind.in_payload() {
                        r.first_inbound_payload_ms.get_or_insert(e.ms - t);
                    }
                }
            }
        }
    }
    r
}
pub fn replay(bytes: &[u8]) -> Result<Report, Error> {
    if bytes.len() > MAX_BYTES {
        return Err("input_too_large");
    }
    if bytes.iter().find(|x| !x.is_ascii_whitespace()) != Some(&b'{') {
        return Err("invalid_json");
    }
    let s: Session = serde_json::from_slice(bytes).map_err(|_| "invalid_schema")?;
    s.validate()?;
    let mut ips = HashSet::new();
    let mut summary = Summary {
        flows: s.flows.len(),
        ..Default::default()
    };
    let rows = s
        .flows
        .into_iter()
        .map(|f| {
            ips.insert(f.remote);
            let r = analyze(f, s.window_ms, s.wait_ms);
            match r.result.status {
                Status::Observed => summary.observed += 1,
                Status::Unknown => summary.unknown += 1,
                _ => summary.failed += 1,
            }
            r
        })
        .collect();
    summary.remote_ips = ips.len();
    Ok(Report {
        schema: 1,
        dataset: "demo",
        window_ms: s.window_ms,
        wait_ms: s.wait_ms,
        tested: false,
        summary,
        rows,
    })
}

#[cfg(test)]
mod tests;
