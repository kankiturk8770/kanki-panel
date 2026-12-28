//! A server that ends its accounts by itself while the panel is away
use super::*;

/// A server whose info is being read beside the round; one read per server at a time. The mark goes when this
/// is dropped (also when the task reading it panics, which before left the server never read again).
pub(super) struct Reading(pub(super) String);

impl Reading {
    pub(super) fn set() -> std::sync::MutexGuard<'static, HashSet<String>> {
        static READING: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
        READING
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn start(id: &str) -> Option<Reading> {
        Self::set()
            .insert(id.to_string())
            .then(|| Reading(id.to_string()))
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        Self::set().remove(&self.0);
    }
}

/// The setting that keeps, per user, what moved after the limit ...
const AFTER_LIMIT: &str = "after_limit";
/// ... of this many users at most (the latest)
const MAX_AFTER_LIMIT: usize = 500;
type Kept = serde_json::Map<String, serde_json::Value>;

/// What is kept now. None: it cannot be read (logged), and what a change would write back is not all of it
fn after_limit_kept(app: &App) -> Option<Kept> {
    match app.db.read_json(AFTER_LIMIT) {
        Ok(v) => Some(v.unwrap_or_default()),
        Err(e) => {
            eprintln!("traffic after the limit: not read, nothing noted: {}", e);
            None
        }
    }
}

/// A user who has data and time again (renewed, reset) starts with a clean «after the limit», one who was deleted
/// leaves nothing: only those of `users` stay who are at their end now
pub(super) fn keep_after_limit(app: &App, users: &[User]) {
    let _one = after_limit_lock();
    let Some(mut all) = after_limit_kept(app).filter(|a| !a.is_empty()) else {
        return;
    };
    let had = all.len();
    let ended: HashSet<String> = users
        .iter()
        .filter(|u| !u.active())
        .map(|u| u.id.to_string())
        .collect();
    all.retain(|k, _| ended.contains(k));
    if all.len() != had {
        app.db.save_json(AFTER_LIMIT, &all);
    }
}

/// `after_limit` is read, changed and written back by the round, the DNS counters and the panel: one at a time
fn after_limit_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// Data a user moved while already out of data, out of time or switched off (it should be close to
/// nothing: the last seconds before the servers took them off). Kept per user and source in
/// `after_limit` (the user's window in the panel shows it) and logged, so a server or protocol that
/// does not take such a user off is seen at once.
pub fn note_after_limit(app: &App, u: &User, src: &str, bytes: i64) {
    if bytes <= 0 {
        return;
    }
    let _one = after_limit_lock();
    eprintln!(
        "traffic after the limit: user {} ({}) moved {} bytes on {}",
        u.id, u.username, bytes, src
    );
    let Some(mut all) = after_limit_kept(app) else {
        return;
    };
    let e = all
        .entry(u.id.to_string())
        .or_insert(serde_json::Value::Null);
    if !e.is_object() {
        *e = serde_json::json!({ "src": {} });
    }
    let was = e["src"][src].as_i64().unwrap_or(0);
    e["src"][src] = serde_json::json!(was.saturating_add(bytes));
    e["last"] = serde_json::json!(now());
    if all.len() > MAX_AFTER_LIMIT {
        let mut v: Vec<(String, i64)> = all
            .iter()
            .map(|(k, v)| (k.clone(), v["last"].as_i64().unwrap_or(0)))
            .collect();
        v.sort_by_key(|x| x.1);
        for (k, _) in v.iter().take(all.len() - MAX_AFTER_LIMIT) {
            all.remove(k);
        }
    }
    app.db.save_json(AFTER_LIMIT, &all);
}

/// Server `name` left the panel: what users moved on it after their limit is forgotten. True when something went
pub fn forget_after_limit(app: &App, name: &str) -> bool {
    if name.trim().is_empty() {
        return false;
    }
    let _one = after_limit_lock();
    let Some(mut all) = after_limit_kept(app) else {
        return false;
    };
    let on_it = format!("{} · ", name);
    let mut any = false;
    all.retain(|_, e| {
        let Some(src) = e["src"].as_object_mut() else {
            return true;
        };
        let had = src.len();
        src.retain(|k, _| !k.starts_with(&on_it));
        any |= src.len() != had;
        !(had > 0 && src.is_empty())
    });
    if any {
        app.db.save_json(AFTER_LIMIT, &all);
    }
    any
}

/// What a user moved after the limit, by source: { "src": { "<server · protocol>": bytes }, "last": time }
pub fn after_limit_of(app: &App, uid: i64) -> serde_json::Value {
    app.db
        .json::<Kept>(AFTER_LIMIT)
        .remove(&uid.to_string())
        .unwrap_or_default()
}
