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

const STATE: &str = "/var/lib/kanki/fw.json";
/// how often the rules an owner still wants are allowed again (ufw may have been reset or turned on since)
const RECHECK_SECS: u64 = 600;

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

/// ufw's default policies ("allow", "deny" or "reject") as `ufw default` takes them
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Policies {
    incoming: String,
    outgoing: String,
    routed: String,
}

const UFW_DEFAULTS: &str = "/etc/default/ufw";

/// The default policies written in /etc/default/ufw (ufw keeps them there, on or off)
fn policies_of(text: &str) -> Result<Policies, String> {
    let get = |key: &str| -> Result<String, String> {
        let v = text
            .lines()
            .filter_map(|l| {
                l.split('#')
                    .next()?
                    .trim()
                    .strip_prefix(key)?
                    .trim_start()
                    .strip_prefix('=')
            })
            .next_back()
            .map(|v| v.trim().trim_matches('"').trim().to_ascii_uppercase())
            .ok_or_else(|| format!("{} is not set in {}", key, UFW_DEFAULTS))?;
        match v.as_str() {
            "ACCEPT" => Ok("allow".into()),
            "DROP" => Ok("deny".into()),
            "REJECT" => Ok("reject".into()),
            _ => Err(format!("{}={} in {} is not a policy", key, v, UFW_DEFAULTS)),
        }
    };
    Ok(Policies {
        incoming: get("DEFAULT_INPUT_POLICY")?,
        outgoing: get("DEFAULT_OUTPUT_POLICY")?,
        routed: get("DEFAULT_FORWARD_POLICY")?,
    })
}

fn read_policies() -> Result<Policies, String> {
    let text = std::fs::read_to_string(UFW_DEFAULTS)
        .map_err(|e| format!("{} cannot be read: {}", UFW_DEFAULTS, e))?;
    policies_of(&text)
}

/// Undo the guard: ufw off again when Kanki turned it on, and the default policies as they were before
/// (incoming first: what was reachable before is reachable again before anything else is touched)
fn undo(by_kanki: bool, prior: Option<&Policies>) -> Result<(), String> {
    if by_kanki {
        let (ok, out) = ufw(&["--force", "disable"]);
        if !ok {
            return Err(format!(
                "ufw could not be turned off: {}",
                crate::sys::last_line(&out)
            ));
        }
    }
    let Some(p) = prior else {
        // a guard turned on before 3.85.3 did not keep them: ufw is off when Kanki turned it on, otherwise the
        // admin's own ufw stays as it is
        return Ok(());
    };
    for (dir, policy) in [
        ("incoming", &p.incoming),
        ("outgoing", &p.outgoing),
        ("routed", &p.routed),
    ] {
        let (ok, out) = ufw(&["default", policy, dir]);
        if !ok {
            return Err(format!(
                "\"ufw default {} {}\" failed: {}",
                policy,
                dir,
                crate::sys::last_line(&out)
            ));
        }
    }
    Ok(())
}

/// how long an unused rule that could not be closed is left alone before one more try
const GIVE_UP_SECS: i64 = 24 * 3600;

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// rule numbers in `ufw status numbered` for exactly `r` (v4 and v6), highest first (deleting one renumbers
/// the ones after it)
fn numbered(status: &str, r: &str) -> Vec<u32> {
    let mut v: Vec<u32> = status
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let rest = l.strip_prefix('[')?;
            let (n, tail) = rest.split_once(']')?;
            let f: Vec<&str> = tail.split_whitespace().filter(|x| *x != "(v6)").collect();
            // 3.85: only an allow from anywhere ("[ 2] 53/udp ALLOW IN Anywhere"), never one limited to a source
            (f.first() == Some(&r)
                && f.get(1) == Some(&"ALLOW")
                && f.get(2) == Some(&"IN")
                && f.get(3) == Some(&"Anywhere"))
            .then(|| n.trim().parse().ok())
            .flatten()
        })
        .collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v.dedup();
    v
}

/// Deletes the allow rule `r` and says whether ufw really no longer has it. `ufw delete allow X` exits 0 even
/// for a rule it does not find (one added as `proto udp to any port X`, with a comment, …): then the rule is
/// deleted by its numbers.
fn ufw_delete(r: &str) -> bool {
    if !valid_rule(r) {
        return false;
    }
    // its exit status says nothing (see above): what ufw lists afterwards does
    let (_, out) = ufw(&["--force", "delete", "allow", r]);
    if !status_rules(&ufw_status()).contains(r) {
        return true;
    }
    eprintln!(
        "firewall: {} is still listed after deleting it ({}); deleting it by number",
        r,
        crate::sys::last_line(&out)
    );
    let (_, num) = ufw(&["status", "numbered"]);
    for n in numbered(&num, r) {
        crate::sys::logged(
            "firewall",
            "ufw",
            &["--force", "delete", &n.to_string()],
            UFW_SECS,
        );
    }
    !status_rules(&ufw_status()).contains(r)
}

/// The port ranges the panel gives Kanki's cores (WireGuard/AmneziaWG, Hysteria2) and the system's outgoing range (an
/// older version took users' own UDP flows for services and opened their ports): an unused open rule in them was left
/// by Kanki, not opened by hand
fn kanki_range(r: &str) -> bool {
    // the cores' and the tunnels' ports here are all UDP: a TCP rule in the same numbers was opened by someone else
    if !r.ends_with("/udp") {
        return false;
    }
    let Some(p) = r.split('/').next().and_then(|p| p.parse::<u16>().ok()) else {
        return false;
    };
    OUTGOING.contains(&p)
        || [(8444, 8499), (30000, 30999), (4000, 4299), (24300, 24399)]
            .iter()
            .any(|(a, b)| (*a..=*b).contains(&p))
}

/// The firewall guard of this server
#[derive(Serialize, Deserialize, Default, Debug, PartialEq, Clone)]
#[serde(default)]
pub struct Guard {
    /// ufw is on with only Kanki's ports and SSH open
    pub on: bool,
    /// Kanki turned ufw on (it was off): turning the guard off turns ufw off again
    pub by_kanki: bool,
    /// when it was turned on (unix seconds)
    pub since: i64,
    /// the panel saw the server still working afterwards
    pub confirmed: bool,
    /// why it is off although the panel asked for it ("" = nothing to say)
    pub note: String,
}

