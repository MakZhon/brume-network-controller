use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use brume_controller::api::router;
use serde_json::Value;
use tower::ServiceExt;

async fn request(app: &Router, method: &str, path: &str, status: StatusCode) -> Value {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), status, "{method} {path}");
    assert_eq!(res.headers()["content-type"], "application/json");
    let body = to_bytes(res.into_body(), 65536).await.unwrap();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["api_version"], "v1");
    assert_eq!(json["source"], "mock");
    assert!(json["timestamp"].as_u64().unwrap() > 0);
    json
}

async fn status(app: &Router, scenario: &str) -> Value {
    let path = format!("/api/v1/status?scenario={scenario}");
    let json = request(app, "GET", &path, StatusCode::OK).await;
    assert_eq!(json["scenario"], scenario);
    assert_eq!(json["freshness"], "fixture");
    assert_eq!(json["data"]["playback"]["state"], "unknown");
    assert_eq!(
        json["data"]["engines"][0]["active_queue"]["state"],
        "unknown"
    );
    json["data"].clone()
}

#[tokio::test]
async fn mock_has_no_draft_endpoint() {
    request(
        &router(),
        "POST",
        "/api/v1/management/draft",
        StatusCode::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn default_snapshot_and_sections_are_consistent() {
    let app = router();
    let health = request(&app, "GET", "/healthz", StatusCode::OK).await;
    assert_eq!(health["status"], "ok");
    let snapshot = request(&app, "GET", "/api/v1/status", StatusCode::OK).await;
    assert_eq!(snapshot["scenario"], "running");
    let data = &snapshot["data"];
    for section in ["engines", "firewall", "system"] {
        let json = request(&app, "GET", &format!("/api/v1/{section}"), StatusCode::OK).await;
        assert_eq!(json["data"], data[section]);
    }
    assert_eq!(data["system"]["platform"]["value"]["board"], "GL-MT5000");
    assert_eq!(data["system"]["cpu_percent"]["value"], 12);
    assert_eq!(data["system"]["memory"]["value"]["used_kib"], 389120);
    assert_eq!(data["system"]["uptime_seconds"]["value"], 1064287);
    assert_eq!(data["engines"][0]["processes"]["value"][0]["pid"], 1824);
    assert_eq!(data["firewall"]["rules"]["value"][0]["packets"], 94582);
    assert_eq!(data["firewall"]["rules"]["value"][1]["protocol"], "udp");
}

#[tokio::test]
async fn process_and_firewall_states_are_independent() {
    let app = router();
    for (scenario, state, count, firewall) in [
        ("running", "running", 1, "present"),
        ("stopped", "stopped", 0, "present"),
        ("multiple", "multiple", 2, "present"),
        ("no_queue", "running", 1, "absent"),
    ] {
        let data = status(&app, scenario).await;
        let engine = &data["engines"][0];
        assert_eq!(engine["state"], state);
        assert_eq!(
            engine["processes"]["value"].as_array().unwrap().len(),
            count
        );
        assert_eq!(data["firewall"]["state"], firewall);
    }
}

#[tokio::test]
async fn incomplete_observations_carry_reasons() {
    let app = router();
    for (scenario, reason) in [
        ("missing_commands", "missing"),
        ("malformed", "malformed"),
        ("unsupported", "unsupported"),
    ] {
        let data = status(&app, scenario).await;
        assert_eq!(data["firewall"]["state"], "unknown");
        assert_eq!(data["firewall"]["rules"]["reason"], reason);
        if scenario != "unsupported" {
            assert_eq!(data["engines"][0]["state"], "unknown");
            assert_eq!(data["engines"][0]["processes"]["reason"], reason);
        }
        if scenario == "malformed" {
            assert_eq!(data["system"]["memory"]["state"], "unknown");
            assert_eq!(data["system"]["cpu_percent"]["state"], "unknown");
        }
    }
}

#[tokio::test]
async fn api_rejects_mutations_and_invalid_queries_without_reflecting_input() {
    let app = router();
    for path in [
        "/healthz",
        "/api/v1/status",
        "/api/v1/system",
        "/api/v1/firewall",
        "/api/v1/engines",
    ] {
        for method in ["POST", "PUT", "DELETE", "PATCH"] {
            let json = request(&app, method, path, StatusCode::METHOD_NOT_ALLOWED).await;
            assert_eq!(json["error"]["code"], "read_only");
        }
    }
    for query in ["scenario=untrusted", "command=untrusted"] {
        let json = request(
            &app,
            "GET",
            &format!("/api/v1/status?{query}"),
            StatusCode::BAD_REQUEST,
        )
        .await;
        assert_eq!(json["error"]["code"], "invalid_query");
        assert!(!json.to_string().contains("untrusted"));
    }
    let json = request(&app, "GET", "/api/v1/other", StatusCode::NOT_FOUND).await;
    assert_eq!(json["error"]["code"], "not_found");
}

#[tokio::test]
async fn history_is_bounded_and_newest_first() {
    let app = router();
    for _ in 0..33 {
        status(&app, "running").await;
    }
    let data = status(&app, "stopped").await;
    let history = data["history"].as_array().unwrap();
    assert_eq!(history.len(), 32);
    assert_eq!(history[0]["engine"], "stopped");
    assert_eq!(history[31]["engine"], "running");
}
