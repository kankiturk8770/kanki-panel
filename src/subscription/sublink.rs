//! Subscription links that keep the code out of access logs (3.65).
//!
//! A subscription code opens the whole account (every config, the Kanki app, the Hysteria2 password is
//! made from it), and a URL ends up in the logs of every proxy and CDN on the way. So the panel hands out
//! links without it, and old `/sub/<code>/…` links keep working:
//!
//! * `/sub/h/<hash>[/<kind>]`: `hash` = the first 40 hex digits of HMAC-SHA256(this panel's own link key,
//!   the code). It only fetches the subscription, cannot be turned back into the code, and is only good on
//!   this panel. A new code (reset in the panel) makes a new hash and the old link stops.
//! * `/sub/me[/<kind>]` with the code in a header (`X-Kanki-Sub: <code>`, or `Authorization: Bearer <code>`):
//!   for apps that can send headers; the URL carries nothing.
//!
//! `kind` is what `/sub/<code>/<kind>` has: raw, json, xray, xjson, v2, v2qr (none = the account page).

use crate::db::User;
use crate::App;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::Mutex;

/// The setting that holds this panel's link key (made once, never shown)
const KEY_SETTING: &str = "sub_link_key";
/// Hex digits of a hashed link
pub const HASH_LEN: usize = 40;
/// The header an app sends its code in
pub const CODE_HEADER: &str = "x-kanki-sub";
/// The longest code taken from a header (a real one is `kanki-<id>-<code>`)
const MAX_CODE: usize = 128;
/// The kinds a hashed or header link may ask for
pub const KINDS: &[&str] = &["raw", "json", "xray", "xjson", "v2", "v2qr"];

static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// This panel's link key, read (or made, the first time) at its start: every link hashed here uses the same key, and a
/// request reads no setting for it. A restore starts the panel again, so a key from a backup is read then. One that is
/// there and cannot be read stops the start: with a new one every link the users have would be dead.
pub fn init(db: &crate::db::Db) -> Result<(), String> {
    let k = crate::creds::kept_key(db, KEY_SETTING)?;
    KEY.get_or_init(|| k);
    Ok(())
}

fn hash_with(key: &str, code: &str) -> String {
    let Ok(mut m) = Hmac::<Sha256>::new_from_slice(key.as_bytes()) else {
        return String::new();
    };
    m.update(b"kanki-sub-link-v1:");
    m.update(code.as_bytes());
    hex::encode(m.finalize().into_bytes())[..HASH_LEN].to_string()
}

/// The hashed form of an account's code
pub fn hash_of(u: &User) -> String {
    KEY.get()
        .map(|k| hash_with(k, &u.sub_code()))
        .unwrap_or_default()
}