/// without the panel's confirmation this long after turning ufw on, the server turns it off again
pub const GUARD_CONFIRM_SECS: i64 = 180;

/// how long one ufw command may take (it waits for the xtables lock of another program)
const UFW_SECS: u64 = 60;

/// `ufw args...` as an argument list (never through a shell), with a time limit
fn ufw(args: &[&str]) -> (bool, String) {
    crate::sys::run("ufw", args, UFW_SECS)
}

/// `ufw status` (empty when ufw cannot be asked)
fn ufw_status() -> String {
    let (ok, out) = ufw(&["status"]);
    if ok {
        out
    } else {
        eprintln!(
            "firewall: ufw status failed: {}",
            crate::sys::last_line(&out)
        );
        String::new()
    }
}

/// Allow `r` ("443/tcp") in ufw: false (and logged) when ufw refused it
fn ufw_allow(r: &str) -> bool {
    valid_rule(r) && crate::sys::logged("firewall", "ufw", &["allow", r], UFW_SECS)
}

/// Delete the allow rule `r` from ufw (a removed service's port) when ufw is installed; false (and logged) when
/// it is still there
pub fn delete_rule(r: &str) -> bool {
    if !ufw_here() {
        return true;
    }
    if protected(r, &ssh_ports()) {
        eprintln!("firewall: {} is SSH: it stays open", r);
        return false;
    }
    let gone = ufw_delete(r);
    if !gone {
        eprintln!("firewall: {} could not be deleted from ufw", r);
    }
    gone
}

/// Allow `r` when ufw is installed and on (a moved port of a core): with ufw off nothing is closed anyway
pub fn allow_if_active(r: &str) -> bool {
    if !valid_rule(r) {
        eprintln!("firewall: {:?} is not a rule", r);
        return false;
    }
    !ufw_here() || !ufw_active() || ufw_allow(r)
}

fn lock() -> &'static Mutex<HashMap<String, Instant>> {
    static L: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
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

/// The port of an address with one: `1.2.3.4:2222`, `[::]:2222` (`::`, `fe80::1` or `0.0.0.0` name none)
fn addr_port(a: &str) -> Option<u16> {
    let p = match a.strip_prefix('[') {
        Some(rest) => rest.split_once("]:")?.1,
        None => {
            let (host, p) = a.rsplit_once(':')?;
            if host.contains(':') {
                return None;
            }
            p
        }
    };
    p.parse().ok().filter(|p| *p > 0)
}

/// The SSH port of one sshd_config line, or of a line of `sshd -T`: `Port 2222`, `port=2222`,
/// `  PORT  2222  # moved`, `ListenAddress 1.2.3.4:2222` (sshd reads keywords in any case, with whitespace or
/// `=` between keyword and value; a port in a ListenAddress is used instead of Port for that address)
fn sshd_port(line: &str) -> Option<u16> {
    let l = line.split('#').next()?.trim();
    let (k, v) = l.split_once(|c: char| c.is_whitespace() || c == '=')?;
    let v = v
        .trim_start_matches(|c: char| c.is_whitespace() || c == '=')
        .split_whitespace()
        .next()?;
    if k.eq_ignore_ascii_case("port") {
        v.parse().ok().filter(|p| *p > 0)
    } else if k.eq_ignore_ascii_case("listenaddress") {
        addr_port(v)
    } else {
        None
    }
}

/// The port of one `Listen=` value of a systemd socket unit: `[::]:2222 (Stream)`, `0.0.0.0:22 (Stream)`,
/// `2222 (Stream)`
fn socket_port(line: &str) -> Option<u16> {
    let a = line.split_whitespace().next()?;
    a.parse()
        .ok()
        .filter(|p: &u16| *p > 0)
        .or_else(|| addr_port(a))
}

/// SSH ports: never closed by Kanki, whatever asked for them. What sshd really uses (`sshd -T`: every
/// Include and Match of its config), the config files when sshd cannot be asked, the socket unit of a socket
/// activated sshd (Ubuntu 22.10 and later: the port is the one of ssh.socket, sshd itself does not listen)
/// and the ports sshd listens on now (a `-p` on its command line, a config changed but not reloaded)
fn ssh_ports() -> BTreeSet<u16> {
    let mut c = ssh_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = c.as_ref() {
        if at.elapsed().as_secs() < SSH_CACHE_SECS {
            return v.clone();
        }
    }
    let v = ssh_ports_now();
    *c = Some((Instant::now(), v.clone()));
    v
}

/// `ssh_ports` asks sshd and systemd: at most this often (`sync` runs every few seconds)
const SSH_CACHE_SECS: u64 = 30;

fn ssh_cache() -> &'static Mutex<Option<(Instant, BTreeSet<u16>)>> {
    static C: OnceLock<Mutex<Option<(Instant, BTreeSet<u16>)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}

