use super::*;
use positions::{BUILTIN_POSITIONS, PositionCatalog};

// Independent transcription of OPENCODE_M3F6C.md (2026-12-28).
// A zero length denotes a scalar. Only tcpseg.pos is required.
const FIELDS: &[(&str, &str, usize, usize)] = &[
    ("multisplit", "pos", 1, 32),
    ("multidisorder", "pos", 1, 32),
    ("multidisorder", "seqovl", 0, 0),
    ("multidisorder_legacy", "pos", 1, 32),
    ("multidisorder_legacy", "seqovl", 0, 0),
    ("hostfakesplit", "midhost", 0, 0),
    ("hostfakesplit", "disorder_after", 0, 0),
    ("fakedsplit", "pos", 0, 0),
    ("fakeddisorder", "pos", 0, 0),
    ("fakeddisorder", "seqovl", 0, 0),
    ("tcpseg", "pos", 2, 2),
];

const MARKERS: &[(&str, bool, bool)] = &[
    ("host", true, true),
    ("endhost", true, true),
    ("sld", true, true),
    ("midsld", true, true),
    ("endsld", true, true),
    ("method", true, false),
    ("extlen", false, true),
    ("sniext", false, true),
];

fn marker(name: &str) -> Value {
    json!({"marker":name,"offset":0})
}

fn request(method: &str, event: &str, key: &str, value: Value) -> Value {
    call(method, event, json!([{"key":key,"value":value}]))
}

fn report(c: &Catalog, input: &Value) -> Value {
    serde_json::to_value(check(c, input).unwrap()).unwrap()
}

#[test]
fn urgent_forms_are_independent_on_one_catalog() {
    let c = Catalog::embedded().unwrap();
    let run = |v| report(&c, &request("oob", "data", "urp", v));
    let baseline = run(json!(0));
    assert_eq!(baseline, run(json!(65535)));
    assert!(baseline.get("urgent_boundaries").is_none());
    assert!(baseline.get("symbolic_positions").is_none());
    for &(name, _, _) in MARKERS {
        for offset in [i16::MIN, 0, i16::MAX] {
            let obj = json!({"marker":name,"offset":offset});
            let result = run(json!({"position":obj}));
            let reference = report(&c, &request("fakedsplit", "data", "pos", obj));
            let mut expected = reference["symbolic_positions"].clone();
            expected["items"][0]["field"] = json!("urp");
            assert_eq!(result["symbolic_positions"], expected);
            assert!(result.get("urgent_boundaries").is_none());
        }
    }
    for (value, label) in [("b", "begin"), ("e", "end")] {
        let mut expected = baseline.clone();
        expected["urgent_boundaries"] = json!({"urp":label});
        assert_eq!(run(json!(value)), expected);
    }
    assert_eq!(run(json!(0)), baseline);
    let omitted = report(&c, &call("oob", "data", json!([])));
    assert_eq!(omitted["checked"], json!([]));
    assert!(omitted.get("urgent_boundaries").is_none());
}

#[test]
fn valid_urp_preserves_group_diagnostics() {
    let c = Catalog::embedded().unwrap();
    for value in [json!(0), json!("e"), json!({"position":marker("host")})] {
        let mut input = request("oob", "data", "urp", value);
        input["group_arguments"] = json!([{
            "group":"rawsend",
            "arguments":[{"key":"repeats","value":2,"extra":"PRIVATE_TEST"}]
        }]);
        let error = check(&c, &input).unwrap_err();
        assert!(error.contains("rawsend.repeats"), "{error}");
        assert!(!error.contains("urp") && !error.contains("PRIVATE_TEST"));
        input["group_arguments"] = json!(null);
        let error = check(&c, &input).unwrap_err();
        assert!(error.contains("group_arguments") && !error.contains("urp"));
    }
}

