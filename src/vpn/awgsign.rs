//! What an AmneziaWG app sends before its handshake (I1 to I5): the opening of something every network lets through, made
//! from the name of a site. The packets are real ones: a firewall that opens the QUIC one (its keys are public, RFC 9001)
//! finds a browser's greeting to that site.
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::aes::cipher::BlockEncrypt;
use aes_gcm::aes::Aes128;
use aes_gcm::{Aes128Gcm, Nonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};

/// A signature packet: what a browser's first datagram is at least long, and fits any network in one piece
pub const MAX_PACKET: usize = 1200;
/// The longest `<r n>` of AmneziaWG's own description
pub const MAX_TAG: usize = 1000;
/// The salt of QUIC version 1 (RFC 9001, 5.2)
const SALT: [u8; 20] = [
    0x38, 0x76, 0x2c, 0xf7, 0xf5, 0x59, 0x34, 0xb3, 0x4d, 0x17, 0x9a, 0xe6, 0xa4, 0xc8, 0x0c, 0xad,
    0xcc, 0xbb, 0x7f, 0x0a,
];
const VERSION: [u8; 4] = [0, 0, 0, 1];
/// A destination id is this long in every browser
const ID: usize = 8;

/// Bytes that look random and are always the same for one `seed`: a config that is asked for again is the same config
struct Bytes {
    seed: [u8; 32],
    n: u32,
}

impl Bytes {
    fn of(seed: &str) -> Self {
        Bytes {
            seed: Sha256::digest(seed.as_bytes()).into(),
            n: 0,
        }
    }

    fn take<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        for part in out.chunks_mut(32) {
            self.n += 1;
            let block = Sha256::new()
                .chain_update(self.seed)
                .chain_update(self.n.to_be_bytes())
                .finalize();
            part.copy_from_slice(&block[..part.len()]);
        }
        out
    }
}

/// The labels of a host name; None when it is not one
fn labels(name: &str) -> Option<Vec<String>> {
    let l: Vec<String> = name
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase()
        .split('.')
        .map(str::to_string)
        .collect();
    let ok = |l: &String| {
        (1..=63).contains(&l.len()) && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    };
    (l.len() >= 2 && name.len() <= 200 && l.iter().all(ok)).then_some(l)
}

/// The ready-made packets of a kind, I1 first (None = there is no such kind, or `site` is no host name). `seed` makes each
/// config's own: the same bytes from every user would be a mark of their own.
pub fn packets(kind: &str, site: &str, seed: &str) -> Option<Vec<String>> {
    Some(match kind {
        // a site opened over HTTP/3: the greeting, then early data
        "quic" => {
            let site = labels(site)?.join(".");
            let mut b = Bytes::of(&format!("quic {} {}", site, seed));
            let id = b.take::<ID>();
            let hello = hello(&site, &mut b);
            let first = initial(&id, &hello)?;
            let [more, ..] = b.take::<2>();
            let filled = early_data(&id, MAX_PACKET.checked_sub(first.len())?, &mut b)?;
            vec![
                format!("<b 0x{}>{}", hex::encode(&first), filled),
                early_data(&id, 500 + usize::from(more) * 2, &mut b)?,
            ]
        }
        // a phone asks for the site's address, IPv4 and IPv6
        "dns" => {
            let name: Vec<u8> = labels(site)?
                .iter()
                .flat_map(|l| [&[l.len() as u8], l.as_bytes()].concat())
                .collect();
            let ask = |kind: &str| {
                let name = hex::encode(&name);
                format!("<r 2><b 0x01000001000000000000{}00{}0001>", name, kind)
            };
            vec![ask("0001"), ask("001c")]
        }
        // a STUN binding request, as every call begins
        "stun" => vec!["<b 0x000100002112a442><r 12>".to_string()],
        _ => return None,
    })
}

/// A length as QUIC writes it, always in two bytes (up to 16383)
fn len2(n: usize) -> [u8; 2] {
    (0x4000 | (n as u16 & 0x3fff)).to_be_bytes()
}

/// A 0-RTT packet of `size` bytes: its content is encrypted with a key only the two ends have, so any bytes will do, new
/// ones every time it is sent
fn early_data(id: &[u8; ID], size: usize, b: &mut Bytes) -> Option<String> {
    // the first byte's lower half is covered with the packet's own key
    let [low] = b.take::<1>();
    let mut head = vec![0xd0 | (low & 0x0f)];
    head.extend(VERSION);
    head.push(ID as u8);
    head.extend(id);
    head.push(0);
    let mut rest = size.checked_sub(head.len() + 2).filter(|n| *n > 32)?;
    head.extend(len2(rest));
    let mut out = format!("<b 0x{}>", hex::encode(&head));
    while rest > 0 {
        let n = rest.min(MAX_TAG);
        out.push_str(&format!("<r {}>", n));
        rest -= n;
    }
    Some(out)
}

