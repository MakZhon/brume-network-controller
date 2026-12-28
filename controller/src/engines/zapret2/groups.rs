//! Shared descriptions are immutable. A check owns its own map of supplied keys.
use super::*;
use check::Value;

pub(super) const BUILTIN_GROUPS: &str = include_str!("catalog/builtin/groups.json");
const FIELD_COUNT: usize = 34;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GroupCatalog {
    schema: u8,
    revision: String,
    groups: Vec<Group>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Group {
    id: String,
    name: String,
    parameters: Vec<SharedParameter>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SharedParameter {
    key: String,
    name: String,
    description: String,
    // The file supplies labels only. It cannot widen a range or redirect a dependency.
    #[serde(skip_deserializing, flatten, skip_serializing_if = "Option::is_none")]
    rule: Option<Rule>,
}

#[derive(Serialize)]
struct Rule {
    field: Kind,
    transports: Vec<Transport>,
    ip_version: Option<u8>,
    required: bool,
    dependency: Dependency,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Dependency {
    None,
    Exclusive(&'static str),
    RequiresTrue(&'static str),
    RequiresChoice {
        key: &'static str,
        value: &'static str,
    },
    Disjoint(&'static str),
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Payload {
        tcp: [&'static str; 2],
        udp: [&'static str; 2],
        events: Vec<(Event, Option<&'static str>)>,
    },
    AutoTtl {
        delta: [i32; 2],
        min: [i32; 2],
        max: [i32; 2],
    },
    Interface {
        min_bytes: usize,
        max_bytes: usize,
    },
    Unsigned {
        min: u32,
        max: u32,
    },
    Aligned {
        min: i32,
        max: i32,
        multiple_of: i32,
    },
    #[serde(untagged)]
    Basic(Field),
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

impl Rule {
    // Closed vocabulary of group fields, independent of method IDs. The same
    // bounds, choices and dependencies drive both `list` and `check`.
    fn for_key(group: &str, key: &str) -> Result<Self> {
        use Dependency::*;
        use Field::*;
        use Kind::*;
        use Transport::*;
        let mut dependency = Dependency::None;
        let field = match (group, key) {
            ("direction", "dir") => Basic(Choice(strings(&["in", "out", "any"]))),
            ("payload", "payload") => Payload {
                tcp: ["http_req", "tls_client_hello"],
                udp: ["quic_initial", "dht"],
                events: vec![
                    (Event::HttpRequest, Some("http_req")),
                    (Event::ClientHello, Some("tls_client_hello")),
                    (Event::Dht, Some("dht")),
                    (Event::Data, Option::None),
                ],
            },
            ("fooling", "ip_ttl" | "ip6_ttl") => Basic(Range { min: 1, max: 255 }),
            ("fooling", "ip_autottl" | "ip6_autottl") => {
                dependency = Exclusive(if key == "ip_autottl" {
                    "ip_ttl"
                } else {
                    "ip6_ttl"
                });
                AutoTtl {
                    delta: [-255, 255],
                    min: [1, 255],
                    max: [1, 255],
                }
            }
            ("fooling", "ip6_hopbyhop2" | "ip6_destopt2") => {
                dependency = RequiresTrue(if key == "ip6_hopbyhop2" {
                    "ip6_hopbyhop"
                } else {
                    "ip6_destopt"
                });
                Basic(Flag)
            }
            (
                "fooling",
                "ip6_hopbyhop" | "ip6_destopt" | "ip6_routing" | "ip6_ah" | "tcp_md5" | "tcp_ts_up"
                | "tcp_nop_del",
            )
            | ("reconstruct", "badsum")
            | ("ipfrag", "ipfrag_disorder") => Basic(Flag),
            ("fooling", "tcp_seq" | "tcp_ack" | "tcp_ts") => Basic(Range {
                min: i32::MIN,
                max: i32::MAX,
            }),
            ("fooling", "tcp_flags_set" | "tcp_flags_unset") => {
                if key == "tcp_flags_unset" {
                    dependency = Disjoint("tcp_flags_set");
                }
                Basic(Choices(strings(&[
                    "FIN", "SYN", "RST", "PSH", "ACK", "URG", "ECE", "CWR",
                ])))
            }
            ("fooling", "fool") => Basic(Unsupported(
                "Ссылки на функции Lua не поддерживаются.".into(),
            )),
            ("ip_id", "ip_id") => Basic(Choice(strings(&["seq", "rnd", "zero", "none"]))),
            ("ip_id", "ip_id_conn") => {
                dependency = RequiresChoice {
                    key: "ip_id",
                    value: "seq",
                };
                Basic(Flag)
            }
            ("rawsend", "repeats") => Basic(Range { min: 1, max: 16 }),
            ("rawsend", "ifout") => Interface {
                min_bytes: 1,
                max_bytes: 15,
            },
            ("rawsend", "fwmark") => Unsigned {
                min: 0,
                max: u32::MAX,
            },
            ("ipfrag", "ipfrag") => Basic(Choice(strings(&["ipfrag2"]))),
            ("ipfrag", "ipfrag_pos_tcp" | "ipfrag_pos_udp") => Aligned {
                min: 8,
                max: 65528,
                multiple_of: 8,
            },
            ("ipfrag", "ipfrag_next") => Basic(Range { min: 0, max: 255 }),
            ("ipfrag", "ipfrag_pos_icmp") => {
                Basic(Unsupported("Контекст ICMP отсутствует в BNC.".into()))
            }
            ("ipfrag", "ipfrag_pos") => Basic(Unsupported(
                "Прочие транспорты вне модели TCP и UDP.".into(),
            )),
            _ => return Err("unknown group field".into()),
        };
        let transports = match key {
            "ipfrag_pos_udp" => vec![Udp],
            "ipfrag_pos_icmp" | "ipfrag_pos" => vec![],
            k if k.starts_with("tcp_") || k == "ipfrag_pos_tcp" => vec![Tcp],
            _ => vec![Tcp, Udp],
        };
        let ip_version = match key {
            "ip_ttl" | "ip_autottl" | "ip_id" | "ip_id_conn" => Some(4),
            k if k.starts_with("ip6_") || k == "ipfrag_next" => Some(6),
            _ => Option::None,
        };
        Ok(Self {
            field,
            transports,
            ip_version,
            required: key == "ipfrag",
            dependency,
        })
    }
}

impl GroupCatalog {
    pub(super) fn load(input: &str) -> Result<Self> {
        if input.len() > 64 * 1024 {
            return Err("group catalog too large".into());
        }
        let mut catalog: Self =
            serde_json::from_str(input).map_err(|_| "invalid group catalog JSON")?;
        let raw: serde_json::Value =
            serde_json::from_str(input).map_err(|_| "invalid group catalog")?;
        if serde_json::to_value(&catalog).map_err(|_| "invalid group shape")? != raw
            || catalog.schema != 1
            || !id(&catalog.revision)
            || catalog.groups.len() != GROUPS.len()
        {
            return Err("invalid group schema, shape, revision or count".into());
        }
        let mut ids = BTreeSet::new();
        let mut keys = BTreeSet::new();
        for g in &mut catalog.groups {
            if !GROUPS.contains(&g.id.as_str())
                || !ids.insert(&g.id)
                || !text(&g.name)
                || g.parameters.is_empty()
                || g.parameters.len() > FIELD_COUNT
            {
                return Err("invalid or duplicate group".into());
            }
            for p in &mut g.parameters {
                if !keys.insert(&p.key) || !text(&p.name) || !text(&p.description) {
                    return Err("invalid or duplicate group parameter".into());
                }
                p.rule = Some(Rule::for_key(&g.id, &p.key)?);
            }
        }
        if keys.len() != FIELD_COUNT {
            return Err("incomplete group catalog".into());
        }
        // Check the compiled metadata too, before exposing it to a form.
        for g in &catalog.groups {
            for p in &g.parameters {
                let r = p.rule.as_ref().ok_or("missing group rule")?;
                let target = |key: &str| {
                    g.parameters
                        .iter()
                        .find(|other| other.key == key && other.key != p.key)
                        .and_then(|other| other.rule.as_ref())
                        .filter(|other| other.transports == r.transports)
                        .map(|other| &other.field)
                };
                use Kind::Basic;
                let valid = match &r.dependency {
                    Dependency::None => true,
                    Dependency::RequiresTrue(key) => {
                        matches!(target(key), Some(Basic(Field::Flag)))
                    }
                    Dependency::RequiresChoice { key, value } => {
                        matches!(target(key), Some(Basic(Field::Choice(options))) if options.iter().any(|s| s == value))
                    }
                    Dependency::Exclusive(key) => {
                        matches!(target(key), Some(Basic(Field::Range { .. })))
                    }
                    Dependency::Disjoint(key) => matches!((&r.field, target(key)),
                        (Basic(Field::Choices(a)), Some(Basic(Field::Choices(b)))) if a == b),
                };
                if !valid || !r.field.valid() {
                    return Err("inconsistent group constraints".into());
                }
            }
        }
        Ok(catalog)
    }

    pub(super) fn check_collisions(&self, m: &Definition) -> Result<()> {
        for g in &self.groups {
            if m.groups.contains(&g.id)
                && m.parameters
                    .iter()
                    .any(|own| g.parameters.iter().any(|p| p.key == own.key))
            {
                return Err(format!("{}: own parameter conflicts with {}", m.id, g.id));
            }
        }
        Ok(())
    }
}

impl Kind {
    fn valid(&self) -> bool {
        match self {
            Self::Basic(Field::Flag) => true,
            Self::Basic(Field::Choice(v) | Field::Choices(v)) => {
                !v.is_empty() && identifiers(v, 32)
            }
            Self::Basic(Field::Range { min, max }) => min <= max,
            Self::Basic(Field::Unsupported(reason)) => text(reason),
            Self::Basic(_) => false,
            Self::Unsigned { min, max } => min <= max,
            Self::Interface {
                min_bytes,
                max_bytes,
            } => *min_bytes > 0 && min_bytes <= max_bytes && *max_bytes <= 15,
            Self::Aligned {
                min,
                max,
                multiple_of,
            } => {
                *min > 0
                    && min <= max
                    && *multiple_of > 0
                    && min % multiple_of == 0
                    && max % multiple_of == 0
            }
            Self::AutoTtl { delta, min, max } => {
                delta[0] <= delta[1] && min[0] > 0 && min[0] <= min[1] && min == max
            }
            Self::Payload { tcp, udp, events } => {
                unique(tcp, 2)
                    && unique(udp, 2)
                    && tcp.iter().all(|t| !udp.contains(t))
                    && events
                        .iter()
                        .all(|(_, ty)| ty.is_none_or(|t| tcp.contains(&t) || udp.contains(&t)))
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GroupInput {
    group: String,
    arguments: Vec<Entry>,
}

impl GroupInput {
    // Only consulted after the group and its choices have passed validation.
    pub(super) fn payload(&self) -> Option<&[String]> {
        if self.group != "payload" {
            return None;
        }
        self.arguments.iter().find_map(|arg| match &arg.value {
            SharedValue::Basic(Value::Choices(v)) if arg.key == "payload" => Some(v.as_slice()),
            _ => None,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    key: String,
    value: SharedValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Auto {
    delta: i32,
    min: i32,
    max: i32,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SharedValue {
    Basic(Value),
    Large(u32),
    Auto(Auto),
    // Preserve the key for diagnostics. No rule accepts this variant.
    Invalid(serde::de::IgnoredAny),
}

impl Rule {
    fn accepts(&self, v: &SharedValue, transport: Transport, event: Event) -> bool {
        use SharedValue::*;
        if !self.transports.contains(&transport) {
            return false;
        }
        match (&self.field, v) {
            (Kind::Basic(field), Basic(value)) => field.accepts(value),
            (Kind::Unsigned { min, max }, value) => {
                let n = match value {
                    Basic(Value::Number(x)) => u32::try_from(*x).ok(),
                    Large(x) => Some(*x),
                    _ => None,
                };
                n.is_some_and(|x| (*min..=*max).contains(&x))
            }
            (
                Kind::Interface {
                    min_bytes,
                    max_bytes,
                },
                Basic(Value::Text(s)),
            ) => (*min_bytes..=*max_bytes).contains(&s.len()) && id(s) && !s.starts_with('_'),
            (
                Kind::Aligned {
                    min,
                    max,
                    multiple_of,
                },
                Basic(Value::Number(n)),
            ) => (*min..=*max).contains(n) && n % multiple_of == 0,
            (Kind::AutoTtl { delta, min, max }, Auto(a)) => {
                let within = |[lo, hi]: [i32; 2], x| (lo..=hi).contains(&x);
                within(*delta, a.delta)
                    && within(*min, a.min)
                    && within(*max, a.max)
                    && a.min <= a.max
            }
            (Kind::Payload { tcp, udp, events }, Basic(Value::Choices(values))) => {
                let allowed = if transport == Transport::Tcp {
                    tcp
                } else {
                    udp
                };
                !values.is_empty()
                    && unique(values, allowed.len())
                    && values.iter().all(|s| allowed.contains(&s.as_str()))
                    && events.iter().any(|(e, required)| {
                        *e == event && required.is_none_or(|r| values.iter().any(|s| s == r))
                    })
            }
            _ => false,
        }
    }
}

impl Dependency {
    fn satisfied(&self, value: &SharedValue, entries: &BTreeMap<&str, &SharedValue>) -> bool {
        use SharedValue::Basic;
        let enabled = matches!(value, Basic(Value::Flag(true)));
        match self {
            Self::None => true,
            Self::Exclusive(key) => !entries.contains_key(key),
            Self::RequiresTrue(key) => {
                !enabled || matches!(entries.get(key), Some(Basic(Value::Flag(true))))
            }
            Self::RequiresChoice { key, value } => {
                !enabled || matches!(entries.get(key),Some(Basic(Value::Text(s))) if s==value)
            }
            Self::Disjoint(key) => {
                !matches!((value,entries.get(key)),(Basic(Value::Choices(a)),Some(Basic(Value::Choices(b)))) if a.iter().any(|s|b.contains(s)))
            }
        }
    }
}

impl GroupCatalog {
    // Shape is diagnostic only. Never echo user strings or deserialize values
    // from this map: duplicate fields must fail on the original bytes.
    pub(super) fn shape_error(&self, shape: &serde_json::Value) -> String {
        let Some(raw) = shape.get("group_arguments") else {
            return "invalid call JSON or shape".into();
        };
        let Some(inputs) = raw.as_array() else {
            return "group_arguments: expected array".into();
        };
        let mut context = Vec::new();
        for input in inputs.iter().take(GROUPS.len()) {
            if let Some(g) = self.groups.iter().find(|g| input["group"] == g.id) {
                let mut names = vec![g.id.as_str()];
                if let Some(args) = input["arguments"].as_array() {
                    for arg in args.iter().take(FIELD_COUNT) {
                        if let Some(p) = g.parameters.iter().find(|p| arg["key"] == p.key) {
                            names.push(&p.key);
                        }
                    }
                }
                context.push(names.join("."));
            }
        }
        format!(
            "invalid call JSON or shape; group_arguments: {}",
            context.join(", ")
        )
    }

    pub(super) fn check(
        &self,
        m: &Definition,
        transport: Transport,
        event: Event,
        inputs: &[GroupInput],
        raw: &serde_json::Value,
    ) -> Result<BTreeMap<String, Vec<String>>> {
        if inputs.len() > GROUPS.len()
            || inputs.iter().map(|g| g.arguments.len()).sum::<usize>() > FIELD_COUNT
        {
            return Err("too many groups or group arguments".into());
        }
        let mut checked = BTreeMap::new();
        for (i, input) in inputs.iter().enumerate() {
            let g = self
                .groups
                .iter()
                .find(|g| g.id == input.group)
                .ok_or("unknown group")?;
            if !m.groups.contains(&g.id) {
                return Err(format!("{}: group not declared", g.id));
            }
            if checked.contains_key(&g.id) {
                return Err(format!("{}: duplicate group", g.id));
            }
            if !raw[i].is_object() || input.arguments.is_empty() {
                return Err(format!(
                    "{}: expected named group with nonempty arguments",
                    g.id
                ));
            }
            let mut entries = BTreeMap::new();
            for (j, arg) in input.arguments.iter().enumerate() {
                let p = g
                    .parameters
                    .iter()
                    .find(|p| p.key == arg.key)
                    .ok_or_else(|| format!("{}: unknown group key", g.id))?;
                let rule = p.rule.as_ref().ok_or("missing group rule")?;
                if entries.insert(p.key.as_str(), &arg.value).is_some() {
                    return Err(format!("{}.{}: duplicate key", g.id, p.key));
                }
                if let Kind::Basic(Field::Unsupported(reason)) = &rule.field {
                    return Err(format!("{}.{}: {reason}", g.id, p.key));
                }
                let item = &raw[i]["arguments"][j];
                if !item.is_object()
                    || (matches!(arg.value, SharedValue::Auto(_)) && !item["value"].is_object())
                    || !rule.accepts(&arg.value, transport, event)
                {
                    return Err(format!(
                        "{}.{}: invalid type, value or context",
                        g.id, p.key
                    ));
                }
            }
            for p in &g.parameters {
                let rule = p.rule.as_ref().ok_or("missing group rule")?;
                match entries.get(p.key.as_str()) {
                    None if rule.required => return Err(format!("{}.{}: required", g.id, p.key)),
                    Some(v) if !rule.dependency.satisfied(v, &entries) => {
                        return Err(format!(
                            "{}.{}: conflicting or missing dependency",
                            g.id, p.key
                        ));
                    }
                    _ => {}
                }
            }
            checked.insert(
                g.id.clone(),
                entries.keys().map(|k| k.to_string()).collect(),
            );
        }
        Ok(checked)
    }
}
