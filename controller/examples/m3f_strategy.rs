//! Local files for policy preview only. Resource names are never paths.
use brume_controller::{
    engines::zapret2::{
        Catalog,
        strategy::{Diagnostic, MAX_REQUEST},
    },
    policy,
};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
};

fn read(reader: impl Read, limit: usize, path: &'static str) -> Result<Vec<u8>, Diagnostic> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Diagnostic::new("read_error", "Ошибка чтения данных", path))?;
    Ok(bytes)
}

fn run() -> Result<Vec<u8>, Diagnostic> {
    let args: Vec<_> = std::env::args_os().skip(1).take(5).collect();
    let usage = || {
        Diagnostic::new(
            "usage",
            "Укажите check или assess КОПИИ КАТАЛОГ ID",
            "command",
        )
    };
    let policy = match args.as_slice() {
        [cmd] if cmd == "check" => None,
        [cmd, copies, file, id] if cmd == "assess" => {
            Some((copies, file, id.to_str().ok_or_else(usage)?))
        }
        _ => return Err(usage()),
    };
    let catalog = Catalog::embedded()
        .map_err(|_| Diagnostic::new("catalog_error", "Ошибка справочника методов", "catalog"))?;
    let report = catalog.check_strategy(&read(io::stdin().lock(), MAX_REQUEST, "$")?)?;
    if let Some((copies, file, id)) = policy {
        let file = File::open(file)
            .map_err(|_| Diagnostic::new("read_error", "Не удалось открыть каталог", "catalog"))?;
        return report
            .assess(
                Path::new(copies),
                &read(file, policy::MAX_INPUT, "catalog")?,
                id,
            )?
            .json_line();
    }
    report.json_line()
}

fn main() -> ExitCode {
    match run() {
        Ok(bytes) if io::stdout().lock().write_all(&bytes).is_ok() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(error) => {
            let mut err = io::stderr().lock();
            let _ = serde_json::to_writer(&mut err, &error);
            let _ = writeln!(err);
            ExitCode::FAILURE
        }
    }
}
