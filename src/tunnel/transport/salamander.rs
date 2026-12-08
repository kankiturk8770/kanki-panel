//! Salamander-style masking of UDP datagrams, used under the QUIC of the `hq` transport.
//!
//! QUIC has a recognisable first packet (flags byte, version, connection ids, a 1200-byte padded
//! Initial). A filter that sees UDP can classify and cut it by those bytes alone. So every datagram
//! quinn sends is wrapped before it leaves the machine, and unwrapped when it arrives:
//!
//! ```text
//!   wire = salt(8) | mask( pad_len(1) | pad(pad_len) | quic_datagram ) | mac(8)
//! ```
//!
//! * `salt` is fresh random bytes for every datagram. It is the nonce of a ChaCha20 keystream whose
//!   key comes from the shared secret (the tunnel token), so the masked part is a plain XOR with a
//!   keystream: no byte on the wire is fixed, and two packets never share a pattern. This is the
//!   idea of Hysteria 2's "Salamander", with a stream cipher instead of a repeating 32-byte XOR.
//! * `mac` is HMAC-SHA256 (under a key of its own from the secret) of everything before it, cut to 8 bytes
//!   (3.85: it was a fixed 4-byte tag inside the mask, so a captured datagram with its body changed, or any
//!   datagram with a known first block, still opened: whoever saw one packet could make the relays create
//!   peers and forward garbage). A datagram whose mac does not match is not ours: it is dropped *silently*,
//!   before anything is unmasked or QUIC sees it. A scanner or a probe gets no answer at all.
//! * `pad` is random filler of random length, so the size of a datagram does not tell what it is
//!   (an ACK, a window update and a full data packet no longer have three typical sizes). Big
//!   packets get little padding (it would only cost speed), small ones get a lot. A datagram never
//!   grows past `MAX_WIRE` bytes, which fits a path MTU of 1280 (the IPv6 minimum).
//!
//! This is obfuscation, not encryption: QUIC (TLS 1.3) and the token handshake on top of it do the
//! real security. The mask only has to leave nothing to recognise.

use chacha20::cipher::{KeyIvInit, StreamCipher};
use chacha20::ChaCha20;
use rand::RngCore;
use sha2::{Digest, Sha256};

/// random bytes in front of every datagram (the keystream nonce)
pub const SALT: usize = 8;
/// bytes of the authentication value at the end
pub const MAC: usize = 8;
/// what is added to the payload, without the padding: salt + pad length + mac
pub const HEAD: usize = SALT + 1 + MAC;
/// no datagram leaves bigger than this (unless QUIC itself produced a bigger one)
pub const MAX_WIRE: usize = 1232;
/// the smallest per-secret cap: hq's 1200-byte QUIC packets (1213 on the wire) still get 0–8
/// random bytes, so even the biggest packets do not leave with one fixed size
const MIN_CAP: usize = 1221;

type HmacSha256 = hmac::Hmac<Sha256>;

#[derive(Clone)]
pub struct Mask {
    key: [u8; 32],
    /// the HMAC with its key, ready to be cloned for every datagram
    mac: HmacSha256,
    /// the largest wire datagram of this tunnel: derived from the secret (1221–1232), so two
    /// tunnels — and the same tunnel at two times with different tokens — do not share the
    /// fixed ~1213–1232-byte first-packet size a filter could recognise
    wire_cap: usize,
}

impl Mask {
    pub fn new(secret: &str) -> Mask {
        let mut h = Sha256::new();
        h.update(b"kanki-hq-mask-key|");
        h.update(secret.as_bytes());
        let key: [u8; 32] = h.finalize().into();
        let mut h = Sha256::new();
        h.update(b"kanki-hq-mask-tag|");
        h.update(secret.as_bytes());
        let t: [u8; 32] = h.finalize().into();
        let mut h = Sha256::new();
        h.update(b"kanki-hq-mask-mac|");
        h.update(secret.as_bytes());
        let mk: [u8; 32] = h.finalize().into();
        let mac = <HmacSha256 as hmac::Mac>::new_from_slice(&mk)
            .unwrap_or_else(|_| unreachable!("HMAC takes a key of any length"));
        let wire_cap = MIN_CAP + (t[4] as usize % (MAX_WIRE - MIN_CAP + 1));
        Mask { key, mac, wire_cap }
    }

