use super::*;
use serde_json::{Value, json};

mod reports;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/examples/m3f2");

fn demo() -> Value {
    serde_json::from_str(include_str!("../../../../docs/examples/m3f2/demo.json")).unwrap()
}
fn load(catalog: &Value) -> Result<Engine, Error> {
    compile(
        &serde_json::to_vec(catalog).unwrap(),
        &Path::new(ROOT).join("copies"),
    )
}
fn decide(engine: &Engine, q: Value) -> Value {
    serde_json::to_value(engine.decide(&serde_json::to_vec(&q).unwrap()).unwrap()).unwrap()
}
#[test]
fn independent_scenarios() {
    let engine = load(&demo()).unwrap();
    assert!(engine.warnings.is_empty());
    for (input, expected) in [
        (
            include_bytes!("../../../../docs/examples/m3f2/youtube.json").as_slice(),
            "youtube-video-quic",
        ),
        (
            include_bytes!("../../../../docs/examples/m3f2/discord.json").as_slice(),
            "discord-voice",
        ),
    ] {
        let d = engine.decide(input).unwrap();
        assert_eq!(d.binding_id.unwrap().0, expected);
    }
}

fn tcp() -> Value {
    json!({"transport":"tcp","port":443})
}
fn voice(ip: &str) -> Value {
    json!({"transport":"udp","port":55000,"ip":ip})
}

// Keep two different TCP actions, with independently controlled targets.
fn pair(a: Value, b: Value) -> Value {
    let mut catalog = demo();
    catalog["bindings"].as_array_mut().unwrap().truncate(2);
    catalog["services"][0]["components"] = json!([
        {"id":"web","selectors":[a]}, {"id":"video","selectors":[b]}
    ]);
    catalog
}

#[test]
fn domain_boundaries_and_no_inheritance_on_a_shared_ip() {
    let engine = load(&demo()).unwrap();
    for ip in ["203.0.113.8", "2001:db8::42"] {
        for (name, id) in [
            ("GOOGLEVIDEO.com.", "youtube-video-tcp"),
            ("r1.v.googlevideo.com", "youtube-video-tcp"),
            ("youtube.com", "youtube-web"),
            ("notyoutube.com", ""),
            ("another.example", ""),
            ("cdn.discord.com.", "discord-web"),
            ("discord.gg", "discord-web"),
            ("api.discord.gg", ""),
        ] {
            let d = decide(
                &engine,
                json!({"transport":"tcp","port":443,"domain":name,"ip":ip}),
            );
            assert_eq!(d["binding_id"].as_str().unwrap_or_default(), id, "{name}");
            if id == "youtube-video-tcp" {
                assert_eq!(d["evidence"]["domain"]["source"]["list"], "youtube-video");
            }
        }
    }
    assert_eq!(decide(&engine, tcp())["decision"], "passthrough");
    let mut q = tcp();
    q["domain"] = json!("discord.com");
    assert_eq!(decide(&engine, q)["service_id"], "discord");
}

#[test]
fn voice_boundaries_hosts_neighbors_and_wrong_filters() {
    let engine = load(&demo()).unwrap();
    for ip in [
        "192.0.2.16",
        "192.0.2.31",
        "2001:db8:10::1",
        "2001:db8:10:0:ffff:ffff:ffff:ffff",
    ] {
        let result = decide(&engine, voice(ip));
        assert_eq!(result["binding_id"], "discord-voice");
        assert_eq!(result["strategy"]["group"], 4);
        assert_eq!(result["evidence"]["network"]["source"]["list"], "voice-lab");
    }
    for ip in ["198.51.100.7", "2001:db8:20::7"] {
        let hit = decide(&engine, voice(ip));
        assert_eq!(hit["evidence"]["network"]["source"], "inline");
    }
    for ip in [
        "192.0.2.15",
        "192.0.2.32",
        "2001:db8:11::1",
        "198.51.100.6",
        "198.51.100.8",
        "2001:db8:20::6",
        "2001:db8:20::8",
        "203.0.113.1",
        "::ffff:192.0.2.18",
    ] {
        assert_eq!(
            decide(&engine, voice(ip))["decision"],
            "passthrough",
            "{ip}"
        );
    }
    for (field, value) in [("port", json!(55001)), ("transport", json!("tcp"))] {
        let mut q = voice("192.0.2.20");
        q[field] = value;
        assert_eq!(decide(&engine, q)["decision"], "passthrough");
    }
}

