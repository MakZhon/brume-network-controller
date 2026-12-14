use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use brume_controller::{
    api,
    collector::{Collector, Scenario, Snapshots},
    health::{Change, CheckId, Series, ServiceId, Status},
};
use serde_json::Value;
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::{sync::oneshot, time};
use tower::ServiceExt;

#[path = "collector/multi_service.rs"]
mod multi_service;

const HEALTH: &str = "/api/v1/health";
const CHECKS: &str = "/api/v1/checks";
const INCIDENTS: &str = "/api/v1/incidents";
const HOUR: &str = "/api/v1/metrics?window=1h";
const DAY: &str = "/api/v1/metrics?window=24h";
const TCP: Series = Series::Service(ServiceId::Youtube, CheckId::VideoTcp);
const QUIC: Series = Series::Service(ServiceId::Youtube, CheckId::VideoQuic);

async fn request(app: &Router, path: &str, method: &str, status: StatusCode) -> Value {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), status, "{method} {path}");
    if status == StatusCode::OK && path != "/healthz" {
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["source"], "mock");
    assert!(json["snapshot_id"].as_u64().unwrap() > 0);
    json
}

async fn get(app: &Router, path: &str) -> Value {
    request(app, path, "GET", StatusCode::OK).await
}

async fn advance(rx: &mut Snapshots, seconds: u64) {
    time::advance(Duration::from_secs(seconds)).await;
    rx.changed().await.unwrap();
}

const LEGACY: [&str; 7] = [
    "network",
    "web_tcp",
    "web_quic",
    "api_tcp",
    "api_quic",
    "video_tcp",
    "video_quic",
];

fn keys(value: &Value) -> BTreeSet<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

