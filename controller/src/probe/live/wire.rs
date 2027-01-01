//! All offsets are relative to the current, length-checked slice.
use super::*;
pub(super) fn word(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
pub(super) fn number(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
pub(super) struct Packet<'a> {
    pub src: IpAddr,
    pub dst: IpAddr,
    pub proto: u8,
    pub body: &'a [u8],
    pub len: usize,
}
pub(super) fn ip(b: &[u8], quoted: bool) -> Option<Packet<'_>> {
    let (src, dst, proto, h, len) = match b.first()? >> 4 {
        4 => {
            let h = usize::from(b[0] & 15) * 4;
            if h < 20 || word(b, 6)? & 0x3fff != 0 {
                return None;
            }
            (
                IpAddr::from(number(b, 12)?.to_be_bytes()),
                IpAddr::from(number(b, 16)?.to_be_bytes()),
                b[9],
                h,
                word(b, 2)? as usize,
            )
        }
        6 => {
            let addr = |i| Some(IpAddr::from(<[u8; 16]>::try_from(b.get(i..i + 16)?).ok()?));
            (addr(8)?, addr(24)?, b[6], 40, 40 + word(b, 4)? as usize)
        }
        _ => return None,
    };
    let end = if quoted { len.min(b.len()) } else { len };
    Some(Packet {
        src,
        dst,
        proto,
        body: b.get(h..end)?,
        len,
    })
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Question {
    pub id: u16,
    pub name: String,
    pub ty: u16,
    pub class: u16,
}
// Only an uncompressed single question is supported. No pointer traversal.
pub(super) fn dns(b: &[u8], out: bool) -> Option<(Question, Kind, bool)> {
    let flags = word(b, 2)?;
    if (flags & 0x8000 == 0) != out || flags & 0x7800 != 0 || word(b, 4)? != 1 {
        return None;
    }
    let mut i = 12;
    let mut name = String::new();
    loop {
        let n = *b.get(i)? as usize;
        i += 1;
        if n == 0 {
            break;
        }
        if n > 63 || i + n > 267 {
            return None;
        }
        if !name.is_empty() {
            name.push('.')
        }
        name.push_str(std::str::from_utf8(b.get(i..i + n)?).ok()?);
        i += n;
    }
    if !domain_ok(&name) {
        return None;
    }
    let q = Question {
        id: word(b, 0)?,
        name: name.to_ascii_lowercase(),
        ty: word(b, i)?,
        class: word(b, i + 2)?,
    };
    let negative = flags & 15 != 0;
    let mut incomplete = flags & 512 != 0;
    if !out && !negative {
        // Check RR framing, without extracting addresses or following pointers.
        let answers = word(b, 6)?;
        incomplete |= answers == 0;
        i += 4;
        for _ in 0..answers {
            loop {
                let n = *b.get(i)? as usize;
                i += 1;
                if n == 0 {
                    break;
                }
                if n >= 192 {
                    let ptr = usize::from(word(b, i - 1)? & 0x3fff);
                    if ptr < 12 || ptr >= i - 1 {
                        return None;
                    }
                    i += 1;
                    break;
                }
                if n > 63 {
                    return None;
                }
                i += n;
            }
            let size = word(b, i + 8)? as usize;
            i += 10 + size;
            if size == 0 || i > b.len() {
                return None;
            }
        }
    }
    Some((
        q,
        if out {
            Kind::DnsQuery
        } else if negative {
            Kind::DnsError
        } else {
            Kind::DnsAnswer
        },
        incomplete,
    ))
}

fn take<'a>(s: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (a, b) = s.split_at_checked(n)?;
    *s = b;
    Some(a)
}
fn vector<'a>(s: &mut &'a [u8], wide: bool) -> Option<&'a [u8]> {
    let n = if wide {
        word(take(s, 2)?, 0)? as usize
    } else {
        take(s, 1)?[0] as usize
    };
    take(s, n)
}
fn hello(b: &[u8], out: bool) -> Option<Option<String>> {
    if b.len() < 9 || b[1] != 3 || b[5] != if out { 1 } else { 2 } || b[6] != 0 {
        return None;
    }
    let n = word(b, 7)? as usize;
    let mut s = b.get(9..9 + n)?;
    if take(&mut s, 34)?[0] != 3 || vector(&mut s, false)?.len() > 32 {
        return None;
    }
    if out {
        let suites = vector(&mut s, true)?;
        if suites.is_empty() || suites.len() % 2 != 0 || vector(&mut s, false)?.is_empty() {
            return None;
        }
    } else {
        take(&mut s, 3)?;
    }
    let mut name = None;
    if !s.is_empty() {
        let mut ext = vector(&mut s, true)?;
        if !s.is_empty() {
            return None;
        }
        while !ext.is_empty() {
            let ty = word(take(&mut ext, 2)?, 0)?;
            let mut value = vector(&mut ext, true)?;
            if out && ty == 0 {
                let mut list = vector(&mut value, true)?;
                if !value.is_empty() || take(&mut list, 1)?[0] != 0 || name.is_some() {
                    return None;
                }
                let text = std::str::from_utf8(vector(&mut list, true)?).ok()?;
                if !list.is_empty() || !domain_ok(text) {
                    return None;
                }
                name = Some(text.to_ascii_lowercase());
            }
        }
    }
    Some(name)
}

// At most the first 4096 bytes in either direction. Missing ranges have no
// meaning until filled; conflicting overlaps invalidate this observation.
#[derive(Default)]
pub(super) struct Prefix {
    pub base: Option<u32>,
    bytes: Vec<u8>,
    present: Vec<bool>,
    used: usize,
    done: bool,
}
impl Prefix {
    pub fn pending(&self) -> bool {
        !self.done && !self.bytes.is_empty()
    }
    pub fn push(&mut self, seq: u32, data: &[u8], out: bool) -> Result<Option<Option<String>>, ()> {
        if self.done {
            return Ok(None);
        }
        let pos = seq.wrapping_sub(*self.base.get_or_insert(seq)) as usize;
        if pos >= 4096 {
            return Err(());
        }
        if self.bytes.is_empty() {
            self.bytes = vec![0; 4096];
            self.present = vec![false; 4096];
        }
        for (i, &byte) in (pos..4096).zip(data) {
            if self.present[i] && self.bytes[i] != byte {
                return Err(());
            }
            self.bytes[i] = byte;
            self.present[i] = true;
        }
        while self.used < 4096 && self.present[self.used] {
            self.used += 1
        }
        let b = &self.bytes[..self.used];
        if b.is_empty() {
            return Ok(None);
        }
        let result = if b[0] != 22 {
            None
        } else {
            if b.len() < 5 {
                return Ok(None);
            }
            let len = word(b, 3).ok_or(())? as usize + 5;
            if len > 4096 {
                return Err(());
            }
            if b.len() < len {
                return Ok(None);
            }
            Some(hello(&b[..len], out).ok_or(())?)
        };
        *self = Self {
            done: true,
            ..Default::default()
        };
        Ok(result)
    }
}
