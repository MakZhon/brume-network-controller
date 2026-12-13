use crate::domain::{
    InspectError::{Malformed, Unsupported},
    Memory, Platform, Reading, Rule,
};

pub(super) fn metadata(text: &str) -> Reading<Platform> {
    let platform: Platform = serde_json::from_str(text).map_err(|_| Malformed)?;
    if platform.schema_version != 1 {
        return Err(Unsupported);
    }
    for hash in [&platform.profile_sha256, &platform.release_sha256] {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Malformed);
        }
    }
    Ok(platform)
}

fn number(s: &str) -> Reading<u64> {
    s.parse().map_err(|_| Malformed)
}

pub(super) fn uptime(text: &str) -> Reading<u64> {
    let seconds = text.split_whitespace().next().ok_or(Malformed)?;
    let (whole, fraction) = seconds.split_once('.').ok_or(Malformed)?;
    number(fraction)?;
    number(whole)
}

pub(super) fn memory(text: &str) -> Reading<Memory> {
    let field = |key| {
        let line = text
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .ok_or(Malformed)?;
        number(line.trim().strip_suffix(" kB").ok_or(Malformed)?)
    };
    let total_kib = field("MemTotal:")?;
    if total_kib == 0 {
        return Err(Malformed);
    }
    let used_kib = total_kib
        .checked_sub(field("MemAvailable:")?)
        .ok_or(Malformed)?;
    Ok(Memory {
        total_kib,
        used_kib,
    })
}

fn ticks(text: &str) -> Reading<[u64; 8]> {
    let mut fields = text.lines().next().ok_or(Malformed)?.split_whitespace();
    if fields.next() != Some("cpu") {
        return Err(Malformed);
    }
    // guest and guest_nice are already included in user and nice.
    let mut values = [0; 8];
    for value in &mut values {
        *value = number(fields.next().ok_or(Malformed)?)?;
    }
    Ok(values)
}

pub(super) fn cpu_percent(before: &str, after: &str) -> Reading<u8> {
    let mut total = 0u128;
    let mut busy = 0u128;
    for (i, (a, b)) in ticks(before)?.into_iter().zip(ticks(after)?).enumerate() {
        let delta = u128::from(b.checked_sub(a).ok_or(Malformed)?);
        total += delta;
        if i != 3 && i != 4 {
            // idle and iowait
            busy += delta;
        }
    }
    if total == 0 {
        return Err(Malformed);
    }
    Ok(((busy * 100 + total / 2) / total) as u8)
}

// iptables-save quotes comments. Never interpret their contents as options.
// Handle the fixture syntax only. Ambiguous quoting should yield unknown.
fn rule_fields(mut rest: &str) -> Reading<Vec<&str>> {
    let mut fields = Vec::new();
    while !rest.is_empty() {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let token = &rest[..end];
        rest = rest[end..].trim_start();
        if token != "--comment" {
            if token.contains(['"', '\'', '\\']) {
                return Err(Unsupported);
            }
            fields.push(token);
            continue;
        }
        if let Some(quoted) = rest.strip_prefix('"') {
            let mut chars = quoted.chars();
            loop {
                match chars.next().ok_or(Malformed)? {
                    '\\' => {
                        chars.next().ok_or(Malformed)?;
                    }
                    '"' => break,
                    _ => {}
                }
            }
            rest = chars.as_str();
            if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                return Err(Malformed);
            }
            rest = rest.trim_start();
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            if end == 0 || rest[..end].contains(['"', '\'', '\\']) {
                return Err(Malformed);
            }
            rest = rest[end..].trim_start();
        }
    }
    Ok(fields)
}

// v1 contains one complete, counter-bearing mangle table.
pub(super) fn rules(text: &str, queue: u16) -> Reading<Vec<Rule>> {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'));
    if lines.next() != Some("*mangle") || lines.next_back() != Some("COMMIT") {
        return Err(Malformed);
    }
    let mut forward = false;
    let mut rules = Vec::new();
    for line in lines {
        if line.starts_with(':') {
            forward |= line.starts_with(":FORWARD ");
            continue;
        }
        let (counter, rule) = line.split_once(" -A ").ok_or(Malformed)?;
        let (packets, bytes) = counter
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.split_once(':'))
            .ok_or(Malformed)?;
        let (packets, bytes) = (number(packets)?, number(bytes)?);
        if rule.split_whitespace().next() != Some("FORWARD") {
            continue;
        }
        let fields = rule_fields(rule.trim_start())?;
        let option = |key: &str| fields.windows(2).find(|v| v[0] == key).map(|v| v[1]);
        if option("-j").ok_or(Malformed)? != "NFQUEUE" {
            continue;
        }
        let id: u16 = option("--queue-num")
            .ok_or(Malformed)?
            .parse()
            .map_err(|_| Malformed)?;
        if id == queue {
            let protocol = match option("-p") {
                Some(p @ ("tcp" | "udp")) => p.to_owned(),
                _ => return Err(Unsupported),
            };
            rules.push(Rule {
                protocol,
                packets,
                bytes,
            });
        }
    }
    if !forward {
        return Err(Malformed);
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_uses_deltas_and_excludes_guest_and_iowait() {
        let a = "cpu 100 0 0 0 0 0 0 0 0 0";
        let b = "cpu 102 0 0 5 3 0 0 0 2 0";
        assert_eq!(cpu_percent(a, b), Ok(20));
        assert_eq!(cpu_percent(a, a), Err(Malformed));
        assert_eq!(cpu_percent(b, a), Err(Malformed));
    }

    #[test]
    fn memory_requires_consistent_kib_measurements() {
        for text in [
            "MemTotal: 20 kB",
            "MemTotal: 20 kB\nMemAvailable: 21 kB",
            "MemTotal: 20 MB\nMemAvailable: 10 kB",
        ] {
            assert_eq!(memory(text), Err(Malformed));
        }
    }

    #[test]
    fn only_exact_queue_and_forward_match() {
        let text = "*mangle\n:FORWARD ACCEPT [0:0]\n[1:20] -A FORWARD -p tcp -j NFQUEUE --queue-num 2000\n[1:20] -A OUTPUT -p tcp -j NFQUEUE --queue-num 200\nCOMMIT";
        assert!(rules(text, 200).unwrap().is_empty());
        assert!(rules(text.trim_end_matches("COMMIT"), 200).is_err());
        assert!(rules("", 200).is_err());
    }

    #[test]
    fn unknown_schema_is_rejected() {
        let text = include_str!("../../tests/fixtures/v1/platform.json");
        assert!(matches!(
            metadata(&text.replace("\"schema_version\": 1", "\"schema_version\": 2")),
            Err(Unsupported)
        ));
    }
}
