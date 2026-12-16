use super::{Snapshots, live::timestamp};
use crate::measure::sites::{Client, Page, Report};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io::Read, sync::Arc, time::Duration};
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
}

#[derive(Clone, Serialize)]
struct Measurement {
    measured_at_ms: u64,
    finished_at_s: u64,
    #[serde(flatten)]
    report: Report,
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
}

pub struct Internet {
    pages: Vec<Page>,
    client: Client,
    sender: watch::Sender<Arc<Sites>>,
}

impl Internet {
    pub async fn load() -> Result<Self, &'static str> {
        tokio::task::spawn_blocking(|| {
            let file =
                std::fs::File::open("examples/internet.json").map_err(|_| "config unavailable")?;
            if !file
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 65536)
            {
                return Err("expected a regular file up to 64 KiB");
            }
            let config =
                serde_json::from_reader(file.take(65537)).map_err(|_| "invalid JSON or fields")?;
            Self::new(config, Client::system()?)
        })
        .await
        .map_err(|_| "cannot load settings")?
    }

    fn new(config: Config, client: Client) -> Result<Self, &'static str> {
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
                                .buffer_unordered(3).boxed();
                            pending = Some(jobs);
                        }
                    }
                }
                done = async { pending.as_mut().unwrap().next().await }, if pending.is_some() => {
                    if let Some((index, report)) = done {
                        view.sites[index].measurement = Some(Measurement {
                            measured_at_ms: timestamp(), finished_at_s: start.elapsed().as_secs(), report,
                        });
                    } else {
                        pending = None;
                        view.running = false;
                    }
                }
            }
            view.at_s = start.elapsed().as_secs();
            view.snapshot_id += 1;
            self.sender.send_replace(Arc::new(view.clone()));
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

    #[test]
    fn ui_polling_does_not_change_the_site_schedule() {
        for rate in [0, 6, 60, 61] {
            let config = serde_json::from_value(serde_json::json!({
                "interval_s": 120, "ui_polls_per_minute": rate,
                "sites": [{"id":"page","label":"Page","url":"https://www.example.org/"}]
            }))
            .unwrap();
            let client = Client::new(&rustls::RootCertStore::empty()).unwrap();
            let result = Internet::new(config, client);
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
        let collector = Internet::new(config, client).unwrap();
        // No worker and no DNS: reading the router alone must not start a cycle.
        let app = crate::api::internet(collector.subscribe());
        for (path, status) in [
            ("/api/v1/status", 200),
            ("/api/v1/status?url=ignored", 400),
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
    }
}
