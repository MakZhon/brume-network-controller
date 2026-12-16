pub mod device;
mod fixtures;
mod parse;

use crate::domain::{Firewall, InspectError, QueueState, Reading, System};
pub use fixtures::Scenario;

pub enum Input {
    Metadata,
    Versions,
    Ps,
    MemInfo,
    StatBefore,
    StatAfter,
    Uptime,
    IptablesSave,
}

pub trait CommandRunner {
    fn read(&self, input: Input) -> Reading<&str>;
}

pub trait PlatformInspector {
    fn system(&self) -> System;
    fn firewall(&self) -> Firewall;
}

pub struct Inspector<R>(pub R);

impl<R: CommandRunner> Inspector<R> {
    pub(crate) fn version(&self, program: &str) -> Reading<String> {
        let text = self.0.read(Input::Versions)?;
        let version = text
            .lines()
            .find_map(|line| line.strip_prefix(program))
            .and_then(|s| s.strip_prefix(' '))
            .filter(|s| !s.is_empty())
            .ok_or(InspectError::Malformed)?;
        Ok(version.to_owned())
    }
}

impl<R: CommandRunner> PlatformInspector for Inspector<R> {
    fn system(&self) -> System {
        let cpu = self
            .0
            .read(Input::StatBefore)
            .and_then(|before| parse::cpu_percent(before, self.0.read(Input::StatAfter)?));
        System {
            platform: self
                .0
                .read(Input::Metadata)
                .and_then(parse::metadata)
                .into(),
            memory: self.0.read(Input::MemInfo).and_then(parse::memory).into(),
            cpu_percent: cpu.into(),
            uptime_seconds: self.0.read(Input::Uptime).and_then(parse::uptime).into(),
        }
    }

    fn firewall(&self) -> Firewall {
        const QUEUE: u16 = 200;
        let backend = self.version("iptables");
        let rules = match &backend {
            Ok(v) if v.ends_with(" (legacy)") => self
                .0
                .read(Input::IptablesSave)
                .and_then(|text| parse::rules(text, QUEUE)),
            Ok(_) => Err(InspectError::Unsupported),
            Err(error) => Err(*error),
        };
        let state = match &rules {
            Ok(v) if v.is_empty() => QueueState::Absent,
            Ok(_) => QueueState::Present,
            Err(_) => QueueState::Unknown,
        };
        Firewall {
            backend: backend.into(),
            queue: QUEUE,
            state,
            rules: rules.into(),
            ownership: "external",
        }
    }
}
