//! What a server does with the panel's sync: its users' keys and logins, its firewall, its cores, and what it answers.
use crate::counted::Counted;
use crate::hy2meter::Login;
use crate::util::now;
use crate::wg::{self, PeerSpec, PeerStat};
use crate::App;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Serialize, Deserialize, Default)]
pub struct SyncReq {
    #[serde(default)]
    pub wg: Vec<PeerSpec>,
    #[serde(default)]
    pub awg: Vec<PeerSpec>,
    /// sub code -> username (Hysteria2)
    #[serde(default)]
    pub hy2: HashMap<String, String>,
    /// username -> (devices that may log in, 0): for an agent from before 4.3, which refused a login by it
    #[serde(default)]
    pub limits: HashMap<String, (i64, i64)>,
    /// MIX+ was removed: the panel always sends `{}` here, which an agent that still has MIX+ reads
    /// as "everything off" (it stops it and closes its port). Newer agents ignore it.
    #[serde(default)]
    pub kcore: Option<serde_json::Value>,
    /// WireGuard / AmneziaWG / Hysteria2 switched off on this server ("wg", "awg", "hy2"): stopped and
    /// their ports closed (see `cores::apply`); an older agent ignores it but gets no users for them
    #[serde(default)]
    pub off: Vec<String>,
    /// connection limit: addresses of extra devices on one WireGuard / AmneziaWG config, dropped by the
    /// firewall here ("wg 1.2.3.4:5678")
    #[serde(default)]
    pub block: Vec<String>,
    /// connection limit: how many Hysteria2 devices each user with more devices than places may have on this server
    /// (username -> devices); more are refused at login
    #[serde(default)]
    pub hy2_cap: HashMap<String, i64>,
    /// 4.3: the Hysteria2 logins that have no place (username -> login numbers): they are ended here
    #[serde(default)]
    pub hy2_out: HashMap<String, Vec<String>>,
    /// automatic MTU: interface -> MTU ("wg0" -> 1320) worked out by the panel (`mtu.rs`); empty =
    /// leave them; an older agent ignores it
    #[serde(default)]
    pub mtu: HashMap<String, u16>,
    /// 4.0: cores switched on here that this server does not have yet (core -> port): it installs them itself, and
    /// only them; an older agent ignores it
    #[serde(default)]
    pub install: HashMap<String, u16>,
    /// 4.0: Hysteria2's settings (`hy2conf::Hy2`); None = a panel that sends none: the config stays as it is
    #[serde(default)]
    pub hy2_conf: Option<crate::hy2conf::Hy2>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct SyncResp {
    #[serde(default)]
    pub wg: HashMap<String, PeerStat>,
    #[serde(default)]
    pub awg: HashMap<String, PeerStat>,
    /// what a panel from before 4.3 reads: Hysteria2's bytes since the last sync, and the devices of each user
    #[serde(default)]
    pub hy2: HashMap<String, (i64, i64)>,
    #[serde(default)]
    pub hy2_online: HashMap<String, i64>,
    /// 4.3: Hysteria2's counters since it started, by user, and the last ones of its process before: never reset, so an
    /// answer that is lost loses nothing
    #[serde(default)]
    pub hy2_count: Option<Counted>,
    #[serde(default)]
    pub hy2_before: Option<Counted>,
    /// 4.3: the open Hysteria2 logins of each user that are devices (None = an older node, or no Hysteria2 there)
    #[serde(default)]
    pub hy2_dev: Option<HashMap<String, Vec<Login>>>,
    /// this server's clock (unix seconds) when it answered: handshake times are compared with it,
    /// not with the panel's clock (an older node sends 0)
    #[serde(default)]
    pub now: i64,
}

fn loadavg() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .unwrap_or_default()
        .split_whitespace()
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
}

/// This server's keys, ports and params (used to build client configs)
pub fn local_info(app: &App) -> Value {
    let e = &app.env;
    let g = |k: &str| e.get(k).cloned().unwrap_or_default();
    let hy2 = crate::hy2::running_with();
    json!({
        "wg_pub": wg::iface_pub("wg"), "wg_port": wg::listen_port("wg"),
        "awg_pub": wg::iface_pub("awg"), "awg_port": wg::listen_port("awg"),
        "awg": wg::awg_params(),
        // 4.3: the newest AmneziaWG generation this server takes (`awgconf`)
        "awg_level": crate::awgconf::level(),
        "hy2_port": g("HY2_PORT"), "hy2_obfs": g("HY2_OBFS"), "hy2_sni": g("DOMAIN"),
        "hy2_insecure": g("HY2_INSECURE"),
        // 4.3: what its config really has now: the disguise of the packets, the ports that lead to it, and the
        // fingerprint of a certificate no authority signed
        "hy2_obfs_type": hy2.obfs, "hy2_hop": hy2.hop,
        "hy2_pin": if g("HY2_INSECURE") == "1" { hy2.pin } else { String::new() },
        // 3.85.2: this agent opens sealed bodies (`sign::seal_body`): the panel seals what it sends over plain http
        "seal": true,
        // 3.85.2: Hysteria2 runs without Kanki's ACL here (it did not start with it): shown as a problem in the panel
        "hy2_acl_off": crate::hy2::acl_off(),
        "hy2_conf_error": crate::hy2::settings_refused(),
        // 4.0: the cores installed here, and the installs of single ones that run or failed
        "installed": crate::cores::installed(), "core_setup": crate::cores::setup_states(),
        "services": crate::admin::service_states(), "version": crate::VERSION, "load": loadavg(),
        "stats": crate::admin::node_stats(),
    })
}

