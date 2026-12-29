//! Offline catalog and synthetic traffic decisions. No network or engine actions.
use super::{Registry, directory, valid_id, wire};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU16,
    path::Path,
    sync::Arc,
};
mod analysis;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(crate) mod draft;
mod matching;
mod plan;
pub use plan::{compare, report_json};
mod targets;
use matching::FilterInput;
pub use matching::{Decision, Protocol, TrafficFilter};
use targets::{Component, DomainList, IpList, Lists, Selector, TargetInput};

macro_rules! id {
    ($name:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);
        impl TryFrom<String> for $name {
            type Error = &'static str;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                if valid_id(&value) {
                    Ok(Self(value))
                } else {
                    Err("invalid identifier")
                }
            }
        }
    };
}
id!(ServiceId);
id!(ComponentId);
id!(BindingId);
id!(StrategyId);
id!(CopyId);
id!(DomainListId);
id!(IpListId);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct ComponentKey {
    pub service_id: ServiceId,
    pub component_id: ComponentId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    #[serde(default, deserialize_with = "wire::objects")]
    domain_lists: Vec<DomainList>,
    #[serde(default, deserialize_with = "wire::objects")]
    ip_lists: Vec<IpList>,
    #[serde(deserialize_with = "wire::objects")]
    services: Vec<Service>,
    #[serde(deserialize_with = "wire::objects")]
    strategies: Vec<StrategyRef>,
    #[serde(deserialize_with = "wire::objects")]
    bindings: Vec<Binding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Service {
    id: ServiceId,
    name: String,
    #[serde(deserialize_with = "wire::objects")]
    components: Vec<Component>,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct StrategyRef {
    pub id: StrategyId,
    pub copy_id: CopyId,
    pub group: NonZeroU16,
}

#[derive(Debug, Deserialize, Serialize, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Tcp,
    Udp,
}

// Optional fields may be absent, but an explicit null is never a wildcard.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

// Flat input DTO keeps strict unknown-field checking with Serde.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    id: BindingId,
    service_id: ServiceId,
    component_id: ComponentId,
    strategy_id: StrategyId,
    #[serde(deserialize_with = "wire::object")]
    filter: FilterInput,
    #[serde(default, deserialize_with = "present")]
    exclude: Option<wire::Object<TargetInput>>,
    priority: u32,
    enabled: bool,
}

const MAX_ROWS: usize = 256;
const TIE_WORDS: usize = MAX_ROWS.div_ceil(64);

#[derive(Serialize)]
pub struct ResolvedBinding {
    pub id: BindingId,
    #[serde(flatten)]
    pub target: ComponentKey,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<String>,
    #[serde(skip_serializing_if = "Selector::legacy")]
    selectors: Arc<[Selector]>,
    #[serde(skip_serializing_if = "Selector::empty")]
    exclude: Selector,
    #[serde(skip)]
    possible: Vec<bool>,
    #[serde(skip)]
    hostlist: bool,
    #[serde(skip)]
    other_transport: bool,
    #[serde(skip)]
    service_name: Arc<str>,
    #[serde(skip)]
    warning: Option<&'static str>,
    // Earlier overlapping equivalent rows, indexed in the sorted active plan.
    #[serde(skip)]
    ties: [u64; TIE_WORDS],
    pub strategy: StrategyRef,
    pub filter: TrafficFilter,
    pub priority: u32,
}

impl ResolvedBinding {
    fn same_action(&self, other: &Self) -> bool {
        self.strategy.copy_id == other.strategy.copy_id
            && self.strategy.group == other.strategy.group
    }
}

