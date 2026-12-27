//! Read-only views of resolved bindings. No command generation or target rewriting.
use super::*;

#[derive(Serialize, PartialEq, Eq)]
#[serde(tag = "status", content = "reason", rename_all = "snake_case")]
enum Support {
    Exact(&'static str),
    Unknown(&'static str),
    Unsupported(&'static str),
}
type Checks = BTreeMap<&'static str, Support>;

fn assess(row: &ResolvedBinding, multiple: bool) -> Checks {
    use Support::*;
    let mut checks = Checks::from([
        ("group", Exact("recognized_copy_and_group")),
        ("transport", Exact("recognized_group_filter")),
        ("port", Exact("verified_single_port")),
        (
            "pending",
            Unsupported("no_deferred_decision_in_static_contract"),
        ),
    ]);
    if row.hostlist {
        checks.insert("hostlist", Unknown("contents_not_observed"));
    }
    if row.other_transport {
        checks.insert("group_scope", Unknown("group_also_filters_other_transport"));
    }
    if row.filter.protocol.is_some() {
        checks.insert("protocol", Unknown("transport_does_not_prove_protocol"));
    }
    if multiple {
        checks.insert("priority", Unsupported("no_priority_field_in_contract"));
        checks.insert("order", Unknown("first_match_and_ties_unverified"));
    }
    if row.selectors.len() > 1 {
        checks.insert("or", Unsupported("no_grouped_alternatives_in_contract"));
    }
    if !row.exclude.empty() {
        checks.insert("exclude", Unsupported("no_binding_exclusion_in_contract"));
    }
    for s in &*row.selectors {
        if s.has_domains() && !s.networks.is_empty() {
            checks.insert("and", Unknown("joint_domain_ip_test_unverified"));
        }
    }
    for s in row.selectors.iter().chain(std::iter::once(&row.exclude)) {
        if !s.exact.is_empty() {
            checks.insert("exact", Unknown("domain_mode_not_observed"));
        }
        if !s.suffix.is_empty() {
            checks.insert("suffix", Unknown("domain_mode_not_observed"));
        }
        for net in s.networks.keys() {
            let field = match (net.start.is_ipv4(), net.prefix) {
                (true, 32) => "ipv4",
                (false, 128) => "ipv6",
                (true, _) => "ipv4_cidr",
                (false, _) => "ipv6_cidr",
            };
            checks.insert(field, Unknown("address_filter_not_observed"));
        }
    }
    checks
}

// Intern entire ordered ORs, preserving both AND pairs and evidence sources.
#[derive(Default, Serialize)]
struct Pool<'a> {
    selectors: Vec<&'a [Selector]>,
    #[serde(skip)]
    ids: BTreeMap<&'a [Selector], usize>,
}
impl<'a> Pool<'a> {
    fn intern(&mut self, value: &'a [Selector]) -> usize {
        *self.ids.entry(value).or_insert_with(|| {
            self.selectors.push(value);
            self.selectors.len() - 1
        })
    }
}

#[derive(Serialize)]
struct GroupFilter<'a> {
    copy_id: &'a CopyId,
    group: NonZeroU16,
    transport: Transport,
    port: NonZeroU16,
    status: &'static str,
}

#[derive(Serialize)]
struct Profile<'a> {
    binding_id: &'a BindingId,
    position: usize,
    priority: u32,
    target: &'a ComponentKey,
    service_name: &'a str,
    strategy: &'a StrategyRef,
    filter: TrafficFilter,
    selectors_ref: usize,
    exclude_ref: Option<usize>,
    warning: Option<&'static str>,
    group_filter: GroupFilter<'a>,
    profile_status: &'static str,
    checks: Checks,
}

