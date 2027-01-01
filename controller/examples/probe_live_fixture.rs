use std::io::{self, Read, Write};
fn main() {
    let mut bytes = Vec::new();
    let result = io::stdin()
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()
        .and_then(|_| brume_controller::probe::live::fixture(&bytes))
        .and_then(|out| io::stdout().write_all(&out).ok());
    if result.is_none() {
        eprintln!("invalid fixture");
        std::process::exit(1)
    }
}
