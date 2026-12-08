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

/// This panel's link key, read (or made, the first time) once per process: every link hashed here uses
/// the same key, and a request reads no setting for it. A restore starts the panel again, so a key from a
/// backup is read then.
fn link_key(app: &App) -> &'static str {
    static K: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    K.get_or_init(|| {
        let k = app.db.get(KEY_SETTING);
        if k.len() >= 32 {
            return k;
        }
        let k = crate::util::rand_token(48);
        app.db.set(KEY_SETTING, &k);
        if app.db.get(KEY_SETTING) != k {
            eprintln!("sublink: the new link key was not saved: links change at the next start");
        }
        k
    })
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
pub fn hash_of(app: &App, u: &User) -> String {
    hash_with(link_key(app), &u.sub_code())
}

/// Whether `h` has the form of a hashed link (anything else is refused before any lookup)
pub fn valid_hash(h: &str) -> bool {
    h.len() == HASH_LEN
        && h.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// hash -> user id of every account, as of the last rebuild
#[derive(Default)]
struct Index {
    ids: std::sync::Arc<HashMap<String, i64>>,
    /// the database the ids were read from (a panel has one; tests open many)
    db: usize,
    /// the number of the rebuild these ids came from (rebuilds started later replace them, older ones never do)
    gen: u64,
    /// the number given to the last rebuild started, and when
    started: u64,
    last: Option<std::time::Instant>,
}

impl Index {
    /// The ids read by rebuild number `mine` of database `db`, unless a rebuild started later is in already
    fn install(&mut self, mine: u64, db: usize, ids: HashMap<String, i64>) {
        if mine > self.gen {
            self.ids = std::sync::Arc::new(ids);
            self.db = db;
            self.gen = mine;
        }
    }
}

fn index() -> &'static Mutex<Index> {
    static I: std::sync::OnceLock<Mutex<Index>> = std::sync::OnceLock::new();
    I.get_or_init(|| Mutex::new(Index::default()))
}

/// The time between two rebuilds a missed hash may start
const REBUILD_GAP: std::time::Duration = std::time::Duration::from_secs(5);

/// The account a hashed link names. The hashes of every account are kept in memory; a hash not found
/// there rebuilds them (a new account, a new code), at most once every few seconds, so guessed hashes
/// cannot keep the panel busy. The accounts are read with the index unlocked (a lookup never waits for a
/// rebuild), and a rebuild started earlier never replaces one started later. A found account is checked
/// again against its code of now.
pub fn user_by_hash(app: &App, h: &str) -> Option<User> {
    if !valid_hash(h) {
        return None;
    }
    let key = link_key(app);
    let db = std::ptr::from_ref(&app.db) as usize;
    let mut g = index().lock().unwrap_or_else(|e| e.into_inner());
    let id = match g.ids.get(h).copied().filter(|_| g.db == db) {
        Some(id) => id,
        None => {
            if g.db == db && g.last.is_some_and(|t| t.elapsed() < REBUILD_GAP) {
                return None;
            }
            g.started += 1;
            let mine = g.started;
            g.last = Some(std::time::Instant::now());
            drop(g);
            let ids: HashMap<String, i64> = app
                .db
                .users()
                .into_iter()
                .map(|u| (hash_with(key, &u.sub_code()), u.id))
                .collect();
            let id = ids.get(h).copied();
            index()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .install(mine, db, ids);
            id?
        }
    };
    let u = app.db.user(id)?;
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
        let (ha, hb) = (hash_of(&app, &ua), hash_of(&app, &ub));
        assert!(valid_hash(&ha) && ha != hb && !ha.contains(&ua.code));
        assert_eq!(user_by_hash(&app, &ha).map(|u| u.id), Some(a));
        assert_eq!(user_by_hash(&app, &hb).map(|u| u.id), Some(b));
        // a new code: the old link stops, the new one works
        app.db
            .exec(
                "UPDATE users SET code='renewedcode0123456789' WHERE id=?1",
                &[&a],
            )
            .unwrap();
        assert!(user_by_hash(&app, &ha).is_none());
        let fresh = hash_of(&app, &app.db.user(a).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(10));
        // (a rebuild waits a few seconds after the last one: the hash of an account made just now is
        // found once the index is rebuilt)
        index().lock().unwrap().last = None;
        assert_eq!(user_by_hash(&app, &fresh).map(|u| u.id), Some(a));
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

    /// a rebuild that started earlier but ended later never puts back the older accounts
    #[test]
    fn an_older_rebuild_never_replaces_a_newer_one() {
        let mut i = Index::default();
        let newer = HashMap::from([("h-new".to_string(), 2)]);
        let older = HashMap::from([("h-old".to_string(), 1)]);
        i.install(2, 7, newer);
        i.install(1, 7, older);
        assert_eq!(
            (
                i.gen,
                i.ids.get("h-new").copied(),
                i.ids.get("h-old").copied()
            ),
            (2, Some(2), None)
        );
        i.install(3, 8, HashMap::new());
        assert_eq!((i.gen, i.db, i.ids.len()), (3, 8, 0));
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
