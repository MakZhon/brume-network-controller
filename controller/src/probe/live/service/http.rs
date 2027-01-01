use super::*;
use axum::{
    Json, Router,
    extract::{Request, State as Data},
    http::{StatusCode as Code, header},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::json;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

pub(super) struct Secret {
    _lock: File,
    path: PathBuf,
    pub token: String,
}
impl Secret {
    pub fn new(lab: bool) -> io::Result<Self> {
        let dir = PathBuf::from(if cfg!(feature = "lab") && lab {
            "probe-fixture"
        } else {
            "/tmp/bnc-probe-live"
        });
        if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&dir)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        let lock = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(&dir)?;
        let info = lock.metadata()?;
        // SAFETY: geteuid takes no arguments or pointers.
        if info.uid() != unsafe { libc::geteuid() } || info.mode() & 0o777 != 0o700 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        lock.try_lock()
            .map_err(|_| io::Error::other("probe already running"))?;
        let path = dir.join("token");
        if let Err(e) = fs::remove_file(&path)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
        let secret = Self {
            _lock: lock,
            path,
            token: crate::management::random()?,
        };
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&secret.path)?;
        out.write_all(secret.token.as_bytes())?;
        Ok(secret)
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
struct Api {
    host: String,
    bearer: String,
    scope: Arc<Scope>,
    state: Shared,
    slots: tokio::sync::Semaphore,
}
pub(super) fn routes(addr: SocketAddrV4, scope: Arc<Scope>, state: Shared, token: &str) -> Router {
    let api = Arc::new(Api {
        host: if addr.port() == 80 {
            addr.ip().to_string()
        } else {
            addr.to_string()
        },
        bearer: format!("Bearer {token}"),
        scope,
        state,
        slots: tokio::sync::Semaphore::new(4),
    });
    let router = Router::new()
        .route("/api/v1/probe/capabilities", post(handle))
        .route("/api/v1/probe/start", post(handle))
        .route("/api/v1/probe/status", post(handle))
        .route("/api/v1/probe/stop", post(handle))
        .route("/api/v1/probe/result", post(handle))
        .route("/api/v1/probe/clear", post(handle))
        .route("/api/v1/probe/decide", post(handle))
        .with_state(api);
    #[cfg(feature = "dashboard")]
    let router = router.fallback(asset);
    router.layer(axum::middleware::map_response(
        |mut r: Response| async move {
            r.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("no-store"),
            );
            r.headers_mut().insert(
                header::X_FRAME_OPTIONS,
                header::HeaderValue::from_static("DENY"),
            );
            r.headers_mut().insert(header::CONTENT_SECURITY_POLICY,header::HeaderValue::from_static(
                "default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"));
            r
        },
    ))
}
#[cfg(feature = "dashboard")]
async fn asset(req: Request) -> Result<Response, Code> {
    static WEB: include_dir::Dir = include_dir::include_dir!("$CARGO_MANIFEST_DIR/../web/dist");
    if req.method() != axum::http::Method::GET || req.uri().query().is_some() {
        return Err(Code::NOT_FOUND);
    }
    let path = req.uri().path();
    if path == "/" {
        let html = WEB
            .get_file("index.html")
            .and_then(|f| f.contents_utf8())
            .ok_or(Code::NOT_FOUND)?;
        return Ok(
            axum::response::Html(html.replace("<html ", "<html data-probe-live ")).into_response(),
        );
    }
    let mime = match path.rsplit('.').next() {
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("woff2") => "font/woff2",
        _ => return Err(Code::NOT_FOUND),
    };
    let file = WEB
        .get_file(path.strip_prefix('/').ok_or(Code::NOT_FOUND)?)
        .ok_or(Code::NOT_FOUND)?;
    Ok(([(header::CONTENT_TYPE, mime)], file.contents()).into_response())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tab {
    tab: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    tab: String,
    revision: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Clear {
    tab: String,
    revision: u64,
    #[serde(default)]
    transition: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stop {
    tab: String,
    revision: u64,
    discard: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    tab: String,
    revision: u64,
    save: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    tab: String,
    revision: u64,
    slot: Slot,
    pending: bool,
}
fn id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn decode<T: serde::de::DeserializeOwned>(b: &[u8]) -> Result<T, Code> {
    if b.iter().find(|v| !v.is_ascii_whitespace()) != Some(&b'{') {
        return Err(Code::BAD_REQUEST);
    }
    serde_json::from_slice(b).map_err(|_| Code::BAD_REQUEST)
}
async fn handle(Data(api): Data<Arc<Api>>, req: Request) -> Result<Response, Code> {
    crate::access::authorize(&api.host, &api.bearer, &req)?;
    let _permit = api
        .slots
        .try_acquire()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let (parts, body) = req.into_parts();
    let bytes = tokio::time::timeout(Duration::from_secs(3), axum::body::to_bytes(body, 2048))
        .await
        .map_err(|_| Code::REQUEST_TIMEOUT)?
        .map_err(|_| Code::PAYLOAD_TOO_LARGE)?;
    let op = parts.uri.path().rsplit('/').next().ok_or(Code::NOT_FOUND)?;
    let mut st = lock(&api.state);
    let now = Instant::now();
    st.expire(now);
    let check = |tab: &str, rev: u64| -> Result<(), Code> {
        if st.owner.as_deref() != Some(tab) {
            return Err(Code::GONE);
        }
        if st.revision != rev {
            return Err(Code::CONFLICT);
        }
        Ok(())
    };
    match op {
        "capabilities" => {
            let t: Tab = decode(&bytes)?;
            if !id(&t.tab) {
                return Err(Code::BAD_REQUEST);
            }
            if st.owner.as_ref().is_some_and(|o| *o != t.tab) || st.phase == Phase::Stopping {
                return Err(Code::CONFLICT);
            }
            return Ok(Json(json!({"fixture":api.scope.lab,"interface":api.scope.lan,"networks":api.scope.ranges,"revision":st.revision})).into_response());
        }
        "start" => {
            let s: Start = decode(&bytes)?;
            if !id(&s.tab)
                || !id(&s.request)
                || !api.scope.valid(&s.clients)
                || !(5..=120).contains(&s.seconds)
            {
                return Err(Code::UNPROCESSABLE_ENTITY);
            }
            if !st.start(s, now) {
                return Err(Code::CONFLICT);
            }
        }
        "status" => {
            let c: Control = decode(&bytes)?;
            check(&c.tab, c.revision)?;
        }
        "clear" => {
            let c: Clear = decode(&bytes)?;
            if st.owner.as_ref() != Some(&c.tab) {
                return Err(Code::GONE);
            }
            // pagehide can race with one outstanding mutation. Accept only
            // its exact predecessor and identity, never a later recording.
            let matched = match c.transition.as_deref() {
                None => false,
                Some("save") => st.decision == Some((c.revision, true)),
                Some("discard") => st.decision == Some((c.revision, false)),
                Some(request) if id(request) => st
                    .last
                    .as_ref()
                    .is_some_and(|s| s.revision == c.revision && s.request == request),
                _ => return Err(Code::BAD_REQUEST),
            };
            if !matched {
                check(&c.tab, c.revision)?
            }
            st.clear()
        }
        "stop" => {
            let c: Stop = decode(&bytes)?;
            check(&c.tab, c.revision)?;
            if st.active() {
                st.phase = Phase::Stopping;
                st.discard |= c.discard
            } else if c.discard {
                st.pending = None
            }
        }
        "result" => {
            let c: Read = decode(&bytes)?;
            check(&c.tab, c.revision)?;
            let data = if c.pending {
                if st.last.as_ref().map(|s| s.slot) != Some(c.slot) {
                    return Err(Code::CONFLICT);
                }
                &st.pending
            } else {
                &st.reports[c.slot as usize]
            };
            let data = data.clone().ok_or(Code::NOT_FOUND)?;
            st.touched = Some(now);
            return Ok(([(header::CONTENT_TYPE, "application/json")], data).into_response());
        }
        "decide" => {
            let c: Decision = decode(&bytes)?;
            if st.owner.as_ref() != Some(&c.tab) {
                return Err(Code::GONE);
            }
            if st.decision != Some((c.revision, c.save)) {
                check(&c.tab, c.revision)?;
                let slot = st.last.as_ref().ok_or(Code::CONFLICT)?.slot;
                let report = st.pending.take().ok_or(Code::CONFLICT)?;
                if c.save {
                    st.reports[slot as usize] = Some(report)
                }
                st.decision = Some((c.revision, c.save));
                st.revision += 1;
                st.last = None;
            }
        }
        _ => return Err(Code::NOT_FOUND),
    }
    if st.owner.is_some() {
        st.touched = Some(now)
    }
    let remaining = st
        .began
        .zip(st.last.as_ref())
        .map(|(b, s)| (s.seconds * 1000).saturating_sub(now.duration_since(b).as_millis() as u32));
    Ok(Json(json!({"revision":st.revision,"phase":st.phase,"remaining_ms":remaining,"quality":st.progress,
        "error":st.error,"pending":st.pending.is_some(),"slot":st.last.as_ref().map(|s|s.slot)})).into_response())
}