#[test]
fn named_and_inline_values_merge_deduplicate_and_preserve_sources() {
    let mut c = demo();
    let web = &mut c["services"][1]["components"][0];
    web["domains"] = json!(["DISCORD.com.", "other.example"]);
    web["domain_list_ids"] = json!(["discord-web", "discord-web"]);
    c["ip_lists"][0]["networks"] =
        json!(["192.0.2.16/28", "198.51.100.7/32", "2001:db8:20::7/128"]);
    let e = load(&c).unwrap();
    assert_eq!(e.rows[3].selectors[0].len(), 3);
    assert_eq!(e.rows[4].selectors[0].len(), 3);
    assert_eq!(
        decide(&e, voice("198.51.100.7"))["evidence"]["network"]["source"],
        "inline"
    );
    assert_eq!(
        decide(&e, voice("192.0.2.17"))["evidence"]["network"]["source"]["list"],
        "voice-lab"
    );
}

#[test]
fn selector_and_or_pending_and_final_observations() {
    let mut c = demo();
    c["services"][1]["components"][1] = json!({"id":"voice","selectors":[
        {"domains":["voice.example"], "networks":["192.0.2.0/24"]},
        {"networks":["198.51.100.7"]}]});
    let e = load(&c).unwrap();
    let mut q = voice("192.0.2.2");
    assert_eq!(decide(&e, q.clone())["decision"], "passthrough");
    q["domain_pending"] = json!(true);
    assert_eq!(decide(&e, q.clone())["decision"], "deferred");
    q["ip"] = json!("203.0.113.5");
    assert_eq!(decide(&e, q.clone())["decision"], "passthrough");
    q["ip"] = json!("198.51.100.7");
    assert_eq!(decide(&e, q.clone())["evidence"]["selector"], 2);
    q["domain_pending"] = json!(false);
    q["domain"] = json!("voice.example");
    q["ip"] = json!("203.0.113.5");
    assert_eq!(decide(&e, q.clone())["decision"], "passthrough");
    q["ip"] = json!("192.0.2.2");
    assert_eq!(decide(&e, q.clone())["evidence"]["selector"], 1);
    q["domain"] = json!("other.example");
    assert_eq!(decide(&e, q)["decision"], "passthrough");
}

#[test]
fn pending_only_blocks_a_lower_priority_choice_and_exclusions_are_local() {
    let mut c = pair(
        json!({"domains":["example.org"]}),
        json!({"networks":["192.0.2.1"]}),
    );
    c["bindings"][0]["priority"] = json!(10);
    let e = load(&c).unwrap();
    let mut q = json!({"transport":"tcp","port":443,"ip":"192.0.2.1"});
    assert_eq!(decide(&e, q.clone())["binding_id"], "youtube-video-tcp");
    q["domain_pending"] = json!(true);
    assert_eq!(decide(&e, q.clone())["decision"], "deferred");
    c["bindings"][0]["priority"] = json!(200);
    let e = load(&c).unwrap();
    assert_eq!(decide(&e, q.clone())["binding_id"], "youtube-video-tcp");
    c["bindings"][1]["exclude"] = json!({"domains":["private.example.org"]});
    let e = load(&c).unwrap();
    let deferred = decide(&e, q.clone());
    assert_eq!(deferred["decision"], "deferred");
    assert_eq!(deferred["reason"], "domain_exclusion");
    q["domain_pending"] = json!(false);
    assert_eq!(decide(&e, q.clone())["decision"], "passthrough");
    q["domain"] = json!("private.example.org");
    assert_eq!(decide(&e, q.clone())["binding_id"], "youtube-web");
    q["domain"] = json!("www.example.org");
    assert_eq!(decide(&e, q)["binding_id"], "youtube-video-tcp");
}

