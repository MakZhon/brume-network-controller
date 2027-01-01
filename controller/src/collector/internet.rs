use super::{Snapshots, live::timestamp};
use crate::{
    measure::sites::{Client, Page, Report, Summary},
    strategies::Registry,
};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashSet, VecDeque},
    io::Read,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{oneshot, watch},
    time::{self, Instant, MissedTickBehavior},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    interval_s: u64,
    #[serde(default = "default_ui_polls")]
    ui_polls_per_minute: u64,
    sites: Vec<Site>,
    #[serde(default)]
    compare_output: bool,
}

fn default_ui_polls() -> u64 {
    12
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Site {
    id: String,
    label: String,
    url: String,
}

#[derive(Clone, Serialize)]
struct Row {
    id: String,
    label: String,
    host: String,
    measurement: Option<Measurement>,
    #[serde(skip)]
    history: Arc<VecDeque<Entry>>,
}

#[derive(Clone, Serialize)]
struct Measurement {
    cycle: u64,
    measured_at_ms: u64,
    finished_at_s: u64,
    #[serde(flatten)]
    report: Report,
}

#[derive(Clone, Serialize)]
struct Entry {
    cycle: u64,
    measured_at_ms: u64,
    #[serde(flatten)]
    summary: Summary,
}

#[derive(Clone, Serialize)]
pub struct Sites {
    pub(crate) snapshot_id: u64,
    at_s: u64,
    interval_s: u64,
    ui_polls_per_minute: u64,
    cycle: u64,
    running: bool,
    sites: Vec<Row>,
    #[serde(skip_serializing_if = "Option::is_none")]
    compare_output: Option<bool>,
    #[serde(skip)]
    pub(crate) strategies: Arc<Registry>,
}

impl Sites {
    pub(crate) fn waiting(&self) -> bool {
        self.sites.iter().all(|s| s.measurement.is_none())
    }

    fn finish(&mut self, index: usize, report: Report, finished_at_s: u64) {
        let row = &mut self.sites[index];
        let measured_at_ms = timestamp();
        let history = Arc::make_mut(&mut row.history);
        if history.len() == 30 {
            history.pop_back();
        }
        history.push_front(Entry {
            cycle: self.cycle,
            measured_at_ms,
            summary: report.summary(),
        });
        row.measurement = Some(Measurement {
            cycle: self.cycle,
            measured_at_ms,
            finished_at_s,
            report,
        });
    }

    pub(crate) fn history(&self) -> impl Serialize + '_ {
        #[derive(Serialize)]
        struct Journal<'a> {
            snapshot_id: u64,
            cycle: u64,
            sites: Vec<SiteEntries<'a>>,
        }
        #[derive(Serialize)]
        struct SiteEntries<'a> {
            id: &'a str,
            entries: &'a VecDeque<Entry>,
        }
        Journal {
            snapshot_id: self.snapshot_id,
            cycle: self.cycle,
            sites: self
                .sites
                .iter()
                .map(|row| SiteEntries {
                    id: &row.id,
                    entries: &row.history,
                })
                .collect(),
        }
    }

    fn publish(&mut self, sender: &watch::Sender<Arc<Self>>, at_s: u64) {
        self.at_s = at_s;
        self.snapshot_id += 1;
        sender.send_replace(Arc::new(self.clone()));
    }
}

pub struct Internet {
    pages: Vec<Page>,
    client: Client,
    sender: watch::Sender<Arc<Sites>>,
}

