//! WireGuard, AmneziaWG and Hysteria2 each on or off per server. The panel keeps which ones are off
//! (`core_off`: node id -> cores) and sends the list with every sync; the server stops and disables an
//! off core and closes its port, and starts it again when it is switched back on.
//!
//! 4.0: only the cores the admin chose are installed. A server says which ones it has (`installed`); one switched on
//! that is not there yet is installed by the server itself (`install_missing`), alone, on the port the panel picked,
//! and its state (running, failed and why) is shown in the panel until it is there.
use crate::App;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

/// (core, systemd unit, its config file on the server)
pub const CORES: [(&str, &str, &str); 3] = [
    ("wg", "wg-quick@wg0", "/etc/wireguard/wg0.conf"),
    ("awg", "awg-quick@awg0", "/etc/amnezia/amneziawg/awg0.conf"),
    ("hy2", "hysteria-server", "/etc/hysteria/config.yaml"),
];

/// node id -> the cores switched off there
pub fn load(app: &App) -> HashMap<String, Vec<String>> {
    app.db.json(OFF)
}

/// `load` for a caller that must not take a list that cannot be read for «none is off»
pub fn read(app: &App) -> Result<HashMap<String, Vec<String>>, String> {
    Ok(app.db.read_json(OFF)?.unwrap_or_default())
}

/// The setting that keeps them
const OFF: &str = "core_off";

/// Held across every read-change-write of `core_off` (two switches pressed at once both stay)
fn edit() -> MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn save(app: &App, m: &HashMap<String, Vec<String>>) {
    app.db.save_json(OFF, m);
}

/// The cores off on node `nid`: the ones switched off, and the ones its role does not run
pub fn off_list(app: &App, nid: &str) -> Vec<String> {
    with_role(app, load(app).remove(nid).unwrap_or_default(), nid)
}

/// Every node's effective off list (switched off, or not run by the node's role)
pub fn load_effective(app: &App) -> HashMap<String, Vec<String>> {
    let mut m = load(app);
    for n in app.db.nodes() {
        let l = m.remove(&n.id).unwrap_or_default();
        let l = with_role(app, l, &n.id);
        if !l.is_empty() {
            m.insert(n.id, l);
        }
    }
    m
}

fn with_role(app: &App, mut l: Vec<String>, nid: &str) -> Vec<String> {
    for (c, _, _) in CORES {
        if !crate::access::node_allows(app, nid, c) && !l.iter().any(|x| x == c) {
            l.push(c.to_string());
        }
    }
    l.sort();
    l
}

pub fn is_off(app: &App, nid: &str, core: &str) -> bool {
    off_list(app, nid).iter().any(|c| c == core)
}

/// Switches `core` on node `nid` off (or back on)
pub fn set(app: &App, nid: &str, core: &str, off: bool) -> Result<(), String> {
    if !CORES.iter().any(|c| c.0 == core) {
        return Err("core: wg, awg or hy2".into());
    }
    let role = crate::access::node_role(app, nid);
    if !off && !crate::access::node_allows(app, nid, core) {
        return Err(role.refusal(core));
    }
    let _edit = edit();
    let mut m = load(app);
    let l = m.entry(nid.to_string()).or_default();
    l.retain(|c| c != core);
    if off {
        l.push(core.to_string());
    }
    l.sort();
    if l.is_empty() {
        m.remove(nid);
    }
    save(app, &m);
    Ok(())
}

/// A server that just joined: every core off until it is switched on
pub fn all_off(app: &App, nid: &str) {
    let _edit = edit();
    let mut m = load(app);
    m.insert(
        nid.to_string(),
        CORES.iter().map(|c| c.0.to_string()).collect(),
    );
    save(app, &m);
}

/// The node left the panel
pub fn forget(app: &App, nid: &str) {
    let _edit = edit();
    let mut m = load(app);
    if m.remove(nid).is_some() {
        save(app, &m);
    }
}

// ------------------------------------------------------------------ on the server

const LAST: &str = "/var/lib/kanki/cores_off.json";
/// An install that failed is tried again by itself after this long (at once when the core is switched off and on)
const RETRY: i64 = 1800;

/// The cores installed on this server (their config is here)
pub fn installed() -> Vec<&'static str> {
    CORES
        .iter()
        .filter(|(_, _, conf)| std::path::Path::new(conf).exists())
        .map(|(c, _, _)| *c)
        .collect()
}

/// The install run of one core on this server
pub fn setup_job(core: &str) -> crate::setup::Job {
    crate::setup::Job::new(&format!("core-{}", core))
}

