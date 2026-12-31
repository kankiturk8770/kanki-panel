//! The firewall (ufw) ports Kanki opens, kept per service ("owner": the tunnels, Kanki DNS, Xray …), so a port is closed again as soon as what needed it is removed: a
//! deleted tunnel, a DNS server taken out of the panel, an Xray inbound, a server removed from the panel.
//!
//! A port is closed only when no other owner still needs it, never for SSH, and never while a program
//! that is not Kanki listens on it (an older rule of the admin for nginx on 443 stays open).
//!
//! The guard (3.38.0, a switch per server in the panel): ufw is turned on with every incoming port
//! closed except SSH and what Kanki uses here (every owner above, WireGuard, AmneziaWG, Hysteria2, the
//! panel's and the node's web ports, what Kanki's programs listen on, NAT redirects). Forwarding stays
//! allowed (VPN users and tunnels pass as before). The panel must confirm the server still works within
//! `GUARD_CONFIRM_SECS`; without that confirmation the server turns ufw off again by itself.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

mod guard;
mod left;
mod ssh;
#[cfg(test)]
mod tests;
mod ufw;
mod used;

pub use guard::*;
pub use left::again_loop;
use left::*;
use ssh::*;
pub use ufw::*;
pub use used::udp_in_use;
use used::*;

#[cfg(not(test))]
fn state_file() -> String {
    "/var/lib/kanki/fw.json".into()
}

// Tests: each test thread may have a state of its own; the ones that change the real firewall (`kernel_tests.sh`) use the
// real one
#[cfg(test)]
thread_local! {
    static TEST_STATE: std::cell::RefCell<String> = std::cell::RefCell::new("/var/lib/kanki/fw.json".into());
}

#[cfg(test)]
fn state_file() -> String {
    TEST_STATE.with(|s| s.borrow().clone())
}

/// how often the rules an owner still wants are allowed again (ufw may have been reset or turned on since)
const RECHECK_SECS: u64 = 600;

/// … and how soon after ufw did not take one of them, or did not answer, or the state could not be locked
const AGAIN_SECS: u64 = 60;

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default)]
struct State {
    /// owner -> the rules it needs ("443/tcp", "4000:4010/udp")
    owners: BTreeMap<String, BTreeSet<String>>,
    guard: Guard,
    /// every rule Kanki itself ever opened here (3.58.1): one that no owner needs any more is closed by itself
    opened: BTreeSet<String>,
    /// 3.68: unused rules that could not be closed (ufw kept them, or something outside Kanki opens them again):
    /// rule -> when Kanki stopped trying. They are reported, not retried every minute (the log spam of
    /// "closed unused 51820/udp" every ~64 s on a panel-only server)
    gave_up: BTreeMap<String, i64>,
    /// ufw's default policies before the guard changed them: what a roll back or turning it off restores
    prior: Option<Policies>,
    /// 4.0: rules nothing uses, and since when (unix seconds): one of them is closed by itself after `IDLE_SECS`
    idle: BTreeMap<String, i64>,
}

/// how long nothing may use an open port before it is closed by itself: a service that restarts, or a server that is
/// being updated, must find its port still open
const IDLE_SECS: i64 = 600;

/// the ports the system gives to outgoing UDP sockets: a socket there is not a service (Xray and Hysteria2 hold one for
/// every UDP flow of a user), so a port of this range counts only when a config or an owner names it
const OUTGOING: std::ops::RangeInclusive<u16> = 32768..=60999;

/// how long an unused rule that could not be closed is left alone before one more try
const GIVE_UP_SECS: i64 = 24 * 3600;

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// owner -> when its rules were last looked at, and for how many seconds that holds
type Seen = HashMap<String, (Instant, u64)>;

fn lock() -> &'static Mutex<Seen> {
    static L: OnceLock<Mutex<Seen>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(HashMap::new()))
}

/// "443/tcp" or "4000:4010/udp" (the only forms written into ufw commands)
pub fn valid_rule(r: &str) -> bool {
    let Some((ports, proto)) = r.split_once('/') else {
        return false;
    };
    if proto != "tcp" && proto != "udp" {
        return false;
    }
    let num = |s: &str| {
        s.parse::<u16>().map(|p| p > 0).unwrap_or(false) && s.bytes().all(|c| c.is_ascii_digit())
    };
    match ports.split_once(':') {
        Some((a, b)) => {
            num(a) && num(b) && a.parse::<u16>().unwrap_or(0) < b.parse::<u16>().unwrap_or(0)
        }
        None => num(ports),
    }
}

