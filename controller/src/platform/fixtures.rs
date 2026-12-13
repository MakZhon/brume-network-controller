use super::{CommandRunner, Input};
use crate::domain::{InspectError, Reading};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scenario {
    #[default]
    Running,
    Stopped,
    Multiple,
    NoQueue,
    MissingCommands,
    Malformed,
    Unsupported,
}

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../../tests/fixtures/v1/", $name))
    };
}

impl CommandRunner for Scenario {
    fn read(&self, input: Input) -> Reading<&str> {
        use Input::*;
        use Scenario::*;
        match (self, &input) {
            (Stopped, Ps) => return Ok(fixture!("ps-stopped.txt")),
            (Multiple, Ps) => return Ok(fixture!("ps-multiple.txt")),
            (NoQueue, IptablesSave) => return Ok(fixture!("iptables-save-absent.txt")),
            (MissingCommands, Ps | IptablesSave | Versions) => return Err(InspectError::Missing),
            (Malformed, Ps) => return Ok(fixture!("ps-broken.txt")),
            (Malformed, StatAfter) => return Ok(fixture!("stat-broken")),
            (Malformed, MemInfo) => return Ok(fixture!("meminfo-broken.txt")),
            (Malformed, IptablesSave) => return Ok(fixture!("iptables-save-broken.txt")),
            (Unsupported, Versions) => return Ok(fixture!("versions-nft.txt")),
            _ => {}
        }
        Ok(match input {
            Metadata => fixture!("platform.json"),
            Versions => fixture!("versions.txt"),
            Ps => fixture!("ps.txt"),
            MemInfo => fixture!("meminfo.txt"),
            StatBefore => fixture!("stat.before"),
            StatAfter => fixture!("stat.after"),
            Uptime => fixture!("uptime.txt"),
            IptablesSave => fixture!("iptables-save.txt"),
        })
    }
}
