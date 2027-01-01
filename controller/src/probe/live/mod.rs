//! Packet-derived observations. This path never constructs a Replay input.
use super::{Row, Status, Summary, analyze, model::*};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
};
mod wire;
use wire::*;
#[cfg(all(feature = "probe-live", target_os = "linux"))]
mod service;
#[cfg(all(feature = "probe-live", target_os = "linux"))]
pub use service::serve;

#[derive(Default, Clone, Serialize)]
struct Quality {
    packets_out: u64,
    packets_in: u64,
    bytes_out: u64,
    bytes_in: u64,
    dropped: Option<u64>,
    unread: u64,
    unsupported: u64,
    unrelated: u64,
    localized: u64,
    unlocated: u64,
    truncated: u64,
    skipped: u64,
    omitted_events: u64,
    verified_visibility: bool,
    nodes: usize,
}
impl Quality {
    fn loss(&self) -> bool {
        self.dropped != Some(0) || self.unlocated + self.skipped + self.unread > 0
    }
}
#[derive(Serialize)]
struct Observation {
    #[serde(flatten)]
    row: Row,
    last_ms: u32,
    omitted: u32,
    qtype: Option<u16>,
    name_source: Option<&'static str>,
}
#[derive(Serialize)]
struct Output {
    dataset: &'static str,
    tested: bool,
    clients: Vec<IpAddr>,
    window_ms: u32,
    wait_ms: u32,
    quality: Quality,
    rows: Vec<Observation>,
    summary: Summary,
}
#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    client: IpAddr,
    remote: IpAddr,
    cp: u16,
    rp: u16,
    transport: Transport,
    question: Option<Question>,
}
struct Attempt {
    flow: Flow,
    syn: Option<u32>,
    server_syn: Option<u32>,
    established: bool,
    mismatch: bool,
    prefix: [Prefix; 2],
    first_data: [Option<usize>; 2],
    last_ms: u32,
    packets: [u32; 2],
    bytes: [u64; 2],
    qtype: Option<u16>,
    omitted: u32,
    closed: bool,
    sent_headers: SentHeaders,
    uncertain_quote: bool,
    milestones: Milestones,
}
// Ports are already in the tuple. Keep the remaining four quoted bytes
// (TCP sequence or UDP length/checksum) of the first and 127 latest sends.
#[derive(Default)]
struct SentHeaders {
    entries: Vec<[u8; 4]>,
    // Zero until the first eviction; slot zero itself is never overwritten.
    next: usize,
}
impl SentHeaders {
    fn remember(&mut self, suffix: [u8; 4]) {
        if self.entries.len() < 128 {
            self.entries.push(suffix);
        } else {
            let slot = self.next.max(1);
            self.entries[slot] = suffix;
            self.next = if slot == 127 { 1 } else { slot + 1 };
        }
    }
}
// First and last occurrence per finite event kind, ordered by packet index
// even at equal timestamps. Retries update the wait bound without displacing
// the initiating event, first reply or terminal event.
#[derive(Default)]
struct Milestones(Vec<(u32, Event)>);
impl Milestones {
    fn record(&mut self, index: u32, event: Event) {
        let mut same = self.0.iter_mut().filter(|(_, e)| e.kind == event.kind);
        if let Some(last) = same.nth(1) {
            *last = (index, event)
        } else {
            self.0.push((index, event))
        }
    }
    fn promote(&mut self, index: u32, kind: Kind) {
        if let Some((_, event)) = self.0.iter_mut().find(|(i, _)| *i == index) {
            event.kind = kind
        }
    }
    fn ordered(mut self, history: Vec<Event>) -> (Vec<Event>, Vec<Event>) {
        if history.len() < 128 || self.0.iter().all(|(i, _)| *i < 128) {
            return (history.clone(), history);
        }
        self.0.sort_unstable_by_key(|(i, _)| *i);
        let mut diagnostic = history.clone();
        diagnostic.extend(self.0.iter().filter(|(i, _)| *i >= 128).map(|(_, e)| *e));
        // Fill the remaining display slots with the earliest packets.
        let mut visible = self.0;
        for (i, e) in history.into_iter().enumerate() {
            if visible.len() == 128 {
                break;
            }
            if !visible.iter().any(|(index, _)| *index == i as u32) {
                visible.push((i as u32, e))
            }
        }
        visible.sort_unstable_by_key(|(i, _)| *i);
        (diagnostic, visible.into_iter().map(|(_, e)| e).collect())
    }
}
impl Attempt {
    fn record(&mut self, ms: u32, kind: Kind, len: usize) -> bool {
        self.last_ms = ms;
        let i = usize::from(matches!(kind.direction(), Direction::In));
        self.packets[i] += 1;
        self.bytes[i] += len as u64;
        let event = Event {
            ms,
            kind,
            bytes: len as u32,
        };
        self.milestones
            .record(self.packets[0] + self.packets[1] - 1, event);
        if self.flow.events.len() == 128 {
            self.omitted += 1;
            return false;
        }
        self.flow.events.push(event);
        true
    }
    fn tcp(&mut self, t: &[u8], out: bool) -> Option<Kind> {
        use Kind::*;
        let flags = *t.get(13)?;
        let seq = number(t, 4)?;
        let ack = number(t, 8)?;
        let offset = usize::from(t[12] >> 4) * 4;
        if offset < 20 {
            return None;
        }
        let data = t.get(offset..)?;
        let i = usize::from(!out);
        self.closed |= flags & 5 != 0;
        if flags & 4 != 0 {
            return Some(if out { ResetOut } else { ResetIn });
        }
        if flags & 2 != 0 {
            if !data.is_empty() {
                self.flow.complete = false
            }
            self.prefix[i].base = Some(seq.wrapping_add(1));
            if out && flags & 16 == 0 {
                self.syn = Some(seq);
                return Some(Syn);
            }
            if !out && flags & 16 != 0 {
                if self.syn.is_some_and(|n| n.wrapping_add(1) != ack)
                    || self.server_syn.is_some_and(|n| n != seq)
                {
                    self.mismatch = true;
                } else {
                    self.server_syn = Some(seq);
                }
                return Some(SynAck);
            }
            return None;
        }
        if flags & 16 == 0 {
            return None;
        }
        if out
            && !self.established
            && let (Some(client), Some(server)) = (self.syn, self.server_syn)
        {
            let delta = seq.wrapping_sub(client.wrapping_add(1));
            if ack != server.wrapping_add(1) || delta >= 4096 || (delta != 0 && data.is_empty()) {
                self.mismatch = true;
            } else if delta == 0 {
                self.established = true;
            }
            // A positive data offset can be an out-of-order prefix. Only
            // the segment at offset zero can complete the handshake.
        }
        if data.is_empty() {
            return Some(if out { AckOut } else { AckIn });
        }
        if self.flow.goal == Goal::Connect {
            self.flow.goal = Goal::TcpData
        }
        let first = *self.first_data[i].get_or_insert((self.packets[0] + self.packets[1]) as usize);
        let kind = if out { DataOut } else { DataIn };
        match self.prefix[i].push(seq, data, out) {
            Err(()) => self.flow.complete = false,
            Ok(Some(name)) => {
                self.flow.goal = Goal::Tls;
                if out {
                    self.flow.domain = name
                }
                let hello = if out { ClientHello } else { ServerHello };
                if first == (self.packets[0] + self.packets[1]) as usize {
                    return Some(hello);
                }
                self.milestones.promote(first as u32, hello);
                if let Some(e) = self.flow.events.get_mut(first) {
                    e.kind = hello
                }
            }
            _ => {}
        }
        Some(kind)
    }
}
struct Analyzer {
    clients: Vec<IpAddr>,
    quality: Quality,
    attempts: Vec<Attempt>,
    current: HashMap<Key, usize>,
    nodes: HashSet<IpAddr>,
    gateways: Vec<IpAddr>,
    gaps: HashSet<Key>,
}
impl Analyzer {
    fn new(clients: Vec<IpAddr>, verified_visibility: bool) -> Self {
        Self {
            clients,
            quality: Quality {
                verified_visibility,
                dropped: Some(0),
                ..Default::default()
            },
            attempts: vec![],
            current: HashMap::new(),
            nodes: HashSet::new(),
            gateways: vec![],
            gaps: HashSet::new(),
        }
    }
    fn feed(&mut self, ms: u32, b: &[u8]) {
        if self.packet(ms, b).is_none() {
            self.quality.unsupported += 1;
            self.gap(b)
        }
    }
    // A packet with readable transport endpoints can only affect that
    // tuple. Remember it even if the attempt appears later in the window.
    fn gap(&mut self, b: &[u8]) {
        let Some(p) = ip(b, true) else {
            self.quality.unlocated += 1;
            return;
        };
        if matches!(p.proto, 1 | 58) {
            // Non-error ICMP and unmatched quotes aren't missing TCP/UDP.
            self.quality.unrelated += 1;
            return;
        }
        let transport = match p.proto {
            6 => Transport::Tcp,
            17 => Transport::Udp,
            0 | 43 | 44 | 50 | 51 | 60 if p.src.is_ipv6() => {
                self.quality.unlocated += 1;
                return;
            }
            _ => {
                self.quality.unrelated += 1;
                return;
            }
        };
        let (Some(src), Some(dst)) = (word(p.body, 0), word(p.body, 2)) else {
            self.quality.unlocated += 1;
            return;
        };
        let (client, remote, cp, rp) = if self.clients.contains(&p.src) {
            (p.src, p.dst, src, dst)
        } else {
            (p.dst, p.src, dst, src)
        };
        let key = Key {
            client,
            remote,
            cp,
            rp,
            transport,
            question: None,
        };
        if self.gaps.len() < 256 || self.gaps.contains(&key) {
            self.gaps.insert(key);
            self.quality.localized += 1;
        } else {
            self.quality.unlocated += 1
        }
    }
    fn packet(&mut self, ms: u32, b: &[u8]) -> Option<()> {
        use Kind::*;
        let p = ip(b, false)?;
        let out = self.clients.contains(&p.src);
        let selected_dst = self.clients.contains(&p.dst);
        if out && selected_dst {
            self.quality.unrelated += 1;
            return Some(());
        }
        if !out && !selected_dst {
            return Some(());
        }
        let (client, remote) = if out { (p.src, p.dst) } else { (p.dst, p.src) };
        // Exclude all TCP management channels to the gateway, including tunnels.
        if p.proto == 6 && self.gateways.contains(&remote) {
            return Some(());
        }
        let q = &mut self.quality;
        if out {
            q.packets_out += 1;
            q.bytes_out += p.len as u64
        } else {
            q.packets_in += 1;
            q.bytes_in += p.len as u64
        }
        let t = p.body;
        if matches!(p.proto, 1 | 58) {
            if out
                || !matches!(
                    (client.is_ipv4(), p.proto, *t.first()?),
                    (true, 1, 3 | 11 | 12) | (false, 58, 1..=4)
                )
            {
                return None;
            }
            let quote = ip(t.get(8..)?, true)?;
            if quote.src != client || quote.body.len() < 8 {
                return None;
            }
            let suffix: [u8; 4] = quote.body[4..8].try_into().ok()?;
            // An incomplete history cannot rule out another attempt, even
            // when exactly one retained header matches.
            let mut found = self.attempts.iter_mut().filter(|a| {
                let f = &a.flow;
                f.client == client
                    && f.remote == quote.dst
                    && Some(f.client_port) == word(quote.body, 0)
                    && Some(f.remote_port) == word(quote.body, 2)
                    && a.packets[0] > 0
                    && (a.sent_headers.next != 0 || a.sent_headers.entries.contains(&suffix))
                    && matches!(
                        (quote.proto, f.transport),
                        (6, Transport::Tcp) | (17, Transport::Udp)
                    )
            });
            let a = found.next()?;
            let second = found.next();
            if second.is_some() || !a.sent_headers.entries.contains(&suffix) {
                a.uncertain_quote = true;
                for candidate in second.into_iter().chain(found) {
                    candidate.uncertain_quote = true;
                }
                q.unsupported += 1;
                q.localized += 1;
                return Some(());
            }
            if !a.record(ms, IcmpError, p.len) {
                q.omitted_events += 1
            }
            return Some(());
        }
        let transport = match p.proto {
            6 => Transport::Tcp,
            17 => Transport::Udp,
            _ => return None,
        };
        let (cp, rp) = if out {
            (word(t, 0)?, word(t, 2)?)
        } else {
            (word(t, 2)?, word(t, 0)?)
        };
        if cp == 0 || rp == 0 {
            return None;
        }
        let mut key = Key {
            client,
            remote,
            cp,
            rp,
            transport,
            question: None,
        };
        let mut gap = false;
        let mut syn = None;
        let (goal, kind) = if transport == Transport::Udp {
            if word(t, 4)? as usize != t.len() {
                return None;
            }
            if rp == 53 {
                let (question, k, partial) = dns(t.get(8..)?, out)?;
                key.question = Some(question);
                gap = partial;
                (Goal::Dns, k)
            } else {
                (Goal::UdpReply, if out { UdpOut } else { UdpIn })
            }
        } else {
            let offset = usize::from(*t.get(12)? >> 4) * 4;
            if offset < 20 || offset > t.len() {
                return None;
            }
            if out && t[13] & 0x16 == 2 {
                syn = number(t, 4)
            }
            (Goal::Connect, AckOut)
        };
        let previous = self.current.get(&key).copied();
        let index = previous.filter(|&i| {
            let a = &self.attempts[i];
            if syn.is_some() {
                return a.syn == syn && !a.closed;
            }
            !(goal == Goal::Dns && out && a.packets[1] > 0 && !a.flow.existing)
        });
        let index = if let Some(i) = index {
            i
        } else {
            let i = self.attempts.len();
            if i >= 256 {
                q.skipped += 1;
                return Some(());
            }
            self.nodes.insert(remote);
            q.nodes = self.nodes.len();
            self.attempts.push(Attempt {
                flow: Flow {
                    id: i as u32 + 1,
                    client,
                    remote,
                    client_port: cp,
                    remote_port: rp,
                    transport,
                    goal,
                    existing: !out || (transport == Transport::Tcp && syn.is_none()),
                    complete: true,
                    domain: key.question.as_ref().map(|d| d.name.clone()),
                    events: Vec::new(),
                },
                qtype: key.question.as_ref().map(|d| d.ty),
                syn,
                server_syn: None,
                established: false,
                mismatch: false,
                prefix: Default::default(),
                first_data: [None; 2],
                last_ms: ms,
                packets: [0; 2],
                bytes: [0; 2],
                omitted: 0,
                closed: false,
                sent_headers: SentHeaders::default(),
                uncertain_quote: false,
                milestones: Milestones::default(),
            });
            self.current.insert(key, i);
            i
        };
        let a = &mut self.attempts[index];
        a.flow.complete &= !gap;
        let kind = if transport == Transport::Tcp {
            a.tcp(t, out)?
        } else {
            kind
        };
        if out {
            a.sent_headers.remember(t.get(4..8)?.try_into().ok()?);
        }
        if !a.record(ms, kind, p.len) {
            q.omitted_events += 1
        }
        Some(())
    }
    fn finish(self, dataset: &'static str, window_ms: u32, wait_ms: u32) -> Output {
        let quality = self.quality;
        let mut summary = Summary {
            remote_ips: quality.nodes,
            ..Default::default()
        };
        let mut rows = vec![];
        for mut a in self.attempts {
            if a.flow.events.is_empty() {
                continue;
            }
            let f = &a.flow;
            let local = self.gaps.contains(&Key {
                client: f.client,
                remote: f.remote,
                cp: f.client_port,
                rp: f.remote_port,
                transport: f.transport,
                question: None,
            });
            a.flow.complete &= !quality.loss() && !local && !a.prefix.iter().any(Prefix::pending);
            let uncertainty = if !a.flow.complete {
                None
            } else if a.uncertain_quote {
                Some("icmp_quote_uncertain")
            } else if a.mismatch {
                Some("handshake_mismatch")
            } else {
                None
            };
            a.flow.complete &= uncertainty.is_none();
            let name_source = a
                .flow
                .domain
                .as_ref()
                .map(|_| if a.qtype.is_some() { "dns" } else { "sni" });
            let (diagnostic, history) = a.milestones.ordered(a.flow.events);
            a.flow.events = diagnostic;
            let mut row = analyze(a.flow, window_ms, wait_ms);
            row.result = super::classify::packet_verdict(&row.flow, window_ms, wait_ms);
            if let Some(reason) = uncertainty {
                row.result.reason = reason;
                row.result.last = None;
                row.result.expected = None
            }
            if row.flow.existing
                && matches!(row.flow.goal, Goal::TcpData | Goal::Connect)
                && row.result.status != Status::Unknown
            {
                row.flow.complete = false;
                row.result = super::classify::packet_verdict(&row.flow, window_ms, wait_ms);
                row.result.reason = "existing_stream";
            }
            if !quality.verified_visibility && row.result.status == Status::Timeout {
                row.flow.complete = false;
                row.result = super::classify::classify(&row.flow, window_ms, wait_ms);
                row.result.reason = "visibility_unknown";
            }
            [row.packets_out, row.packets_in] = a.packets;
            [row.bytes_out, row.bytes_in] = a.bytes;
            row.flow.events = history;
            summary.flows += 1;
            match row.result.status {
                Status::Observed => summary.observed += 1,
                Status::Unknown => summary.unknown += 1,
                _ => summary.failed += 1,
            }
            rows.push(Observation {
                row,
                last_ms: a.last_ms,
                omitted: a.omitted,
                qtype: a.qtype,
                name_source,
            });
        }
        Output {
            dataset,
            tested: false,
            clients: self.clients,
            window_ms,
            wait_ms,
            quality,
            rows,
            summary,
        }
    }
}