/// a rule for one port and protocol
pub fn rule(port: u16, udp: bool) -> String {
    format!("{}/{}", port, if udp { "udp" } else { "tcp" })
}

fn protected(r: &str, ssh: &BTreeSet<u16>) -> bool {
    r.split('/')
        .next()
        .and_then(|p| p.parse::<u16>().ok())
        .map(|p| ssh.contains(&p) && r.ends_with("/tcp"))
        .unwrap_or(false)
}

/// the last state that was read back fine (kept so a broken fw.json does not forget every owner)
fn backup() -> String {
    format!("{}.bak", state_file())
}

/// Read a state file: Ok(None) when it does not exist, Err when it is there but cannot be read.
fn read_state(path: &str) -> Result<Option<State>, ()> {
    match std::fs::read_to_string(path) {
        Ok(t) if t.trim().is_empty() => Err(()),
        Ok(t) => serde_json::from_str(&t).map(Some).map_err(|_| ()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// The saved state. None when fw.json is broken and there is no good backup either: then nobody knows
/// which owners still need which ports, so nothing may be closed on its account.
fn load_checked() -> Option<State> {
    match read_state(&state_file()) {
        Ok(s) => Some(s.unwrap_or_default()),
        Err(()) => match read_state(&backup()) {
            Ok(Some(s)) => {
                eprintln!(
                    "firewall: {} is broken, using the last good copy",
                    state_file()
                );
                Some(s)
            }
            _ => {
                eprintln!("firewall: {} is broken and has no good copy; no port is closed until the owners are known again", state_file());
                None
            }
        },
    }
}

fn load() -> State {
    load_checked().unwrap_or_default()
}

/// write `text` to `path` through a unique temp file, synced before the rename (the panel, node and agent share
/// the file); a failure is logged
fn write_atomic(path: &str, text: &str) -> bool {
    match crate::util::write_private(path, text) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("firewall: {} cannot be written: {}", path, e);
            false
        }
    }
}

fn save(s: &State) {
    let text = match serde_json::to_string(s) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("firewall: the state cannot be written out: {}", e);
            return;
        }
    };
    // the backup is only refreshed from a state that was written whole
    if write_atomic(&state_file(), &text) {
        write_atomic(&backup(), &text);
    }
}

/// An exclusive lock on the state for every Kanki process on this server, held while the guard lives
/// (load, change, save must not interleave between the panel, node and the tunnel agent). None = it could not be taken
/// (said once): then neither the state nor ufw is touched, or another program's change is written over and its port closed
/// or left open for good. What was asked for waits in `left`. Blocking: the other holder only runs a few ufw commands.
fn file_lock() -> Option<crate::util::ExLock> {
    static SAID: Told = Told::new();
    let state = state_file();
    let dir = std::path::Path::new(&state).parent();
    let lock = dir
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| crate::util::ExLock::take(&format!("{}.lock", state)));
    match lock {
        Ok(l) => {
            SAID.tell(String::new());
            Some(l)
        }
        Err(e) => {
            SAID.tell(format!(
                "{}.lock cannot be taken ({}): no port is opened or closed until it can",
                state, e
            ));
            None
        }
    }
}

/// The rules to close when `owner` goes from `old` to `want`: the ones nobody else needs any more, kanki-tunnel's agent
/// (`tunnels`) included.
fn to_close(
    st: &State,
    owner: &str,
    old: &BTreeSet<String>,
    want: &BTreeSet<String>,
    tunnels: &BTreeSet<String>,
) -> Vec<String> {
    let tunnels: Vec<(u16, u16, bool)> = tunnels.iter().filter_map(|r| span(r)).collect();
    old.iter()
        .filter(|r| !want.contains(*r) && !used(r, &tunnels, &HashSet::new()))
        .filter(|r| {
            !st.owners
                .iter()
                .any(|(o, rs)| o != owner && rs.contains(*r))
        })
        .cloned()
        .collect()
}

