use crate::{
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
use std::{sync::Arc, time::SystemTime};

pub fn router() -> Router {
    let app = Router::new()
        .route("/healthz", get(health))
        .route("/api/v1/status", get(status))
        .route("/api/v1/engines", get(engines))
        .route("/api/v1/firewall", get(firewall))
        .route("/api/v1/system", get(system))
        .with_state(Arc::new(History::default()));
    #[cfg(feature = "dashboard")]
    let app = app
        .route("/", get(asset))
        .route("/assets/{file}", get(asset));
    app.fallback(|| async { ApiError::NotFound })
        .method_not_allowed_fallback(|| async { ApiError::Method })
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
    scenario: Scenario,
    data: T,
}

fn reply<T: Serialize>(scenario: Scenario, timestamp: u64, data: T) -> Response {
    let body = Envelope {
        api_version: "v1",
        source: "mock",
        freshness: "fixture",
        timestamp,
        scenario,
        data,
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

enum ApiError {
    Query,
    Method,
    NotFound,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::Query => (
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "Invalid mock scenario or query",
            ),
            Self::Method => (
                StatusCode::METHOD_NOT_ALLOWED,
                "read_only",
                "Only reads are supported",
            ),
            Self::NotFound => (StatusCode::NOT_FOUND, "not_found", "Resource not found"),
        };
        (
            status,
            Json(serde_json::json!({
                "api_version": "v1", "source": "mock", "timestamp": timestamp(),
                "error": { "code": code, "message": message }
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

fn scenario(params: Params) -> Result<Scenario, ApiError> {
    params.map(|q| q.scenario).map_err(|_| ApiError::Query)
}

#[derive(Serialize)]
struct Status {
    system: System,
    engines: [Engine; 1],
    firewall: Firewall,
    playback: Observation<bool>,
    history: Vec<Event>,
}

async fn status(State(history): State<Arc<History>>, params: Params) -> Result<Response, ApiError> {
    let scenario = scenario(params)?;
    let inspector = Inspector(scenario);
    let engine = inspector.nfqws2();
    let firewall = inspector.firewall();
    let timestamp = timestamp();
    let history = history.record(Event {
        timestamp,
        scenario,
        engine: engine.state,
        firewall: firewall.state,
    });
    Ok(reply(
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

async fn system(params: Params) -> Result<Response, ApiError> {
    let scenario = scenario(params)?;
    Ok(reply(scenario, timestamp(), Inspector(scenario).system()))
}

async fn engines(params: Params) -> Result<Response, ApiError> {
    let scenario = scenario(params)?;
    Ok(reply(scenario, timestamp(), [Inspector(scenario).nfqws2()]))
}

async fn firewall(params: Params) -> Result<Response, ApiError> {
    let scenario = scenario(params)?;
    Ok(reply(scenario, timestamp(), Inspector(scenario).firewall()))
}

async fn health() -> impl IntoResponse {
    Json(serde_json::json!({
        "api_version": "v1", "source": "mock", "timestamp": timestamp(), "status": "ok"
    }))
}

#[cfg(feature = "dashboard")]
async fn asset(uri: axum::http::Uri) -> Result<Response, ApiError> {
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
        _ => return Err(ApiError::NotFound),
    };
    let file = WEB.get_file(path).ok_or(ApiError::NotFound)?;
    Ok(([(header::CONTENT_TYPE, content_type)], file.contents()).into_response())
}
