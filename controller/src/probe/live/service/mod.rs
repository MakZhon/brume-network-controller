use super::*;
use bytes::Bytes;
use serde::Deserialize;
use std::{
    env, io,
    net::SocketAddrV4,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
mod http;
mod linux;
#[cfg(all(test, feature = "lab"))]
mod tests;
#[cfg(feature = "lab")]
mod training;
const LEASE: Duration = Duration::from_secs(15);
const TTL: Duration = Duration::from_secs(900);
const START: Duration = Duration::from_secs(3);

struct Net(IpAddr, u32);
impl Net {
    fn contains(&self, ip: IpAddr) -> bool {
        match (self.0, ip) {
            (IpAddr::V4(a), IpAddr::V4(b)) => {
                let mask = u32::MAX << (32 - self.1);
                let host = u32::from(b) & !mask;
                u32::from(a) == u32::from(b) & mask && host != 0 && host != !mask
            }
            (IpAddr::V6(a), IpAddr::V6(b)) => {
                a != b && u128::from(a) == u128::from(b) & (u128::MAX << (128 - self.1))
            }
            _ => false,
        }
    }
}
struct Scope {
    lan: String,
    ranges: String,
    nets: Vec<Net>,
    lab: bool,
}
impl Scope {
    fn load() -> io::Result<Self> {
        #[cfg(feature = "lab")]
        if env::var("BNC_PROBE_SOURCE").as_deref() == Ok("fixture") {
            return Self::parse("lan0".into(), "192.0.2.0/24,2001:db8::/64".into(), true);
        }
        if env::var_os("BNC_PROBE_SOURCE").is_some() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Self::parse(
            env::var("BNC_PROBE_LAN").unwrap_or_default(),
            env::var("BNC_PROBE_NETS").unwrap_or_default(),
            false,
        )
    }
    fn parse(lan: String, ranges: String, lab: bool) -> io::Result<Self> {
        let bad = || io::Error::other("Expected LAN interface and canonical client networks");
        let suffix = lan
            .strip_prefix("br-lan")
            .or_else(|| lan.strip_prefix("lan"))
            .ok_or_else(bad)?;
        if lan.len() > 15 || !suffix.bytes().all(|b| b.is_ascii_digit()) || ranges.len() > 512 {
            return Err(bad());
        }
        let mut nets = vec![];
        for value in ranges.split(',') {
            let (ip, n) = value.split_once('/').ok_or_else(bad)?;
            let ip: IpAddr = ip.parse().map_err(|_| bad())?;
            let n: u32 = n.parse().map_err(|_| bad())?;
            let valid = match ip {
                IpAddr::V4(a) => (8..=30).contains(&n) && u32::from(a).trailing_zeros() >= 32 - n,
                IpAddr::V6(a) => {
                    (16..=126).contains(&n) && u128::from(a).trailing_zeros() >= 128 - n
                }
            };
            if !valid || !good_ip(&ip) || ip.is_loopback() || nets.len() == 8 {
                return Err(bad());
            }
            nets.push(Net(ip, n));
        }
        Ok(Self {
            lan,
            ranges,
            nets,
            lab,
        })
    }
    fn valid(&self, c: &[IpAddr]) -> bool {
        (1..=4).contains(&c.len())
            && c.iter().collect::<HashSet<_>>().len() == c.len()
            && c.iter().all(|&ip| {
                good_ip(&ip)
                    && !ip.is_loopback()
                    && self.nets.iter().any(|net| net.contains(ip))
                    && !(self.lab && ip == IpAddr::from([192, 0, 2, 1]))
            })
    }
}
trait Source {
    fn sample(&mut self, a: &mut Analyzer, ms: u32) -> Result<bool, Error>;
    fn stats(&mut self, q: &mut Quality) -> Result<(), Error>;
}
fn open(scope: &Scope, a: &mut Analyzer) -> Result<Box<dyn Source>, Error> {
    #[cfg(feature = "lab")]
    if scope.lab {
        return training::open(a);
    }
    linux::open(scope, a)
}
#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
enum Slot {
    A,
    B,
}
#[derive(Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Start {
    tab: String,
    revision: u64,
    request: String,
    clients: Vec<IpAddr>,
    slot: Slot,
    seconds: u32,
    replace: bool,
}
#[derive(Default, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Idle,
    Starting,
    Running,
    Stopping,
    Ready,
    Failed,
}
#[derive(Default)]
struct State {
    phase: Phase,
    revision: u64,
    last: Option<Start>,
    // An owner can decide exactly once per pending revision. Keep the
    // receipt only until the next start, clear or expiry.
    decision: Option<(u64, bool)>,
    owner: Option<String>,
    touched: Option<Instant>,
    began: Option<Instant>,
    requested: Option<Instant>,
    progress: Quality,
    error: Option<Error>,
    reports: [Option<Bytes>; 2],
    pending: Option<Bytes>,
    discard: bool,
    shutdown: bool,
}
impl State {
    fn active(&self) -> bool {
        matches!(
            self.phase,
            Phase::Starting | Phase::Running | Phase::Stopping
        )
    }
    fn clear(&mut self) {
        let stopping = self.active();
        *self = Self {
            revision: self.revision + 1,
            discard: true,
            shutdown: self.shutdown,
            ..Default::default()
        };
        if stopping {
            self.phase = Phase::Stopping
        }
    }
    fn expire(&mut self, now: Instant) {
        if self
            .touched
            .is_some_and(|t| now.duration_since(t) >= if self.active() { LEASE } else { TTL })
        {
            self.clear()
        }
        if self.phase == Phase::Starting
            && self
                .requested
                .is_some_and(|t| now.duration_since(t) >= START)
        {
            self.phase = Phase::Stopping;
            self.error = Some("start_timeout");
        }
    }
    fn start(&mut self, s: Start, now: Instant) -> bool {
        if self.last.as_ref() == Some(&s) {
            return true;
        }
        if self.active()
            || self.pending.is_some()
            || s.revision != self.revision
            || self.owner.as_ref().is_some_and(|o| *o != s.tab)
            || (self.reports[s.slot as usize].is_some() && !s.replace)
        {
            return false;
        }
        self.revision += 1;
        self.decision = None;
        self.phase = Phase::Starting;
        self.owner = Some(s.tab.clone());
        self.last = Some(s);
        self.requested = Some(now);
        self.touched = Some(now);
        self.began = None;
        self.progress = Quality::default();
        self.error = None;
        self.discard = false;
        true
    }
}
type Shared = Arc<Mutex<State>>;
fn lock(state: &Shared) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}
trait Clock {
    fn now(&self) -> Instant;
    fn pause(&self, ms: u64);
}
struct Real;
impl Clock for Real {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn pause(&self, ms: u64) {
        thread::sleep(Duration::from_millis(ms))
    }
}
fn run(
    state: &Shared,
    scope: &Scope,
    s: Start,
    clock: &impl Clock,
    factory: impl FnOnce(&Scope, &mut Analyzer) -> Result<Box<dyn Source>, Error>,
) -> Result<Option<Bytes>, Error> {
    let mut a = Analyzer::new(s.clients, scope.lab);
    let mut source = factory(scope, &mut a)?;
    let begin = clock.now();
    {
        let mut st = lock(state);
        st.expire(begin);
        if st.phase != Phase::Starting {
            return Ok(None);
        }
        st.began = Some(begin);
        st.phase = Phase::Running;
    }
    let limit = s.seconds * 1000;
    let mut next = 0;
    let mut burst = 0;
    let elapsed = loop {
        let now = clock.now();
        let ms = (now.duration_since(begin).as_millis() as u32).min(limit);
        if ms >= next {
            source.stats(&mut a.quality)?;
            lock(state).progress = a.quality.clone();
            next = ms + 250;
        }
        {
            let mut st = lock(state);
            st.expire(now);
            if st.phase != Phase::Running || ms >= limit {
                st.phase = Phase::Stopping;
                break ms;
            }
        }
        if !source.sample(&mut a, ms)? {
            if lock(state).phase == Phase::Running {
                clock.pause(5);
            }
            burst = 0
        } else {
            burst += 1;
            if burst == 128 {
                clock.pause(1);
                burst = 0
            }
        }
    };
    source.stats(&mut a.quality)?;
    drop(source);
    let mut st = lock(state);
    st.progress = a.quality.clone();
    if st.discard {
        return Ok(None);
    }
    drop(st);
    let result = a.finish(if scope.lab { "fixture" } else { "live" }, elapsed, 1500);
    let mut data = Vec::with_capacity(4 * 1024 * 1024);
    serde_json::to_writer(&mut data, &result).map_err(|_| "serialization")?;
    if data.len() > 4 * 1024 * 1024 {
        return Err("report_limit");
    }
    Ok(Some(Bytes::from(data.into_boxed_slice())))
}
fn complete(st: &mut State, result: Result<Option<Bytes>, Error>) {
    if !st.discard {
        match result {
            Err(e) => st.error = Some(e),
            Ok(data) => st.pending = data,
        }
    }
    st.phase = if st.error.is_some() {
        Phase::Failed
    } else if st.pending.is_some() || st.reports.iter().any(Option::is_some) {
        Phase::Ready
    } else {
        Phase::Idle
    };
}
fn worker(state: Shared, scope: Arc<Scope>) {
    loop {
        let start = {
            let mut st = lock(&state);
            st.expire(Instant::now());
            if st.shutdown {
                return;
            }
            if st.phase == Phase::Stopping {
                complete(&mut st, Ok(None))
            }
            if st.phase == Phase::Starting {
                st.last.clone()
            } else {
                None
            }
        };
        if let Some(start) = start {
            let result = run(&state, &scope, start, &Real, open);
            complete(&mut lock(&state), result);
        } else {
            Real.pause(30)
        }
    }
}
pub async fn serve(
    listener: tokio::net::TcpListener,
    addr: SocketAddrV4,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    if !addr.ip().is_loopback() || listener.local_addr()? != std::net::SocketAddr::V4(addr) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let scope = Arc::new(Scope::load()?);
    let state = Shared::default();
    let secret = http::Secret::new(scope.lab)?;
    let app = http::routes(addr, scope.clone(), state.clone(), &secret.token);
    let shared = state.clone();
    let worker = thread::Builder::new()
        .name("probe".into())
        .spawn(move || worker(shared, scope))?;
    // A stalled reader must not retain old reports or unbounded tasks. Each
    // connection handles one bounded request. Axum still owns routing and auth.
    let mut tasks = tokio::task::JoinSet::new();
    tokio::pin!(shutdown);
    let result = loop {
        tokio::select! {
            _=&mut shutdown=>break Ok(()),
            _=tasks.join_next(),if !tasks.is_empty()=>{},
            incoming=listener.accept(),if tasks.len()<12=>{
                let socket=match incoming{Ok((socket,_))=>socket,Err(e)=>break Err(e)};
                let service=hyper_util::service::TowerToHyperService::new(app.clone());
                tasks.spawn(async move{
                    let io=hyper_util::rt::TokioIo::new(socket);
                    let request=hyper::server::conn::http1::Builder::new()
                        .max_buf_size(16384).keep_alive(false).serve_connection(io,service);
                    let _=tokio::time::timeout(Duration::from_secs(8),request).await;
                });
            }
        }
    };
    {
        let mut st = lock(&state);
        st.shutdown = true;
        st.clear();
    }
    tasks.shutdown().await;
    worker
        .join()
        .map_err(|_| io::Error::other("probe worker"))?;
    result
}
