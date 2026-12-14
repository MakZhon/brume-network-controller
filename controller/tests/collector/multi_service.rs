use super::*;
use serde_json::json;

const VOICE: &str = "discord.voice_media";
const VIDEO: &str = "video_quic";
const DISCORD: [&str; 5] = [
    "discord.web_tcp",
    "discord.api_tcp",
    "discord.gateway_ws",
    "discord.voice_signaling",
    VOICE,
];

#[tokio::test(start_paused = true)]
async fn catalog_matches_every_visible_series_in_each_scenario() {
    for scenario in [
        Scenario::Demo,
        Scenario::QuicOnly,
        Scenario::NetworkOnly,
        Scenario::RevisionChange,
        Scenario::Retention,
        Scenario::MultiService,
    ] {
        let collector = Collector::new(scenario).unwrap();
        let app = api::with_snapshots(collector.subscribe());
        let mut expected = BTreeSet::from(LEGACY);
        if scenario == Scenario::MultiService {
            expected.extend(DISCORD);
        }
        let catalog = get(&app, CHECKS).await;
        let checks = catalog["data"]["checks"].as_array().unwrap();
        assert_eq!(checks.len(), expected.len());
        let names: BTreeSet<_> = checks
            .iter()
            .map(|c| c["series"].as_str().unwrap())
            .collect();
        assert_eq!(names, expected);
        for check in checks {
            let name = check["series"].as_str().unwrap();
            let (service, id) = match name {
                "network" => (Value::Null, "network"),
                other if DISCORD.contains(&other) => {
                    (json!("discord"), other.strip_prefix("discord.").unwrap())
                }
                other => (json!("youtube"), other),
            };
            assert!(check.get("service_id").is_some());
            assert_eq!(check["service_id"], service);
            assert_eq!(check["check_id"], id);
            for field in ["capability", "probe_kind"] {
                assert!(!check[field].as_str().unwrap().is_empty());
            }
            if name.ends_with("_tcp") {
                assert_eq!(check["expected_protocol"], "tcp");
            }
            if name == VIDEO {
                assert_eq!(check["expected_protocol"], "http3");
            }
            if name == VOICE {
                assert_eq!(check["probe_kind"], "bidirectional_audio");
                assert!(check.get("expected_protocol").is_none());
            }
        }
        for path in [HEALTH, HOUR, DAY] {
            let frame = get(&app, path).await;
            assert_eq!(frame["run_id"], catalog["run_id"]);
            assert_eq!(frame["snapshot_id"], catalog["snapshot_id"]);
            for stream in frame["data"]["streams"].as_array().unwrap() {
                assert_eq!(keys(&stream["series"]), names);
            }
        }
    }
}

