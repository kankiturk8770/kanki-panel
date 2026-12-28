//! Keeping the machines themselves current (4.0): the programs Kanki runs beside its own (Caddy, Hysteria2: the pinned
//! releases of the installer), the system's packages, and a reboot when the system asks for one.
//!
//! Nothing here happens by itself. The admin presses a button in the panel; the order goes to the server with the answer
//! to its next report, is carried out once (it has a number), by the installer in the background (`setup::Job`), and its
//! state comes back with the reports. «Update all» orders `deps` everywhere; the system's packages and the reboot are
//! ordered for one server at a time, because they can end connections.
use crate::setup::Job;
use crate::App;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};

/// Orders not taken within this long are dropped (a server that was off must not reboot hours later)
const VALID: i64 = 15 * 60;
/// How often the waiting system updates are counted
const COUNT_EVERY: i64 = 6 * 3600;
const REBOOT_DONE: &str = "/var/lib/kanki/reboot.req";
const LOGS_DONE: &str = "/var/lib/kanki/logs.req";
const KEY: &str = "upkeep_orders";

/// What can be ordered
pub const WHAT: [&str; 3] = ["deps", "os", "reboot"];
/// … and on the page of the logs: they are emptied
pub const LOGS: &str = "logs";

// ------------------------------------------------------------------ on the panel

type Orders = HashMap<String, HashMap<String, i64>>;

fn edit() -> MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn load(app: &App) -> Orders {
    serde_json::from_str(&app.db.get(KEY)).unwrap_or_default()
}

/// Orders `what` for the servers `sids`. The number of an order is its time in milliseconds, so the same button pressed
/// twice is two orders
pub fn order(app: &App, sids: &[String], what: &str, now_ms: i64) {
    let _g = edit();
    let mut m = load(app);
    let fresh = |at: &i64| now_ms - at < VALID * 1000;
    m.retain(|_, o| {
        o.retain(|_, at| fresh(at));
        !o.is_empty()
    });
    for s in sids {
        m.entry(s.clone())
            .or_default()
            .insert(what.to_string(), now_ms);
    }
    app.db.set(KEY, &json!(m).to_string());
}

/// The orders of the servers `live` does not know are dropped; whose they were
pub fn keep_orders(app: &App, live: impl Fn(&str) -> bool) -> Vec<String> {
    let _g = edit();
    let mut m = load(app);
    let gone: Vec<String> = m.keys().filter(|k| !live(k)).cloned().collect();
    if !gone.is_empty() {
        m.retain(|k, _| live(k));
        app.db.set(KEY, &json!(m).to_string());
    }
    gone
}

/// The orders for server `sid` that are still valid: {what: number}
pub fn orders_for(app: &App, sid: &str, now_ms: i64) -> Value {
    let o = load(app).remove(sid).unwrap_or_default();
    json!(o
        .into_iter()
        .filter(|(_, at)| now_ms - at < VALID * 1000)
        .collect::<HashMap<_, _>>())
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ------------------------------------------------------------------ on the server

fn job(what: &str) -> Job {
    Job::new(&format!("upkeep-{}", what))
}

/// Carries out the orders of the panel, each number once. Blocking, returns at once.
pub fn obey(orders: &Value) {
    for (what, var) in [("deps", "KANKI_DEPS"), ("os", "KANKI_OS_UPGRADE")] {
        let Some(n) = orders[what].as_i64() else {
            continue;
        };
        if let Err(e) = job(what).start(n, &[(var, "1".to_string())]) {
            eprintln!("upkeep: {} was not started: {}", what, e);
        }
    }
    if orders[LOGS].as_i64().is_some_and(|n| first(LOGS_DONE, n)) {
        if let Err(e) = crate::journal::clear() {
            eprintln!("upkeep: the logs: {}", e);
        }
    }
    if orders["reboot"]
        .as_i64()
        .is_some_and(|n| first(REBOOT_DONE, n))
    {
        eprintln!("the admin asked for a reboot in the panel: rebooting");
        crate::sys::logged("upkeep", "systemctl", &["reboot"], 60);
    }
}

/// Is `n` an order that was not carried out yet? Its number is written down first (`file`), or the server would come up to
/// the same order and reboot again
fn first(file: &str, n: i64) -> bool {
    let last = std::fs::read_to_string(file)
        .ok()
        .and_then(|t| t.trim().parse::<i64>().ok())
        .unwrap_or(0);
    if n <= last {
        return false;
    }
    match crate::util::write_private(file, &n.to_string()) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("upkeep: not done: {}: {}", file, e);
            false
        }
    }
}

