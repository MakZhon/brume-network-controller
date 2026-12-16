//! Fixed local sources only. A failure is scoped to the individual observation.
use super::{CommandRunner, Input, Inspector, PlatformInspector};
use crate::{
    domain::{
        Engine, Firewall,
        InspectError::{self, *},
        Observation, Process, Reading, System,
    },
    engines::EngineInspector,
};
use serde::Serialize;
use std::{
    fs,
    io::{self, Read},
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

const ARGS: &str = "/opt/zapret2/youtube-working.args";
const LIMIT: u64 = 128 * 1024;
type Text = Reading<String>;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    pub source: &'static str,
    pub system: System,
    pub model: Observation<String>,
    pub os: Observation<String>,
    pub interfaces: Observation<Vec<String>>,
    pub default_route: Observation<String>,
    pub engine: Engine,
    pub firewall: Firewall,
    pub listener: Observation<bool>,
    pub args: Observation<bool>,
    pub profiles: Observation<Vec<Vec<&'static str>>>,
}

fn error(e: io::Error) -> InspectError {
    match e.kind() {
        io::ErrorKind::PermissionDenied => Denied,
        io::ErrorKind::NotFound => Missing,
        _ => Malformed,
    }
}
fn text(path: impl AsRef<Path>) -> Text {
    let mut buf = Vec::new();
    if !fs::metadata(&path).map_err(error)?.is_file() {
        return Err(Unsupported);
    }
    fs::File::open(path)
        .map_err(error)?
        .take(LIMIT + 1)
        .read_to_end(&mut buf)
        .map_err(error)?;
    if buf.len() > LIMIT as usize {
        return Err(Limit);
    }
    String::from_utf8(buf).map_err(|_| Malformed)
}

// Expose only PID, recognized executable and the exact allowlisted reference.
// Never pass a process's raw arguments to parsers, logs or the UI.
fn processes() -> Reading<(Vec<u32>, Reading<bool>)> {
    let mut ps = Vec::new();
    let mut reference = Ok(false);
    for (n, item) in fs::read_dir("/proc").map_err(error)?.enumerate() {
        if n > 4096 {
            return Err(Limit);
        }
        let entry = item.map_err(error)?;
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let dir = entry.path();
        let name = match text(dir.join("comm")) {
            Ok(s) => s,
            Err(Missing) => continue,
            Err(e) => return Err(e),
        };
        if name.trim() != "nfqws2" {
            continue;
        }
        let status = text(dir.join("status"))?;
        let state = status
            .lines()
            .find_map(|s| s.strip_prefix("State:"))
            .and_then(|v| v.trim().chars().next())
            .ok_or(Malformed)?;
        if !matches!(state, 'S' | 'R' | 'D') {
            return Err(Unsupported);
        }
        let exe = fs::read_link(dir.join("exe")).map_err(error)?;
        if exe.file_name().and_then(|n| n.to_str()) != Some("nfqws2") {
            return Err(Unsupported);
        }
        ps.push(pid);
        match text(dir.join("cmdline")) {
            Ok(line) if line.ends_with('\0') => {
                if line
                    .split('\0')
                    .skip(1)
                    .any(|s| s == "@/opt/zapret2/youtube-working.args")
                {
                    reference = Ok(true)
                }
            }
            res if reference != Ok(true) => reference = Err(res.err().unwrap_or(Malformed)),
            _ => {}
        }
    }
    Ok((ps, reference))
}

fn profiles(s: &str) -> Reading<Vec<Vec<&'static str>>> {
    let mut items = vec![Vec::new()];
    for token in s
        .lines()
        .flat_map(|l| l.split('#').next().unwrap_or_default().split_whitespace())
    {
        // Preserve named boundaries without exposing user-supplied names.
        if token == "--new" || token.starts_with("--new=") {
            if token == "--new=" {
                return Err(Malformed);
            }
            if items.len() >= 32 {
                return Err(Limit);
            }
            items.push(Vec::new());
        } else if let Some((flag, value)) = token.split_once('=') {
            let proto = match flag {
                "--filter-tcp" => "TCP",
                "--filter-udp" => "UDP",
                _ => continue,
            };
            if value.is_empty() {
                return Err(Malformed);
            }
            let row = items.last_mut().unwrap();
            if !row.contains(&proto) {
                row.push(proto)
            }
        }
    }
    if items.iter().all(Vec::is_empty) {
        return Err(Unsupported);
    }
    Ok(items)
}