/// Open exactly the rules `want` for `owner`: new ones are allowed in ufw (when ufw is on), the ones it
/// no longer needs are deleted (unless another owner needs them, it is SSH, or a program that is not
/// Kanki listens there). Cheap when nothing changed: safe to call every few seconds. Blocking.
pub fn sync<I: IntoIterator<Item = String>>(owner: &str, want: I) {
    let ssh = ssh_ports();
    let want: BTreeSet<String> = want
        .into_iter()
        .filter(|r| valid_rule(r) && !protected(r, &ssh))
        .collect();
    let mut seen = lock().lock().unwrap_or_else(|e| e.into_inner());
    // what was left of it before is older than this
    left().owners.remove(owner);
    sync_held(&mut seen, owner, want);
}

/// `sync` with this program's lock held, for a checked `want`. One owner's rules are set in the order they were asked for.
fn sync_held(seen: &mut Seen, owner: &str, want: BTreeSet<String>) {
    let Some(_file) = file_lock() else {
        left().owners.insert(owner.to_string(), want);
        return;
    };
    let loaded = load_checked();
    let known = loaded.is_some();
    let mut st = loaded.unwrap_or_default();
    let old = st.owners.get(owner).cloned().unwrap_or_default();
    let recheck = seen
        .get(owner)
        .map(|(t, holds)| t.elapsed().as_secs() >= *holds)
        .unwrap_or(true);
    if old == want && !recheck {
        return;
    }
    if !ufw_here() {
        if want.is_empty() {
            st.owners.remove(owner);
        } else {
            st.owners.insert(owner.to_string(), want);
        }
        save(&st);
        seen.insert(owner.to_string(), (Instant::now(), RECHECK_SECS));
        return;
    }
    // a broken state (this one, or the one that names the tunnels' ports) forgot who else needs what: open what is wanted,
    // close nothing this time. What stays is still noted as Kanki's own: it is closed once it was unused for a while
    let tunnels = if known { tunnel_wants() } else { None };
    let (close, _tlock) = match tunnels {
        Some((tunnels, lock)) => (to_close(&st, owner, &old, &want, &tunnels), lock),
        None => (vec![], None),
    };
    let mut holds = RECHECK_SECS;
    match ufw_status() {
        Ok(status) if is_active(&status) => {
            // only the rules ufw does not have yet (one status read, not one command per port)
            let present = status_rules(&status);
            for r in want.iter().filter(|r| !present.contains(*r)) {
                if !ufw_allow(r) {
                    holds = AGAIN_SECS;
                }
            }
            st.opened.extend(want.iter().cloned());
        }
        Ok(_) => {}
        Err(e) => {
            eprintln!(
                "firewall: the ports of {} are looked at again in a minute: {}",
                owner, e
            );
            holds = AGAIN_SECS;
        }
    }
    for r in &close {
        let single = r.split('/').next().and_then(|p| p.parse::<u16>().ok());
        if let Some(p) = single {
            if crate::certbot::foreign_listener(p, r.ends_with("/udp")) {
                eprintln!("firewall: {} stays open (another program listens there)", r);
                continue;
            }
        }
        match ufw_delete(r) {
            Ok(true) => eprintln!("firewall: closed {} (no longer used by {})", r, owner),
            Ok(false) => {
                eprintln!(
                    "firewall: {} could not be closed; it is left as it is (reported as unused)",
                    r
                );
                st.gave_up.insert(r.clone(), unix_now());
            }
            Err(e) => {
                // still noted as Kanki's own: if it is open, it is closed once it was unused for a while
                eprintln!("firewall: is {} closed? {}", r, e);
                st.opened.insert(r.clone());
                continue;
            }
        }
        st.opened.remove(r);
    }
    if want.is_empty() {
        st.owners.remove(owner);
    } else {
        st.owners.insert(owner.to_string(), want);
    }
    save(&st);
    seen.insert(owner.to_string(), (Instant::now(), holds));
}

/// Close every port of `owner` (it was removed from this server). Blocking.
pub fn close(owner: &str) {
    sync(owner, Vec::<String>::new());
}

/// Close the ports of every owner and undo the guard (this server was removed from the panel). Blocking.
pub fn close_all() {
    let g = guard_tick(Some(false), false);
    if g.on {
        eprintln!("firewall: the guard could not be undone; ufw is left on (SSH is open)");
    }
    let owners: Vec<String> = load().owners.keys().cloned().collect();
    for o in owners {
        close(&o);
    }
}