/// How many packages `apt-get -s upgrade` would install, and how many of them come from the security archive
fn count_updates(sim: &str) -> (u64, u64) {
    let inst: Vec<&str> = sim.lines().filter(|l| l.starts_with("Inst ")).collect();
    let security = inst
        .iter()
        .filter(|l| l.to_ascii_lowercase().contains("security"))
        .count();
    (inst.len() as u64, security as u64)
}

/// The state of this machine's system for the panel: {updates, security, reboot, jobs: {deps?, os?}}. The packages are
/// counted every few hours only (it takes apt a second). Blocking.
pub fn report() -> Value {
    static COUNTED: OnceLock<Mutex<(i64, u64, u64)>> = OnceLock::new();
    let t = crate::util::now();
    let mut jobs = serde_json::Map::new();
    let mut redo = false;
    for what in ["deps", "os"] {
        let st = job(what).status();
        if st.is_object() {
            // the packages were just installed: count again
            redo |= what == "os" && st["state"] == "done";
            jobs.insert(what.to_string(), st);
        }
    }
    let mut c = COUNTED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let due = t - c.0 >= COUNT_EVERY || (redo && t - c.0 >= 600);
    if due && crate::sys::have("apt-get") {
        let (ok, out) = crate::sys::run(
            "apt-get",
            &["-s", "-o", "Debug::NoLocking=true", "upgrade"],
            60,
        );
        let (all, sec) = if ok { count_updates(&out) } else { (c.1, c.2) };
        *c = (t, all, sec);
    }
    json!({
        "updates": c.1, "security": c.2,
        "reboot": std::path::Path::new("/var/run/reboot-required").exists(),
        "jobs": jobs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_is_for_its_server_and_runs_out() {
        let app = crate::test_app();
        let t = 1_800_000_000_000;
        order(&app, &["a".into(), "b".into()], "deps", t);
        order(&app, &["a".into()], "reboot", t + 5);
        assert_eq!(
            orders_for(&app, "a", t + 10),
            json!({ "deps": t, "reboot": t + 5 })
        );
        assert_eq!(orders_for(&app, "b", t + 10), json!({ "deps": t }));
        assert_eq!(orders_for(&app, "c", t + 10), json!({}));
        // a server that was off for longer than that is not rebooted when it comes back
        assert_eq!(orders_for(&app, "a", t + VALID * 1000 + 10), json!({}));
        order(&app, &["c".into()], "os", t + VALID * 1000 + 10);
        assert!(!app.db.get(KEY).contains("\"a\""));
    }

    #[test]
    fn an_order_is_carried_out_once() {
        let f = std::env::temp_dir().join(format!("kanki-order-{}", crate::util::rand_token(8)));
        let f = f.to_string_lossy().to_string();
        assert!(first(&f, 5) && !first(&f, 5) && !first(&f, 4) && first(&f, 6));
        std::fs::remove_file(&f).unwrap();
        assert!(
            !first("/no/such/folder/x", 5),
            "what cannot be written down is not done"
        );
    }

    #[test]
    fn waiting_updates_are_counted_from_apts_own_plan() {
        let sim = "NOTE: This is only a simulation!\nInst libc6 [2.39-0ubuntu8.5] (2.39-0ubuntu8.6 Ubuntu:24.04/noble-updates, Ubuntu:24.04/noble-security [amd64])\nInst vim [1] (2 Ubuntu:24.04/noble-updates [amd64])\nConf libc6 (2.39)\n";
        assert_eq!(count_updates(sim), (2, 1));
        assert_eq!(count_updates(""), (0, 0));
    }
}
