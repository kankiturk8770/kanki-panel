//! Which devices `devices::note` wrote lately: one refresh of an app is some fifteen requests, and one write
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a device that was written to its account's list is not written again
const TOUCH_EVERY: Duration = Duration::from_secs(60);

/// The most devices remembered at once
const MAX_NOTED: usize = 20_000;

/// The devices `note` wrote lately, (account, device id) → when and what: one refresh of an app asks for its whole list,
/// some fifteen requests at once
#[derive(Default)]
pub struct Noted(Mutex<HashMap<(i64, String), Touch>>);

#[derive(Clone, PartialEq)]
pub(super) struct Seen {
    pub(super) ip: String,
    pub(super) kind: &'static str,
    pub(super) app: &'static str,
}

struct Touch {
    at: Instant,
    seen: Seen,
}

impl Noted {
    /// Whether this device is to be written now; the first one who asks is told so, the others that ask at the same time
    /// are not
    pub(super) fn due(&self, key: &(i64, String), seen: &Seen, now: Instant) -> bool {
        let fresh = |t: &Touch| now.saturating_duration_since(t.at) < TOUCH_EVERY;
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if m.get(key).is_some_and(|t| fresh(t) && t.seen == *seen) {
            return false;
        }
        if m.len() >= MAX_NOTED {
            m.retain(|_, t| fresh(t));
        }
        if m.len() >= MAX_NOTED {
            m.clear();
        }
        let seen = seen.clone();
        m.insert(key.clone(), Touch { at: now, seen });
        true
    }

    /// The account's list was emptied (a new link, a deleted account): whoever comes next is written at once
    pub fn forget(&self, user: i64) {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|(u, _), _| *u != user);
    }
}

#[cfg(test)]
mod tests {
    use super::super::note;
    use super::*;
    use axum::http::HeaderMap;
    use serde_json::json;

    /// The refresh of an app writes its device once; what changed is written at once, and so is whoever comes after the
    /// list was emptied
    #[test]
    fn a_refresh_writes_its_device_once() {
        let app = crate::test_app();
        let new = |n: &str| {
            let u = app.db.create_user(n, 10.0, 30, 1, "xray", "", "", 0);
            u.unwrap()
        };
        let (ali, sara) = (new("ali"), new("sara"));
        let from = |ip: &str| {
            let mut h = HeaderMap::new();
            h.insert("x-kanki-device", "phone-1".parse().unwrap());
            h.insert("user-agent", "KankiVPN-Android".parse().unwrap());
            h.insert("x-forwarded-for", ip.parse().unwrap());
            h
        };
        let writes = || {
            let n = app.db.with(|c| c.total_changes());
            move |app: &crate::App| app.db.with(|c| c.total_changes()) - n
        };
        let ip = |u: &crate::db::User| {
            let d = super::super::of(&app, u.id);
            assert!(d.len() <= 1);
            d.first().map(|d| d["ip"].as_str().unwrap().to_string())
        };
        let (w, h) = (writes(), from("203.0.113.7"));
        std::thread::scope(|s| {
            for _ in 0..15 {
                s.spawn(|| note(&app, &ali, &h));
            }
        });
        assert_eq!(w(&app), 1);
        // the same device in another account, and on another network
        note(&app, &sara, &h);
        note(&app, &ali, &from("203.0.113.8"));
        assert_eq!(ip(&ali).as_deref(), Some("203.0.113.8"));
        assert_eq!(ip(&sara).as_deref(), Some("203.0.113.7"));
        // a new link, a deleted account: the list is empty, and the next request is in it
        let act = |id: i64, a: &str| crate::api::user_action(&app, id, a, &json!({})).unwrap();
        act(ali.id, "regen");
        assert_eq!(ip(&ali), None);
        note(&app, &ali, &from("203.0.113.8"));
        assert!(ip(&ali).is_some());
        act(ali.id, "delete");
        app.db.set("freed_numbers", "");
        let next = new("next");
        assert_eq!((next.id, ip(&next)), (ali.id, None));
        note(&app, &next, &from("203.0.113.8"));
        assert!(ip(&next).is_some());
        // a write that failed is tried again by the next request
        act(sara.id, "regen");
        let sql = |s: &str| app.db.exec(s, &[]).unwrap();
        sql("CREATE TRIGGER no BEFORE INSERT ON devices BEGIN SELECT RAISE(ABORT, 'refused'); END");
        note(&app, &sara, &h);
        sql("DROP TRIGGER no");
        note(&app, &sara, &h);
        assert!(ip(&sara).is_some());
    }

    #[test]
    fn a_device_is_written_again_after_a_minute_and_the_memory_is_bounded() {
        let n = Noted::default();
        let seen = Seen {
            ip: "203.0.113.7".into(),
            kind: "pc",
            app: "Browser",
        };
        let (t, key) = (Instant::now(), (1, "d".to_string()));
        assert!(n.due(&key, &seen, t));
        assert!(!n.due(&key, &seen, t + TOUCH_EVERY - Duration::from_millis(1)));
        assert!(n.due(&key, &seen, t + TOUCH_EVERY));
        for i in 0..MAX_NOTED + 5 {
            assert!(n.due(&(2, i.to_string()), &seen, t + TOUCH_EVERY));
            assert!(n.0.lock().unwrap().len() <= MAX_NOTED);
        }
    }
}