/// Whether `h` has the form of a hashed link (anything else is refused before any lookup)
pub fn valid_hash(h: &str) -> bool {
    h.len() == HASH_LEN
        && h.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// hash -> user id of every account, as they were read last
#[derive(Default)]
struct Index {
    ids: HashMap<String, i64>,
    /// the database they were read from (a panel has one; tests open many)
    db: usize,
    /// how many codes had been made by then (`txn::codes_made`), and when it was
    codes: u64,
    read: Option<std::time::Instant>,
}

impl Index {
    fn get(&self, db: usize, h: &str) -> Option<i64> {
        self.ids.get(h).copied().filter(|_| self.db == db)
    }

    /// Reading the accounts again would find nothing new: no code was made since, and it was a moment ago (for the codes
    /// another program made in the same database)
    fn fresh(&self, db: usize, codes: u64) -> bool {
        self.db == db && self.codes == codes && self.read.is_some_and(|t| t.elapsed() < REBUILD_GAP)
    }
}

fn index() -> std::sync::MutexGuard<'static, Index> {
    static I: std::sync::OnceLock<Mutex<Index>> = std::sync::OnceLock::new();
    I.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// The time between two readings of all accounts that hashes nobody has may start
const REBUILD_GAP: std::time::Duration = std::time::Duration::from_secs(5);

/// The number of the account a hash names. The hashes of every account are kept in memory; one that is not there reads the
/// accounts again when a code was made since (a new account or a new link works from its first second on), otherwise at
/// most once every few seconds, so guessed hashes cannot keep the panel busy. One reads them, the others wait for it; a
/// hash that is known never waits.
fn id_of(app: &App, key: &str, h: &str) -> Option<i64> {
    static READING: Mutex<()> = Mutex::new(());
    let db = std::ptr::from_ref(&app.db) as usize;
    if let Some(id) = index().get(db, h) {
        return Some(id);
    }
    let _one = READING.lock().unwrap_or_else(|e| e.into_inner());
    // (counted before the accounts are read: a code made meanwhile makes the next miss read again)
    let codes = crate::db::txn::codes_made();
    {
        let i = index();
        if let Some(id) = i.get(db, h) {
            return Some(id);
        }
        if i.fresh(db, codes) {
            return None;
        }
    }
    let users = match app.db.read_users() {
        Ok(v) => v,
        // the links that are known stay known
        Err(e) => {
            eprintln!("subscription links: {}", e);
            return None;
        }
    };
    let ids: HashMap<String, i64> = users
        .iter()
        .map(|u| (hash_with(key, &u.sub_code()), u.id))
        .collect();
    let id = ids.get(h).copied();
    *index() = Index {
        ids,
        db,
        codes,
        read: Some(std::time::Instant::now()),
    };
    id
}

/// The account a hashed link names, checked against its code of now
pub fn user_by_hash(app: &App, h: &str) -> Option<User> {
    if !valid_hash(h) {
        return None;
    }
    let key = KEY.get()?;
    let u = app.db.user(id_of(app, key, h)?)?;
    // the code may have changed since the index was made: the link must name the code of now
    crate::util::ct_eq(&hash_with(key, &u.sub_code()), h).then_some(u)
}

/// The code an app sent in a header (`X-Kanki-Sub`, or `Authorization: Bearer`), when it has the form of one
pub fn header_code(h: &axum::http::HeaderMap) -> Option<String> {
    let v = h
        .get(CODE_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .or_else(|| {
            h.get(axum::http::header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().strip_prefix("Bearer "))
                .map(|s| s.trim().to_string())
        })?;
    (!v.is_empty()
        && v.len() <= MAX_CODE
        && v.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
    .then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_names_one_account_and_follows_its_code() {
        let app = crate::test_app();
        let ua = app
            .db
            .create_user("hash-a", 0.0, 0, 1, "xray,hy2", "", "", 0)
            .unwrap();
        let ub = app
            .db
            .create_user("hash-b", 0.0, 0, 1, "xray,hy2", "", "", 0)
            .unwrap();
        let (a, b) = (ua.id, ub.id);
        let (ha, hb) = (hash_of(&ua), hash_of(&ub));
        assert!(valid_hash(&ha) && ha != hb && !ha.contains(&ua.code));
        assert_eq!(user_by_hash(&app, &ha).map(|u| u.id), Some(a));
        assert_eq!(user_by_hash(&app, &hb).map(|u| u.id), Some(b));
        // a new code: the old link stops, the new one works. At once, also when somebody asked for a dead link a moment ago
        for _ in 0..3 {
            let old = hash_of(&app.db.user(a).unwrap());
            app.db.immediate(|c| crate::db::txn::regen(c, a)).unwrap();
            assert!(user_by_hash(&app, &old).is_none());
            let fresh = hash_of(&app.db.user(a).unwrap());
            assert_eq!(user_by_hash(&app, &fresh).map(|u| u.id), Some(a));
            assert!(user_by_hash(&app, &ha).is_none());
        }
        let uc = app
            .db
            .create_user("hash-c", 0.0, 0, 1, "xray,hy2", "", "", 0)
            .unwrap();
        assert_eq!(user_by_hash(&app, &hash_of(&uc)).map(|u| u.id), Some(uc.id));
        // not a hash at all, or of another panel's key: nothing
        for bad in [
            "",
            "zz",
            &ha.to_uppercase(),
            &format!("{}0", ha),
            "../../api/users0000000000000000000000000",
        ] {
            assert!(user_by_hash(&app, bad).is_none(), "{}", bad);
        }
        assert_ne!(
            hash_with("another panel's key 0123456789abcdef", &ua.sub_code()),
            ha
        );
    }

    #[test]
    fn guessed_hashes_do_not_read_the_accounts_over_and_over() {
        let mut i = Index {
            ids: HashMap::from([("h".to_string(), 2)]),
            db: 7,
            codes: 4,
            read: Some(std::time::Instant::now()),
        };
        assert_eq!(
            (i.get(7, "h"), i.get(8, "h"), i.get(7, "x")),
            (Some(2), None, None)
        );
        assert!(i.fresh(7, 4));
        assert!(!i.fresh(7, 5), "a code was made since");
        assert!(!i.fresh(8, 4), "another database");
        i.read = std::time::Instant::now().checked_sub(REBUILD_GAP);
        assert!(!i.fresh(7, 4));
    }

    #[test]
    fn the_code_comes_only_from_its_headers_and_in_its_form() {
        let mut h = axum::http::HeaderMap::new();
        assert!(header_code(&h).is_none());
        h.insert(CODE_HEADER, "kanki-3-abcDEF123".parse().unwrap());
        assert_eq!(header_code(&h).as_deref(), Some("kanki-3-abcDEF123"));
        let mut h = axum::http::HeaderMap::new();
        h.insert(
            axum::http::header::AUTHORIZATION,
            "Bearer kanki-4-xyz".parse().unwrap(),
        );
        assert_eq!(header_code(&h).as_deref(), Some("kanki-4-xyz"));
        for bad in ["kanki-1-a b", "kanki/../x", "", &"a".repeat(MAX_CODE + 1)] {
            let mut h = axum::http::HeaderMap::new();
            h.insert(CODE_HEADER, bad.parse().unwrap());
            assert!(header_code(&h).is_none(), "{}", bad);
        }
    }
}
