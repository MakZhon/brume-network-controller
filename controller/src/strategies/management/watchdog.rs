use super::*;
use std::{
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    thread,
};

// Do not tie recovery to the HTTP future, terminal process group or a log pipe.
pub(super) fn arm(p: &Operation) -> io::Result<()> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.env_clear()
        .arg("--m3c-recover")
        .arg(&p.id)
        .arg(p.generation.to_string())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    // Only async-signal-safe calls in the forked child before exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let mut pipe = child.stdout.take().ok_or_else(conflict)?;
    thread::Builder::new().spawn(move || {
        let _ = child.wait();
    })?;
    let mut fd = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut byte = [0];
    if unsafe { libc::poll(&mut fd, 1, 2500) } != 1 || pipe.read(&mut byte)? != 1 || byte != [1] {
        return Err(conflict());
    }
    Ok(())
}

pub fn recover() -> io::Result<()> {
    let mut args = std::env::args().skip(2);
    let id = args.next().filter(|s| hex(s)).ok_or_else(stale)?;
    let generation = args.next().and_then(|s| s.parse().ok()).ok_or_else(stale)?;
    let store = Store::open(Path::new("local"), false)?;
    let p = {
        let _guard = store.lock()?;
        let s = store.load()?;
        let p = s.operation(&id, generation)?;
        if p.stage != Stage::Prepared || p.deadline.saturating_sub(now()?) > WINDOW {
            return Err(stale());
        }
        p.clone()
    };
    std::io::stdout().write_all(&[1])?;
    std::io::stdout().flush()?;
    let mut delay = p.deadline.saturating_sub(now()?).min(1000);
    loop {
        thread::sleep(Duration::from_millis(delay));
        let Some(next) = store.next_check(&p, now()?)? else {
            return Ok(());
        };
        delay = next;
    }
}

impl Store {
    // Retry OS errors only. Each tick takes the lock anew and verifies the
    // entire operation. The extra attempts never extend the confirmation window.
    pub(super) fn next_check(&self, p: &Operation, at: u64) -> io::Result<Option<u64>> {
        const RETRY_MS: u64 = 5000;
        let cutoff = p.deadline.saturating_add(RETRY_MS);
        match self.watch(p, at) {
            Ok(false) => return Ok(None),
            Ok(true) => {}
            Err(e) if e.raw_os_error().is_some() && at < cutoff => {}
            Err(e) => return Err(e),
        }
        let until = if at < p.deadline { p.deadline } else { cutoff };
        Ok(Some((until - at).min(1000)))
    }

    pub(super) fn watch(&self, expected: &Operation, at: u64) -> io::Result<bool> {
        let _guard = self.lock()?;
        let mut s = self.load()?;
        let Ok(p) = s.operation(&expected.id, expected.generation) else {
            return Ok(false);
        };
        if p.deadline != expected.deadline || p.from != expected.from || p.to != expected.to {
            return Err(conflict());
        }
        if at < p.deadline {
            return Ok(true);
        }
        self.finish(&mut s, Outcome::Expired)?;
        Ok(false)
    }
}