/// `local_info` off the async workers: it runs `systemctl` for every service and reads /proc, which
/// would hold a worker thread (and every request waiting on it) for a moment on each round
pub async fn local_info_async(app: &Arc<App>) -> Value {
    let a = app.clone();
    tokio::task::spawn_blocking(move || local_info(&a))
        .await
        .unwrap_or_else(|_| json!({}))
}

/// A blocking piece of the sync off the async workers; one that failed is logged under `what`
async fn off_thread<T: Send + 'static>(
    what: &str,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    match tokio::task::spawn_blocking(f).await {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("{}: the task failed: {}", what, e);
            None
        }
    }
}

/// Hysteria's service, its ACL and the key of its login check: until all are in place they are tried again on every round
/// (one at a time)
async fn hy2_safe() {
    static DONE: AtomicBool = AtomicBool::new(false);
    static RUN: Mutex<()> = Mutex::new(());
    if DONE.load(Ordering::Acquire) {
        return;
    }
    off_thread("hysteria2: the ACL / auth key", || {
        let _g = RUN.lock().unwrap_or_else(|e| e.into_inner());
        if DONE.load(Ordering::Acquire) {
            return;
        }
        let r = crate::hy2::ensure_unit()
            .and_then(|_| crate::hy2::ensure_acl())
            .and_then(|_| crate::hy2::ensure_auth_key());
        match r {
            Ok(()) => DONE.store(true, Ordering::Release),
            // an empty error: a refused ACL waiting for its next try (already said once)
            Err(e) if e.is_empty() => {}
            Err(e) => eprintln!("hysteria2: {} (tried again later)", e),
        }
    })
    .await;
}

/// Apply on this server
pub async fn apply_local(app: &App, req: SyncReq) -> SyncResp {
    SYNCED.store(true, Ordering::Release);
    hy2_safe().await;
    if let Some(c) = req.hy2_conf.clone() {
        let pass = app.env.get("HY2_OBFS").cloned().unwrap_or_default();
        let r = off_thread("hysteria2: the settings", move || {
            crate::hy2::settle(&c, &pass)
        })
        .await;
        if let Some(Err(e)) = r {
            eprintln!("hysteria2: {}", e);
        }
    }
    *app.hy2_allowed.lock().unwrap_or_else(|e| e.into_inner()) = req.hy2.clone();
    let block = req.block;
    off_thread("wg: the block list", move || {
        crate::connlimit::set_blocked(&block)
    })
    .await;
    // WireGuard / AmneziaWG users never reach the management ports or private networks (3.68)
    let env = app.env.clone();
    let r = off_thread("isolate", move || crate::isolate::apply(&env)).await;
    if let Some(Err(e)) = r {
        eprintln!("isolate: {} (tried again on the next round)", e);
    }
    let (off, install) = (req.off, req.install);
    off_thread("cores: the switch", move || {
        crate::cores::apply(&off);
        crate::cores::install_missing(&install);
    })
    .await;
    let kept = Kept {
        wg: req.wg,
        awg: req.awg,
        hy2: req.hy2.clone(),
    };
    let (path, mtu) = (kept_file(app), req.mtu);
    let (w, a) = off_thread("wg: the keys", move || {
        let r = (wg::apply("wg", &kept.wg), wg::apply("awg", &kept.awg));
        crate::mtu::apply_ifaces(&mtu);
        kept.save(&path);
        r
    })
    .await
    .unwrap_or_default();
    // Hysteria2's users that may not be here any more (expired, over quota, disabled), and devices without a place, are
    // cut off at once (3.68)
    let hy2 = crate::hy2meter::sync(app, &req.hy2, req.hy2_cap, &req.hy2_out).await;
    SyncResp {
        wg: w,
        awg: a,
        hy2: hy2.news,
        hy2_online: hy2.online,
        hy2_count: hy2.now,
        hy2_before: hy2.before,
        hy2_dev: hy2.logins,
        now: now(),
    }
}