impl<'a> Engine {
    fn profile(&'a self, i: usize, pool: &mut Pool<'a>) -> Profile<'a> {
        let r = &self.rows[i];
        let checks = assess(r, self.rows.len() > 1);
        let complete = checks.values().all(|c| matches!(c, Support::Exact(_)));
        Profile {
            binding_id: &r.id,
            position: i + 1,
            priority: r.priority,
            target: &r.target,
            service_name: &r.service_name,
            strategy: &r.strategy,
            filter: r.filter,
            selectors_ref: pool.intern(&r.selectors),
            exclude_ref: (!r.exclude.empty())
                .then(|| pool.intern(std::slice::from_ref(&r.exclude))),
            warning: r.warning,
            group_filter: GroupFilter {
                copy_id: &r.strategy.copy_id,
                group: r.strategy.group,
                transport: r.filter.transport,
                port: r.filter.port,
                status: "exact",
            },
            profile_status: if complete { "exact" } else { "incomplete" },
            checks,
        }
    }

    pub fn project(&'a self) -> impl Serialize + 'a {
        #[derive(Serialize)]
        struct Projection<'a> {
            adapter: &'static str,
            policy: &'static str,
            device: &'static str,
            status: &'static str,
            profiles: Vec<Profile<'a>>,
            #[serde(flatten)]
            pool: Pool<'a>,
        }
        let mut pool = Pool::default();
        let profiles: Vec<_> = (0..self.rows.len())
            .map(|i| self.profile(i, &mut pool))
            .collect();
        let status = if profiles.is_empty() {
            "empty"
        } else if profiles.iter().all(|p| p.profile_status == "exact") {
            "exact"
        } else {
            "incomplete"
        };
        Projection {
            adapter: "zapret2/nfqws2",
            policy: "valid",
            device: "unverified",
            status,
            profiles,
            pool,
        }
    }
}

// Compare sets of normalized clauses independently of provenance or evidence order.
fn coverage(s: &Selector) -> (Vec<&str>, Vec<&str>, Vec<&targets::Network>) {
    (
        s.exact.keys().map(Arc::as_ref).collect(),
        s.suffix.keys().map(Arc::as_ref).collect(),
        s.networks.keys().collect(),
    )
}
fn conditions<'a>(
    a: &'a [Selector],
    b: &'a [Selector],
    field: &'static str,
    fields: &mut Vec<&'static str>,
) {
    if a == b {
        return;
    }
    let left = a.iter().map(coverage).collect::<BTreeSet<_>>();
    let right = b.iter().map(coverage).collect::<BTreeSet<_>>();
    if left != right {
        fields.push(field);
    } else if a.iter().collect::<BTreeSet<_>>() != b.iter().collect::<BTreeSet<_>>() {
        fields.push(if field == "selectors" {
            "selector_sources"
        } else {
            "exclude_sources"
        });
    } else {
        fields.push("selector_order_or_duplicates");
    }
}

#[derive(Serialize)]
struct Change<'a> {
    binding_id: &'a BindingId,
    fields: Vec<&'static str>,
    before: Option<Profile<'a>>,
    after: Option<Profile<'a>>,
}
// Disjoint rules can both be pending. Report their evaluation order separately
// from confirmed overlap, without claiming that a selected action changed.
#[derive(Serialize)]
struct EvaluationOrder<'a> {
    transport: Transport,
    port: NonZeroU16,
    priority: u32,
    before: Vec<&'a BindingId>,
    after: Vec<&'a BindingId>,
}

#[derive(Serialize)]
pub(super) struct Diff<'a> {
    changes: Vec<Change<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    evaluation_order: Vec<EvaluationOrder<'a>>,
    #[serde(flatten)]
    pool: Pool<'a>,
}

fn tied(engine: &Engine, a: usize, b: usize) -> bool {
    let earlier = a.min(b);
    engine.rows[a.max(b)].ties[earlier / 64] & (1 << (earlier % 64)) != 0
}

