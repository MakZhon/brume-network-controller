//! Ordered, offline validation. The only filesystem reader is policy::preview
//! when the caller explicitly supplies a local policy and its M3A directory.
use super::{Catalog, Compatibility, Event, SCHEMA, Transport, check};
use crate::{policy, strategies::valid_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};
use std::{collections::BTreeMap, num::NonZeroU32, path::Path};

#[cfg(test)]
mod tests;

pub const MAX_REQUEST: usize = 256 * 1024;
pub const MAX_REPORT: usize = 512 * 1024;
type Result<T> = std::result::Result<T, Diagnostic>;

#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    step_number: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    step_id: Option<StepId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    related_step_id: Option<StepId>,
}

impl Diagnostic {
    pub fn new(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: path.into(),
            step_number: None,
            step_id: None,
            related_step_id: None,
        }
    }

    fn related(mut self, id: &StepId) -> Self {
        self.related_step_id = Some(id.clone());
        self
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Ord, PartialOrd, Eq, PartialEq)]
struct StepId(Box<str>);

struct At {
    index: usize,
    id: Option<StepId>,
}

impl At {
    fn error(&self, code: &'static str, message: impl Into<String>, field: &str) -> Diagnostic {
        let mut path = format!("strategy.steps[{}]", self.index);
        if !field.is_empty() {
            path.push('.');
            path.push_str(field);
        }
        let mut error = Diagnostic::new(code, message, path);
        error.step_number = Some(self.index + 1);
        error.step_id = self.id.clone();
        error
    }
}

// Keep original records for byte accounting and typed duplicate detection.
// Optional RawValue captures even explicit null, which must fail decoding.
fn present<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<&'de RawValue>, D::Error> {
    <&RawValue>::deserialize(d).map(Some)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Request<'a> {
    schema: u8,
    #[serde(borrow)]
    strategy: Snapshot<'a>,
    #[serde(
        borrow,
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    inventory: Option<&'a RawValue>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot<'a> {
    id: policy::StrategyId,
    revision: NonZeroU32,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    transport: Transport,
    event: Event,
    #[serde(borrow)]
    steps: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step<'a> {
    id: StepId,
    method: String,
    #[serde(borrow)]
    arguments: Vec<check::Argument<'a>>,
    #[serde(default, borrow, deserialize_with = "present")]
    group_arguments: Option<&'a RawValue>,
    #[serde(default, borrow)]
    inputs: Vec<&'a RawValue>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    External,
    Step,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Input {
    key: String,
    source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    step_id: Option<StepId>,
}

#[derive(Serialize)]
struct ResolvedInput {
    #[serde(flatten)]
    link: Input,
    name: String,
}

#[derive(Serialize)]
struct StepReport {
    #[serde(skip)]
    data_scope: check::DataScope,
    id: StepId,
    number: usize,
    method: String,
    inputs: Vec<ResolvedInput>,
    outputs: BTreeMap<String, String>,
    warnings: Vec<&'static str>,
    checked: Vec<String>,
    checked_groups: BTreeMap<String, Vec<String>>,
    declared_groups_only: Vec<String>,
    symbolic_positions: Option<super::SymbolicPositions>,
    urgent_boundaries: BTreeMap<String, super::UrgentBoundary>,
}

#[derive(Serialize)]
pub struct Report {
    valid: bool,
    strategy_id: policy::StrategyId,
    revision: NonZeroU32,
    transport: Transport,
    event: Event,
    steps: Vec<StepReport>,
    compatibility: Compatibility,
    missing_steps: BTreeMap<String, Vec<StepId>>,
    tested: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    binding: Option<Binding>,
}

#[derive(Serialize)]
struct Binding {
    id: policy::BindingId,
    #[serde(flatten)]
    target: policy::ComponentKey,
    status: &'static str,
    reason: &'static str,
}

impl Report {
    // Steps can target different messages. Only rule out the entire
    // strategy when no step can handle this explicit protocol.
    fn allows_data(&self, protocol: policy::Protocol) -> bool {
        self.steps.iter().any(|step| match protocol {
            policy::Protocol::Http => step.data_scope.http,
            policy::Protocol::Tls => step.data_scope.tls,
            policy::Protocol::Quic => step.data_scope.quic,
        })
    }

    pub fn assess(self, copies: &Path, catalog: &[u8], id: &str) -> Result<Self> {
        let inactive = || {
            Diagnostic::new(
                "binding_not_active",
                "Правило отсутствует в активном плане",
                "binding_id",
            )
        };
        let rows = policy::preview(catalog, copies).map_err(|_| {
            Diagnostic::new(
                "invalid_policy",
                "Проверьте каталог правил и копии M3A",
                "catalog",
            )
        })?;
        let id = policy::BindingId::try_from(id.to_owned()).map_err(|_| inactive())?;
        let row = rows.into_iter().find(|r| r.id == id).ok_or_else(inactive)?;
        Ok(self.assess_rule(id, row.target, row.filter))
    }

    pub(crate) fn assess_rule(
        mut self,
        id: policy::BindingId,
        target: policy::ComponentKey,
        filter: policy::TrafficFilter,
    ) -> Self {
        use policy::Protocol::{Http, Quic, Tls};
        let transport = match self.transport {
            Transport::Tcp => policy::Transport::Tcp,
            Transport::Udp => policy::Transport::Udp,
        };
        let (status, reason) = if transport != filter.transport {
            ("incompatible", "transport_mismatch")
        } else {
            match (self.event, filter.protocol) {
                (Event::ClientHello, Some(Tls)) | (Event::HttpRequest, Some(Http)) => {
                    ("compatible", "protocol_match")
                }
                (Event::ClientHello, Some(Http))
                | (Event::HttpRequest, Some(Tls))
                | (Event::Dht, Some(Quic)) => ("incompatible", "protocol_mismatch"),
                (Event::Data, Some(p)) if !self.allows_data(p) => {
                    ("incompatible", "no_applicable_step")
                }
                (_, None) => ("needs_review", "protocol_unspecified"),
                _ => ("needs_review", "event_uncertain"),
            }
        };
        self.binding = Some(Binding {
            id,
            target,
            status,
            reason,
        });
        self
    }

    pub fn json_line(&self) -> Result<Vec<u8>> {
        encode(self, MAX_REPORT)
    }
}

fn encode(report: &Report, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; limit];
    let mut remaining = &mut bytes[..limit.saturating_sub(1)];
    serde_json::to_writer(&mut remaining, report)
        .map_err(|_| Diagnostic::new("report_limit", "Превышен лимит отчёта", "report"))?;
    let len = limit - 1 - remaining.len();
    bytes.truncate(len);
    bytes.push(b'\n');
    Ok(bytes)
}