/// New shared values for this server's AmneziaWG (`awgconf::apply`). Its interface may have been restarted for them: the
/// keys of the last sync are on it again at once.
pub async fn set_awg(app: &App, b: &Value) -> Result<(), String> {
    let s: crate::awgconf::Set = serde_json::from_value(b["params"].clone())
        .map_err(|e| format!("the values do not read: {}", e))?;
    let path = kept_file(app);
    off_thread("awg: the new values", move || {
        crate::awgconf::apply(&s)?;
        wg::apply("awg", &Kept::load(&path).awg);
        eprintln!("awg: new values in its config");
        Ok(())
    })
    .await
    .unwrap_or_else(|| Err("the task failed".into()))
}

/// A sync came since this program started: what was kept is old
static SYNCED: AtomicBool = AtomicBool::new(false);

/// 4.3: the users of the last sync, kept on this server (their keys and logins are in it: 0600). After a restart of the
/// server its users connect at once: before, they waited for the panel, for as long as it was away.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
struct Kept {
    #[serde(default)]
    wg: Vec<PeerSpec>,
    #[serde(default)]
    awg: Vec<PeerSpec>,
    #[serde(default)]
    hy2: HashMap<String, String>,
}

fn kept_file(app: &App) -> String {
    format!("{}/last-sync.json", app.data_dir())
}

impl Kept {
    fn load(path: &str) -> Kept {
        match std::fs::read_to_string(path) {
            Ok(t) => serde_json::from_str(&t).unwrap_or_else(|e| {
                eprintln!("sync: {} does not read: {}", path, e);
                Kept::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Kept::default(),
            Err(e) => {
                eprintln!("sync: {}: {}", path, e);
                Kept::default()
            }
        }
    }

    /// Written only when it changed
    fn save(&self, path: &str) {
        static LAST: Mutex<Option<Kept>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref() == Some(self) {
            return;
        }
        let r = serde_json::to_string(self)
            .map_err(|e| e.to_string())
            .and_then(|t| crate::util::write_private(path, &t).map_err(|e| e.to_string()));
        match r {
            Ok(()) => *last = Some(self.clone()),
            Err(e) => eprintln!("sync: {} could not be kept: {}", path, e),
        }
    }
}

/// The program started: Hysteria2's logins are checked against the last sync from the first moment on, and keys go back
/// on an interface that has none (the server was restarted). The panel's next sync has the last word.
pub fn restore(app: &Arc<App>) {
    let kept = Kept::load(&kept_file(app));
    *app.hy2_allowed.lock().unwrap_or_else(|e| e.into_inner()) = kept.hy2;
    let mut left = vec![("wg", kept.wg), ("awg", kept.awg)];
    left.retain(|x| !x.1.is_empty());
    if left.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        // the interfaces come up beside this program
        for _ in 0..60 {
            left.retain(|(proto, peers)| {
                if SYNCED.load(Ordering::Acquire) {
                    return false;
                }
                match wg::peers(proto) {
                    None => true,
                    Some(0) => {
                        wg::apply(proto, peers);
                        eprintln!("{}: {} keys of the last sync are back", proto, peers.len());
                        false
                    }
                    Some(_) => false,
                }
            });
            if left.is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_sync_is_kept_private_and_read_again() {
        use std::os::unix::fs::PermissionsExt;
        let app = crate::test_app();
        let path = kept_file(&app);
        assert_eq!(Kept::load(&path), Kept::default());
        let k = Kept {
            wg: vec![PeerSpec {
                pubkey: "K".into(),
                psk: "P".into(),
                ip: "10.66.0.2".into(),
            }],
            awg: vec![],
            hy2: HashMap::from([("pw".to_string(), "ali".to_string())]),
        };
        k.save(&path);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(Kept::load(&path), k);
        // logins are answered from it before the panel spoke
        restore(&app);
        assert_eq!(app.hy2_allowed.lock().unwrap()["pw"], "ali");
        std::fs::write(&path, "{ broken").unwrap();
        assert_eq!(Kept::load(&path), Kept::default());
    }

    /// A panel and an agent of different versions understand each other: what one does not know is left out
    #[test]
    fn older_and_newer_sides_read_each_other() {
        let old: SyncReq = serde_json::from_value(json!({
            "wg": [], "awg": [], "hy2": { "pw": "ali" }, "limits": { "ali": [1, 0] }, "kcore": {},
        }))
        .unwrap();
        assert!(old.hy2_out.is_empty() && old.hy2_conf.is_none());
        let old: SyncResp = serde_json::from_value(json!({
            "wg": { "K": { "rx": 1, "tx": 2, "handshake": 3 } }, "hy2": { "ali": [5, 6] }, "hy2_online": { "ali": 1 },
        }))
        .unwrap();
        assert_eq!((old.wg["K"].idle, old.hy2["ali"]), (None, (5, 6)));
        assert!(old.hy2_dev.is_none() && old.hy2_count.is_none());
        let new = serde_json::to_value(SyncResp::default()).unwrap();
        assert!(new["hy2_dev"].is_null() && new["hy2"].is_object());
    }
}