#[test]
fn explicit_protocol_is_required_and_never_guessed() {
    let e = load(&demo()).unwrap();
    let mut q = json!({"transport":"udp","port":443,"domain":"googlevideo.com"});
    assert_eq!(decide(&e, q.clone())["decision"], "passthrough");
    q["protocol_pending"] = json!(true);
    assert_eq!(decide(&e, q)["decision"], "deferred");
    let mut c = pair(
        json!({"domains":["example.org"]}),
        json!({"domains":["example.org"]}),
    );
    c["bindings"][0]["filter"]["protocol"] = json!("http");
    c["bindings"][1]["filter"]["protocol"] = json!("tls");
    let e = load(&c).unwrap();
    for (p, group) in [("http", 1), ("tls", 2)] {
        let d = decide(
            &e,
            json!({"transport":"tcp","port":443,"domain":"example.org","protocol":p}),
        );
        assert_eq!(d["strategy"]["group"], group);
    }
    c["bindings"][1]["filter"]["protocol"] = json!("quic");
    assert!(load(&c).is_err());
}

#[test]
fn conflict_witnesses_respect_both_axes_and_local_exclusions() {
    for (a, b, field, value) in [
        (
            json!({"networks":["192.0.2.0/24"]}),
            json!({"networks":["192.0.2.16/28"]}),
            "ip",
            "192.0.2.16",
        ),
        (
            json!({"networks":["2001:db8::/32"]}),
            json!({"networks":["2001:db8:10::/64"]}),
            "ip",
            "2001:db8:10::",
        ),
        (
            json!({"domains":["example.org"]}),
            json!({"domains":[{"exact":"a.example.org"}]}),
            "domain",
            "a.example.org",
        ),
        (
            json!({"domains":["example.org"]}),
            json!({"networks":["192.0.2.1"]}),
            "ip",
            "192.0.2.1",
        ),
    ] {
        let mut c = pair(a, b.clone());
        let Err(Error::Conflict(left, right, sample)) = load(&c) else {
            panic!("missing conflict")
        };
        assert_eq!(
            (left.as_str(), right.as_str()),
            ("youtube-web", "youtube-video-tcp")
        );
        let q: Value = serde_json::from_str(&sample).unwrap();
        assert_eq!(q[field], value);
        for i in 0..2 {
            c["bindings"][i]["enabled"] = json!(false);
            assert_eq!(decide(&load(&c).unwrap(), q.clone())["decision"], "matched");
            c["bindings"][i]["enabled"] = json!(true);
        }
        c["bindings"][0]["exclude"] = b;
        assert!(load(&c).is_ok());
    }
}

#[test]
fn exact_exclusion_leaves_children_and_subnet_exclusion_leaves_neighbors() {
    let mut c = pair(
        json!({"domains":["x.example"]}),
        json!({"domains":["x.example"]}),
    );
    c["bindings"][0]["exclude"] = json!({"domains":[{"exact":"x.example"}]});
    let Err(Error::Conflict(_, _, sample)) = load(&c) else {
        panic!()
    };
    assert!(sample.contains(".x.example"));
    let mut c = pair(
        json!({"networks":["192.0.2.0/24"]}),
        json!({"networks":["192.0.2.16/28"]}),
    );
    c["bindings"][0]["exclude"] = json!({"networks":["192.0.2.16/29"]});
    assert!(matches!(load(&c), Err(Error::Conflict(_,_,s)) if s.contains("192.0.2.24")));
}

