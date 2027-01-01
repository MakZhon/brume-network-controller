//! Offline stdin/stdout adapter for the shared analyzer.
use brume_controller::probe::{MAX_BYTES, replay};
use std::{
    io::{self, Read, Write},
    process::ExitCode,
};

fn run() -> Result<(), &'static str> {
    if std::env::args_os().nth(1).is_some() {
        return Err("stdin_only");
    }
    let mut buf = vec![];
    io::stdin()
        .lock()
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|_| "read_error")?;
    let mut json = serde_json::to_vec(&replay(&buf)?).map_err(|_| "encode_error")?;
    json.push(b'\n');
    io::stdout()
        .lock()
        .write_all(&json)
        .map_err(|_| "write_error")
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("probe_replay: {reason}");
            ExitCode::FAILURE
        }
    }
}
