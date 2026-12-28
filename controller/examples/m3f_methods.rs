//! Offline only. The caller supplies JSON on stdin, never a path.
use brume_controller::engines::zapret2::{Catalog, MAX_INPUT};
use std::io::{self, Read};

fn main() -> Result<(), String> {
    let catalog = Catalog::embedded()?;
    let args: Vec<_> = std::env::args().skip(1).take(3).collect();
    let out = io::stdout().lock();
    match args.as_slice() {
        [cmd] if cmd == "list" => serde_json::to_writer_pretty(out, &catalog),
        [cmd, name] if cmd == "show" => serde_json::to_writer_pretty(out, catalog.method(name)?),
        [cmd] if cmd == "check" => {
            let mut bytes = Vec::new();
            io::stdin()
                .take(MAX_INPUT as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            serde_json::to_writer_pretty(out, &catalog.check(&bytes)?)
        }
        _ => return Err("usage: m3f_methods list | show ID | check < call.json".into()),
    }
    .map_err(|e| e.to_string())?;
    println!();
    Ok(())
}
