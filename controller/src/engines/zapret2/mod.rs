//! Offline method descriptions. No process, filesystem or network access.
mod check;
mod groups;
mod positions;
pub mod strategy;
pub use check::{Compatibility, MAX_INPUT, Report};
pub use positions::{SymbolicPositions, UrgentBoundary};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const BUILTIN: &str = include_str!("catalog/builtin/methods.json");
const CUSTOM: &str = include_str!("catalog/custom/methods.json");
const SCHEMA: u8 = 1;
type Result<T> = std::result::Result<T, String>;

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Builtin,
    Custom,
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Transport {
    Tcp,
    Udp,
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum Event {
    Syn,
    SynAck,
    HttpRequest,
    ClientHello,
    Data,
    Dht,
}

#[derive(Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
enum Illustration {
    #[default]
    Text,
    Segments,
    Window,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Counter {
    mode: String,
    name: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TlsOption {
    kind: String,
    requires_hostname: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Field {
    Flag,
    Integer,
    Range {
        min: i32,
        max: i32,
    },
    Choice(Vec<String>),
    Choices(Vec<String>),
    Hostname,
    Cutoff {
        modes: Vec<Counter>,
        min: i32,
        max: i32,
    },
    TlsMod(Vec<TlsOption>),
    UrgentPointer(positions::UrgentPointer),
    Position,
    Positions {
        min: usize,
        max: usize,
    },
    Resource,
    OutputResource,
    Bytes(usize),
    Unsupported(String),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Parameter {
    key: String,
    name: String,
    field: Field,
    #[serde(default)]
    required: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Ordered {
    lower: String,
    upper: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    id: String,
    function: String,
    name: String,
    description: String,
    category: String,
    libraries: Vec<String>,
    transports: Vec<Transport>,
    // Empty means no additional event constraint in this editor.
    events: Vec<Event>,
    groups: Vec<String>,
    parameters: Vec<Parameter>,
    #[serde(default)]
    ordered: Vec<Ordered>,
    #[serde(default)]
    illustration: Illustration,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    schema: u8,
    revision: String,
    methods: Vec<Definition>,
}

#[derive(Serialize)]
pub struct Method {
    source: Source,
    #[serde(flatten)]
    definition: Definition,
}

const GROUPS: [&str; 7] = [
    "direction",
    "payload",
    "fooling",
    "ip_id",
    "rawsend",
    "reconstruct",
    "ipfrag",
];

#[derive(Serialize)]
pub struct Catalog {
    schema: u8,
    builtin_revision: String,
    custom_revision: String,
    declared_groups: [&'static str; 7],
    group_limit: &'static str,
    group_catalog: groups::GroupCatalog,
    position_catalog: positions::PositionCatalog,
    methods: Vec<Method>,
}

fn id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)
}

fn unique<T: PartialEq>(items: &[T], max: usize) -> bool {
    items.len() <= max
        && items
            .iter()
            .enumerate()
            .all(|(i, x)| !items[..i].contains(x))
}

fn identifiers(items: &[String], max: usize) -> bool {
    unique(items, max) && items.iter().all(|v| id(v))
}

impl Definition {
    fn validate(&self) -> Result<()> {
        if !id(&self.id)
            || !id(&self.function)
            || !text(&self.name)
            || !text(&self.description)
            || !text(&self.category)
            || self.libraries.is_empty()
            || !identifiers(&self.libraries, 16)
            || self.transports.is_empty()
            || !unique(&self.transports, 2)
            || !unique(&self.events, 6)
            || !unique(&self.groups, GROUPS.len())
            || self.groups.iter().any(|g| !GROUPS.contains(&g.as_str()))
            || self.parameters.len() > 32
            || self.ordered.len() > 16
        {
            return Err("invalid method metadata or group reference".into());
        }
        let mut keys = BTreeSet::new();
        for p in &self.parameters {
            let valid = match &p.field {
                Field::Choice(v) | Field::Choices(v) => !v.is_empty() && identifiers(v, 32),
                Field::Range { min, max } => min <= max,
                Field::UrgentPointer(spec) => {
                    self.id == "oob" && p.key == "urp" && !p.required && spec.valid()
                }
                Field::Cutoff { modes, min, max } => {
                    let mut seen = BTreeSet::new();
                    *min >= 0
                        && min <= max
                        && !modes.is_empty()
                        && modes.iter().all(|m| {
                            matches!(m.mode.as_str(), "n" | "d" | "b" | "s" | "p")
                                && text(&m.name)
                                && seen.insert(&m.mode)
                        })
                }
                Field::TlsMod(options) => {
                    let mut seen = BTreeSet::new();
                    !options.is_empty()
                        && options.iter().all(|op| {
                            matches!(
                                op.kind.as_str(),
                                "rnd" | "rndsni" | "sni" | "dupsid" | "padencap"
                            ) && op.requires_hostname == (op.kind == "sni")
                                && seen.insert(&op.kind)
                        })
                }
                Field::Positions { min, max } => *min > 0 && min <= max && *max <= 32,
                Field::Bytes(n) => (1..=64).contains(n),
                Field::Unsupported(reason) => text(reason) && !p.required,
                _ => true,
            };
            if !valid
                || !id(&p.key)
                || !text(&p.name)
                || !keys.insert(&p.key)
                || GROUPS.contains(&p.key.as_str())
            {
                return Err(format!("{}: invalid or duplicate parameter", self.id));
            }
        }
        let integer = |key: &str| {
            self.parameters
                .iter()
                .any(|p| p.key == key && matches!(p.field, Field::Integer | Field::Range { .. }))
        };
        for pair in &self.ordered {
            if pair.lower == pair.upper || !integer(&pair.lower) || !integer(&pair.upper) {
                return Err(format!("{}: invalid integer constraint", self.id));
            }
        }
        Ok(())
    }
}

impl Catalog {
    pub fn embedded() -> Result<Self> {
        Self::load(BUILTIN, CUSTOM)
    }

    fn load(builtin: &str, custom: &str) -> Result<Self> {
        fn parse(input: &str) -> Result<Bundle> {
            if input.len() > 256 * 1024 {
                return Err("catalog too large".into());
            }
            let b: Bundle = serde_json::from_str(input).map_err(|e| e.to_string())?;
            if b.schema != SCHEMA || !id(&b.revision) || b.methods.len() > 128 {
                return Err("invalid catalog schema, revision or size".into());
            }
            // Derived Serde accepts positional records and object-shaped unit tags.
            // Check the original shape separately, after typed duplicate detection.
            let raw: serde_json::Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
            if !raw.is_object() {
                return Err("expected catalog object".into());
            }
            for (i, method) in b.methods.iter().enumerate() {
                let item = &raw["methods"][i];
                if !item.is_object()
                    || ["events", "transports"].iter().any(|k| {
                        item[*k]
                            .as_array()
                            .is_none_or(|v| v.iter().any(|x| !x.is_string()))
                    })
                    || item.get("illustration").is_some_and(|v| !v.is_string())
                    || item["ordered"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|x| !x.is_object()))
                {
                    return Err(format!("{}: invalid method shape", method.id));
                }
                for (j, param) in method.parameters.iter().enumerate() {
                    let entry = &item["parameters"][j];
                    if !entry.is_object()
                        || entry["field"]
                            != serde_json::to_value(&param.field).map_err(|e| e.to_string())?
                    {
                        return Err(format!(
                            "{}.{}: invalid parameter shape",
                            method.id, param.key
                        ));
                    }
                }
            }
            Ok(b)
        }
        let builtin = parse(builtin)?;
        let custom = parse(custom)?;
        let group_catalog = groups::GroupCatalog::load(groups::BUILTIN_GROUPS)?;
        let mut methods = Vec::new();
        let mut ids = BTreeSet::new();
        let mut functions = BTreeSet::new();
        for (source, bundle) in [
            (Source::Builtin, builtin.methods),
            (Source::Custom, custom.methods),
        ] {
            for definition in bundle {
                definition.validate()?;
                group_catalog.check_collisions(&definition)?;
                if !ids.insert(definition.id.clone())
                    || !functions.insert(definition.function.clone())
                {
                    return Err("duplicate method ID or function".into());
                }
                methods.push(Method { source, definition });
            }
        }
        Ok(Self {
            schema: SCHEMA,
            builtin_revision: builtin.revision,
            custom_revision: custom.revision,
            declared_groups: GROUPS,
            group_limit: "До 7 объявленных групп и 34 общих ключей. Проверяется подмножество BNC для одного вызова; применение движком не проверяется.",
            group_catalog,
            position_catalog: positions::PositionCatalog::load(positions::BUILTIN_POSITIONS)?,
            methods,
        })
    }

    pub fn method(&self, id: &str) -> Result<&Method> {
        self.methods
            .iter()
            .find(|m| m.definition.id == id)
            .ok_or_else(|| "unknown method".into())
    }
}

#[cfg(test)]
mod tests;
