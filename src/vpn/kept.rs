//! 4.3: what the last sync told this server, kept on it. After a restart of the server its users connect at once: before,
//! they waited for the panel, for as long as it was away.
//!
//! The kernel forgot everything by then: the users' keys, and with them the firewall around them. So the firewall is kept
//! as well and goes back first: nobody is let in to a server that does not keep them off its own ports, the provider's
//! network and the cloud's metadata. The panel's next sync has the last word.
use crate::hy2conf::Hy2;
use crate::wg::{self, PeerSpec};
use crate::App;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The last sync (its users' keys and logins are in it: 0600). A field an older version did not keep is empty
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Kept {
    pub wg: Vec<PeerSpec>,
    pub awg: Vec<PeerSpec>,
    pub hy2: HashMap<String, String>,
    /// the addresses of devices without a place (`connlimit`)
    pub block: Vec<String>,
    /// interface -> MTU (`mtu::apply_ifaces`)
    pub mtu: HashMap<String, u16>,
    /// Hysteria2's settings: the ports that lead to it
    pub hy2_conf: Option<Hy2>,
}

pub fn file(app: &App) -> String {
    format!("{}/last-sync.json", app.data_dir())
}

impl Kept {
    pub fn load(path: &str) -> Kept {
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
    pub fn save(&self, path: &str) {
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

    fn peers(&self, proto: &str) -> &[PeerSpec] {
        if proto == "awg" {
            &self.awg
        } else {
            &self.wg
        }
    }
}

/// The parts of a server that `Back` and `refill` put something back on
pub trait Server {
    fn isolate(&self) -> Result<(), String>;
    fn block(&self, list: &[String]);
    fn hop(&self, c: &Hy2) -> Result<(), String>;
    /// how many keys the interface has (None = it is not up)
    fn peers(&self, proto: &str) -> Option<usize>;
    fn mtu(&self, iface: &str, mtu: u16);
    fn keys(&self, proto: &str, keys: &[PeerSpec]);
}

/// This server
pub struct Here<'a> {
    pub env: &'a HashMap<String, String>,
}

impl Server for Here<'_> {
    fn isolate(&self) -> Result<(), String> {
        let r = crate::isolate::apply(self.env);
        // the users have IPv4 addresses only: rules a server without IPv6 filtering refuses keep nobody out
        match r {
            Err(e) if crate::isolate::stands(self.env) => {
                eprintln!("isolate: {}", e);
                Ok(())
            }
            r => r.and_then(|_| {
                crate::isolate::stands(self.env)
                    .then_some(())
                    .ok_or_else(|| "iptables does not keep the rules".to_string())
            }),
        }
    }
    fn block(&self, list: &[String]) {
        crate::connlimit::set_blocked(list);
    }
    fn hop(&self, c: &Hy2) -> Result<(), String> {
        crate::hy2::lead(c)
    }
    fn peers(&self, proto: &str) -> Option<usize> {
        wg::peers(proto)
    }
    fn mtu(&self, iface: &str, mtu: u16) {
        crate::mtu::apply_ifaces(&HashMap::from([(iface.to_string(), mtu)]));
    }
    fn keys(&self, proto: &str, keys: &[PeerSpec]) {
        wg::apply(proto, keys);
    }
}

/// The size the panel planned for the interface, with the TCP rules that go with it
fn size(s: &impl Server, kept: &Kept, proto: &str) {
    let iface = wg::iface(proto);
    if let Some(m) = kept.mtu.get(iface) {
        s.mtu(iface, *m);
    }
}

/// An interface that came up new has the size of its config file and no keys: the planned size first, then the keys
pub fn refill(s: &impl Server, kept: &Kept, proto: &str) {
    size(s, kept, proto);
    s.keys(proto, kept.peers(proto));
}

/// What is still to be put back after the server started
struct Back {
    kept: Kept,
    /// the users are kept off this server's own ports and the private networks
    safe: bool,
    hop: bool,
    /// the interfaces that were not up yet
    left: Vec<&'static str>,
    /// the last error told
    said: String,
}

impl Back {
    fn new(kept: Kept) -> Back {
        let left = ["wg", "awg"]
            .into_iter()
            .filter(|p| !kept.peers(p).is_empty() || kept.mtu.contains_key(wg::iface(p)))
            .collect();
        Back {
            hop: kept.hy2_conf.is_none(),
            kept,
            safe: false,
            left,
            said: String::new(),
        }
    }

    fn say(&mut self, e: String) {
        if e != self.said {
            eprintln!("sync: after the start: {} (tried again)", e);
            self.said = e;
        }
    }

    /// One try at everything that is left. True: all of it is back
    fn round(&mut self, s: &impl Server) -> bool {
        if !self.safe {
            match s.isolate() {
                Ok(()) => {
                    self.safe = true;
                    if !self.kept.block.is_empty() {
                        s.block(&self.kept.block);
                    }
                }
                Err(e) => self.say(e),
            }
        }
        if let Some(c) = self.kept.hy2_conf.clone().filter(|_| !self.hop) {
            match s.hop(&c) {
                Ok(()) => self.hop = true,
                Err(e) => self.say(e),
            }
        }
        let (kept, safe) = (&self.kept, self.safe);
        self.left.retain(|proto| match s.peers(proto) {
            None => true,
            // nobody comes in before the rules stand
            Some(0) if !safe => true,
            Some(0) => {
                refill(s, kept, proto);
                eprintln!(
                    "{}: {} keys of the last sync are back",
                    proto,
                    kept.peers(proto).len()
                );
                false
            }
            // (only the program was started again: the keys never went)
            Some(_) => {
                size(s, kept, proto);
                false
            }
        });
        self.safe && self.hop && self.left.is_empty()
    }
}

/// A sync came since this program started: what was kept is old. Held while a round of `restore` runs, so an old list
/// never overwrites a new one
static SYNCED: Mutex<bool> = Mutex::new(false);

/// The panel spoke: `restore` changes nothing from now on. Waits for its round. Blocking.
pub fn synced() {
    *SYNCED.lock().unwrap_or_else(|e| e.into_inner()) = true;
}

/// Hysteria2's logins are checked against the last sync from the first moment on
fn known(app: &App) -> Kept {
    let kept = Kept::load(&file(app));
    *app.hy2_allowed.lock().unwrap_or_else(|e| e.into_inner()) = kept.hy2.clone();
    kept
}

/// How often, and how far apart, the rest is tried: the interfaces come up beside this program
const TRIES: u32 = 60;
const EVERY: Duration = Duration::from_secs(2);

/// The program started: what the last sync had goes back where the server lost it
pub fn restore(app: &Arc<App>) {
    let kept = known(app);
    // (nothing was ever synced here: no users, nothing to keep them off)
    if kept == Kept::default() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let mut back = Back::new(kept);
        for _ in 0..TRIES {
            {
                let synced = SYNCED.lock().unwrap_or_else(|e| e.into_inner());
                if *synced || back.round(&Here { env: &app.env }) {
                    return;
                }
            }
            std::thread::sleep(EVERY);
        }
        eprintln!("sync: after the start: not everything of the last sync could be put back; the next sync does it");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn peer(k: &str) -> PeerSpec {
        PeerSpec {
            pubkey: k.into(),
            psk: "P".into(),
            ip: "10.66.0.2".into(),
        }
    }

    fn whole() -> Kept {
        Kept {
            wg: vec![peer("K")],
            awg: vec![peer("A")],
            hy2: HashMap::from([("pw".to_string(), "ali".to_string())]),
            block: vec!["wg 1.2.3.4:5678".into()],
            mtu: HashMap::from([("wg0".to_string(), 1320), ("awg0".to_string(), 1300)]),
            hy2_conf: Some(Hy2 {
                hop: "20000-30000".into(),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn the_last_sync_is_kept_private_and_read_again() {
        use std::os::unix::fs::PermissionsExt;
        let app = crate::test_app();
        let path = file(&app);
        assert_eq!(Kept::load(&path), Kept::default());
        let k = whole();
        k.save(&path);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(Kept::load(&path), k);
        // logins are answered from it before the panel spoke
        assert_eq!(known(&app), k);
        assert_eq!(app.hy2_allowed.lock().unwrap()["pw"], "ali");
        // the file of a version that kept the users alone
        std::fs::write(
            &path,
            r#"{"wg":[{"pubkey":"K","psk":"P","ip":"10.66.0.2"}],"awg":[],"hy2":{"pw":"ali"}}"#,
        )
        .unwrap();
        let old = Kept::load(&path);
        assert_eq!((old.wg, old.hy2["pw"].as_str()), (vec![peer("K")], "ali"));
        assert!(old.block.is_empty() && old.mtu.is_empty() && old.hy2_conf.is_none());
        std::fs::write(&path, "{ broken").unwrap();
        assert_eq!(Kept::load(&path), Kept::default());
    }

    /// A server that writes down what is done to it
    #[derive(Default)]
    struct Fake {
        did: RefCell<Vec<String>>,
        no_iptables: std::cell::Cell<bool>,
        up: RefCell<HashMap<&'static str, usize>>,
    }

    impl Fake {
        fn did(&self) -> Vec<String> {
            self.did.borrow_mut().drain(..).collect()
        }
        fn note(&self, x: String) {
            self.did.borrow_mut().push(x);
        }
    }

    impl Server for Fake {
        fn isolate(&self) -> Result<(), String> {
            if self.no_iptables.get() {
                return Err("iptables: no".into());
            }
            self.note("isolate".into());
            Ok(())
        }
        fn block(&self, list: &[String]) {
            self.note(format!("block {}", list.join(",")));
        }
        fn hop(&self, c: &Hy2) -> Result<(), String> {
            self.note(format!("hop {}", c.hop));
            Ok(())
        }
        fn peers(&self, proto: &str) -> Option<usize> {
            self.up.borrow().get(proto).copied()
        }
        fn mtu(&self, iface: &str, mtu: u16) {
            self.note(format!("mtu {} {}", iface, mtu));
        }
        fn keys(&self, proto: &str, keys: &[PeerSpec]) {
            self.note(format!("keys {} {}", proto, keys.len()));
        }
    }

    /// After a reboot without the panel the users come back to a server that has its firewall, each interface with its
    /// size before its keys
    #[test]
    fn the_firewall_is_back_before_the_users() {
        let (s, mut b) = (Fake::default(), Back::new(whole()));
        s.up.borrow_mut().insert("wg", 0);
        assert!(!b.round(&s), "awg0 is not up yet");
        assert_eq!(
            s.did(),
            [
                "isolate",
                "block wg 1.2.3.4:5678",
                "hop 20000-30000",
                "mtu wg0 1320",
                "keys wg 1"
            ]
        );
        // only what is left is tried again
        s.up.borrow_mut().insert("awg", 0);
        assert!(b.round(&s));
        assert_eq!(s.did(), ["mtu awg0 1300", "keys awg 1"]);
    }

    #[test]
    fn nobody_comes_in_while_the_firewall_refuses_its_rules() {
        let (s, mut b) = (Fake::default(), Back::new(whole()));
        s.no_iptables.set(true);
        s.up.borrow_mut().extend([("wg", 0), ("awg", 0)]);
        assert!(!b.round(&s) && !b.round(&s));
        assert_eq!(s.did(), ["hop 20000-30000"]);
        s.no_iptables.set(false);
        assert!(b.round(&s));
        let did = s.did();
        assert_eq!(did[0], "isolate");
        assert!(did.contains(&"keys wg 1".to_string()) && did.contains(&"keys awg 1".to_string()));
    }

    /// Only the program was started again: the keys are there, what the kernel may have lost of the size is not taken for
    /// granted; and a server without WireGuard users gets its ports back too
    #[test]
    fn keys_that_never_went_stay_and_the_rest_is_put_right() {
        let (s, mut b) = (Fake::default(), Back::new(whole()));
        s.up.borrow_mut().extend([("wg", 3), ("awg", 1)]);
        assert!(b.round(&s));
        assert!(!s.did().iter().any(|x| x.starts_with("keys")));
        let mut b = Back::new(Kept {
            hy2_conf: whole().hy2_conf,
            ..Default::default()
        });
        assert!(b.round(&s));
        assert_eq!(s.did(), ["isolate", "hop 20000-30000"]);
    }

    /// New values restart awg0: its size is back with its keys, not on the next sync
    #[test]
    fn a_restarted_interface_gets_its_size_before_its_keys() {
        let s = Fake::default();
        refill(&s, &whole(), "awg");
        assert_eq!(s.did(), ["mtu awg0 1300", "keys awg 1"]);
    }
}