#[tokio::test(start_paused = true)]
async fn original_scenarios_keep_the_m2b_wire_contract() {
    assert_eq!(Scenario::default(), Scenario::Demo);
    for (name, cycles, incident) in [
        ("demo", 10, "video_quic"),
        ("quic_only", 5, "video_quic"),
        ("network_only", 3, "network"),
        ("revision_change", 5, "video_tcp"),
        ("retention", 20, "video_tcp"),
    ] {
        let collector = Collector::new(Scenario::try_from(name).unwrap()).unwrap();
        let mut rx = collector.subscribe();
        let app = api::with_snapshots(rx.clone());
        let (stop, shutdown) = oneshot::channel();
        let job = tokio::spawn(collector.run(shutdown));
        advance(&mut rx, 120).await;
        let health = get(&app, HEALTH).await;
        assert_eq!(health["data"]["accepted_cycles"], cycles);
        assert_eq!(health["scenario"], name);
        let run = health["run_id"].as_str().unwrap();
        assert_eq!(run.len(), 16);
        let raw = &health["data"]["streams"][0]["series"]["video_tcp"]["latest"]["raw"]["service"];
        assert_eq!(
            keys(raw),
            BTreeSet::from([
                "outcome",
                "reason",
                "http_code",
                "ttfb_ms",
                "duration_ms",
                "media_bytes"
            ])
        );
        for path in [HEALTH, HOUR, DAY, INCIDENTS] {
            let frame = get(&app, path).await;
            assert_eq!(
                keys(&frame),
                BTreeSet::from([
                    "api_version",
                    "source",
                    "run_id",
                    "snapshot_id",
                    "scenario",
                    "at_s",
                    "finished",
                    "data"
                ])
            );
            assert_eq!(frame["api_version"], "v1");
            assert_eq!(frame["run_id"], run);
            assert_eq!(frame["snapshot_id"], 2);
            assert_eq!(frame["at_s"], 120);
            let data = &frame["data"];
            if path == INCIDENTS {
                let mut ids = data["active"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| &t["id"])
                    .chain(
                        data["completed"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|c| &c["opened"]["id"]),
                    );
                assert!(ids.any(|id| id["series"] == incident));
            } else {
                let streams = data["streams"].as_array().unwrap();
                assert_eq!(streams.len(), 4);
                for stream in streams {
                    assert_eq!(keys(&stream["series"]), BTreeSet::from(LEGACY));
                }
            }
        }
        stop.send(()).unwrap();
        job.await.unwrap().unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn clients_can_distinguish_restarted_api_with_same_scenario_and_counter() {
    let mut frames = Vec::new();
    for delay in [30, 120] {
        let collector = Collector::new(Scenario::QuicOnly).unwrap();
        let mut rx = collector.subscribe();
        let app = api::with_snapshots(rx.clone());
        let initial = get(&app, HEALTH).await;
        let run_id = initial["run_id"].as_str().unwrap();
        assert!(!run_id.is_empty());
        let (stop, shutdown) = oneshot::channel();
        let job = tokio::spawn(collector.run(shutdown));
        advance(&mut rx, delay).await;
        for path in [HEALTH, INCIDENTS, HOUR, DAY, CHECKS] {
            let frame = get(&app, path).await;
            assert_eq!(frame["run_id"], run_id);
            assert_eq!(frame["snapshot_id"], 2);
            if path == INCIDENTS {
                frames.push(frame);
            }
        }
        stop.send(()).unwrap();
        job.await.unwrap().unwrap();
    }
    assert_ne!(frames[0]["data"], frames[1]["data"]);
    assert_ne!(frames[0]["run_id"], frames[1]["run_id"]);
}

#[tokio::test(start_paused = true)]
async fn no_clients_needed_and_stale_tick_has_new_id_without_a_new_cycle() {
    let collector = Collector::new(Scenario::QuicOnly).unwrap();
    let mut rx = collector.subscribe();
    let (stop, shutdown) = oneshot::channel();
    let job = tokio::spawn(collector.run(shutdown));
    let first = Arc::clone(&rx.borrow());
    assert_eq!(first.health.accepted_cycles, 1);
    time::advance(Duration::from_secs(29)).await;
    assert!(!rx.has_changed().unwrap());
    advance(&mut rx, 1).await;
    assert_eq!(rx.borrow().health.accepted_cycles, 2);
    advance(&mut rx, 90).await;
    let finished = Arc::clone(&rx.borrow());
    assert!(finished.finished);
    assert_eq!(finished.health.accepted_cycles, 5);
    assert_eq!(finished.incidents.active.len(), 1);
    assert_eq!(finished.incidents.active[0].at_s, 120);
    let key = &finished.incidents.active[0].id.stream;
    advance(&mut rx, 60).await;
    assert_eq!(
        rx.borrow().health.streams[key].series[&QUIC].status,
        Status::Degraded
    );
    let previous_id = rx.borrow().snapshot_id;
    advance(&mut rx, 30).await;
    assert!(rx.borrow().snapshot_id > previous_id);
    assert_eq!(
        rx.borrow().health.streams[key].series[&QUIC].status,
        Status::Stale
    );
    assert_eq!(
        rx.borrow().incidents.active[0].id,
        finished.incidents.active[0].id
    );
    assert_eq!(rx.borrow().health.accepted_cycles, 5);
    assert_eq!(first.health.accepted_cycles, 1);
    stop.send(()).unwrap();
    job.await.unwrap().unwrap();
    assert!(rx.changed().await.is_err());
}

#[tokio::test(start_paused = true)]
async fn two_readers_and_m1_history_never_drive_measurements() {
    let collector = Collector::new(Scenario::RevisionChange).unwrap();
    let mut rx = collector.subscribe();
    let app = api::with_snapshots(rx.clone());
    let (stop, shutdown) = oneshot::channel();
    let job = tokio::spawn(collector.run(shutdown));
    advance(&mut rx, 60).await;
    let before = Arc::clone(&rx.borrow());
    let reader = |app: Router| async move {
        for _ in 0..10 {
            for path in [
                HEALTH,
                INCIDENTS,
                HOUR,
                DAY,
                "/api/v1/status?scenario=multiple",
                "/healthz",
            ] {
                let json = get(&app, path).await;
                assert_eq!(json["snapshot_id"], 2);
                if path == HEALTH {
                    assert_eq!(json["data"]["accepted_cycles"], 3);
                    assert_eq!(
                        json["data"]["streams"][0]["series"]["video_tcp"]["status"],
                        "degraded"
                    );
                }
                tokio::task::yield_now().await;
            }
        }
    };
    let (a, b) = tokio::join!(
        tokio::spawn(reader(app.clone())),
        tokio::spawn(reader(app.clone()))
    );
    a.unwrap();
    b.unwrap();
    assert!(Arc::ptr_eq(&before, &rx.borrow()));
    assert_eq!(before.incidents.active.len(), 1);
    advance(&mut rx, 30).await;
    let health = get(&app, HEALTH).await;
    let incidents = get(&app, INCIDENTS).await;
    let metrics = get(&app, DAY).await;
    assert_eq!(health["snapshot_id"], incidents["snapshot_id"]);
    assert_eq!(health["snapshot_id"], metrics["snapshot_id"]);
    assert_eq!(health["data"]["streams"][0]["revision"], 2);
    assert_eq!(health["data"]["streams"][0]["last"]["seq"], 1);
    assert_eq!(
        incidents["data"]["completed"][0]["closed"]["change"]["event"],
        "superseded"
    );
    assert_eq!(
        metrics["data"]["streams"][0]["series"]["video_tcp"]["current"]["success_percent"],
        100.0
    );
    assert_eq!(before.incidents.active.len(), 1);
    stop.send(()).unwrap();
    job.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn late_timer_publishes_only_caught_up_state_and_preserves_history() {
    let collector = Collector::new(Scenario::Demo).unwrap();
    let mut rx = collector.subscribe();
    let app = api::with_snapshots(rx.clone());
    let (stop, shutdown) = oneshot::channel();
    let job = tokio::spawn(collector.run(shutdown));
    let initial = get(&app, HEALTH).await;
    let router = &initial["data"]["streams"][3]["series"]["video_quic"]["latest"]["assessed"];
    assert_eq!(router["outcome"], "unsupported");
    assert_eq!(router["reason"], "unsupported_transport");
    advance(&mut rx, 1000).await;
    let health = get(&app, HEALTH).await;
    assert_eq!(health["snapshot_id"], 2);
    assert_eq!(health["at_s"], 1000);
    assert_eq!(health["data"]["streams"][0]["freshness"], "stale");
    assert_eq!(health["data"]["streams"][1]["freshness"], "unknown");
    let incidents = get(&app, INCIDENTS).await;
    assert_eq!(incidents["data"]["completed"][0]["opened"]["at_s"], 120);
    assert_eq!(incidents["data"]["completed"][0]["closed"]["at_s"], 210);
    let metrics = get(&app, HOUR).await;
    let quic = &metrics["data"]["streams"][0]["series"]["video_quic"];
    assert_eq!(quic["completed"][0]["success_percent"], 50.0);
    assert!(quic["completed"][4].is_null());
    assert!(quic["current"].is_null());
    let unsupported = &metrics["data"]["streams"][3]["series"]["video_quic"]["completed"][0];
    assert_eq!(unsupported["skipped"], 2);
    assert!(unsupported["success_percent"].is_null());
    assert!(metrics["data"]["streams"][1]["series"]["video_tcp"]["completed_total"].is_null());
    drop(stop);
    job.await.unwrap().unwrap();
}

#[tokio::test]
async fn monitoring_endpoints_are_read_only_and_strict_about_queries() {
    assert!(Scenario::try_from("unknown").is_err());
    let collector = Collector::new(Scenario::try_from("network_only").unwrap()).unwrap();
    let app = api::with_snapshots(collector.subscribe());
    let health = get(&app, HEALTH).await;
    assert_eq!(health["scenario"], "network_only");
    let video = &health["data"]["streams"][0]["series"]["video_tcp"]["latest"];
    assert_eq!(video["raw"]["service"]["outcome"], "fail");
    assert_eq!(video["raw"]["service"]["reason"], "stall");
    assert_eq!(video["assessed"]["outcome"], "unknown");
    assert_eq!(video["assessed"]["reason"], "baseline_down");
    let metrics = get(&app, HOUR).await;
    let series = &metrics["data"]["streams"][0]["series"];
    assert_eq!(series["network"]["current"]["fail"], 1);
    // Both raw video checks failed, but the failed controls disqualify them.
    for row in ["video_tcp", "video_quic"] {
        assert_eq!(series[row]["current"]["unknown"], 1);
        assert_eq!(series[row]["current"]["valid"], 0);
        assert!(series[row]["current"]["success_percent"].is_null());
    }
    for path in [HEALTH, INCIDENTS, HOUR, DAY, CHECKS] {
        let json = request(&app, path, "POST", StatusCode::METHOD_NOT_ALLOWED).await;
        assert_eq!(json["error"]["code"], "read_only");
    }
    for path in [
        "/api/v1/metrics",
        "/api/v1/metrics?window=2h",
        "/api/v1/metrics?window=1h&window=24h",
        "/api/v1/health?scenario=demo",
        "/api/v1/checks?service_id=discord",
        "/api/v1/checks?scenario=multi_service",
        "/api/v1/incidents?reset=true",
    ] {
        let json = request(&app, path, "GET", StatusCode::BAD_REQUEST).await;
        assert_eq!(json["error"]["code"], "invalid_query");
    }
}

#[tokio::test(start_paused = true)]
async fn slow_subscriber_and_repeated_reads_do_not_change_replay() {
    let served = Collector::new(Scenario::Demo).unwrap();
    let idle = Collector::new(Scenario::Demo).unwrap();
    let mut rx = served.subscribe();
    let mut slow = rx.clone();
    let mut reference = idle.subscribe();
    let app = api::with_snapshots(rx.clone());
    let (a, stop_a) = oneshot::channel();
    let (b, stop_b) = oneshot::channel();
    let client_job = tokio::spawn(served.run(stop_a));
    let idle_job = tokio::spawn(idle.run(stop_b));
    for step in 1..=10 {
        let previous = Arc::downgrade(&rx.borrow());
        for path in [HEALTH, INCIDENTS, HOUR, DAY] {
            assert_eq!(get(&app, path).await["snapshot_id"], step);
        }
        advance(&mut rx, 30).await;
        reference.changed().await.unwrap();
        assert_eq!(*rx.borrow(), *reference.borrow());
        assert!(previous.upgrade().is_none());
    }
    // A watcher that skipped every publication gets only the newest frame.
    slow.changed().await.unwrap();
    assert_eq!(slow.borrow().snapshot_id, 11);
    assert!(!slow.has_changed().unwrap());
    a.send(()).unwrap();
    b.send(()).unwrap();
    client_job.await.unwrap().unwrap();
    idle_job.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn retention_48h_without_http_clients() {
    let collector = Collector::new(Scenario::Retention).unwrap();
    let mut rx = collector.subscribe();
    let (stop, shutdown) = oneshot::channel();
    let job = tokio::spawn(collector.run(shutdown));
    for step in 1..=5760 {
        advance(&mut rx, 30).await;
        let view = Arc::clone(&rx.borrow());
        assert!(view.incidents.completed.len() <= 100);
        assert!(view.incidents.active.len() <= 28);
        if step % 120 == 0 {
            for (grid, limit) in [(&view.hour, 60), (&view.day, 144)] {
                assert_eq!(grid.streams.len(), 4);
                for stream in &grid.streams {
                    assert_eq!(stream.series.len(), 7);
                    for row in stream.series.values() {
                        assert_eq!(
                            row.completed.len(),
                            limit.min((view.at_s / grid.interval_s) as usize)
                        );
                        assert!(row.completed.capacity() <= limit);
                    }
                }
            }
            if matches!(step, 120 | 2880 | 5760) {
                println!(
                    "hour {}: {} cycles, {} closed, {} active",
                    step / 120,
                    view.health.accepted_cycles,
                    view.incidents.completed.len(),
                    view.incidents.active.len()
                );
            }
        }
    }
    let view = Arc::clone(&rx.borrow());
    assert!(view.finished);
    assert_eq!(view.health.accepted_cycles, 23_040);
    assert_eq!(view.incidents.completed.len(), 100);
    assert_eq!(view.incidents.active.len(), 1);
    assert_eq!(view.incidents.active[0].id.series, QUIC);
    assert_eq!(view.incidents.active[0].at_s, 60);
    assert_eq!(view.hour.from_s, 47 * 3600);
    assert_eq!(view.day.from_s, 24 * 3600);
    assert_eq!(
        view.incidents.completed.front().unwrap().closed.at_s,
        48 * 3600 - 30
    );
    assert_eq!(
        view.incidents.completed.back().unwrap().closed.at_s,
        48 * 3600 - 30 - 24 * 180
    );
    for incident in &view.incidents.completed {
        assert_eq!(incident.opened.id, incident.closed.id);
        assert_eq!(incident.closed.id.series, TCP);
        assert_eq!(incident.closed.change, Change::Recovered);
    }
    for (grid, n) in [(&view.hour, 2), (&view.day, 20)] {
        let row = &grid.streams[0].series[&TCP];
        assert!(row.current.is_none());
        assert!(
            row.completed
                .iter()
                .all(|v| v.is_some_and(|c| c.pass + c.fail == n))
        );
    }
    stop.send(()).unwrap();
    job.await.unwrap().unwrap();
}