    /// The 8-byte mac of `data`
    fn mac_of(&self, data: &[u8]) -> [u8; MAC] {
        use hmac::Mac;
        let mut m = self.mac.clone();
        m.update(data);
        let full = m.finalize().into_bytes();
        let mut out = [0u8; MAC];
        out.copy_from_slice(&full[..MAC]);
        out
    }

    /// XORs `data` with the keystream of this salt (the same call masks and unmasks).
    fn xor(&self, salt: &[u8; SALT], data: &mut [u8]) {
        // ChaCha20 wants a 12-byte nonce: the 8 salt bytes and 4 zero bytes
        let mut n12 = [0u8; 12];
        n12[..SALT].copy_from_slice(salt);
        let key = &self.key;
        let mut c = ChaCha20::new(key.into(), (&n12).into());
        c.apply_keystream(data);
    }

    /// How many bytes of padding a payload of this size may get at most.
    pub fn pad_cap(&self, len: usize) -> usize {
        let room = self.wire_cap.saturating_sub(HEAD + len);
        let want = if len > 900 {
            32
        } else if len > 400 {
            96
        } else {
            255
        };
        room.min(want)
    }

    /// Appends the masked datagram for `payload` to `out`.
    pub fn seal(&self, payload: &[u8], out: &mut Vec<u8>) {
        let mut rng = rand::thread_rng();
        let cap = self.pad_cap(payload.len());
        let pad = if cap == 0 {
            0
        } else {
            (rng.next_u32() as usize) % (cap + 1)
        };
        let start = out.len();
        out.reserve(HEAD + pad + payload.len());
        let mut salt = [0u8; SALT];
        rng.fill_bytes(&mut salt);
        out.extend_from_slice(&salt);
        out.push(pad as u8);
        let pad_at = out.len();
        out.resize(pad_at + pad, 0);
        rng.fill_bytes(&mut out[pad_at..]);
        out.extend_from_slice(payload);
        self.xor(&salt, &mut out[start + SALT..]);
        let mac = self.mac_of(&out[start..]);
        out.extend_from_slice(&mac);
    }

    /// Checks and unmasks `pkt` in place. Returns where the payload is inside `pkt` (start..end), or `None`
    /// when the datagram is not ours (a mac that does not match, too short, impossible padding length).
    /// Nothing is unmasked before the mac matched (compared in constant time).
    pub fn open(&self, pkt: &mut [u8]) -> Option<(usize, usize)> {
        if pkt.len() < HEAD + 1 {
            return None;
        }
        let body = pkt.len() - MAC;
        {
            use hmac::Mac;
            let mut m = self.mac.clone();
            m.update(&pkt[..body]);
            // constant-time compare of the first MAC bytes
            if m.verify_truncated_left(&pkt[body..]).is_err() {
                return None;
            }
        }
        let mut salt = [0u8; SALT];
        salt.copy_from_slice(&pkt[..SALT]);
        self.xor(&salt, &mut pkt[SALT..body]);
        let start = SALT + 1 + pkt[SALT] as usize;
        if start >= body {
            return None;
        }
        Some((start, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 + 3) as u8).collect()
    }

    #[test]
    fn roundtrip_many_sizes() {
        let m = Mask::new("token-123");
        for n in [
            1usize, 2, 17, 40, 399, 400, 401, 899, 900, 901, 1200, 1219, 1232, 1500,
        ] {
            let p = sample(n);
            let mut wire = vec![];
            m.seal(&p, &mut wire);
            assert!(
                wire.len() >= HEAD + n,
                "wire is shorter than payload+head for n={}",
                n
            );
            if n + HEAD <= MAX_WIRE {
                assert!(wire.len() <= MAX_WIRE, "n={} grew to {}", n, wire.len());
            }
            let (s, e) = m.open(&mut wire).expect("own packet must open");
            assert_eq!(&wire[s..e], &p[..], "payload differs for n={}", n);
        }
    }

    #[test]
    fn wrong_secret_is_dropped() {
        let a = Mask::new("one");
        let b = Mask::new("two");
        let mut ok = 0;
        for _ in 0..500 {
            let mut wire = vec![];
            a.seal(&sample(100), &mut wire);
            if b.open(&mut wire).is_some() {
                ok += 1;
            }
        }
        assert_eq!(ok, 0, "a packet masked with another secret was accepted");
    }

