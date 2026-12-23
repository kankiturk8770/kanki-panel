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

/// `after_limit` is read, changed and written back by the round, the DNS counters and the panel: one at a time
pub(super) fn after_limit_lock() -> std::sync::MutexGuard<'static, ()> {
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
    let mut all: serde_json::Value =
        serde_json::from_str(&app.db.get("after_limit")).unwrap_or(serde_json::json!({}));
    if !all.is_object() {
        all = serde_json::json!({});
    }
    let k = u.id.to_string();
    let e = &mut all[&k];
    if !e.is_object() {
        *e = serde_json::json!({ "src": {} });
    }
    let was = e["src"][src].as_i64().unwrap_or(0);
    e["src"][src] = serde_json::json!(was.saturating_add(bytes));
    e["last"] = serde_json::json!(now());
    // only the users that still exist, at most 500
    if let Some(m) = all.as_object_mut() {
        if m.len() > 500 {
            let mut v: Vec<(String, i64)> = m
                .iter()
                .map(|(k, v)| (k.clone(), v["last"].as_i64().unwrap_or(0)))
                .collect();
            v.sort_by_key(|x| x.1);
            for (k, _) in v.iter().take(m.len() - 500) {
                m.remove(k);
            }
        }
    }
    app.db.set("after_limit", &all.to_string());
    eprintln!(
        "traffic after the limit: user {} ({}) moved {} bytes on {}",
        u.id, u.username, bytes, src
    );
}

/// Server `name` left the panel: what users moved on it after their limit is forgotten. True when something went
pub fn forget_after_limit(app: &App, name: &str) -> bool {
    if name.trim().is_empty() {
        return false;
    }
    let _one = after_limit_lock();
    let raw = app.db.get("after_limit");
    let Ok(serde_json::Value::Object(mut all)) = serde_json::from_str(&raw) else {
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
        app.db
            .set("after_limit", &serde_json::Value::Object(all).to_string());
    }
    any
}

/// What a user moved after the limit, by source: { "src": { "<server · protocol>": bytes }, "last": time }
pub fn after_limit_of(app: &App, uid: i64) -> serde_json::Value {
    let all: serde_json::Value =
        serde_json::from_str(&app.db.get("after_limit")).unwrap_or(serde_json::json!({}));
    all[uid.to_string()].clone()
}
