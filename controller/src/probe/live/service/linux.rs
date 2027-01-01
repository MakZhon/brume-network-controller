//! Receive only. PACKET sockets start with protocol zero; bind is always last.
use super::*;
use libc::{sock_filter as Ins, sock_fprog, sockaddr_ll};
use std::{
    ffi::{CStr, CString},
    mem::size_of,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};
const SNAP: u32 = 4608;
fn instruction(code: u16, k: u32, jt: u8, jf: u8) -> Ins {
    Ins { code, k, jt, jf }
}
fn program(clients: &[IpAddr]) -> Vec<Ins> {
    let mut code = vec![];
    // Ethernet, optionally one 802.1Q/802.1ad tag. Every failed comparison
    // skips to the next complete alternative. Out-of-bounds loads reject.
    for tag in [None, Some(0x8100), Some(0x88a8)] {
        for ip in clients {
            let (proto, offsets, octets) = match ip {
                IpAddr::V4(v) => (0x800, [12, 16], v.octets().to_vec()),
                IpAddr::V6(v) => (0x86dd, [8, 24], v.octets().to_vec()),
            };
            for offset in offsets {
                let mut tests = vec![];
                let mut base = 14;
                if let Some(tag) = tag {
                    tests.push((0x28, 12, tag));
                    base += 4
                }
                tests.push((0x28, base - 2, proto));
                for (i, v) in octets.as_chunks::<4>().0.iter().enumerate() {
                    tests.push((
                        0x20,
                        base + offset + 4 * i as u32,
                        u32::from_be_bytes([v[0], v[1], v[2], v[3]]),
                    ));
                }
                let mut remaining = tests.len();
                for (load, pos, value) in tests {
                    remaining -= 1;
                    code.push(instruction(load, pos, 0, 0));
                    code.push(instruction(0x15, value, 0, (2 * remaining + 1) as u8));
                }
                code.push(instruction(6, SNAP, 0, 0));
            }
        }
    }
    code.push(instruction(6, 0, 0, 0));
    code
}
fn ethernet(b: &[u8]) -> Option<&[u8]> {
    let (proto, i) = match word(b, 12)? {
        0x8100 | 0x88a8 => (word(b, 16)?, 18),
        p => (p, 14),
    };
    match (proto, b.get(i)? >> 4) {
        (0x800, 4) | (0x86dd, 6) => b.get(i..),
        _ => None,
    }
}
fn check(n: i32, err: Error) -> Result<i32, Error> {
    if n < 0 { Err(err) } else { Ok(n) }
}
fn index(name: &CStr) -> Result<i32, Error> {
    // SAFETY: CString is NUL terminated for the duration of this lookup.
    match unsafe { libc::if_nametoindex(name.as_ptr()) } as i32 {
        0 => Err("interface"),
        n => Ok(n),
    }
}
fn local(name: &CStr, scope: &Scope) -> Result<Vec<IpAddr>, Error> {
    let mut head = std::ptr::null_mut();
    let mut addresses = vec![];
    let mut lan = vec![];
    let mut ethernet = false;
    // SAFETY: walk the OS-owned list until null, discriminating sockaddr by
    // family before each cast; copy addresses and free exactly once.
    unsafe {
        check(libc::getifaddrs(&mut head), "interface")?;
        let mut it = head;
        while let Some(entry) = it.as_ref() {
            it = entry.ifa_next;
            let Some(addr) = entry.ifa_addr.as_ref() else {
                continue;
            };
            let selected = CStr::from_ptr(entry.ifa_name) == name;
            let ip = match addr.sa_family as i32 {
                libc::AF_PACKET if selected => {
                    ethernet =
                        (*entry.ifa_addr.cast::<sockaddr_ll>()).sll_hatype == libc::ARPHRD_ETHER;
                    continue;
                }
                libc::AF_INET => IpAddr::from(
                    (*entry.ifa_addr.cast::<libc::sockaddr_in>())
                        .sin_addr
                        .s_addr
                        .to_ne_bytes(),
                ),
                libc::AF_INET6 => IpAddr::from(
                    (*entry.ifa_addr.cast::<libc::sockaddr_in6>())
                        .sin6_addr
                        .s6_addr,
                ),
                _ => continue,
            };
            addresses.push(ip);
            if selected && entry.ifa_flags & libc::IFF_UP as u32 != 0 {
                lan.push(ip)
            }
        }
        libc::freeifaddrs(head);
    }
    if !ethernet
        || !scope
            .nets
            .iter()
            .all(|n| lan.iter().any(|ip| n.contains(*ip)))
    {
        return Err("interface");
    }
    Ok(addresses)
}
struct Socket {
    fd: OwnedFd,
    name: CString,
    id: i32,
    received: u64,
    queued: u64,
}
impl Socket {
    fn option<T>(&self, opt: i32, value: &T) -> Result<(), Error> {
        // SAFETY: caller supplies a Linux socket option with matching ABI.
        check(
            unsafe {
                libc::setsockopt(
                    self.fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    opt,
                    std::ptr::from_ref(value).cast(),
                    size_of::<T>() as _,
                )
            },
            "filter",
        )?;
        Ok(())
    }
}
trait Setup: Sized {
    fn inactive(scope: &Scope, a: &mut Analyzer) -> Result<Self, Error>;
    fn filter(&self, code: &mut [Ins]) -> Result<(), Error>;
    fn bind(&self) -> Result<(), Error>;
}
fn activate<T: Setup>(scope: &Scope, a: &mut Analyzer) -> Result<T, Error> {
    let socket = T::inactive(scope, a)?;
    socket.filter(&mut program(&a.clients))?;
    socket.bind()?;
    Ok(socket)
}
impl Setup for Socket {
    fn inactive(scope: &Scope, a: &mut Analyzer) -> Result<Self, Error> {
        let name = CString::new(scope.lan.as_str()).map_err(|_| "interface")?;
        let id = index(&name)?;
        a.gateways = local(&name, scope)?;
        if a.clients.iter().any(|v| a.gateways.contains(v)) {
            return Err("gateway");
        }
        // SAFETY: successful socket returns a fresh descriptor, owned only here.
        let fd = unsafe {
            OwnedFd::from_raw_fd(check(
                libc::socket(
                    libc::AF_PACKET,
                    libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                    0,
                ),
                "permission",
            )?)
        };
        Ok(Self {
            fd,
            name,
            id,
            received: 0,
            queued: 0,
        })
    }
    fn filter(&self, code: &mut [Ins]) -> Result<(), Error> {
        self.option(libc::SO_RCVBUF, &262144i32)?;
        self.option(
            libc::SO_ATTACH_FILTER,
            &sock_fprog {
                len: code.len() as _,
                filter: code.as_mut_ptr(),
            },
        )
    }
    fn bind(&self) -> Result<(), Error> {
        if index(&self.name)? != self.id {
            return Err("interface");
        }
        // SAFETY: sockaddr_ll is a plain C struct, fully initialized here.
        unsafe {
            let mut addr: sockaddr_ll = std::mem::zeroed();
            addr.sll_family = libc::AF_PACKET as _;
            addr.sll_protocol = 3u16.to_be();
            addr.sll_ifindex = self.id;
            check(
                libc::bind(
                    self.fd.as_raw_fd(),
                    std::ptr::from_ref(&addr).cast(),
                    size_of::<sockaddr_ll>() as _,
                ),
                "bind",
            )?;
        }
        Ok(())
    }
}
pub(super) fn open(scope: &Scope, a: &mut Analyzer) -> Result<Box<dyn Source>, Error> {
    Ok(Box::new(activate::<Socket>(scope, a)?))
}
fn accumulate(q: &mut Quality, delta: Option<u32>) {
    q.dropped = q.dropped.zip(delta).map(|(a, b)| a + u64::from(b));
}
impl Source for Socket {
    fn sample(&mut self, a: &mut Analyzer, ms: u32) -> Result<bool, Error> {
        let mut b = [0; SNAP as usize];
        // SAFETY: recv writes at most b.len() bytes. No MSG_TRUNC.
        let n = unsafe { libc::recv(self.fd.as_raw_fd(), b.as_mut_ptr().cast(), b.len(), 0) };
        if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock {
            return Ok(false);
        }
        let n = check(n as i32, "lost_source")? as usize;
        self.received += 1;
        if let Some(ip) = ethernet(&b[..n]) {
            if n == b.len() && wire::ip(ip, false).is_none() {
                a.quality.truncated += 1;
                a.gap(ip)
            } else {
                a.feed(ms, ip)
            }
        } else {
            a.quality.unsupported += 1;
            a.quality.unlocated += 1
        }
        Ok(true)
    }
    fn stats(&mut self, q: &mut Quality) -> Result<(), Error> {
        if index(&self.name)? != self.id {
            return Err("lost_source");
        }
        // Linux tpacket_stats for TPACKET_V1. Each successful read resets it.
        let mut stats = [0u32; 2];
        let mut n = 8;
        // SAFETY: the buffer is exactly two u32s and optlen starts at 8.
        let rc = unsafe {
            libc::getsockopt(
                self.fd.as_raw_fd(),
                libc::SOL_PACKET,
                libc::PACKET_STATISTICS,
                stats.as_mut_ptr().cast(),
                &mut n,
            )
        };
        accumulate(q, (rc == 0 && n == 8).then_some(stats[1]));
        // tp_packets includes kernel drops. Count packets still in the socket
        // separately from losses at enqueue. Only the final value affects rows.
        if q.dropped.is_some() {
            self.queued += u64::from(stats[0].saturating_sub(stats[1]));
            q.unread = self.queued.saturating_sub(self.received);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn accepted(code: &[Ins], b: &[u8]) -> bool {
        let (mut i, mut a) = (0, 0);
        while let Some(ins) = code.get(i) {
            i += 1;
            match ins.code {
                0x28 => {
                    if let Some(n) = word(b, ins.k as usize) {
                        a = n.into()
                    } else {
                        return false;
                    }
                }
                0x20 => {
                    if let Some(n) = number(b, ins.k as usize) {
                        a = n
                    } else {
                        return false;
                    }
                }
                0x15 => i += usize::from(if ins.k == a { ins.jt } else { ins.jf }),
                6 => return ins.k == SNAP,
                _ => panic!("unexpected instruction"),
            }
        }
        false
    }
    #[test]
    fn vlan_and_exact_filters() {
        let ips = [
            IpAddr::from([192, 0, 2, 14]),
            "2001:db8::14".parse().unwrap(),
        ];
        let code = program(&ips);
        for tag in [None, Some(0x8100u16), Some(0x88a8)] {
            for (ip, proto, offsets) in [(ips[0], 0x800u16, [12, 16]), (ips[1], 0x86dd, [8, 24])] {
                for offset in offsets {
                    let mut f = vec![0; 12];
                    if let Some(tag) = tag {
                        f.extend(tag.to_be_bytes());
                        f.extend([0, 1]);
                    }
                    f.extend(proto.to_be_bytes());
                    let base = f.len();
                    f.resize(base + 40, 0);
                    f[base] = if proto == 0x800 { 0x45 } else { 0x60 };
                    let addr = match ip {
                        IpAddr::V4(a) => a.octets().to_vec(),
                        IpAddr::V6(a) => a.octets().to_vec(),
                    };
                    f[base + offset..base + offset + addr.len()].copy_from_slice(&addr);
                    assert!(accepted(&code, &f));
                    assert_eq!(ethernet(&f), Some(&f[base..]));
                    for j in 0..addr.len() {
                        f[base + offset + j] ^= 1;
                        assert!(!accepted(&code, &f));
                        f[base + offset + j] ^= 1;
                    }
                    assert!(!accepted(&code, &f[..base + offset + 1]));
                    assert!(ethernet(&f[..base]).is_none())
                }
            }
        }
        assert!(!accepted(&program(&[]), &[0; 60]));
    }
    #[test]
    fn fail_closed_and_reset_statistics() {
        struct Fake(bool);
        impl Setup for Fake {
            fn inactive(_: &Scope, a: &mut Analyzer) -> Result<Self, Error> {
                match a.clients.len() {
                    0 => Err("permission"),
                    1 => Ok(Self(false)),
                    _ => Ok(Self(true)),
                }
            }
            fn filter(&self, _: &mut [Ins]) -> Result<(), Error> {
                if self.0 { Ok(()) } else { Err("filter") }
            }
            fn bind(&self) -> Result<(), Error> {
                assert!(self.0);
                Err("interface")
            }
        }
        let scope = Scope::parse("lan1".into(), "192.0.2.0/24".into(), true).unwrap();
        let mut a = Analyzer::new(vec![], true);
        for expected in ["permission", "filter", "interface"] {
            assert_eq!(activate::<Fake>(&scope, &mut a).err(), Some(expected));
            a.clients.push([192, 0, 2, 14].into());
        }
        for n in [1, 0, 3] {
            accumulate(&mut a.quality, Some(n))
        }
        assert_eq!(a.quality.dropped, Some(4));
        accumulate(&mut a.quality, None);
        accumulate(&mut a.quality, Some(0));
        assert_eq!(a.quality.dropped, None);
    }
}
