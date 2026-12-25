mod monitoring;

use crate::{
    collector::{Collector, Scenario as CollectionScenario, Sites, Snapshots},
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
    monitoring_router(snapshots, None)
}

type SiteFeed = Result<Option<Snapshots<Sites>>, &'static str>;

pub fn openwrt(snapshots: Snapshots, sites: SiteFeed) -> Router {
    monitoring_router(snapshots, Some(sites))
}

fn monitoring_router(snapshots: Snapshots, sites: Option<SiteFeed>) -> Router {
    let run = run_id();
    let app = if snapshots.borrow().live.is_some() {
        Router::new()
            .route("/api/v1/status", get(live_status))
            .route("/api/v1/system", get(live_status))
            .route("/api/v1/engines", get(live_status))
            .route("/api/v1/firewall", get(live_status))
    } else {
        Router::new()
            .route("/api/v1/status", get(status))
            .route("/api/v1/engines", get(engines))
            .route("/api/v1/firewall", get(firewall))
            .route("/api/v1/system", get(system))
    };
    let mut app = app
        .route("/api/v1/health", get(monitoring::health))
        .route("/api/v1/checks", get(monitoring::checks))
        .route("/api/v1/incidents", get(monitoring::incidents))
        .route("/api/v1/metrics", get(monitoring::metrics))
        .with_state(AppState {
            history: Arc::new(History::default()),
            snapshots: snapshots.clone(),
            run_id: run.clone(),
        });
    if let Some(feed) = sites {
        app = app.merge(
            Router::new()
                .route("/api/v1/sites", get(router_sites))
                .with_state((feed, run)),
        );
    }
    common(app, Feed::Monitor(snapshots))
}

async fn router_sites(
    State((feed, run)): State<(SiteFeed, Arc<str>)>,
    uri: axum::http::Uri,
) -> Result<Response, ApiError> {
    if uri.query().is_some() {
        return Err(ApiError::Query(0, "openwrt"));
    }
    let (state, data, error) = match feed {
        Ok(None) => ("disabled", None, None),
        Err(reason) => ("error", None, Some(reason)),
        Ok(Some(rx)) => {
            let view = Arc::clone(&rx.borrow());
            (
                if view.waiting() { "waiting" } else { "data" },
                Some(view),
                None,
            )
        }
    };
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "api_version":"v1", "source":"openwrt", "run_id":run, "state":state,
            "data":data, "error":error
        })),
    )
        .into_response())
}

fn run_id() -> Arc<str> {
    // Correlation only. The publication counter restarts at 1 on startup.
    format!("{:016x}", RandomState::new().hash_one(())).into()
}

pub fn internet(snapshots: Snapshots<Sites>) -> Router {
    let app = Router::new()
        .route("/api/v1/status", get(site_view))
        .route("/api/v1/strategies", get(site_view))
        .route("/api/v1/trials", get(site_view))
        .route("/api/v1/site-history", get(site_view))
        .with_state((snapshots.clone(), run_id()));
    common(app, Feed::Internet(snapshots))
}

async fn site_view(
    State((rx, run)): State<(Snapshots<Sites>, Arc<str>)>,
    uri: axum::http::Uri,
) -> Result<Response, ApiError> {
    let view = Arc::clone(&rx.borrow());
    if uri.query().is_some() {
        return Err(ApiError::Query(view.snapshot_id, "internet"));
    }
    Ok(match uri.path() {
        "/api/v1/strategies" => site_reply(&run, &view.strategies),
        "/api/v1/trials" => site_reply(&run, &view.strategies.trials),
        "/api/v1/site-history" => site_reply(&run, view.history()),
        _ => site_reply(&run, &view),
    })
}

fn site_reply(run_id: &str, data: impl Serialize) -> Response {
    #[derive(Serialize)]
    struct SiteEnvelope<'a, T> {
        api_version: &'static str,
        source: &'static str,
        run_id: &'a str,
        data: T,
    }
    let body = SiteEnvelope {
        api_version: "v1",
        source: "internet",
        run_id,
        data,
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

#[derive(Clone)]
enum Feed {
    Management,
    Monitor(Snapshots),
    Internet(Snapshots<Sites>),
}

impl Feed {
    fn source(&self) -> &'static str {
        match self {
            Self::Management => "manage-local",
            Self::Monitor(rx) => rx.borrow().source(),
            Self::Internet(_) => "internet",
        }
    }
    fn snapshot_id(&self) -> u64 {
        match self {
            Self::Management => 0,
            Self::Monitor(rx) => rx.borrow().snapshot_id,
            Self::Internet(rx) => rx.borrow().snapshot_id,
        }
    }
}