/// the next `ssh_ports` asks again (right before ufw is turned on)
fn forget_ssh_ports() {
    *ssh_cache().lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn ssh_ports_now() -> BTreeSet<u16> {
    let mut v: BTreeSet<u16> = [22].into_iter().collect();
    for f in ["/etc/ssh/sshd_config"]
        .into_iter()
        .map(String::from)
        .chain(
            std::fs::read_dir("/etc/ssh/sshd_config.d")
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path().to_string_lossy().to_string()),
        )
    {
        match std::fs::read_to_string(&f) {
            Ok(t) => v.extend(t.lines().filter_map(sshd_port)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("firewall: {} cannot be read: {}", f, e),
        }
    }
    if crate::sys::have("sshd") {
        let (ok, out) = crate::sys::run("sshd", &["-T"], 15);
        if ok {
            v.extend(out.lines().filter_map(sshd_port));
        } else {
            // (a socket activated sshd nobody has used since the start says no: the other ways below find its port) The
            // same answer is logged once, not every minute
            static SAID: Mutex<String> = Mutex::new(String::new());
            let why = crate::sys::last_line(&out);
            let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
            if *said != why {
                eprintln!("firewall: sshd -T failed: {}", why);
                *said = why;
            }
        }
    }
    if crate::sys::have("systemctl") {
        let (ok, out) = crate::sys::run(
            "systemctl",
            &[
                "show",
                "--property=Listen",
                "--value",
                "ssh.socket",
                "sshd.socket",
            ],
            15,
        );
        if ok {
            v.extend(out.lines().filter_map(socket_port));
        } else {
            eprintln!(
                "firewall: the SSH socket units cannot be read: {}",
                crate::sys::last_line(&out)
            );
        }
    }
    for (port, udp, prog, unit) in crate::certbot::public_listeners() {
        if !udp
            && (prog == "sshd"
                || matches!(
                    unit.as_str(),
                    "ssh.service" | "sshd.service" | "ssh.socket" | "sshd.socket"
                ))
        {
            v.insert(port);
        }
    }
    v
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
    format!("{}.bak", STATE)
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
    match read_state(STATE) {
        Ok(s) => Some(s.unwrap_or_default()),
        Err(()) => match read_state(&backup()) {
            Ok(Some(s)) => {
                eprintln!("firewall: {} is broken, using the last good copy", STATE);
                Some(s)
            }
            _ => {
                eprintln!("firewall: {} is broken and has no good copy; no port is closed until the owners are known again", STATE);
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

fn state_dir() {
    if let Err(e) = std::fs::create_dir_all("/var/lib/kanki") {
        eprintln!("firewall: /var/lib/kanki cannot be made: {}", e);
    }
}

fn save(s: &State) {
    state_dir();
    let text = match serde_json::to_string(s) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("firewall: the state cannot be written out: {}", e);
            return;
        }
    };
    // the backup is only refreshed from a state that was written whole
    if write_atomic(STATE, &text) {
        write_atomic(&backup(), &text);
    }
}

/// An exclusive lock on the state for every Kanki process on this server, held while the guard lives
/// (load, change, save must not interleave between the panel, node and the tunnel agent).
/// The lock of the state file while held; None = it could not be taken (logged)
fn file_lock() -> Option<crate::util::ExLock> {
    state_dir();
    // Blocking: the other holder only runs a few ufw commands. A lock that cannot be taken is logged and the change
    // goes on (the firewall must still be kept)
    match crate::util::ExLock::take(&format!("{}.lock", STATE)) {
        Ok(l) => Some(l),
        Err(e) => {
            eprintln!("firewall: the state lock failed: {}", e);
            None
        }
    }
}

fn ufw_here() -> bool {
    crate::sys::have("ufw")
}

fn ufw_active() -> bool {
    is_active(&ufw_status())
}

/// `ufw status` says it is on
fn is_active(status: &str) -> bool {
    status.lines().any(|l| l.trim() == "Status: active")
}

/// The rules to close when `owner` goes from `old` to `want`: the ones nobody else needs any more.
fn to_close(
    st: &State,
    owner: &str,
    old: &BTreeSet<String>,
    want: &BTreeSet<String>,
) -> Vec<String> {
    old.iter()
        .filter(|r| !want.contains(*r))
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
    let _file = file_lock();
    let loaded = load_checked();
    let known = loaded.is_some();
    let mut st = loaded.unwrap_or_default();
    let old = st.owners.get(owner).cloned().unwrap_or_default();
    let recheck = seen
        .get(owner)
        .map(|t| t.elapsed().as_secs() >= RECHECK_SECS)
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
        seen.insert(owner.to_string(), Instant::now());
        return;
    }
    // a broken state forgot the other owners: open what is wanted, close nothing this time
    let close = if known {
        to_close(&st, owner, &old, &want)
    } else {
        vec![]
    };
    if ufw_active() {
        // only the rules ufw does not have yet (one status read, not one command per port)
        let present = status_rules(&ufw_status());
        for r in want.iter().filter(|r| !present.contains(*r)) {
            ufw_allow(r);
        }
        st.opened.extend(want.iter().cloned());
    }
    for r in &close {
        let single = r.split('/').next().and_then(|p| p.parse::<u16>().ok());
        if let Some(p) = single {
            if crate::certbot::foreign_listener(p, r.ends_with("/udp")) {
                eprintln!("firewall: {} stays open (another program listens there)", r);
                continue;
            }
        }
        if ufw_delete(r) {
            eprintln!("firewall: closed {} (no longer used by {})", r, owner);
        } else {
            eprintln!(
                "firewall: {} could not be closed; it is left as it is (reported as unused)",
                r
            );
            st.gave_up.insert(r.clone(), unix_now());
        }
        st.opened.remove(r);
    }
    if want.is_empty() {
        st.owners.remove(owner);
    } else {
        st.owners.insert(owner.to_string(), want);
    }
    save(&st);
    seen.insert(owner.to_string(), Instant::now());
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

/// Does anything use the open rule `r`: a rule of `need` inside it, or a program that listens there (`live`)
fn used(r: &str, need: &[(u16, u16, bool)], live: &HashSet<(u16, bool)>) -> bool {
    let Some((a, b, udp)) = span(r) else {
        return true;
    };
    need.iter().any(|n| n.2 == udp && n.0 <= b && a <= n.1)
        || live.iter().any(|(p, u)| *u == udp && (a..=b).contains(p))
}

/// The open rules nothing uses, from `ufw status`: no owner, no core, no program and not SSH
fn unused_of(status: &str, st: &State) -> Vec<String> {
    let ssh = ssh_ports();
    let mut need: Vec<(u16, u16, bool)> = needed(st).iter().filter_map(|r| span(r)).collect();
    need.extend(ssh.iter().map(|p| (*p, *p, false)));
    // a user's UDP flow through Xray or Hysteria2 must not keep a left-over rule open
    let live = crate::certbot::public_listeners()
        .into_iter()
        .filter(|(p, udp, prog, unit)| {
            !(*udp && OUTGOING.contains(p) && (prog == "kernel" || ours(prog, unit)))
        })
        .map(|(p, udp, _, _)| (p, udp))
        .collect();
    status_rules(status)
        .into_iter()
        .filter(|r| !used(r, &need, &live))
        .collect()
}

/// Which of the unused rules are closed by themselves now: the ones Kanki opened or left behind, and every one while the
/// guard is on ("only what is needed stays open"), after they were unused for `IDLE_SECS`. `idle` is brought up to date
fn due(st: &mut State, unused: &[String], t: i64) -> Vec<String> {
    st.idle.retain(|r, _| unused.contains(r));
    for r in unused {
        st.idle.entry(r.clone()).or_insert(t);
    }
    unused
        .iter()
        .filter(|r| st.guard.on || st.opened.contains(*r) || kanki_range(r))
        .filter(|r| st.idle.get(*r).is_some_and(|at| t - at >= IDLE_SECS))
        .filter(|r| st.gave_up.get(*r).is_none_or(|at| t - at >= GIVE_UP_SECS))
        .cloned()
        .collect()
}

/// ports that a kernel module or iptables uses without a listening socket (WireGuard / AmneziaWG
/// interfaces, NAT redirects, Docker): never offered for closing
fn hidden_users() -> BTreeSet<String> {
    let mut v = BTreeSet::new();
    for tool in ["wg", "awg"] {
        if !crate::sys::have(tool) {
            continue;
        }
        let (ok, out) = crate::sys::run(tool, &["show", "all", "listen-port"], 15);
        if !ok {
            eprintln!(
                "firewall: {} show failed: {}",
                tool,
                crate::sys::last_line(&out)
            );
            continue;
        }
        for p in out
            .lines()
            .filter_map(|l| l.split_whitespace().last()?.parse::<u16>().ok())
        {
            v.insert(rule(p, true));
        }
    }
    let mut nat = String::new();
    for tool in ["iptables", "ip6tables"] {
        if !crate::sys::have(tool) {
            continue;
        }
        // -w: wait for the xtables lock instead of failing (and missing every redirect) while ufw holds it
        let (ok, out) = crate::sys::run(tool, &["-w", "5", "-t", "nat", "-S"], 15);
        if ok {
            nat.push_str(&out);
            nat.push('\n');
        } else {
            eprintln!(
                "firewall: {} -t nat -S failed: {}",
                tool,
                crate::sys::last_line(&out)
            );
        }
    }
    for l in nat.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        let proto = f
            .windows(2)
            .find(|w| w[0] == "-p")
            .map(|w| w[1])
            .unwrap_or("");
        for w in f
            .windows(2)
            .filter(|w| w[0] == "--dport" || w[0] == "--to-ports")
        {
            if let Ok(p) = w[1].parse::<u16>() {
                for pr in ["tcp", "udp"] {
                    if proto.is_empty() || proto == pr {
                        v.insert(format!("{}/{}", p, pr));
                    }
                }
            }
        }
    }
    v
}

// ------------------------------------------------------------------ the guard

/// programs of Kanki (and the services it installs) whose listening ports the guard keeps open
const OURS: &[&str] = &["kanki-panel", "caddy", "hysteria", "xray", "sshd"];

/// whether a public listener belongs to Kanki (or SSH)
fn ours(prog: &str, unit: &str) -> bool {
    OURS.contains(&prog)
        || unit.starts_with("kanki")
        || matches!(
            unit,
            "caddy.service" | "hysteria-server.service" | "ssh.service" | "sshd.service"
        )
        || unit.starts_with("xray")
}

/// What a listening program or unit is for, in the words the owners use: one port has one reason, not three names
fn reason(prog: &str, unit: &str) -> String {
    let u = unit
        .trim_end_matches(".service")
        .trim_end_matches(".socket");
    match if u.is_empty() { prog } else { u } {
        "hysteria" | "hysteria-server" => "hy2",
        "kanki-xray" | "xray" => "xray",
        "kanki-tunnel" | "kanki-tunnel-agent" => "tunnel",
        "kanki-tunnel-controller" => "controller",
        "caddy" => "web",
        "ssh" | "sshd" => "ssh",
        x if x.starts_with("xray") => "xray",
        x => x,
    }
    .to_string()
}

/// the `ListenPort` of a WireGuard / AmneziaWG config
fn conf_port(path: &str) -> Option<u16> {
    conf_listen_port(&std::fs::read_to_string(path).ok()?)
}

/// `ListenPort = 51820  # moved` -> 51820
fn conf_listen_port(text: &str) -> Option<u16> {
    text.lines().find_map(|l| {
        let (k, v) = l.split('#').next()?.split_once('=')?;
        (k.trim() == "ListenPort")
            .then(|| v.trim().parse().ok())
            .flatten()
    })
}

/// Every port Kanki needs open here, whatever ufw says now: SSH, the cores' configs, the web ports in
/// kanki.env, what Kanki's programs listen on from outside, NAT redirects and every owner's rules.
fn needed(st: &State) -> BTreeSet<String> {
    labeled(st).into_keys().collect()
}

/// `needed`, each rule with what it is for (the panel's firewall table, 3.62.0): "ssh", "wg", "awg", "hy2",
/// "panel", "node", an owner ("tunnels", "dns", "xray" …) or the program that listens there
fn labeled(st: &State) -> BTreeMap<String, BTreeSet<String>> {
    let mut v: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut add = |r: String, what: &str| {
        v.entry(r).or_default().insert(what.to_string());
    };
    for p in ssh_ports() {
        add(rule(p, false), "ssh");
    }
    // 3.68: a core switched off in the panel (or not allowed by the server's role, e.g. role=panel) keeps its
    // config file but needs no port. Counting it made the guard open 51820/udp and the unused-rule cleanup close
    // it again on every tick ("firewall: closed unused 51820/udp" every ~64 s).
    let off = crate::cores::switched_off();
    for (f, what) in [
        ("/etc/wireguard/wg0.conf", "wg"),
        ("/etc/amnezia/amneziawg/awg0.conf", "awg"),
    ] {
        if off.contains(what) {
            continue;
        }
        if let Some(p) = conf_port(f) {
            add(rule(p, true), what);
        }
    }
    let env = crate::util::load_env("/etc/kanki/kanki.env");
    for (k, udp, what) in [
        ("HY2_PORT", true, "hy2"),
        ("HTTPS_PORT", false, "panel"),
        ("NODE_PUBLIC_PORT", false, "node"),
    ] {
        if off.contains(what) {
            continue;
        }
        if let Some(p) = env
            .get(k)
            .and_then(|p| p.trim().parse::<u16>().ok())
            .filter(|p| *p > 0)
        {
            add(rule(p, udp), what);
        }
    }
    for (port, udp, prog, unit) in crate::certbot::public_listeners() {
        // UDP in the range of outgoing sockets is a user's flow, not a service, also when its socket was closed before its
        // program could be read (it looks like the kernel's then): real services there are named by a config, the
        // kernel's own list (`hidden_users`) or an owner
        if (udp && OUTGOING.contains(&port)) || !(ours(&prog, &unit) || (udp && prog == "kernel")) {
            continue;
        }
        add(rule(port, udp), &reason(&prog, &unit));
    }
    for r in hidden_users() {
        add(r, "nat");
    }
    // 4.0: the ports kanki-tunnel's agent on this machine needs (its own `want` list)
    for r in tunnel_wants() {
        add(r, "tunnel");
    }
    for (o, rs) in &st.owners {
        for r in rs {
            add(r.clone(), o);
        }
    }
    v.retain(|r, _| valid_rule(r));
    // "a NAT rule" and "the kernel" say nothing next to the real reason; the web server is the panel's or the node's
    for w in v.values_mut() {
        for (vague, clear) in [
            ("nat", &[][..]),
            ("kernel", &[][..]),
            (
                "web",
                &["panel", "node", "cdn", "subdomain", "subsrv", "acme"][..],
            ),
        ] {
            let better = if clear.is_empty() {
                w.len() > 1
            } else {
                clear.iter().any(|c| w.contains(*c))
            };
            if better {
                w.remove(vague);
            }
        }
    }
    v
}

/// kanki-tunnel's firewall state on this machine (read only): `{"want": ["443/tcp", …], "opened": […]}`
const TUNNEL_STATE: &str = "/var/lib/kanki-tunnel/fw.json";

/// The rules kanki-tunnel's agent here wants open (none when it is not installed)
fn tunnel_wants() -> BTreeSet<String> {
    let text = match std::fs::read_to_string(TUNNEL_STATE) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return BTreeSet::new(),
        Err(e) => {
            eprintln!("firewall: {}: {}", TUNNEL_STATE, e);
            return BTreeSet::new();
        }
    };
    tunnel_wants_of(&text)
}

fn tunnel_wants_of(text: &str) -> BTreeSet<String> {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(v) => v["want"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str())
            .filter(|r| valid_rule(r))
            .map(String::from)
            .collect(),
        Err(e) => {
            eprintln!("firewall: {} is damaged: {}", TUNNEL_STATE, e);
            BTreeSet::new()
        }
    }
}