fn queue(s: &str) -> Reading<bool> {
    let mut found = false;
    for line in s.lines() {
        let fields = line
            .split_whitespace()
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| Malformed)?;
        if fields.len() != 9 {
            return Err(Unsupported);
        }
        if fields[0] == 200 {
            if fields[1] == 0 {
                return Err(Malformed);
            }
            found = true;
        }
    }
    Ok(found)
}
fn label(s: &str) -> Text {
    let s = s.trim_matches(['\0', '\n', '\r', ' ', '"']);
    if s.is_empty() || s.len() > 128 || s.chars().any(char::is_control) {
        return Err(Malformed);
    }
    Ok(s.into())
}
fn route(s: &str) -> Text {
    let mut rows = s.lines();
    if !rows.next().is_some_and(|s| s.starts_with("Iface")) {
        return Err(Unsupported);
    }
    let mut best = None;
    for line in rows {
        let f = line.split_whitespace().collect::<Vec<_>>();
        if f.len() < 8 {
            return Err(Malformed);
        }
        if f[1] == "00000000"
            && f[7] == "00000000"
            && u32::from_str_radix(f[3], 16).map_err(|_| Malformed)? & 1 != 0
        {
            let metric = f[6].parse::<u32>().map_err(|_| Malformed)?;
            best = Some(best.map_or((metric, f[0]), |x: (u32, &str)| x.min((metric, f[0]))));
        }
    }
    label(best.ok_or(Missing)?.1)
}

struct LocalEngine(Reading<Vec<u32>>);
impl EngineInspector for LocalEngine {
    fn nfqws2(&self) -> Engine {
        let rows = self
            .0
            .as_ref()
            .map(|ps| {
                ps.iter()
                    .map(|&pid| Process {
                        pid,
                        argv: Vec::new(),
                    })
                    .collect()
            })
            .map_err(|e| *e);
        crate::engines::describe(rows, Err(Unmeasured), Err(Unmeasured))
    }
}

struct Inputs {
    before: Text,
    after: Text,
    mem: Text,
    uptime: Text,
    versions: Text,
    rules: Text,
}
impl CommandRunner for Inputs {
    fn read(&self, input: Input) -> Reading<&str> {
        match input {
            Input::StatBefore => &self.before,
            Input::StatAfter => &self.after,
            Input::MemInfo => &self.mem,
            Input::Uptime => &self.uptime,
            Input::Versions => &self.versions,
            Input::IptablesSave => &self.rules,
            Input::Metadata | Input::Ps => return Err(Unmeasured),
        }
        .as_deref()
        .map_err(|e| *e)
    }
}

async fn utility(version: bool) -> Text {
    let mut cmd = if version {
        let mut c = Command::new("/usr/sbin/iptables");
        c.arg("--version");
        c
    } else {
        let mut c = Command::new("/usr/sbin/iptables-save");
        c.args(["-c", "-t", "mangle"]);
        c
    };
    let mut child = cmd
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(error)?;
    let mut pipe = child.stdout.take().ok_or(Missing)?.take(LIMIT + 1);
    let result = timeout(Duration::from_secs(1), async {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).await.map_err(error)?;
        if bytes.len() > LIMIT as usize {
            return Err(Limit);
        }
        if !child.wait().await.map_err(error)?.success() {
            return Err(Denied);
        }
        String::from_utf8(bytes).map_err(|_| Malformed)
    })
    .await
    .unwrap_or(Err(Limit));
    if result.is_err() {
        let _ = child.kill().await;
    }
    result
}