pub(super) fn diff<'a>(before: &'a Engine, after: &'a Engine) -> Diff<'a> {
    let mut indices = BTreeMap::<_, (Option<usize>, Option<usize>)>::new();
    for (i, r) in before.rows.iter().enumerate() {
        indices.entry(&r.id).or_default().0 = Some(i);
    }
    for (j, r) in after.rows.iter().enumerate() {
        indices.entry(&r.id).or_default().1 = Some(j);
    }
    let mut pool = Pool::default();
    let mut changes = Vec::new();
    let mut peers = BTreeMap::new();
    for (&id, &(i, j)) in &indices {
        let mut fields = Vec::new();
        match (i, j) {
            (Some(i), Some(j)) => {
                let (a, b) = (&before.rows[i], &after.rows[j]);
                let key = |r: &ResolvedBinding| (r.filter.transport, r.filter.port, r.priority);
                if key(a) == key(b) {
                    peers.entry(key(a)).or_insert_with(Vec::new).push((i, j));
                }
                for (changed, field) in [
                    (a.target != b.target, "target"),
                    (a.service_name != b.service_name, "service_name"),
                    (a.filter.transport != b.filter.transport, "transport"),
                    (a.filter.port != b.filter.port, "port"),
                    (a.filter.protocol != b.filter.protocol, "protocol"),
                    (a.priority != b.priority, "priority"),
                    (a.strategy.id != b.strategy.id, "strategy_id"),
                    (!a.same_action(b), "action"),
                    (a.warning != b.warning, "warning"),
                    (
                        assess(a, before.rows.len() > 1) != assess(b, after.rows.len() > 1),
                        "adapter",
                    ),
                ] {
                    if changed {
                        fields.push(field);
                    }
                }
                conditions(&a.selectors, &b.selectors, "selectors", &mut fields);
                conditions(
                    std::slice::from_ref(&a.exclude),
                    std::slice::from_ref(&b.exclude),
                    "exclude",
                    &mut fields,
                );
                // Relative inversions only: insertion alone does not reorder surviving ties.
                if indices.values().any(|&(x, y)| {
                    matches!((x, y), (Some(x), Some(y)) if
                        (x < i) != (y < j) && tied(before,i,x) && tied(after,j,y))
                }) {
                    fields.push("tie_order");
                }
            }
            (None, Some(_)) => fields.push("entered_active"),
            _ => fields.push("left_active"),
        }
        if !fields.is_empty() {
            changes.push(Change {
                binding_id: id,
                fields,
                before: i.map(|i| before.profile(i, &mut pool)),
                after: j.map(|j| after.profile(j, &mut pool)),
            });
        }
    }
    let mut evaluation_order = Vec::new();
    for ((transport, port, priority), mut positions) in peers {
        positions.sort_unstable();
        if positions.is_sorted_by_key(|&(_, j)| j) {
            continue;
        }
        let old = positions.iter().map(|&(i, _)| &before.rows[i].id).collect();
        positions.sort_unstable_by_key(|&(_, j)| j);
        let new = positions.iter().map(|&(_, j)| &after.rows[j].id).collect();
        evaluation_order.push(EvaluationOrder {
            transport,
            port,
            priority,
            before: old,
            after: new,
        });
    }
    Diff {
        changes,
        evaluation_order,
        pool,
    }
}

/// Both catalogs resolve against the same immutable directory observation.
pub fn compare(before: &[u8], after: &[u8], copies: &Path) -> Result<Vec<u8>, String> {
    let registry = snapshot(copies).map_err(|e| format!("registry: {e}"))?;
    let load = |side: &str, data: &[u8]| {
        parse_catalog(data)
            .and_then(|c| c.resolve(&registry))
            .map_err(|e| format!("{side}: {e}"))
    };
    let a = load("before", before)?;
    let b = load("after", after)?;
    report_json(&diff(&a, &b))
}

const MAX_REPORT: usize = 2 * 1024 * 1024;
#[derive(Default)]
struct Buffer(Vec<u8>);
impl std::io::Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_REPORT - self.0.len() {
            return Err(std::io::Error::other("report exceeds 2 MiB"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn report_json(value: &impl Serialize) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut buffer = Buffer::default();
    serde_json::to_writer(&mut buffer, value).map_err(|e| e.to_string())?;
    buffer.write_all(b"\n").map_err(|e| e.to_string())?;
    Ok(buffer.0)
}

#[test]
fn report_boundary_includes_final_newline() {
    assert_eq!(
        report_json(&"x".repeat(MAX_REPORT - 3)).unwrap().len(),
        MAX_REPORT
    );
    assert!(report_json(&"x".repeat(MAX_REPORT - 2)).is_err());
}
