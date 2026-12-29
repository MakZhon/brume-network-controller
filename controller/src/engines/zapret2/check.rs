use super::*;
use serde_json::value::RawValue;

pub const MAX_INPUT: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cutoff {
    mode: String,
    value: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TlsOperation {
    kind: String,
    #[serde(default, deserialize_with = "present_hostname")]
    hostname: Option<String>,
}

// Only an omitted key may produce None. Explicit null must fail.
fn present_hostname<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Value {
    Flag(bool),
    Number(i32),
    Text(String),
    Choices(Vec<String>),
    Cutoff(Cutoff),
    TlsMod(Vec<TlsOperation>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Argument<'a> {
    key: String,
    // Select the decoder only after looking up the field in the catalog.
    #[serde(borrow)]
    value: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Inventory {
    release: Option<String>,
    #[serde(default)]
    complete: bool,
    libraries: Option<Vec<String>>,
    loaded_functions: Option<Vec<String>>,
    resources: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Call<'a> {
    pub(super) schema: u8,
    pub(super) method: String,
    pub(super) transport: Transport,
    pub(super) event: Event,
    #[serde(borrow)]
    pub(super) arguments: Vec<Argument<'a>>,
    #[serde(default)]
    pub(super) group_arguments: Vec<groups::GroupInput>,
    pub(super) inventory: Option<Inventory>,
}

// Internal evidence for a data step. Kept out of the single-call wire format.
pub(super) struct DataScope {
    pub http: bool,
    pub tls: bool,
    pub quic: bool,
}

pub(super) struct Checked<'a> {
    pub data_scope: DataScope,
    pub method: &'a Definition,
    pub report: Report,
    pub inputs: BTreeMap<String, String>,
    pub outputs: BTreeMap<String, String>,
}

pub(super) enum Location {
    Method,
    Context,
    Groups,
    Arguments,
    Argument(usize),
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Compatibility {
    Unknown,
    FixtureMatch,
    Missing(Vec<String>),
}

#[derive(Serialize, Debug)]
pub struct Report {
    pub valid: bool,
    pub checked: Vec<String>,
    pub checked_groups: BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbolic_positions: Option<SymbolicPositions>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub urgent_boundaries: BTreeMap<String, UrgentBoundary>,
    pub declared_groups_only: Vec<String>,
    pub release: Option<String>,
    pub compatibility: Compatibility,
    pub tested: bool,
}

// Editor subset: ASCII DNS host names without a trailing dot or IP literals.
fn hostname(s: &str) -> bool {
    s.len() <= 253
        && s.parse::<std::net::IpAddr>().is_err()
        && s.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

impl Field {
    pub(super) fn accepts(&self, value: &Value) -> bool {
        match (self, value) {
            (Self::Flag, Value::Flag(true | false)) | (Self::Integer, Value::Number(_)) => true,
            (Self::Range { min, max }, Value::Number(n)) => (min..=max).contains(&n),
            (Self::Choice(options), Value::Text(s)) => options.contains(s),
            (Self::Choices(options), Value::Choices(values)) => {
                !values.is_empty()
                    && unique(values, options.len())
                    && values.iter().all(|s| options.contains(s))
            }
            (Self::Hostname, Value::Text(s)) => hostname(s),
            (Self::Cutoff { modes, min, max }, Value::Cutoff(c)) => {
                modes.iter().any(|m| m.mode == c.mode) && (*min..=*max).contains(&c.value)
            }
            (Self::TlsMod(options), Value::TlsMod(ops)) => {
                let mut seen = BTreeSet::new();
                !ops.is_empty()
                    && ops.len() <= options.len()
                    && ops.iter().all(|op| {
                        seen.insert(op.kind.as_str())
                            && options.iter().any(|option| {
                                option.kind == op.kind
                                    && option.requires_hostname == op.hostname.is_some()
                                    && op.hostname.as_deref().is_none_or(hostname)
                            })
                    })
                    && !(seen.contains("rndsni") && seen.contains("sni"))
            }
            // An output name is defined by this call. Only inputs are looked up below.
            (Self::Resource | Self::OutputResource, Value::Text(s)) => id(s),
            (Self::Bytes(n), Value::Text(s)) => s.len() == *n && text(s),
            _ => false,
        }
    }
}

impl Inventory {
    pub(super) fn compare(
        &self,
        method: &Definition,
        resources: BTreeSet<String>,
    ) -> Result<Compatibility> {
        if self.release.as_deref().is_some_and(|s| !id(s))
            || self.libraries.as_ref().is_some_and(|v| !identifiers(v, 64))
            || self
                .loaded_functions
                .as_ref()
                .is_some_and(|v| !identifiers(v, 128))
            || self
                .resources
                .as_ref()
                .is_some_and(|v| !identifiers(v, 128))
        {
            return Err("invalid inventory".into());
        }
        let (true, Some(_), Some(libraries), Some(functions), Some(available)) = (
            self.complete,
            &self.release,
            &self.libraries,
            &self.loaded_functions,
            &self.resources,
        ) else {
            return Ok(Compatibility::Unknown);
        };
        let mut missing = Vec::new();
        for name in &method.libraries {
            if !libraries.contains(name) {
                missing.push(format!("library:{name}"));
            }
        }
        if !functions.contains(&method.function) {
            missing.push(format!("function:{}", method.function));
        }
        for name in resources {
            if !available.contains(&name) {
                missing.push(format!("resource:{name}"));
            }
        }
        Ok(if missing.is_empty() {
            Compatibility::FixtureMatch
        } else {
            Compatibility::Missing(missing)
        })
    }
}

impl Catalog {
    /// Invalid calls stop here. Only structurally valid calls reach inventory comparison.
    pub fn check(&self, bytes: &[u8]) -> Result<Report> {
        if bytes.len() > MAX_INPUT {
            return Err("call too large".into());
        }
        // Serde also accepts structs encoded as positional arrays. Require named
        // objects at every record boundary, then decode the original bytes so
        // duplicate fields remain visible to the derived visitors.
        let shape: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| "invalid JSON")?;
        if !shape.is_object()
            || !shape["transport"].is_string()
            || !shape["event"].is_string()
            || shape["arguments"]
                .as_array()
                .is_none_or(|a| a.len() > 32 || a.iter().any(|v| !v.is_object()))
            || !(shape["inventory"].is_null() || shape["inventory"].is_object())
        {
            return Err("invalid call shape or too many arguments".into());
        }
        let call: Call = serde_json::from_slice(bytes).map_err(|_| {
            // A valid urp must not mask a group or inventory error. Only
            // inspect the original argument records on the error path so
            // escaped duplicate keys remain visible to the typed decoder.
            #[derive(Deserialize)]
            struct Records<'a> {
                #[serde(borrow)]
                arguments: Vec<&'a RawValue>,
            }
            if let Ok(records) = serde_json::from_slice::<Records<'_>>(bytes) {
                for (i, record) in records.arguments.iter().enumerate() {
                    if shape["arguments"][i]["key"] == "urp"
                        && serde_json::from_str::<Argument<'_>>(record.get()).is_err()
                    {
                        return "urp: invalid argument record".into();
                    }
                }
            }
            self.group_catalog.shape_error(&shape)
        })?;
        Ok(self
            .validate_call(call, &shape, &mut Location::Method)?
            .report)
    }

    pub(super) fn validate_call(
        &self,
        call: Call<'_>,
        shape: &serde_json::Value,
        location: &mut Location,
    ) -> Result<Checked<'_>> {
        if call.schema != SCHEMA {
            return Err("unsupported schema".into());
        }
        let m = &self.method(&call.method)?.definition;
        *location = Location::Context;
        if !m.transports.contains(&call.transport)
            || (!m.events.is_empty() && !m.events.contains(&call.event))
            || matches!(
                (call.transport, call.event),
                (Transport::Tcp, Event::Dht)
                    | (
                        Transport::Udp,
                        Event::Syn | Event::SynAck | Event::HttpRequest
                    )
            )
        {
            if call.arguments.iter().any(|a| a.key == "urp") {
                return Err("urp: incompatible transport or event".into());
            }
            return Err("incompatible transport or event".into());
        }
        *location = Location::Groups;
        let checked_groups = self.group_catalog.check(
            m,
            call.transport,
            call.event,
            &call.group_arguments,
            &shape["group_arguments"],
        )?;
        let payload = call
            .group_arguments
            .iter()
            .find_map(groups::GroupInput::payload);
        let mut symbolic = SymbolicPositions::new(call.event, payload);
        let mut urgent_boundaries = BTreeMap::new();
        let mut checked = BTreeSet::new();
        let mut numbers = BTreeMap::new();
        let mut inputs = BTreeMap::new();
        let mut outputs = BTreeMap::new();
        for (index, arg) in call.arguments.iter().enumerate() {
            *location = Location::Argument(index);
            let p = m
                .parameters
                .iter()
                .find(|p| p.key == arg.key)
                .ok_or("unknown parameter or unsupported group")?;
            if !checked.insert(p.key.clone()) {
                return Err(format!("duplicate argument: {}", p.key));
            }
            if let Field::Unsupported(reason) = &p.field {
                return Err(format!("{}: {reason}", p.key));
            }
            if let Field::UrgentPointer(spec) = &p.field {
                if let Some(boundary) = symbolic.check_urgent(
                    &self.position_catalog,
                    call.transport,
                    &p.key,
                    spec,
                    arg.value,
                )? {
                    urgent_boundaries.insert(p.key.clone(), boundary);
                }
                continue;
            }
            if matches!(p.field, Field::Position | Field::Positions { .. }) {
                symbolic.check_field(&self.position_catalog, call.transport, p, arg.value)?;
                continue;
            }
            let value: Value = serde_json::from_str(arg.value.get())
                .map_err(|_| format!("invalid type or value: {}", p.key))?;
            let raw = &shape["arguments"][index]["value"];
            match &value {
                Value::Cutoff(_) if !raw.is_object() => return Err("expected cutoff object".into()),
                Value::TlsMod(_)
                    if raw
                        .as_array()
                        .is_none_or(|a| a.iter().any(|v| !v.is_object())) =>
                {
                    return Err("expected TLS operation objects".into());
                }
                _ => {}
            }
            if !p.field.accepts(&value) {
                return Err(format!("invalid type or value: {}", p.key));
            }
            match (&p.field, value) {
                (Field::Resource, Value::Text(name)) => {
                    inputs.insert(p.key.clone(), name);
                }
                (Field::OutputResource, Value::Text(name)) => {
                    outputs.insert(p.key.clone(), name);
                }
                (_, Value::Number(n)) => {
                    numbers.insert(&p.key, n);
                }
                _ => {}
            }
        }
        *location = Location::Arguments;
        for p in &m.parameters {
            if p.required && !checked.contains(&p.key) {
                return Err(format!("required: {}", p.key));
            }
        }
        for pair in &m.ordered {
            if let (Some(lo), Some(hi)) = (numbers.get(&pair.lower), numbers.get(&pair.upper))
                && lo > hi
            {
                return Err(format!("{} exceeds {}", pair.lower, pair.upper));
            }
        }
        let compatibility = match &call.inventory {
            Some(i) => i.compare(m, inputs.values().cloned().collect())?,
            None => Compatibility::Unknown,
        };
        // finish() omits the symbolic report for a numeric-only step.
        // Preserve the payload restrictions even in that case.
        let data_scope = DataScope {
            http: symbolic.permits(Event::HttpRequest),
            tls: symbolic.permits(Event::ClientHello),
            quic: payload.is_none_or(|v| v.iter().any(|p| p == "quic_initial")),
        };
        Ok(Checked {
            data_scope,
            method: m,
            inputs,
            outputs,
            report: Report {
                valid: true,
                checked: checked.into_iter().collect(),
                declared_groups_only: m
                    .groups
                    .iter()
                    .filter(|g| !checked_groups.contains_key(*g))
                    .cloned()
                    .collect(),
                checked_groups,
                symbolic_positions: symbolic.finish(),
                urgent_boundaries,
                release: call.inventory.and_then(|i| i.release),
                compatibility,
                tested: false,
            },
        })
    }
}