pub async fn inspect(router: bool, previous: Option<String>) -> (Device, Option<String>) {
    let (mut device, mut inputs, openwrt) = tokio::task::spawn_blocking(move || {
        let openwrt = router && Path::new("/etc/openwrt_release").is_file();
        let (ps, args) = if openwrt {
            match processes() {
                Ok((s, a)) => (Ok(s), a),
                Err(e) => (Err(e), Err(e)),
            }
        } else {
            (Err(Unsupported), Err(Unsupported))
        };
        let disk = if args == Ok(true) {
            text(ARGS).and_then(|t| profiles(&t))
        } else {
            Err(Unmeasured)
        };
        let inputs = Inspector(Inputs {
            before: previous.ok_or(Unmeasured),
            after: text("/proc/stat"),
            mem: text("/proc/meminfo"),
            uptime: text("/proc/uptime"),
            versions: Err(Unmeasured),
            rules: Err(Unmeasured),
        });
        let model = if openwrt {
            text("/tmp/sysinfo/model").or_else(|_| text("/proc/device-tree/model"))
        } else {
            text("/proc/device-tree/model").or_else(|_| text("/sys/class/dmi/id/product_name"))
        }
        .and_then(|s| label(&s));
        let os = text("/etc/os-release")
            .and_then(|s| {
                label(
                    s.lines()
                        .find_map(|s| s.strip_prefix("PRETTY_NAME="))
                        .ok_or(Missing)?,
                )
            })
            .or_else(|_| {
                text("/etc/openwrt_release").and_then(|s| {
                    label(
                        s.lines()
                            .find_map(|s| s.strip_prefix("DISTRIB_DESCRIPTION="))
                            .ok_or(Missing)?
                            .trim_matches('\''),
                    )
                })
            });
        let interfaces = text("/proc/net/dev").and_then(|s| {
            let names = s
                .lines()
                .skip(2)
                .map(|l| label(l.split_once(':').ok_or(Malformed)?.0))
                .collect::<Reading<Vec<_>>>()?;
            if names.is_empty() || names.len() > 128 {
                return Err(Unsupported);
            }
            Ok(names)
        });
        let listener = if openwrt {
            text("/proc/net/netfilter/nfnetlink_queue").and_then(|s| queue(&s))
        } else {
            Err(Unsupported)
        };
        let device = Device {
            source: if openwrt { "openwrt" } else { "linux" },
            system: inputs.system(),
            model: model.into(),
            os: os.into(),
            interfaces: interfaces.into(),
            default_route: text("/proc/net/route").and_then(|s| route(&s)).into(),
            engine: LocalEngine(ps).nfqws2(),
            firewall: inputs.firewall(),
            listener: listener.into(),
            args: args.into(),
            profiles: disk.into(),
        };
        (device, inputs, openwrt)
    })
    .await
    .expect("local inspector task");
    if openwrt {
        inputs.0.versions = utility(true).await.and_then(|s| {
            let v = s.trim();
            if !v.starts_with("iptables v") || v.len() > 64 || v.chars().any(char::is_control) {
                return Err(Unsupported);
            }
            Ok(v.into())
        });
        if inputs
            .0
            .versions
            .as_ref()
            .is_ok_and(|s| s.ends_with(" (legacy)"))
        {
            inputs.0.rules = utility(false).await;
        }
        device.firewall = inputs.firewall();
    }
    (device, inputs.0.after.ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn listener_needs_evidence_and_profiles_never_echo_values() {
        assert_eq!(queue("200 123 0 2 65535 0 0 2 1\n"), Ok(true));
        assert_eq!(queue("2000 123 0 2 65535 0 0 2 1"), Ok(false));
        assert!(queue("200 1").is_err());
        assert_eq!(
            profiles("--filter-tcp=443 --secret=hidden # --new\n--new --filter-udp=443").unwrap(),
            [vec!["TCP"], vec!["UDP"]]
        );
    }
}

#[test]
fn m2d3_named_profile_boundaries_are_preserved() {
    let args =
        "--filter-tcp=443\n--new=googlevideo\n--filter-tcp=443\n--new=quic\n--filter-udp=443";
    assert_eq!(profiles("--filter-tcp=443 --new="), Err(Malformed));
    assert_eq!(
        profiles(args).unwrap(),
        [vec!["TCP"], vec!["TCP"], vec!["UDP"]]
    );
}
