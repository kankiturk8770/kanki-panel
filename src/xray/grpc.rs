//! Xray's counters read over its own API (gRPC on 127.0.0.1) without starting a program for every question.
//!
//! 4.3: `xray api statsquery` every 5 seconds and one `statsonlineiplist` for every connected user started the whole Xray
//! program each time (a tenth of a second of processor time), on servers that have one processor. A question asked here is
//! one small HTTP/2 request on the loopback: a few milliseconds. Only what a call without streaming needs is spoken; the
//! answer's headers are not read (an answer without a message is a refusal).
use super::API_PORT;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

/// How long Xray may take to connect, and between two parts of its answer
const WAIT: Duration = Duration::from_secs(5);
/// The longest answer that is read (a hundred thousand counters are about 6 MB)
const MAX_ANSWER: usize = 32 << 20;
/// How much Xray may send before it is told to go on: more than any answer, so it never waits
const WINDOW: u32 = 1 << 30;

// the frames of HTTP/2 (RFC 9113) and the flags used here
const DATA: u8 = 0;
const HEADERS: u8 = 1;
const RST_STREAM: u8 = 3;
const SETTINGS: u8 = 4;
const PING: u8 = 6;
const GOAWAY: u8 = 7;
const WINDOW_UPDATE: u8 = 8;
const END_STREAM: u8 = 1;
const ACK: u8 = 1;
const END_HEADERS: u8 = 4;

fn frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let mut f = (payload.len() as u32).to_be_bytes()[1..].to_vec();
    f.extend([kind, flags]);
    f.extend(stream.to_be_bytes());
    f.extend(payload);
    f
}

/// A header with its name written out (HPACK, not indexed; every name and value here is short)
fn header(name: &str, value: &str) -> Vec<u8> {
    let mut h = vec![0, name.len() as u8];
    h.extend(name.bytes());
    h.push(value.len() as u8);
    h.extend(value.bytes());
    h
}

/// The whole request: the connection's opening, the call's headers and its message
fn request(path: &str, msg: &[u8]) -> Vec<u8> {
    // :method POST, :scheme http, :path, :authority from HPACK's own table
    let mut head = vec![0x83, 0x86, 0x04, path.len() as u8];
    head.extend(path.bytes());
    head.extend([0x01, 9]);
    head.extend(b"127.0.0.1");
    head.extend(header("content-type", "application/grpc"));
    head.extend(header("te", "trailers"));
    let mut body = vec![0];
    body.extend((msg.len() as u32).to_be_bytes());
    body.extend(msg);
    let mut settings = vec![0, 4];
    settings.extend(WINDOW.to_be_bytes());
    let mut w = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
    w.extend(frame(SETTINGS, 0, 0, &settings));
    w.extend(frame(WINDOW_UPDATE, 0, 0, &WINDOW.to_be_bytes()));
    w.extend(frame(HEADERS, END_HEADERS, 1, &head));
    w.extend(frame(DATA, END_STREAM, 1, &body));
    w
}

/// The message in Xray's answer
fn answer(s: &mut (impl Read + Write)) -> Result<Vec<u8>, String> {
    let gone = |e: std::io::Error| format!("the answer broke off: {}", e);
    let mut got: Vec<u8> = vec![];
    loop {
        let mut h = [0u8; 9];
        s.read_exact(&mut h).map_err(gone)?;
        let len = u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize;
        let (kind, flags) = (h[3], h[4]);
        let stream = u32::from_be_bytes([h[5], h[6], h[7], h[8]]) & 0x7fff_ffff;
        if got.len() + len > MAX_ANSWER {
            return Err("the answer is too long".into());
        }
        let mut p = vec![0u8; len];
        s.read_exact(&mut p).map_err(gone)?;
        match kind {
            SETTINGS if flags & ACK == 0 => {
                s.write_all(&frame(SETTINGS, ACK, 0, &[])).map_err(gone)?
            }
            PING if flags & ACK == 0 => s.write_all(&frame(PING, ACK, 0, &p)).map_err(gone)?,
            RST_STREAM | GOAWAY => return Err("Xray ended the call".into()),
            DATA if stream == 1 => got.extend(p),
            _ => {}
        }
        if stream == 1 && matches!(kind, DATA | HEADERS) && flags & END_STREAM != 0 {
            break;
        }
    }
    // one message: not compressed, its length, itself
    match got.get(..5) {
        Some([0, a, b, c, d]) if u32::from_be_bytes([*a, *b, *c, *d]) as usize == got.len() - 5 => {
            Ok(got.split_off(5))
        }
        Some(_) => Err("the answer is not one plain message".into()),
        None => Err("Xray refused the call".into()),
    }
}

