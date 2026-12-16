use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, Error, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InspectError {
    #[error("missing command or input")]
    Missing,
    #[error("malformed input")]
    Malformed,
    #[error("unsupported backend or schema")]
    Unsupported,
    #[error("not measured")]
    Unmeasured,
    #[error("access denied")]
    Denied,
    #[error("read timed out or exceeded size limit")]
    Limit,
}

pub type Reading<T> = Result<T, InspectError>;

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Observation<T> {
    Known { value: T },
    Unknown { reason: InspectError },
}

impl<T> From<Reading<T>> for Observation<T> {
    fn from(result: Reading<T>) -> Self {
        match result {
            Ok(value) => Self::Known { value },
            Err(reason) => Self::Unknown { reason },
        }
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Platform {
    pub schema_version: u8,
    pub model: String,
    pub board: String,
    pub uname: String,
    pub firmware: String,
    pub openwrt: String,
    pub cpu: String,
    pub cores: u8,
    pub lan: String,
    pub wan: String,
    pub flash_free_kib: u64,
    pub procd_capabilities: Vec<String>,
    pub boot_service: String,
    pub firewall_script: String,
    pub profile_sha256: String,
    pub release_sha256: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Memory {
    pub total_kib: u64,
    pub used_kib: u64,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct System {
    pub platform: Observation<Platform>,
    pub cpu_percent: Observation<u8>,
    pub memory: Observation<Memory>,
    pub uptime_seconds: Observation<u64>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EngineState {
    Running,
    Stopped,
    Multiple,
    Unknown,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Engine {
    pub name: &'static str,
    pub state: EngineState,
    pub processes: Observation<Vec<Process>>,
    pub version: Observation<String>,
    pub lua_version: Observation<String>,
    pub active_queue: Observation<u16>,
    pub last_exit: Observation<i32>,
    pub ownership: &'static str,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Rule {
    pub protocol: String,
    pub packets: u64,
    pub bytes: u64,
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QueueState {
    Present,
    Absent,
    Unknown,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Firewall {
    pub backend: Observation<String>,
    pub queue: u16,
    pub state: QueueState,
    pub rules: Observation<Vec<Rule>>,
    pub ownership: &'static str,
}