pub fn manage(routes: Router) -> Router {
    common(
        Router::new().route(
            "/api/v1/status",
            get(async || Json(serde_json::json!({"source":"manage-local","api_version":"v1"}))),
        ),
        Feed::Management,
    )
    .merge(routes)
    .layer(axum::middleware::map_response(async |mut response: Response| {
        response.headers_mut().insert(header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'".parse().unwrap());
        response
    }))
}

fn common(app: Router<Feed>, feed: Feed) -> Router {
    let app = app.route("/healthz", get(health));
    #[cfg(feature = "dashboard")]
    let app = app
        .route("/", get(asset))
        .route("/assets/{file}", get(asset));
    app.fallback(|State(state): State<Feed>| async move {
        ApiError::NotFound(state.snapshot_id(), state.source())
    })
    .method_not_allowed_fallback(|State(state): State<Feed>| async move {
        ApiError::Method(state.snapshot_id(), state.source())
    })
    .with_state(feed)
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
    Query(u64, &'static str),
    Method(u64, &'static str),
    NotFound(u64, &'static str),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (snapshot_id, source, status, code, message) = match self {
            Self::Query(id, source) => (
                id,
                source,
                StatusCode::BAD_REQUEST,
                "invalid_query",
                if source == "mock" {
                    "Invalid mock scenario or query"
                } else {
                    "Invalid query"
                },
            ),
            Self::Method(id, source) => (
                id,
                source,
                StatusCode::METHOD_NOT_ALLOWED,
                "read_only",
                "Only reads are supported",
            ),
            Self::NotFound(id, source) => (
                id,
                source,
                StatusCode::NOT_FOUND,
                "not_found",
                "Resource not found",
            ),
        };
        (
            status,
            Json(serde_json::json!({
                "api_version": "v1", "source": source, "timestamp": timestamp(),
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
    params
        .map(|q| q.scenario)
        .map_err(|_| ApiError::Query(id, "mock"))
}

// Serve the entire live page from one publication, even across a cycle boundary.
async fn live_status(
    State(state): State<AppState>,
    uri: axum::http::Uri,
) -> Result<Response, ApiError> {
    use serde_json::json;
    let view = Arc::clone(&state.snapshots.borrow());
    if uri.query().is_some() {
        return Err(ApiError::Query(view.snapshot_id, view.source()));
    }
    let live = view.live.as_ref().expect("fixed live router");
    let device = live.device.as_deref();
    let data = match uri.path() {
        "/api/v1/system" => json!(device.map(|d| &d.system)),
        "/api/v1/engines" => json!(device.map(|d| [&d.engine])),
        "/api/v1/firewall" => json!(device.map(|d| &d.firewall)),
        _ => json!({
            "live":live,
            "health":monitoring::summary(&view),
            "incidents": {
                "active":view.incidents.active,
                "completed":view.incidents.completed.iter().take(10).collect::<Vec<_>>(),
            },
        }),
    };
    let response = json!({
        "api_version": "v1", "source": view.source(), "run_id": state.run_id,
        "device_source": device.map(|d| d.source), "device_at_s": live.device_at_s,
        "snapshot_id": view.snapshot_id, "at_s": view.at_s, "data": data
    });
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(response)).into_response())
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

async fn health(State(state): State<Feed>) -> impl IntoResponse {
    Json(serde_json::json!({
        "api_version": "v1", "source": state.source(), "timestamp": timestamp(), "status": "ok",
        "snapshot_id": state.snapshot_id()
    }))
}

#[cfg(feature = "dashboard")]
async fn asset(State(state): State<Feed>, uri: axum::http::Uri) -> Result<Response, ApiError> {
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
        _ => return Err(ApiError::NotFound(state.snapshot_id(), state.source())),
    };
    let file = WEB
        .get_file(path)
        .ok_or_else(|| ApiError::NotFound(state.snapshot_id(), state.source()))?;
    Ok(([(header::CONTENT_TYPE, content_type)], file.contents()).into_response())
}
