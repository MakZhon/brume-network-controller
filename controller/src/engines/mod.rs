pub(crate) mod profiles;
pub mod zapret2;

use crate::{
    domain::{
        Engine, EngineState,
        InspectError::{Malformed, Unmeasured},
        Process, Reading,
    },
    platform::{CommandRunner, Input, Inspector},
};

pub trait EngineInspector {
    fn nfqws2(&self) -> Engine;
}

impl<R: CommandRunner> EngineInspector for Inspector<R> {
    fn nfqws2(&self) -> Engine {
        let processes = self.0.read(Input::Ps).and_then(processes);
        describe(processes, self.version("nfqws2"), self.version("Lua"))
    }
}

pub(crate) fn describe(
    processes: Reading<Vec<Process>>,
    version: Reading<String>,
    lua_version: Reading<String>,
) -> Engine {
    let state = match processes.as_deref() {
        Ok([]) => EngineState::Stopped,
        Ok([_]) => EngineState::Running,
        Ok(_) => EngineState::Multiple,
        Err(_) => EngineState::Unknown,
    };
    Engine {
        name: "nfqws2",
        state,
        processes: processes.into(),
        version: version.into(),
        lua_version: lua_version.into(),
        active_queue: Err(Unmeasured).into(),
        last_exit: Err(Unmeasured).into(),
        ownership: "external",
    }
}

fn processes(text: &str) -> Reading<Vec<Process>> {
    let mut lines = text.lines();
    let header = lines.next().ok_or(Malformed)?;
    if !header
        .split_whitespace()
        .eq(["PID", "USER", "VSZ", "STAT", "COMMAND"])
    {
        return Err(Malformed);
    }
    let mut found = Vec::new();
    let mut has_rows = false;
    for line in lines {
        let mut fields = line.split_whitespace();
        let pid: u32 = fields
            .next()
            .ok_or(Malformed)?
            .parse()
            .map_err(|_| Malformed)?;
        let state = fields.nth(2).ok_or(Malformed)?;
        let command = fields.next().ok_or(Malformed)?;
        has_rows = true;
        // The Brume init script changes directory to /opt/zapret2 first.
        // Match only the command column and never export an arbitrary path.
        if !matches!(
            command,
            "nfqws2"
                | "./nfqws2"
                | "/opt/zapret2/nfqws2"
                | "./nfq2/nfqws2"
                | "nfq2/nfqws2"
                | "/opt/zapret2/nfq2/nfqws2"
        ) {
            continue;
        }
        if !state.starts_with(['S', 'R', 'D']) {
            return Err(Malformed);
        }
        // Never forward arbitrary process arguments to the API.
        let mut argv = vec![command.to_owned()];
        argv.extend(fields.map(|arg| match arg {
            "@/opt/zapret2/youtube-working.args" => arg.to_owned(),
            _ => "[redacted]".to_owned(),
        }));
        found.push(Process { pid, argv });
    }
    if !has_rows {
        return Err(Malformed);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrecognized_arguments_are_not_exported() {
        let ps = "PID USER VSZ STAT COMMAND\n1 nobody 1200 S nfqws2 --unexpected";
        let rows = processes(ps).unwrap();
        assert_eq!(rows[0].argv, ["nfqws2", "[redacted]"]);
    }

    #[test]
    fn truncated_ps_does_not_imply_stopped() {
        assert!(processes("PID USER VSZ STAT COMMAND").is_err());
        assert!(processes("PID USER VSZ STAT COMMAND\n123 root").is_err());
    }
}
