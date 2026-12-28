use super::*;
use groups::{BUILTIN_GROUPS, GroupCatalog};

// Independent transcription of the owner's 2026-12-28 table. A leading !
// marks a documented field for which no value is accepted.
const SHARED: &[(&str, &str, usize)] = &[
    ("direction", "dir", 21),
    ("payload", "payload", 11),
    (
        "fooling",
        "ip_ttl ip6_ttl ip_autottl ip6_autottl ip6_hopbyhop ip6_hopbyhop2 ip6_destopt ip6_destopt2 ip6_routing ip6_ah tcp_seq tcp_ack tcp_ts tcp_md5 tcp_ts_up tcp_nop_del tcp_flags_set tcp_flags_unset !fool",
        13,
    ),
    ("ip_id", "ip_id ip_id_conn", 12),
    ("rawsend", "repeats ifout fwmark", 14),
    ("reconstruct", "badsum", 14),
    (
        "ipfrag",
        "ipfrag ipfrag_disorder ipfrag_pos_tcp ipfrag_pos_udp ipfrag_next !ipfrag_pos_icmp !ipfrag_pos",
        11,
    ),
];

fn group(name: &str, key: &str, value: Value) -> Value {
    json!({"group":name,"arguments":[{"key":key,"value":value}]})
}