fn parse(bytes: &[u8]) -> Result<Request<'_>> {
    if bytes.len() > MAX_REQUEST {
        return Err(Diagnostic::new(
            "request_limit",
            "Запрос больше 256 КиБ",
            "$",
        ));
    }
    let invalid = || {
        Diagnostic::new(
            "invalid_request",
            "Проверьте JSON, обязательные поля и типы запроса",
            "$",
        )
    };
    let shape: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let s = &shape["strategy"];
    if !shape.is_object() || !s.is_object() || shape["schema"] != SCHEMA {
        return Err(invalid());
    }
    for (key, ok) in [
        ("id", s["id"].as_str().is_some_and(valid_id)),
        (
            "revision",
            s["revision"]
                .as_u64()
                .is_some_and(|n| (1..=u32::MAX as u64).contains(&n)),
        ),
        (
            "name",
            s["name"]
                .as_str()
                .is_some_and(|v| v.len() <= 128 && super::text(v)),
        ),
        (
            "description",
            s.get("description").is_none_or(|v| {
                v.as_str()
                    .is_some_and(|t| t.len() <= 1024 && !t.chars().any(char::is_control))
            }),
        ),
        ("transport", s["transport"].is_string()),
        ("event", s["event"].is_string()),
        (
            "steps",
            s["steps"]
                .as_array()
                .is_some_and(|v| (1..=32).contains(&v.len())),
        ),
    ] {
        if !ok {
            return Err(Diagnostic::new(
                "invalid_strategy",
                "Проверьте формат и ограничения поля стратегии",
                format!("strategy.{key}"),
            ));
        }
    }
    serde_json::from_slice(bytes).map_err(|_| invalid())
}

fn inventory(raw: &RawValue) -> Result<check::Inventory> {
    let invalid = || {
        Diagnostic::new(
            "invalid_inventory",
            "Проверьте поля и списки описи",
            "inventory",
        )
    };
    let shape: Value = serde_json::from_str(raw.get()).map_err(|_| invalid())?;
    if !shape
        .as_object()
        .is_some_and(|m| m.values().all(|v| !v.is_null()))
    {
        return Err(invalid());
    }
    serde_json::from_str(raw.get()).map_err(|_| invalid())
}

#[derive(Default)]
struct Chain {
    indices: BTreeMap<StepId, usize>,
    outputs: BTreeMap<String, StepId>,
    external: BTreeMap<String, StepId>,
    missing: BTreeMap<String, Vec<StepId>>,
    steps: Vec<StepReport>,
}

