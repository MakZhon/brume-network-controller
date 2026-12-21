//! A single, immutable import. Neither site observations nor owner labels are evidence here.
use super::{CopyInfo, bounded};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io,
};

const LIMIT: u64 = 512 * 1024;
const MAX_ATTEMPTS: usize = 1000;

// JSON v1 requires named objects and string enum tags. Derived Serde
// implementations also accept positional arrays and {"pass": null}.
// Constrain the wire types before decoding, retaining duplicate-field checks.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(Visitor(std::marker::PhantomData))
    }
}

fn object<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(d: D) -> Result<T, D::Error> {
    Object::deserialize(d).map(|Object(value)| value)
}

fn objects<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    Ok(Vec::<Object<T>>::deserialize(d)?
        .into_iter()
        .map(|o| o.0)
        .collect())
}

fn tag<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(d: D) -> Result<T, D::Error> {
    use serde::de::IntoDeserializer;
    T::deserialize(String::deserialize(d)?.into_deserializer())
}

fn observed_protocol<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Protocol>, D::Error> {
    use serde::de::IntoDeserializer;
    Option::<String>::deserialize(d)?
        .map(|s| Protocol::deserialize(s.into_deserializer()))
        .transpose()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    version: u8,
    #[serde(deserialize_with = "tag")]
    dataset: Dataset,
    #[serde(deserialize_with = "objects")]
    series: Vec<Series>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Dataset {
    Demo,
    Owner,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Series {
    series_id: String,
    args_sha256: String,
    engine: String,
    engine_version: String,
    dependencies_sha256: String,
    #[serde(deserialize_with = "tag")]
    source: Source,
    #[serde(deserialize_with = "tag")]
    path: Path,
    #[serde(deserialize_with = "tag")]
    binding: Binding,
    #[serde(deserialize_with = "object")]
    context: Context,
    #[serde(deserialize_with = "objects")]
    attempts: Vec<Attempt>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Context {
    campaign: String,
    environment: String,
    target: String,
    probe: String,
    #[serde(deserialize_with = "tag")]
    protocol: Protocol,
    control_set: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum Protocol {
    H3,
    H2,
    #[serde(rename = "http1.1")]
    Http11,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum Source {
    Client,
    Router,
    Wsl,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum Path {
    Forward,
    Output,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Binding {
    OwnerConfirmed,
    Unknown,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Control {
    Ok,
    Failed,
    Unknown,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Pass,
    Fail,
    Skipped,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    Ok,
    Timeout,
    Reset,
    Tls,
    HttpStatus,
    InvalidBody,
    Interrupted,
    NotStarted,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    attempt_id: String,
    at_ms: u64,
    #[serde(deserialize_with = "tag")]
    control: Control,
    #[serde(deserialize_with = "tag")]
    result: Outcome,
    // Explicit null is meaningful; a missing field is a malformed import.
    #[serde(deserialize_with = "observed_protocol")]
    observed: Option<Protocol>,
    #[serde(deserialize_with = "Option::deserialize")]
    headers_ms: Option<u32>,
    #[serde(deserialize_with = "tag")]
    reason: Reason,
}

fn identifier(s: &str) -> bool {
    (1..=80).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl Attempt {
    fn valid(&self) -> bool {
        identifier(&self.attempt_id)
            && self.at_ms <= 8_640_000_000_000_000
            && self
                .headers_ms
                .is_none_or(|ms| ms <= 3_600_000 && self.observed.is_some())
            && match self.result {
                Outcome::Pass => matches!(self.reason, Reason::Ok) && self.headers_ms.is_some(),
                Outcome::Fail => !matches!(self.reason, Reason::Ok | Reason::NotStarted),
                Outcome::Skipped => {
                    matches!(self.reason, Reason::NotStarted) && self.observed.is_none()
                }
            }
    }

    fn exclusion(&self, series: &Series, known: bool) -> Option<&'static str> {
        if !known {
            Some("unknown_revision")
        } else if series.binding == Binding::Unknown {
            Some("unconfirmed")
        } else if (series.source == Source::Client) != (series.path == Path::Forward) {
            Some("wrong_path")
        } else if matches!(self.control, Control::Failed) {
            Some("control_failed")
        } else if matches!(self.control, Control::Unknown) {
            Some("control_unknown")
        } else if matches!(self.result, Outcome::Skipped) {
            Some("skipped")
        } else if self
            .observed
            .as_ref()
            .is_some_and(|p| *p != series.context.protocol)
        {
            Some("protocol_mismatch")
        } else {
            None
        }
    }
}

impl Import {
    fn valid(&self) -> bool {
        if self.version != 1
            || self.series.iter().map(|s| s.attempts.len()).sum::<usize>() > MAX_ATTEMPTS
        {
            return false;
        }
        let mut series_ids = HashSet::new();
        let mut attempt_ids = HashSet::new();
        self.series.iter().all(|s| {
            let c = &s.context;
            s.engine == "nfqws2"
                && hash(&s.args_sha256)
                && hash(&s.dependencies_sha256)
                && [
                    &s.series_id,
                    &s.engine_version,
                    &c.campaign,
                    &c.environment,
                    &c.target,
                    &c.probe,
                    &c.control_set,
                ]
                .into_iter()
                .all(|name| identifier(name))
                && series_ids.insert(&s.series_id)
                && s.attempts
                    .iter()
                    .all(|a| a.valid() && attempt_ids.insert(&a.attempt_id))
        })
    }
}

#[derive(Default, Serialize)]
pub(crate) struct Trials {
    invalid: bool,
    dataset: Option<Dataset>,
    unmatched_attempts: usize,
    conditions: Vec<Condition>,
}

// Dataset is constant for the entire file. Everything else in the comparison
// key lives here, including the complete context, never a display name.
#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    engine: String,
    engine_version: String,
    dependencies_sha256: String,
    series_source: Source,
    path: Path,
    context: Context,
}

#[derive(Serialize)]
struct Condition {
    key: Key,
    revisions: Vec<Revision>,
}

#[derive(Serialize)]
struct Revision {
    args_sha256: String,
    totals: Totals,
    series: Vec<Rows>,
}

#[derive(Serialize)]
struct Rows {
    series_id: String,
    binding: Binding,
    attempts: Vec<Scored>,
}

#[derive(Serialize)]
struct Scored {
    #[serde(flatten)]
    attempt: Attempt,
    exclusion: Option<&'static str>,
}

#[derive(Default, Serialize)]
struct Totals {
    total: usize,
    successes: usize,
    failures: usize,
    excluded: usize,
    success_percent: Option<f64>,
    median_headers_ms: Option<f64>,
    last_success_ms: Option<u64>,
}

impl Totals {
    fn calculate(series: &[Rows]) -> Self {
        let mut totals = Self::default();
        let mut times = Vec::new();
        for row in series.iter().flat_map(|s| &s.attempts) {
            totals.total += 1;
            let a = &row.attempt;
            if row.exclusion.is_some() {
                totals.excluded += 1;
            } else if matches!(a.result, Outcome::Pass) {
                times.push(a.headers_ms.expect("validated success"));
                totals.last_success_ms = totals.last_success_ms.max(Some(a.at_ms));
            } else {
                totals.failures += 1;
            }
        }
        let n = times.len();
        totals.successes = n;
        let counted = n + totals.failures;
        debug_assert_eq!(totals.total, counted + totals.excluded);
        if counted != 0 {
            totals.success_percent = Some(100.0 * n as f64 / counted as f64);
        }
        if n != 0 {
            times.sort_unstable();
            totals.median_headers_ms = Some(f64::from(times[(n - 1) / 2] + times[n / 2]) / 2.0);
        }
        totals
    }
}

impl Trials {
    pub(super) fn load(dir: &File, copies: &[CopyInfo]) -> Self {
        let invalid = Self {
            invalid: true,
            ..Self::default()
        };
        let bytes = match bounded(dir, "trials.json", LIMIT) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Self::default(),
            Err(_) => return invalid,
        };
        let Ok(Object(input)) = serde_json::from_slice::<Object<Import>>(&bytes) else {
            return invalid;
        };
        if !input.valid() {
            return invalid;
        }
        let mut groups: BTreeMap<Key, BTreeMap<String, Vec<Rows>>> = BTreeMap::new();
        let mut unmatched_attempts = 0;
        for mut s in input.series {
            let known = copies.iter().any(|c| c.sha256 == s.args_sha256);
            if !known {
                unmatched_attempts += s.attempts.len();
            }
            let attempts = std::mem::take(&mut s.attempts)
                .into_iter()
                .map(|attempt| Scored {
                    exclusion: attempt.exclusion(&s, known),
                    attempt,
                })
                .collect();
            let key = Key {
                engine: s.engine,
                engine_version: s.engine_version,
                dependencies_sha256: s.dependencies_sha256,
                series_source: s.source,
                path: s.path,
                context: s.context,
            };
            groups
                .entry(key)
                .or_default()
                .entry(s.args_sha256)
                .or_default()
                .push(Rows {
                    series_id: s.series_id,
                    binding: s.binding,
                    attempts,
                });
        }
        let conditions = groups
            .into_iter()
            .map(|(key, group)| Condition {
                key,
                revisions: group
                    .into_iter()
                    .map(|(args_sha256, series)| Revision {
                        args_sha256,
                        totals: Totals::calculate(&series),
                        series,
                    })
                    .collect(),
            })
            .collect();
        Self {
            invalid: false,
            dataset: Some(input.dataset),
            unmatched_attempts,
            conditions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strategies::Registry;
    use serde_json::{Value, json};
    use std::{fs, os::unix::fs::symlink, path::PathBuf};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("bnc-trials-{name}-{}", std::process::id()));
            fs::create_dir(&root).unwrap();
            let dir = root.join("strategies");
            fs::create_dir(&dir).unwrap();
            for file in ["demo-v1.args", "demo-v2.args", "labels.json"] {
                fs::copy(format!("../docs/examples/m3a/{file}"), dir.join(file)).unwrap();
            }
            fs::copy("../docs/examples/m3b/trials.json", dir.join("trials.json")).unwrap();
            Self(root)
        }

        fn file(&self) -> PathBuf {
            self.0.join("strategies/trials.json")
        }

        fn replace(&self, data: &Value) -> Registry {
            fs::write(self.file(), serde_json::to_vec(data).unwrap()).unwrap();
            Registry::from_local(&self.0)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn example_keeps_protocols_paths_and_exclusions_separate() {
        let fixture = Fixture::new("example");
        let registry = Registry::from_local(&fixture.0);
        let report = &registry.trials;
        assert_eq!(report.unmatched_attempts, 0);
        assert_eq!(report.conditions.len(), 3);
        let mut passed = Vec::new();
        let mut total = 0;
        let mut series = 0;
        for condition in &report.conditions {
            for rev in &condition.revisions {
                let first = rev.args_sha256 == registry.copies[0].sha256;
                let t = &rev.totals;
                total += t.total;
                series += rev.series.len();
                let (counts, median, last) = match (
                    &condition.key.series_source,
                    &condition.key.context.protocol,
                    first,
                ) {
                    (Source::Client, Protocol::H3, true) => {
                        ((2, 1, 2), Some(120.0), Some(1797415500000))
                    }
                    (Source::Client, Protocol::H3, false) => {
                        ((3, 0, 2), Some(90.0), Some(1797415680000))
                    }
                    (Source::Client, Protocol::H2, true) => {
                        ((1, 0, 0), Some(160.0), Some(1797415440000))
                    }
                    (Source::Client, Protocol::H2, false) => ((0, 1, 0), None, None),
                    (Source::Router, Protocol::H3, true) => ((0, 0, 1), None, None),
                    _ => panic!("unexpected comparison"),
                };
                assert_eq!((t.successes, t.failures, t.excluded), counts);
                assert_eq!(t.median_headers_ms, median);
                assert_eq!(t.last_success_ms, last);
                assert_eq!(t.success_percent.is_none(), counts.0 + counts.1 == 0);
                for row in rev.series.iter().flat_map(|s| &s.attempts) {
                    let id = row.attempt.attempt_id.as_str();
                    let expected = match id {
                        "row-07" => Some("control_failed"),
                        "row-09" => Some("skipped"),
                        "row-10" => Some("protocol_mismatch"),
                        "row-12" => Some("unconfirmed"),
                        "row-13" => Some("control_unknown"),
                        _ => None,
                    };
                    assert_eq!(row.exclusion, expected);
                    if expected.is_none()
                        && matches!(row.attempt.result, Outcome::Pass)
                        && condition.key.context.protocol == Protocol::H3
                    {
                        passed.push(id);
                    }
                }
            }
        }
        assert_eq!((series, total), (6, 13));
        passed.sort_unstable();
        assert_eq!(passed, ["row-01", "row-02", "row-05", "row-06", "row-08"]);
    }

    #[test]
    fn missing_revision_has_priority_and_context_changes_split_the_group() {
        let fixture = Fixture::new("conditions");
        let mut data: Value = serde_json::from_slice(&fs::read(fixture.file()).unwrap()).unwrap();
        data["series"][2]["args_sha256"] = json!("f".repeat(64));
        data["series"][1]["context"]["control_set"] = json!("other");
        data["series"][5]["path"] = json!("forward");
        let report = fixture.replace(&data).trials;
        assert_eq!(report.unmatched_attempts, 1);
        assert_eq!(report.conditions.len(), 4);
        let exclusions = report
            .conditions
            .iter()
            .flat_map(|c| &c.revisions)
            .flat_map(|r| &r.series)
            .flat_map(|s| &s.attempts)
            .map(|r| (r.attempt.attempt_id.as_str(), r.exclusion))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(exclusions["row-12"], Some("unknown_revision"));
        assert_eq!(exclusions["row-13"], Some("wrong_path"));
    }

    #[test]
    fn invalid_import_is_atomic_and_does_not_hide_copies() {
        let fixture = Fixture::new("invalid");
        let original: Value = serde_json::from_slice(&fs::read(fixture.file()).unwrap()).unwrap();
        for (path, value) in [
            ("/dataset", json!({"owner":null})),
            ("/series/0/attempts/0/result", json!({"pass":null})),
            ("/series/0/attempts/0/observed", json!({"h3":null})),
            (
                "/series/0/attempts/0",
                json!(["row-05", 1797415500000_u64, "ok", "pass", "h3", 140, "ok"]),
            ),
            (
                "/series/0/context",
                json!([
                    "demo-morning",
                    "lab-a",
                    "video.example.invalid",
                    "page-2xx-v1",
                    "h3",
                    "controls-v1"
                ]),
            ),
            ("/series/1/series_id", json!("demo-1")),
            ("/series/1/attempts/0/attempt_id", json!("row-01")),
            ("/series/0/context/target", json!("https://example.invalid")),
            ("/series/0/attempts/0/headers_ms", Value::Null),
            ("/series/0/attempts/1/headers_ms", json!(1)),
            ("/series/0/attempts/1/at_ms", json!(8640000000000001_u64)),
        ] {
            let mut changed = original.clone();
            *changed.pointer_mut(path).unwrap() = value;
            let registry = fixture.replace(&changed);
            assert!(
                registry.trials.invalid && registry.trials.conditions.is_empty(),
                "{path}"
            );
            assert_eq!(registry.copies.len(), 2);
        }
        let mut changed = original;
        changed["series"][0]["attempts"][1]
            .as_object_mut()
            .unwrap()
            .remove("observed");
        assert!(fixture.replace(&changed).trials.invalid);
        fs::remove_file(fixture.file()).unwrap();
        symlink("labels.json", fixture.file()).unwrap();
        assert!(Registry::from_local(&fixture.0).trials.invalid);
    }
}
