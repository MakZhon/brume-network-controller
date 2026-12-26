//! Local preview from stdin and an explicitly selected M3A fixture directory.
use brume_controller::policy::{MAX_INPUT, preview};
use std::{
    env,
    io::{self, Read},
    path::Path,
};

fn main() -> Result<(), String> {
    let mut args = env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        return Err("usage: m3f_preview <copies-directory> < catalog.json".into());
    };
    let mut bytes = Vec::new();
    io::stdin()
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let rows = preview(&bytes, Path::new(&path)).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(io::stdout().lock(), &rows).map_err(|e| e.to_string())?;
    println!();
    Ok(())
}
