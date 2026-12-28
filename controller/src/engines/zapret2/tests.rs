use super::*;
use serde_json::{Value, json};

mod shared;
mod symbolic;

// Independent BNC snapshot, 2026-12-27, docs/OPENCODE_M3F6.md section 1.
// bol-van/zapret2: lua/zapret-antidpi.lua, names cross-checked against
// zapretdiscordyoutube/zapretgui: src/profile/winws2_language/lua_catalog.py (_ANTIDPI).
// Columns: function, own keys, group initials (I=ip_id, F=ipfrag), sample event.
const REFERENCE: &[(&str, &str, &str, &str)] = &[
    ("drop", "", "dp", "data"),
    ("send", "delay", "dfIrrF", "data"),
    ("pktmod", "", "dfI", "data"),
    ("http_domcase", "", "d", "http_request"),
    ("http_hostcase", "spell", "d", "http_request"),
    ("http_methodeol", "", "d", "http_request"),
    ("http_unixeol", "", "d", "http_request"),
    ("synack_split", "mode", "rrF", "syn_ack"),
    ("synack", "", "rrF", "syn"),
    ("wsize", "wsize scale", "", "syn_ack"),
    ("wssize", "wsize scale forced_cutoff", "d", "data"),
    (
        "wssize_fixer",
        "wsize scale forced_cutoff cutoff",
        "d",
        "data",
    ),
    (
        "tls_client_hello_clone",
        "blob fallback sni_snt sni_snt_new sni_del_ext sni_del sni_first sni_last",
        "d",
        "client_hello",
    ),
    ("syndata", "blob tls_mod", "rrFf", "syn"),
    ("rst", "rstack", "dpfIrrF", "data"),
    ("fake", "blob optional tls_mod", "dpfIrrF", "data"),
    (
        "multisplit",
        "pos seqovl seqovl_pattern blob optional nodrop",
        "dpfIrrF",
        "data",
    ),
    (
        "multidisorder",
        "pos seqovl seqovl_pattern blob optional nodrop",
        "dpfIrrF",
        "data",
    ),
    (
        "multidisorder_legacy",
        "pos seqovl seqovl_pattern optional",
        "dpfIrrF",
        "data",
    ),
    (
        "hostfakesplit",
        "host midhost nofake1 nofake2 disorder_after blob optional nodrop",
        "dpfIrr",
        "http_request",
    ),
    (
        "fakedsplit",
        "pos nofake1 nofake2 nofake3 nofake4 pattern seqovl seqovl_pattern blob optional nodrop",
        "dpfIrr",
        "data",
    ),
    (
        "fakeddisorder",
        "pos nofake1 nofake2 nofake3 nofake4 pattern seqovl seqovl_pattern blob optional nodrop",
        "dpfIrr",
        "data",
    ),
    (
        "tcpseg",
        "pos seqovl seqovl_pattern blob optional",
        "dpfIrrF",
        "data",
    ),
    ("oob", "char byte urp", "rrFfI", "data"),
    (
        "udplen",
        "min max increment pattern pattern_offset",
        "dp",
        "data",
    ),
    ("dht_dn", "dn", "d", "dht"),
];

fn call(method: &str, event: &str, args: Value) -> Value {
    let transport = if matches!(method, "dht_dn" | "udplen") {
        "udp"
    } else {
        "tcp"
    };
    json!({"schema":1,"method":method,"event":event,"transport":transport,"arguments":args})
}

fn check(c: &Catalog, input: &Value) -> Result<Report> {
    c.check(input.to_string().as_bytes())
}