/// every "port/proto" or "a:b/proto" rule of `ufw status` that allows anywhere (ranges too)
fn status_rules(status: &str) -> BTreeSet<String> {
    status
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().filter(|x| *x != "(v6)").collect();
            (f.len() >= 3 && f[1] == "ALLOW" && f[2] == "Anywhere" && valid_rule(f[0]))
                .then(|| f[0].to_string())
        })
        .collect()
}

/// The rules of `ufw status` the panel never touches: limited to a source, a named application, a deny, a rule without a
/// protocol. Shown as they are, so nothing open is hidden from the admin
fn manual_rules(status: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for l in status
        .lines()
        .map(str::trim)
        .skip_while(|l| !l.starts_with("--"))
        .skip(1)
    {
        let f: Vec<&str> = l.split_whitespace().filter(|x| *x != "(v6)").collect();
        if f.len() < 3 || (f[1] == "ALLOW" && f[2] == "Anywhere" && valid_rule(f[0])) {
            continue;
        }
        let r: String = f.join(" ").chars().take(120).collect();
        if !out.contains(&r) {
            out.push(r);
        }
    }
    out.truncate(MAX_MANUAL);
    out
}

/// how many hand-made rules are reported
const MAX_MANUAL: usize = 40;

/// The first and last port of a rule and whether it is UDP ("4000:4010/udp" -> 4000, 4010, true)
fn span(r: &str) -> Option<(u16, u16, bool)> {
    let (ports, proto) = r.split_once('/')?;
    let (a, b) = ports.split_once(':').unwrap_or((ports, ports));
    Some((a.parse().ok()?, b.parse().ok()?, proto == "udp"))
}

// ------------------------------------------------------------------ the guard

fn report_cache() -> &'static Mutex<Option<(Instant, serde_json::Value)>> {
    static C: OnceLock<Mutex<Option<(Instant, serde_json::Value)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}

/// What the agent reports: the ports of each owner, and the ports open in ufw that nothing uses (an
/// earlier version opened them for something deleted since, or they were opened by hand). Worked out at
/// most once a minute. Blocking.
pub fn report() -> serde_json::Value {
    let c = report_cache();
    let last = c.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some((at, v)) = &last {
        if at.elapsed().as_secs() < 60 {
            return v.clone();
        }
    }
    let status = match if ufw_here() {
        ufw_status()
    } else {
        Ok(String::new())
    } {
        Ok(s) => s,
        Err(e) => {
            eprintln!("firewall: {}", e);
            // what was known a minute ago is nearer to the truth than «off»
            if let Some((_, v)) = last {
                *c.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), v.clone()));
                return v;
            }
            String::new()
        }
    };
    let active = is_active(&status);
    // read once for the whole report, and without the tunnel's lock: `close_unused` asks again under it
    let tunnels = tunnel_ports(TUNNEL_STATE);
    let mut unused = match &tunnels {
        Some(t) if active => unused_with(&status, &load(), t),
        _ => vec![],
    };
    let manual = if active {
        manual_rules(&status)
    } else {
        vec![]
    };
    // 3.58.1: what Kanki opened and nothing uses any more is closed by itself (a removed tunnel, a moved port, an older
    // version); with the guard on, every unused rule is. The rest is only reported
    let old = {
        let file = file_lock();
        match file.as_ref().and_then(|_| load_checked()) {
            Some(mut st) => {
                let idle = st.idle.clone();
                let old = due(&mut st, &unused, unix_now());
                if st.idle != idle {
                    save(&st);
                }
                old
            }
            None => vec![],
        }
    };
    if !old.is_empty() {
        close_unused(&old);
        unused.retain(|r| !old.contains(r));
    }
    let st = load();
    // what is open (or would be with the guard on) and what for: the panel's port table of each server
    let ports: Vec<(String, Vec<String>)> = labeled(&st, &tunnels.unwrap_or_default())
        .into_iter()
        .map(|(r, w)| (r, w.into_iter().collect()))
        .collect();
    let v = serde_json::json!({ "owners": st.owners, "unused": unused, "guard": st.guard, "active": active, "ufw": ufw_here(), "ports": ports, "manual": manual });
    *c.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), v.clone()));
    v
}