#[cfg(feature = "lab")]
pub fn fixture(input: &[u8]) -> Option<Vec<u8>> {
    use serde::Deserialize;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        schema: u8,
        clients: Vec<IpAddr>,
        window_ms: u32,
        wait_ms: u32,
        dropped: u64,
        frames: Vec<Frame>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Frame {
        ms: u32,
        ip_hex: String,
    }
    if input.len() > 4 * 1024 * 1024
        || input.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{')
    {
        return None;
    }
    let f: Input = serde_json::from_slice(input).ok()?;
    if f.schema != 1
        || !(1..=4).contains(&f.clients.len())
        || f.clients.iter().collect::<HashSet<_>>().len() != f.clients.len()
        || !f.clients.iter().all(|ip| good_ip(ip) && !ip.is_loopback())
        || f.frames.len() > 16384
        || !(1..=120000).contains(&f.window_ms)
        || !(1..=120000).contains(&f.wait_ms)
    {
        return None;
    }
    let mut a = Analyzer::new(f.clients, true);
    a.quality.dropped = Some(f.dropped);
    let mut last = 0;
    for frame in f.frames {
        if frame.ms < last || frame.ms > f.window_ms || !(2..=131150).contains(&frame.ip_hex.len())
        {
            return None;
        }
        last = frame.ms;
        a.feed(
            last,
            &data_encoding::HEXLOWER_PERMISSIVE
                .decode(frame.ip_hex.as_bytes())
                .ok()?,
        );
    }
    serde_json::to_vec(&a.finish("fixture", f.window_ms, f.wait_ms)).ok()
}
