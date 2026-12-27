//! Matching is stateless. A late observation is a new input, never a cache update.
use super::*;
use crate::engines::profiles::Group;
use std::net::IpAddr;
use targets::{Network, Source};

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Http,
    Tls,
    Quic,
}

impl Protocol {
    fn valid(self, transport: Transport) -> bool {
        matches!(
            (transport, self),
            (Transport::Tcp, Self::Http | Self::Tls) | (Transport::Udp, Self::Quic)
        )
    }
}

fn protocol<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Protocol>, D::Error> {
    wire::tag(d).map(Some)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Port {
    Single(NonZeroU16),
    Range(String),
}

// Keep the general port predicate independent of M3A's single-port projection.
struct Ports(Vec<(u16, u16)>);
impl Ports {
    fn new(input: Vec<Port>) -> Result<Self, &'static str> {
        if input.is_empty() || input.len() > 64 {
            return Err("expected 1..64 ports or ranges");
        }
        let number = |s: &str| {
            s.parse::<NonZeroU16>()
                .ok()
                .filter(|_| s.bytes().all(|b| b.is_ascii_digit()))
                .map(NonZeroU16::get)
                .ok_or("invalid port")
        };
        let mut spans = Vec::new();
        for port in input {
            spans.push(match port {
                Port::Single(n) => (n.get(), n.get()),
                Port::Range(s) => {
                    let (a, b) = s.split_once('-').ok_or("expected first-last")?;
                    let (a, b) = (number(a)?, number(b)?);
                    if a > b {
                        return Err("reversed port range");
                    }
                    (a, b)
                }
            });
        }
        Ok(Self(spans))
    }
    fn contains(&self, port: u16) -> bool {
        self.0.iter().any(|&(a, b)| (a..=b).contains(&port))
    }
    fn only(&self, port: u16) -> bool {
        self.contains(port) && self.0.iter().all(|&span| span == (port, port))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FilterInput {
    #[serde(deserialize_with = "wire::tag")]
    transport: Transport,
    #[serde(default, deserialize_with = "present")]
    port: Option<NonZeroU16>,
    #[serde(default, deserialize_with = "present")]
    ports: Option<Vec<Port>>,
    #[serde(default, deserialize_with = "protocol")]
    protocol: Option<Protocol>,
}

#[derive(Serialize, Copy, Clone)]
pub struct TrafficFilter {
    pub transport: Transport,
    pub port: NonZeroU16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<Protocol>,
}

impl FilterInput {
    pub(super) fn resolve(self, group: &Group) -> Result<TrafficFilter, &'static str> {
        let ports = Ports::new(match (self.port, self.ports) {
            (Some(n), None) => vec![Port::Single(n)],
            (None, Some(ports)) => ports,
            _ => return Err("expected either port or ports"),
        })?;
        if self.protocol.is_some_and(|p| !p.valid(self.transport)) {
            return Err("protocol incompatible with transport");
        }
        let name = match self.transport {
            Transport::Tcp => "TCP",
            Transport::Udp => "UDP",
        };
        let port = group
            .filters
            .iter()
            .find(|f| f.protocol == name)
            .and_then(|f| f.port)
            .and_then(NonZeroU16::new)
            .filter(|n| ports.only(n.get()))
            .ok_or("transport or port incompatible with group")?;
        Ok(TrafficFilter {
            transport: self.transport,
            port,
            protocol: self.protocol,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    #[serde(deserialize_with = "wire::tag")]
    transport: Transport,
    port: NonZeroU16,
    #[serde(default, deserialize_with = "present")]
    domain: Option<String>,
    #[serde(default, deserialize_with = "present")]
    ip: Option<IpAddr>,
    #[serde(default, deserialize_with = "protocol")]
    protocol: Option<Protocol>,
    #[serde(default)]
    domain_pending: bool,
    #[serde(default)]
    ip_pending: bool,
    #[serde(default)]
    protocol_pending: bool,
}

#[derive(Serialize, Copy, Clone)]
struct Evidence<'a> {
    selector: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    domain: Option<DomainHit<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network: Option<NetworkHit<'a>>,
}
#[derive(Serialize, Copy, Clone)]
struct DomainHit<'a> {
    mode: &'static str,
    name: &'a str,
    source: &'a Source,
}
#[derive(Serialize, Copy, Clone)]
struct NetworkHit<'a> {
    cidr: Network,
    source: &'a Source,
}

#[derive(Copy, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
enum Exclusion<'a> {
    Domain(DomainHit<'a>),
    Network(NetworkHit<'a>),
}

#[derive(Copy, Clone)]
enum State<'a> {
    Match(Evidence<'a>),
    Excluded(&'static str, Exclusion<'a>),
    Pending(&'static str),
    Missing(&'static str),
    Miss(&'static str),
}

impl ResolvedBinding {
    fn evaluate(&self, q: &Request) -> State<'_> {
        use State::*;
        if self.filter.transport != q.transport || self.filter.port != q.port {
            return Miss("transport_or_port");
        }
        let mut pending = None;
        let mut missing = None;
        if let Some(p) = self.filter.protocol {
            match q.protocol {
                Some(v) if v != p => return Miss("protocol"),
                None if q.protocol_pending => pending = Some("protocol"),
                None => missing = Some("protocol"),
                _ => {}
            }
        }
        let ex = &self.exclude;
        if let Some((mode, name, source)) = q.domain.as_ref().and_then(|n| ex.name_hit(n)) {
            return Excluded(
                "excluded_domain",
                Exclusion::Domain(DomainHit { mode, name, source }),
            );
        }
        if let Some((&cidr, source)) =
            q.ip.and_then(|ip| ex.networks.iter().find(|(n, _)| n.contains(ip)))
        {
            return Excluded(
                "excluded_network",
                Exclusion::Network(NetworkHit { cidr, source }),
            );
        }
        for (needed, waiting, reason) in [
            (
                ex.has_domains() && q.domain.is_none(),
                q.domain_pending,
                "domain_exclusion",
            ),
            (
                !ex.networks.is_empty() && q.ip.is_none(),
                q.ip_pending,
                "network_exclusion",
            ),
        ] {
            if needed {
                if waiting {
                    pending = Some(reason);
                } else {
                    missing = Some(reason);
                }
            }
        }
        let mut result = Miss("target");
        for (i, s) in self.selectors.iter().enumerate() {
            if !self.possible[i] {
                continue;
            }
            let domain = q
                .domain
                .as_deref()
                .and_then(|name| s.name_hit(name))
                .map(|(mode, name, source)| DomainHit { mode, name, source });
            let network = q.ip.and_then(|ip| {
                s.networks
                    .iter()
                    .filter(|(net, _)| net.contains(ip))
                    .max_by_key(|(net, _)| net.prefix)
                    .map(|(&cidr, source)| NetworkHit { cidr, source })
            });
            let need_domain = s.has_domains() && domain.is_none();
            let need_ip = !s.networks.is_empty() && network.is_none();
            // A definite miss dominates missing data within this AND clause.
            if (need_domain && q.domain.is_some()) || (need_ip && q.ip.is_some()) {
                continue;
            }
            let absent = missing
                .or_else(|| (need_domain && !q.domain_pending).then_some("domain"))
                .or_else(|| (need_ip && !q.ip_pending).then_some("ip"));
            if let Some(reason) = absent {
                if matches!(result, Miss(_)) {
                    result = Missing(reason);
                }
            } else if let Some(reason) = pending
                .or(need_domain.then_some("domain"))
                .or(need_ip.then_some("ip"))
            {
                result = Pending(reason);
            } else {
                return Match(Evidence {
                    selector: i + 1,
                    domain,
                    network,
                });
            }
        }
        result
    }
}

#[derive(Serialize)]
pub struct Decision<'a> {
    pub decision: &'static str,
    pub reason: &'static str,
    pub priority: Option<u32>,
    pub binding_id: Option<&'a BindingId>,
    #[serde(flatten)]
    pub target: Option<&'a ComponentKey>,
    pub filter: Option<TrafficFilter>,
    pub strategy: Option<&'a StrategyRef>,
    evidence: Option<Evidence<'a>>,
    pub equivalent_bindings: Vec<&'a BindingId>,
    pub warnings: &'a [String],
}

#[derive(Serialize)]
struct Step<'a> {
    binding_id: &'a BindingId,
    priority: u32,
    target: &'a ComponentKey,
    result: &'static str,
    reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<Evidence<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exclusion: Option<Exclusion<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    matched_strategy: Option<&'a StrategyRef>,
}

impl<'a> Step<'a> {
    fn new(row: &'a ResolvedBinding, state: Option<State<'a>>) -> Self {
        let (result, reason) = match state {
            None => ("not_checked", "lower_priority"),
            Some(State::Match(_)) => ("matched", "confirmed"),
            Some(State::Excluded(r, _)) => ("excluded", r),
            Some(State::Pending(r)) => ("pending", r),
            Some(State::Missing(r)) => ("unavailable", r),
            Some(State::Miss(r)) => ("miss", r),
        };
        let evidence = match state {
            Some(State::Match(e)) => Some(e),
            _ => None,
        };
        let exclusion = match state {
            Some(State::Excluded(_, e)) => Some(e),
            _ => None,
        };
        Self {
            binding_id: &row.id,
            priority: row.priority,
            target: &row.target,
            result,
            reason,
            evidence,
            exclusion,
            matched_strategy: evidence.map(|_| &row.strategy),
        }
    }
}

#[derive(Serialize)]
struct Explanation<'a> {
    outcome: Decision<'a>,
    trace: Vec<Step<'a>>,
}

impl Engine {
    pub fn decide(&self, request: &[u8]) -> Result<Decision<'_>, Error> {
        self.select(request, None)
    }

    pub fn explain(&self, request: &[u8]) -> Result<impl Serialize + '_, Error> {
        let mut trace = Vec::with_capacity(self.rows.len());
        let outcome = self.select(request, Some(&mut trace))?;
        for step in &mut trace {
            if step.result == "matched" {
                step.reason = if outcome.decision == "deferred" {
                    "higher_priority_pending"
                } else if outcome.binding_id == Some(step.binding_id) {
                    "selected"
                } else {
                    "equivalent_later"
                };
            }
        }
        Ok(Explanation { outcome, trace })
    }

    fn select<'a>(
        &'a self,
        request: &[u8],
        mut trace: Option<&mut Vec<Step<'a>>>,
    ) -> Result<Decision<'a>, Error> {
        if request.len() > 4096 {
            return Err(Error::Limit);
        }
        let wire::Object(mut q) = serde_json::from_slice::<wire::Object<Request>>(request)
            .map_err(|_| Error::Request("invalid fields"))?;
        if (q.ip_pending && q.ip.is_some())
            || (q.domain_pending && q.domain.is_some())
            || (q.protocol_pending && q.protocol.is_some())
            || q.protocol.is_some_and(|p| !p.valid(q.transport))
        {
            return Err(Error::Request("inconsistent observations"));
        }
        if let Some(name) = &mut q.domain {
            *name = domain(name).ok_or(Error::Request("invalid domain"))?;
        }
        let mut winner: Option<(&ResolvedBinding, Evidence<'_>)> = None;
        let mut waiting = None;
        let mut equivalent = Vec::new();
        let mut miss = "no_matching_filter";
        let mut missing = None;
        for (i, row) in self.rows.iter().enumerate() {
            if winner
                .as_ref()
                .is_some_and(|(first, _)| first.priority < row.priority)
            {
                if let Some(t) = trace.as_mut() {
                    t.extend(self.rows[i..].iter().map(|r| Step::new(r, None)));
                }
                break;
            }
            let state = row.evaluate(&q);
            if let Some(t) = trace.as_mut() {
                t.push(Step::new(row, Some(state)));
            }
            match state {
                State::Match(hit) if winner.is_none() => winner = Some((row, hit)),
                State::Match(_) => equivalent.push(&row.id),
                State::Pending(reason) => {
                    waiting.get_or_insert((row, reason));
                }
                State::Missing(reason) => {
                    missing.get_or_insert(reason);
                }
                State::Excluded(reason, _) => miss = reason,
                State::Miss(reason)
                    if reason != "transport_or_port" && miss == "no_matching_filter" =>
                {
                    miss = reason
                }
                State::Miss(_) => {}
            }
        }
        let mut out = Decision {
            decision: "passthrough",
            reason: match missing {
                Some("domain") => "domain_unavailable",
                Some("ip") => "ip_unavailable",
                Some("protocol") => "protocol_unavailable",
                Some("domain_exclusion") => "domain_exclusion_unresolved",
                Some("network_exclusion") => "network_exclusion_unresolved",
                _ => miss,
            },
            priority: None,
            binding_id: None,
            target: None,
            filter: None,
            strategy: None,
            evidence: None,
            equivalent_bindings: Vec::new(),
            warnings: &self.warnings,
        };
        // A more preferred binding can change the service/component even if
        // it reuses the same strategy. At equal priority prefer confirmed data.
        if let Some((candidate, reason)) = waiting
            && winner
                .as_ref()
                .is_none_or(|(w, _)| candidate.priority < w.priority)
        {
            out.decision = "deferred";
            out.reason = reason;
            out.binding_id = Some(&candidate.id);
            out.priority = Some(candidate.priority);
            out.target = Some(&candidate.target);
            out.filter = Some(candidate.filter);
        } else if let Some((row, hit)) = winner {
            out.decision = "matched";
            out.reason = if equivalent.is_empty() {
                "confirmed"
            } else {
                "equivalent_actions_first_declared"
            };
            out.binding_id = Some(&row.id);
            out.priority = Some(row.priority);
            out.target = Some(&row.target);
            out.filter = Some(row.filter);
            out.strategy = Some(&row.strategy);
            out.evidence = Some(hit);
            out.equivalent_bindings = equivalent;
        }
        Ok(out)
    }
}

#[test]
fn inclusive_ranges_are_independent_of_the_m3a_projection() {
    let spans = Ports::new(serde_json::from_str(r#"[1,"5-9",65535]"#).unwrap()).unwrap();
    for p in [1, 5, 7, 9, 65535] {
        assert!(spans.contains(p));
    }
    for p in [0, 4, 10, 65534] {
        assert!(!spans.contains(p));
    }
    assert!(!spans.only(1));
    for s in ["0-1", "3-1", "7-65536", "1-", "+1-2"] {
        assert!(Ports::new(vec![Port::Range(s.into())]).is_err());
    }
}
