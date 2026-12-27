//! Independent edits. Compare affected IDs and decisions, not pool offsets or traces.
use super::*;

fn check_diff(a: &Value, b: &Value, ids: &[&str]) {
    let d = changes(a, b);
    let actual: Vec<_> = d
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["binding_id"].as_str().unwrap())
        .collect();
    assert_eq!(actual, ids);
}

fn expect(engine: &Engine, request: Value, id: Option<&str>) {
    let outcome = decide(engine, request.clone());
    assert_eq!(outcome["binding_id"], json!(id), "{request}");
    assert_eq!(
        outcome["decision"],
        if id.is_some() {
            "matched"
        } else {
            "passthrough"
        },
        "{request}"
    );
    if id.is_none() {
        assert!(outcome["strategy"].is_null(), "{request}");
    }
}

fn video(domain: &str, quic: bool) -> Value {
    if quic {
        json!({"transport":"udp","port":443,"protocol":"quic","domain":domain})
    } else {
        json!({"transport":"tcp","port":443,"domain":domain})
    }
}

#[test]
fn m3f5_shared_list_then_tcp_only_exclusion() {
    let a = demo();
    let mut b = a.clone();
    b["domain_lists"][0]["domains"]
        .as_array_mut()
        .unwrap()
        .push(json!("extra.test"));
    let before = load(&a).unwrap();
    let shared = load(&b).unwrap();
    check_diff(&a, &b, &["youtube-video-quic", "youtube-video-tcp"]);
    for change in changes(&a, &b).as_array().unwrap() {
        assert_eq!(change["fields"], json!(["selectors"]));
    }
    let mut c = b.clone();
    c["bindings"][1]["exclude"] = json!({"domains":["extra.test"],"networks":["192.0.2.16/28"]});
    check_diff(&b, &c, &["youtube-video-tcp"]);
    let excluded = load(&c).unwrap();
    for quic in [false, true] {
        let mut query = video("extra.test", quic);
        query["ip"] = json!("203.0.113.9");
        let id = if quic {
            "youtube-video-quic"
        } else {
            "youtube-video-tcp"
        };
        expect(&before, query.clone(), None);
        expect(&shared, query.clone(), Some(id));
        for (domain, ip, reason) in [
            ("extra.test", "203.0.113.9", "excluded_domain"),
            ("r1.googlevideo.com", "192.0.2.17", "excluded_network"),
        ] {
            query["domain"] = json!(domain);
            query["ip"] = json!(ip);
            expect(&shared, query.clone(), Some(id));
            expect(&excluded, query.clone(), quic.then_some(id));
            if !quic {
                assert_eq!(
                    explain(&c, query.clone())["trace"][1]["reason"],
                    reason,
                    "{query}"
                );
            }
        }
    }
    for e in [&before, &shared, &excluded] {
        expect(e, video("discord.com", false), Some("discord-web"));
    }
}

#[test]
fn m3f5_paired_selectors_do_not_cross_match() {
    let a = demo();
    let mut b = a.clone();
    b["services"][1]["components"][1] = json!({"id":"voice","selectors":[
        {"domains":["a.test"],"networks":["192.0.2.16/28"]},
        {"domains":["b.test"],"networks":["2001:db8:10::/64"]}
    ]});
    check_diff(&a, &b, &["discord-voice"]);
    let engine = load(&b).unwrap();
    for (name, ip, hit) in [
        ("a.test", "192.0.2.17", true),
        ("a.test", "2001:db8:10::1", false),
        ("b.test", "192.0.2.17", false),
        ("b.test", "2001:db8:10::1", true),
    ] {
        let mut q = voice(ip);
        q["domain"] = json!(name);
        expect(&engine, q, hit.then_some("discord-voice"));
    }
    expect(&engine, video("discord.com", false), Some("discord-web"));
}

#[test]
fn m3f5_voice_prefix_removal_and_web_boundaries() {
    let a = demo();
    let mut b = a.clone();
    b["ip_lists"][0]["networks"]
        .as_array_mut()
        .unwrap()
        .remove(1);
    check_diff(&a, &b, &["discord-voice"]);
    for (catalog, has_prefix) in [(&a, true), (&b, false)] {
        let e = load(catalog).unwrap();
        for (ip, hit) in [
            ("192.0.2.15", false),
            ("192.0.2.16", true),
            ("192.0.2.31", true),
            ("192.0.2.32", false),
            ("2001:db8:10::1", has_prefix),
            ("2001:db8:11::1", false),
            ("198.51.100.7", true),
            ("2001:db8:20::7", true),
        ] {
            expect(&e, voice(ip), hit.then_some("discord-voice"));
        }
        for (name, hit) in [
            ("discord.gg", true),
            ("sub.discord.gg", false),
            ("sub.discord.com", true),
            ("notdiscord.com", false),
        ] {
            expect(&e, video(name, false), hit.then_some("discord-web"));
        }
    }
}

#[test]
fn m3f5_cidr_precedence_and_conflict() {
    let mut a = pair(
        json!({"networks":["192.0.2.0/24"]}),
        json!({"networks":["192.0.2.16/28"]}),
    );
    a["bindings"][1]["priority"] = json!(50);
    let mut b = a.clone();
    b["bindings"][1]["priority"] = json!(150);
    // The narrow rule becomes fully shadowed; the broad rule itself is unchanged.
    check_diff(&a, &b, &["youtube-video-tcp"]);
    for (c, inside) in [(&a, "youtube-video-tcp"), (&b, "youtube-web")] {
        let e = load(c).unwrap();
        for (ip, id) in [
            ("192.0.2.17", Some(inside)),
            ("192.0.2.32", Some("youtube-web")),
            ("198.51.100.1", None),
        ] {
            expect(&e, json!({"transport":"tcp","port":443,"ip":ip}), id);
        }
    }
    b["bindings"][1]["priority"] = json!(100);
    assert!(
        matches!(load(&b),Err(Error::Conflict(x,y,_)) if x=="youtube-web" && y=="youtube-video-tcp")
    );
}

#[test]
fn m3f5_disabled_and_removed_are_the_same_active_plan() {
    let a = demo();
    let mut b = a.clone();
    b["bindings"][1]["enabled"] = json!(false);
    let mut removed = b.clone();
    removed["bindings"].as_array_mut().unwrap().remove(1);
    check_diff(&a, &b, &["youtube-video-tcp"]);
    check_diff(&b, &removed, &[]);
    for c in [&b, &removed] {
        let e = load(c).unwrap();
        expect(&e, video("r1.googlevideo.com", false), None);
        expect(
            &e,
            video("r1.googlevideo.com", true),
            Some("youtube-video-quic"),
        );
        expect(&e, video("www.youtube.com", false), Some("youtube-web"));
    }
}