#[test]
fn independent_group_inventory_and_method_matrix() {
    let c = Catalog::embedded().unwrap();
    let list = serde_json::to_value(&c).unwrap();
    assert_eq!(list["builtin_revision"], "bnc-2026-12-28.2");
    let groups = list["group_catalog"]["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 7);
    let mut fields = (0, 0);
    let mut links = (0, 0);
    for (i, &(name, keys, expected)) in SHARED.iter().enumerate() {
        let entry = groups.iter().find(|g| g["id"] == name).unwrap();
        let params = entry["parameters"].as_array().unwrap();
        assert_eq!(params.len(), keys.split_whitespace().count());
        for token in keys.split_whitespace() {
            let key = token.trim_start_matches('!');
            let p = params.iter().find(|p| p["key"] == key).unwrap();
            for label in ["name", "description"] {
                assert!(
                    p[label]
                        .as_str()
                        .unwrap()
                        .chars()
                        .any(|ch| ('А'..='я').contains(&ch))
                );
            }
            let blocked = p["field"]["unsupported"].is_string();
            assert_eq!(blocked, token.starts_with('!'), "{key}");
            if blocked {
                fields.1 += 1;
            } else {
                fields.0 += 1;
            }
        }
        let mut count = 0;
        for (index, &(m, _, declared, event)) in REFERENCE.iter().enumerate() {
            assert_eq!(list["methods"][index]["id"], m);
            let args = match m {
                "fake" | "tls_client_hello_clone" => json!([{"key":"blob","value":"sample"}]),
                "tcpseg" => json!([{"key":"pos","value":[1,2]}]),
                _ => json!([]),
            };
            let mut request = call(m, event, args);
            let base = check(&c, &request).unwrap();
            assert!(base.checked_groups.is_empty());
            let payload = match event {
                "client_hello" => "tls_client_hello",
                "dht" => "dht",
                _ if m == "udplen" => "quic_initial",
                _ => "http_req",
            };
            let sample = match name {
                "direction" => group(name, "dir", json!("out")),
                "payload" => group(name, "payload", json!([payload])),
                "fooling" => group(name, "ip_ttl", json!(1)),
                "ip_id" => group(name, "ip_id", json!("seq")),
                "rawsend" => group(name, "repeats", json!(1)),
                "reconstruct" => group(name, "badsum", json!(false)),
                "ipfrag" => group(name, "ipfrag", json!("ipfrag2")),
                _ => unreachable!(),
            };
            request["group_arguments"] = json!([sample]);
            let result = check(&c, &request);
            if declared
                .replace("rr", "rc")
                .contains(['d', 'p', 'f', 'I', 'r', 'c', 'F'][i])
            {
                let r = result.unwrap();
                assert!(r.valid && !r.tested && r.checked_groups.contains_key(name));
                assert_eq!(r.checked, base.checked);
                assert!(!r.declared_groups_only.iter().any(|g| g == name));
                links.0 += 1;
                count += 1;
            } else {
                assert_eq!(
                    result.unwrap_err(),
                    format!("{name}: group not declared"),
                    "{m}"
                );
                links.1 += 1;
            }
        }
        assert_eq!(count, expected, "{name}");
    }
    assert_eq!(links, (96, 86));
    assert_eq!(fields, (31, 3));
}

#[test]
fn strict_group_catalog_and_custom_collisions() {
    let original: Value = serde_json::from_str(BUILTIN_GROUPS).unwrap();
    for (path, v) in [
        ("/schema", json!(2)),
        ("/revision", json!("")),
        ("/groups", json!([])),
        ("/groups/1/id", json!("direction")),
        ("/groups/1/id", json!("unknown")),
        ("/groups/0/name", json!(" ")),
        ("/groups/0/parameters", json!([])),
        ("/groups/0/parameters/0", json!(["dir", "Поле", "Описание"])),
        ("/groups/0/parameters/0/description", json!(null)),
        ("/groups/0/parameters/0/name", json!("")),
        ("/groups/2/parameters/1/key", json!("ip_ttl")),
        ("/groups/2/parameters/0/key", json!("missing")),
    ] {
        let mut bad = original.clone();
        *bad.pointer_mut(path).unwrap() = v;
        assert!(GroupCatalog::load(&bad.to_string()).is_err(), "{path}");
    }
    for addition in [
        r#""k\u0065y":"dir""#,
        r#""field":"flag""#,
        r#""rule":null"#,
        r#""dependency":{"exclusive":"missing"}"#,
    ] {
        let bad = original
            .to_string()
            .replace(r#""key":"dir""#, &format!(r#""key":"dir",{addition}"#));
        assert!(GroupCatalog::load(&bad).is_err(), "{addition}");
    }
    assert!(GroupCatalog::load(&format!("{BUILTIN_GROUPS}{}", " ".repeat(65536))).is_err());
    let mut custom = json!({"schema":1,"revision":"custom","methods":[{
        "id":"sample","function":"sample","name":"Пример","description":"Тест","category":"Тест",
        "libraries":["test.lua"],"transports":["tcp"],"events":[],"groups":["direction"],
        "parameters":[{"key":"own","name":"Поле","field":"flag"}]
    }]});
    let c = Catalog::load(BUILTIN, &custom.to_string()).unwrap();
    let mut request = call("sample", "data", json!([{"key":"own","value":false}]));
    request["group_arguments"] = json!([group("direction", "dir", json!("any"))]);
    let result = check(&c, &request).unwrap();
    assert_eq!(result.checked_groups["direction"], ["dir"]);
    assert_eq!(result.checked, ["own"]);
    custom["methods"][0]["parameters"][0]["key"] = json!("dir");
    assert!(Catalog::load(BUILTIN, &custom.to_string()).is_err());
    custom["methods"][0]["parameters"] = json!([]);
    custom["group_catalog"] = original;
    assert!(Catalog::load(BUILTIN, &custom.to_string()).is_err());
}

#[test]
fn groups_are_per_call_and_inventory_is_independent() {
    let c = Catalog::embedded().unwrap();
    let mut input = call("fake", "data", json!([{"key":"blob","value":"sample"}]));
    let base = check(&c, &input).unwrap();
    input["group_arguments"] = json!([]);
    assert_eq!(
        check(&c, &input).unwrap().declared_groups_only,
        base.declared_groups_only
    );
    input["group_arguments"] = json!([
        group("ipfrag", "ipfrag", json!("ipfrag2")),
        group("rawsend", "fwmark", json!(4294967295_u32)),
        group("reconstruct", "badsum", json!(false)),
        group("ip_id", "ip_id_conn", json!(false)),
        group("direction", "dir", json!("in")),
        group("payload", "payload", json!(["http_req"])),
        group("fooling", "tcp_md5", json!(false))
    ]);
    let report = |x: &Value| {
        let r = check(&c, x).unwrap();
        assert!(r.valid && !r.tested && r.declared_groups_only.is_empty());
        assert_eq!(r.checked, ["blob"]);
        assert_eq!(r.checked_groups.len(), 7);
        r.compatibility
    };
    assert_eq!(report(&input), Compatibility::Unknown);
    input["inventory"] = json!({"release":"demo","complete":true,"libraries":["zapret-lib.lua","zapret-antidpi.lua"],"loaded_functions":["fake"]});
    assert_eq!(report(&input), Compatibility::Unknown);
    input["inventory"]["resources"] = json!([]);
    assert_eq!(
        report(&input),
        Compatibility::Missing(vec!["resource:sample".into()])
    );
    input["inventory"]["resources"] = json!(["sample"]);
    assert_eq!(report(&input), Compatibility::FixtureMatch);
    input["arguments"] = json!([]);
    assert_eq!(check(&c, &input).unwrap_err(), "required: blob");
    input["arguments"] = json!([{"key":"blob","value":"sample"}]);
    input.as_object_mut().unwrap().remove("group_arguments");
    let after = check(&c, &input).unwrap();
    assert!(after.checked_groups.is_empty());
    assert_eq!(after.declared_groups_only, base.declared_groups_only);
}