#[test]
fn independent_snapshot_and_contexts() {
    let c = Catalog::embedded().unwrap();
    let expected: BTreeSet<_> = REFERENCE.iter().map(|row| row.0).collect();
    assert_eq!(expected.len(), 26);
    let builtin: BTreeSet<_> = c
        .methods
        .iter()
        .filter(|m| matches!(m.source, Source::Builtin))
        .map(|m| m.definition.id.as_str())
        .collect();
    assert_eq!(builtin, expected);
    let mut descriptions = BTreeSet::new();
    for &(name, params, groups, event) in REFERENCE {
        let method = c.method(name).unwrap();
        assert!(matches!(method.source, Source::Builtin));
        let m = &method.definition;
        assert_eq!(m.function, name);
        assert!(m.name.chars().any(|c| ('А'..='я').contains(&c)));
        assert!(m.description.chars().count() >= 40 && descriptions.insert(&m.description));
        let keys: BTreeSet<_> = m.parameters.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, params.split_whitespace().collect(), "{name}");
        let expected_groups: BTreeSet<_> = groups
            .replace("rr", "rc")
            .chars()
            .map(|ch| match ch {
                'd' => "direction",
                'p' => "payload",
                'f' => "fooling",
                'I' => "ip_id",
                'r' => "rawsend",
                'c' => "reconstruct",
                'F' => "ipfrag",
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            expected_groups,
            m.groups.iter().map(String::as_str).collect(),
            "{name}"
        );
        let args = match name {
            "tcpseg" => json!([{"key":"pos","value":[1,2]}]),
            "fake" | "tls_client_hello_clone" => json!([{"key":"blob","value":"sample"}]),
            _ => json!([]),
        };
        let mut request = call(name, event, args);
        let report = check(&c, &request).unwrap();
        assert!(report.valid && !report.tested);
        assert_eq!(report.compatibility, Compatibility::Unknown);
        request["transport"] = json!("other");
        assert!(check(&c, &request).is_err());
        request["transport"] = json!(if matches!(name, "udplen" | "dht_dn") {
            "tcp"
        } else {
            "udp"
        });
        assert_eq!(
            check(&c, &request).is_ok(),
            matches!(name, "send" | "pktmod" | "drop" | "fake"),
            "{name}"
        );
    }
}

#[test]
fn every_reference_key_is_checked() {
    let catalog = Catalog::embedded().unwrap();
    let mut count = 0;
    for &(method, keys, _, event) in REFERENCE {
        for key in keys.split_whitespace() {
            let sample = match (method, key) {
                ("wssize_fixer", "cutoff") => json!({"mode":"n","value":0}),
                ("tls_client_hello_clone", "fallback") => json!("backup"),
                ("syndata", "tls_mod") => json!([{"kind":"sni","hostname":"example.test"}]),
                ("fake", "tls_mod") => json!([{"kind":"dupsid"}]),
                ("multidisorder_legacy", "seqovl") => json!(-1),
                ("hostfakesplit", "host") => json!("example.test"),
                ("dht_dn", "dn") => json!(64),
                (_, "blob" | "pattern" | "seqovl_pattern") => json!("sample"),
                (_, "spell") => json!("Host"),
                (_, "char") => json!("A"),
                (_, "mode") => json!("synack"),
                (_, "sni_first" | "sni_last") => json!("example.test"),
                (_, "forced_cutoff") => json!(["http_req"]),
                (_, "disorder_after") => json!(-1),
                ("tcpseg" | "multisplit" | "multidisorder" | "multidisorder_legacy", "pos") => {
                    json!([1, 2])
                }
                (
                    _,
                    "delay" | "wsize" | "scale" | "sni_snt" | "sni_snt_new" | "pos" | "seqovl"
                    | "midhost" | "byte" | "urp" | "min" | "max" | "increment" | "pattern_offset",
                ) => json!(1),
                _ => json!(true),
            };
            let mut args = vec![];
            match method {
                "fake" | "tls_client_hello_clone" if key != "blob" => {
                    args.push(json!({"key":"blob","value":"sample"}))
                }
                "tcpseg" if key != "pos" => args.push(json!({"key":"pos","value":[1,2]})),
                _ => {}
            }
            let index = args.len();
            args.push(json!({"key":key,"value":sample}));
            let mut request = call(method, event, json!(args));
            let outcome = check(&catalog, &request).unwrap();
            assert!(outcome.valid && !outcome.tested);
            assert!(outcome.checked.iter().any(|k| k == key), "{method}.{key}");
            count += 1;
            request["arguments"][index]["value"] = json!([1, 0]);
            assert!(check(&catalog, &request).is_err(), "{method}.{key}");
        }
    }
    assert_eq!(count, 86);
}