    #[test]
    fn garbage_is_dropped() {
        let m = Mask::new("secret");
        let mut rng = rand::thread_rng();
        let mut accepted = 0;
        for i in 0..20000usize {
            let mut junk = vec![0u8; 14 + (i % 1300)];
            rng.fill_bytes(&mut junk);
            if m.open(&mut junk).is_some() {
                accepted += 1;
            }
        }
        // the chance per packet is 2^-32
        assert_eq!(accepted, 0, "random bytes passed the tag check");
    }

    #[test]
    fn too_short_and_bad_padding() {
        let m = Mask::new("secret");
        assert!(m.open(&mut [0u8; 0]).is_none());
        assert!(m.open(&mut [0u8; HEAD]).is_none());
        // a correct header whose pad length points past the end must be refused
        let mut wire = vec![];
        m.seal(&sample(3), &mut wire);
        wire.truncate(HEAD + 1);
        // after truncation the pad (if any) may exceed the length; either way it must not panic
        assert!(m.open(&mut wire).is_none(), "a cut datagram never opens");
    }

    /// 3.85: a datagram changed anywhere (header, padding, payload, mac) or cut is not opened
    #[test]
    fn a_changed_datagram_never_opens() {
        let m = Mask::new("secret");
        let mut wire = vec![];
        m.seal(&sample(200), &mut wire);
        for i in 0..wire.len() {
            for bit in [0x01u8, 0x80] {
                let mut w = wire.clone();
                w[i] ^= bit;
                assert!(
                    m.open(&mut w).is_none(),
                    "byte {i} changed and it still opened"
                );
            }
        }
        for cut in 1..20 {
            let mut w = wire[..wire.len() - cut].to_vec();
            assert!(m.open(&mut w).is_none());
        }
        let mut w = wire.clone();
        w.extend_from_slice(&[0u8; 3]);
        assert!(m.open(&mut w).is_none());
        let mut ok = wire.clone();
        let (s, e) = m.open(&mut ok).expect("the datagram as sealed opens");
        assert_eq!(&ok[s..e], &sample(200)[..]);
    }

    #[test]
    fn nothing_fixed_on_the_wire() {
        // the same payload sealed twice never looks the same, and no byte position is constant
        let m = Mask::new("secret");
        let p = sample(120);
        let mut first_bytes = std::collections::HashSet::new();
        let mut lens = std::collections::HashSet::new();
        for _ in 0..400 {
            let mut w = vec![];
            m.seal(&p, &mut w);
            first_bytes.insert(w[0]);
            lens.insert(w.len());
        }
        assert!(
            first_bytes.len() > 100,
            "first byte has only {} values",
            first_bytes.len()
        );
        assert!(
            lens.len() > 100,
            "datagram length has only {} values",
            lens.len()
        );
    }

    #[test]
    fn big_packets_get_little_padding() {
        let m = Mask::new("secret");
        let p = sample(1200);
        for _ in 0..200 {
            let mut w = vec![];
            m.seal(&p, &mut w);
            assert!(w.len() <= HEAD + 1200 + 32);
        }
    }

    /// Whatever the secret, full hq (1200) and KCP (1150) packets still get random padding.
    #[test]
    fn full_packets_vary_in_size_for_every_secret() {
        for i in 0..64 {
            let m = Mask::new(&format!("token-{i}"));
            assert!((MIN_CAP..=MAX_WIRE).contains(&m.wire_cap));
            for n in [1150usize, 1200] {
                let mut lens = std::collections::HashSet::new();
                for _ in 0..200 {
                    let mut w = vec![];
                    m.seal(&sample(n), &mut w);
                    assert!(w.len() <= MAX_WIRE);
                    lens.insert(w.len());
                }
                assert!(
                    lens.len() > 4,
                    "secret {i}, n={n}: only {} sizes",
                    lens.len()
                );
            }
        }
    }

    #[test]
    fn appends_after_existing_bytes() {
        let m = Mask::new("secret");
        let mut out = vec![9u8, 9, 9];
        m.seal(&sample(50), &mut out);
        assert_eq!(&out[..3], &[9, 9, 9]);
        let mut wire = out[3..].to_vec();
        let (s, e) = m.open(&mut wire).unwrap();
        assert_eq!(&wire[s..e], &sample(50)[..]);
    }
}
