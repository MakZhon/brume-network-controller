use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, DeserializeOwned, IntoDeserializer},
};
use serde_json::value::RawValue;
use std::{collections::HashSet, net::IpAddr};
pub type Error = &'static str;

// Serde structs can otherwise accept positional arrays. Keep the JSON shape explicit.
fn objects<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    Vec::<&RawValue>::deserialize(d)?
        .into_iter()
        .map(|raw| {
            if !raw.get().starts_with('{') {
                return Err(de::Error::custom("object expected"));
            }
            serde_json::from_str(raw.get()).map_err(de::Error::custom)
        })
        .collect()
}
fn tag<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<T, D::Error> {
    T::deserialize(String::deserialize(d)?.into_deserializer())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    schema: u8,
    dataset: String,
    clients: Vec<IpAddr>,
    pub window_ms: u32,
    pub wait_ms: u32,
    #[serde(deserialize_with = "objects")]
    pub flows: Vec<Flow>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Flow {
    pub(super) id: u32,
    pub(super) client: IpAddr,
    pub(super) client_port: u16,
    pub remote: IpAddr,
    pub(super) remote_port: u16,
    #[serde(deserialize_with = "tag")]
    pub transport: Transport,
    #[serde(deserialize_with = "tag")]
    pub goal: Goal,
    pub existing: bool,
    pub complete: bool,
    pub domain: Option<String>,
    #[serde(deserialize_with = "objects")]
    pub events: Vec<Event>,
}
#[derive(Deserialize, Serialize, PartialEq, Eq, Clone, Copy, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Tcp,
    Udp,
}
#[derive(Deserialize, Serialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Goal {
    Dns,
    Connect,
    Tls,
    TcpData,
    UdpReply,
}
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub ms: u32,
    #[serde(deserialize_with = "tag")]
    pub kind: Kind,
    pub bytes: u32,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    DnsQuery,
    DnsAnswer,
    DnsError,
    Syn,
    SynAck,
    AckOut,
    AckIn,
    ClientHello,
    ServerHello,
    DataOut,
    DataIn,
    UdpOut,
    UdpIn,
    ResetIn,
    ResetOut,
    IcmpError,
}
pub enum Direction {
    In,
    Out,
}
impl Kind {
    pub fn direction(self) -> Direction {
        use Kind::*;
        match self {
            DnsQuery | Syn | AckOut | ClientHello | DataOut | UdpOut | ResetOut => Direction::Out,
            _ => Direction::In,
        }
    }
    pub fn in_payload(self) -> bool {
        use Kind::*;
        matches!(self, DnsAnswer | DnsError | ServerHello | DataIn | UdpIn)
    }
    fn allowed(self, g: Goal) -> bool {
        use Kind::*;
        match self {
            IcmpError => true,
            DnsQuery | DnsAnswer | DnsError => g == Goal::Dns,
            UdpOut | UdpIn => g == Goal::UdpReply,
            ClientHello | ServerHello => g == Goal::Tls,
            _ => matches!(g, Goal::Connect | Goal::Tls | Goal::TcpData),
        }
    }
}
pub(super) fn good_ip(a: &IpAddr) -> bool {
    !a.is_unspecified()
        && !a.is_multicast()
        && !matches!(a,IpAddr::V4(x) if x.is_broadcast())
        && !matches!(a,IpAddr::V6(x) if x.to_ipv4_mapped().is_some())
}
pub(super) fn domain_ok(s: &str) -> bool {
    s.len() <= 253
        && s.parse::<IpAddr>().is_err()
        && s.split('.').all(|p| {
            !p.is_empty()
                && p.len() <= 63
                && !p.starts_with('-')
                && !p.ends_with('-')
                && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}
impl Session {
    pub fn validate(&self) -> Result<(), Error> {
        if self.schema != 1 || self.dataset != "demo" {
            return Err("demo_schema_1_only");
        }
        if !(1..=120000).contains(&self.window_ms) || !(1..=120000).contains(&self.wait_ms) {
            return Err("bad_window");
        }
        let clients: HashSet<_> = self.clients.iter().copied().collect();
        if !(1..=4).contains(&clients.len())
            || clients.len() != self.clients.len()
            || !clients.iter().all(good_ip)
        {
            return Err("bad_clients");
        }
        if self.flows.len() > 256 {
            return Err("too_many_flows");
        }
        let mut ids = HashSet::new();
        let mut spans = Vec::new();
        for f in &self.flows {
            if f.id == 0 || !ids.insert(f.id) {
                return Err("invalid_flow_id");
            }
            if !clients.contains(&f.client)
                || f.client == f.remote
                || !good_ip(&f.remote)
                || f.remote.is_ipv4() != f.client.is_ipv4()
                || f.client_port == 0
                || f.remote_port == 0
            {
                return Err("bad_endpoint");
            }
            if f.domain.as_deref().is_some_and(|s| !domain_ok(s)) {
                return Err("bad_domain");
            }
            if (f.transport == Transport::Udp) != matches!(f.goal, Goal::Dns | Goal::UdpReply) {
                return Err("goal_transport_conflict");
            }
            if !(1..=128).contains(&f.events.len()) {
                return Err("bad_event_count");
            }
            let mut last = 0;
            for e in &f.events {
                if e.ms < last
                    || e.ms > self.window_ms
                    || !(1..=65535).contains(&e.bytes)
                    || !e.kind.allowed(f.goal)
                {
                    return Err("invalid_event");
                }
                last = e.ms;
            }
            let key = (
                f.client,
                f.client_port,
                f.remote,
                f.remote_port,
                f.transport,
            );
            let start = f.events[0].ms;
            if spans
                .iter()
                .any(|&(k, a, b)| k == key && a <= last && start <= b)
            {
                return Err("overlapping_flow");
            }
            spans.push((key, start, last));
        }
        Ok(())
    }
}