/// The installs of single cores on this server that are running or failed: {core: {state, code, tail}}
pub fn setup_states() -> serde_json::Value {
    let mut m = serde_json::Map::new();
    let here = installed();
    for (c, _, _) in CORES {
        let st = setup_job(c).status();
        if !here.contains(&c) && matches!(st["state"].as_str(), Some("running" | "failed")) {
            m.insert(c.to_string(), st);
        }
    }
    serde_json::Value::Object(m)
}

/// Which of the wanted cores to install now: one at a time (they share the package manager), none while one runs, a
/// failed one only after `RETRY`
fn next_install(
    want: &HashMap<String, u16>,
    here: &[&str],
    status: impl Fn(&str) -> serde_json::Value,
    now: i64,
) -> Option<(&'static str, u16)> {
    let st: Vec<(&'static str, serde_json::Value)> =
        CORES.iter().map(|(c, _, _)| (*c, status(c))).collect();
    if st.iter().any(|(_, s)| s["state"] == "running") {
        return None;
    }
    st.into_iter()
        .filter(|(c, _)| !here.contains(c))
        .filter(|(_, s)| {
            s["state"] != "failed" || now - s["started"].as_i64().unwrap_or(0) >= RETRY
        })
        .find_map(|(c, _)| want.get(c).filter(|p| **p > 0).map(|p| (c, *p)))
}

/// Installs the wanted cores this server does not have (core -> its port), in the background. Blocking, returns at once.
pub fn install_missing(want: &HashMap<String, u16>) {
    if want.is_empty() {
        return;
    }
    let now = crate::util::now();
    let Some((core, port)) = next_install(want, &installed(), |c| setup_job(c).status(), now)
    else {
        return;
    };
    let env = [
        ("KANKI_ADD_CORE", core.to_string()),
        ("KANKI_ADD_PORT", port.to_string()),
        ("KANKI_LOCAL_BIN", "1".to_string()),
    ];
    match setup_job(core).start(now, &env) {
        Ok(()) => eprintln!(
            "{}: switched on in the panel and not installed here: installing it ({})",
            core,
            setup_job(core).file("log")
        ),
        Err(e) => eprintln!("{}: the install could not be started: {}", core, e),
    }
}

/// An update of AmneziaWG that did not help is tried again after this long: it may only wait for a reboot
const RENEW_AGAIN: i64 = 86400;

/// The update of this server's AmneziaWG
fn renewal() -> crate::setup::Job {
    crate::setup::Job::new("awg-renew")
}

/// Whether to update now: it does not know the newest generation, and no update runs or was tried a short while ago (by
/// this version of the program: what stopped another one may be put right in this one)
fn renew_due(level: u8, last: &serde_json::Value, now: i64) -> bool {
    let ago = now - last["started"].as_i64().unwrap_or(0);
    let tried = last["version"] == env!("CARGO_PKG_VERSION") && ago < RENEW_AGAIN;
    level < crate::awgconf::NEWEST && last["state"] != "running" && !tried
}

/// Brings this server's AmneziaWG up to date when it is older than the values Kanki gives, in the background (4.6.7).
/// `asked` = the admin wants it now. Blocking, returns at once.
pub fn renew_amneziawg(asked: bool) -> Result<(), String> {
    if !crate::awgconf::installed() || switched_off().contains("awg") {
        return if asked {
            Err("AmneziaWG does not run on this server".into())
        } else {
            Ok(())
        };
    }
    let level = crate::awgconf::level();
    if asked && level >= crate::awgconf::NEWEST {
        return Err("AmneziaWG is up to date on this server".into());
    }
    // (they share the package manager)
    let busy = CORES
        .iter()
        .any(|(c, _, _)| setup_job(c).status()["state"] == "running");
    let last = renewal().status();
    if busy || last["state"] == "running" {
        return if asked {
            Err("an installation runs on this server now".into())
        } else {
            Ok(())
        };
    }
    let now = crate::util::now();
    if !asked && !renew_due(level, &last, now) {
        return Ok(());
    }
    renewal().start(now, &[("KANKI_AWG_RENEW", "1".to_string())])?;
    eprintln!(
        "awg: this server's AmneziaWG knows generation {} of {}: updating it ({})",
        level,
        crate::awgconf::NEWEST,
        renewal().file("log")
    );
    Ok(())
}

/// The update of AmneziaWG that runs or did not help yet, for the panel ({state, code, tail}; Null = nothing to say)
pub fn renewal_state() -> serde_json::Value {
    if !crate::awgconf::installed() || crate::awgconf::level() >= crate::awgconf::NEWEST {
        return serde_json::Value::Null;
    }
    renewal().status()
}

fn port_of(core: &str, conf: &str) -> Option<u16> {
    if core == "hy2" {
        let env = crate::util::load_env("/etc/kanki/kanki.env");
        return env.get("HY2_PORT").and_then(|p| p.trim().parse().ok());
    }
    listen_port(&std::fs::read_to_string(conf).ok()?)
}

/// `ListenPort = 51820 # moved` -> 51820
fn listen_port(t: &str) -> Option<u16> {
    t.lines()
        .find_map(|l| {
            let l = l.split('#').next().unwrap_or("").trim();
            l.strip_prefix("ListenPort")
                .map(|r| r.trim_start_matches([' ', '\t', '=']).trim().parse().ok())
        })
        .flatten()
}

fn systemctl(args: &[&str]) -> bool {
    crate::sys::logged("cores", "systemctl", args, 90)
}

/// The cores this server has switched off (the last list the panel sent that was applied here); an
/// unreadable file means none (as before the panel ever sent one)
pub fn switched_off() -> std::collections::BTreeSet<String> {
    match std::fs::read_to_string(LAST) {
        Ok(t) => serde_json::from_str::<Vec<String>>(&t)
            .map(|v| v.into_iter().collect())
            .unwrap_or_else(|e| {
                eprintln!(
                    "cores: {} is not readable ({}); treating every core as on",
                    LAST, e
                );
                Default::default()
            }),
        Err(_) => Default::default(),
    }
}

/// Applies the panel's list on this server. Only what changed since the last list is touched, so a
/// service stopped by hand (Dashboard > Services) is not started again by every sync. Blocking.
pub fn apply(off: &[String]) {
    let last: Vec<String> = std::fs::read_to_string(LAST)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut want: Vec<String> = off
        .iter()
        .filter(|c| CORES.iter().any(|x| x.0 == c.as_str()))
        .cloned()
        .collect();
    want.sort();
    want.dedup();
    if want == last {
        return;
    }
    // what is really in place: a core skipped (not installed) or whose systemctl failed keeps its old state
    // here, so the next sync tries it again
    let mut applied = last.clone();
    for (core, unit, conf) in CORES {
        let (now_off, was_off) = (
            want.iter().any(|c| c == core),
            last.iter().any(|c| c == core),
        );
        if now_off == was_off {
            continue;
        }
        // 3.85: a core not installed here is in the state the panel asks (nothing runs): recorded, so the list is
        // not "changed" on every sync for ever
        if !std::path::Path::new(conf).exists() {
            if now_off {
                // switched off: a failed install of it is forgotten, switching it on again starts anew
                setup_job(core).clear();
            }
            record(&mut applied, core, now_off);
            continue;
        }
        let port = port_of(core, conf);
        // the firewall follows only what systemctl really did: a core that would not stop keeps its port open,
        // one that would not start opens none
        let ok = if now_off {
            let ok = systemctl(&["disable", "--now", "-q", unit]);
            if ok {
                if let Some(p) = port {
                    crate::fw::delete_rule(&crate::fw::rule(p, true));
                }
                eprintln!("{}: switched off in the panel (stopped, port closed)", core);
            }
            ok
        } else {
            let ok = systemctl(&["enable", "--now", "-q", unit]);
            if ok {
                if let Some(p) = port {
                    crate::fw::allow_if_active(&crate::fw::rule(p, true));
                }
                eprintln!("{}: switched on in the panel (started, port open)", core);
            }
            ok
        };
        if ok {
            record(&mut applied, core, now_off);
        } else {
            eprintln!(
                "{}: could not be switched {} (trying again on the next sync)",
                core,
                if now_off { "off" } else { "on" }
            );
        }
    }
    if let Err(e) = std::fs::create_dir_all("/var/lib/kanki") {
        eprintln!("cores: /var/lib/kanki: {}", e);
    }
    match serde_json::to_string(&applied) {
        Ok(t) => {
            if let Err(e) = crate::util::write_private(LAST, &t) {
                eprintln!("cores: {} cannot be written: {}", LAST, e);
            }
        }
        Err(e) => eprintln!("cores: {}", e),
    }
}

/// Marks `core` off (or on) in the list of what is in place, kept sorted like the panel's list
fn record(applied: &mut Vec<String>, core: &str, off: bool) {
    applied.retain(|c| c != core);
    if off {
        applied.push(core.to_string());
    }
    applied.sort();
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn an_old_amneziawg_is_updated_once_a_day_at_most() {
        let day = super::RENEW_AGAIN;
        let last = |state: &str, at: i64| json!({ "state": state, "started": at, "version": env!("CARGO_PKG_VERSION") });
        // 4.6.8: an update that 4.6.7 left half way is not left so for a day
        let older = json!({ "state": "failed", "started": 10 * day - 60 });
        for (level, st, due) in [
            (2, older, true),
            (2, json!(null), true),
            (0, json!(null), true),
            (3, json!(null), false),
            (2, last("running", 0), false),
            (2, last("failed", 10 * day - 60), false),
            (2, last("done", 10 * day - 60), false),
            (2, last("failed", 9 * day), true),
        ] {
            assert_eq!(
                super::renew_due(level, &st, 10 * day),
                due,
                "{} {}",
                level,
                st
            );
        }
    }

    use std::collections::HashMap;

    #[test]
    fn only_a_wanted_core_that_is_not_there_is_installed_and_one_at_a_time() {
        use serde_json::{json, Value};
        let want: HashMap<String, u16> = [("wg", 51820u16), ("hy2", 8443)]
            .into_iter()
            .map(|(c, p)| (c.to_string(), p))
            .collect();
        let none = |_: &str| Value::Null;
        // AmneziaWG was not asked for: never installed
        assert_eq!(
            super::next_install(&want, &[], none, 100),
            Some(("wg", 51820))
        );
        assert_eq!(
            super::next_install(&want, &["wg"], none, 100),
            Some(("hy2", 8443))
        );
        assert_eq!(super::next_install(&want, &["wg", "hy2"], none, 100), None);
        // one is being installed: the next one waits
        let running = |c: &str| {
            if c == "wg" {
                json!({ "state": "running", "started": 90 })
            } else {
                Value::Null
            }
        };
        assert_eq!(super::next_install(&want, &[], running, 100), None);
        // a failed one does not block the others, and is tried again later
        let failed = |c: &str| {
            if c == "wg" {
                json!({ "state": "failed", "started": 90 })
            } else {
                Value::Null
            }
        };
        assert_eq!(
            super::next_install(&want, &[], failed, 100),
            Some(("hy2", 8443))
        );
        assert_eq!(super::next_install(&want, &["hy2"], failed, 100), None);
        assert_eq!(
            super::next_install(&want, &["hy2"], failed, 90 + super::RETRY),
            Some(("wg", 51820))
        );
        // no port was given: nothing to install
        let zero: HashMap<String, u16> = [("wg".to_string(), 0u16)].into_iter().collect();
        assert_eq!(super::next_install(&zero, &[], none, 100), None);
    }

    #[test]
    fn only_what_was_switched_is_recorded() {
        let mut a = vec!["wg".to_string()];
        super::record(&mut a, "hy2", true);
        assert_eq!(a, vec!["hy2".to_string(), "wg".to_string()]);
        super::record(&mut a, "wg", false);
        assert_eq!(a, vec!["hy2".to_string()]);
        super::record(&mut a, "hy2", true);
        assert_eq!(a, vec!["hy2".to_string()]);
    }

    #[test]
    fn a_new_server_starts_with_its_cores_off_and_old_ones_stay_on() {
        let a = crate::test_app();
        // a node from before: nothing stored, every core on
        assert!(!super::is_off(&a, "old", "wg") && !super::is_off(&a, "old", "hy2"));
        super::all_off(&a, "new");
        assert!(
            super::is_off(&a, "new", "wg")
                && super::is_off(&a, "new", "awg")
                && super::is_off(&a, "new", "hy2")
        );
        super::set(&a, "new", "awg", false).unwrap();
        assert_eq!(
            super::off_list(&a, "new"),
            vec!["hy2".to_string(), "wg".to_string()]
        );
        assert!(super::set(&a, "new", "dns", true).is_err());
        super::forget(&a, "new");
        assert!(super::off_list(&a, "new").is_empty());
    }

    #[test]
    fn switches_pressed_at_once_all_stay() {
        let a = crate::test_app();
        let hs: Vec<_> = (0..12)
            .map(|i| {
                let a = a.clone();
                std::thread::spawn(move || {
                    super::set(
                        &a,
                        &format!("n{}", i % 4),
                        ["wg", "awg", "hy2"][i / 4],
                        true,
                    )
                    .unwrap()
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        for n in 0..4 {
            assert_eq!(
                super::load(&a)[&format!("n{}", n)].len(),
                3,
                "a switch was lost: {:?}",
                super::load(&a)
            );
        }
    }

    #[test]
    fn the_port_is_read_past_comments() {
        assert_eq!(
            super::listen_port("[Interface]\nListenPort = 51820   # moved by Kanki\n"),
            Some(51820)
        );
        assert_eq!(
            super::listen_port("# ListenPort = 1\nListenPort=51821\n"),
            Some(51821)
        );
        assert_eq!(super::listen_port("ListenPort = x\n"), None);
    }
}