/// One call of Xray's stats service. Blocking.
fn stats(method: &str, msg: &[u8]) -> Result<Vec<u8>, String> {
    let at = SocketAddr::from((Ipv4Addr::LOCALHOST, API_PORT));
    let e = |e: std::io::Error| format!("Xray's API: {}", e);
    let mut s = TcpStream::connect_timeout(&at, WAIT).map_err(e)?;
    s.set_read_timeout(Some(WAIT)).map_err(e)?;
    s.set_write_timeout(Some(WAIT)).map_err(e)?;
    s.set_nodelay(true).map_err(e)?;
    let path = format!("/xray.app.stats.command.StatsService/{}", method);
    s.write_all(&request(&path, msg)).map_err(e)?;
    answer(&mut s).map_err(|e| format!("Xray's API: {}: {}", method, e))
}

/// A value in a protobuf message
#[derive(Debug, PartialEq)]
enum Val<'a> {
    Num(u64),
    Bytes(&'a [u8]),
}

impl<'a> Val<'a> {
    fn num(&self) -> u64 {
        match self {
            Val::Num(n) => *n,
            Val::Bytes(_) => 0,
        }
    }
    fn bytes(&self) -> &'a [u8] {
        match self {
            Val::Bytes(b) => b,
            Val::Num(_) => &[],
        }
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(self.bytes()).into_owned()
    }
}

fn varint(b: &mut &[u8]) -> Option<u64> {
    let mut n = 0u64;
    for shift in (0..64).step_by(7) {
        let (first, rest) = b.split_first()?;
        *b = rest;
        n |= u64::from(first & 0x7f) << shift;
        if first & 0x80 == 0 {
            return Some(n);
        }
    }
    None
}

/// The fields of a message, in order: (number, value). None = not a message
fn fields(mut b: &[u8]) -> Option<Vec<(u64, Val<'_>)>> {
    let mut out = vec![];
    while !b.is_empty() {
        let key = varint(&mut b)?;
        let take = match key & 7 {
            0 => {
                out.push((key >> 3, Val::Num(varint(&mut b)?)));
                continue;
            }
            1 => 8,
            2 => usize::try_from(varint(&mut b)?).ok()?,
            5 => 4,
            _ => return None,
        };
        let v = b.get(..take)?;
        b = &b[take..];
        out.push((key >> 3, Val::Bytes(v)));
    }
    Some(out)
}

const GARBLED: &str = "Xray's API: the answer does not read";

fn read_counters(b: &[u8]) -> Option<Vec<(String, u64)>> {
    let mut out = vec![];
    for (_, stat) in fields(b)?.iter().filter(|f| f.0 == 1) {
        // (a counter at 0 comes without a value)
        let (mut name, mut value) = (String::new(), 0);
        for (n, v) in fields(stat.bytes())? {
            match n {
                1 => name = v.text(),
                2 => value = v.num(),
                _ => {}
            }
        }
        out.push((name, value));
    }
    Some(out)
}

/// Every counter of the running Xray: (name, bytes). Read, never reset.
pub(super) fn counters() -> Result<Vec<(String, u64)>, String> {
    read_counters(&stats("QueryStats", &[])?).ok_or_else(|| GARBLED.into())
}

/// A user's name and the addresses they have connections from: (address, when it opened the last one, unix seconds)
pub(super) type Online = (String, Vec<(String, i64)>);

fn read_online(b: &[u8]) -> Option<Vec<Online>> {
    let mut out = vec![];
    for (_, user) in fields(b)?.iter().filter(|f| f.0 == 1) {
        let (mut email, mut ips) = (String::new(), vec![]);
        for (n, v) in fields(user.bytes())? {
            match n {
                1 => email = v.text(),
                2 => {
                    let (mut ip, mut at) = (String::new(), 0);
                    for (n, v) in fields(v.bytes())? {
                        match n {
                            1 => ip = v.text(),
                            2 => at = i64::try_from(v.num()).unwrap_or(0),
                            _ => {}
                        }
                    }
                    ips.push((ip, at));
                }
                _ => {}
            }
        }
        out.push((email, ips));
    }
    Some(out)
}