/// the rules ufw has, on or off ("ufw show added" lists them either way)
fn added_rules() -> BTreeSet<String> {
    let (ok, out) = ufw(&["show", "added"]);
    if !ok {
        eprintln!(
            "firewall: ufw show added failed: {}",
            crate::sys::last_line(&out)
        );
        return BTreeSet::new();
    }
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("ufw allow "))
        .map(|r| r.trim().to_string())
        .filter(|r| valid_rule(r))
        .collect()
}

fn install_ufw() -> bool {
    crate::sys::apt_ensure("firewall", "ufw", ufw_here)
}

/// Turn ufw on with only `want` (and SSH) open. SSH must be in ufw before it is turned on. Returns whether
/// Kanki turned ufw on, the default policies from before, and the rules it added; a failure half way is undone. Blocking.
fn enable(want: &BTreeSet<String>) -> Result<(bool, Policies, Vec<String>), String> {
    if !install_ufw() {
        return Err("ufw is not installed and could not be installed".into());
    }
    // what a roll back restores: without it the guard is not turned on
    let prior = read_policies()?;
    let was = ufw_active();
    let have = added_rules();
    let mut added = vec![];
    for r in want.iter().filter(|r| !have.contains(*r)) {
        if ufw_allow(r) {
            added.push(r.clone());
        }
    }
    let have = added_rules();
    let ssh: Vec<String> = ssh_ports().into_iter().map(|p| rule(p, false)).collect();
    if let Some(r) = ssh.iter().find(|r| !have.contains(*r)) {
        return Err(format!(
            "SSH ({}) could not be allowed in ufw: not turned on",
            r
        ));
    }
    let turn_on = || -> Result<(), String> {
        // forwarding stays open: VPN users and tunnels pass through this server as before
        for (policy, dir) in [
            ("allow", "outgoing"),
            ("allow", "routed"),
            ("deny", "incoming"),
        ] {
            let (ok, out) = ufw(&["default", policy, dir]);
            if !ok {
                return Err(format!(
                    "\"ufw default {} {}\" failed: {}",
                    policy,
                    dir,
                    crate::sys::last_line(&out)
                ));
            }
        }
        if !was {
            let (ok, out) = ufw(&["--force", "enable"]);
            if !ok {
                return Err(format!(
                    "ufw could not be turned on: {}",
                    crate::sys::last_line(&out)
                ));
            }
            // ufw keeps its rules in its own chains; ours (VPN NAT and forwarding) stay as they were
            crate::sys::logged("firewall", "ufw", &["reload"], UFW_SECS);
        }
        if !ufw_active() {
            return Err("ufw did not turn on".into());
        }
        Ok(())
    };
    if let Err(e) = turn_on() {
        // a policy already changed (or ufw half on) must not stay: the server is left as it was
        return Err(match undo(!was, Some(&prior)) {
            Ok(()) => e,
            Err(u) => format!("{}; undoing it failed too: {}", e, u),
        });
    }
    Ok((!was, prior, added))
}

