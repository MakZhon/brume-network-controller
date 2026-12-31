use super::*;
use classify::Step;
use serde_json::{Value, json};

const HOME: &[u8] = include_bytes!("../../../docs/examples/probe_replay/home.json");
const CONTROL: &[u8] = include_bytes!("../../../docs/examples/probe_replay/control.json");

fn home() -> Value {
    serde_json::from_slice(HOME).unwrap()
}
fn report(v: &Value) -> Report {
    replay(&serde_json::to_vec(v).unwrap()).unwrap()
}
fn invalid(v: &Value) -> bool {
    replay(&serde_json::to_vec(v).unwrap()).is_err()
}

fn verdict(index: usize, events: &[(u32, &str)]) -> Verdict {
    let mut v = home();
    let mut flow = v["flows"][index].take();
    flow["events"] = events
        .iter()
        .map(|(ms, kind)| json!({"ms":ms,"kind":kind,"bytes":75}))
        .collect();
    v["flows"] = json!([flow]);
    report(&v).rows.remove(0).result
}

#[test]
fn existing_flow_distinguishes_missing_and_late_requests() {
    for (index, request, reply, error) in [
        (0, "dns_query", "dns_answer", "dns_error"),
        (1, "client_hello", "server_hello", "reset_in"),
    ] {
        let mut v = home();
        let mut flow = v["flows"][index].take();
        flow["existing"] = json!(true);
        v["flows"] = json!([flow]);
        let event = |kind: &str| json!({"ms":10,"kind":kind,"bytes":75});
        v["flows"][0]["events"] = json!([event(reply)]);
        assert_eq!(report(&v).rows[0].result.reason, "no_request");

        v["flows"][0]["events"] = json!([event(request), event(reply)]);
        let valid = report(&v);
        assert_eq!(valid.rows[0].result.status, Status::Observed);
        assert_eq!(valid.rows[0].result.elapsed_ms, Some(0));

        v["flows"][0]["events"] = json!([event(reply), event(request)]);
        assert_eq!(report(&v).rows[0].result.reason, "ambiguous_order");
        v["flows"][0]["events"] = json!([event(reply), event(request), event(reply), event(error)]);
        for (complete, reason) in [(true, "ambiguous_order"), (false, "capture_gap")] {
            v["flows"][0]["complete"] = json!(complete);
            let r = report(&v);
            assert_eq!(r.summary.unknown, 1);
            assert_eq!(r.summary.failed + r.summary.observed, 0);
            let result = &r.rows[0].result;
            assert_eq!(result.reason, reason);
            assert!(!result.goal_seen);
            assert_eq!(result.elapsed_ms, None);
        }
    }
}

#[test]
fn terminal_error_cannot_confirm_ambiguous_exchange() {
    for error in ["reset_in", "reset_out", "icmp_error"] {
        let v = verdict(
            1,
            &[
                (10, "server_hello"),
                (20, "client_hello"),
                (30, "server_hello"),
                (40, error),
            ],
        );
        assert_eq!(v.status, Status::Unknown);
        assert_eq!(v.reason, "ambiguous_order");
        assert!(!v.goal_seen);
        assert_eq!(v.elapsed_ms, None);
    }
}

#[test]
fn last_send_extends_wait_but_does_not_restart_tls() {
    for kind in ["data_out", "ack_out"] {
        let mut events = vec![(10, "client_hello"), (3500, kind)];
        assert_eq!(verdict(1, &events).status, Status::Timeout);
        events[1].0 = 4910;
        assert_eq!(verdict(1, &events).reason, "short_window");
        events.push((5000, "server_hello"));
        assert_eq!(verdict(1, &events).elapsed_ms, Some(4990));
    }
}

#[test]
fn correlated_dns_error_preserves_earlier_answer() {
    let v = verdict(
        0,
        &[(10, "dns_query"), (20, "dns_answer"), (30, "dns_error")],
    );
    assert_eq!(v.status, Status::DnsError);
    assert!(v.goal_seen);
    assert_eq!(v.elapsed_ms, Some(10));
}

