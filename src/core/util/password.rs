//! Passwords and the codes of the two-step login
use super::*;

pub fn sha256_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

/// Constant-time string compare
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for i in 0..a.len() {
        d |= a[i] ^ b[i];
    }
    d == 0
}

/// PBKDF2-HMAC-SHA256 iterations of new hashes (3.68; OWASP's figure for SHA-256). Older hashes (120 000) still
/// open and are rewritten with this count at the next login.
pub const PBKDF2_ITERS: u32 = 600_000;

/// Fewer iterations than this are not accepted at all (a stored hash someone weakened)
pub(super) const PBKDF2_MIN: u32 = 100_000;

pub(super) const PBKDF2_MAX: u32 = 10_000_000;

/// "pbkdf2$<iters>$<salt>$<hex>" with `ring`'s PBKDF2 (audited, constant-time check)
pub fn hash_password(pass: &str) -> String {
    let salt = rand_token(16);
    let mut out = [0u8; 32];
    let iters = std::num::NonZeroU32::new(PBKDF2_ITERS).unwrap_or(std::num::NonZeroU32::MIN);
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        iters,
        salt.as_bytes(),
        pass.as_bytes(),
        &mut out,
    );
    format!("pbkdf2${}${}${}", PBKDF2_ITERS, salt, hex::encode(out))
}

/// Whether `pass` opens `stored`. The salted SHA-256 of before 3.13 ("salt$sha256") is still recognised so its
/// admin can log in once; the login then replaces it (`needs_rehash`).
pub fn check_password(stored: &str, pass: &str) -> bool {
    if let Some(rest) = stored.strip_prefix("pbkdf2$") {
        let parts: Vec<&str> = rest.splitn(3, '$').collect();
        if parts.len() != 3 {
            return false;
        }
        let Some(iters) = parts[0]
            .parse::<u32>()
            .ok()
            .filter(|i| (PBKDF2_MIN..=PBKDF2_MAX).contains(i))
            .and_then(std::num::NonZeroU32::new)
        else {
            return false;
        };
        let Ok(want) = hex::decode(parts[2]) else {
            return false;
        };
        return ring::pbkdf2::verify(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            iters,
            parts[1].as_bytes(),
            pass.as_bytes(),
            &want,
        )
        .is_ok();
    }
    match stored.split_once('$') {
        Some((salt, h)) => ct_eq(&sha256_hex(&format!("{}{}", salt, pass)), h),
        None => false,
    }
}

pub fn is_legacy_hash(stored: &str) -> bool {
    !stored.starts_with("pbkdf2$")
}

/// The hash is older or weaker than what `hash_password` makes now: rewrite it at this login
pub fn needs_rehash(stored: &str) -> bool {
    is_legacy_hash(stored)
        || stored
            .strip_prefix("pbkdf2$")
            .and_then(|r| r.split('$').next())
            .and_then(|i| i.parse::<u32>().ok())
            .map(|i| i < PBKDF2_ITERS)
            .unwrap_or(true)
}

// ---------------------------------------------------------------- TOTP (RFC 6238)
pub(super) const B32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let mut buf: u32 = 0;
    let mut bits = 0;
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(B32[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn base32_decode(s: &str) -> Vec<u8> {
    let mut out = vec![];
    let mut buf: u32 = 0;
    let mut bits = 0;
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let Some(v) = B32
            .iter()
            .position(|x| *x as char == c.to_ascii_uppercase())
        else {
            continue;
        };
        buf = (buf << 5) | v as u32;
        bits += 5;
        if bits >= 8 {
            out.push(((buf >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
    }
    out
}

pub fn totp_secret() -> String {
    let mut r = rand::thread_rng();
    let bytes: Vec<u8> = (0..20).map(|_| r.gen::<u8>()).collect();
    base32_encode(&bytes)
}

pub(super) fn hotp(key: &[u8], counter: u64) -> u32 {
    type H = Hmac<sha1::Sha1>;
    let Ok(mut m) = <H as Mac>::new_from_slice(key) else {
        return 0;
    };
    m.update(&counter.to_be_bytes());
    let r = m.finalize().into_bytes();
    let off = (r[19] & 0x0f) as usize;
    let bin = ((r[off] as u32 & 0x7f) << 24)
        | ((r[off + 1] as u32) << 16)
        | ((r[off + 2] as u32) << 8)
        | r[off + 3] as u32;
    bin % 1_000_000
}

/// The 30s step `code` belongs to (the step of `at`, or one either side), None when it is wrong.
/// A caller that remembers the last step it accepted can refuse the same code a second time.
pub fn totp_step(secret_b32: &str, code: &str, at: i64) -> Option<u64> {
    let code = code.trim();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let key = base32_decode(secret_b32);
    if key.is_empty() {
        return None;
    }
    let step = (at.max(0) / 30) as u64;
    [step.saturating_sub(1), step, step + 1]
        .into_iter()
        .find(|s| ct_eq(&format!("{:06}", hotp(&key, *s)), code))
}