fn client(frame: &Value) -> &Value {
    frame["data"]["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == json!({"probe_id":"client_a","path":"forward","family":"v4"}))
        .unwrap()
}

fn assert_incidents(frame: &Value, at: u64) {
    let active = frame["data"]["active"].as_array().unwrap();
    let completed = frame["data"]["completed"].as_array().unwrap();
    assert_eq!(active.len(), usize::from((60..240).contains(&at)));
    assert_eq!(
        completed.len(),
        usize::from(at >= 150) + usize::from(at >= 240)
    );
    for (name, opened_seq, start, end) in [(VOICE, 3, 60, 150), (VIDEO, 6, 150, 240)] {
        let id = json!({
            "stream":{"probe_id":"client_a","path":"forward","family":"v4"},
            "revision":1,"series":name,"opened_seq":opened_seq
        });
        let open = active.iter().find(|a| a["id"] == id);
        let closed = completed.iter().find(|c| c["opened"]["id"] == id);
        assert_eq!(open.is_some(), (start..end).contains(&at));
        assert_eq!(closed.is_some(), at >= end);
        if let Some(t) = open {
            assert_eq!(t["at_s"], start);
            assert_eq!(t["change"]["event"], "opened");
        }
        if let Some(c) = closed {
            assert_eq!(c["opened"]["at_s"], start);
            assert_eq!(c["closed"]["id"], id);
            assert_eq!(c["closed"]["at_s"], end);
            assert_eq!(c["closed"]["change"]["event"], "recovered");
        }
    }
}

fn assert_metrics(frame: &Value, at: u64) {
    let rows = &client(frame)["series"];
    let expected = match at {
        150 => [(VOICE, 1, 3), (VIDEO, 3, 1)],
        240 => [(VOICE, 5, 3), (VIDEO, 5, 3)],
        _ => return,
    };
    for (name, pass, fail) in expected {
        let row = &rows[name];
        assert_eq!(row["completed_total"]["pass"], pass);
        assert_eq!(row["completed_total"]["fail"], fail);
        if at == 240 {
            assert_eq!(row["current"]["pass"], 1);
            assert_eq!(row["current"]["valid"], 1);
        }
    }
    assert_eq!(rows["network"]["completed_total"]["valid"], 2 * (at / 60));
}

#[tokio::test(start_paused = true)]
async fn two_readers_observe_the_same_voice_and_video_timeline() {
    let collector = Collector::new(Scenario::try_from("multi_service").unwrap()).unwrap();
    let mut rx = collector.subscribe();
    let app = api::with_snapshots(rx.clone());
    let second = app.clone();
    let (stop, shutdown) = oneshot::channel();
    let job = tokio::spawn(collector.run(shutdown));
    let initial = get(&app, CHECKS).await;
    let mut previous = 0;
    for (at, voice, vs, video, ys) in [
        (0, "suspect", 0, "healthy", 0),
        (30, "suspect", 0, "healthy", 0),
        (60, "degraded", 0, "healthy", 0),
        (90, "degraded", 1, "suspect", 0),
        (120, "degraded", 2, "suspect", 0),
        (150, "healthy", 0, "degraded", 0),
        (180, "healthy", 0, "degraded", 1),
        (210, "healthy", 0, "degraded", 2),
        (240, "healthy", 0, "healthy", 0),
        (300, "healthy", 0, "healthy", 0),
        (330, "stale", 0, "stale", 0),
    ] {
        if at > 0 {
            advance(&mut rx, at - previous).await;
        }
        previous = at;
        let before = Arc::clone(&rx.borrow());
        let (health, incidents, metrics, checks) = tokio::join!(
            get(&app, HEALTH),
            get(&second, INCIDENTS),
            get(&app, HOUR),
            get(&second, CHECKS)
        );
        for frame in [&health, &incidents, &metrics, &checks] {
            assert_eq!(frame["scenario"], "multi_service");
            assert_eq!(frame["at_s"], at);
            assert_eq!(frame["finished"], at >= 240);
            assert_eq!(frame["run_id"], initial["run_id"]);
            assert_eq!(frame["snapshot_id"], before.snapshot_id);
        }
        assert_eq!(checks["data"], initial["data"]);
        assert_eq!(health["data"]["accepted_cycles"], (at / 30 + 1).min(9));
        let stream = client(&health);
        assert_eq!(stream["revision"], 1);
        assert_eq!(stream["last"]["seq"], (at / 30 + 1).min(9));
        assert_eq!(
            stream["freshness"],
            if at == 330 { "stale" } else { "fresh" }
        );
        let streams = health["data"]["streams"].as_array().unwrap();
        assert_eq!(streams.len(), 4);
        assert_eq!(
            streams
                .iter()
                .filter(|s| s["last"].is_null() && s["freshness"] == "unknown")
                .count(),
            3
        );
        let series = &stream["series"];
        for (name, status, streak) in [(VOICE, voice, vs), (VIDEO, video, ys)] {
            let row = &series[name];
            assert_eq!(row["status"], status);
            assert_eq!(row["recovery_streak"], streak);
            assert_eq!(row["active"].is_object(), status == "degraded");
        }
        for name in ["network", "web_tcp", "api_tcp", "video_tcp"]
            .into_iter()
            .chain(DISCORD.into_iter().filter(|name| *name != VOICE))
        {
            assert_eq!(series[name]["latest"]["assessed"]["outcome"], "pass");
        }
        let controls = series["network"]["latest"]["raw"]["controls"]
            .as_array()
            .unwrap();
        assert_eq!(controls.len(), 2);
        assert!(controls.iter().all(|m| m["outcome"] == "pass"));
        for name in ["web_quic", "api_quic"] {
            assert_eq!(series[name]["latest"]["assessed"]["reason"], "missing");
        }
        assert_eq!(
            series[VIDEO]["latest"]["raw"]["service"]["observed_protocol"],
            "http3"
        );
        assert_incidents(&incidents, at);
        assert_metrics(&metrics, at);
        assert!(Arc::ptr_eq(&before, &rx.borrow()));
    }
    stop.send(()).unwrap();
    job.await.unwrap().unwrap();
}
