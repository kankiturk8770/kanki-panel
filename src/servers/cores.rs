//! WireGuard, AmneziaWG and Hysteria2 each on or off per server. The panel keeps which ones are off
//! (`core_off`: node id -> cores) and sends the list with every sync; the server stops and disables an
//! off core and closes its port, and starts it again when it is switched back on. A server that joins
//! gets all three off (installed, waiting to be switched on); servers from before stay as they were.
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
    serde_json::from_str(&app.db.get("core_off")).unwrap_or_default()
}

/// Held across every read-change-write of `core_off` (two switches pressed at once both stay)
fn edit() -> MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn save(app: &App, m: &HashMap<String, Vec<String>>) {
    app.db.set(
        "core_off",
        &serde_json::to_string(m).unwrap_or_else(|_| "{}".into()),
    );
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

/// A server that just joined: every core installed but off until it is switched on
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
    use std::collections::HashMap;
    use std::sync::{atomic::AtomicI64, Arc, Mutex};

    fn app() -> Arc<crate::App> {
        let dir =
            std::env::temp_dir().join(format!("kanki-cores-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(dir.join("kanki.db").to_str().unwrap());
        Arc::new(crate::App {
            db,
            env: HashMap::new(),
            hy2_allowed: Mutex::new(HashMap::new()),
            limits: Mutex::new(HashMap::new()),
            reported: Mutex::new(HashMap::new()),
            login_fails: Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: Mutex::new(HashMap::new()),
        })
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
        let a = app();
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
        let a = app();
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