/// Who has open connections now, and from where (connections from this server itself, such as a tunnel's, are not
/// listed). An Xray from before this call existed refuses it.
pub(super) fn online() -> Result<Vec<Online>, String> {
    read_online(&stats("GetUsersStats", &[])?).ok_or_else(|| GARBLED.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// What Xray sends, and what it was sent
    struct Wire(Cursor<Vec<u8>>, Vec<u8>);

    impl Read for Wire {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(b)
        }
    }
    impl Write for Wire {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.1.extend(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn wire(frames: &[Vec<u8>]) -> Wire {
        Wire(Cursor::new(frames.concat()), vec![])
    }

    fn message(m: &[u8]) -> Vec<u8> {
        let mut b = vec![0];
        b.extend((m.len() as u32).to_be_bytes());
        b.extend(m);
        b
    }

    /// The frames in the order the real Xray 26.11.9 sends them
    #[test]
    fn an_answer_is_read_and_its_questions_are_answered() {
        let m = message(b"hello");
        let mut w = wire(&[
            frame(SETTINGS, 0, 0, &[0, 5, 0, 0, 0x40, 0]),
            frame(SETTINGS, ACK, 0, &[]),
            frame(WINDOW_UPDATE, 0, 0, &[0, 0, 0, 5]),
            frame(PING, 0, 0, b"12345678"),
            frame(HEADERS, END_HEADERS, 1, b"(headers)"),
            frame(DATA, 0, 1, &m[..7]),
            frame(DATA, 0, 1, &m[7..]),
            frame(HEADERS, END_HEADERS | END_STREAM, 1, b"(trailers)"),
        ]);
        assert_eq!(answer(&mut w).unwrap(), b"hello");
        let want = [
            frame(SETTINGS, ACK, 0, &[]),
            frame(PING, ACK, 0, b"12345678"),
        ];
        assert_eq!(w.1, want.concat());
    }

    #[test]
    fn a_refusal_a_reset_and_a_broken_answer_are_errors() {
        let only_trailers = [frame(HEADERS, END_HEADERS | END_STREAM, 1, b"(refused)")];
        assert!(answer(&mut wire(&only_trailers))
            .unwrap_err()
            .contains("refused"));
        assert!(answer(&mut wire(&[frame(RST_STREAM, 0, 1, &[0; 4])])).is_err());
        assert!(answer(&mut wire(&[frame(GOAWAY, 0, 0, &[0; 8])])).is_err());
        assert!(answer(&mut wire(&[])).is_err());
        // a length that lies, a compressed message
        let mut lies = message(b"abc");
        lies[4] = 9;
        assert!(answer(&mut wire(&[frame(DATA, END_STREAM, 1, &lies)])).is_err());
        let mut packed = message(b"abc");
        packed[0] = 1;
        assert!(answer(&mut wire(&[frame(DATA, END_STREAM, 1, &packed)])).is_err());
        // a frame longer than any answer is not waited for
        let long = [0xff, 0xff, 0xff, DATA, 0, 0, 0, 0, 1];
        let mut w = Wire(Cursor::new(long.to_vec()), vec![]);
        assert!(answer(&mut w).is_err());
    }

    fn tag(n: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![n << 3 | 2, body.len() as u8];
        v.extend(body);
        v
    }

    #[test]
    fn counters_and_addresses_come_out_of_the_messages() {
        let mut one = tag(1, b"user>>>u7>>>traffic>>>uplink");
        one.extend([2 << 3, 0xac, 0x02]);
        let none = tag(1, b"user>>>u8>>>traffic>>>uplink");
        let b = [tag(1, &one), tag(1, &none)].concat();
        assert_eq!(
            read_counters(&b).unwrap(),
            vec![
                ("user>>>u7>>>traffic>>>uplink".to_string(), 300),
                ("user>>>u8>>>traffic>>>uplink".to_string(), 0)
            ]
        );
        let mut ip = tag(1, b"1.2.3.4");
        ip.extend([2 << 3, 0x90, 0x4e]);
        let user = [tag(1, b"u7"), tag(2, &ip)].concat();
        assert_eq!(
            read_online(&tag(1, &user)).unwrap(),
            vec![("u7".to_string(), vec![("1.2.3.4".to_string(), 10_000)])]
        );
        assert_eq!(read_online(&[]), Some(vec![]));
        for bad in [&[0x0a, 0x7f, 1][..], &[0x0a], &[0xff; 11], &[0x0b, 1]] {
            assert!(read_counters(bad).is_none(), "{:?}", bad);
        }
    }

    #[test]
    fn a_request_is_what_xray_took_in_the_lab() {
        let r = request("/xray.app.stats.command.StatsService/QueryStats", &[]);
        assert!(r.starts_with(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\x00\x00\x06\x04\x00"));
        assert!(r.ends_with(&[0, 0, 5, DATA, END_STREAM, 0, 0, 0, 1, 0, 0, 0, 0, 0]));
        let path = b"\x83\x86\x04\x2f/xray.app.stats.command.StatsService/QueryStats\x01\x09127.0.0.1\x00\x0ccontent-type\x10application/grpc\x00\x02te\x08trailers";
        assert!(r.windows(path.len()).any(|w| w == path));
    }
}