#[test]
fn shadowing_by_union_equivalent_actions_and_disabled_validation() {
    let mut c = pair(
        json!({"networks":["192.0.2.0/25"]}),
        json!({"networks":["192.0.2.0/24"]}),
    );
    c["bindings"][1]["priority"] = json!(110);
    assert!(load(&c).unwrap().warnings.is_empty());
    c["services"][0]["components"][0]["selectors"]
        .as_array_mut()
        .unwrap()
        .push(json!({"networks":["192.0.2.128/25"]}));
    let e = load(&c).unwrap();
    assert!(e.warnings[0].contains("youtube-video-tcp: fully shadowed"));
    c["bindings"][0]["exclude"] = json!({"networks":["192.0.2.3"]});
    assert!(load(&c).unwrap().warnings.is_empty());
    c["bindings"][1]["priority"] = json!(100);
    c["bindings"][1]["strategy_id"] = json!("web");
    let e = load(&c).unwrap();
    let q = json!({"transport":"tcp","port":443,"ip":"192.0.2.4"});
    let d = decide(&e, q);
    assert_eq!(d["binding_id"], "youtube-web");
    assert_eq!(d["equivalent_bindings"], json!(["youtube-video-tcp"]));
    c["bindings"][1]["enabled"] = json!(false);
    c["bindings"][1]["exclude"] = json!({"ip_list_ids":["unknown"]});
    assert!(load(&c).is_err());
}

#[test]
fn strict_lists_targets_and_input() {
    for (path, value) in [
        ("/domain_lists/1/id", json!("youtube-video")),
        ("/domain_lists/1/domains", json!([])),
        ("/ip_lists/0/networks", json!([])),
        ("/services/1/components/1/ip_list_ids", json!(["oops"])),
        ("/services/0/components/1/domain_list_ids", json!(["oops"])),
        (
            "/services/1/components/0",
            json!({"id":"web","selectors":[]}),
        ),
        (
            "/services/1/components/0",
            json!({"id":"web","selectors":[{}]}),
        ),
        (
            "/services/1/components/0",
            json!({"id":"web","domains":[],"selectors":[{"domains":["x.example"]}]}),
        ),
        (
            "/services/1/components/0",
            json!({"id":"web","selectors":[{"domains":["a.b"],"extra":1}]}),
        ),
        (
            "/services/1/components/0",
            json!({"id":"web","domains":[{"exact":"a.b","suffix":"x.y"}]}),
        ),
        (
            "/services/1/components/0",
            json!({"id":"web","domains":[{"suffix":null}]}),
        ),
        (
            "/ip_lists/0",
            json!({"id":"voice-lab","ip_list_ids":["voice-lab"]}),
        ),
        (
            "/bindings/0/filter",
            json!({"transport":"tcp","ports":[443,80]}),
        ),
        (
            "/bindings/0/filter",
            json!({"transport":"tcp","ports":["443-444"]}),
        ),
        (
            "/bindings/0/filter",
            json!({"transport":"tcp","ports":[443],"port":443}),
        ),
        (
            "/bindings/0/filter",
            json!({"transport":"tcp","port":443,"protocol":null}),
        ),
    ] {
        let mut c = demo();
        *c.pointer_mut(path).unwrap() = value.clone();
        assert!(load(&c).is_err(), "{path} {value}");
    }
    let mut c = demo();
    c["bindings"][0]["filter"] = json!({"transport":"tcp","ports":[443,"443-443"]});
    let e = load(&c).unwrap();
    for edit in [
        json!({"domain_pending":true,"domain":"a.b"}),
        json!({"ip":"::1/64"}),
        json!({"domain":"*.x.example"}),
        json!({"ip":null}),
        json!({"extra":false}),
        json!({"protocol":"quic"}),
    ] {
        let mut q = tcp();
        q.as_object_mut()
            .unwrap()
            .extend(edit.as_object().unwrap().clone());
        assert!(e.decide(&serde_json::to_vec(&q).unwrap()).is_err());
    }
    assert!(matches!(e.decide(&[0; 4097]), Err(Error::Limit)));
}