/// One round of the guard (every report of the agent, and the panel's own loop): `want` is what the
/// panel asks (None = a panel that knows nothing of it), `confirm` that the panel saw this server still
/// working. Returns the guard's state. Blocking.
pub fn guard_tick(want: Option<bool>, confirm: bool) -> Guard {
    // installing ufw can take minutes: not while holding what the other Kanki programs here wait on. 3.85: only
    // when the guard is really about to be turned on (not after a failure or a roll back the panel did not
    // ask anew for: apt ran on every report then)
    if want == Some(true) && !ufw_here() {
        let about_to = {
            let _file = file_lock();
            load_checked().is_some_and(|s| !s.guard.on && s.guard.note.is_empty())
        };
        if about_to {
            install_ufw();
        }
    }
    let mut seen = lock().lock().unwrap_or_else(|e| e.into_inner());
    let _file = file_lock();
    let Some(mut st) = load_checked() else {
        return Guard {
            note: "the firewall state is broken".into(),
            ..Default::default()
        };
    };
    let now = crate::util::now();
    let before = st.guard.clone();
    let prior_before = st.prior.clone();
    let mut opened = false;
    match want {
        Some(true) if !st.guard.on => {
            // asked again after it was rolled back or turned off by hand: only when the panel asks anew
            if st.guard.note.is_empty() {
                forget_ssh_ports();
                let need = needed(&st);
                match enable(&need) {
                    Ok((by, prior, added)) => {
                        st.opened.extend(added);
                        st.guard = Guard {
                            on: true,
                            by_kanki: by,
                            since: now,
                            confirmed: false,
                            note: String::new(),
                        };
                        st.prior = Some(prior);
                        // every owner's rules are in ufw now: no early return in `sync` keeps one out
                        seen.clear();
                        eprintln!("firewall: on, {} rule(s) open, the rest closed; waiting for the panel to confirm", need.len());
                    }
                    Err(e) => {
                        eprintln!("firewall: {}", e);
                        st.guard.note = e;
                    }
                }
            }
        }
        // on, and asked for still or not asked at all: the agent ticks with `None` while it cannot reach the
        // panel, so the deadline below runs on this server's own clock whether the panel answers or not
        Some(true) | None if st.guard.on => {
            if !ufw_active() {
                // turned off by hand on the server: not turned on again behind the admin's back; the default
                // policies are put back as they were before the guard (ufw keeps them for its next start)
                if let Err(e) = undo(false, st.prior.as_ref()) {
                    eprintln!("firewall: ufw was turned off by hand; its default policies could not be put back: {}", e);
                }
                st.guard = Guard {
                    note: "ufw was turned off on the server".into(),
                    ..Default::default()
                };
                st.prior = None;
            } else if !st.guard.confirmed && confirm {
                st.guard.confirmed = true;
                eprintln!("firewall: confirmed by the panel");
            } else if !st.guard.confirmed && now - st.guard.since > GUARD_CONFIRM_SECS {
                match undo(st.guard.by_kanki, st.prior.as_ref()) {
                    Ok(()) => {
                        eprintln!(
                            "firewall: the panel did not confirm within {} s: rolled back",
                            GUARD_CONFIRM_SECS
                        );
                        st.guard = Guard { note: "rolled back: the panel did not see this server working with the firewall on".into(), ..Default::default() };
                        st.prior = None;
                    }
                    // still on and unconfirmed: the next round tries again
                    Err(e) => eprintln!(
                        "firewall: the roll back failed, tried again on the next round: {}",
                        e
                    ),
                }
            } else if want == Some(true) {
                // something new listens or was added since: open it too
                let have = added_rules();
                for r in needed(&st).into_iter().filter(|r| !have.contains(r)) {
                    if ufw_allow(&r) {
                        // Kanki's own from now on: closed by itself when what needed it is gone
                        st.opened.insert(r);
                        opened = true;
                    }
                }
            }
        }
        Some(true) | None => {}
        Some(false) => {
            if st.guard.on {
                match undo(st.guard.by_kanki, st.prior.as_ref()) {
                    Ok(()) => {
                        eprintln!("firewall: off (as before the guard)");
                        st.guard = Guard::default();
                        st.prior = None;
                    }
                    // stays on: the panel asks again on its next answer
                    Err(e) => eprintln!("firewall: the guard could not be turned off, tried again on the next round: {}", e),
                }
            } else {
                st.guard = Guard::default();
            }
        }
    }
    if opened || st.guard != before || st.prior != prior_before {
        save(&st);
        *report_cache().lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    st.guard
}

/// The panel asked for the guard anew (a press of the switch): a note of an earlier failure is forgotten
pub fn guard_reset_note() {
    let _file = file_lock();
    if let Some(mut st) = load_checked() {
        if !st.guard.note.is_empty() {
            st.guard.note.clear();
            save(&st);
        }
    }
}

fn report_cache() -> &'static Mutex<Option<(Instant, serde_json::Value)>> {
    static C: OnceLock<Mutex<Option<(Instant, serde_json::Value)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}

