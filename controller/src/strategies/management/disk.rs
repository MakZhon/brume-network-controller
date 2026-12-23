use super::*;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::sync::Mutex;

pub(super) struct Store {
    root: File,
    // Under the directory lock, only the detached expiry handler can make
    // a legitimate change between two accesses by the API.
    expected: Option<Mutex<Option<Stand>>>,
}

fn private_dir(path: &Path, create: bool) -> io::Result<File> {
    if create {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
    }
    let dir = directory(path)?;
    let meta = dir.metadata()?;
    if meta.mode() & 0o777 != 0o700 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other("Expected private directory (0700)"));
    }
    Ok(dir)
}

fn hash(bytes: &[u8]) -> String {
    HEXLOWER.encode(digest(&SHA256, bytes).as_ref())
}

fn write_file(dir: &File, name: &str, bytes: &[u8], replace: bool) -> io::Result<()> {
    let parent = pinned(dir);
    let path = parent.join(name);
    if let Ok(meta) = path.symlink_metadata()
        && (!replace || !meta.is_file() || meta.nlink() != 1)
    {
        return Err(conflict());
    }
    let tmp = parent.join(format!(".tmp-{}", random()?));
    let mut out = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    let result = (|| {
        out.write_all(bytes)?;
        out.sync_all()?;
        if replace {
            fs::rename(&tmp, path)?;
        } else {
            fs::hard_link(&tmp, path)?;
            fs::remove_file(&tmp)?;
        }
        File::open(parent)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    state: Stand,
    checksum: String,
}

impl Store {
    pub fn open(local: &Path, create: bool) -> io::Result<Self> {
        if create
            && let Err(e) = fs::DirBuilder::new().mode(0o700).create(local)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        let parent = directory(local)?;
        let root = private_dir(&pinned(&parent).join("m3c"), create)?;
        if create {
            File::open(pinned(&parent))?.sync_all()?;
        }
        Ok(Self {
            root,
            expected: create.then(Mutex::default),
        })
    }

    // Independent open descriptions: flock is released on drop, also after SIGKILL.
    pub fn lock(&self) -> io::Result<File> {
        let guard = File::open(pinned(&self.root))?;
        guard.lock()?;
        Ok(guard)
    }

    pub fn initialize(&self) -> io::Result<File> {
        let _guard = self.lock()?;
        let root = pinned(&self.root);
        let fresh = fs::read_dir(&root)?.next().is_none();
        if fresh {
            write_file(&self.root, "owner.lock", b"", false)?;
        }
        let handle = File::options()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(root.join("owner.lock"))?;
        if !handle.metadata()?.is_file() {
            return Err(conflict());
        }
        let owner = File::open(pinned(&handle))?;
        owner
            .try_lock()
            .map_err(|_| io::Error::other("Stand already in use"))?;
        if fresh {
            let candidates = private_dir(&root.join("candidates"), true)?;
            let first = include_bytes!("../../../../docs/examples/m3a/demo-v1.args");
            write_file(&candidates, "demo-v1.args", first, false)?;
            write_file(
                &candidates,
                "demo-v2.args",
                include_bytes!("../../../../docs/examples/m3a/demo-v2.args"),
                false,
            )?;
            let base = Revision {
                id: "demo-v1".into(),
                sha256: hash(first),
            };
            self.snapshot(&base, first)?;
            self.save(&Stand {
                generation: 0,
                active: base.clone(),
                confirmed: base,
                previous: None,
                pending: None,
                history: vec![],
            })?;
        } else {
            let mut state = self.load()?;
            if state.pending.is_some() {
                self.finish(&mut state, Outcome::Restart)?;
            }
        }
        Ok(owner)
    }

    pub fn token(&self, token: &str) -> io::Result<()> {
        write_file(&self.root, "token", format!("{token}\n").as_bytes(), true)
    }

    pub fn catalog(&self) -> io::Result<Registry> {
        let dir = private_dir(&pinned(&self.root).join("candidates"), false)?;
        let mut registry = Registry::default();
        registry.scan_copies(&dir, false);
        Ok(registry)
    }

    pub fn candidate(&self, id: &str) -> io::Result<Vec<u8>> {
        if !valid_id(id) {
            return Err(stale());
        }
        let dir = private_dir(&pinned(&self.root).join("candidates"), false)?;
        let mut registry = Registry::default();
        registry.scan_copies(&dir, false);
        if !registry
            .copies
            .iter()
            .any(|c| c.id == id && c.parse != "unavailable")
        {
            return Err(stale());
        }
        bounded(&dir, &format!("{id}.args"), ARGS_LIMIT).map_err(|_| stale())
    }

    pub fn bytes(&self, r: &Revision) -> io::Result<Vec<u8>> {
        if !r.valid() {
            return Err(conflict());
        }
        let bytes = bounded(&self.root, &format!("{}.snap", r.sha256), ARGS_LIMIT)?;
        if hash(&bytes) != r.sha256 {
            return Err(conflict());
        }
        Ok(bytes)
    }

    pub fn snapshot(&self, r: &Revision, bytes: &[u8]) -> io::Result<()> {
        if !r.valid() || hash(bytes) != r.sha256 {
            return Err(conflict());
        }
        let name = format!("{}.snap", r.sha256);
        if pinned(&self.root).join(&name).symlink_metadata().is_err() {
            write_file(&self.root, &name, bytes, false)?;
        }
        self.bytes(r)?;
        Ok(())
    }

    // Only before prepare, with no pending operation. At most three snapshots.
    pub fn prune(&self, s: &Stand) -> io::Result<()> {
        for entry in fs::read_dir(pinned(&self.root))? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(sha) = name.to_str().and_then(|v| v.strip_suffix(".snap"))
                && hex(sha)
                && sha != s.confirmed.sha256
                && s.previous.as_ref().is_none_or(|r| r.sha256 != sha)
            {
                if !entry.file_type()?.is_file()
                    || hash(&bounded(&self.root, &format!("{sha}.snap"), ARGS_LIMIT)?) != sha
                {
                    return Err(conflict());
                }
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }

    fn manifest(&self) -> io::Result<Stand> {
        let bytes = bounded(&self.root, "manifest.json", 64 * 1024)?;
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        if serde_json::to_vec(&manifest)? != bytes {
            return Err(conflict());
        }
        let Manifest { state, checksum } = manifest;
        if hash(&serde_json::to_vec(&state)?) != checksum || !state.valid() {
            return Err(conflict());
        }
        Ok(state)
    }

    pub fn load(&self) -> io::Result<Stand> {
        let state = self.manifest()?;
        if let Some(expected) = &self.expected {
            let mut last = expected.lock().map_err(|_| conflict())?;
            if let Some(old) = last.as_ref()
                && old != &state
            {
                let mut expired = old.clone();
                let event = state.history.first().ok_or_else(conflict)?;
                if old.pending.as_ref().ok_or_else(conflict)?.deadline > now()? {
                    return Err(conflict());
                }
                expired.transition(Outcome::Expired, event.at_ms)?;
                if expired != state {
                    return Err(conflict());
                }
            }
            *last = Some(state.clone());
        }
        self.bytes(&state.confirmed)?;
        if let Some(r) = &state.previous {
            self.bytes(r)?;
        }
        if let Some(p) = &state.pending {
            self.bytes(&p.to)?;
        }
        Ok(state)
    }

    pub fn save(&self, state: &Stand) -> io::Result<()> {
        if !state.valid() {
            return Err(conflict());
        }
        let manifest = Manifest {
            checksum: hash(&serde_json::to_vec(state)?),
            state: state.clone(),
        };
        if let Some(expected) = &self.expected
            && let Some(last) = expected.lock().map_err(|_| conflict())?.as_ref()
            && *last != self.manifest()?
        {
            return Err(conflict());
        }
        write_file(
            &self.root,
            "manifest.json",
            &serde_json::to_vec(&manifest)?,
            true,
        )?;
        if let Some(expected) = &self.expected {
            *expected.lock().map_err(|_| conflict())? = Some(state.clone());
        }
        Ok(())
    }

    pub fn finish(&self, s: &mut Stand, outcome: Outcome) -> io::Result<()> {
        s.finish(outcome)?;
        self.save(s)?;
        if self.load()? != *s {
            return Err(conflict());
        }
        Ok(())
    }
}