pub struct Engine {
    rows: Vec<ResolvedBinding>,
    pub warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid catalog at line {0}, column {1}")]
    Schema(usize, usize),
    #[error("invalid or duplicate service/component: {0}")]
    Component(String),
    #[error("invalid strategy {0}: {1}")]
    Strategy(String, &'static str),
    #[error("invalid binding {0}: {1}")]
    Binding(String, &'static str),
    #[error("catalog or resolved output exceeds limits")]
    Limit,
    #[error("unreadable or incomplete M3A directory")]
    Directory,
    #[error("invalid target: {0}")]
    Target(String),
    #[error("invalid synthetic request: {0}")]
    Request(&'static str),
    #[error("equal-priority conflict: {0} and {1}; example: {2}")]
    Conflict(String, String, String),
}

fn domain(value: &str) -> Option<String> {
    let name = value.strip_suffix('.').unwrap_or(value);
    let (_, suffix) = name.rsplit_once('.')?;
    // Numeric final labels and hex IPv4 spellings are ambiguous as hosts.
    if name.len() > 253
        || suffix.bytes().all(|b| b.is_ascii_digit())
        || suffix
            .strip_prefix("0x")
            .or_else(|| suffix.strip_prefix("0X"))
            .is_some_and(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
        || !name.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some(name.to_ascii_lowercase())
}

impl Catalog {
    fn resolve(self, registry: &Registry) -> Result<Engine, Error> {
        self.resolve_with(registry, |_, _, _| {})
    }

    fn resolve_with(
        self,
        registry: &Registry,
        mut observe: impl FnMut(&BindingId, &ComponentKey, TrafficFilter),
    ) -> Result<Engine, Error> {
        let mut lists = Lists::new(self.domain_lists, self.ip_lists)?;
        let mut services = BTreeMap::new();
        let mut components = BTreeMap::new();
        for service in self.services {
            if !super::printable(&service.name)
                || service.components.is_empty()
                || services
                    .insert(service.id.clone(), Arc::<str>::from(service.name))
                    .is_some()
            {
                return Err(Error::Component(service.id.0));
            }
            for component in service.components {
                let key = ComponentKey {
                    service_id: service.id.clone(),
                    component_id: component.id.clone(),
                };
                let invalid =
                    || Error::Component(format!("{}/{}", key.service_id.0, key.component_id.0));
                if components.contains_key(&key) {
                    return Err(invalid());
                }
                components.insert(key, component.resolve(&mut lists)?);
            }
        }

        let mut strategies = BTreeMap::new();
        for strategy in self.strategies {
            let invalid = |reason| Error::Strategy(strategy.id.0.clone(), reason);
            if strategies.contains_key(&strategy.id) {
                return Err(invalid("duplicate id"));
            }
            let copy = registry
                .copies
                .iter()
                .find(|c| c.id == strategy.copy_id.0)
                .ok_or_else(|| invalid("unknown copy_id"))?;
            if copy.parse != "recognized" {
                return Err(invalid("partial or unavailable M3A copy"));
            }
            let group = copy
                .groups
                .get(usize::from(strategy.group.get()) - 1)
                .ok_or_else(|| invalid("group out of range"))?;
            strategies.insert(strategy.id.clone(), (strategy, group));
        }

        let mut ids = BTreeSet::new();
        let mut rows = Vec::new();
        let mut terms = 0;
        let mut selector_count = 0;
        for binding in self.bindings {
            let invalid = |reason| Error::Binding(binding.id.0.clone(), reason);
            if !ids.insert(binding.id.clone()) {
                return Err(invalid("duplicate id"));
            }
            let target = ComponentKey {
                service_id: binding.service_id,
                component_id: binding.component_id,
            };
            let selectors = components
                .get(&target)
                .ok_or_else(|| invalid("unknown service/component pair"))?;
            let (strategy, group) = strategies
                .get(&binding.strategy_id)
                .ok_or_else(|| invalid("unknown strategy"))?;
            let filter = binding.filter.resolve(group).map_err(invalid)?;
            let exclude = match binding.exclude {
                Some(wire::Object(input)) => lists.expand(input)?,
                None => Selector::default(),
            };
            observe(&binding.id, &target, filter);
            if !binding.enabled {
                continue;
            }
            terms += selectors.iter().map(Selector::len).sum::<usize>() + exclude.len();
            selector_count += selectors.len();
            if terms > 8192 || selector_count > 512 || rows.len() >= MAX_ROWS {
                return Err(Error::Limit);
            }
            rows.push(ResolvedBinding {
                service_name: services[&target.service_id].clone(),
                hostlist: group.hostlist,
                other_transport: group.filters.len() > 1,
                warning: None,
                ties: [0; TIE_WORDS],
                id: binding.id,
                target,
                domains: Vec::new(),
                selectors: selectors.clone(),
                possible: vec![false; selectors.len()],
                exclude,
                strategy: strategy.clone(),
                filter,
                priority: binding.priority,
            });
        }
        // Equivalent actions at the same priority retain declaration order.
        rows.sort_by_key(|row| row.priority);
        let warnings = analysis::check(&mut rows)?;
        Ok(Engine { rows, warnings })
    }
}

pub const MAX_INPUT: usize = 256 * 1024;

/// Read local .args projections with M3A's bounded reader. Never loads trial data.
pub fn preview(input: &[u8], copies: &Path) -> Result<Vec<ResolvedBinding>, Error> {
    Ok(compile(input, copies)?.into_preview())
}

impl Engine {
    pub fn into_preview(mut self) -> Vec<ResolvedBinding> {
        for row in &mut self.rows {
            if Selector::legacy(&row.selectors) {
                row.domains = row.selectors[0]
                    .suffix
                    .keys()
                    .map(ToString::to_string)
                    .collect();
            }
        }
        self.rows
    }
}

pub fn compile(input: &[u8], copies: &Path) -> Result<Engine, Error> {
    parse_catalog(input)?.resolve(&snapshot(copies)?)
}

fn parse_catalog(input: &[u8]) -> Result<Catalog, Error> {
    if input.len() > MAX_INPUT {
        return Err(Error::Limit);
    }
    let wire::Object(catalog): wire::Object<Catalog> =
        serde_json::from_slice(input).map_err(|e| Error::Schema(e.line(), e.column()))?;
    Ok(catalog)
}

fn snapshot(copies: &Path) -> Result<Registry, Error> {
    let dir = directory(copies).map_err(|_| Error::Directory)?;
    let mut registry = Registry::default();
    registry.scan_copies(&dir, false);
    if !registry.warnings.is_empty() {
        return Err(Error::Directory);
    }
    Ok(registry)
}

#[cfg(test)]
mod filter_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    const DEMO: &[u8] = include_bytes!("../../../docs/examples/m3f/demo.json");
    const COPIES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/examples/m3a");

    fn fixture() -> Value {
        serde_json::from_slice(DEMO).unwrap()
    }
    fn check(input: &Value) -> Result<Vec<ResolvedBinding>, Error> {
        preview(&serde_json::to_vec(input).unwrap(), Path::new(COPIES))
    }

    #[test]
    fn scoped_ids_and_reusable_strategy() {
        let rows = preview(DEMO, Path::new(COPIES)).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].target.component_id, rows[3].target.component_id);
        assert_ne!(rows[0].target, rows[3].target);
        assert_eq!(rows[0].strategy.id, rows[3].strategy.id);
        assert_eq!(rows[0].domains, ["youtu.be", "youtube.com"]);
        assert_eq!(rows[3].domains, ["discord.com"]);
        assert_eq!(rows[1].target, rows[2].target);
        assert_eq!(rows[1].strategy.group.get(), 2);
        assert_eq!(rows[2].strategy.group.get(), 3);
        assert!(matches!(rows[1].filter.transport, Transport::Tcp));
        assert!(matches!(rows[2].filter.transport, Transport::Udp));
    }

    #[test]
    fn opaque_ids_do_not_collide_when_joined_with_a_separator() {
        let mut input = fixture();
        input["services"][0]["id"] = json!("a-b");
        input["services"][0]["components"][0]["id"] = json!("c");
        input["services"][1]["id"] = json!("a");
        input["services"][1]["components"][0]["id"] = json!("b-c");
        for b in &mut input["bindings"].as_array_mut().unwrap()[..3] {
            b["service_id"] = json!("a-b");
        }
        input["bindings"][0]["id"] = json!("unrelated_id");
        input["bindings"][0]["component_id"] = json!("c");
        input["bindings"][3]["service_id"] = json!("a");
        input["bindings"][3]["component_id"] = json!("b-c");
        input["bindings"][3]["priority"] = json!(100);
        let rows = check(&input).unwrap();
        assert_eq!(rows[0].id.0, "unrelated_id");
        assert_eq!(rows[0].domains, ["youtu.be", "youtube.com"]);
        assert_eq!(rows[1].domains, ["discord.com"]);
        input["bindings"][3]["component_id"] = json!("B-c");
        assert!(matches!(check(&input), Err(Error::Binding(..))));
    }

    #[test]
    fn requires_named_objects_and_unique_fields() {
        let mut input = fixture();
        let positional = json!([input["services"], input["strategies"], input["bindings"]]);
        assert!(matches!(check(&positional), Err(Error::Schema(..))));
        for (path, value) in [
            ("/services/0/components/0", json!(["web", ["youtube.com"]])),
            ("/strategies/0", json!(["strategy-001", "demo-v2", 1])),
            ("/bindings/0/filter", json!(["tcp", 443])),
            ("/bindings/0/filter/transport", json!({"tcp": null})),
        ] {
            let mut changed = input.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(matches!(check(&changed), Err(Error::Schema(..))), "{path}");
        }
        let duplicate = input
            .to_string()
            .replacen("\"port\":443", "\"port\":443,\"port\":443", 1);
        assert!(matches!(
            preview(duplicate.as_bytes(), Path::new(COPIES)),
            Err(Error::Schema(..))
        ));
        input["strategies"][0]["sha256"] = json!("obsolete");
        assert!(matches!(check(&input), Err(Error::Schema(..))));
    }

    #[test]
    fn partial_copy_is_rejected_even_if_the_selected_filter_is_clear() {
        for bytes in [b"--filter-tcp=443 --unknown=x".as_slice(), b"--filter-tcp="] {
            let mut registry = Registry::default();
            registry
                .copies
                .push(super::super::projection("demo-v2".into(), bytes));
            let catalog: Catalog = serde_json::from_slice(DEMO).unwrap();
            assert!(matches!(
                catalog.resolve(&registry),
                Err(Error::Strategy(_, "partial or unavailable M3A copy"))
            ));
        }
    }

    #[test]
    fn repeated_bindings_cannot_expand_beyond_the_domain_budget() {
        let mut input = fixture();
        input["services"][0]["components"][0]["domains"] = json!(
            (0..128)
                .map(|i| format!("d{i}.example"))
                .collect::<Vec<_>>()
        );
        let mut binding = input["bindings"][0].clone();
        let rows = input["bindings"].as_array_mut().unwrap();
        rows.clear();
        for i in 0..64 {
            binding["id"] = json!(i.to_string());
            rows.push(binding.clone());
        }
        assert_eq!(check(&input).unwrap().len(), 64);
        input["bindings"]
            .as_array_mut()
            .unwrap()
            .push(fixture()["bindings"][0].clone());
        assert!(matches!(check(&input), Err(Error::Limit)));
    }

    #[test]
    fn rejects_nonexistent_pairs_and_strategy() {
        for (field, value) in [
            ("component_id", "video"),
            ("service_id", "typo"),
            ("strategy_id", "unknown"),
        ] {
            let mut input = fixture();
            input["bindings"][3][field] = json!(value);
            assert!(matches!(check(&input), Err(Error::Binding(..))));
        }
    }

    #[test]
    fn no_duplicate_keys_in_any_registry() {
        for path in [
            "/services",
            "/services/0/components",
            "/strategies",
            "/bindings",
        ] {
            let mut input = fixture();
            let entries = input.pointer_mut(path).unwrap().as_array_mut().unwrap();
            entries.push(entries[0].clone());
            assert!(check(&input).is_err(), "{path}");
        }
    }

    #[test]
    fn compatible_copy_resolves_by_name_and_group() {
        let mut input = fixture();
        input["strategies"][0]["copy_id"] = json!("demo-v1");
        let rows = check(&input).unwrap();
        assert_eq!(rows[0].strategy.copy_id.0, "demo-v1");
        assert_eq!(rows[3].strategy.copy_id.0, "demo-v1");
        assert_eq!(rows[1].strategy.copy_id.0, "demo-v2");
        assert_eq!(
            serde_json::to_value(&rows[0].strategy).unwrap(),
            json!({"id": "strategy-001", "copy_id": "demo-v1", "group": 1})
        );
    }

    #[test]
    fn verify_copy_id_and_one_based_group() {
        for (field, value) in [
            ("copy_id", json!("missing")),
            ("group", json!(0)),
            ("group", json!(4)),
            ("group", json!(3)),
        ] {
            let mut input = fixture();
            input["strategies"][0][field] = value;
            assert!(check(&input).is_err());
        }
    }

    #[test]
    fn disabled_still_validated_and_order_is_stable() {
        let mut input = fixture();
        input["bindings"][0]["enabled"] = json!(false);
        input["bindings"][3]["priority"] = json!(5);
        let rows = check(&input).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].id.0, "binding-004");
        input["bindings"][0]["component_id"] = json!("does-not-exist");
        assert!(check(&input).is_err());
    }

    #[test]
    fn normalized_domains_and_no_empty_or_global_selector() {
        let mut input = fixture();
        input["services"][0]["components"][0]["domains"] = json!(["YouTube.COM.", "youtube.com"]);
        assert_eq!(check(&input).unwrap()[0].domains, ["youtube.com"]);
        for value in [
            json!([]),
            json!(["*"]),
            json!(["."]),
            json!(["a..b"]),
            json!(["192.0.2.1"]),
            json!(["0x7f.0.0.1"]),
            json!(["127.0X1"]),
            json!(["example.123"]),
            json!(["https://host.example"]),
            json!(["*.example.com"]),
            json!(["a b.test"]),
        ] {
            input["services"][0]["components"][0]["domains"] = value;
            assert!(check(&input).is_err());
        }
    }

    #[test]
    fn strict_filters_and_unknown_fields() {
        for filter in [
            json!({"transport":"tcp","port":0}),
            json!({"transport":"tcp","port":65536}),
            json!({"transport":"udp","port":443}),
            json!({"transport":"tcp","port":80}),
            json!({"transport":"tcp","port":443,"l7":"tls"}),
            json!({"transport":"quic","port":443}),
        ] {
            let mut input = fixture();
            input["bindings"][0]["filter"] = filter;
            assert!(check(&input).is_err());
        }
    }

    #[test]
    fn schema_limits_and_no_leaked_input() {
        assert!(matches!(
            preview(&vec![0; MAX_INPUT + 1], Path::new(COPIES)),
            Err(Error::Limit)
        ));
        let mut input = fixture();
        input["bindings"][0]["extra"] = json!("private");
        let err = check(&input).err().unwrap();
        assert!(matches!(err, Error::Schema(..)));
        assert!(!err.to_string().contains("private"));
    }
}