impl Internet {
    pub async fn load() -> Result<Self, &'static str> {
        Self::from_file("examples/internet.json".into(), Registry::load, false).await
    }

    pub async fn openwrt(path: PathBuf) -> Result<Self, &'static str> {
        if !path.is_absolute() {
            return Err("BNC_SITES: нужен абсолютный путь");
        }
        Self::from_file(path, Registry::default, true).await
    }

    async fn from_file(
        path: PathBuf,
        registry: fn() -> Registry,
        openwrt: bool,
    ) -> Result<Self, &'static str> {
        tokio::task::spawn_blocking(move || {
            use std::os::unix::fs::OpenOptionsExt;
            let file = std::fs::File::options()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
                .map_err(|_| "config unavailable")?;
            if !file
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 65536)
            {
                return Err("expected a regular file up to 64 KiB");
            }
            let config: Config =
                serde_json::from_reader(file.take(65537)).map_err(|_| "invalid JSON or fields")?;
            if config.compare_output && !openwrt {
                return Err("compare_output requires openwrt");
            }
            Self::new(config, Client::system()?, registry())
        })
        .await
        .map_err(|_| "cannot load settings")?
    }

    fn new(config: Config, mut client: Client, strategies: Registry) -> Result<Self, &'static str> {
        if config.compare_output && config.sites.len() > 3 {
            return Err("compare_output supports up to 3 sites");
        }
        client.compare = config.compare_output;
        if !(60..=3600).contains(&config.interval_s) || !(1..=12).contains(&config.sites.len()) {
            return Err("expected interval_s 60..3600 and 1..12 sites");
        }
        if config.ui_polls_per_minute > 60 {
            return Err("expected ui_polls_per_minute 0..60");
        }
        let mut ids = HashSet::new();
        let mut pages = Vec::new();
        let mut sites = Vec::new();
        for Site { id, label, url } in config.sites {
            if !(1..=48).contains(&id.len())
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
                || !ids.insert(id.clone())
                || label.trim().is_empty()
                || label.len() > 128
                || label.chars().any(char::is_control)
            {
                return Err("invalid or duplicate site ID or invalid label");
            }
            let page =
                Page::parse(&url).ok_or("expected public HTTPS name on port 443 and plain path")?;
            sites.push(Row {
                id,
                label,
                host: page.host.clone(),
                measurement: None,
                history: Arc::default(),
            });
            pages.push(page);
        }
        let initial = Sites {
            snapshot_id: 1,
            at_s: 0,
            interval_s: config.interval_s,
            ui_polls_per_minute: config.ui_polls_per_minute,
            cycle: 0,
            running: false,
            sites,
            compare_output: config.compare_output.then_some(true),
            strategies: Arc::new(strategies),
        };
        Ok(Self {
            pages,
            client,
            sender: watch::Sender::new(Arc::new(initial)),
        })
    }

    pub fn subscribe(&self) -> Snapshots<Sites> {
        self.sender.subscribe()
    }

    pub async fn run(self, mut stop: oneshot::Receiver<()>) {
        let start = Instant::now();
        let mut view = self.sender.borrow().as_ref().clone();
        let mut clock = time::interval(Duration::from_secs(1));
        clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut next = 0;
        // A row replaces both attempts atomically as soon as the pair finishes.
        // The stream owns all in-flight futures, so dropping it cancels pending I/O.
        let mut pending: Option<stream::BoxStream<'_, (usize, Report)>> = None;
        loop {
            tokio::select! {
                biased;
                _ = &mut stop => break,
                _ = clock.tick() => {
                    let now = start.elapsed().as_secs();
                    if now >= next {
                        next = now + view.interval_s;
                        if pending.is_none() {
                            view.cycle += 1;
                            view.running = true;
                            let client = &self.client;
                            let jobs = stream::iter(self.pages.iter().enumerate())
                                .map(move |(index, page)| async move { (index, client.check(page).await) })
                                // Keep the two dedicated rule deltas scoped to one site at a time.
                                .buffer_unordered(if client.compare {1} else {3}).boxed();
                            pending = Some(jobs);
                        }
                    }
                }
                done = async { pending.as_mut().unwrap().next().await }, if pending.is_some() => {
                    if let Some((index, report)) = done {
                        view.finish(index, report, start.elapsed().as_secs());
                    } else {
                        pending = None;
                        view.running = false;
                    }
                }
            }
            view.publish(&self.sender, start.elapsed().as_secs());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn openwrt_sites_are_optional_and_reads_never_sample() {
        use crate::collector::{Collector, Mode};
        let device = Collector::live(Mode::Openwrt).await.unwrap();
        let config =
            serde_json::from_str(include_str!("../../../docs/examples/m3d/sites.json")).unwrap();
        let client = Client::new(&rustls::RootCertStore::empty()).unwrap();
        let collector = Internet::new(config, client, Registry::default()).unwrap();
        assert!(Internet::openwrt("relative.json".into()).await.is_err());
        for (feed, expected) in [
            (Ok(None), "disabled"),
            (Err("no_roots"), "error"),
            (Ok(Some(collector.subscribe())), "waiting"),
        ] {
            let app = crate::api::openwrt(device.subscribe(), feed);
            let read = |path: &'static str| {
                let app = app.clone();
                async move {
                    let res = app
                        .oneshot(Request::get(path).body(Body::empty()).unwrap())
                        .await
                        .unwrap();
                    assert_eq!(res.status(), if path.contains('?') { 400 } else { 200 });
                    let bytes = to_bytes(res.into_body(), 65536).await.unwrap();
                    serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
                }
            };
            let status = read("/api/v1/status").await;
            let first = read("/api/v1/sites").await;
            assert_eq!(first["state"], expected);
            assert_eq!(first["run_id"], status["run_id"]);
            read("/api/v1/sites?url=ignored").await;
            if expected == "waiting" {
                let mut view = collector.sender.borrow().as_ref().clone();
                view.cycle = 1;
                view.finish(0, Report::fixture(false), 1);
                view.publish(&collector.sender, 1);
                let a = read("/api/v1/sites").await;
                assert_eq!(a, read("/api/v1/sites").await);
                assert_eq!(a["state"], "data");
                let m = &a["data"]["sites"][0]["measurement"];
                assert_eq!(m["tcp"]["status"], 200);
                assert_eq!(m["h3"]["error"], "quic_timeout");
                view.finish(0, Report::fixture(true), 61);
                view.publish(&collector.sender, 61);
                let b = read("/api/v1/sites").await;
                let m = &b["data"]["sites"][0]["measurement"];
                assert_eq!(m["dns_error"], "dns_timeout");
                assert!(m["tcp"].is_null());
            }
        }
    }

    #[test]
    fn ui_polling_does_not_change_the_site_schedule() {
        for rate in [0, 6, 60, 61] {
            let config = serde_json::from_value(serde_json::json!({
                "interval_s": 120, "ui_polls_per_minute": rate,
                "sites": [{"id":"page","label":"Page","url":"https://www.example.org/"}]
            }))
            .unwrap();
            let client = Client::new(&rustls::RootCertStore::empty()).unwrap();
            let result = Internet::new(config, client, Registry::default());
            if rate > 60 {
                assert!(result.is_err());
            } else {
                let collector = result.unwrap();
                let view = collector.sender.borrow();
                assert_eq!(view.interval_s, 120);
                assert_eq!(view.ui_polls_per_minute, rate);
            }
        }
    }

    #[tokio::test]
    async fn site_api_reads_only_its_publication_and_rejects_targets() {
        let config = serde_json::from_str(
            r#"{"interval_s":60,"sites":[
            {"id":"page","label":"Page","url":"https://www.example.org/"}
        ]}"#,
        )
        .unwrap();
        let client = Client::new(&rustls::RootCertStore::empty()).unwrap();
        let collector = Internet::new(config, client, Registry::default()).unwrap();
        // No worker and no DNS: reading the router alone must not start a cycle.
        let app = crate::api::internet(collector.subscribe());
        for op in [
            "capabilities",
            "start",
            "status",
            "stop",
            "clear",
            "result",
            "decide",
        ] {
            let req = Request::post(format!("/api/v1/probe/{op}"))
                .body(Body::empty())
                .unwrap();
            assert_eq!(app.clone().oneshot(req).await.unwrap().status(), 404);
        }
        let probe = Request::post("/api/v1/management/probe/replay")
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.clone().oneshot(probe).await.unwrap().status(), 404);
        for (path, status) in [
            ("/api/v1/status", 200),
            ("/api/v1/status?url=ignored", 400),
            ("/api/v1/strategies?id=ignored", 400),
            ("/api/v1/trials?id=ignored", 400),
            ("/api/v1/site-history?site=ignored", 400),
            ("/api/v1/health", 404),
            ("/api/v1/status", 200),
        ] {
            let request = Request::get(path).body(Body::empty()).unwrap();
            let res = app.clone().oneshot(request).await.unwrap();
            assert_eq!(res.status(), status);
            let body = to_bytes(res.into_body(), 65536).await.unwrap();
            let view: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(view["source"], "internet");
            if status == 200 {
                assert_eq!(view["data"]["cycle"], 0);
                assert_eq!(view["data"]["ui_polls_per_minute"], 12);
                assert!(view["data"]["sites"][0]["measurement"].is_null());
            }
        }

        let mut view = collector.sender.borrow().as_ref().clone();
        for cycle in 1..=31 {
            view.cycle = cycle;
            view.finish(0, Report::fixture(cycle == 31), cycle * 60);
            view.publish(&collector.sender, cycle * 60);
        }
        let mut run = None;
        for path in [
            "status",
            "strategies",
            "trials",
            "site-history",
            "site-history",
        ] {
            // A clock publication and a read must both leave the journal alone.
            view.publish(&collector.sender, view.at_s + 1);
            let req = Request::get(format!("/api/v1/{path}"))
                .body(Body::empty())
                .unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), 200);
            let body = to_bytes(res.into_body(), 65536).await.unwrap();
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let id = json["run_id"].as_str().unwrap();
            assert_eq!(run.get_or_insert_with(|| id.to_owned()), id);
            let data = &json["data"];
            match path {
                "status" => {
                    assert!(data.get("strategies").is_none());
                    assert!(data["sites"][0].get("history").is_none());
                }
                "strategies" => {
                    assert_eq!(data["copies"], serde_json::json!([]));
                    assert!(data.get("trials").is_none());
                }
                "trials" => {
                    assert_eq!(data["invalid"], false);
                    assert_eq!(data["conditions"], serde_json::json!([]));
                }
                _ => {
                    assert_eq!(data["snapshot_id"], view.snapshot_id);
                    assert_eq!(data["cycle"], 31);
                    let entries = data["sites"][0]["entries"].as_array().unwrap();
                    assert_eq!(entries.len(), 30);
                    assert_eq!(entries[29]["cycle"], 2);
                    assert_eq!(entries[0]["dns_error"], "dns_timeout");
                    assert!(entries[0]["tcp"].is_null() && entries[0]["h3"].is_null());
                    assert_eq!(entries[1]["tcp"]["version"], "h2");
                    assert_eq!(entries[1]["tcp"]["status"], 200);
                    assert_eq!(entries[1]["h3"]["error"], "quic_timeout");
                    assert!(entries[1]["h3"]["status"].is_null());
                }
            }
        }
    }
}
