//! Local pointer only. A single atomic manifest is both the pointer and journal.
use super::*;
use disk::Store;
use std::{
    io::Write,
    net::SocketAddrV4,
    time::{Duration, SystemTime},
};

mod disk;
mod http;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod library;
#[cfg(test)]
mod tests;
mod watchdog;
pub use http::start;
pub use watchdog::recover;

const WINDOW: u64 = 60_000;
const HISTORY: usize = 32;

pub(crate) fn random() -> io::Result<String> {
    let mut bytes = [0; 32];
    aws_lc_rs::rand::fill(&mut bytes).map_err(|_| io::Error::other("Randomness unavailable"))?;
    Ok(HEXLOWER.encode(&bytes))
}
fn hex(s: &str) -> bool {
    s.len() == 64 && HEXLOWER.decode(s.as_bytes()).is_ok()
}
fn conflict() -> io::Error {
    io::Error::other("Storage conflict; inspect local/m3c before proceeding")
}
fn stale() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn now() -> io::Result<u64> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // Same epoch in the API and detached helper; includes Linux suspend time.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000)
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    id: String,
    sha256: String,
}
impl Revision {
    fn valid(&self) -> bool {
        valid_id(&self.id) && hex(&self.sha256)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Prepared,
    Checking,
    Waiting,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    id: String,
    generation: u64,
    from: Revision,
    to: Revision,
    deadline: u64,
    stage: Stage,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Confirmed,
    Manual,
    Expired,
    Restart,
    NotReady,
    CheckFailed,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    at_ms: u64,
    operation: Operation,
    outcome: Outcome,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stand {
    generation: u64,
    active: Revision,
    confirmed: Revision,
    previous: Option<Revision>,
    pending: Option<Operation>,
    history: Vec<Event>,
}

impl Stand {
    fn valid(&self) -> bool {
        self.generation < 9_007_199_254_740_990
            && self.history.len() <= HISTORY
            && self.confirmed.valid()
            && self.previous.as_ref().is_none_or(Revision::valid)
            && match &self.pending {
                None => self.active == self.confirmed,
                Some(p) => {
                    hex(&p.id)
                        && p.generation == self.generation
                        && p.from == self.confirmed
                        && p.to.valid()
                        && p.to.sha256 != p.from.sha256
                        && &self.active
                            == if p.stage == Stage::Prepared {
                                &p.from
                            } else {
                                &p.to
                            }
                }
            }
    }
    fn operation(&self, id: &str, generation: u64) -> io::Result<&Operation> {
        self.pending
            .as_ref()
            .filter(|p| p.id == id && p.generation == generation)
            .ok_or_else(stale)
    }
    fn finish(&mut self, outcome: Outcome) -> io::Result<()> {
        let at_ms = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.transition(outcome, at_ms)
    }
    fn transition(&mut self, outcome: Outcome, at_ms: u64) -> io::Result<()> {
        let operation = self.pending.take().ok_or_else(stale)?;
        if outcome == Outcome::Confirmed {
            if operation.stage != Stage::Waiting {
                return Err(stale());
            }
            self.previous = Some(self.confirmed.clone());
            self.confirmed = self.active.clone();
        } else {
            self.active = self.confirmed.clone();
        }
        self.generation += 1;
        self.history.insert(
            0,
            Event {
                operation,
                outcome,
                at_ms,
            },
        );
        self.history.truncate(HISTORY);
        Ok(())
    }
}

#[derive(Clone, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
enum Choice {
    Candidate { id: String },
    Previous {},
}
struct Plan {
    key: String,
    expires: u64,
    generation: u64,
    from: Revision,
    to: Revision,
    choice: Choice,
}

impl Store {
    fn target(&self, s: &Stand, choice: &Choice) -> io::Result<(CopyInfo, Vec<u8>)> {
        let (id, bytes) = match choice {
            Choice::Candidate { id } => (id.clone(), self.candidate(id)?),
            Choice::Previous {} => {
                let r = s.previous.as_ref().ok_or_else(stale)?;
                (r.id.clone(), self.bytes(r)?)
            }
        };
        let copy = projection(id, &bytes);
        if copy.parse == "unavailable" {
            return Err(stale());
        }
        Ok((copy, bytes))
    }

    fn prepare(&self, plan: Plan) -> io::Result<Operation> {
        let _guard = self.lock()?;
        let mut s = self.load()?;
        if s.pending.is_some() || plan.generation != s.generation || plan.from != s.active {
            return Err(stale());
        }
        let (copy, bytes) = self.target(&s, &plan.choice)?;
        if copy.sha256 != plan.to.sha256
            || copy.id != plan.to.id
            || copy.sha256 == s.active.sha256
            || now()? >= plan.expires
        {
            return Err(stale());
        }
        self.prune(&s)?;
        self.snapshot(&plan.to, &bytes)?;
        s.generation += 1;
        let p = Operation {
            id: random()?,
            generation: s.generation,
            from: s.confirmed.clone(),
            to: plan.to,
            deadline: now()? + WINDOW,
            stage: Stage::Prepared,
        };
        s.pending = Some(p.clone());
        self.save(&s)?;
        Ok(p)
    }

    fn activate(
        &self,
        p: &Operation,
        ready: bool,
        check: impl FnOnce(&CopyInfo) -> bool,
    ) -> io::Result<()> {
        let _guard = self.lock()?;
        let mut s = self.load()?;
        if s.operation(&p.id, p.generation)? != p {
            return Err(stale());
        }
        if !ready || now()? >= p.deadline {
            self.finish(
                &mut s,
                if ready {
                    Outcome::Expired
                } else {
                    Outcome::NotReady
                },
            )?;
            return Err(stale());
        }
        s.active = p.to.clone();
        s.pending.as_mut().unwrap().stage = Stage::Checking;
        self.save(&s)?;
        let actual = self.load()?;
        if actual != s {
            return Err(conflict());
        }
        let copy = projection(actual.active.id.clone(), &self.bytes(&actual.active)?);
        if !check(&copy) || now()? >= p.deadline {
            self.finish(&mut s, Outcome::CheckFailed)?;
            return Err(stale());
        }
        s.pending.as_mut().unwrap().stage = Stage::Waiting;
        self.save(&s)
    }

    fn decide(
        &self,
        id: &str,
        generation: u64,
        confirm: bool,
        clock: impl FnOnce() -> io::Result<u64>,
    ) -> io::Result<()> {
        let _guard = self.lock()?;
        let mut s = self.load()?;
        let p = s.operation(id, generation)?;
        if p.stage != Stage::Waiting {
            return Err(stale());
        }
        if clock()? >= p.deadline {
            self.finish(&mut s, Outcome::Expired)?;
            // A late confirmation must fail. A requested rollback just completed.
            return if confirm { Err(stale()) } else { Ok(()) };
        }
        self.finish(
            &mut s,
            if confirm {
                Outcome::Confirmed
            } else {
                Outcome::Manual
            },
        )
    }
}