#[test]
fn counter_bounds_and_strict_nested_records() {
    let c = Catalog::embedded().unwrap();
    let request = call(
        "wssize_fixer",
        "data",
        json!([{"key":"cutoff","value":null}]),
    )
    .to_string();
    for mode in ["n", "d", "b", "s", "p"] {
        for value in [0, i32::MAX] {
            let condition = json!({"mode":mode,"value":value});
            c.check(request.replace("null", &condition.to_string()).as_bytes())
                .unwrap();
        }
    }
    for bad in [
        r#"["n",1]"#,
        r#"{"mode":"n"}"#,
        r#"{"value":1}"#,
        r#"{"mode":"a","value":1}"#,
        r#"{"mode":"x","value":1}"#,
        r#"{"mode":{"n":null},"value":1}"#,
        r#"{"mode":"n","value":0,"extra":1}"#,
        r#"{"mode":"d","mode":"n","value":1}"#,
        r#"{"mode":"n","value":1,"value":2}"#,
        r#"["http_req"]"#,
        r#""n1""#,
    ] {
        assert!(
            c.check(request.replace("null", bad).as_bytes()).is_err(),
            "{bad}"
        );
    }
    for bad in ["-1", "2147483648", "1.0", "true", "null", r#""0""#] {
        let condition = format!(r#"{{"mode":"n","value":{bad}}}"#);
        assert!(
            c.check(request.replace("null", &condition).as_bytes())
                .is_err()
        );
    }
}

#[test]
fn tls_operation_sets_and_shapes() {
    let c = Catalog::embedded().unwrap();
    for (method, event) in [("fake", "data"), ("syndata", "syn")] {
        let request = call(
            method,
            event,
            json!([{"key":"blob","value":"fixture"},{"key":"tls_mod","value":null}]),
        )
        .to_string();
        let valid = |raw: &str| c.check(request.replace("null", raw).as_bytes()).is_ok();
        assert!(valid(r#"[{"kind":"rnd"},{"kind":"rndsni"}]"#));
        assert!(valid(r#"[{"hostname":"a.test","kind":"sni"}]"#));
        for kind in ["dupsid", "padencap"] {
            assert_eq!(
                valid(&format!(r#"[{{"kind":"{kind}"}}]"#)),
                method == "fake"
            );
        }
        for bad in [
            "[]",
            "null",
            r#""rnd""#,
            r#"["rnd"]"#,
            r#"{"kind":"rnd"}"#,
            r#"[["rnd"]]"#,
            r#"[["sni","a.test"]]"#,
            r#"[{"kind":{"rnd":null}}]"#,
            r#"[{"kind":1}]"#,
            r#"[{"kind":"rnd"},1]"#,
            r#"[{"kind":"rnd"},"rndsni"]"#,
            r#"[{}]"#,
            r#"[{"kind":"rnd","hostname":null}]"#,
            r#"[{"kind":"rnd","hostname":"a.test"}]"#,
            r#"[{"kind":"sni"}]"#,
            r#"[{"kind":"sni","hostname":null}]"#,
            r#"[{"kind":"sni","hostname":"*.test"}]"#,
            r#"[{"kind":"sni","hostname":"192.0.2.1"}]"#,
            r#"[{"kind":"sni","hostname":"a.test","hostname":"b.test"}]"#,
            r#"[{"kind":"rnd","kind":"rndsni"}]"#,
            r#"[{"kind":"rnd","extra":1}]"#,
            r#"[{"kind":"other"}]"#,
            r#"[{"kind":"rnd"},{"kind":"rnd"}]"#,
            r#"[{"kind":"rndsni"},{"kind":"sni","hostname":"a.test"}]"#,
        ] {
            assert!(!valid(bad), "{method}: {bad}");
        }
    }
    assert!(
        check(
            &c,
            &call(
                "fake",
                "data",
                json!([{"key":"tls_mod","value":[{"kind":"rnd"}]}])
            )
        )
        .is_err()
    );
}

#[test]
fn fallback_is_an_input_even_when_output_is_absent() {
    let c = Catalog::embedded().unwrap();
    let mut input = call(
        "tls_client_hello_clone",
        "client_hello",
        json!([
            {"key":"blob","value":"result"},{"key":"fallback","value":"backup"}
        ]),
    );
    let compare = |input: &Value| {
        let report = check(&c, input).unwrap();
        assert!(report.valid && !report.tested);
        report.compatibility
    };
    assert_eq!(compare(&input), Compatibility::Unknown);
    input["inventory"] = json!({"release":"fixture","complete":true,
        "libraries":["zapret-lib.lua","zapret-antidpi.lua"],"loaded_functions":["tls_client_hello_clone"]});
    assert_eq!(compare(&input), Compatibility::Unknown);
    input["inventory"]["resources"] = json!([]);
    assert_eq!(
        compare(&input),
        Compatibility::Missing(vec!["resource:backup".into()])
    );
    input["inventory"]["resources"] = json!(["backup"]);
    assert_eq!(compare(&input), Compatibility::FixtureMatch);
    for bad in ["", "../backup", "$blob", &"a".repeat(65)] {
        input["arguments"][1]["value"] = json!(bad);
        assert!(check(&c, &input).is_err());
    }
}

#[test]
fn literal_host_dn_and_overlap_boundaries() {
    let c = Catalog::embedded().unwrap();
    let valid = |method, event, key: &str, value: Value| {
        check(&c, &call(method, event, json!([{"key":key,"value":value}]))).is_ok()
    };
    for name in [
        "*.test",
        "$host",
        "../a",
        "192.0.2.1",
        "::1",
        "я.test",
        "a.",
        "-a",
        "a..b",
    ] {
        assert!(!valid("hostfakesplit", "http_request", "host", json!(name)));
    }
    for n in [1, 64] {
        assert!(valid("dht_dn", "dht", "dn", json!(n)));
    }
    for bad in [
        json!(0),
        json!(65),
        json!(-1),
        json!(1.0),
        json!("1"),
        json!(true),
        json!(i32::MAX),
    ] {
        assert!(!valid("dht_dn", "dht", "dn", bad));
    }
    for m in ["fakeddisorder", "multidisorder", "multidisorder_legacy"] {
        for n in [i32::MIN, -1, 1, i32::MAX] {
            assert!(valid(m, "data", "seqovl", json!(n)));
        }
        for bad in [
            json!(0),
            json!(true),
            json!("1"),
            json!(1.5),
            json!(2147483648_i64),
            json!(-2147483649_i64),
        ] {
            assert!(!valid(m, "data", "seqovl", bad));
        }
    }
    for m in ["fakedsplit", "multisplit"] {
        assert!(valid(m, "data", "seqovl", json!(0)));
    }
}

#[test]
fn custom_structured_fields_and_unsupported() {
    let custom = json!({"schema":1,"revision":"test","methods":[{
        "id":"sample","function":"sample","name":"Пример","category":"Тест",
        "description":"Метод","libraries":["fixture.lua"],
        "transports":["tcp"],"events":["data"],"groups":[],
        "parameters":[
            {"key":"limit","name":"Порог","field":{"cutoff":{"min":2,"max":4,"modes":[{"mode":"b","name":"Байты"}]}}},
            {"key":"ops","name":"Операции","field":{"tls_mod":[{"kind":"sni","requires_hostname":true}]}},
            {"key":"future","name":"Резерв","field":{"unsupported":"Отложено"}}
        ]
    }]});
    let c = Catalog::load(BUILTIN, &custom.to_string()).unwrap();
    let input = call(
        "sample",
        "data",
        json!([
            {"key":"limit","value":{"mode":"b","value":3}},
            {"key":"ops","value":[{"kind":"sni","hostname":"a.test"}]}
        ]),
    );
    assert!(check(&c, &input).is_ok());
    for (index, value) in [
        (0, json!({"mode":"n","value":3})),
        (0, json!({"mode":"b","value":5})),
        (1, json!([{"kind":"rnd"}])),
    ] {
        let mut bad = input.clone();
        bad["arguments"][index]["value"] = value;
        assert!(check(&c, &bad).is_err());
    }
    assert_eq!(
        check(
            &c,
            &call("sample", "data", json!([{"key":"future","value":1}]))
        )
        .unwrap_err(),
        "future: Отложено"
    );
    let raw = custom.to_string();
    for (from, to) in [
        (r#""min":2"#, r#""min":-1"#),
        (r#""max":4"#, r#""max":1"#),
        (r#""mode":"b""#, r#""mode":"x""#),
        (r#""mode":"b""#, r#""mode":"n","mode":"b""#),
        (r#""name":"Байты""#, r#""name":"""#),
        (r#""kind":"sni""#, r#""kind":"other""#),
        (r#""kind":"sni""#, r#""kind":"sni","kind":"sni""#),
        (
            r#""requires_hostname":true"#,
            r#""requires_hostname":false"#,
        ),
        (
            r#""requires_hostname":true"#,
            r#""requires_hostname":true,"extra":1"#,
        ),
    ] {
        let bad = raw.replace(from, to);
        assert_ne!(bad, raw);
        assert!(Catalog::load(BUILTIN, &bad).is_err(), "{to}");
    }
    for ptr in [
        "/methods/0/parameters/0/field/cutoff/modes",
        "/methods/0/parameters/1/field/tls_mod",
    ] {
        let item = &custom.pointer(ptr).unwrap()[0];
        for invalid in [
            json!([]),
            json!([item, item]),
            json!([["sni", true]]),
            json!([["b", "Байты"]]),
        ] {
            let mut bad = custom.clone();
            *bad.pointer_mut(ptr).unwrap() = invalid;
            assert!(Catalog::load(BUILTIN, &bad.to_string()).is_err());
        }
    }
}

#[test]
fn typed_arguments_and_constraints() {
    let c = Catalog::embedded().unwrap();
    let valid = |method: &str, event: &str, key: &str, value: Value| {
        check(&c, &call(method, event, json!([{"key":key,"value":value}]))).is_ok()
    };
    assert!(valid("multisplit", "data", "seqovl", json!(0)));
    assert!(!valid("multidisorder", "data", "seqovl", json!(0)));
    assert!(valid("multidisorder", "data", "seqovl", json!(-1)));
    assert!(!valid("multidisorder", "data", "seqovl", json!("unknown")));
    assert!(valid("multisplit", "data", "pos", json!([1, 2, 3])));
    for bad in [json!([]), json!([0]), json!([1.2]), json!(vec![1; 33])] {
        assert!(!valid("multisplit", "data", "pos", bad));
    }
    for bad in [json!([1]), json!([1, 2, 3]), json!("1,2")] {
        assert!(!valid("tcpseg", "data", "pos", bad));
    }
    assert!(!valid("http_hostcase", "data", "spell", json!("Host")));
    assert!(valid("http_hostcase", "http_request", "spell", json!("аб")));
    assert!(!valid(
        "http_hostcase",
        "http_request",
        "spell",
        json!("Тест")
    ));
    assert!(!valid("oob", "data", "byte", json!(256)));
    assert!(!valid("rst", "data", "rstack", json!(1)));
    assert!(valid("rst", "data", "rstack", json!(false)));
    assert!(!valid("synack_split", "syn_ack", "mode", json!("other")));
    assert!(!valid("syndata", "syn", "tls_mod", json!("custom")));
    assert!(!valid("drop", "data", "direction", json!("out")));
    assert!(!valid("fake", "data", "blob", json!("../secret")));
    assert!(!valid("send", "data", "delay", json!(-1)));
    let mut bounds = call(
        "udplen",
        "data",
        json!([{"key":"min","value":8},{"key":"max","value":7}]),
    );
    assert!(check(&c, &bounds).is_err());
    bounds["arguments"][1]["value"] = json!(8);
    assert!(check(&c, &bounds).is_ok());
}

#[test]
fn evidence_is_scoped_to_inventory() {
    let c = Catalog::embedded().unwrap();
    let mut input: Value =
        serde_json::from_str(include_str!("../../../../docs/examples/m3f6/match.json")).unwrap();
    let matched = check(&c, &input).unwrap();
    assert_eq!(matched.compatibility, Compatibility::FixtureMatch);
    assert!(!matched.tested);
    input["inventory"]["loaded_functions"] = json!([]);
    input["inventory"]["resources"] = json!([]);
    input["inventory"]["libraries"] = json!(["zapret-lib.lua"]);
    assert_eq!(
        check(&c, &input).unwrap().compatibility,
        Compatibility::Missing(vec![
            "library:zapret-antidpi.lua".into(),
            "function:fake".into(),
            "resource:sample".into()
        ])
    );
    input["inventory"]["complete"] = json!(false);
    assert_eq!(
        check(&c, &input).unwrap().compatibility,
        Compatibility::Unknown
    );
    input["inventory"]["resources"] = json!(["same", "same"]);
    assert!(check(&c, &input).is_err());
    input["inventory"] = json!({"complete":true,"release":"test","libraries":[]});
    assert_eq!(
        check(&c, &input).unwrap().compatibility,
        Compatibility::Unknown
    );
}

#[test]
fn strict_inputs() {
    let c = Catalog::embedded().unwrap();
    let input = call("send", "data", json!([])).to_string();
    for invalid in [
        input.replace("\"schema\":1", "\"schema\":1,\"schema\":1"),
        input.replace("\"schema\":1", "\"schema\":2"),
        input.replace("\"schema\":1", "\"schema\":1,\"extra\":1"),
        input.replace("send", "missing"),
        input.replace("[]", r#"[["delay",2]]"#),
        input.replace(
            "\"schema\":1",
            r#""schema":1,"inventory":{"complete":true,"complete":false}"#,
        ),
        input.replace("[]", r#"[{"key":"delay","value":1,"value":2}]"#),
        input.replace(
            "[]",
            r#"[{"key":"delay","value":1},{"key":"delay","value":2}]"#,
        ),
        input.replace("[]", r#"[{"key":"other","value":1}]"#),
        format!("{input}{}", " ".repeat(MAX_INPUT)),
    ] {
        assert!(c.check(invalid.as_bytes()).is_err(), "{invalid}");
    }
}

#[test]
fn custom_uses_same_model_and_cannot_override_builtin() {
    let custom = json!({"schema":1,"revision":"test","methods":[{
        "id":"sample","function":"sample_fn","name":"Пример","category":"Тест",
        "description":"Метод тестовой поставки","libraries":["fixture.lua"],
        "transports":["tcp"],"events":["data"],"groups":["payload"],
        "parameters":[{"key":"kind","name":"Вариант","field":{"choice":["a","b"]},"required":true}]
    }]});
    let c = Catalog::load(BUILTIN, &custom.to_string()).unwrap();
    assert_eq!(c.methods.len(), 27);
    let method = c.method("sample").unwrap();
    assert!(matches!(method.source, Source::Custom));
    assert_eq!(
        serde_json::to_value(method).unwrap()["illustration"],
        "text"
    );
    assert!(
        check(
            &c,
            &call("sample", "data", json!([{"key":"kind","value":"b"}]))
        )
        .is_ok()
    );
    assert!(check(&c, &call("sample", "data", json!([]))).is_err());
    assert!(
        check(
            &c,
            &call("sample", "data", json!([{"key":"kind","value":"c"}]))
        )
        .is_err()
    );
    for (k, v) in [
        ("id", json!("fake")),
        ("function", json!("send")),
        ("groups", json!(["unknown"])),
        ("ordered", json!([{"lower":"kind","upper":"missing"}])),
        ("source", json!("builtin")),
        ("illustration", json!("script")),
    ] {
        let mut bad = custom.clone();
        bad["methods"][0][k] = v;
        assert!(Catalog::load(BUILTIN, &bad.to_string()).is_err());
    }
    assert!(Catalog::load(BUILTIN, &CUSTOM.replace("\"schema\": 1", "\"schema\": 2")).is_err());
    assert!(
        Catalog::load(
            BUILTIN,
            &CUSTOM.replace("\"schema\": 1", "\"schema\": 1,\"schema\": 1")
        )
        .is_err()
    );
}

#[test]
fn review_clone_output_and_names() {
    let c = Catalog::embedded().unwrap();
    let mut input = call("tls_client_hello_clone", "client_hello", json!([]));
    input["inventory"] = json!({
        "release":"fixture","complete":true,"resources":[],
        "libraries":["zapret-lib.lua","zapret-antidpi.lua"],
        "loaded_functions":["tls_client_hello_clone"]
    });
    assert!(check(&c, &input).is_err());
    input["arguments"] = json!([{"key":"blob","value":"result"}]);
    let report = check(&c, &input).unwrap();
    assert_eq!(report.compatibility, Compatibility::FixtureMatch);
    assert!(!report.tested);
    input["arguments"][0]["value"] = json!("../bad");
    assert!(check(&c, &input).is_err());
    for key in ["sni_first", "sni_last"] {
        input["arguments"] =
            json!([{"key":"blob","value":"result"},{"key":key,"value":"example.test"}]);
        assert!(check(&c, &input).is_ok());
        for bad in [
            json!(true),
            json!(false),
            json!(""),
            json!("a..b"),
            json!("-bad.test"),
            json!("a".repeat(64)),
        ] {
            input["arguments"][1]["value"] = bad;
            assert!(check(&c, &input).is_err());
        }
    }
}

#[test]
fn review_mode_and_position() {
    let c = Catalog::embedded().unwrap();
    let valid = |method, event, key: &str, value: Value| {
        check(&c, &call(method, event, json!([{"key":key,"value":value}]))).is_ok()
    };
    for mode in ["syn", "synack", "acksyn"] {
        assert!(valid("synack_split", "syn_ack", "mode", json!(mode)));
    }
    assert!(!valid("synack_split", "syn_ack", "mode", json!("ack")));
    assert!(valid(
        "hostfakesplit",
        "http_request",
        "disorder_after",
        json!(-1)
    ));
    for bad in [json!(true), json!(0), json!(false)] {
        assert!(!valid(
            "hostfakesplit",
            "http_request",
            "disorder_after",
            bad
        ));
    }
}

#[test]
fn review_cutoff_is_a_list() {
    let c = Catalog::embedded().unwrap();
    for method in ["wssize", "wssize_fixer"] {
        let valid = |v: Value| {
            check(
                &c,
                &call(method, "data", json!([{"key":"forced_cutoff","value":v}])),
            )
            .is_ok()
        };
        assert!(valid(json!(["http_req", "tls_client_hello"])));
        for bad in [
            json!(true),
            json!(false),
            json!("http_req"),
            json!([]),
            json!(["unknown"]),
            json!(["http_req", "http_req"]),
        ] {
            assert!(!valid(bad));
        }
    }
}

#[test]
fn review_strict_call_tags() {
    let c = Catalog::embedded().unwrap();
    for (k, v) in [
        ("transport", json!({"tcp":null})),
        ("event", json!({"data":null})),
    ] {
        let mut item = call("drop", "data", json!([]));
        item[k] = v;
        assert!(check(&c, &item).is_err());
    }
}

#[test]
fn review_strict_catalog_shapes() {
    assert!(Catalog::load(BUILTIN, r#"[1,"custom",[]]"#).is_err());
    let custom = json!({"schema":1,"revision":"test","methods":[{
        "id":"sample","function":"sample","name":"Пример","category":"Тест",
        "description":"Метод","libraries":["fixture.lua"],
        "transports":["tcp"],"events":["data"],"groups":[],
        "parameters":[{"key":"x","name":"Поле","field":"integer"}]
    }]});
    assert!(Catalog::load(BUILTIN, &custom.to_string()).is_ok());
    for (pointer, v) in [
        ("/transports", json!([{"tcp":null}])),
        ("/events", json!([{"data":null}])),
        ("/parameters/0", json!(["x", "Поле", "integer", false])),
        ("/parameters/0/field", json!({"integer":null})),
        ("/parameters/0/field", json!({"range":[0,1]})),
    ] {
        let mut item = custom.clone();
        *item["methods"][0].pointer_mut(pointer).unwrap() = v;
        assert!(
            Catalog::load(BUILTIN, &item.to_string()).is_err(),
            "{pointer}"
        );
    }
}
