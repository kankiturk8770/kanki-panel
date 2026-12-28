//! What each inbound moved, its limits, and the config a server is given.
use super::*;

/// Traffic of each inbound (id -> bytes), kept across restarts until the admin resets it.
pub fn ib_traffic(app: &App) -> HashMap<String, i64> {
    app.db.json("xray_ibt")
}

/// Add what each inbound moved since the server's last report (its running totals by tag).
pub(super) fn count_inbounds(app: &App, sid: &str, st: &Value) {
    let read = |v: &Value| {
        Some(Counted {
            run: v["run"].as_str()?.to_string(),
            users: v["inbounds"]
                .as_object()?
                .iter()
                .map(|(tag, b)| (tag.clone(), b.as_i64().unwrap_or(0)))
                .collect(),
        })
    };
    let Some(cur) = read(st) else {
        return;
    };
    let _one = ibt_lock();
    let key = format!("xray_ibprev_{}", sid);
    // (what cannot be read is not nothing: see `counted::cursor`)
    let prev = match app.db.read_json::<Value>(&key) {
        Ok(v) => Some(v.and_then(|v| read(&v)).unwrap_or_default()),
        Err(e) => {
            eprintln!("traffic of the inbounds: counted from here on again: {}", e);
            None
        }
    };
    let new = prev.as_ref().map_or_else(Vec::new, |p| {
        crate::counted::moved(p, read(&st["before"]).as_ref(), &cur)
    });
    if new.is_empty() && prev.is_some_and(|p| p.run == cur.run) {
        return;
    }
    let mut totals: HashMap<String, i64> = match app.db.read_json("xray_ibt") {
        Ok(t) => t.unwrap_or_default(),
        Err(e) => {
            eprintln!("traffic of the inbounds: not counted: {}", e);
            return;
        }
    };
    for (tag, bytes) in &new {
        if let Some(id) = tag.strip_prefix("in-") {
            let e = totals.entry(id.to_string()).or_default();
            *e = e.saturating_add(*bytes);
        }
    }
    app.db.set(
        "xray_ibt",
        &serde_json::to_string(&totals).unwrap_or_default(),
    );
    app.db.set(
        &key,
        &json!({ "run": cur.run, "inbounds": cur.users }).to_string(),
    );
}

/// The traffic of the inbounds that count by the day, week or month starts again from 0 when a new one begins. Looked at
/// once a minute with the servers' reports (an inbound that reached its limit moves nothing that would tell).
pub(super) fn periods(app: &App, now: i64) {
    static LAST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let last = LAST.load(std::sync::atomic::Ordering::Relaxed);
    if (0..60).contains(&(now - last)) {
        return;
    }
    LAST.store(now, std::sync::atomic::Ordering::Relaxed);
    start_again(app, now);
}

pub(super) fn start_again(app: &App, now: i64) {
    const KEY: &str = "xray_ib_period";
    let was: HashMap<String, i64> = serde_json::from_str(&app.db.get(KEY)).unwrap_or_default();
    let is: HashMap<String, i64> = settings(app)
        .inbounds
        .iter()
        .filter(|ib| !ib.more.reset.is_empty())
        .map(|ib| (ib.id.clone(), period(&ib.more.reset, now)))
        .collect();
    if is == was {
        return;
    }
    let _one = ibt_lock();
    let mut totals = ib_traffic(app);
    let had = totals.len();
    // (one that was just told to count this way goes on from where it is)
    totals.retain(|id, _| match (was.get(id), is.get(id)) {
        (Some(w), Some(i)) => w == i,
        _ => true,
    });
    if totals.len() != had {
        app.db.set(
            "xray_ibt",
            &serde_json::to_string(&totals).unwrap_or_default(),
        );
    }
    app.db
        .set(KEY, &serde_json::to_string(&is).unwrap_or_default());
}

/// The totals of inbounds that no longer exist go; says which
pub fn forget_inbound_totals(app: &App) -> Vec<String> {
    let live: std::collections::HashSet<String> = match read(app) {
        Ok(s) => s.inbounds.into_iter().map(|i| i.id).collect(),
        Err(e) => {
            eprintln!("xray: the inbounds' traffic is left as it is: {}", e);
            return vec![];
        }
    };
    let _one = ibt_lock();
    let mut totals = ib_traffic(app);
    let gone: Vec<String> = totals
        .keys()
        .filter(|k| !live.contains(*k))
        .cloned()
        .collect();
    if gone.is_empty() {
        return gone;
    }
    totals.retain(|k, _| live.contains(k));
    app.db.set(
        "xray_ibt",
        &serde_json::to_string(&totals).unwrap_or_default(),
    );
    gone.into_iter()
        .map(|k| format!("the traffic of the deleted inbound {}", k))
        .collect()
}

/// The inbound totals are added to by every server's report and reset by the admin: one at a time
pub(super) fn ibt_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// "" (working), "depleted" (its traffic limit is used up) or "expired".
pub fn ib_state(ib: &Inbound, used: i64) -> &'static str {
    if ib.total_gb > 0.0 && crate::util::gb(used) >= ib.total_gb {
        "depleted"
    } else if ib.expire > 0 && now() >= ib.expire {
        "expired"
    } else {
        ""
    }
}

/// The settings with only the inbounds that may run now.
pub(super) fn runnable(app: &App) -> XraySettings {
    runnable_of(app, settings(app))
}

fn runnable_of(app: &App, mut s: XraySettings) -> XraySettings {
    let t = ib_traffic(app);
    // an inbound on a server whose role (gaming) does not run Xray neither runs nor gives links
    let mut allowed: HashMap<String, bool> = HashMap::new();
    s.inbounds.retain(|ib| {
        let ok = *allowed
            .entry(ib.server.clone())
            .or_insert_with(|| crate::access::server_runs(app, &ib.server, "xray"));
        ok && ib.enabled && ib_state(ib, t.get(&ib.id).copied().unwrap_or(0)).is_empty()
    });
    s
}

/// The Xray config of server `sid` and its version, or None when it runs no Xray. An Err says nothing about it: a
/// server must never lose its Xray because the panel could not read what it should run
pub fn cfg_for(app: &App, sid: &str) -> Result<Option<(XrayCfg, String)>, String> {
    let s = read(app)?;
    if !runs(app, &s, sid) {
        return Ok(None);
    }
    let s = runnable_of(app, s);
    let domain = server_domain(&s, sid);
    let c = XrayCfg {
        config: build_config(&s, sid, &users_on(app, sid)?),
        version: s.version.clone(),
        certs: if domain.is_empty() {
            vec![]
        } else {
            vec![domain]
        },
    };
    let ver = sha256_hex(&serde_json::to_string(&c).unwrap_or_default())[..16].to_string();
    Ok(Some((c, ver)))
}