/// `out` filled with the key `label` names (HKDF-Expand-Label of TLS 1.3, no context)
fn expand(secret: &Hkdf<Sha256>, label: &str, out: &mut [u8]) -> Option<()> {
    let label = format!("tls13 {}", label);
    let mut info = (out.len() as u16).to_be_bytes().to_vec();
    info.push(label.len() as u8);
    info.extend(label.as_bytes());
    info.push(0);
    secret.expand(&info, out).ok()
}

/// The keys of a client's Initial packets: (key, iv, header key), from the destination id alone
fn keys(id: &[u8]) -> Option<([u8; 16], [u8; 12], [u8; 16])> {
    let mut client = [0u8; 32];
    expand(&Hkdf::new(Some(&SALT), id), "client in", &mut client)?;
    let secret = Hkdf::from_prk(&client).ok()?;
    let (mut key, mut iv, mut hp) = ([0u8; 16], [0u8; 12], [0u8; 16]);
    expand(&secret, "quic key", &mut key)?;
    expand(&secret, "quic iv", &mut iv)?;
    expand(&secret, "quic hp", &mut hp)?;
    Some((key, iv, hp))
}

/// A client's first Initial packet with the TLS message `hello` in it (RFC 9000 17.2.2, RFC 9001 5)
fn initial(id: &[u8; ID], hello: &[u8]) -> Option<Vec<u8>> {
    const TAG: usize = 16;
    let (key, iv, hp) = keys(id)?;
    // one CRYPTO frame from 0
    let mut frames = vec![0x06, 0x00];
    frames.extend(len2(hello.len()));
    frames.extend(hello);
    // a long header with a packet number of one byte, which is 0; no token
    let mut p = vec![0xc0];
    p.extend(VERSION);
    p.push(ID as u8);
    p.extend(id);
    p.extend([0, 0]);
    p.extend(len2(1 + frames.len() + TAG));
    let number = p.len();
    p.push(0);
    let sealed = Aes128Gcm::new(&key.into())
        // (the packet number is 0: the nonce is the iv itself)
        .encrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: &frames,
                aad: &p,
            },
        )
        .ok()?;
    p.extend(sealed);
    // the header protection: a sample from four bytes after the packet number's start
    let sample: [u8; 16] = p.get(number + 4..number + 20)?.try_into().ok()?;
    let mut mask = sample.into();
    Aes128::new(&hp.into()).encrypt_block(&mut mask);
    p[0] ^= mask[0] & 0x0f;
    p[number] ^= mask[1];
    Some(p)
}

/// `data` behind its length in two bytes
fn sized(data: &[u8]) -> Vec<u8> {
    [&(data.len() as u16).to_be_bytes(), data].concat()
}