/// What the agent reports: the ports of each owner, and the ports open in ufw that nothing uses (an
/// earlier version opened them for something deleted since, or they were opened by hand). Worked out at
/// most once a minute. Blocking.
pub fn report() -> serde_json::Value {
    let c = report_cache();
    if let Some((at, v)) = c.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed().as_secs() < 60 {
            return v.clone();
        }
    }
    let status = if ufw_here() {
        ufw_status()
    } else {
        String::new()
    };
    let active = is_active(&status);
    let (mut unused, manual) = if active {
        (unused_of(&status, &load()), manual_rules(&status))
    } else {
        (vec![], vec![])
    };
    // 3.58.1: what Kanki opened and nothing uses any more is closed by itself (a removed tunnel, a moved port, an older
    // version); with the guard on, every unused rule is. The rest is only reported
    let old = {
        let _file = file_lock();
        match load_checked() {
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
    let ports: Vec<(String, Vec<String>)> = labeled(&st)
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
    let _file = file_lock();
    let Some(mut st) = load_checked() else { return };
    // checked again now: something may have started to use one since the list was made
    let still = unused_of(&ufw_status(), &st);
    let mut closed = vec![];
    let mut stuck = vec![];
    for r in rules.iter().filter(|r| valid_rule(r) && still.contains(r)) {
        if ufw_delete(r) {
            eprintln!("firewall: closed unused {}", r);
            closed.push(r.clone());
        } else {
            eprintln!(
                "firewall: unused {} could not be closed; not retried for a day",
                r
            );
            stuck.push(r.clone());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guard_keeps_kanki_tunnels_ports_and_only_real_rules() {
        let w = tunnel_wants_of(
            r#"{"want":["443/tcp","51820/udp","22/tcp; rm -rf /","0/tcp","x/udp"],"opened":[]}"#,
        );
        assert_eq!(w.into_iter().collect::<Vec<_>>(), ["443/tcp", "51820/udp"]);
        assert!(tunnel_wants_of("not json").is_empty());
        assert!(tunnel_wants_of(r#"{"opened":["443/tcp"]}"#).is_empty());
    }

    #[test]
    fn every_open_rule_says_what_it_is_for() {
        let mut st = State::default();
        st.owners.insert(
            "tunnels".into(),
            ["20000:20002/udp".to_string(), "22/tcp".to_string()]
                .into_iter()
                .collect(),
        );
        st.owners.insert(
            "dns".into(),
            ["53/udp".to_string(), "bad rule".to_string()]
                .into_iter()
                .collect(),
        );
        let l = labeled(&st);
        assert!(
            l["22/tcp"].contains("ssh") && l["22/tcp"].contains("tunnels"),
            "{:?}",
            l
        );
        assert!(l["20000:20002/udp"].contains("tunnels"));
        assert!(l["53/udp"].contains("dns"));
        assert!(!l.contains_key("bad rule"));
        // the guard opens exactly what the table shows
        assert_eq!(needed(&st), l.keys().cloned().collect::<BTreeSet<_>>());
    }

    #[test]
    fn numbered_rules_are_found_highest_first() {
        let st = "Status: active\n\n     To                         Action      From\n     --                         ------      ----\n[ 1] 22/tcp                     ALLOW IN    Anywhere\n[ 2] 51820/udp                  ALLOW IN    Anywhere                   # wg\n[ 3] 51821/udp                  ALLOW IN    Anywhere\n[12] 51820/udp (v6)             ALLOW IN    Anywhere (v6)\n";
        assert_eq!(numbered(st, "51820/udp"), vec![12, 2]);
        assert_eq!(numbered(st, "51821/udp"), vec![3]);
        assert!(numbered(st, "5182/udp").is_empty());
        // an old state without gave_up still reads
        let old: State = serde_json::from_str(r#"{"owners":{},"opened":["51820/udp"]}"#).unwrap();
        assert!(old.gave_up.is_empty() && old.opened.contains("51820/udp"));
    }

    #[test]
    fn only_plain_rules_reach_ufw() {
        for r in ["443/tcp", "53/udp", "4000:4010/udp"] {
            assert!(valid_rule(r), "{}", r);
        }
        for r in [
            "0/tcp",
            "443",
            "443/icmp",
            "4010:4000/udp",
            "1;rm -rf /",
            "443/tcp ",
            "80:80/tcp",
            "65536/tcp",
            "+80/tcp",
        ] {
            assert!(!valid_rule(r), "{}", r);
        }
        assert_eq!(rule(53, true), "53/udp");
    }

    #[test]
    fn a_port_another_owner_needs_stays_open() {
        let mut st = State::default();
        let set = |v: &[&str]| {
            v.iter()
                .map(|s| s.to_string())
                .collect::<BTreeSet<String>>()
        };
        st.owners
            .insert("dns".into(), set(&["53/udp", "443/tcp", "80/tcp"]));
        st.owners.insert("xray".into(), set(&["443/tcp"]));
        let old = st.owners["dns"].clone();
        let mut close = to_close(&st, "dns", &old, &BTreeSet::new());
        close.sort();
        assert_eq!(close, vec!["53/udp".to_string(), "80/tcp".to_string()]);
        // a smaller list closes only what was dropped
        assert_eq!(
            to_close(&st, "dns", &old, &set(&["53/udp", "443/tcp"])),
            vec!["80/tcp".to_string()]
        );
    }

    #[test]
    fn a_broken_state_is_not_read_as_empty() {
        let dir =
            std::env::temp_dir().join(format!("kanki-fw-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("fw.json");
        let f = f.to_str().unwrap();
        assert_eq!(read_state(f), Ok(None));
        assert!(write_atomic(f, r#"{"owners":{"dns":["53/udp"]}}"#));
        assert_eq!(read_state(f).unwrap().unwrap().owners["dns"].len(), 1);
        std::fs::write(f, "{\"owners\":{\"dns\":[").unwrap();
        assert_eq!(read_state(f), Err(()));
        std::fs::write(f, "").unwrap();
        assert_eq!(read_state(f), Err(()));
        // no temp file is left behind
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_kanki_ranges_are_closed_by_themselves() {
        for r in [
            "51828/udp",
            "4002/udp",
            "40533/udp",
            "24314/udp",
            "8447/udp",
            "30001/udp",
            // users' own UDP flows an older version opened as services
            "33427/udp",
            "38478/udp",
        ] {
            assert!(kanki_range(r), "{}", r);
        }
        for r in [
            "80/tcp", "8770/tcp", "8443/tcp", "22/tcp", "443/tcp", "5000/udp", "x/udp",
        ] {
            assert!(!kanki_range(r), "{}", r);
        }
    }

    /// Nothing stays open for ever: a port Kanki opened closes once nothing used it for a while; with the guard on every
    /// unused one does, and a port that is used again starts over
    #[test]
    fn unused_ports_are_closed_after_a_while() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        let mut st = State::default();
        st.opened.insert("8443/tcp".into());
        let unused = v(&["8443/tcp", "33427/udp", "8080/tcp"]);
        assert!(due(&mut st, &unused, 1000).is_empty(), "closed at once");
        assert!(due(&mut st, &unused, 1000 + IDLE_SECS - 1).is_empty());
        // the admin's own rule (8080) is only reported while the guard is off
        assert_eq!(
            due(&mut st, &unused, 1000 + IDLE_SECS),
            v(&["8443/tcp", "33427/udp"])
        );
        st.guard.on = true;
        assert_eq!(due(&mut st, &unused, 1000 + IDLE_SECS), unused);
        // used in between: the wait starts again
        assert!(due(&mut st, &v(&["8080/tcp"]), 2000).len() == 1);
        assert_eq!(due(&mut st, &unused, 2100), v(&["8080/tcp"]));
        // one ufw would not close is left alone for a day
        st.gave_up.insert("8080/tcp".into(), 2100);
        assert!(!due(&mut st, &unused, 2200).contains(&"8080/tcp".to_string()));
    }

    #[test]
    fn a_rule_is_used_by_an_owner_or_a_program_inside_it() {
        let live: HashSet<(u16, bool)> = [(4005, true), (443, false)].into();
        let need = [(20000, 20010, false)];
        assert!(used("4000:4010/udp", &need, &live) && !used("4000:4010/tcp", &need, &live));
        assert!(used("443/tcp", &need, &live) && !used("443/udp", &need, &live));
        assert!(used("20005/tcp", &need, &live) && !used("20011/tcp", &need, &live));
    }

    #[test]
    fn a_port_has_one_reason() {
        for (prog, unit, want) in [
            ("hysteria", "hysteria-server.service", "hy2"),
            ("xray", "kanki-xray.service", "xray"),
            ("kanki-tunnel", "kanki-tunnel-agent.service", "tunnel"),
            ("sshd", "ssh.socket", "ssh"),
            ("caddy", "", "web"),
            ("nginx", "nginx.service", "nginx"),
        ] {
            assert_eq!(reason(prog, unit), want);
        }
    }

    #[test]
    fn sshd_ports_are_read_as_sshd_reads_them() {
        for (l, want) in [
            ("Port 2222", Some(2222)),
            ("port=2200", Some(2200)),
            ("  PORT\t 2201   # moved", Some(2201)),
            ("Port = 2202", Some(2202)),
            ("#Port 22", None),
            ("Port 0", None),
            ("Port 70000", None),
            ("PortForwarding yes", None),
            ("ListenAddress 1.2.3.4:2203", Some(2203)),
            ("listenaddress [::]:2204", Some(2204)),
            ("ListenAddress 0.0.0.0", None),
            ("ListenAddress fe80::1", None),
            ("ListenAddress ::", None),
            ("port 2205", Some(2205)),
        ] {
            assert_eq!(sshd_port(l), want, "{:?}", l);
        }
        // a socket activated sshd (ssh.socket): `systemctl show --property=Listen --value`
        for (l, want) in [
            ("[::]:2222 (Stream)", Some(2222)),
            ("0.0.0.0:22 (Stream)", Some(22)),
            ("2223 (Stream)", Some(2223)),
            ("", None),
            ("/run/x.sock (Stream)", None),
        ] {
            assert_eq!(socket_port(l), want, "{:?}", l);
        }
        assert_eq!(
            conf_listen_port("[Interface]\nListenPort = 51820 # moved\n"),
            Some(51820)
        );
        assert_eq!(
            conf_listen_port("# ListenPort = 1\nListenPort=51821\n"),
            Some(51821)
        );
        assert!(
            is_active("Status: active\n") && !is_active("Status: inactive\n") && !is_active("")
        );
    }

    #[test]
    fn a_rule_from_one_source_is_not_deleted_as_the_open_one() {
        let st = "[ 1] 51820/udp                  ALLOW IN    1.2.3.4\n[ 2] 51820/udp                  ALLOW IN    Anywhere\n[ 3] 51820/udp                  DENY IN     Anywhere\n";
        assert_eq!(numbered(st, "51820/udp"), vec![2]);
        // a TCP rule in a core's numbers was not opened by Kanki
        assert!(!kanki_range("51820/tcp") && kanki_range("51820/udp"));
    }

    #[test]
    fn ssh_is_never_closed() {
        let ssh: BTreeSet<u16> = [22, 2222].into_iter().collect();
        assert!(protected("22/tcp", &ssh) && protected("2222/tcp", &ssh));
        assert!(
            !protected("22/udp", &ssh)
                && !protected("443/tcp", &ssh)
                && !protected("2000:3000/tcp", &ssh)
        );
    }

    #[test]
    fn the_policies_before_the_guard_are_read_for_the_roll_back() {
        let f = "# comment\nIPV6=yes\nDEFAULT_INPUT_POLICY=\"ACCEPT\"\nDEFAULT_OUTPUT_POLICY=\"ACCEPT\"\nDEFAULT_FORWARD_POLICY=\"DROP\"\nDEFAULT_APPLICATION_POLICY=\"SKIP\"\n";
        let p = policies_of(f).unwrap();
        assert_eq!(
            (p.incoming.as_str(), p.outgoing.as_str(), p.routed.as_str()),
            ("allow", "allow", "deny")
        );
        // the last line wins (as the shell that reads the file does), REJECT is kept
        assert_eq!(
            policies_of(&format!("{}DEFAULT_INPUT_POLICY=REJECT\n", f))
                .unwrap()
                .incoming,
            "reject"
        );
        // not known: the guard is not turned on (it could not be undone)
        assert!(policies_of("DEFAULT_INPUT_POLICY=\"DROP\"\n").is_err());
        assert!(policies_of(&f.replace("\"DROP\"", "\"QUEUE\"")).is_err());
        // an old fw.json without them still reads
        let old: State = serde_json::from_str(r#"{"guard":{"on":true,"by_kanki":true}}"#).unwrap();
        assert!(old.prior.is_none() && old.guard.on);
    }

    #[test]
    fn rules_read_from_ufw_status() {
        let st = "Status: active\n\nTo                         Action      From\n--                         ------      ----\n22/tcp                     ALLOW       Anywhere\n443/tcp                    ALLOW       Anywhere\n8443/tcp                   ALLOW       1.2.3.4\n4000:4010/udp              ALLOW       Anywhere\n53                         ALLOW       Anywhere\n2053/tcp                   DENY        Anywhere\n443/tcp (v6)               ALLOW       Anywhere (v6)\n9000/udp (v6)              ALLOW       Anywhere (v6)\n";
        let all: Vec<String> = status_rules(st).into_iter().collect();
        assert_eq!(all, vec!["22/tcp", "4000:4010/udp", "443/tcp", "9000/udp"]);
        // what the panel does not manage is shown, not hidden
        assert_eq!(
            manual_rules(st),
            [
                "8443/tcp ALLOW 1.2.3.4",
                "53 ALLOW Anywhere",
                "2053/tcp DENY Anywhere"
            ]
        );
    }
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
    crate::sys::remove(std::path::Path::new(STATE));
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
    assert!(ufw_active());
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
    assert!(!ufw_active(), "still on after the roll back");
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
    assert!(guard_tick(Some(true), false).on && ufw_active());
    // turned off in the panel: ufw off again, as it was before Kanki
    let g = guard_tick(Some(false), false);
    assert!(!g.on && !ufw_active());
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
    assert!(!g.on && ufw_active(), "{:?}", g);
    assert_eq!(
        read_policies().map(|p| p.incoming),
        Ok("allow".to_string()),
        "the admin's open ufw was left closed"
    );
    must("ufw", &["--force", "disable"]);
    println!("GUARD LIVE OK");
}