impl Chain {
    fn index<'a>(&mut self, steps: &[&'a RawValue]) -> Result<Vec<(At, Step<'a>, Value)>> {
        let mut calls = Vec::new();
        for (index, raw) in steps.iter().enumerate() {
            let shape: Value = serde_json::from_str(raw.get()).map_err(|_| {
                Diagnostic::new("invalid_step", "Неверный JSON шага", "strategy.steps")
            })?;
            let at = At {
                index,
                id: shape["id"]
                    .as_str()
                    .filter(|id| valid_id(id))
                    .map(|v| StepId(v.into())),
            };
            if raw.get().len() > check::MAX_INPUT {
                return Err(at.error("step_limit", "Шаг больше 16 КиБ", ""));
            }
            let id = at
                .id
                .as_ref()
                .ok_or_else(|| at.error("invalid_step", "Укажите корректный ID шага", "id"))?;
            if self.indices.insert(id.clone(), index).is_some() {
                return Err(at
                    .error("duplicate_step", "ID шага уже занят", "id")
                    .related(id));
            }
            if !shape["arguments"]
                .as_array()
                .is_some_and(|args| args.len() <= 32 && args.iter().all(Value::is_object))
            {
                return Err(at.error(
                    "invalid_arguments",
                    "Нужен массив до 32 именованных аргументов",
                    "arguments",
                ));
            }
            if shape
                .get("inputs")
                .is_some_and(|v| v.as_array().is_none_or(|a| a.len() > 32))
            {
                return Err(at.error("invalid_input", "Нужен массив до 32 ссылок", "inputs"));
            }
            let step: Step = serde_json::from_str(raw.get())
                .map_err(|_| at.error("invalid_step", "Проверьте поля шага и аргументов", ""))?;
            calls.push((at, step, shape));
        }
        Ok(calls)
    }
}

impl Catalog {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    pub(crate) fn checked_snapshot(&self, bytes: &[u8]) -> Result<(Value, Report)> {
        let report = self.check_strategy(bytes)?;
        report.json_line()?;
        let snapshot = serde_json::to_value(parse(bytes)?.strategy)
            .map_err(|_| Diagnostic::new("invalid_request", "Ошибка снимка", "strategy"))?;
        Ok((snapshot, report))
    }

    pub fn check_strategy(&self, bytes: &[u8]) -> Result<Report> {
        let request = parse(bytes)?;
        let inventory = request.inventory.map(inventory).transpose()?;
        let s = request.strategy;
        let mut chain = Chain::default();
        let mut compatibility = Compatibility::Unknown;
        for (at, step, shape) in chain.index(&s.steps)? {
            let group_error = || {
                at.error(
                    "invalid_groups",
                    "Проверьте группы, значения и зависимости",
                    "group_arguments",
                )
            };
            let groups = step
                .group_arguments
                .map(|v| serde_json::from_str(v.get()))
                .transpose()
                .map_err(|_| group_error())?
                .unwrap_or_default();
            let call = check::Call {
                schema: SCHEMA,
                method: step.method.clone(),
                transport: s.transport,
                event: s.event,
                arguments: step.arguments,
                group_arguments: groups,
                inventory: None,
            };
            use check::Location;
            let mut location = Location::Method;
            let checked = self
                .validate_call(call, &shape, &mut location)
                .map_err(|_| match location {
                    Location::Method => {
                        at.error("unknown_method", "Метод отсутствует в каталоге", "method")
                    }
                    Location::Context => at.error(
                        "invalid_context",
                        "Метод несовместим с транспортом или событием",
                        "method",
                    ),
                    Location::Groups => group_error(),
                    Location::Argument(i) => at.error(
                        "invalid_argument",
                        "Проверьте ключ, значение, повторы и контекст аргумента",
                        &format!("arguments[{i}]"),
                    ),
                    Location::Arguments => at.error(
                        "invalid_arguments",
                        "Проверьте обязательные параметры и порядок границ",
                        "arguments",
                    ),
                })?;
            let inputs =
                chain.resolve(&at, &step.id, step.inputs, checked.inputs, &checked.outputs)?;
            if let Some(inv) = &inventory {
                let external = inputs
                    .iter()
                    .filter(|i| matches!(i.link.source, Source::External))
                    .map(|i| i.name.clone())
                    .collect();
                match inv.compare(checked.method, external).map_err(|_| {
                    Diagnostic::new(
                        "invalid_inventory",
                        "Проверьте имена, повторы и лимиты описи",
                        "inventory",
                    )
                })? {
                    Compatibility::Missing(names) => {
                        for name in names {
                            chain.missing.entry(name).or_default().push(step.id.clone());
                        }
                    }
                    status => compatibility = status,
                }
            }
            let mut warnings = vec!["execution_unverified"];
            if s.event == Event::Data {
                warnings.push("message_unknown");
            }
            if !checked.outputs.is_empty() || inputs.iter().any(|i| i.link.step_id.is_some()) {
                warnings.push("result_not_guaranteed");
            }
            let r = checked.report;
            chain.steps.push(StepReport {
                data_scope: checked.data_scope,
                id: step.id,
                number: at.index + 1,
                method: step.method,
                inputs,
                outputs: checked.outputs,
                warnings,
                checked: r.checked,
                checked_groups: r.checked_groups,
                declared_groups_only: r.declared_groups_only,
                symbolic_positions: r.symbolic_positions,
                urgent_boundaries: r.urgent_boundaries,
            });
        }
        if !chain.missing.is_empty() {
            compatibility = Compatibility::Missing(chain.missing.keys().cloned().collect());
        }
        Ok(Report {
            valid: true,
            strategy_id: s.id,
            revision: s.revision,
            transport: s.transport,
            event: s.event,
            steps: chain.steps,
            compatibility,
            missing_steps: chain.missing,
            tested: false,
            binding: None,
        })
    }
}

