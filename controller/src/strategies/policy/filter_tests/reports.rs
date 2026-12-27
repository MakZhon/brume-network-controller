use super::*;

fn explain(c: &Value, q: Value) -> Value {
    let e = load(c).unwrap();
    let bytes = serde_json::to_vec(&q).unwrap();
    let result = serde_json::to_value(e.explain(&bytes).unwrap()).unwrap();
    assert_eq!(result["outcome"], decide(&e, q));
    result
}
fn project(c: &Value) -> Value {
    serde_json::to_value(load(c).unwrap().project()).unwrap()
}
fn changes(a: &Value, b: &Value) -> Value {
    let report = compare(
        &serde_json::to_vec(a).unwrap(),
        &serde_json::to_vec(b).unwrap(),
        &Path::new(ROOT).join("copies"),
    )
    .unwrap();
    serde_json::from_slice::<Value>(&report).unwrap()["changes"].take()
}

mod isolation;

#[test]
fn explain_protocol_and_voice() {
    let mut q = json!({"domain":"r1.googlevideo.com","transport":"udp","port":443});
    let r = explain(&demo(), q.clone());
    assert_eq!(r["trace"][2]["result"], "unavailable");
    assert_eq!(r["trace"][2]["reason"], "protocol");
    q["protocol_pending"] = json!(true);
    let r = explain(&demo(), q.clone());
    assert_eq!(r["trace"][2]["result"], "pending");
    assert!(r["outcome"]["strategy"].is_null());
    q["protocol_pending"] = json!(false);
    q["protocol"] = json!("quic");
    let r = explain(&demo(), q);
    assert_eq!(r["trace"][2]["matched_strategy"]["group"], 3);
    assert_eq!(
        r["trace"][2]["evidence"]["domain"]["source"]["list"],
        "youtube-video"
    );
    let r = explain(&demo(), voice("2001:db8:10::1"));
    assert_eq!(r["trace"][4]["matched_strategy"]["group"], 4);
    assert_eq!(
        r["trace"][4]["evidence"]["network"]["source"]["list"],
        "voice-lab"
    );
}

#[test]
fn exclusion_fallback_pending_and_short_circuit() {
    let mut c = pair(
        json!({"domains":["a.test"]}),
        json!({"networks":["192.0.2.1"]}),
    );
    c["bindings"][0]["priority"] = json!(1);
    c["bindings"][0]["exclude"] =
        json!({"domain_list_ids":["discord-web"],"ip_list_ids":["voice-lab"]});
    let mut q = json!({"ip":"192.0.2.1","transport":"tcp","port":443,"domain_pending":true});
    let r = explain(&c, q.clone());
    assert_eq!(r["outcome"]["decision"], "deferred");
    assert_eq!(r["trace"][1]["reason"], "higher_priority_pending");
    q["domain_pending"] = json!(false);
    q["domain"] = json!("discord.com");
    let r = explain(&c, q.clone());
    assert_eq!(
        r["trace"][0]["exclusion"]["domain"]["source"]["list"],
        "discord-web"
    );
    assert_eq!(r["trace"][1]["reason"], "selected");
    q["domain"] = json!("a.test");
    let r = explain(&c, q.clone());
    assert_eq!(r["trace"][1]["result"], "not_checked");
    assert_eq!(r["trace"][1]["reason"], "lower_priority");
    q["ip"] = json!("192.0.2.17");
    let r = explain(&c, q);
    assert_eq!(
        r["trace"][0]["exclusion"]["network"]["cidr"],
        "192.0.2.16/28"
    );
}

#[test]
fn projection_preserves_pairs_and_shared_actions() {
    let p = project(&demo());
    assert_eq!(p["status"], "incomplete");
    assert_eq!(p["device"], "unverified");
    let rows = &p["profiles"];
    assert_ne!(rows[0]["target"], rows[3]["target"]);
    assert_eq!(rows[0]["group_filter"], rows[3]["group_filter"]);
    assert_eq!(rows[1]["selectors_ref"], rows[2]["selectors_ref"]);
    assert_eq!(rows[2]["checks"]["protocol"]["status"], "unknown");
    assert_eq!(
        rows[4]["group_filter"],
        json!({"status":"exact","group":4,"transport":"udp","port":55000,"copy_id":"demo"})
    );
    for field in ["ipv4", "ipv6", "ipv4_cidr", "ipv6_cidr"] {
        assert_eq!(rows[4]["checks"][field]["status"], "unknown");
    }
    let mut c = demo();
    c["services"][1]["components"][1] = json!({"id":"voice","selectors":[
        {"domains":["a.test"],"networks":["192.0.2.1"]},
        {"domains":["b.test"],"networks":["192.0.2.2"]}]});
    let p = project(&c);
    let row = &p["profiles"][4];
    assert_eq!(row["checks"]["or"]["status"], "unsupported");
    assert_eq!(row["checks"]["and"]["status"], "unknown");
    let arms = &p["selectors"][row["selectors_ref"].as_u64().unwrap() as usize];
    assert_eq!(arms.as_array().unwrap().len(), 2);
    assert_eq!(arms[1]["networks"]["192.0.2.2/32"], "inline");
    for (name, ip) in [("a.test", "192.0.2.2"), ("b.test", "192.0.2.1")] {
        let mut q = voice(ip);
        q["domain"] = json!(name);
        assert_eq!(explain(&c, q)["outcome"]["decision"], "passthrough");
    }
}