/// A browser's TLS 1.3 greeting to `site` for HTTP/3
fn hello(site: &str, b: &mut Bytes) -> Vec<u8> {
    let ext = |kind: u16, data: &[u8]| [&kind.to_be_bytes()[..], &sized(data)].concat();
    let name = sized(&[&[0u8], &sized(site.as_bytes())[..]].concat());
    // x25519, secp256r1, secp384r1
    let groups = sized(&[0x00, 0x1d, 0x00, 0x17, 0x00, 0x18]);
    let signs = sized(&[
        0x04, 0x03, 0x08, 0x04, 0x04, 0x01, 0x05, 0x03, 0x08, 0x05, 0x05, 0x01, 0x08, 0x06, 0x06,
        0x01,
    ]);
    let share = sized(&[&[0x00, 0x1d], &sized(&b.take::<32>())[..]].concat());
    // idle after 30 s, packets of 1472, 15 MB in all, 6 MB a stream, 100 and 103 streams, and an empty source id
    let transport = [
        &[0x01, 0x04, 0x80, 0x00, 0x75, 0x30][..],
        &[0x03, 0x02, 0x45, 0xc0],
        &[0x04, 0x04, 0x80, 0xf0, 0x00, 0x00],
        &[0x05, 0x04, 0x80, 0x60, 0x00, 0x00],
        &[0x06, 0x04, 0x80, 0x60, 0x00, 0x00],
        &[0x07, 0x04, 0x80, 0x60, 0x00, 0x00],
        &[0x08, 0x02, 0x40, 0x64],
        &[0x09, 0x02, 0x40, 0x67],
        &[0x0f, 0x00],
    ]
    .concat();
    let exts = [
        ext(0x0000, &name),
        ext(0x000a, &groups),
        ext(0x0010, &sized(b"\x02h3")),
        ext(0x000d, &signs),
        ext(0x0033, &share),
        ext(0x002d, &[1, 1]),
        ext(0x002b, &[2, 0x03, 0x04]),
        ext(0x0039, &transport),
    ]
    .concat();
    let body = [
        &[0x03, 0x03][..],
        &b.take::<32>(),
        // no session, the three ciphers of TLS 1.3, no compression
        &[
            0x00, 0x00, 0x06, 0x13, 0x01, 0x13, 0x02, 0x13, 0x03, 0x01, 0x00,
        ],
        &sized(&exts),
    ]
    .concat();
    // (the length has three bytes; a greeting is far below 64 KB)
    [&[0x01, 0x00][..], &sized(&body)].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys of RFC 9001's own example (appendix A.1)
    #[test]
    fn the_keys_are_those_of_the_standard() {
        let (key, iv, hp) = keys(&hex::decode("8394c8f03e515708").unwrap()).unwrap();
        assert_eq!(hex::encode(key), "1f369613dd76d5467730efcbe3b1a22d");
        assert_eq!(hex::encode(iv), "fa044b2f42a3fd3b46fb255c");
        assert_eq!(hex::encode(hp), "9f50449e04a0e810283a1e9933adedd2");
    }

    /// The bytes of the `<b …>` a packet starts with
    fn first_bytes(p: &str) -> Vec<u8> {
        let h = p.strip_prefix("<b 0x").unwrap().split_once('>').unwrap().0;
        hex::decode(h).unwrap()
    }

    /// Opened as a firewall does it: the site's name stands in the greeting, and the early data behind it is as long as it
    /// says
    #[test]
    fn a_firewall_reads_the_site_in_the_quic_packet() {
        let all = packets("quic", "www.example.com", "a").unwrap();
        assert_eq!(all.len(), 2);
        let mut p = first_bytes(&all[0]);
        assert_eq!(&p[1..6], [0, 0, 0, 1, 8]);
        let id = p[6..14].to_vec();
        let (key, iv, hp) = keys(&id).unwrap();
        let sample: [u8; 16] = p[22..38].try_into().unwrap();
        let mut mask = sample.into();
        Aes128::new(&hp.into()).encrypt_block(&mut mask);
        p[0] ^= mask[0] & 0x0f;
        p[18] ^= mask[1];
        assert_eq!((p[0], p[18]), (0xc0, 0));
        let len = usize::from(u16::from_be_bytes([p[16], p[17]]) & 0x3fff);
        let (head, end) = (p[..19].to_vec(), 18 + len);
        assert_eq!(end, p.len());
        let open = Aes128Gcm::new(&key.into())
            .decrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: &p[19..end],
                    aad: &head,
                },
            )
            .unwrap();
        assert_eq!(
            (open[0], open[4]),
            (0x06, 0x01),
            "a greeting in a CRYPTO frame"
        );
        let text = String::from_utf8_lossy(&open).to_string();
        assert!(text.contains("www.example.com") && text.contains("h3"));
        // what is left of the 1200 bytes: a 0-RTT packet of the same connection
        let rest = all[0].split_once('>').unwrap().1;
        let q = first_bytes(rest);
        assert_eq!((q[0] >> 4, &q[6..14]), (0xd, &id[..]));
        let body = usize::from(u16::from_be_bytes([q[15], q[16]]) & 0x3fff);
        assert_eq!(p.len() + q.len() + body, MAX_PACKET);
    }

    /// The same config is the same text again; another user's, or another site's, shares no id with it
    #[test]
    fn each_config_has_its_own_packets() {
        let of = |site: &str, seed: &str| packets("quic", site, seed).unwrap();
        assert_eq!(of("www.example.com", "a"), of("WWW.example.com.", "a"));
        let ids: std::collections::HashSet<Vec<u8>> = [
            of("www.example.com", "a"),
            of("www.example.com", "b"),
            of("www.example.org", "a"),
        ]
        .iter()
        .map(|p| first_bytes(&p[0])[6..14].to_vec())
        .collect();
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn the_ready_made_packets_fit_and_are_refused_without_a_site() {
        for site in ["a.ir", "www.google.com", &format!("{}.com", "a".repeat(63))] {
            for kind in ["quic", "dns", "stun"] {
                for (i, p) in packets(kind, site, "x").unwrap().iter().enumerate() {
                    let key = format!("I{}", i + 1);
                    assert_eq!(crate::awgconf::check(&key, p), Ok(()), "{} {}", kind, p);
                }
            }
        }
        let d = packets("dns", "www.example.com", "").unwrap();
        assert_eq!(
            d[0],
            "<r 2><b 0x0100000100000000000003777777076578616d706c6503636f6d0000010001>"
        );
        assert!(d[1].ends_with("03636f6d00001c0001>"));
        for bad in ["", "localhost", "a..b", "a b.c", "x.y>\nPostUp=1"] {
            for kind in ["dns", "quic"] {
                assert_eq!(packets(kind, bad, ""), None, "{:?}", bad);
            }
        }
        assert_eq!(packets("tls", "a.b", ""), None);
    }
}