impl Chain {
    fn resolve(
        &mut self,
        at: &At,
        id: &StepId,
        links: Vec<&RawValue>,
        mut required: BTreeMap<String, String>,
        outputs: &BTreeMap<String, String>,
    ) -> Result<Vec<ResolvedInput>> {
        let mut resolved = Vec::new();
        for (i, raw) in links.into_iter().enumerate() {
            let path = format!("inputs[{i}]");
            let invalid = || {
                at.error(
                    "invalid_input",
                    "Укажите источник и ID только для ссылки на шаг",
                    &path,
                )
            };
            let link: Input = serde_json::from_str(raw.get()).map_err(|_| invalid())?;
            let shape: Value = serde_json::from_str(raw.get()).map_err(|_| invalid())?;
            if !shape["source"].is_string() || shape.get("step_id").is_some_and(Value::is_null) {
                return Err(invalid());
            }
            let name = required.remove(&link.key).ok_or_else(|| {
                at.error(
                    "unexpected_input",
                    "Лишняя или повторная ссылка на вход",
                    &format!("{path}.key"),
                )
            })?;
            match (&link.source, &link.step_id) {
                (Source::External, None) => {
                    if let Some(owner) = self.outputs.get(&name) {
                        return Err(at
                            .error(
                                "ambiguous_resource",
                                "Внешнее имя занято результатом шага",
                                &path,
                            )
                            .related(owner));
                    }
                    self.external.insert(name.clone(), id.clone());
                }
                (Source::Step, Some(owner)) if valid_id(&owner.0) => {
                    let error = |code, message: String| {
                        at.error(code, message, &format!("{path}.step_id"))
                            .related(owner)
                    };
                    let Some(&producer) = self.indices.get(owner) else {
                        return Err(error(
                            "unknown_step",
                            "Восстановите шаг подготовки или исправьте ссылку".into(),
                        ));
                    };
                    if producer == at.index {
                        return Err(error(
                            "self_reference",
                            "Шаг не может читать собственный результат".into(),
                        ));
                    }
                    if producer > at.index {
                        return Err(error(
                            "forward_reference",
                            format!(
                                "Шаг {} использует результат шага {}. Переместите шаг подготовки выше.",
                                at.index + 1,
                                producer + 1
                            ),
                        ));
                    }
                    if self.outputs.get(&name) != Some(owner) {
                        return Err(if self.steps[producer].outputs.is_empty() {
                            error("no_output", "У выбранного шага нет результата".into())
                        } else {
                            error(
                                "output_mismatch",
                                "Имя входа не совпадает с результатом выбранного шага".into(),
                            )
                        });
                    }
                }
                _ => return Err(invalid()),
            }
            resolved.push(ResolvedInput { link, name });
        }
        if !required.is_empty() {
            return Err(at.error(
                "missing_input",
                "Для каждого входного ресурса укажите источник",
                "inputs",
            ));
        }
        for name in outputs.values() {
            if let Some(other) = self.external.get(name) {
                return Err(at
                    .error(
                        "ambiguous_resource",
                        "Имя результата уже используется внешним ресурсом",
                        "arguments",
                    )
                    .related(other));
            }
            if let Some(other) = self.outputs.insert(name.clone(), id.clone()) {
                return Err(at
                    .error(
                        "duplicate_output",
                        "Выберите уникальное имя результата",
                        "arguments",
                    )
                    .related(&other));
            }
        }
        Ok(resolved)
    }
}