#[test]
fn cidr_validation_and_canonical_hints() {
    for raw in [
        "0.0.0.0/0",
        "::/0",
        "::/129",
        "192.0.2.0/33",
        "::/-1",
        "::/+1",
        "foo",
        "192.0.2.3/",
        "::1/64/128",
    ] {
        assert!(targets::Network::parse(raw).is_err(), "{raw}");
    }
    for (bad, hint) in [
        ("192.0.2.17/28", "192.0.2.16/28"),
        ("2001:db8::1/64", "2001:db8::/64"),
    ] {
        assert!(
            targets::Network::parse(bad)
                .unwrap_err()
                .to_string()
                .contains(hint)
        );
    }
    let mut c = demo();
    c["ip_lists"][0]["networks"] = json!(["0.0.0.0/1", "128.0.0.0/1"]);
    assert!(load(&c).is_err());
}

#[test]
fn bounded_expansion_and_legacy_contract() {
    let mut c = demo();
    c["domain_lists"][0]["domains"] =
        json!((0..1024).map(|i| format!("{i}.test")).collect::<Vec<_>>());
    c["services"][0]["components"][1]["domain_list_ids"] = json!(vec!["youtube-video"; 33]);
    assert!(matches!(load(&c), Err(Error::Limit)));
    let old = include_bytes!("../../../../docs/examples/m3f/demo.json");
    let dir = Path::new(ROOT).join("../m3a");
    let rows = serde_json::to_value(preview(old, &dir).unwrap()).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 4);
    assert_eq!(rows[0].as_object().unwrap().len(), 7);
    assert_eq!(rows[0]["filter"], json!({"transport":"tcp","port":443}));
    assert_eq!(rows[0]["domains"], json!(["youtu.be", "youtube.com"]));
}

#[test]
fn limits_cover_active_rules_selectors_and_implicit_global_networks() {
    let mut c = demo();
    let mut binding = c["bindings"][0].clone();
    c["bindings"] = json!(
        (0..257)
            .map(|i| {
                binding["id"] = json!(i.to_string());
                binding.clone()
            })
            .collect::<Vec<_>>()
    );
    assert!(matches!(load(&c), Err(Error::Limit)));
    c["bindings"].as_array_mut().unwrap().truncate(1);
    c["services"][0]["components"][0] = json!({"id":"web","selectors":
        vec![json!({"domains":["a.example"]}); 513]});
    assert!(matches!(load(&c), Err(Error::Limit)));
    c["services"][0]["components"][0]["selectors"] = json!([
        {"networks":["::/1"]},{"networks":["8000::/1"]}
    ]);
    assert!(matches!(load(&c), Err(Error::Target(_))));
}

#[test]
fn disjoint_address_families_and_final_network_exclusions() {
    let mut c = pair(
        json!({"networks":["255.255.255.255"]}),
        json!({"networks":["::"]}),
    );
    assert!(load(&c).unwrap().warnings.is_empty());
    c["services"][0]["components"][0]["selectors"] = json!([{"domains":["example.org"]}]);
    c["bindings"][0]["exclude"] = json!({"networks":["::"]});
    let e = load(&c).unwrap();
    let mut q = json!({"transport":"tcp","port":443,"domain":"example.org"});
    assert_eq!(
        decide(&e, q.clone())["reason"],
        "network_exclusion_unresolved"
    );
    q["ip_pending"] = json!(true);
    assert_eq!(decide(&e, q.clone())["decision"], "deferred");
    q["ip_pending"] = json!(false);
    q["ip"] = json!("::");
    assert_eq!(decide(&e, q.clone())["binding_id"], "youtube-video-tcp");
    q["ip"] = json!("::1");
    assert_eq!(decide(&e, q)["binding_id"], "youtube-web");
}

