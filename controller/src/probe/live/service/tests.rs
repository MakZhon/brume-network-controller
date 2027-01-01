use super::*;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    sync::atomic::{AtomicBool, Ordering},
};
use training::{hello, packet};
const C: [u8; 4] = [192, 0, 2, 14];
const R: [u8; 4] = [203, 0, 113, 22];
fn analyzer() -> Analyzer {
    Analyzer::new(vec![C.into()], true)
}
fn tcp(out: bool, flags: u8, seq: u32, data: &[u8]) -> Vec<u8> {
    if out {
        packet(C, R, [11000, 443], flags, seq, 91, data)
    } else {
        packet(R, C, [443, 11000], flags, seq, 11, data)
    }
}
fn datagram(out: bool, port: u16, data: &[u8]) -> Vec<u8> {
    let mut p = tcp(out, 0, 0, &[]);
    p.truncate(28);
    p[9] = 17;
    p[if out { 22..24 } else { 20..22 }].copy_from_slice(&port.to_be_bytes());
    p[24..26].copy_from_slice(&((8 + data.len()) as u16).to_be_bytes());
    p[2..4].copy_from_slice(&((28 + data.len()) as u16).to_be_bytes());
    p.extend(data);
    p
}
fn question(out: bool, id: u8, label: u8, code: u8) -> Vec<u8> {
    let mut b = vec![
        0,
        id,
        if out { 1 } else { 129 },
        code,
        0,
        1,
        0,
        0,
        0,
        0,
        0,
        0,
        1,
        label,
        0,
        0,
        1,
        0,
        1,
    ];
    if !out && code == 0 {
        b[7] = 1;
        b.extend([192, 12, 0, 1, 0, 1, 0, 0, 0, 1, 0, 4, 203, 0, 113, 99])
    }
    datagram(out, 53, &b)
}
#[test]
fn concurrent_questions_and_negative_after_success() {
    let mut a = analyzer();
    for (i, (out, id, label, code)) in [
        (true, 1, b'a', 0),
        (true, 1, b'b', 0),
        (true, 1, b'a', 0),
        (false, 1, b'b', 3),
        (false, 1, b'a', 0),
        (false, 1, b'a', 3),
    ]
    .into_iter()
    .enumerate()
    {
        a.feed(i as u32, &question(out, id, label, code))
    }
    let r = a.finish("fixture", 5000, 1500);
    assert_eq!(r.rows.len(), 2);
    assert_eq!(r.summary.failed, 2);
    assert!(r.rows[0].row.result.goal_seen);
    assert_eq!(r.rows[0].row.result.elapsed_ms, Some(4));
    assert_eq!(r.rows[1].row.result.elapsed_ms, Some(2));
    let mut a = analyzer();
    a.feed(0, &question(true, 1, b'a', 0));
    a.feed(1, &question(false, 2, b'a', 0));
    let r = a.finish("fixture", 5000, 1500);
    assert_eq!(r.summary.unknown, 1);
    assert_eq!(r.summary.observed, 0);
    assert_eq!(r.rows[0].row.result.status, Status::Timeout);
    let mut a = analyzer();
    for out in [false, true, false] {
        a.feed(1, &question(out, 1, b'a', 0))
    }
    assert_eq!(
        a.finish("fixture", 5000, 1500).rows[0].row.result.reason,
        "ambiguous_order"
    )
}
#[test]
fn bad_headers_fragments_dns_and_gateway_channel() {
    let mut a = analyzer();
    let p = question(true, 1, b'a', 0);
    for i in 0..p.len() {
        a.feed(0, &p[..i])
    }
    for (offset, v) in [(0, 0x44), (6, 32), (9, 99), (25, 1), (40, 192)] {
        let mut x = p.clone();
        x[offset] = v;
        a.feed(0, &x);
    }
    a.gateways.push(R.into());
    a.feed(0, &tcp(true, 2, 10, &[]));
    assert!(a.attempts.is_empty());
    assert_eq!(a.quality.unsupported, p.len() as u64 + 5);
    a.feed(0, &p);
    assert_eq!(a.attempts.len(), 1)
}
#[test]
fn split_out_of_order_retransmission_ack_with_data_reset_reuse() {
    let mut a = analyzer();
    let ch = hello(Some("service.example"));
    for (i, p) in [
        tcp(true, 2, 10, &[]),
        tcp(true, 2, 10, &[]),
        tcp(false, 18, 90, &[]),
        tcp(true, 24, 31, &ch[20..]),
        tcp(true, 24, 31, &ch[20..]),
        tcp(true, 24, 11, &ch[..20]),
        tcp(false, 16, 91, &[]),
        tcp(false, 24, 91, &hello(None)),
        tcp(false, 4, 200, &[]),
        tcp(true, 2, 500, &[]),
    ]
    .iter()
    .enumerate()
    {
        a.feed(i as u32, p)
    }
    let r = a.finish("fixture", 10, 1500);
    assert_eq!(r.summary.flows, 2);
    let f = &r.rows[0].row;
    assert_eq!(f.result.status, Status::Reset);
    assert!(f.result.goal_seen);
    assert_eq!(f.flow.domain.as_deref(), Some("service.example"));
    assert_eq!(f.packets_in + f.packets_out, 9);
    assert_eq!(r.rows[1].row.result.reason, "short_window");
}
#[test]
fn incomplete_prefix_inbound_only_and_unknown_visibility() {
    let mut a = analyzer();
    a.feed(0, &tcp(true, 24, 11, &[22, 3, 3]));
    assert_eq!(a.finish("fixture", 5000, 1500).summary.unknown, 1);
    let mut a = analyzer();
    a.feed(0, &tcp(false, 24, 91, b"PRIVATE-PROBE-CHECK"));
    let r = a.finish("fixture", 5000, 1500);
    assert_eq!(r.rows[0].row.result.reason, "no_request");
    assert!(!serde_json::to_string(&r).unwrap().contains("PRIVATE"));
    let mut a = analyzer();
    a.quality.verified_visibility = false;
    a.feed(1, &tcp(true, 2, 11, &[]));
    assert_eq!(
        a.finish("live", 5000, 1500).rows[0].row.result.reason,
        "visibility_unknown"
    )
}
#[test]
fn udp_443_icmp_and_ambiguous_quote() {
    let mut a = analyzer();
    let p = datagram(true, 443, b"PRIVATE-PROBE-CHECK");
    let mut icmp = datagram(false, 443, &p[..28]);
    icmp[9] = 1;
    icmp[20] = 3;
    a.feed(0, &p);
    a.feed(5, &icmp);
    let r = a.finish("fixture", 5000, 1500);
    assert!(r.rows[0].row.flow.goal == Goal::UdpReply);
    assert_eq!(r.rows[0].row.result.status, Status::Unreachable);
    let mut a = analyzer();
    for i in 0..2 {
        a.feed(i, &question(true, i as u8, b'a', 0))
    }
    icmp[28..].copy_from_slice(&question(true, 0, b'a', 0)[..28]);
    a.feed(3, &icmp);
    assert_eq!(a.quality.unsupported, 1);
    let report = a.finish("fixture", 5000, 1500);
    assert_eq!(report.quality.localized, 1);
    assert_eq!(report.summary.unknown, 2);
}
fn port_error(sent: &[u8]) -> Vec<u8> {
    let mut err = datagram(false, 443, &sent[..28]);
    err[9] = 1;
    err[20..28].copy_from_slice(&[3, 3, 0, 0, 0, 0, 0, 0]);
    err
}
#[test]
fn late_udp_quotes_preserve_bytes_clock_and_loss_precedence() {
    let send = |id: u16| {
        let mut p = datagram(true, 443, b"x");
        p[26..28].copy_from_slice(&id.to_be_bytes());
        p
    };
    for (n, quoted, dropped) in [
        (128, 2, 0),
        (129, 2, 0),
        (300, 1, 0),
        (300, 173, 0),
        (300, 174, 0),
        (300, 300, 0),
        (300, 300, 1),
    ] {
        for reply in [false, true] {
            let mut a = analyzer();
            a.feed(0, &send(1));
            if reply {
                a.feed(2, &datagram(false, 443, b"y"))
            }
            for id in 2..=n {
                a.feed(id as u32 + 1, &send(id))
            }
            assert_eq!(a.attempts[0].sent_headers.entries.len(), 128);
            let err = port_error(&send(quoted));
            a.feed(400, &err);
            a.quality.dropped = Some(dropped);
            let report = a.finish("fixture", 5000, 1500);
            let obs = &report.rows[0];
            let row = &obs.row;
            let v = &row.result;
            assert_eq!(report.quality.unrelated, 0);
            assert_eq!(row.packets_out, u32::from(n));
            assert_eq!(row.bytes_out, 29 * u64::from(n));
            assert_eq!(obs.omitted + 128, row.packets_in + row.packets_out);
            if quoted != 1 && quoted <= n - 127 {
                assert_eq!(report.quality.localized, 1);
                assert_eq!(v.reason, "icmp_quote_uncertain");
                assert_eq!(v.status, Status::Unknown);
                assert!(!v.goal_seen && v.elapsed_ms.is_none());
                assert_eq!(row.packets_in, u32::from(reply));
                continue;
            }
            assert_eq!(obs.last_ms, 400);
            assert_eq!(row.packets_in, 1 + u32::from(reply));
            assert_eq!(row.bytes_in, err.len() as u64 + 29 * u64::from(reply));
            assert!(row.flow.events.last().unwrap().kind == Kind::IcmpError);
            assert_eq!(
                v.status,
                if dropped == 0 {
                    Status::Unreachable
                } else {
                    Status::Unknown
                }
            );
            assert_eq!(v.goal_seen, reply && dropped == 0);
            assert_eq!(v.elapsed_ms, v.goal_seen.then_some(2));
        }
    }
}
#[test]
fn incomplete_tcp_history_can_hide_a_second_match() {
    // The quoted SEQ is retained by one attempt and evicted by the other.
    for long_first in [true, false] {
        let mut a = analyzer();
        for long in [long_first, !long_first] {
            if long {
                a.feed(0, &tcp(true, 2, 10, &[]));
                a.feed(0, &tcp(false, 18, 90, &[]));
                for seq in 11..=310 {
                    a.feed(0, &tcp(true, 16, seq, &[]))
                }
            } else {
                a.feed(0, &tcp(true, 2, 11, &[]));
            }
        }
        a.feed(1, &datagram(true, 443, b"x"));
        a.feed(2, &datagram(false, 443, b"y"));
        a.feed(3, &port_error(&tcp(true, 2, 11, &[])));
        let r = a.finish("fixture", 5000, 1500);
        assert_eq!(r.quality.localized, 1);
        assert_eq!(r.quality.unrelated, 0);
        for obs in &r.rows[..2] {
            assert_eq!(obs.row.result.reason, "icmp_quote_uncertain");
            assert_eq!(obs.row.result.status, Status::Unknown);
            assert!(obs.last_ms < 3);
        }
        assert_eq!(r.rows[2].row.result.status, Status::Observed);
    }
}
#[test]
fn load_120s() {
    let mut a = analyzer();
    let now = Instant::now();
    let p = datagram(true, 443, b"PRIVATE-PROBE-CHECK");
    for ms in 0..120000 {
        a.feed(ms, &p);
        if ms == 40000 {
            let mut next = p.clone();
            next[19] += 1;
            a.feed(ms, &next)
        }
    }
    for i in 1..=255u16 {
        let mut p = p.clone();
        p[20..22].copy_from_slice(&i.to_be_bytes());
        for _ in 0..128 {
            a.feed(119999, &p)
        }
    }
    let r = a.finish("fixture", 120000, 1500);
    assert_eq!(r.rows.len(), 256);
    assert_eq!(r.quality.skipped, 128);
    assert_eq!(r.quality.nodes, 2);
    assert_eq!(r.rows[0].row.packets_out, 120000);
    assert_eq!(r.rows[1].last_ms, 40000);
    assert_eq!(r.quality.omitted_events, 120000 - 128);
    let data = serde_json::to_vec(&r).unwrap();
    assert!(data.len() < 4194304);
    println!(
        "{} packets, {} report bytes, {:?}",
        r.quality.packets_out,
        data.len(),
        now.elapsed()
    );
}

