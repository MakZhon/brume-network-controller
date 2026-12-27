//! One synthetic observation on stdin. No socket access or process execution.
use brume_controller::policy::{MAX_INPUT, compile};
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let (Some(copies), Some(catalog), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: m3f_match <copies-directory> <catalog.json> < request.json".into());
    };
    let mut bytes = Vec::new();
    File::open(catalog)?
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut bytes)?;
    let engine = compile(&bytes, Path::new(&copies)).map_err(|e| e.to_string())?;
    let mut input = Vec::new();
    io::stdin().take(4097).read_to_end(&mut input)?;
    let decision = engine.decide(&input).map_err(|e| e.to_string())?;
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, &decision)?;
    writeln!(out)?;
    Ok(())
}