#[test]
fn exclusion_covers_all_arms_and_does_not_defer_an_impossible_rule() {
    let mut c = pair(
        json!({"domains":["x.example"]}),
        json!({"networks":["192.0.2.1"]}),
    );
    c["bindings"][0]["priority"] = json!(1);
    c["bindings"][0]["exclude"] = json!({"domains":["x.example","y.example"]});
    c["services"][0]["components"][0]["selectors"]
        .as_array_mut()
        .unwrap()
        .push(json!({"domains":["y.example"]}));
    let e = load(&c).unwrap();
    assert!(
        e.warnings
            .iter()
            .any(|w| w.contains("empty after exclusions"))
    );
    let q = json!({"transport":"tcp","port":443,"ip":"192.0.2.1","domain_pending":true});
    assert_eq!(decide(&e, q)["binding_id"], "youtube-video-tcp");
}

#[test]
fn several_earlier_bindings_can_jointly_shadow_one_rule() {
    let mut c = pair(
        json!({"networks":["192.0.2.0/25"]}),
        json!({"networks":["192.0.2.0/24"]}),
    );
    c["bindings"][1]["priority"] = json!(200);
    c["services"][1]["components"][0] = json!({"id":"web","networks":["192.0.2.128/25"]});
    c["bindings"]
        .as_array_mut()
        .unwrap()
        .push(demo()["bindings"][3].clone());
    let engine = load(&c).unwrap();
    assert_eq!(
        engine.warnings,
        ["youtube-video-tcp: fully shadowed by earlier bindings"]
    );
    c["bindings"][2]["enabled"] = json!(false);
    assert!(load(&c).unwrap().warnings.is_empty());
}

#[test]
fn explicitly_empty_axis_must_not_widen_a_target() {
    for bad in [
        json!({"domains":[], "networks":["192.0.2.1"]}),
        json!({"domain_list_ids":[], "ip_list_ids":["voice-lab"]}),
        json!({"domains":["a.test"], "networks":[]}),
        json!({"domain_list_ids":["discord-web"], "ip_list_ids":[]}),
    ] {
        let mut c = demo();
        let mut flat = bad.clone();
        flat["id"] = json!("voice");
        c["services"][1]["components"][1] = flat;
        assert!(matches!(load(&c), Err(Error::Target(_))), "{bad}");
        c["services"][1]["components"][1] = json!({"id":"voice","selectors":[bad]});
        assert!(matches!(load(&c), Err(Error::Target(_))));
        let mut c = demo();
        c["bindings"][4]["exclude"] = bad;
        assert!(matches!(load(&c), Err(Error::Target(_))));
    }
    // An empty inline source is fine if the named list supplies the same axis.
    let mut c = demo();
    c["services"][1]["components"][1]["networks"] = json!([]);
    let engine = load(&c).unwrap();
    assert_eq!(decide(&engine, voice("192.0.2.17"))["decision"], "matched");
}

#[test]
fn many_alternatives_share_the_same_network_exclusions() {
    let mut c = demo();
    // 512 different combinations of 10 names yield a small finite set of classes.
    let arms: Vec<_> = (0..512)
        .map(|i| {
            let mut domains = vec!["common.test".to_string()];
            for bit in 0..9 {
                if i & (1 << bit) != 0 {
                    domains.push(format!("h{bit}.test"));
                }
            }
            json!({"domains":domains})
        })
        .collect();
    c["services"][1]["components"][1] = json!({"id":"voice","selectors":arms});
    c["bindings"] = json!([c["bindings"][4]]);
    c["bindings"][0]["exclude"] = json!({"networks":(0..4200)
        .map(|i| format!("2001:db8::{:x}", 2*i+1)).collect::<Vec<_>>()});
    let engine = load(&c).unwrap();
    for (ip, expected) in [
        ("2001:db8::1", "passthrough"),
        ("2001:db8::2", "matched"),
        ("192.0.2.1", "matched"),
    ] {
        let mut q = voice(ip);
        q["domain"] = json!("h8.test");
        assert_eq!(decide(&engine, q)["decision"], expected);
    }
    assert_eq!(
        decide(
            &engine,
            json!({"transport":"udp","port":55000,"domain":"h8.test"})
        )["reason"],
        "network_exclusion_unresolved"
    );
}
