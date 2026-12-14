mod monitoring;

use crate::{
    collector::{Collector, Scenario as CollectionScenario, Snapshots},
    domain::{Engine, Firewall, InspectError, Observation, System},
    engines::EngineInspector,
    platform::{Inspector, PlatformInspector, Scenario},
    store::{Event, History},
};
use axum::{
    Json, Router,
    extract::{Query, State, rejection::QueryRejection},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::{
    hash::{BuildHasher, RandomState},
    sync::Arc,
    time::SystemTime,
};

#[derive(Clone)]
struct AppState {
    history: Arc<History>,
    snapshots: Snapshots,
    run_id: Arc<str>,
}

impl AppState {
    fn snapshot_id(&self) -> u64 {
        self.snapshots.borrow().snapshot_id
    }
}

/// Standalone router for in-process M1 callers, frozen at the initial demo frame.
pub fn router() -> Router {
    let demo = Collector::new(CollectionScenario::Demo).expect("valid embedded demo");
    with_snapshots(demo.subscribe())
}

pub fn with_snapshots(snapshots: Snapshots) -> Router {
    let app = Router::new()
        .route("/healthz", get(health))
        .route("/api/v1/status", get(status))
        .route("/api/v1/engines", get(engines))
        .route("/api/v1/firewall", get(firewall))
        .route("/api/v1/system", get(system))
        .route("/api/v1/health", get(monitoring::health))
        .route("/api/v1/checks", get(monitoring::checks))
        .route("/api/v1/incidents", get(monitoring::incidents))
        .route("/api/v1/metrics", get(monitoring::metrics));
    #[cfg(feature = "dashboard")]
    let app = app
        .route("/", get(asset))
        .route("/assets/{file}", get(asset));
    app.fallback(
        |State(state): State<AppState>| async move { ApiError::NotFound(state.snapshot_id()) },
    )
    .method_not_allowed_fallback(|State(state): State<AppState>| async move {
        ApiError::Method(state.snapshot_id())
    })
    .with_state(AppState {
        history: Arc::new(History::default()),
        snapshots,
        // Correlation only. The publication counter restarts at 1 on startup.
        run_id: format!("{:016x}", RandomState::new().hash_one(())).into(),
    })
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Serialize)]
struct Envelope<T> {
    api_version: &'static str,
    source: &'static str,
    freshness: &'static str,
    timestamp: u64,
    snapshot_id: u64,
    scenario: Scenario,
    data: T,
}

fn reply<T: Serialize>(snapshot_id: u64, scenario: Scenario, timestamp: u64, data: T) -> Response {
    let body = Envelope {
        api_version: "v1",
        source: "mock",
        freshness: "fixture",
        timestamp,
        snapshot_id,
        scenario,
        data,
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

enum ApiError {
    Query(u64),
    Method(u64),
    NotFound(u64),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (snapshot_id, status, code, message) = match self {
            Self::Query(id) => (
                id,
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "Invalid mock scenario or query",
            ),
            Self::Method(id) => (
                id,
                StatusCode::METHOD_NOT_ALLOWED,
                "read_only",
                "Only reads are supported",
            ),
            Self::NotFound(id) => (id, StatusCode::NOT_FOUND, "not_found", "Resource not found"),
        };
        (
            status,
            Json(serde_json::json!({
                "api_version": "v1", "source": "mock", "timestamp": timestamp(),
                "snapshot_id": snapshot_id, "error": { "code": code, "message": message }
            })),
        )
            .into_response()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    #[serde(default)]
    scenario: Scenario,
}

type Params = Result<Query<Options>, QueryRejection>;

fn scenario(params: Params, id: u64) -> Result<Scenario, ApiError> {
    params.map(|q| q.scenario).map_err(|_| ApiError::Query(id))
}

#[derive(Serialize)]
struct Status {
    system: System,
    engines: [Engine; 1],
    firewall: Firewall,
    playback: Observation<bool>,
    history: Vec<Event>,
}

async fn status(State(state): State<AppState>, params: Params) -> Result<Response, ApiError> {
    let id = state.snapshot_id();
    let scenario = scenario(params, id)?;
    let inspector = Inspector(scenario);
    let engine = inspector.nfqws2();
    let firewall = inspector.firewall();
    let timestamp = timestamp();
    let history = state.history.record(Event {
        timestamp,
        scenario,
        engine: engine.state,
        firewall: firewall.state,
    });
    Ok(reply(
        id,
        scenario,
        timestamp,
        Status {
            system: inspector.system(),
            engines: [engine],
            firewall,
            playback: Err(InspectError::Unmeasured).into(),
            history,
        },
    ))
}

async fn system(State(state): State<AppState>, params: Params) -> Result<Response, ApiError> {
    let id = state.snapshot_id();
    let scenario = scenario(params, id)?;
    Ok(reply(
        id,
        scenario,
        timestamp(),
        Inspector(scenario).system(),
    ))
}

async fn engines(State(state): State<AppState>, params: Params) -> Result<Response, ApiError> {
    let id = state.snapshot_id();
    let scenario = scenario(params, id)?;
    Ok(reply(
        id,
        scenario,
        timestamp(),
        [Inspector(scenario).nfqws2()],
    ))
}

async fn firewall(State(state): State<AppState>, params: Params) -> Result<Response, ApiError> {
    let id = state.snapshot_id();
    let scenario = scenario(params, id)?;
    Ok(reply(
        id,
        scenario,
        timestamp(),
        Inspector(scenario).firewall(),
    ))
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    Json(serde_json::json!({
        "api_version": "v1", "source": "mock", "timestamp": timestamp(), "status": "ok",
        "snapshot_id": state.snapshot_id()
    }))
}

#[cfg(feature = "dashboard")]
async fn asset(State(state): State<AppState>, uri: axum::http::Uri) -> Result<Response, ApiError> {
    use include_dir::{Dir, include_dir};
    static WEB: Dir = include_dir!("$CARGO_MANIFEST_DIR/../web/dist");
    let path = match uri.path() {
        "/" => "index.html",
        path => path.trim_start_matches('/'),
    };
    let content_type = match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("woff2") => "font/woff2",
        Some("svg") => "image/svg+xml",
        _ => return Err(ApiError::NotFound(state.snapshot_id())),
    };
    let file = WEB
        .get_file(path)
        .ok_or_else(|| ApiError::NotFound(state.snapshot_id()))?;
    Ok(([(header::CONTENT_TYPE, content_type)], file.contents()).into_response())
}
