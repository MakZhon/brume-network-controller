//! Read once at internet startup. Only this allowlisted projection survives.
pub mod management;
pub mod policy;
pub(crate) mod trials;
mod wire;

use crate::engines::profiles::{self, Group};
use aws_lc_rs::digest::{SHA256, digest};
use data_encoding::HEXLOWER;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
};

const MAX_FILES: usize = 16;
const ARGS_LIMIT: u64 = 128 * 1024;
const LABELS_LIMIT: u64 = 64 * 1024;

#[derive(Default, Serialize)]
pub(crate) struct Registry {
    copies: Vec<CopyInfo>,
    warnings: BTreeSet<&'static str>,
    #[serde(skip)]
    pub(crate) trials: trials::Trials,
}

#[derive(Serialize)]
struct CopyInfo {
    id: String,
    sha256: String,
    engine: &'static str,
    source: &'static str,
    parse: &'static str,
    groups: Vec<Group>,
    labels: Labels,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Labels {
    engine_version: Option<String>,
    worked_on: Option<String>,
    #[serde(default)]
    groups: BTreeMap<String, GroupLabel>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct GroupLabel {
    service: Option<String>,
    purpose: Option<String>,
}

fn printable(s: &str) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= 80
        && s.chars()
            .all(|c| matches!(c, '\'' | '"' | '\\') || c.escape_debug().count() == 1)
}

impl Labels {
    fn valid(&self, count: usize) -> bool {
        self.engine_version.as_deref().is_none_or(printable)
            && self.worked_on.as_deref().is_none_or(|s| {
                let format = time::macros::format_description!("[year]-[month]-[day]");
                s.len() == 10 && time::Date::parse(s, format).is_ok_and(|d| d.year() > 0)
            })
            && self.groups.iter().all(|(key, label)| {
                key.parse::<usize>()
                    .is_ok_and(|n| (1..=count).contains(&n) && n.to_string() == *key)
                    && label.service.as_deref().is_none_or(printable)
                    && label.purpose.as_deref().is_none_or(printable)
            })
    }
}

// Pin each path component on Linux/WSL. O_PATH lets us check the inode
// before opening it for reading, even if a directory entry is replaced.
fn pinned(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

fn directory(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

fn bounded(dir: &File, name: &str, limit: u64) -> io::Result<Vec<u8>> {
    let handle = File::options()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(pinned(dir).join(name))?;
    let meta = handle.metadata()?;
    if !meta.is_file() || meta.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    File::open(pinned(&handle))?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

pub(crate) fn valid_id(id: &str) -> bool {
    (1..=48).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

fn projection(id: String, bytes: &[u8]) -> CopyInfo {
    let parsed = std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| profiles::parse(s).ok());
    let (parse, groups) = match parsed {
        Some(p) => (if p.partial { "partial" } else { "recognized" }, p.groups),
        None => ("unavailable", Vec::new()),
    };
    CopyInfo {
        id,
        sha256: HEXLOWER.encode(digest(&SHA256, bytes).as_ref()),
        engine: "nfqws2",
        source: "local",
        parse,
        groups,
        labels: Labels::default(),
    }
}

impl Registry {
    pub(crate) fn load() -> Self {
        Self::from_local(Path::new("local"))
    }

    fn from_local(local: &Path) -> Self {
        let mut registry = Self::default();
        let dir = directory(local).and_then(|base| directory(&pinned(&base).join("strategies")));
        match dir {
            Ok(dir) => {
                registry.scan(&dir);
                registry.trials = trials::Trials::load(&dir, &registry.copies);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {
                registry.warnings.insert("directory");
            }
        }
        registry
    }

    fn scan(&mut self, dir: &File) {
        self.scan_copies(dir, true)
    }

    fn scan_copies(&mut self, dir: &File, with_labels: bool) {
        let Ok(entries) = fs::read_dir(pinned(dir)) else {
            self.warnings.insert("directory");
            return;
        };
        let mut ids = BTreeSet::new();
        for entry in entries {
            let Ok(entry) = entry else {
                self.warnings.insert("file");
                continue;
            };
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".args")) else {
                continue;
            };
            if !valid_id(id) || !entry.file_type().is_ok_and(|t| t.is_file()) {
                self.warnings.insert("file");
                continue;
            }
            ids.insert(id.to_owned());
            if ids.len() > MAX_FILES {
                ids.pop_last();
                self.warnings.insert("limit");
            }
        }
        let labels = if with_labels {
            self.read_labels(dir)
        } else {
            BTreeMap::new()
        };
        for id in ids {
            let Ok(bytes) = bounded(dir, &format!("{id}.args"), ARGS_LIMIT) else {
                self.warnings.insert("file");
                continue;
            };
            let mut copy = projection(id, &bytes);
            let groups = &copy.groups;
            let labels = labels
                .get(&copy.sha256)
                .and_then(|value| {
                    let valid = Labels::deserialize(value)
                        .ok()
                        .filter(|l| l.valid(groups.len()));
                    if valid.is_none() {
                        self.warnings.insert("labels");
                    }
                    valid
                })
                .unwrap_or_default();
            copy.labels = labels;
            self.copies.push(copy);
        }
    }

    fn read_labels(&mut self, dir: &File) -> BTreeMap<String, serde_json::Value> {
        match bounded(dir, "labels.json", LABELS_LIMIT) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return BTreeMap::new(),
            Ok(bytes) => {
                if let Ok(map) =
                    serde_json::from_slice::<BTreeMap<String, serde_json::Value>>(&bytes)
                {
                    if map
                        .keys()
                        .any(|key| key.len() != 64 || HEXLOWER.decode(key.as_bytes()).is_err())
                    {
                        self.warnings.insert("labels");
                    }
                    return map;
                }
            }
            Err(_) => {}
        }
        self.warnings.insert("labels");
        BTreeMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::unix::fs::symlink};

    #[test]
    fn local_copies_are_redacted_and_marks_follow_exact_bytes() {
        let local = std::env::temp_dir().join(format!("bnc-m3a-{}", std::process::id()));
        fs::create_dir(&local).unwrap();
        let dir = local.join("strategies");
        assert!(Registry::from_local(&local).copies.is_empty());
        fs::create_dir(&dir).unwrap();
        for name in ["demo-v2.args", "demo-v1.args", "labels.json"] {
            fs::copy(Path::new("../docs/examples/m3a").join(name), dir.join(name)).unwrap();
        }
        let file = dir.join("demo-v1.args");
        symlink(&file, dir.join("link.args")).unwrap();
        fs::write(dir.join("big.args"), vec![0; ARGS_LIMIT as usize + 1]).unwrap();
        let registry = Registry::from_local(&local);
        assert_eq!(registry.copies.len(), 2);
        let first = &registry.copies[0];
        assert_eq!(first.id, "demo-v1");
        assert_eq!(first.labels.worked_on.as_deref(), Some("2026-12-16"));
        let second = &registry.copies[1];
        assert_eq!(second.groups.len(), 3);
        assert_eq!(second.groups[2].filters[0].protocol, "UDP");
        assert!(second.labels.worked_on.is_none());
        File::options()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"\n# --new\n--new=hidden --filter-udp=80,443 --secret=/private")
            .unwrap();
        let changed = Registry::from_local(&local);
        assert!(changed.copies[0].labels.worked_on.is_none());
        assert_eq!(changed.copies[0].parse, "partial");
        let json = serde_json::to_value(&changed).unwrap();
        let groups = json["copies"][0]["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0]["filters"][0]["port"], 443);
        assert_eq!(groups[0]["hostlist"], true);
        assert!(groups[2]["filters"][0]["port"].is_null());
        for secret in [
            "demo-page",
            "media",
            "transport",
            "hidden",
            "private",
            "secret",
            "80,443",
        ] {
            assert!(!json.to_string().contains(secret));
        }
        for bad in [
            r#""worked_on":"2025-02-29""#,
            r#""groups":{"4":{}}"#,
            r#""engine_version":"a\nb""#,
        ] {
            fs::write(
                dir.join("labels.json"),
                format!(r#"{{"{}":{{{bad}}}}}"#, second.sha256),
            )
            .unwrap();
            assert!(Registry::from_local(&local).warnings.contains("labels"));
        }
        fs::remove_dir_all(local).unwrap();
    }
}