#[test]
fn urgent_records_and_catalog_are_strict() {
    let c = Catalog::embedded().unwrap();
    let template = request("oob", "data", "urp", json!("VALUE")).to_string();
    for raw in [
        r#"{"position":{"marker":"host","offset":0,"off\u0073et":1}}"#,
        r#"{"position":{},"position":{"marker":"host","offset":0}}"#,
        r#"{"position":["host",0]}"#,
        r#"{"position":1}"#,
        r#"{"b":null}"#,
        r#"{"position":{"marker":"host","offset":32768}}"#,
    ] {
        let input = template.replace("\"VALUE\"", raw);
        assert!(c.check(input.as_bytes()).unwrap_err().contains("urp"));
    }
    for (original, invalid) in [
        ("\"unit\": \"bytes\"", "\"unit\": \"bits\""),
        (
            "\"catalog\": \"position_catalog\"",
            "\"catalog\": \"other\"",
        ),
        ("\"min\": -32768", "\"min\": -32767"),
        ("\"marker\", \"offset\"", "\"marker\", \"marker\""),
    ] {
        let bad = BUILTIN.replace(original, invalid);
        assert_ne!(bad, BUILTIN);
        assert!(Catalog::load(&bad, CUSTOM).is_err());
    }
}

#[test]
fn exact_position_fields_and_context_matrix() {
    let c = Catalog::embedded().unwrap();
    let mut actual = BTreeSet::new();
    for method in &c.methods {
        let m = &method.definition;
        for p in &m.parameters {
            let (lo, hi) = match p.field {
                Field::Position => (0, 0),
                Field::Positions { min, max } => (min, max),
                _ => continue,
            };
            assert_eq!(p.required, m.id == "tcpseg");
            actual.insert((m.id.as_str(), p.key.as_str(), lo, hi));
        }
    }
    assert_eq!(actual, FIELDS.iter().copied().collect());
    assert_eq!(actual.len(), 11);
    assert_eq!(actual.iter().filter(|f| f.2 == 0).count(), 7);
    assert_eq!(actual.iter().map(|f| f.0).collect::<BTreeSet<_>>().len(), 7);
    let meta = serde_json::to_value(&c.position_catalog).unwrap();
    assert_eq!(meta["markers"].as_array().unwrap().len(), 8);
    for &(name, http, tls) in MARKERS {
        let entry = meta["markers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == name)
            .unwrap();
        for label in ["name", "description"] {
            assert!(
                entry[label]
                    .as_str()
                    .unwrap()
                    .chars()
                    .any(|c| ('А'..='я').contains(&c))
            );
        }
        for (event, allowed) in [("http_request", http), ("client_hello", tls)] {
            assert_eq!(
                entry["contexts"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(event)),
                allowed
            );
            for &(m, k, _, max) in FIELDS {
                let value = if max == 0 {
                    marker(name)
                } else {
                    json!([1, marker(name)])
                };
                let input = request(m, event, k, value);
                let result = check(&c, &input);
                assert_eq!(result.is_ok(), allowed, "{m}.{k} {name} {event}");
                if allowed {
                    let r = serde_json::to_value(result.unwrap()).unwrap();
                    let s = &r["symbolic_positions"];
                    assert_eq!(s["possible_contexts"], json!([event]));
                    assert_eq!(s["context_check_required"], false);
                    let item = &s["items"][0];
                    assert_eq!(item["marker"], name);
                    assert_eq!(item["field"], k);
                    assert_eq!(item["index"].as_u64(), (max != 0).then_some(1));
                    assert_eq!(item["resolution"], "not_computed");
                    assert_eq!(r["tested"], false);
                }
            }
        }
    }
}

#[test]
fn numeric_compatibility_list_lengths_and_order() {
    let c = Catalog::embedded().unwrap();
    for &(m, k, lo, hi) in FIELDS {
        let event = "client_hello";
        let wrap = |v: Value| request(m, event, k, if hi == 0 { v } else { json!([v, 1]) });
        for n in [i32::MIN, -32769, -1, 1, 32768, i32::MAX] {
            let r = report(&c, &wrap(json!(n)));
            assert!(r.get("symbolic_positions").is_none());
        }
        for n in [-2147483649_i64, 0, 2147483648] {
            assert!(check(&c, &wrap(json!(n))).is_err());
        }
        for offset in [-32769, -32768, 0, 32767, 32768] {
            let input = wrap(json!({"marker":"host","offset":offset}));
            assert_eq!(check(&c, &input).is_ok(), i16::try_from(offset).is_ok());
        }
        if hi == 0 {
            assert!(check(&c, &request(m, event, k, json!([marker("host")]))).is_err());
        } else {
            assert!(check(&c, &request(m, event, k, marker("host"))).is_err());
            for len in [0, 1, 2, 3, 32, 33] {
                let input = request(m, event, k, json!(vec![marker("host"); len]));
                assert_eq!(check(&c, &input).is_ok(), (lo..=hi).contains(&len));
            }
        }
    }
    let input = request(
        "multisplit",
        "data",
        "pos",
        json!([marker("endhost"), -1, marker("host"), marker("endhost"), 1]),
    );
    let r = report(&c, &input);
    assert_eq!(
        r["symbolic_positions"]["items"],
        json!([
            {"field":"pos","index":0,"marker":"endhost","offset":0,"resolution":"not_computed"},
            {"field":"pos","index":2,"marker":"host","offset":0,"resolution":"not_computed"},
            {"field":"pos","index":3,"marker":"endhost","offset":0,"resolution":"not_computed"}
        ])
    );
    assert!(check(&c, &call("tcpseg", "data", json!([]))).is_err());
}

#[test]
fn context_is_shared_across_fields_but_never_across_calls() {
    let c = Catalog::embedded().unwrap();
    let input = |a: &str, b: &str, reverse: bool| {
        let mut args = vec![
            json!({"key":"pos","value":[marker(a),-1]}),
            json!({"key":"seqovl","value":marker(b)}),
        ];
        if reverse {
            args.reverse();
        }
        call("multidisorder", "data", json!(args))
    };
    let payload =
        |values: Value| json!([{"group":"payload","arguments":[{"key":"payload","value":values}]}]);
    for reverse in [false, true] {
        assert!(check(&c, &input("method", "sniext", reverse)).is_err());
        for (a, b) in [("method", "extlen"), ("sniext", "method")] {
            let bad = request("tcpseg", "data", "pos", json!([marker(a), marker(b)]));
            assert!(check(&c, &bad).unwrap_err().contains("pos[1]"));
        }
        let mut x = input("host", "extlen", reverse);
        x["group_arguments"] = payload(json!(["http_req"]));
        assert!(check(&c, &x).is_err());
        for kinds in [
            json!(["tls_client_hello"]),
            json!(["http_req", "tls_client_hello"]),
            json!(["tls_client_hello", "http_req"]),
        ] {
            x["group_arguments"] = payload(kinds);
            let r = report(&c, &x);
            assert_eq!(
                r["symbolic_positions"]["possible_contexts"],
                json!(["client_hello"])
            );
            assert_eq!(r["symbolic_positions"]["context_check_required"], true);
            assert_eq!(r["checked_groups"]["payload"], json!(["payload"]));
        }
        let mut y = input("host", "endhost", reverse);
        let r = report(&c, &y);
        assert_eq!(
            r["symbolic_positions"]["possible_contexts"],
            json!(["http_request", "client_hello"])
        );
        y["group_arguments"] = payload(json!(["http_req"]));
        assert_eq!(
            report(&c, &y)["symbolic_positions"]["possible_contexts"],
            json!(["http_request"])
        );
    }
}

#[test]
fn position_types_do_not_widen_other_contracts() {
    let c = Catalog::embedded().unwrap();
    for m in ["multisplit", "fakedsplit", "tcpseg"] {
        let mut x = request(m, "data", "seqovl", json!(0));
        if m == "tcpseg" {
            x["arguments"]
                .as_array_mut()
                .unwrap()
                .push(json!({"key":"pos","value":[1,2]}));
        }
        assert!(check(&c, &x).is_ok());
        x["arguments"][0]["value"] = marker("host");
        assert!(check(&c, &x).is_err());
    }
    for (m, e, k, v) in [
        ("oob", "data", "urp", json!(65535)),
        (
            "wssize_fixer",
            "data",
            "cutoff",
            json!({"mode":"n","value":0}),
        ),
        ("syndata", "syn", "tls_mod", json!([{"kind":"rnd"}])),
        ("wssize", "data", "forced_cutoff", json!(["http_req"])),
    ] {
        assert!(check(&c, &request(m, e, k, v)).is_ok());
        for bad in [marker("host"), json!([marker("host")])] {
            assert!(check(&c, &request(m, e, k, bad)).is_err());
        }
    }
    for v in [json!(-1), json!(65536)] {
        assert!(check(&c, &request("oob", "data", "urp", v)).is_err());
    }
    let mut x = request("multisplit", "data", "pos", json!([marker("host")]));
    x["group_arguments"] = json!([{"group":"ipfrag","arguments":[{"key":"ipfrag","value":"ipfrag2"},{"key":"ipfrag_pos_tcp","value":8}]}]);
    assert!(check(&c, &x).is_ok());
    x["group_arguments"][0]["arguments"][1]["value"] = marker("host");
    assert!(check(&c, &x).is_err());
    assert!(
        check(
            &c,
            &request("hostfakesplit", "data", "midhost", marker("host"))
        )
        .is_err()
    );
}

#[test]
fn custom_positions_and_inventory() {
    let custom = json!({"schema":1,"revision":"fixture","methods":[{
        "id":"sample","function":"example","name":"Пример","description":"Тест","category":"Тест",
        "libraries":["test.lua"],"transports":["tcp","udp"],"events":[],"groups":["payload"],
        "parameters":[{"key":"point","name":"Точка","field":"position"},
            {"key":"pair","name":"Границы","field":{"positions":{"min":2,"max":2}},"required":true},
            {"key":"input","name":"Данные","field":"resource","required":true}]
    }]});
    let c = Catalog::load(BUILTIN, &custom.to_string()).unwrap();
    let mut x = call(
        "sample",
        "data",
        json!([
            {"key":"pair","value":[marker("host"),2]},{"key":"point","value":marker("method")},{"key":"input","value":"fixture"}
        ]),
    );
    x["inventory"] = json!({"complete":true,"release":"demo","libraries":["test.lua"],"loaded_functions":["example"],"resources":["fixture"]});
    let result = check(&c, &x).unwrap();
    assert_eq!(result.compatibility, Compatibility::FixtureMatch);
    assert!(result.valid && !result.tested);
    x["inventory"]["resources"] = json!([]);
    assert_eq!(
        check(&c, &x).unwrap().compatibility,
        Compatibility::Missing(vec!["resource:fixture".into()])
    );
    x["inventory"]["complete"] = json!(false);
    assert_eq!(check(&c, &x).unwrap().compatibility, Compatibility::Unknown);
    x["event"] = json!("syn");
    assert!(check(&c, &x).is_err());
    x["event"] = json!("data");
    x["transport"] = json!("udp");
    assert!(check(&c, &x).is_err());
    x["arguments"][0]["value"] = json!([2, 2]);
    x["arguments"][1]["value"] = json!(-1);
    assert!(check(&c, &x).is_ok());
}

#[test]
fn strict_position_metadata() {
    let base: Value = serde_json::from_str(BUILTIN_POSITIONS).unwrap();
    for (ptr, value) in [
        ("/schema", json!(2)),
        ("/revision", json!("")),
        ("/unit", json!("bits")),
        ("/symbolic_transport", json!("udp")),
        ("/symbolic_transport", json!({"tcp":null})),
        ("/numeric/zero_allowed", json!(true)),
        ("/numeric/max", json!(32767)),
        ("/offset/min", json!(-32769)),
        ("/offset/max", json!(32766)),
        ("/offset", json!([-32768, 32767])),
        ("/markers", json!([])),
        ("/markers/0/id", json!("endhost")),
        ("/markers/0/id", json!("abs")),
        ("/markers/0/id", json!({"host":null})),
        ("/markers/0/name", json!(" ")),
        ("/markers/0/description", json!("")),
        (
            "/markers/0/contexts",
            json!(["http_request", "http_request"]),
        ),
        ("/markers/0/contexts/0", json!({"http_request":null})),
        ("/markers/5/contexts", json!(["client_hello"])),
        ("/markers/6/contexts", json!(["data"])),
        (
            "/markers/7",
            json!(["sniext", "Имя", "Описание", ["client_hello"]]),
        ),
    ] {
        let mut bad = base.clone();
        *bad.pointer_mut(ptr).unwrap() = value;
        assert!(PositionCatalog::load(&bad.to_string()).is_err(), "{ptr}");
    }
    for extra in [r#""i\u0064":"host""#, r#""extra":true"#] {
        let bad = base
            .to_string()
            .replace(r#""id":"host""#, &format!(r#""id":"host",{extra}"#));
        assert!(PositionCatalog::load(&bad).is_err());
    }
    assert!(PositionCatalog::load(&format!("{BUILTIN_POSITIONS}{}", " ".repeat(16384))).is_err());
}