/// The admin asked to close these ufw rules: each is closed only if it is still unused (no owner wants
/// it, not SSH, nothing listens there). Blocking.
pub fn close_unused(rules: &[String]) {
    let Some(_file) = file_lock() else {
        left().close.extend(rules.iter().cloned());
        return;
    };
    let Some(mut st) = load_checked() else { return };
    // the tunnel's agent wants no other port until the last rule is gone
    let Some((tunnels, _tlock)) = tunnel_wants() else {
        eprintln!("firewall: no unused port is closed now: the tunnels' ports are not known");
        return;
    };
    // checked again now: something may have started to use one since the list was made
    let still = match ufw_status() {
        Ok(status) => unused_with(&status, &st, &tunnels),
        Err(e) => {
            eprintln!("firewall: no unused port is closed now: {}", e);
            return;
        }
    };
    let mut closed = vec![];
    let mut stuck = vec![];
    for r in rules.iter().filter(|r| valid_rule(r) && still.contains(r)) {
        match ufw_delete(r) {
            Ok(true) => {
                eprintln!("firewall: closed unused {}", r);
                closed.push(r.clone());
            }
            Ok(false) => {
                eprintln!(
                    "firewall: unused {} could not be closed; not retried for a day",
                    r
                );
                stuck.push(r.clone());
            }
            // the next look finds it, if it is still open
            Err(e) => eprintln!("firewall: is unused {} closed? {}", r, e),
        }
    }
    if !closed.is_empty() || !stuck.is_empty() {
        // closed or not, it is no longer tracked as Kanki's own: the next report does not try it again
        st.opened
            .retain(|r| !closed.contains(r) && !stuck.contains(r));
        for r in &closed {
            st.gave_up.remove(r);
            st.idle.remove(r);
        }
        let t = unix_now();
        for r in stuck {
            st.gave_up.insert(r, t);
        }
        save(&st);
    }
    // the next report shows the new state
    *report_cache().lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// ufw answers nothing for a moment (part of `guard_live`): the guard stays on and nothing opens to all, and the port that
/// was asked for meanwhile opens a minute later, not ten
#[cfg(test)]
fn ufw_without_an_answer() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("kanki-ufw-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let fake = dir.join("ufw");
    std::fs::write(
        &fake,
        "#!/bin/sh\necho 'ERROR: Another app is currently holding the xtables lock'\nexit 1\n",
    )
    .expect("a ufw without an answer");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let path = std::env::var("PATH").expect("PATH");
    std::env::set_var("PATH", format!("{}:{}", dir.display(), path));
    assert!(ufw_active().is_err(), "the real ufw answered");
    let on = guard_tick(Some(true), false);
    sync("late", vec!["9555/tcp".to_string()]);
    std::env::set_var("PATH", path);
    std::fs::remove_dir_all(&dir).expect("the folder goes");
    assert!(on.on, "one question without an answer: {:?}", on);
    assert_eq!(read_policies().map(|p| p.incoming), Ok("deny".to_string()));
    assert!(!added_rules().contains("9555/tcp"));
    let holds = lock().lock().unwrap_or_else(|e| e.into_inner())["late"].1;
    assert_eq!(holds, AGAIN_SECS);
    lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut("late")
        .expect("seen")
        .1 = 0;
    sync("late", vec!["9555/tcp".to_string()]);
    assert!(added_rules().contains("9555/tcp"));
    close("late");
    assert!(!added_rules().contains("9555/tcp"));
}

/// The guard for real, with ufw and iptables, in a network namespace made for it (root; run by
/// `scripts/kernel_tests.sh`, which also checks from outside which ports answer).
#[cfg(test)]
#[test]
#[ignore]
fn guard_live() {
    let run = |prog: &str, args: &[&str]| crate::sys::run(prog, args, 60);
    let must = |prog: &str, args: &[&str]| assert!(run(prog, args).0, "{} {:?} failed", prog, args);
    let wait = |secs: u64| std::thread::sleep(std::time::Duration::from_secs(secs));
    must("ufw", &["--force", "disable"]);
    must("ufw", &["--force", "reset"]);
    crate::sys::remove(std::path::Path::new(&state_file()));
    crate::sys::remove(std::path::Path::new(&backup()));
    // a VPN server forwards; the VPN's own forwarding and NAT (like wg-quick) must survive ufw
    std::fs::write("/proc/sys/net/ipv4/ip_forward", "1").expect("ip_forward");
    must("iptables", &["-I", "FORWARD", "-i", "kt0", "-j", "ACCEPT"]);
    must(
        "iptables",
        &[
            "-t",
            "nat",
            "-A",
            "POSTROUTING",
            "-s",
            "10.79.0.0/16",
            "!",
            "-o",
            "kt0",
            "-j",
            "MASQUERADE",
        ],
    );
    // a tunnel's ports while ufw is still off: only remembered
    sync(
        "tunnels",
        vec!["8443/tcp".to_string(), "24300/udp".to_string()],
    );
    let g = guard_tick(Some(true), false);
    assert!(g.on && g.by_kanki && !g.confirmed, "{:?}", g);
    assert_eq!(ufw_active(), Ok(true));
    let added = added_rules();
    for r in ["22/tcp", "8443/tcp", "24300/udp"] {
        assert!(added.contains(r), "{} not open: {:?}", r, added);
    }
    assert!(!added.contains("9999/tcp"), "{:?}", added);
    let (_, verbose) = run("ufw", &["status", "verbose"]);
    assert!(
        verbose.contains("deny (incoming)")
            && verbose.contains("allow (outgoing)")
            && verbose.contains("allow (routed)"),
        "{}",
        verbose
    );
    let fwd = run("iptables", &["-S", "FORWARD"]).1
        + "\n"
        + &run("iptables", &["-t", "nat", "-S", "POSTROUTING"]).1;
    assert!(
        fwd.contains("-i kt0 -j ACCEPT") && fwd.contains("10.79.0.0/16"),
        "our rules are gone: {}",
        fwd
    );
    assert_eq!(
        std::fs::read_to_string("/proc/sys/net/ipv4/ip_forward")
            .unwrap_or_default()
            .trim(),
        "1",
        "forwarding was turned off"
    );
    println!("GUARD ON");
    wait(
        std::env::var("FW_HOLD")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(8),
    );
    // a tunnel is deleted and another made: its port closes, the new one opens at once (the tunnel
    // stops listening first, as Kanki does: the script stops the stand-in listener)
    for _ in 0..40 {
        if !crate::certbot::listening(8443, false) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    sync(
        "tunnels",
        vec!["24300/udp".to_string(), "9443/tcp".to_string()],
    );
    let added = added_rules();
    assert!(
        !added.contains("8443/tcp") && added.contains("9443/tcp"),
        "{:?}",
        added
    );
    println!("TUNNEL PORTS MOVED");
    wait(
        std::env::var("FW_HOLD")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(8),
    );
    // the panel never confirms: rolled back by itself
    {
        let _l = file_lock();
        let mut st = load();
        st.guard.since -= GUARD_CONFIRM_SECS + 5;
        save(&st);
    }
    // the panel is not reachable (the agent ticks with None): rolled back all the same
    let g = guard_tick(None, false);
    assert!(!g.on && g.note.starts_with("rolled back"), "{:?}", g);
    assert_eq!(ufw_active(), Ok(false), "still on after the roll back");
    // asked again without a new press: stays off; a new press turns it on, the panel confirms
    assert!(!guard_tick(Some(true), false).on);
    guard_reset_note();
    assert!(guard_tick(Some(true), false).on);
    let g = guard_tick(Some(true), true);
    assert!(g.on && g.confirmed, "{:?}", g);
    // confirmed: no roll back, however long
    {
        let _l = file_lock();
        let mut st = load();
        st.guard.since -= 10_000;
        save(&st);
    }
    assert!(guard_tick(Some(true), false).on && ufw_active() == Ok(true));
    ufw_without_an_answer();
    // turned off in the panel: ufw off again, as it was before Kanki
    let g = guard_tick(Some(false), false);
    assert!(!g.on && ufw_active() == Ok(false));
    let (_, fwd) = run("iptables", &["-S", "FORWARD"]);
    assert!(fwd.contains("-i kt0 -j ACCEPT"), "{}", fwd);
    // ufw already on and open to all (the admin's): the guard closes it, turning it off opens it again
    must("ufw", &["default", "allow", "incoming"]);
    must("ufw", &["--force", "enable"]);
    guard_reset_note();
    let g = guard_tick(Some(true), false);
    assert!(g.on && !g.by_kanki, "{:?}", g);
    assert_eq!(read_policies().map(|p| p.incoming), Ok("deny".to_string()));
    let g = guard_tick(Some(false), false);
    assert!(!g.on && ufw_active() == Ok(true), "{:?}", g);
    assert_eq!(
        read_policies().map(|p| p.incoming),
        Ok("allow".to_string()),
        "the admin's open ufw was left closed"
    );
    must("ufw", &["--force", "disable"]);
    println!("GUARD LIVE OK");
}
