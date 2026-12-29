use super::*;
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod local;

struct Session {
    _owner: File,
    store: Store,
    plans: Mutex<Vec<Plan>>,
    host: String,
    bearer: String,
    slots: Arc<tokio::sync::Semaphore>,
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    draft_slots: Arc<tokio::sync::Semaphore>,
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    library: local::Worker,
}

pub fn start(addr: SocketAddrV4) -> io::Result<Router> {
    if !addr.ip().is_loopback() {
        return Err(stale());
    }
    let store = Store::open(Path::new("local"), true)?;
    let owner = store.initialize()?;
    let token = random()?;
    store.token(&token)?;
    let session = Arc::new(Session {
        _owner: owner,
        store,
        plans: Mutex::default(),
        host: if addr.port() == 80 {
            addr.ip().to_string()
        } else {
            addr.to_string()
        },
        bearer: format!("Bearer {token}"),
        slots: Arc::new(tokio::sync::Semaphore::new(8)),
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        draft_slots: Arc::new(tokio::sync::Semaphore::new(2)),
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        library: local::Worker::start(),
    });
    let routes = Router::new()
        .route("/api/v1/management/state", get(handle))
        .route("/api/v1/management/preview", post(handle))
        .route("/api/v1/management/apply", post(handle))
        .route("/api/v1/management/confirm", post(handle))
        .route("/api/v1/management/rollback", post(handle));
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    let routes = routes.route("/api/v1/management/draft", post(draft)).route(
        "/api/v1/management/library/{operation}",
        axum::routing::any(local::handle),
    );
    Ok(routes.with_state(session))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Apply {
    plan: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    id: String,
    generation: u64,
}
enum Action {
    Read,
    Preview(Choice),
    Apply(Apply),
    Decide(Decision, bool),
}

fn authorize(s: &Session, req: &Request) -> Result<(), StatusCode> {
    let headers = req.headers();
    let exact = |name: header::HeaderName, value: &str| {
        let mut all = headers.get_all(name).iter();
        all.next().is_some_and(|h| h.as_bytes() == value.as_bytes()) && all.next().is_none()
    };
    if !exact(header::HOST, &s.host) || req.uri().query().is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    if !exact(header::AUTHORIZATION, &s.bearer) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if req.method() == Method::GET {
        return Ok(());
    }
    if req.method() != Method::POST || !exact(header::ORIGIN, &format!("http://{}", s.host)) {
        return Err(StatusCode::FORBIDDEN);
    }
    if !exact(header::CONTENT_TYPE, "application/json") {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    Ok(())
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
async fn draft(State(s): State<Arc<Session>>, req: Request) -> Response {
    let result = async {
        authorize(&s, &req)?;
        let permit = s
            .draft_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
        let bytes = tokio::time::timeout(
            Duration::from_secs(3),
            axum::body::to_bytes(req.into_body(), 2 * 1024 * 1024),
        )
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match policy::draft::evaluate(&bytes) {
                Ok(data) => ([(header::CONTENT_TYPE, "application/json")], data).into_response(),
                Err(message) => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({"error":message})),
                )
                    .into_response(),
            }
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }
    .await;
    ([(header::CACHE_CONTROL, "no-store")], result).into_response()
}

async fn parse(s: &Session, req: Request) -> Result<Action, StatusCode> {
    authorize(s, &req)?;
    if req.method() == Method::GET {
        return Ok(Action::Read);
    }
    let (parts, body) = req.into_parts();
    let bytes = tokio::time::timeout(Duration::from_secs(3), axum::body::to_bytes(body, 2048))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    if bytes.iter().find(|v| !v.is_ascii_whitespace()) != Some(&b'{') {
        return Err(StatusCode::BAD_REQUEST);
    }
    match parts.uri.path().rsplit('/').next() {
        Some("preview") => serde_json::from_slice(&bytes).map(Action::Preview),
        Some("apply") => serde_json::from_slice(&bytes).map(Action::Apply),
        Some(action @ ("confirm" | "rollback")) => {
            serde_json::from_slice(&bytes).map(|d| Action::Decide(d, action == "confirm"))
        }
        _ => return Err(StatusCode::BAD_REQUEST),
    }
    .map_err(|_| StatusCode::BAD_REQUEST)
}

async fn handle(State(s): State<Arc<Session>>, req: Request) -> Response {
    let result = async {
        let action = parse(&s, req).await?;
        let slot = s
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
        let worker = s.clone();
        let result = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            worker.run(action)
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        result.map_err(|e| {
            if e.kind() == io::ErrorKind::InvalidInput {
                StatusCode::CONFLICT
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            }
        })
    }
    .await;
    ([(header::CACHE_CONTROL, "no-store")], result.map(Json)).into_response()
}

impl Session {
    fn run(&self, action: Action) -> io::Result<Value> {
        let store = &self.store;
        match action {
            Action::Read => {
                let _guard = store.lock()?;
                let state = store.load()?;
                let time = now()?;
                let remaining = state
                    .pending
                    .as_ref()
                    .map(|p| p.deadline.saturating_sub(time));
                let catalog = store.catalog().unwrap_or_else(|_| {
                    let mut empty = Registry::default();
                    empty.warnings.insert("directory");
                    empty
                });
                return Ok(
                    json!({"state":state,"remaining_ms":remaining,"catalog":catalog,"window_ms":WINDOW}),
                );
            }
            Action::Preview(choice) => {
                let _guard = store.lock()?;
                let s = store.load()?;
                if s.pending.is_some() {
                    return Err(stale());
                }
                let (target, _) = store.target(&s, &choice)?;
                let base = projection(s.active.id.clone(), &store.bytes(&s.active)?);
                let mut key = None;
                if target.sha256 != s.active.sha256 {
                    let time = now()?;
                    let mut plans = self.plans.lock().map_err(|_| conflict())?;
                    plans.retain(|p| p.expires > time && p.generation == s.generation);
                    if plans.len() >= 16 {
                        plans.remove(0);
                    }
                    let id = random()?;
                    plans.push(Plan {
                        key: id.clone(),
                        expires: time + 120_000,
                        generation: s.generation,
                        from: s.active,
                        to: Revision {
                            id: target.id.clone(),
                            sha256: target.sha256.clone(),
                        },
                        choice,
                    });
                    key = Some(id);
                }
                return Ok(
                    json!({"plan":key,"generation":s.generation,"from":base,"to":target,"window_ms":WINDOW}),
                );
            }
            Action::Apply(input) => {
                let plan = {
                    let mut plans = self.plans.lock().map_err(|_| conflict())?;
                    let i = plans
                        .iter()
                        .position(|p| p.key == input.plan)
                        .ok_or_else(stale)?;
                    plans.swap_remove(i)
                };
                let op = store.prepare(plan)?;
                let ready = watchdog::arm(&op).is_ok();
                store.activate(&op, ready, |copy| {
                    copy.parse != "unavailable" && copy.sha256 == op.to.sha256
                })?;
            }
            Action::Decide(d, confirm) => store.decide(&d.id, d.generation, confirm, now)?,
        }
        Ok(json!({"ok":true}))
    }
}
