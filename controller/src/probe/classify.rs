use super::model::{Direction, Flow, Goal, Kind};
use serde::Serialize;

#[derive(Serialize, Debug, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Observed,
    Timeout,
    DnsError,
    Reset,
    Unreachable,
    Unknown,
}
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    DnsQuery,
    DnsAnswer,
    Syn,
    SynAck,
    Established,
    ClientHello,
    ServerHello,
    DataOut,
    DataIn,
    UdpOut,
    UdpIn,
}
#[derive(Serialize)]
pub struct Verdict {
    pub status: Status,
    pub last: Option<Step>,
    pub expected: Option<Step>,
    pub reason: &'static str,
    pub goal_seen: bool,
    pub elapsed_ms: Option<u32>,
}
impl Verdict {
    fn new() -> Self {
        Self {
            status: Status::Unknown,
            last: None,
            expected: None,
            reason: "no_request",
            goal_seen: false,
            elapsed_ms: None,
        }
    }
    fn pending(&mut self, last: Step, next: Step) {
        self.last = Some(last);
        self.expected = Some(next);
    }
    fn finish(mut self, status: Status, reason: &'static str) -> Self {
        if status == Status::Unknown {
            self.goal_seen = false;
            self.elapsed_ms = None;
        }
        self.status = status;
        self.reason = reason;
        self
    }
    fn reached(&mut self, last: Step, elapsed: u32) {
        self.last = Some(last);
        self.expected = None;
        self.status = Status::Observed;
        self.reason = "goal_observed";
        self.elapsed_ms = Some(elapsed);
        self.goal_seen = true;
    }
}

// Input consists of one correlated attempt per flow. Silence is evaluated only
// after a visible initiating event. Retries restart the conservative wait bound.
pub fn classify(f: &Flow, window: u32, wait: u32) -> Verdict {
    classify_inner(f, window, wait, false)
}
#[cfg(any(feature = "lab", feature = "probe-live"))]
pub(super) fn packet_verdict(f: &Flow, window: u32, wait: u32) -> Verdict {
    classify_inner(f, window, wait, true)
}
fn classify_inner(f: &Flow, window: u32, wait: u32, packets: bool) -> Verdict {
    use Kind::*;
    let mut v = Verdict::new();
    let mut since = None;
    let mut waiting_from = None;
    let mut ack = false;
    let mut ambiguous = false;
    let mut early_typed_reply = false;
    for e in &f.events {
        let t = e.ms;
        if matches!(e.kind, ResetIn | ResetOut | IcmpError) || (e.kind == DnsError && v.goal_seen) {
            if !f.complete {
                return v.finish(Status::Unknown, "capture_gap");
            }
            if ambiguous {
                return v.finish(Status::Unknown, "ambiguous_order");
            }
            return match e.kind {
                ResetIn => v.finish(Status::Reset, "reset_in"),
                ResetOut => v.finish(Status::Reset, "reset_out"),
                DnsError => v.finish(Status::DnsError, "dns_negative"),
                _ => v.finish(Status::Unreachable, "icmp_error"),
            };
        }
        if v.goal_seen {
            continue;
        }
        // A later send extends the silence window without changing the goal clock.
        if waiting_from.is_some() && matches!(e.kind.direction(), Direction::Out) {
            waiting_from = Some(t);
        }
        match e.kind {
            Syn if !f.existing && (v.last.is_none() || v.last == Some(Step::Syn)) => {
                since.get_or_insert(t);
                waiting_from = Some(t);
                v.pending(Step::Syn, Step::SynAck);
            }
            Syn => ambiguous = true,
            SynAck if v.last == Some(Step::Syn) => {
                v.pending(Step::SynAck, Step::Established);
                waiting_from = None;
            }
            SynAck if v.last == Some(Step::SynAck) => {}
            SynAck => ambiguous = true,
            AckOut if v.last == Some(Step::SynAck) => {
                if f.goal == Goal::Connect {
                    v.reached(Step::Established, t - since.unwrap_or(t))
                } else {
                    v.pending(
                        Step::Established,
                        if f.goal == Goal::Tls {
                            Step::ClientHello
                        } else {
                            Step::DataOut
                        },
                    );
                    waiting_from = None;
                }
            }
            DnsQuery | UdpOut | ClientHello | DataOut => {
                if early_typed_reply && matches!(e.kind, DnsQuery | ClientHello) {
                    ambiguous = true;
                }
                if e.kind == DataOut && f.goal != Goal::TcpData {
                    continue;
                }
                let (step, next) = match e.kind {
                    DnsQuery => (Step::DnsQuery, Step::DnsAnswer),
                    UdpOut => (Step::UdpOut, Step::UdpIn),
                    ClientHello => (Step::ClientHello, Step::ServerHello),
                    _ => (Step::DataOut, Step::DataIn),
                };
                // The packet decoder requires ACK for data-bearing segments.
                // Replay describes individual events and still needs explicit ACK.
                if matches!(e.kind, ClientHello | DataOut)
                    && (v.last == Some(Step::Syn) || (!packets && v.last == Some(Step::SynAck)))
                {
                    ambiguous = true;
                }
                if v.last != Some(step) {
                    ack = false;
                    since = Some(t);
                }
                v.pending(step, next);
                waiting_from = Some(t);
            }
            AckIn if waiting_from.is_some() => ack = true,
            DnsError if v.last == Some(Step::DnsQuery) => {
                if !f.complete {
                    return v.finish(Status::Unknown, "capture_gap");
                }
                if ambiguous {
                    return v.finish(Status::Unknown, "ambiguous_order");
                }
                v.elapsed_ms = since.map(|s| t - s);
                return v.finish(Status::DnsError, "dns_negative");
            }
            DnsAnswer | UdpIn | ServerHello | DataIn => {
                let step = match e.kind {
                    DnsAnswer => Step::DnsAnswer,
                    UdpIn => Step::UdpIn,
                    ServerHello => Step::ServerHello,
                    _ => Step::DataIn,
                };
                if v.expected == Some(step) && since.is_some() {
                    v.reached(step, t - since.unwrap_or(t))
                } else if (e.kind == DataIn && f.goal == Goal::Tls)
                    || !f.existing
                    || waiting_from.is_some()
                {
                    ambiguous = true;
                } else if matches!(e.kind, DnsAnswer | ServerHello) {
                    // An existing flow still represents one attempt. Keep no_request
                    // unless its initiating event appears later in the array.
                    early_typed_reply = true;
                }
            }
            DnsError => ambiguous = true,
            _ => {}
        }
    }
    if !f.complete {
        return v.finish(Status::Unknown, "capture_gap");
    }
    if ambiguous {
        return v.finish(Status::Unknown, "ambiguous_order");
    }
    if v.goal_seen {
        return v;
    }
    if let Some(t) = waiting_from {
        if window - t < wait {
            return v.finish(Status::Unknown, "short_window");
        }
        return v.finish(
            Status::Timeout,
            if ack { "ack_only" } else { "reply_not_seen" },
        );
    }
    if v.last.is_some() {
        v.finish(Status::Unknown, "client_step_not_seen")
    } else {
        v
    }
}