#[test]
fn separate_evidence() {
    let s = replay(HOME).unwrap();
    assert_eq!(
        (s.summary.observed, s.summary.failed, s.summary.unknown),
        (2, 3, 2)
    );
    let tls = &s.rows[1];
    assert_eq!(tls.result.last, Some(Step::ClientHello));
    assert_eq!(tls.result.expected, Some(Step::ServerHello));
    assert_eq!(tls.result.status, Status::Timeout);
    assert_eq!(tls.first_reverse_ms, Some(20));
    assert_eq!(tls.first_inbound_payload_ms, None);
    assert_eq!(tls.bytes_in, 112);
    assert_eq!(s.rows[3].first_reverse_ms, Some(27));
    assert_eq!(s.rows[3].first_inbound_payload_ms, Some(90));
    assert!(!s.tested);
}

#[test]
fn control_has_same_unresolved_cases() {
    let s = replay(CONTROL).unwrap();
    assert_eq!(
        (s.summary.observed, s.summary.failed, s.summary.unknown),
        (5, 0, 2)
    );
    assert_eq!(s.rows[1].result.elapsed_ms, Some(65));
    assert!(!s.tested);
}

#[test]
fn wait_from_last_retry() {
    let mut v = home();
    v["flows"][2]["events"][1]["ms"] = json!(3500);
    assert_eq!(report(&v).rows[2].result.status, Status::Timeout);
    v["flows"][2]["events"][1]["ms"] = json!(3501);
    assert_eq!(report(&v).rows[2].result.reason, "short_window");
}

#[test]
fn incomplete_cannot_pass() {
    let mut v = home();
    v["flows"][0]["complete"] = json!(false);
    let r = report(&v);
    let d = &r.rows[0].result;
    assert!(!d.goal_seen);
    assert_eq!(d.status, Status::Unknown);
    assert_eq!(d.elapsed_ms, None);
}

#[test]
fn incoming_only_does_not_answer_an_unseen_query() {
    let mut v = home();
    v["flows"][3]["events"] = json!([{"kind":"data_in","ms":98,"bytes":991}]);
    let r = report(&v);
    assert_eq!(r.rows[3].result.reason, "no_request");
    assert_eq!(r.rows[3].first_reverse_ms, None);
}

#[test]
fn bytes_do_not_prove_tls() {
    let mut v = home();
    v["flows"][1]["events"][4]["kind"] = json!("data_in");
    assert_eq!(report(&v).rows[1].result.status, Status::Unknown);
}
#[test]
fn distinguish_reset_after_data() {
    let mut v = home();
    v["flows"][3]["events"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"reset_in","ms":1800,"bytes":40}));
    let r = report(&v);
    assert!(r.rows[3].result.goal_seen);
    assert_eq!(r.rows[3].result.status, Status::Reset);
}
#[test]
fn reject_overlapping_tuple_but_allow_later_reuse() {
    let mut v = home();
    let mut f = v["flows"][0].clone();
    f["id"] = json!(99);
    v["flows"].as_array_mut().unwrap().push(f);
    assert!(invalid(&v));
    v["flows"][7]["events"][0]["ms"] = json!(19);
    v["flows"][7]["events"][1]["ms"] = json!(20);
    assert!(!invalid(&v));
}
#[test]
fn client_and_ip_family() {
    let mut v = home();
    v["flows"][2]["client"] = json!("2001:db8::1");
    assert!(invalid(&v));
    v["clients"] = json!(["192.168.8.42", "2001:db8::1"]);
    assert!(invalid(&v));
    v["flows"][2]["remote"] = json!("2001:db8::2");
    assert!(!invalid(&v));
}
#[test]
fn reject_unknown_or_duplicate_keys_and_positional_forms() {
    let raw = std::str::from_utf8(HOME).unwrap();
    for x in [
        raw.replace("\"schema\":", "\"sche\\u006da\":1,\"schema\":"),
        raw.replace("\"kind\":", "\"unexpected\":0,\"kind\":"),
        raw.replace("\"bytes\":", "\"bytes\":3,\"bytes\":"),
    ] {
        assert!(replay(x.as_bytes()).is_err());
    }
    let mut v = home();
    v["flows"][0]["events"][0] = json!([5, "dns_query", 60]);
    assert!(invalid(&v));
    assert!(replay(&vec![b' '; MAX_BYTES + 1]).is_err());
}
