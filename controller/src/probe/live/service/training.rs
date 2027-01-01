//! Fixed TEST-NET scenario for local UI checks. No HTTP packet input.
use super::*;
pub(super) fn packet(
    src: [u8; 4],
    dst: [u8; 4],
    ports: [u16; 2],
    flags: u8,
    seq: u32,
    ack: u32,
    body: &[u8],
) -> Vec<u8> {
    let mut b = vec![0; 40];
    b[0] = 0x45;
    b[9] = 6;
    b[2..4].copy_from_slice(&((40 + body.len()) as u16).to_be_bytes());
    b[12..16].copy_from_slice(&src);
    b[16..20].copy_from_slice(&dst);
    b[20..22].copy_from_slice(&ports[0].to_be_bytes());
    b[22..24].copy_from_slice(&ports[1].to_be_bytes());
    b[24..28].copy_from_slice(&seq.to_be_bytes());
    b[28..32].copy_from_slice(&ack.to_be_bytes());
    b[32] = 80;
    b[33] = flags;
    b.extend(body);
    b
}
fn sized(data: &[u8]) -> Vec<u8> {
    [&(data.len() as u16).to_be_bytes()[..], data].concat()
}
pub(super) fn hello(name: Option<&str>) -> Vec<u8> {
    let mut b = vec![3, 3];
    b.extend([0; 33]);
    if let Some(n) = name {
        b.extend([0, 2, 19, 1, 1, 0]);
        let mut item = vec![0];
        item.extend(sized(n.as_bytes()));
        let mut ext = vec![0, 0];
        ext.extend(sized(&sized(&item)));
        b.extend(sized(&ext));
    } else {
        b.extend([19, 1, 0, 0, 0])
    }
    let mut msg = vec![if name.is_some() { 1 } else { 2 }, 0];
    msg.extend(sized(&b));
    let mut record = vec![22, 3, 3];
    record.extend(sized(&msg));
    record
}
struct Demo {
    events: std::collections::VecDeque<(u32, Vec<u8>)>,
    loss: bool,
}
pub(super) fn open(a: &mut Analyzer) -> Result<Box<dyn Source>, Error> {
    let mut data = vec![];
    let mut loss = false;
    for &ip in &a.clients {
        let IpAddr::V4(v) = ip else { continue };
        let client = v.octets();
        let id = client[3];
        if id == 18 {
            return Err("permission");
        }
        if id == 17 {
            continue;
        }
        loss |= id == 16;
        for i in 0..2 {
            let server = [203, 0, 113, if i == 0 { id } else { 80 }];
            let port = 50000 + i;
            let name = if i == 0 {
                "feed.example"
            } else if id == 14 {
                "first.example"
            } else {
                "second.example"
            };
            let ch = hello(Some(name));
            let ack = 11 + ch.len() as u32;
            let mut push = |ms, out, flags, seq, n, body: &[u8]| {
                data.push((
                    ms + i as u32 * 150,
                    if out {
                        packet(client, server, [port, 443], flags, seq, n, body)
                    } else {
                        packet(server, client, [443, port], flags, seq, n, body)
                    },
                ))
            };
            push(10, true, 2, 10, 0, &[]);
            push(15, false, 18, 90, 11, &[]);
            push(20, true, 16, 11, 91, &[]);
            push(30, true, 24, 11, 91, &ch);
            push(38, false, 16, 91, ack, &[]);
            if id != 14 || i != 0 {
                let mut reply = hello(None);
                reply.extend(b"PRIVATE-PROBE-CHECK");
                push(95, false, 24, 91, ack, &reply);
                if id == 19 && i == 0 {
                    let seq = 91 + reply.len() as u32;
                    for ms in 96..390 {
                        push(ms, false, 16, seq, ack, &[])
                    }
                    push(390, false, 4, seq, ack, &[])
                }
            }
        }
    }
    data.sort_by_key(|e| e.0);
    Ok(Box::new(Demo {
        events: data.into(),
        loss,
    }))
}
impl Source for Demo {
    fn sample(&mut self, a: &mut Analyzer, ms: u32) -> Result<bool, Error> {
        if self.events.front().is_some_and(|(at, _)| *at <= ms)
            && let Some((at, b)) = self.events.pop_front()
        {
            a.feed(at, &b);
            return Ok(true);
        }
        Ok(false)
    }
    fn stats(&mut self, q: &mut Quality) -> Result<(), Error> {
        q.dropped = Some(u64::from(self.loss));
        Ok(())
    }
}