#[test]
fn noise_local_corruption_and_unlocated_loss_have_different_scope() {
    for when in [0, 5] {
        for mode in 0..5 {
            let mut a = analyzer();
            let mut extra = datagram(true, 443, b"");
            match mode {
                0 => {
                    extra[9] = 1;
                    extra[20] = 8
                }
                1 => a.clients.push(R.into()),
                2 => extra[25] = 1,
                3 => a.quality.dropped = Some(1),
                _ => extra.truncate(9),
            }
            if mode == 1 {
                extra[19] = 24;
                a.clients[1] = [203, 0, 113, 24].into()
            }
            if when == 0 {
                a.feed(0, &extra)
            }
            a.feed(1, &datagram(true, 443, b"x"));
            a.feed(2, &datagram(false, 443, b"y"));
            a.feed(3, &question(true, 1, b'a', 0));
            a.feed(4, &question(false, 1, b'a', 0));
            if when == 5 {
                a.feed(5, &extra)
            }
            let r = a.finish("fixture", 5000, 1500);
            assert_eq!(r.rows.len(), 2);
            assert_eq!(
                r.summary.observed,
                match mode {
                    0 | 1 => 2,
                    2 => 1,
                    _ => 0,
                }
            );
            assert_eq!(r.quality.localized, u64::from(mode == 2));
            if mode == 2 {
                assert_eq!(r.rows[1].row.result.status, Status::Observed)
            }
        }
    }
}
#[test]
fn ipv6_echo_and_related_error() {
    let c = "2001:db8::1".parse::<std::net::Ipv6Addr>().unwrap();
    let r = "2001:db8::2".parse::<std::net::Ipv6Addr>().unwrap();
    let frame = |out: bool, proto: u8, payload: &[u8]| {
        let mut b = vec![0x60, 0, 0, 0];
        b.extend((payload.len() as u16).to_be_bytes());
        b.extend([proto, 64]);
        for ip in if out { [c, r] } else { [r, c] } {
            b.extend(ip.octets())
        }
        b.extend(payload);
        b
    };
    let mut a = Analyzer::new(vec![c.into()], true);
    let udp = frame(true, 17, &datagram(true, 443, b"")[20..]);
    a.feed(0, &frame(true, 58, &[128, 0, 0, 0, 0, 0, 0, 0]));
    a.feed(1, &udp);
    let mut err = vec![1, 0, 0, 0, 0, 0, 0, 0];
    err.extend(udp);
    a.feed(2, &frame(false, 58, &err));
    a.feed(3, &frame(false, 58, &[129, 0, 0, 0, 0, 0, 0, 0]));
    let report = a.finish("fixture", 5000, 1500);
    assert_eq!(report.quality.unrelated, 2);
    assert_eq!(report.rows[0].row.result.status, Status::Unreachable);

    let mut a = Analyzer::new(vec![c.into()], true);
    a.feed(0, &frame(true, 6, &tcp(true, 2, 10, &[])[20..]));
    a.feed(1, &frame(false, 6, &tcp(false, 18, 90, &[])[20..]));
    for seq in 11..=310 {
        a.feed(seq, &frame(true, 6, &tcp(true, 16, seq, &[])[20..]));
    }
    a.feed(311, &frame(false, 58, &[129, 0, 0, 0, 0, 0, 0, 0]));
    let mut err = vec![1, 4, 0, 0, 0, 0, 0, 0];
    err.extend(&frame(true, 6, &tcp(true, 16, 310, &[])[20..])[..48]);
    a.feed(312, &frame(false, 58, &err));
    let r = a.finish("fixture", 5000, 1500);
    assert_eq!(r.quality.unrelated, 1);
    let obs = &r.rows[0];
    assert_eq!(obs.row.result.status, Status::Unreachable);
    assert_eq!(obs.row.result.elapsed_ms, Some(11));
    assert_eq!(obs.last_ms, 312);
    assert_eq!(obs.row.bytes_in, 60 + 96);
}
#[test]
fn handshake_checks_wrapping_reuse_and_later_ack() {
    for (seq, ack, expected) in [
        (0, 0, Status::Observed),
        (0, 1, Status::Unknown),
        (1, 0, Status::Unknown),
    ] {
        let mut a = analyzer();
        for (ms, (out, flags, s, n)) in [
            (true, 2, u32::MAX, 0),
            (true, 2, u32::MAX, 0),
            (false, 18, u32::MAX, 0),
            (false, 18, u32::MAX, 0),
            (true, 16, seq, ack),
            (true, 16, 201, 501),
        ]
        .into_iter()
        .enumerate()
        {
            let (src, dst, ports) = if out {
                (C, R, [10000, 443])
            } else {
                (R, C, [443, 10000])
            };
            a.feed(ms as u32, &packet(src, dst, ports, flags, s, n, &[]))
        }
        let r = a.finish("fixture", 5000, 1500);
        assert_eq!(r.rows[0].row.result.status, expected);
        if expected == Status::Unknown {
            assert_eq!(r.rows[0].row.result.reason, "handshake_mismatch")
        }
    }
    let mut a = analyzer();
    for (i, b) in [
        tcp(true, 2, 10, &[]),
        tcp(false, 18, 90, &[]),
        tcp(true, 16, 11, &[]),
        tcp(true, 2, 50, &[]),
        packet(R, C, [443, 11000], 18, 80, 51, &[]),
        tcp(true, 16, 11, &[]),
    ]
    .iter()
    .enumerate()
    {
        a.feed(i as u32, b)
    }
    let r = a.finish("fixture", 5000, 1500);
    assert_eq!(r.summary.observed, 1);
    assert_eq!(r.rows[1].row.result.status, Status::Unknown);
}
#[test]
fn late_milestones_survive_history_limit_with_real_loss_precedence() {
    for dropped in [0, 1] {
        let mut a = analyzer();
        a.feed(0, &tcp(true, 2, 10, &[]));
        a.feed(1, &tcp(false, 18, 90, &[]));
        for ms in 2..200 {
            a.feed(ms, &tcp(true, 16, 11, &[]))
        }
        let ch = hello(Some("late.example"));
        a.feed(200, &tcp(true, 24, 11, &ch[..12]));
        a.feed(201, &tcp(true, 24, 23, &ch[12..]));
        a.feed(265, &tcp(false, 24, 91, &hello(None)));
        for ms in 266..400 {
            a.feed(ms, &tcp(false, 16, 105, &[]))
        }
        a.feed(400, &tcp(false, 4, 105, &[]));
        a.quality.dropped = Some(dropped);
        let r = a.finish("fixture", 5000, 1500);
        let obs = &r.rows[0];
        let row = &obs.row;
        assert_eq!(obs.last_ms, 400);
        assert_eq!(row.flow.events.len(), 128);
        assert_eq!(obs.omitted + 128, row.packets_in + row.packets_out);
        for k in [Kind::ClientHello, Kind::ServerHello, Kind::ResetIn] {
            assert!(row.flow.events.iter().any(|e| e.kind == k))
        }
        if dropped == 0 {
            assert_eq!(row.result.status, Status::Reset);
            assert_eq!(row.result.elapsed_ms, Some(65));
            assert!(row.result.goal_seen)
        } else {
            assert_eq!(row.result.status, Status::Unknown);
            assert!(!row.result.goal_seen)
        }
    }
    let mut a = analyzer();
    for ms in 0..300 {
        a.feed(ms, &datagram(true, 443, b""))
    }
    let r = a.finish("fixture", 1700, 1500);
    assert_eq!(r.rows[0].row.result.reason, "short_window");
}
fn scope() -> Scope {
    Scope::parse("lan0".into(), "192.0.2.0/24,2001:db8::/64".into(), true).unwrap()
}
#[test]
fn restrictions() {
    for name in ["", "any", "wan", "br-wan", "lo", "lan/wan"] {
        assert!(Scope::parse(name.into(), "192.0.2.0/24".into(), false).is_err())
    }
    for ip in [
        "192.0.2.0",
        "192.0.2.255",
        "192.0.2.1",
        "127.0.0.1",
        "224.0.0.1",
        "0.0.0.0",
        "::",
        "::1",
        "ff02::1",
        "2001:db8:1::1",
    ] {
        assert!(!scope().valid(&[ip.parse().unwrap()]))
    }
    assert!(!scope().valid(&[]));
    assert!(!scope().valid(&[
        "2001:db8::1".parse().unwrap(),
        "2001:db8::01".parse().unwrap()
    ]));
    assert!(scope().valid(&[C.into(), "2001:db8::2".parse().unwrap()]))
}
struct Virtual(Cell<Instant>, Shared, bool);
impl Clock for Virtual {
    fn now(&self) -> Instant {
        self.0.get()
    }
    fn pause(&self, ms: u64) {
        self.0.set(self.now() + Duration::from_millis(ms * 100));
        if self.2 {
            lock(&self.1).touched = Some(self.now())
        }
    }
}
struct Fake {
    closed: Arc<AtomicBool>,
    state: Shared,
    mode: u8,
}
impl Drop for Fake {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst)
    }
}
impl Source for Fake {
    fn stats(&mut self, _: &mut Quality) -> Result<(), Error> {
        Ok(())
    }
    fn sample(&mut self, _: &mut Analyzer, ms: u32) -> Result<bool, Error> {
        match self.mode {
            1 if ms >= 500 => lock(&self.state).phase = Phase::Stopping,
            2 => return Err("lost_source"),
            3 => return Ok(true),
            5 => lock(&self.state).clear(),
            _ => {}
        }
        Ok(false)
    }
}
fn start() -> Start {
    Start {
        tab: "a".repeat(32),
        revision: 0,
        request: "b".repeat(32),
        clients: vec![C.into()],
        slot: Slot::A,
        seconds: 120,
        replace: false,
    }
}
#[test]
fn lifecycle_deadlines_and_release() {
    for mode in 0..=5 {
        let state = Shared::default();
        let clock = Virtual(Cell::new(Instant::now()), state.clone(), mode != 0);
        let closed = Arc::new(AtomicBool::new(false));
        assert!(lock(&state).start(start(), clock.now()));
        let result = run(&state, &scope(), start(), &clock, |_, _| {
            if mode == 4 {
                clock.pause(31)
            }
            Ok(Box::new(Fake {
                closed: closed.clone(),
                state: state.clone(),
                mode,
            }))
        });
        assert!(closed.load(Ordering::SeqCst));
        let mut st = lock(&state);
        complete(&mut st, result);
        match mode {
            0 | 5 => assert!(st.pending.is_none() && st.owner.is_none()),
            2 => assert_eq!(st.error, Some("lost_source")),
            4 => assert_eq!(st.error, Some("start_timeout")),
            _ => {
                let r: Value = serde_json::from_slice(st.pending.as_ref().unwrap()).unwrap();
                assert_eq!(r["window_ms"], if mode == 1 { 500 } else { 120000 });
            }
        }
        st.expire(clock.now() + TTL);
        assert!(st.owner.is_none())
    }
}
#[tokio::test]
async fn http_guards_and_ownership() {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let state = Shared::default();
    let app = http::routes(
        "127.0.0.1:8787".parse().unwrap(),
        Arc::new(scope()),
        state.clone(),
        "test",
    );
    let post = async |op: &str, body: String, bad: &str| {
        let req = Request::post(format!("/api/v1/probe/{op}"))
            .header(
                "host",
                if bad == "host" {
                    "invalid"
                } else {
                    "127.0.0.1:8787"
                },
            )
            .header(
                "origin",
                if bad == "origin" {
                    "null"
                } else {
                    "http://127.0.0.1:8787"
                },
            )
            .header(
                "authorization",
                if bad == "auth" {
                    "Bearer x"
                } else {
                    "Bearer test"
                },
            )
            .header(
                "content-type",
                if bad == "type" {
                    "text/plain"
                } else {
                    "application/json"
                },
            )
            .body(Body::from(body))
            .unwrap();
        let r = app.clone().oneshot(req).await.unwrap();
        assert_eq!(r.headers()["cache-control"], "no-store");
        r.status().as_u16()
    };
    for (bad, expected) in [
        ("host", 403),
        ("origin", 403),
        ("auth", 401),
        ("type", 415),
        ("", 413),
    ] {
        assert_eq!(post("status", "x".repeat(2049), bad).await, expected)
    }
    assert_eq!(post("start?q=a", "{}".into(), "").await, 403);
    for body in ["[]", r#"{"tab":"x","tab":"y"}"#, r#"{"tab":"x","extra":1}"#] {
        assert_eq!(post("capabilities", body.into(), "").await, 400)
    }
    let tab = start().tab;
    let command = json!({"tab":tab,"revision":0,"request":start().request,"clients":["192.0.2.14"],"slot":"A","seconds":5,"replace":false});
    for _ in 0..2 {
        assert_eq!(post("start", command.to_string(), "").await, 200)
    }
    let mut other = command.clone();
    other["tab"] = json!("f".repeat(32));
    assert_eq!(post("start", other.to_string(), "").await, 409);
    assert_eq!(
        post(
            "result",
            json!({"tab":other["tab"],"revision":1,"slot":"A","pending":false}).to_string(),
            ""
        )
        .await,
        410
    );
    assert_eq!(
        post("clear", json!({"tab":tab,"revision":0}).to_string(), "").await,
        409
    );
    for rev in [0, 1, 1] {
        assert_eq!(
            post(
                "stop",
                json!({"tab":tab,"revision":rev,"discard":false}).to_string(),
                ""
            )
            .await,
            if rev == 0 { 409 } else { 200 }
        )
    }
    assert_eq!(
        post("clear", json!({"tab":tab,"revision":1}).to_string(), "").await,
        200
    );
    assert_eq!(post("start", command.to_string(), "").await, 409);
}

