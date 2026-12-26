//! A second, explicitly selected OUTPUT path. No rules are written here.
//! Socket marks and rule deltas are NOT evidence of a particular engine verdict.
use crate::platform::device;
use std::{io, path::Path};

pub(super) const MARK: u32 = 0x0b3e0000;

#[derive(Debug, thiserror::Error)]
#[error("socket mark unavailable")]
pub(super) struct MarkFailed;

#[derive(Clone, Copy)]
pub(super) enum PathKind {
    Default,
    Engine,
}

impl PathKind {
    pub fn prepare(self, socket: &impl std::os::fd::AsFd) -> io::Result<()> {
        if matches!(self, Self::Default) {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        {
            let s = socket2::SockRef::from(socket);
            s.set_mark(MARK)?;
            if s.mark()? == MARK {
                return Ok(());
            }
        }
        Err(io::Error::other("cannot select engine path"))
    }
}

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, PartialEq)]
pub(super) struct Window {
    port_id: u64,
    packets: [u64; 2],
}

// Deliberately narrow contract for iptables-legacy on the owner's GL-MT5000.
// Reject changed selectors, duplicates and stale/partial installations.
fn counters(save: &str) -> Result<[u64; 2]> {
    let mut counts = [None; 2];
    let mut lines = save
        .lines()
        .filter(|s| !s.is_empty() && !s.starts_with('#'));
    if lines.next() != Some("*mangle") || lines.next_back() != Some("COMMIT") {
        return Err("policy_unreadable");
    }
    for line in lines.filter(|s| s.contains("bnc-m3e-")) {
        let (count, rule) = line.split_once("] ").ok_or("policy_conflict")?;
        let (n, bytes) = count
            .strip_prefix('[')
            .and_then(|s| s.split_once(':'))
            .ok_or("policy_conflict")?;
        bytes.parse::<u64>().map_err(|_| "policy_conflict")?;
        let index = if rule.contains("bnc-m3e-tcp") { 0 } else { 1 };
        let p = ["tcp", "udp"][index];
        let tag = format!("bnc-m3e-{p}");
        let expected = format!(
            "-A OUTPUT -o eth1 -p {p} -m {p} --dport 443 -m mark --mark {MARK:#x} -m connbytes --connbytes 0:19 --connbytes-mode packets --connbytes-dir original -m comment --comment {tag} -j NFQUEUE --queue-num 200 --queue-bypass"
        );
        let normalized = rule
            .replace(&format!("\"{tag}\""), &tag)
            .replace(
                "--connbytes-dir original --connbytes-mode packets",
                "--connbytes-mode packets --connbytes-dir original",
            )
            .replace("--mark 0xb3e0000/0xffffffff ", "--mark 0xb3e0000 ");
        if normalized
            .split_whitespace()
            .ne(expected.split_whitespace())
            || counts[index].is_some()
        {
            return Err("policy_conflict");
        }
        counts[index] = Some(n.parse::<u64>().map_err(|_| "policy_conflict")?);
    }
    match counts {
        [Some(t), Some(u)] => Ok([t, u]),
        [None, None] => Err("policy_missing"),
        _ => Err("policy_conflict"),
    }
}

pub(super) async fn inspect() -> Result<Window> {
    if !Path::new("/etc/openwrt_release").is_file() {
        return Err("not_openwrt");
    }
    let v = device::utility(true)
        .await
        .map_err(|_| "policy_unreadable")?;
    if !v.trim().ends_with(" (legacy)") {
        return Err("policy_unreadable");
    }
    let rules = device::utility(false)
        .await
        .map_err(|_| "policy_unreadable")?;
    let packets = counters(&rules)?;
    let port_id = tokio::task::spawn_blocking(device::listener_200)
        .await
        .ok()
        .flatten()
        .ok_or("no_listener")?;
    Ok(Window { port_id, packets })
}

impl Window {
    pub(super) fn evidence(&self, after: &Result<Self>, h3: bool) -> &'static str {
        let i = usize::from(h3);
        match after {
            Ok(other) if self.port_id == other.port_id && other.packets[i] > self.packets[i] => {
                "counter_grew"
            }
            Ok(other) if self.port_id == other.port_id && other.packets[i] == self.packets[i] => {
                "no_delta"
            }
            _ => "window_lost",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const RULES: &str = r#"*mangle
[500:800] -A FORWARD -p udp -j NFQUEUE --queue-num 200
[4:30] -A OUTPUT -o eth1 -p tcp -m tcp --dport 443 -m mark --mark 0xb3e0000 -m connbytes --connbytes 0:19 --connbytes-mode packets --connbytes-dir original -m comment --comment "bnc-m3e-tcp" -j NFQUEUE --queue-num 200 --queue-bypass
[8:60] -A OUTPUT -o eth1 -p udp -m udp --dport 443 -m mark --mark 0xb3e0000 -m connbytes --connbytes 0:19 --connbytes-mode packets --connbytes-dir original -m comment --comment bnc-m3e-udp -j NFQUEUE --queue-num 200 --queue-bypass
COMMIT"#;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn socket_selection_is_per_socket_and_failure_is_explicit() {
        let tcp = tokio::net::TcpSocket::new_v4().unwrap();
        let udp = std::net::UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let direct = tokio::net::TcpSocket::new_v4().unwrap();
        PathKind::Default.prepare(&direct).unwrap();
        for result in [
            PathKind::Engine.prepare(&tcp),
            PathKind::Engine.prepare(&udp),
        ] {
            if let Err(error) = result {
                assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            }
        }
        let t = socket2::SockRef::from(&tcp).mark().unwrap();
        let u = socket2::SockRef::from(&udp).mark().unwrap();
        assert_eq!(t, u);
        assert!(matches!(t, 0 | MARK));
        assert_eq!(socket2::SockRef::from(&direct).mark().unwrap(), 0);
    }

    #[test]
    fn only_the_scoped_output_pair_counts() {
        assert_eq!(counters(RULES), Ok([4, 8]));
        assert_eq!(
            counters("*mangle\n[4:5] -A FORWARD -j NFQUEUE --queue-num 200\nCOMMIT"),
            Err("policy_missing")
        );
        for invalid in [
            RULES.replace("eth1", "eth2"),
            RULES.replace("0xb3e0000", "0x1"),
            RULES.replace("bnc-m3e-udp", "foreign"),
            RULES.replace("OUTPUT", "FORWARD"),
            RULES.replace(
                "COMMIT",
                &format!("{}\nCOMMIT", RULES.lines().nth(2).unwrap()),
            ),
        ] {
            assert_eq!(counters(&invalid), Err("policy_conflict"));
        }
    }
    #[test]
    fn never_infer_success_from_shared_queue_or_the_other_transport() {
        let before = Window {
            port_id: 9,
            packets: [4, 8],
        };
        let after = Ok(Window {
            port_id: 9,
            packets: [5, 8],
        });
        assert_eq!(before.evidence(&after, false), "counter_grew");
        assert_eq!(before.evidence(&after, true), "no_delta");
        assert_eq!(
            before.evidence(
                &Ok(Window {
                    port_id: 10,
                    packets: [7, 9]
                }),
                true
            ),
            "window_lost"
        );
        assert_eq!(before.evidence(&Err("no_listener"), false), "window_lost");
    }
}