#[test]
fn shared_lists_and_normalization() {
    let mut c = demo();
    c["domain_lists"][0]["domains"] = json!(["Googlevideo.COM.", "googlevideo.com"]);
    c["ip_lists"][0]["networks"] = json!(["2001:DB8:10::/64", "192.0.2.16/28", "192.0.2.16/28"]);
    assert_eq!(changes(&demo(), &c), json!([]));
    c["domain_lists"][0]["domains"][1] = json!("extra.test");
    let d = changes(&demo(), &c);
    assert_eq!(d.as_array().unwrap().len(), 2);
    assert_eq!(d[0]["binding_id"], "youtube-video-quic");
    assert_eq!(d[1]["binding_id"], "youtube-video-tcp");
    assert_eq!(d[0]["fields"], json!(["selectors"]));
    let mut c = demo();
    c["ip_lists"][0]["networks"] = json!(["192.0.2.16/28"]);
    let d = changes(&demo(), &c);
    assert_eq!(d.as_array().unwrap().len(), 1);
    assert_eq!(d[0]["binding_id"], "discord-voice");
    assert_eq!(
        explain(&c, voice("2001:db8:10::1"))["outcome"]["decision"],
        "passthrough"
    );
    assert_eq!(
        explain(&c, voice("192.0.2.16"))["outcome"]["decision"],
        "matched"
    );
}

#[test]
fn actions_sources_and_relative_ties() {
    let mut disjoint = demo();
    disjoint["bindings"].as_array_mut().unwrap().swap(0, 3);
    assert_eq!(changes(&demo(), &disjoint), json!([]));
    let mut c = demo();
    c["strategies"][0]["group"] = json!(2);
    let d = changes(&demo(), &c);
    assert_eq!(d.as_array().unwrap().len(), 2);
    for item in d.as_array().unwrap() {
        assert_eq!(item["fields"], json!(["action"]));
    }
    let mut c = demo();
    c["services"][0]["components"][1] = json!({"id":"video","domains":["googlevideo.com"]});
    assert_eq!(
        changes(&demo(), &c)[0]["fields"],
        json!(["selector_sources"])
    );
    let mut a = demo();
    a["bindings"][3]["service_id"] = json!("youtube");
    let mut b = a.clone();
    b["bindings"].as_array_mut().unwrap().swap(0, 3);
    let d = changes(&a, &b);
    assert_eq!(d.as_array().unwrap().len(), 2);
    for row in d.as_array().unwrap() {
        assert_eq!(row["fields"], json!(["warning", "tie_order"]));
    }
    let q = json!({"transport":"tcp","port":443,"domain":"youtube.com"});
    assert_eq!(
        explain(&a, q.clone())["outcome"]["binding_id"],
        "youtube-web"
    );
    let r = explain(&b, q);
    assert_eq!(r["outcome"]["binding_id"], "discord-web");
    assert_eq!(r["outcome"]["equivalent_bindings"], json!(["youtube-web"]));
}

#[test]
fn trace_and_diff_at_binding_limit() {
    let mut c = demo();
    c["bindings"] = Value::Array(
        (0..256)
            .map(|i| {
                let mut b = c["bindings"][4].clone();
                b["priority"] = json!(i);
                b["id"] = json!(format!("v{i}"));
                b
            })
            .collect(),
    );
    let r = explain(&c, voice("192.0.2.17"));
    assert_eq!(r["trace"].as_array().unwrap().len(), 256);
    assert_eq!(r["trace"][255]["result"], "not_checked");
    let mut empty = c.clone();
    empty["bindings"] = json!([]);
    assert_eq!(changes(&empty, &c).as_array().unwrap().len(), 256);
    assert_eq!(changes(&c, &empty)[0]["fields"], json!(["left_active"]));
    assert_eq!(project(&c)["selectors"].as_array().unwrap().len(), 1);
}

#[test]
fn order_can_change_a_deferred_candidate_without_changing_coverage() {
    let a = demo();
    let mut b = a.clone();
    b["bindings"].as_array_mut().unwrap().swap(0, 3);
    let pending = json!({"transport":"tcp","port":443,"domain_pending":true});
    for (c, id) in [(&a, "youtube-web"), (&b, "discord-web")] {
        let q = explain(c, pending.clone());
        assert_eq!(q["outcome"]["decision"], "deferred");
        assert_eq!(q["outcome"]["binding_id"], id);
        assert!(q["outcome"]["strategy"].is_null());
    }
    let known = json!({"transport":"tcp","port":443,"domain":"discord.com"});
    assert_eq!(
        explain(&a, known.clone())["outcome"],
        explain(&b, known)["outcome"]
    );
    let report = |x: &Value, y: &Value| {
        let data = compare(
            &serde_json::to_vec(x).unwrap(),
            &serde_json::to_vec(y).unwrap(),
            &Path::new(ROOT).join("copies"),
        )
        .unwrap();
        serde_json::from_slice::<Value>(&data).unwrap()
    };
    let d = report(&a, &b);
    assert_eq!(d["changes"], json!([]));
    assert_eq!(
        d["evaluation_order"],
        json!([{
            "transport":"tcp","port":443,"priority":100,
            "before":["youtube-web","youtube-video-tcp","discord-web"],
            "after":["discord-web","youtube-video-tcp","youtube-web"]
        }])
    );
    // A different transport or a new binding cannot reorder surviving peers.
    let mut c = a.clone();
    c["bindings"].as_array_mut().unwrap().swap(1, 2);
    assert!(report(&a, &c).get("evaluation_order").is_none());
    c["bindings"].as_array_mut().unwrap().remove(0);
    assert!(report(&a, &c).get("evaluation_order").is_none());
    assert!(report(&c, &a).get("evaluation_order").is_none());
}
