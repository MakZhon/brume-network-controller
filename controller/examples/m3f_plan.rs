//! Offline reports only. Buffer the complete bounded report before stdout.
use brume_controller::policy::{MAX_INPUT, compare, compile, report_json};
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    path::PathBuf,
};

fn read(path: &PathBuf, side: &str) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    File::open(path)
        .and_then(|f| f.take(MAX_INPUT as u64 + 1).read_to_end(&mut buf))
        .map_err(|e| format!("{side}: {e}"))?;
    if buf.len() > MAX_INPUT {
        return Err(format!("{side}: catalog exceeds limits"));
    }
    Ok(buf)
}

fn main() -> Result<(), String> {
    const USAGE: &str = "usage: m3f_plan explain|project|diff <copies> <catalog.json> [after.json]";
    let mut args = env::args_os().skip(1);
    let op = args
        .next()
        .and_then(|x| x.into_string().ok())
        .ok_or(USAGE)?;
    let copies = PathBuf::from(args.next().ok_or(USAGE)?);
    let catalog = PathBuf::from(args.next().ok_or(USAGE)?);
    let output = match (op.as_str(), args.next(), args.next()) {
        ("diff", Some(after), None) => compare(
            &read(&catalog, "before")?,
            &read(&after.into(), "after")?,
            &copies,
        )?,
        ("project" | "explain", None, None) => {
            let engine =
                compile(&read(&catalog, "catalog")?, &copies).map_err(|e| e.to_string())?;
            if op == "project" {
                report_json(&engine.project())?
            } else {
                let mut request = Vec::new();
                io::stdin()
                    .take(4097)
                    .read_to_end(&mut request)
                    .map_err(|e| e.to_string())?;
                report_json(&engine.explain(&request).map_err(|e| e.to_string())?)?
            }
        }
        _ => return Err(USAGE.into()),
    };
    io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|e| e.to_string())
}
