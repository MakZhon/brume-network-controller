use super::{Collector, Core, Event, ModelError, Monitor, POLICY, Published, Revision, Source};
use crate::{
    health::{Catalog, Family, Path, StreamKey},
    measure::{self, Profile, Transfer},
    platform::device::{self, Device},
};
use serde::Serialize;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{oneshot, watch},
    task::JoinSet,
    time::{self, Instant, MissedTickBehavior},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[cfg(feature = "lab")]
    Lab,
    Openwrt,
}

impl Mode {
    pub fn source(self) -> &'static str {
        match self {
            #[cfg(feature = "lab")]
            Self::Lab => "lab",
            Self::Openwrt => "openwrt",
        }
    }
    fn stream(self) -> StreamKey {
        let (id, path) = match self {
            #[cfg(feature = "lab")]
            Self::Lab => ("lab_loopback", Path::Loopback),
            Self::Openwrt => ("router_file", Path::Output),
        };
        StreamKey {
            probe_id: id.into(),
            path,
            family: Family::V4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Live {
    pub mode: Mode,
    pub timestamp: u64,
    pub device: Option<Arc<Device>>,
    pub device_at_s: Option<u64>,
    pub network_error: Option<&'static str>,
    pub transfer: Option<Arc<Transfer>>,
}

pub(super) struct Worker {
    core: Core,
    data: Live,
    profile: Option<Arc<Profile>>,
}

impl Collector {
    pub async fn live(mode: Mode) -> Result<Self, ModelError> {
        let mut data = Live {
            mode,
            timestamp: timestamp(),
            device: None,
            device_at_s: None,
            network_error: None,
            transfer: None,
        };
        let profile = if mode == Mode::Openwrt {
            match tokio::task::spawn_blocking(Profile::load)
                .await
                .unwrap_or(Err("profile_unavailable"))
            {
                Ok(p) => Some(Arc::new(p)),
                Err(reason) => {
                    data.network_error = Some(reason);
                    None
                }
            }
        } else {
            None
        };
        let core = Core::new(Monitor::with_catalog(
            POLICY,
            Revision(1),
            [mode.stream()],
            Catalog::File,
        )?);
        let initial = core.publish(0, 1, None, false, Some(data.clone()));
        Ok(Self {
            start: Instant::now(),
            sender: watch::Sender::new(initial),
            source: Source::Live(Worker {
                core,
                data,
                profile,
            }),
        })
    }
}

pub(super) fn timestamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Worker {
    async fn probe(
        mode: Mode,
        profile: Option<Arc<Profile>>,
        seq: u64,
    ) -> Result<measure::Sample, &'static str> {
        let sample = async {
            match mode {
                #[cfg(feature = "lab")]
                Mode::Lab => measure::demo(mode.stream(), seq).await.ok_or("interrupted"),
                Mode::Openwrt => {
                    profile
                        .ok_or("not_configured")?
                        .sample(mode.stream(), seq)
                        .await
                }
            }
        };
        time::timeout(Duration::from_secs(8), Box::pin(sample))
            .await
            .unwrap_or(Err("watchdog"))
    }

    pub(super) async fn run(
        mut self,
        start: Instant,
        sender: watch::Sender<Arc<Published>>,
        mut stop: oneshot::Receiver<()>,
    ) -> Result<(), ModelError> {
        let mode = self.data.mode;
        let period = if mode == Mode::Openwrt { 30 } else { 4 };
        let mut clock = time::interval(Duration::from_secs(1));
        clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut probes = JoinSet::new();
        let mut devices = JoinSet::new();
        let (mut next_probe, mut next_device, mut seq, mut id) = (0, 0, 0, 1);
        let mut cpu = None;
        loop {
            tokio::select! {
                biased;
                _ = &mut stop => break,
                Some(done) = devices.join_next() => {
                    if let Ok((device, stat)) = done {
                        self.data.device = Some(Arc::new(device));
                        self.data.device_at_s = Some(start.elapsed().as_secs());
                        cpu = stat;
                    }
                }
                Some(done) = probes.join_next() => {
                    match done.unwrap_or(Err("probe_error")) {
                        Ok(measure::Sample { mut cycle, transfer }) => {
                            let at = start.elapsed().as_secs();
                            cycle.observed_at = at;
                            self.core.apply(at, Event::Cycle(cycle))?;
                            self.data.transfer = Some(Arc::new(transfer));
                            self.data.network_error = None;
                        }
                        Err(reason) => {
                            self.data.network_error = Some(reason);
                            self.data.transfer = None;
                        }
                    }
                }
                _ = clock.tick() => {
                    let now = start.elapsed().as_secs();
                    if now >= next_device {
                        next_device = now + 5;
                        if devices.is_empty() {
                            devices.spawn(device::inspect(mode == Mode::Openwrt, cpu.take()));
                        }
                    }
                    if now >= next_probe {
                        next_probe = now + period;
                        if probes.is_empty() && (mode != Mode::Openwrt || self.profile.is_some()) {
                            seq += 1;
                            probes.spawn(Self::probe(mode, self.profile.clone(), seq));
                        }
                    }
                }
            }
            let now = start.elapsed().as_secs();
            self.core.apply(now, Event::Tick)?;
            id += 1;
            self.data.timestamp = timestamp();
            sender.send_replace(
                self.core
                    .publish(now, id, None, false, Some(self.data.clone())),
            );
        }
        // Stop scheduling immediately; let the bounded exchanges close their drivers.
        while probes.join_next().await.is_some() {}
        while devices.join_next().await.is_some() {}
        Ok(())
    }
}