#[tokio::test(start_paused = true)]
async fn stalled_upload_timeout_and_capacity() {
    use axum::{
        body::{Body, Bytes},
        http::Request,
    };
    use tower::ServiceExt;
    let app = http::routes(
        "127.0.0.1:8787".parse().unwrap(),
        Arc::new(scope()),
        Shared::default(),
        "test",
    );
    let slow = || {
        Request::post("/api/v1/probe/start")
            .header("host", "127.0.0.1:8787")
            .header("origin", "http://127.0.0.1:8787")
            .header("authorization", "Bearer test")
            .header("content-type", "application/json")
            .body(Body::from_stream(futures_util::stream::pending::<
                Result<Bytes, io::Error>,
            >()))
            .unwrap()
    };
    let mut stalled = vec![];
    for _ in 0..4 {
        stalled.push(tokio::spawn(app.clone().oneshot(slow())))
    }
    tokio::task::yield_now().await;
    assert_eq!(app.oneshot(slow()).await.unwrap().status(), 429);
    for task in stalled {
        assert_eq!(task.await.unwrap().unwrap().status(), 408)
    }
}

#[tokio::test]
async fn lab_router_has_no_live_operations() {
    use crate::collector::{Collector, Mode};
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let lab = Collector::live(Mode::Lab).await.unwrap();
    let app = crate::api::with_snapshots(lab.subscribe());
    for op in [
        "capabilities",
        "start",
        "status",
        "stop",
        "result",
        "clear",
        "decide",
    ] {
        let req = Request::post(format!("/api/v1/probe/{op}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.clone().oneshot(req).await.unwrap().status(), 404);
    }
}
