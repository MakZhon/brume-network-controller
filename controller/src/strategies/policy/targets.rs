use super::*;
use std::net::IpAddr;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DomainList {
    id: DomainListId,
    domains: Vec<DomainInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IpList {
    id: IpListId,
    networks: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DomainInput {
    Suffix(String),
    Explicit(wire::Object<DomainKind>),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum DomainKind {
    Exact(String),
    Suffix(String),
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TargetInput {
    #[serde(default, deserialize_with = "present")]
    domains: Option<Vec<DomainInput>>,
    #[serde(default, deserialize_with = "present")]
    domain_list_ids: Option<Vec<DomainListId>>,
    #[serde(default, deserialize_with = "present")]
    networks: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    ip_list_ids: Option<Vec<IpListId>>,
}

// Track presence even for [] so a flat field cannot be mixed with selectors.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Component {
    pub(super) id: ComponentId,
    #[serde(default, deserialize_with = "present")]
    domains: Option<Vec<DomainInput>>,
    #[serde(default, deserialize_with = "present")]
    domain_list_ids: Option<Vec<DomainListId>>,
    #[serde(default, deserialize_with = "present")]
    networks: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    ip_list_ids: Option<Vec<IpListId>>,
    #[serde(default, deserialize_with = "present")]
    selectors: Option<Vec<wire::Object<TargetInput>>>,
}

impl Component {
    pub(super) fn resolve(self, lists: &mut Lists) -> Result<Arc<[Selector]>, Error> {
        if let Some(groups) = self.selectors {
            if groups.is_empty()
                || self.domains.is_some()
                || self.networks.is_some()
                || self.domain_list_ids.is_some()
                || self.ip_list_ids.is_some()
            {
                return Err(Error::Component(self.id.0));
            }
            let selectors: Arc<[Selector]> = groups
                .into_iter()
                .map(|item| lists.expand(item.0))
                .collect::<Result<_, _>>()?;
            // Multiple independent IP arms must not reintroduce a catch-all.
            let mut networks = selectors
                .iter()
                .filter(|s| !s.has_domains())
                .flat_map(|s| s.networks.keys())
                .collect::<Vec<_>>();
            networks.sort_unstable();
            Selector::reject_global(networks)?;
            return Ok(selectors);
        }
        let flat = TargetInput {
            domains: self.domains,
            networks: self.networks,
            domain_list_ids: self.domain_list_ids,
            ip_list_ids: self.ip_list_ids,
        };
        Ok(Arc::from([lists.expand(flat)?]))
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Network {
    pub start: IpAddr,
    pub end: IpAddr,
    pub prefix: u8,
}

impl std::fmt::Display for Network {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.start, self.prefix)
    }
}

impl Serialize for Network {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl Network {
    pub(super) fn parse(raw: &str) -> Result<Self, Error> {
        let invalid = || Error::Target("invalid IP or prefix; /0 is forbidden".into());
        let (ip, bits) = raw
            .split_once('/')
            .map_or((raw, None), |(ip, b)| (ip, Some(b)));
        let addr: IpAddr = ip.parse().map_err(|_| invalid())?;
        let width = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match bits {
            None => width,
            Some(s) if s.bytes().all(|b| b.is_ascii_digit()) => {
                s.parse::<u8>().map_err(|_| invalid())?
            }
            _ => return Err(invalid()),
        };
        if prefix == 0 || prefix > width {
            return Err(invalid());
        }
        // Prefix is nonzero, so even an IPv6 shift fits in u128.
        let mask = (1u128 << (width - prefix)) - 1;
        let (start, end) = match addr {
            IpAddr::V4(a) => (
                IpAddr::V4((a.to_bits() & !(mask as u32)).into()),
                IpAddr::V4((a.to_bits() | mask as u32).into()),
            ),
            IpAddr::V6(a) => (
                IpAddr::V6((a.to_bits() & !mask).into()),
                IpAddr::V6((a.to_bits() | mask).into()),
            ),
        };
        if start != addr {
            return Err(Error::Target(format!(
                "host bits set; use {start}/{prefix}"
            )));
        }
        Ok(Self { start, end, prefix })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        self.start <= ip && ip <= self.end
    }
}

#[derive(Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub(super) enum Source {
    Inline,
    List(Arc<str>),
}

#[derive(Default, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Selector {
    pub exact: BTreeMap<Arc<str>, Source>,
    pub suffix: BTreeMap<Arc<str>, Source>,
    pub networks: BTreeMap<Network, Source>,
}

impl Selector {
    pub fn len(&self) -> usize {
        self.exact.len() + self.suffix.len() + self.networks.len()
    }
    pub fn empty(&self) -> bool {
        self.len() == 0
    }
    pub fn legacy(groups: &[Self]) -> bool {
        groups.len() == 1
            && groups[0].exact.is_empty()
            && groups[0].networks.is_empty()
            && groups[0]
                .suffix
                .values()
                .all(|s| matches!(s, Source::Inline))
    }
    pub fn has_domains(&self) -> bool {
        !self.exact.is_empty() || !self.suffix.is_empty()
    }

    // Exact wins for explanation, then the most specific label suffix.
    pub fn name_hit(&self, name: &str) -> Option<(&'static str, &str, &Source)> {
        if let Some((key, source)) = self.exact.get_key_value(name) {
            return Some(("exact", key, source));
        }
        let mut rest = name;
        loop {
            if let Some((key, source)) = self.suffix.get_key_value(rest) {
                return Some(("suffix", key, source));
            }
            rest = rest.split_once('.')?.1;
        }
    }

    fn insert_domains(&mut self, values: Vec<DomainInput>, source: Source) -> Result<(), Error> {
        for value in values {
            let (raw, map) = match value {
                DomainInput::Suffix(v)
                | DomainInput::Explicit(wire::Object(DomainKind::Suffix(v))) => {
                    (v, &mut self.suffix)
                }
                DomainInput::Explicit(wire::Object(DomainKind::Exact(v))) => (v, &mut self.exact),
            };
            let name = domain(&raw).ok_or_else(|| Error::Target("invalid domain".into()))?;
            map.insert(name.into(), source.clone());
        }
        Ok(())
    }

    fn insert_ips(&mut self, values: Vec<String>, source: Source) -> Result<(), Error> {
        for raw in values {
            self.networks.insert(Network::parse(&raw)?, source.clone());
        }
        Ok(())
    }

    // Sorted intervals: reject a union that recreates /0 in either family.
    fn reject_global<'a>(networks: impl IntoIterator<Item = &'a Network>) -> Result<(), Error> {
        let mut next = [0u128; 2];
        for net in networks {
            let (lo, hi, max, i) = match (net.start, net.end) {
                (IpAddr::V4(a), IpAddr::V4(b)) => (
                    a.to_bits() as u128,
                    b.to_bits() as u128,
                    u32::MAX as u128,
                    0,
                ),
                (IpAddr::V6(a), IpAddr::V6(b)) => (a.to_bits(), b.to_bits(), u128::MAX, 1),
                _ => unreachable!("same address family"),
            };
            if lo <= next[i] {
                if hi == max {
                    return Err(Error::Target("networks cover entire address family".into()));
                }
                next[i] = next[i].max(hi + 1);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Lists {
    domains: BTreeMap<DomainListId, Selector>,
    ips: BTreeMap<IpListId, Selector>,
    expanded: usize,
}

impl Lists {
    pub fn new(domains: Vec<DomainList>, ips: Vec<IpList>) -> Result<Self, Error> {
        let mut lists = Self::default();
        for list in domains {
            let mut values = Selector::default();
            values.insert_domains(list.domains, Source::List(Arc::from(list.id.0.as_str())))?;
            if values.empty() || lists.domains.insert(list.id, values).is_some() {
                return Err(Error::Target("empty or duplicate domain list".into()));
            }
        }
        for list in ips {
            let mut values = Selector::default();
            values.insert_ips(list.networks, Source::List(Arc::from(list.id.0.as_str())))?;
            Selector::reject_global(values.networks.keys())?;
            if values.empty() || lists.ips.insert(list.id, values).is_some() {
                return Err(Error::Target("empty or duplicate IP list".into()));
            }
        }
        Ok(lists)
    }

    pub fn expand(&mut self, input: TargetInput) -> Result<Selector, Error> {
        // Omission is optional. An explicitly requested axis must contribute
        // at least one value after merging inline and named sources.
        let need_domains = input.domains.is_some() || input.domain_list_ids.is_some();
        let need_ips = input.networks.is_some() || input.ip_list_ids.is_some();
        let mut out = Selector::default();
        out.insert_domains(input.domains.unwrap_or_default(), Source::Inline)?;
        out.insert_ips(input.networks.unwrap_or_default(), Source::Inline)?;
        let domains = input
            .domain_list_ids
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|id| {
                self.domains
                    .get(id)
                    .ok_or_else(|| Error::Target(format!("unknown domain list {}", id.0)))
            });
        let ips = input
            .ip_list_ids
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|id| {
                self.ips
                    .get(id)
                    .ok_or_else(|| Error::Target(format!("unknown IP list {}", id.0)))
            });
        for list in domains.chain(ips) {
            let list = list?;
            self.expanded += list.len();
            if self.expanded > 32768 {
                return Err(Error::Limit);
            }
            for (src, dst) in [
                (&list.exact, &mut out.exact),
                (&list.suffix, &mut out.suffix),
            ] {
                for (name, source) in src {
                    dst.entry(name.clone()).or_insert_with(|| source.clone());
                }
            }
            for (net, source) in &list.networks {
                out.networks.entry(*net).or_insert_with(|| source.clone());
            }
        }
        if need_domains && !out.has_domains() {
            return Err(Error::Target(
                "empty domain condition; omit it for IP-only matching".into(),
            ));
        }
        if need_ips && out.networks.is_empty() {
            return Err(Error::Target(
                "empty IP condition; omit it for domain-only matching".into(),
            ));
        }
        if out.empty() {
            return Err(Error::Target("empty selector".into()));
        }
        Selector::reject_global(out.networks.keys())?;
        Ok(out)
    }
}
