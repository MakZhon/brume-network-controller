use super::*;
use serde_json::json;

const CHAIN: &[u8] = include_bytes!("../../../../../docs/examples/m3f7a/chain.json");
const PLAIN: &[u8] = include_bytes!("../../../../../docs/examples/m3f7a/plain.json");
const EXTERNAL: &[u8] = include_bytes!("../../../../../docs/examples/m3f7a/external.json");

fn check(c: &Catalog, v: &Value) -> Result<Report> {
    c.check_strategy(&serde_json::to_vec(v).unwrap())
}

#[test]
fn snapshot_round_trip_preserves_omissions_order_and_false() {
    let c = Catalog::embedded().unwrap();
    for bytes in [CHAIN, PLAIN, EXTERNAL] {
        let request = parse(bytes).unwrap();
        let encoded = serde_json::to_vec(&request).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&encoded).unwrap(),
            serde_json::from_slice::<Value>(bytes).unwrap()
        );
        assert_eq!(
            c.check_strategy(bytes).unwrap().json_line().unwrap(),
            c.check_strategy(&encoded).unwrap().json_line().unwrap()
        );
        let snapshot = serde_json::to_value(&request.strategy).unwrap();
        assert!(snapshot.get("inventory").is_none());
    }
}

#[test]
fn catalog_does_not_retain_names_or_evidence() {
    let c = Catalog::embedded().unwrap();
    let first = c.check_strategy(CHAIN).unwrap();
    assert_eq!(first.compatibility, Compatibility::FixtureMatch);
    let mut v: Value = serde_json::from_slice(CHAIN).unwrap();
    v["strategy"]["steps"].as_array_mut().unwrap().remove(0);
    v["inventory"]["resources"] = json!(["sample_copy"]);
    assert_eq!(check(&c, &v).err().unwrap().code, "unknown_step");
    v.as_object_mut().unwrap().remove("inventory");
    v["strategy"]["steps"][0]["inputs"] = json!([{"key":"blob","source":"external"}]);
    assert_eq!(check(&c, &v).unwrap().compatibility, Compatibility::Unknown);
    assert_eq!(
        first.json_line().unwrap(),
        c.check_strategy(CHAIN).unwrap().json_line().unwrap()
    );
}

#[test]
fn custom_resource_fields_and_group_use_same_validator() {
    let custom = json!({"schema":1,"revision":"test","methods":[{
        "id":"sample","function":"sample_fn","name":"Пример","category":"Тест",
        "description":"Только для теста","libraries":["fixture.lua"],
        "transports":["tcp"],"events":["data"],"groups":["direction"],
        "parameters":[{"key":"read","name":"Вход","field":"resource","required":true},
                      {"key":"write","name":"Выход","field":"output_resource"}]
    }]});
    let c = Catalog::load(super::super::BUILTIN, &custom.to_string()).unwrap();
    let mut v: Value = serde_json::from_slice(PLAIN).unwrap();
    v["inventory"] = json!({"release":"fixture","complete":true,"libraries":["fixture.lua"],"loaded_functions":["sample_fn"],"resources":["seed"]});
    v["strategy"]["steps"] = json!([
        {"id":"a","method":"sample","arguments":[{"key":"write","value":"copy"},{"key":"read","value":"seed"}],
         "inputs":[{"key":"read","source":"external"}]},
        {"id":"b","method":"sample","arguments":[{"key":"read","value":"copy"}],
         "inputs":[{"key":"read","source":"step","step_id":"a"}],
         "group_arguments":[{"group":"direction","arguments":[{"key":"dir","value":"out"}]}]}
    ]);
    assert_eq!(
        check(&c, &v).unwrap().compatibility,
        Compatibility::FixtureMatch
    );
    v["strategy"]["steps"][1]["group_arguments"][0]["arguments"][0]["value"] = json!(false);
    assert_eq!(check(&c, &v).err().unwrap().code, "invalid_groups");
    v["strategy"]["steps"][0]["arguments"] = json!([]);
    assert_eq!(check(&c, &v).err().unwrap().code, "invalid_arguments");
}

#[test]
fn serialized_limit_includes_final_newline() {
    let c = Catalog::embedded().unwrap();
    let mut report = c.check_strategy(PLAIN).unwrap();
    let bytes = report.json_line().unwrap();
    assert_eq!(bytes.last(), Some(&b'\n'));
    assert_eq!(encode(&report, bytes.len()).unwrap(), bytes);
    assert_eq!(
        encode(&report, bytes.len() - 1).unwrap_err().code,
        "report_limit"
    );
    report.steps[0].method = "x".repeat(MAX_REPORT);
    assert_eq!(report.json_line().unwrap_err().code, "report_limit");
}

#[test]
fn marker_context_is_local_even_with_opposite_payloads() {
    let c = Catalog::embedded().unwrap();
    let mut v: Value = serde_json::from_slice(PLAIN).unwrap();
    for (i, marker, payload) in [(0, "method", "http_req"), (1, "sniext", "tls_client_hello")] {
        let s = &mut v["strategy"]["steps"][i];
        s["arguments"][0]["value"] = json!([{"marker":marker,"offset":0}]);
        s["group_arguments"] =
            json!([{"group":"payload","arguments":[{"key":"payload","value":[payload]}]}]);
    }
    let report = check(&c, &v).unwrap();
    assert!(
        report
            .steps
            .iter()
            .all(|s| s.warnings.contains(&"message_unknown") && s.symbolic_positions.is_some())
    );
    v["strategy"]["steps"][1]["arguments"][0]["value"][0]["marker"] = json!("method");
    let err = check(&c, &v).err().unwrap();
    assert_eq!((err.code, err.step_number), ("invalid_argument", Some(2)));
}
