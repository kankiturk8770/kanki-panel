//! KANKI-UP: the official udp2raw (wangyu-/udp2raw, release 20230206.0) between two servers.
//!
//! udp2raw takes UDP on one side and sends it to the other side inside raw packets that look like TCP
//! (FakeTCP), UDP or ICMP, encrypted and authenticated with a shared key. Nothing waits for a lost packet
//! (no retransmission): a line that drops or throttles UDP carries the game as it is.
//!
//! One udp2raw pair per forwarded UDP port: the entry (client, `-c`) listens on the users' UDP port and
//! sends to the exit's raw port `port + i`; the exit (server, `-s`) gives what arrives to the target
//! (`127.0.0.1:<port>` of the core, or the target address). Each one runs under its own systemd unit
//! `kanki-up-<tunnel>-<i>.service` with its options in a file only root reads (the key never shows in `ps`).
//!
//! The binary is the official one, carried inside kanki-panel (gzip) and checked against the SHA-256 of
//! the release file before it is written; nothing is downloaded on the servers.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// `udp2raw_amd64` of release 20230206.0 (git e5ecd33), gzip -9
static BIN_GZ: &[u8] = include_bytes!("../../../assets/bin/udp2raw_amd64.gz");
/// SHA-256 of that file as published on GitHub (udp2raw_binaries.tar.gz of 20230206.0)
pub const BIN_SHA256: &str = "c81c7699194188172f37f747cdeba9fb54214bc4b3ba2d85cfdfccd5f7f70c3c";
pub const BIN: &str = "/usr/local/lib/kanki/udp2raw";
pub const CONF_DIR: &str = "/etc/kanki/kup";
const UNIT_DIR: &str = "/etc/systemd/system";
const PREFIX: &str = "kanki-up-";
/// UDP ports one tunnel carries (one udp2raw pair each)
pub const MAX_PORTS: usize = 32;

pub const RAW_MODES: &[&str] = &["faketcp", "easy-faketcp", "udp", "icmp"];
pub const CIPHERS: &[&str] = &["aes128cbc", "aes128cfb", "xor", "none"];
pub const AUTHS: &[&str] = &["md5", "hmac_sha1", "crc32", "simple", "none"];

// ------------------------------------------------------------------ what the panel stores

/// The options of udp2raw that must be the same on both sides, plus the tuning ones. The defaults are
/// udp2raw's own, except `fix_gro` (on: servers with GRO merge packets and udp2raw drops them).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct KupCfg {
    /// --raw-mode: faketcp | easy-faketcp | udp | icmp
    pub raw_mode: String,
    /// -k: the shared key (made by the panel)
    pub key: String,
    /// --cipher-mode
    pub cipher: String,
    /// --auth-mode
    pub auth: String,
    /// --seq-mode (faketcp): 0 static … 3 an almost real seq/ack (default), 4 like 3 without window scale
    pub seq_mode: u8,
    /// --fix-gro
    pub fix_gro: bool,
    /// false = --disable-anti-replay
    pub anti_replay: bool,
    /// --hb-len: heartbeat length (0 = udp2raw's own)
    pub hb_len: u16,
    /// --mtu-warn
    pub mtu_warn: u16,
    /// --sock-buf in KB (10-10240)
    pub sock_buf: u16,
    /// --force-sock-buf
    pub force_sock_buf: bool,
    /// --lower-level auto: send at layer 2 (past the local firewall)
    pub lower_level: bool,
    /// (3.63) the exit's raw port of the small measuring pair (0 = none; ICMP mode never has one)
    pub probe_port: u16,
}

impl Default for KupCfg {
    fn default() -> Self {
        KupCfg {
            raw_mode: "faketcp".into(),
            key: String::new(),
            cipher: "aes128cbc".into(),
            auth: "md5".into(),
            seq_mode: 3,
            fix_gro: true,
            anti_replay: true,
            hb_len: 0,
            mtu_warn: 1375,
            sock_buf: 1024,
            force_sock_buf: false,
            lower_level: false,
            probe_port: 0,
        }
    }
}

impl KupCfg {
    /// Only values udp2raw knows reach its options file
    pub fn check(&self) -> Result<(), String> {
        if !RAW_MODES.contains(&self.raw_mode.as_str()) {
            return Err("the raw mode is faketcp, easy-faketcp, udp or icmp".into());
        }
        if !CIPHERS.contains(&self.cipher.as_str()) {
            return Err("the cipher is aes128cbc, aes128cfb, xor or none".into());
        }
        if !AUTHS.contains(&self.auth.as_str()) {
            return Err("the authentication is md5, hmac_sha1, crc32, simple or none".into());
        }
        if self.seq_mode > 4 {
            return Err("the seq mode is 0 to 4".into());
        }
        if self.hb_len > 1500 {
            return Err("the heartbeat length is 0 to 1500".into());
        }
        if !(576..=1500).contains(&self.mtu_warn) {
            return Err("the MTU warning is 576 to 1500".into());
        }
        if !(10..=10240).contains(&self.sock_buf) {
            return Err("the socket buffer is 10 to 10240 KB".into());
        }
        if !key_ok(&self.key) {
            return Err("the key is 16 to 64 letters and digits".into());
        }
        Ok(())
    }
    /// faketcp and easy-faketcp are TCP on the wire, udp is UDP, icmp has no port
    pub fn on_tcp(&self) -> bool {
        self.raw_mode.ends_with("faketcp")
    }
    pub fn on_udp(&self) -> bool {
        self.raw_mode == "udp"
    }
    /// easy-faketcp: a real TCP connection of the kernel (the exit's port is opened in the firewall)
    pub fn easy(&self) -> bool {
        self.raw_mode == "easy-faketcp"
    }
}

pub fn key_ok(k: &str) -> bool {
    (16..=64).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric())
}

// ------------------------------------------------------------------ what an agent gets

/// One udp2raw of a tunnel on this server
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct KupSpec {
    pub tid: String,
    pub name: String,
    /// "entry" (udp2raw -c) | "exit" (udp2raw -s)
    pub role: String,
    /// the place of this port in the tunnel (0 …)
    pub idx: u16,
    /// entry: the users' UDP port; exit: the raw port
    pub listen: u16,
    /// entry: the exit's address (IPv4 or a name, resolved here) and raw port; exit: the target and port
    pub host: String,
    pub port: u16,
    pub cfg: KupCfg,
    /// (3.63) the measuring pair: the entry listens on 127.0.0.1 (a port it picks), the exit hands to this
    /// agent's echo; nothing of the users passes through it
    pub probe: bool,
}

impl KupSpec {
    pub fn unit(&self) -> String {
        if self.probe {
            format!("{}{}-p", PREFIX, short(&self.tid))
        } else {
            format!("{}{}-{}", PREFIX, short(&self.tid), self.idx)
        }
    }
}

fn short(tid: &str) -> String {
    tid.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect::<String>()
        .to_lowercase()
}

fn host_ok(h: &str) -> bool {
    // a leading '-' would be read as an option by udp2raw
    !h.is_empty()
        && h.len() <= 253
        && !h.starts_with('-')
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// The options file (`--conf-file`): one option per line, values checked before (letters, digits, dots)
pub fn conf_text(s: &KupSpec, remote_ip: &str) -> String {
    let c = &s.cfg;
    let mut l: Vec<String> = vec![];
    l.push(if s.role == "exit" {
        "-s".into()
    } else {
        "-c".into()
    });
    // the measuring pair's entry is only for this machine
    l.push(format!(
        "-l {}:{}",
        if s.probe && s.role == "entry" {
            "127.0.0.1"
        } else {
            "0.0.0.0"
        },
        s.listen
    ));
    l.push(format!("-r {}:{}", remote_ip, s.port));
    l.push(format!("-k {}", c.key));
    l.push(format!("--raw-mode {}", c.raw_mode));
    l.push(format!("--cipher-mode {}", c.cipher));
    l.push(format!("--auth-mode {}", c.auth));
    // the rule that keeps the kernel from answering the raw packets (RST / port unreachable): added,
    // watched and taken away again by udp2raw itself. easy-faketcp uses a real TCP connection of the
    // kernel instead, so it must have no such rule (udp2raw's own warning).
    if !c.easy() {
        l.push("--keep-rule".into());
        l.push("--wait-lock".into());
    }
    if c.on_tcp() {
        l.push(format!("--seq-mode {}", c.seq_mode));
    }
    if c.fix_gro {
        l.push("--fix-gro".into());
    }
    if !c.anti_replay {
        l.push("--disable-anti-replay".into());
    }
    if c.hb_len > 0 {
        l.push(format!("--hb-len {}", c.hb_len));
    }
    l.push(format!("--mtu-warn {}", c.mtu_warn));
    l.push(format!("--sock-buf {}", c.sock_buf));
    if c.force_sock_buf {
        l.push("--force-sock-buf".into());
    }
    if c.lower_level {
        l.push("--lower-level auto".into());
    }
    l.push("--retry-on-error".into());
    l.push("--log-level 4".into());
    l.push("--disable-color".into());
    let mut t = String::from("# written by kanki-panel (KANKI-UP): changes are overwritten\n");
    for x in l {
        t.push_str(&x);
        t.push('\n');
    }
    t
}

fn conf_path(s: &KupSpec) -> String {
    format!("{}/{}.conf", CONF_DIR, s.unit())
}

fn unit_text(s: &KupSpec) -> String {
    format!(
        "# written by kanki-panel: changes are overwritten\n[Unit]\nDescription=KANKI-UP tunnel {} ({} {}{})\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nExecStart={} --conf-file {}\nRestart=always\nRestartSec=3\nLimitNOFILE=65536\nNoNewPrivileges=yes\nPrivateTmp=yes\nProtectHome=yes\n\n[Install]\nWantedBy=multi-user.target\n",
        s.name.replace(['\r', '\n'], " "),
        s.role,
        s.idx,
        if s.probe { ", measuring" } else { "" },
        BIN,
        conf_path(s)
    )
}

// ------------------------------------------------------------------ the binary

fn sha256_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{:02x}", x))
        .collect()
}

/// The official binary at `BIN`: written when missing or different, never anything else
fn ensure_bin() -> Result<(), String> {
    if std::fs::read(BIN)
        .map(|b| sha256_hex(&b) == BIN_SHA256)
        .unwrap_or(false)
    {
        return Ok(());
    }
    let mut bytes = vec![];
    flate2::read::GzDecoder::new(BIN_GZ)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("udp2raw: {}", e))?;
    if sha256_hex(&bytes) != BIN_SHA256 {
        return Err("udp2raw: the carried binary does not match the official release".into());
    }
    let dir = std::path::Path::new(BIN)
        .parent()
        .unwrap_or(std::path::Path::new("/usr/local/lib"));
    std::fs::create_dir_all(dir).map_err(|e| format!("udp2raw: {}", e))?;
    write_exec(BIN, &bytes).map_err(|e| format!("udp2raw: {}", e))
}

/// Writes an executable atomically: a temporary file made 0755 by its owner, flushed to disk, then renamed
/// over `path` (a crash leaves the old file or the new one, never half of one)
fn write_exec(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = format!("{}.new.{}", path, std::process::id());
    let r = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o755)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if r.is_err() {
        super::sys::remove(std::path::Path::new(&tmp));
    }
    r
}

// ------------------------------------------------------------------ running it

#[derive(Default)]
struct Shared {
    want: Vec<KupSpec>,
    stamp: Option<Instant>,
    errors: HashMap<String, String>,
    since: HashMap<String, u64>,
    /// tunnel id -> the 127.0.0.1 port its measuring pair listens on here (picked once)
    local: HashMap<String, u16>,
    /// (3.63.2) unit -> what its udp2raw said so far in its current run
    logs: HashMap<String, LogState>,
}

/// (3.63.2) What a udp2raw said so far in its current run (one systemd invocation), read a piece at a time
/// with a cursor into the journal. A tunnel with many users writes two lines for every flow ("new packet",
/// "conv cleared"), so the last few lines of the log tell nothing: the state line was long gone and a
/// connected tunnel showed as disconnected.
#[derive(Default, Clone, Debug)]
struct LogState {
    inv: String,
    cursor: String,
    /// entry: connected to the exit
    up: bool,
    /// exit: the entries ("ip:port") that finished the handshake and were not cleared since (at most
    /// `READY_MAX`: anyone can make a udp2raw server write lines, the list must not grow without end)
    ready: Vec<String>,
    /// the last error it wrote
    err: String,
}

/// most entries remembered as connected to one exit
const READY_MAX: usize = 256;

/// udp2raw's state lines (both roles) and its errors: all the status needs
const STATE_PAT: &str = "client_ready|client_idle|server_ready|conn cleared|FATAL|ERROR";

/// the "[ip:port]" right before `marker` in a server line ("[time][INFO][1.2.3.4:5]changed state to …")
fn peer_before(l: &str, marker: &str) -> Option<String> {
    let i = l.find(marker)?;
    let head = &l[..i];
    let j = head.rfind('[')?;
    let k = head[j + 1..].trim();
    (!k.is_empty()).then(|| k.to_string())
}

/// One log line of a udp2raw into what is known of it
fn feed(st: &mut LogState, role: &str, l: &str) {
    if role == "entry" {
        if l.contains("to client_ready") {
            st.up = true;
            st.err.clear();
        } else if l.contains("back to client_idle") {
            st.up = false;
        }
    } else if let Some(k) = peer_before(l, "]changed state to server_ready") {
        if !st.ready.contains(&k) {
            if st.ready.len() >= READY_MAX {
                st.ready.remove(0);
            }
            st.ready.push(k);
        }
        st.err.clear();
    } else if let Some(k) = peer_before(l, "]inactive conn cleared") {
        st.ready.retain(|x| *x != k);
    }
    if l.contains("[FATAL]") || l.contains("[ERROR]") {
        st.err = l.chars().take(300).collect();
    }
}

impl LogState {
    fn connected(&self, role: &str) -> bool {
        if role == "entry" {
            self.up
        } else {
            !self.ready.is_empty()
        }
    }
}

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shared::default()))
}

fn guard() -> std::sync::MutexGuard<'static, Shared> {
    shared().lock().unwrap_or_else(|e| e.into_inner())
}

fn busy() -> &'static AtomicBool {
    static B: AtomicBool = AtomicBool::new(false);
    &B
}

struct BusyGuard;
impl Drop for BusyGuard {
    fn drop(&mut self) {
        busy().store(false, Ordering::SeqCst);
    }
}

/// a command without a shell, given at most 20 s
fn run(prog: &str, args: &[&str]) -> (bool, String) {
    super::sys::run(prog, args, 20)
}

/// a command whose failure is only logged (the next round tries again)
fn must(what: &str, prog: &str, args: &[&str]) -> bool {
    super::sys::logged(what, prog, args, 20)
}

/// Writes `text` atomically, private (0600) unless `mode` says otherwise, when it differs from what is there
fn write_if_changed(path: &str, text: &str, mode: u32) -> Result<bool, String> {
    if std::fs::read_to_string(path)
        .map(|t| t == text)
        .unwrap_or(false)
    {
        return Ok(false);
    }
    crate::util::write_private(path, text).map_err(|e| format!("cannot write {}: {}", path, e))?;
    if mode != 0o600 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|e| format!("cannot set the mode of {}: {}", path, e))?;
    }
    Ok(true)
}

/// a private directory of ours (0700)
fn private_dir(d: &str) -> Result<(), String> {
    std::fs::create_dir_all(d).map_err(|e| format!("cannot make {}: {}", d, e))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("cannot set the mode of {}: {}", d, e))
}

fn active(unit: &str) -> bool {
    run(
        "systemctl",
        &["is-active", "--quiet", &format!("{}.service", unit)],
    )
    .0
}

fn apply_one(s: &KupSpec) -> Result<(), String> {
    s.cfg.check()?;
    // the measuring pair: a local port here (entry) or this agent's echo (exit)
    let mut s = s.clone();
    if s.probe {
        if s.role == "entry" {
            let p = { guard().local.get(&s.tid).copied() };
            s.listen = match p {
                Some(p) => p,
                None => {
                    // no free port now (0) is not remembered: the next round looks again
                    let p = super::meter::free_local_port();
                    if p == 0 {
                        return Err("no free local port for the measuring pair".into());
                    }
                    guard().local.insert(s.tid.clone(), p);
                    p
                }
            };
        } else {
            s.host.clear();
            s.port = super::meter::echo_any();
        }
    }
    let s = &s;
    // udp2raw wants an address: the entry looks the exit up here (a name may move to another address)
    let ip = if s.role == "entry" {
        super::kfwd::resolve(&s.host)
            .ok_or_else(|| format!("the address of the exit ({}) is not known", s.host))?
            .to_string()
    } else {
        let t = s.host.trim();
        if t.is_empty() {
            "127.0.0.1".to_string()
        } else {
            t.parse::<std::net::Ipv4Addr>()
                .map_err(|_| "the target must be an IPv4 address".to_string())?
                .to_string()
        }
    };
    if s.listen == 0 || s.port == 0 {
        return Err("a port of the tunnel is missing".into());
    }
    private_dir(CONF_DIR)?;
    let u = s.unit();
    let changed = write_if_changed(&conf_path(s), &conf_text(s, &ip), 0o600)?;
    let unit_path = format!("{}/{}.service", UNIT_DIR, u);
    let old_unit = std::fs::read_to_string(&unit_path).unwrap_or_default();
    let unit_changed = write_if_changed(&unit_path, &unit_text(s), 0o644)?;
    if unit_changed {
        must("kup", "systemctl", &["daemon-reload"]);
        must(
            "kup",
            "systemctl",
            &["enable", "-q", &format!("{}.service", u)],
        );
    }
    // (3.63.2) a new name of the tunnel only changes the unit's description: no reconnect for that
    let unit_runs_other = unit_changed && run_lines(&old_unit) != run_lines(&unit_text(s));
    if changed || unit_runs_other || !active(&u) {
        let (ok, out) = run("systemctl", &["restart", &format!("{}.service", u)]);
        if !ok {
            return Err(format!(
                "systemctl restart {}: {}",
                u,
                out.lines().last().unwrap_or("")
            ));
        }
        eprintln!("KANKI-UP {} ({} {}): started", s.name, s.role, s.idx);
        guard().since.insert(u, crate::util::now() as u64);
    }
    Ok(())
}

/// the lines of a unit file that change how it runs (all but its description)
fn run_lines(unit: &str) -> Vec<&str> {
    unit.lines()
        .filter(|l| !l.starts_with("Description="))
        .collect()
}

fn remove_unit(u: &str) {
    eprintln!("KANKI-UP {}: removing", u);
    // a normal stop: udp2raw takes its own iptables rule away on SIGTERM
    let svc = format!("{}.service", u);
    must("kup", "systemctl", &["disable", "--now", "-q", &svc]);
    // fails when the unit never failed: nothing to say then
    run("systemctl", &["reset-failed", "-q", &svc]);
    for f in [
        format!("{}/{}", UNIT_DIR, svc),
        format!("{}/{}.conf", CONF_DIR, u),
        format!("{}/{}.cursor", CURSOR_DIR, u),
    ] {
        super::sys::remove(std::path::Path::new(&f));
    }
    must("kup", "systemctl", &["daemon-reload"]);
}

/// rules a udp2raw left behind (killed, not stopped): only when no udp2raw of ours runs any more
fn clear_leftovers() {
    let (_, rules) = run("iptables-save", &[]);
    if rules.contains("udp2rawDwrW") && std::path::Path::new(BIN).exists() {
        must(
            "kup: clearing udp2raw rules",
            BIN,
            &["--clear", "--wait-lock"],
        );
    }
}

// ------------------------------------------------------------------ what passes (3.63)

/// The chain that counts the users' bytes on the entry: one rule per port and way, no target (it only counts)
const ACCT: &str = "KANKI-KUPACCT";

fn ipt(args: &[&str]) -> (bool, String) {
    let mut a = vec!["-w"];
    a.extend_from_slice(args);
    run("iptables", &a)
}

/// comment -> the rule's match, for every users' port of the entries here
fn acct_wanted(want: &[KupSpec]) -> Vec<(String, Vec<String>)> {
    let mut v = vec![];
    for w in want
        .iter()
        .filter(|w| w.role == "entry" && !w.probe && w.listen > 0)
    {
        for (way, flag) in [("in", "--dport"), ("out", "--sport")] {
            let c = format!("kup:{}:{}:{}", short(&w.tid), w.idx, way);
            v.push((
                c.clone(),
                vec![
                    "-p".into(),
                    "udp".into(),
                    flag.into(),
                    w.listen.to_string(),
                    "-m".into(),
                    "comment".into(),
                    "--comment".into(),
                    c,
                ],
            ));
        }
    }
    v
}

/// The words of a rule as `iptables -S` lists it after `-A CHAIN`, quotes taken off (an argument list has
/// no shell to remove them: `-D` with `"kup:..."` would look for a comment with quotes in it)
fn rule_words(line: &str, prefix: &str) -> Vec<String> {
    line.strip_prefix(prefix)
        .unwrap_or("")
        .split_whitespace()
        .map(|w| w.trim_matches('"').to_string())
        .collect()
}

/// Whether a listed rule is the wanted one: the same comment and the same port (a tunnel whose port
/// changed keeps its comment, so the comment alone would keep counting the old port)
fn rule_is(words: &[String], comment: &str, m: &[String]) -> bool {
    let flag_port = |ws: &[String]| {
        ws.windows(2)
            .find(|x| x[0] == "--dport" || x[0] == "--sport")
            .map(|x| (x[0].clone(), x[1].clone()))
    };
    let c = words
        .windows(2)
        .find(|x| x[0] == "--comment")
        .map(|x| x[1].as_str());
    c == Some(comment) && flag_port(words).is_some() && flag_port(words) == flag_port(m)
}

/// what to do with the counting chain: (the rule lines to delete, the comments to add)
fn acct_plan(listed: &str, rules: &[(String, Vec<String>)]) -> (Vec<Vec<String>>, Vec<String>) {
    let prefix = format!("-A {} ", ACCT);
    let mut present: Vec<String> = vec![];
    let mut del = vec![];
    for l in listed.lines().filter(|l| l.starts_with(&prefix)) {
        let words = rule_words(l, &prefix);
        match rules.iter().find(|(c, m)| rule_is(&words, c, m)) {
            Some((c, _)) if !present.contains(c) => present.push(c.clone()),
            // a port gone, moved, or a rule twice
            _ => del.push(words),
        }
    }
    let add = rules
        .iter()
        .filter(|(c, _)| !present.contains(c))
        .map(|(c, _)| c.clone())
        .collect();
    (del, add)
}

/// The jump to the counting chain must be the first rule of INPUT / OUTPUT: a rule above it that accepts
/// would take the packets before they are counted
fn acct_first(ch: &str) {
    let (ok, listed) = ipt(&["-S", ch]);
    if !ok {
        return;
    }
    let jump = format!("-A {} -j {}", ch, ACCT);
    let rules: Vec<&str> = listed.lines().filter(|l| l.starts_with("-A ")).collect();
    if rules.first().map(|l| l.trim()) == Some(jump.as_str())
        && rules.iter().filter(|l| l.trim() == jump).count() == 1
    {
        return;
    }
    while ipt(&["-D", ch, "-j", ACCT]).0 {}
    ipt_must(&["-I", ch, "1", "-j", ACCT]);
}

fn ipt_must(args: &[&str]) -> bool {
    let (ok, out) = ipt(args);
    if !ok {
        eprintln!(
            "kup: iptables {}: {}",
            args.join(" "),
            out.lines().last().unwrap_or("")
        );
    }
    ok
}

/// The counting rules follow the tunnels; the counters of a rule that stays are kept
fn account(want: &[KupSpec]) {
    let rules = acct_wanted(want);
    let (has, listed) = ipt(&["-S", ACCT]);
    if rules.is_empty() {
        if has {
            for ch in ["INPUT", "OUTPUT"] {
                while ipt(&["-D", ch, "-j", ACCT]).0 {}
            }
            ipt_must(&["-F", ACCT]);
            ipt_must(&["-X", ACCT]);
        }
        return;
    }
    if !has && !ipt_must(&["-N", ACCT]) {
        return;
    }
    for ch in ["INPUT", "OUTPUT"] {
        acct_first(ch);
    }
    let (del, add) = acct_plan(if has { &listed } else { "" }, &rules);
    for words in del {
        let mut d = vec!["-D", ACCT];
        d.extend(words.iter().map(|x| x.as_str()));
        ipt_must(&d);
    }
    for (_, m) in rules.iter().filter(|(c, _)| add.contains(c)) {
        let mut a: Vec<&str> = vec!["-A", ACCT];
        a.extend(m.iter().map(|x| x.as_str()));
        ipt_must(&a);
    }
}

/// tunnel (short id) -> (bytes from the users into the tunnel, bytes back to them)
fn counters() -> HashMap<String, (u64, u64)> {
    let mut m: HashMap<String, (u64, u64)> = HashMap::new();
    let (ok, out) = ipt(&["-nvxL", ACCT]);
    if !ok {
        return m;
    }
    for l in out.lines() {
        let Some(c) = l.split("/* ").nth(1).and_then(|x| x.split(" */").next()) else {
            continue;
        };
        let f: Vec<&str> = c.split(':').collect();
        if f.len() != 4 || f[0] != "kup" {
            continue;
        }
        let bytes: u64 = l
            .split_whitespace()
            .nth(1)
            .and_then(|b| b.parse().ok())
            .unwrap_or(0);
        let e = m.entry(f[1].to_string()).or_default();
        if f[3] == "in" {
            e.0 += bytes;
        } else {
            e.1 += bytes;
        }
    }
    m
}

/// What the meter measures: the measuring pair's local end (a UDP echo through the tunnel), or in ICMP mode
/// (one pair only, ICMP has no ports) ICMP to the exit: the same packets the tunnel sends
fn meter_targets(want: &[KupSpec]) {
    let local = guard().local.clone();
    let mut t: Vec<(String, super::meter::Target)> = vec![];
    for w in want.iter().filter(|w| w.role == "entry") {
        if w.probe {
            if let Some(p) = local.get(&w.tid) {
                t.push((
                    w.tid.clone(),
                    super::meter::Target::Udp(std::net::SocketAddr::from(([127, 0, 0, 1], *p))),
                ));
            }
        } else if w.idx == 0 && w.cfg.raw_mode == "icmp" {
            if let Some(ip) = super::kfwd::resolve(&w.host) {
                t.push((w.tid.clone(), super::meter::Target::Ping(ip.to_string())));
            }
        }
    }
    super::meter::set_targets("kup", t);
}

fn reconcile() {
    let want = guard().want.clone();
    let mut removed = false;
    if let Ok(rd) = std::fs::read_dir(UNIT_DIR) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(u) = name.strip_suffix(".service") {
                if u.starts_with(PREFIX) && !want.iter().any(|w| w.unit() == u) {
                    remove_unit(u);
                    removed = true;
                }
            }
        }
    }
    if want.is_empty() {
        if removed || guard().stamp.is_none() {
            clear_leftovers();
        }
        prune(&mut guard(), &want);
        account(&want);
        meter_targets(&want);
        return;
    }
    let bin = ensure_bin();
    for w in &want {
        let err = match &bin {
            Err(e) => e.clone(),
            Ok(()) => apply_one(w).err().unwrap_or_default(),
        };
        guard().errors.insert(w.unit(), err);
    }
    prune(&mut guard(), &want);
    account(&want);
    meter_targets(&want);
}

/// What is kept of the tunnels and units no longer wanted goes
fn prune(g: &mut Shared, want: &[KupSpec]) {
    let units: Vec<String> = want.iter().map(|w| w.unit()).collect();
    g.errors.retain(|u, _| units.contains(u));
    g.since.retain(|u, _| units.contains(u));
    g.logs.retain(|u, _| units.contains(u));
    g.local.retain(|tid, _| {
        want.iter()
            .any(|w| w.probe && w.role == "entry" && w.tid == *tid)
    });
}

/// Called every few seconds with the KANKI-UP pairs this server should run; the work runs on a thread
pub fn set_desired(want: Vec<KupSpec>) {
    // only clean values ever reach a file: ids, names and addresses checked here
    let want: Vec<KupSpec> = want
        .into_iter()
        .filter(|w| {
            !short(&w.tid).is_empty()
                && matches!(w.role.as_str(), "entry" | "exit")
                && w.cfg.check().is_ok()
        })
        .filter(|w| {
            if w.role == "entry" {
                host_ok(&w.host)
            } else {
                w.host.is_empty() || w.host.parse::<std::net::Ipv4Addr>().is_ok()
            }
        })
        .collect();
    let run_now = {
        let mut g = guard();
        let changed = g.want != want;
        let stale = g
            .stamp
            .map(|t| t.elapsed() > Duration::from_secs(20))
            .unwrap_or(true);
        if changed {
            g.want = want;
        }
        (changed || stale) && !(g.want.is_empty() && g.stamp.is_some() && !changed)
    };
    if !run_now || busy().swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let _reset = BusyGuard;
        loop {
            let before = guard().want.clone();
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(reconcile));
            guard().stamp = Some(Instant::now());
            if r.is_err() || guard().want == before {
                break;
            }
        }
    });
}

/// Is this udp2raw connected? From its own log since it last started: the client says "client_ready"
/// and "back to client_idle"; the server "server_ready" for every entry that finished the handshake.
pub fn ready_from_log(role: &str, log: &str) -> (bool, String) {
    let lines: Vec<&str> = log.lines().collect();
    let start = lines
        .iter()
        .rposition(|l| l.contains("Started KANKI-UP"))
        .map(|i| i + 1)
        .unwrap_or(0);
    let mut st = LogState::default();
    for l in &lines[start..] {
        feed(&mut st, role, l);
    }
    let up = st.connected(role);
    (up, if up { String::new() } else { st.err })
}

/// (3.63.2) A unit as systemd sees it: running, its current run (invocation id) and since when (unix time)
pub(super) fn unit_state(u: &str) -> (bool, String, u64) {
    let (_, out) = run(
        "systemctl",
        &[
            "show",
            "-p",
            "ActiveState",
            "-p",
            "InvocationID",
            "-p",
            "ActiveEnterTimestampMonotonic",
            &format!("{}.service", u),
        ],
    );
    let get = |k: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(k).and_then(|v| v.strip_prefix('=')))
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let active = get("ActiveState") == "active";
    let inv = get("InvocationID");
    let inv = if inv.len() <= 64 && inv.chars().all(|c| c.is_ascii_hexdigit()) {
        inv
    } else {
        String::new()
    };
    let mono: u64 = get("ActiveEnterTimestampMonotonic").parse().unwrap_or(0);
    let up: f64 = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|t| t.split_whitespace().next().and_then(|x| x.parse().ok()))
        .unwrap_or(0.0);
    let since = if mono > 0 && up > 0.0 {
        (crate::util::now() as f64 - (up - mono as f64 / 1e6)).max(0.0) as u64
    } else {
        0
    };
    (active, inv, since)
}

/// journalctl here may be built without pattern matching (then every line of the run is read, once), or be
/// older than `--cursor-file` (systemd 242)
fn no_grep() -> &'static AtomicBool {
    static B: AtomicBool = AtomicBool::new(false);
    &B
}
fn no_cursor_file() -> &'static AtomicBool {
    static B: AtomicBool = AtomicBool::new(false);
    &B
}
pub(super) const CURSOR_DIR: &str = "/run/kanki-kup";

/// (3.63.2) The new lines of unit `u`'s current run `inv` that match `pat`, from where `cursor` was (journalctl
/// keeps the place in a cursor file, also past the lines that did not match). None: no invocation id here.
pub(super) fn journal_new(
    u: &str,
    inv: &str,
    cursor: &mut String,
    pat: &str,
) -> Option<Vec<String>> {
    if inv.is_empty() {
        return None;
    }
    let m = format!("_SYSTEMD_INVOCATION_ID={}", inv);
    let cf = format!("{}/{}.cursor", CURSOR_DIR, u);
    let mut lines = vec![];
    for _ in 0..3 {
        let grep = !no_grep().load(Ordering::Relaxed);
        let file = !no_cursor_file().load(Ordering::Relaxed);
        // at most the last 5000 new lines: a flood of log lines cannot make one read endless
        let mut a: Vec<&str> = vec![&m, "-q", "-o", "cat", "--no-pager", "-n", "5000"];
        if grep {
            a.extend(["-g", pat]);
        }
        if file {
            if let Err(e) = private_dir(CURSOR_DIR) {
                eprintln!("kup: {}", e);
                return None;
            }
            if cursor.is_empty() {
                super::sys::remove(std::path::Path::new(&cf));
            } else if let Err(e) = crate::util::write_private(&cf, cursor.as_str()) {
                eprintln!("kup: cannot write {}: {}", cf, e);
                return None;
            }
            a.extend(["--cursor-file", &cf]);
        } else {
            a.push("--show-cursor");
            if !cursor.is_empty() {
                a.extend(["--after-cursor", cursor.as_str()]);
            }
        }
        let (ok, out) = super::sys::run("journalctl", &a, 10);
        if !ok && grep && out.contains("pattern") {
            no_grep().store(true, Ordering::Relaxed);
            continue;
        }
        if !ok && file && (out.contains("unrecognized") || out.contains("cursor-file")) {
            no_cursor_file().store(true, Ordering::Relaxed);
            continue;
        }
        if !ok {
            // a journal that cannot be read (or a read cut by the timeout) is not "no new lines": the
            // caller reads the end of the log instead
            return None;
        }
        let mut next = String::new();
        for l in out.lines() {
            if let Some(c) = l.strip_prefix("-- cursor: ") {
                next = c.trim().to_string();
            } else if !l.starts_with("-- ") {
                lines.push(l.to_string());
            }
        }
        if file {
            next = std::fs::read_to_string(&cf)
                .unwrap_or_default()
                .trim()
                .to_string();
        }
        if !next.is_empty() && next.len() < 512 && !next.contains(['\n', '\r']) {
            *cursor = next;
        }
        break;
    }
    Some(lines)
}

/// (3.63.2) Is the udp2raw of `u` connected, and its last error: its current run's log, the new lines only
fn log_state(u: &str, role: &str, inv: &str) -> (bool, String) {
    let mut st = guard()
        .logs
        .get(u)
        .cloned()
        .filter(|s| s.inv == inv)
        .unwrap_or_else(|| LogState {
            inv: inv.to_string(),
            ..Default::default()
        });
    let mut cursor = std::mem::take(&mut st.cursor);
    let Some(lines) = journal_new(u, inv, &mut cursor, STATE_PAT) else {
        // a systemd without invocation ids: the end of the log since the last start
        let (_, log) = run(
            "journalctl",
            &[
                "-u",
                &format!("{}.service", u),
                "-n",
                "3000",
                "--no-pager",
                "-o",
                "cat",
            ],
        );
        return ready_from_log(role, &log);
    };
    st.cursor = cursor;
    for l in &lines {
        feed(&mut st, role, l);
    }
    let up = st.connected(role);
    let err = if up { String::new() } else { st.err.clone() };
    guard().logs.insert(u.to_string(), st);
    (up, err)
}

/// One status per tunnel and role: its pairs together. The measuring pair is not one of them, unless a
/// tunnel has nothing else here (a smart test runs the measuring pair alone: it reports too)
fn status_groups(want: Vec<KupSpec>) -> Vec<(String, String, Vec<KupSpec>)> {
    let mut by: Vec<(String, String, Vec<KupSpec>)> = vec![];
    let (probes, pairs): (Vec<KupSpec>, Vec<KupSpec>) = want.into_iter().partition(|w| w.probe);
    for w in pairs {
        match by.iter_mut().find(|x| x.0 == w.tid && x.1 == w.role) {
            Some(x) => x.2.push(w),
            None => by.push((w.tid.clone(), w.role.clone(), vec![w])),
        }
    }
    for w in probes {
        if !by.iter().any(|x| x.0 == w.tid && x.1 == w.role) {
            by.push((w.tid.clone(), w.role.clone(), vec![w]));
        }
    }
    by
}

pub fn statuses() -> Vec<super::engine::Status> {
    let (want, errors, since) = {
        let mut s = guard();
        // what is known of a unit that is gone is let go
        let units: Vec<String> = s.want.iter().map(|w| w.unit()).collect();
        s.logs.retain(|u, _| units.contains(u));
        (s.want.clone(), s.errors.clone(), s.since.clone())
    };
    let bytes = counters();
    let by = status_groups(want);
    let mut out = vec![];
    for (tid, role, list) in by {
        let mut up = 0usize;
        let mut err = String::new();
        let mut first = 0u64;
        for w in &list {
            let u = w.unit();
            let e = errors.get(&u).cloned().unwrap_or_default();
            if !e.is_empty() {
                err = e;
                continue;
            }
            let (on, inv, started) = unit_state(&u);
            if !on {
                err = "the udp2raw service is not running".into();
                continue;
            }
            let (ok, le) = log_state(&u, &role, &inv);
            if ok {
                up += 1;
                // started here, or (an agent that restarted since) when systemd started it
                let s = since.get(&u).cloned().unwrap_or(started);
                first = if first == 0 { s } else { first.min(s) };
            } else if err.is_empty() {
                err = if !le.is_empty() {
                    le
                } else if role == "exit" {
                    "listening, waiting for the entry to connect".into()
                } else {
                    "connecting to the exit ...".into()
                };
            }
        }
        let all = up == list.len();
        // measured on the entry; the exit shows the same ping (its own side knows no more)
        let q = if role == "entry" {
            super::meter::get(&tid)
        } else {
            None
        };
        let rtt = if up > 0 { super::meter::rtt(&tid) } else { 0 };
        let (into, back) = bytes.get(&short(&tid)).copied().unwrap_or((0, 0));
        out.push(super::engine::Status {
            id: tid,
            role: role.clone(),
            links: up,
            want: list.len(),
            rtt_ms: rtt,
            rx_bytes: back,
            tx_bytes: into,
            streams: 0,
            udp_flows: 0,
            error: if all { String::new() } else { err },
            since: if up > 0 { first } else { 0 },
            transport: "kup".into(),
            listening: role == "exit",
            probe: None,
            quality: q,
            lanes: 0,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(role: &str) -> KupSpec {
        KupSpec {
            tid: "abcdef1234".into(),
            name: "ir-de".into(),
            role: role.into(),
            idx: 1,
            listen: if role == "entry" { 51820 } else { 29001 },
            host: if role == "entry" {
                "203.0.113.7".into()
            } else {
                String::new()
            },
            port: if role == "entry" { 29001 } else { 51820 },
            cfg: KupCfg {
                key: "a1b2c3d4e5f60718293a4b5c6d7e8f90".into(),
                ..Default::default()
            },
            probe: false,
        }
    }

    /// (3.63) the measuring pair: its entry only on 127.0.0.1, a unit of its own, never counted as a users' port
    #[test]
    fn the_measuring_pair_stays_on_this_machine() {
        let mut e = spec("entry");
        e.probe = true;
        e.listen = 40123;
        let c = conf_text(&e, "203.0.113.7");
        assert!(
            c.contains("-l 127.0.0.1:40123") && !c.contains("0.0.0.0"),
            "{}",
            c
        );
        assert!(e.unit().ends_with("-p"));
        assert_ne!(e.unit(), spec("entry").unit());
        // the users' pairs are counted, the measuring one is not
        let rules = acct_wanted(&[spec("entry"), e, spec("exit")]);
        assert_eq!(rules.len(), 2, "{:?}", rules);
        assert!(
            rules[0].1.contains(&"--dport".to_string())
                && rules[0].1.contains(&"51820".to_string())
        );
        assert!(rules[1].1.contains(&"--sport".to_string()));
    }

    /// the options file has the same common options on both sides and the right direction on each
    #[test]
    fn both_sides_get_the_same_common_options() {
        let c = conf_text(&spec("entry"), "203.0.113.7");
        let s = conf_text(&spec("exit"), "127.0.0.1");
        assert!(
            c.contains("\n-c\n")
                && c.contains("-l 0.0.0.0:51820")
                && c.contains("-r 203.0.113.7:29001")
        );
        assert!(
            s.contains("\n-s\n")
                && s.contains("-l 0.0.0.0:29001")
                && s.contains("-r 127.0.0.1:51820")
        );
        for line in [
            "-k a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "--raw-mode faketcp",
            "--cipher-mode aes128cbc",
            "--auth-mode md5",
            "--seq-mode 3",
            "--fix-gro",
            "--keep-rule",
        ] {
            assert!(c.contains(line) && s.contains(line), "{}", line);
        }
        // udp mode has no seq-mode; anti-replay off is written
        let mut u = spec("entry");
        u.cfg.raw_mode = "udp".into();
        u.cfg.anti_replay = false;
        let t = conf_text(&u, "203.0.113.7");
        assert!(!t.contains("--seq-mode") && t.contains("--disable-anti-replay"));
        // easy-faketcp: a real TCP connection, so no iptables rule of udp2raw
        let mut e = spec("exit");
        e.cfg.raw_mode = "easy-faketcp".into();
        assert!(!conf_text(&e, "127.0.0.1").contains("--keep-rule"));
        assert_eq!(spec("entry").unit(), "kanki-up-abcdef1234-1");
    }

    /// a value udp2raw does not know, or one that could add an option, never reaches the file
    #[test]
    fn only_known_values_are_taken() {
        let mut c = KupCfg {
            key: "a1b2c3d4e5f60718293a4b5c6d7e8f90".into(),
            ..Default::default()
        };
        assert!(c.check().is_ok());
        c.raw_mode = "faketcp\n--lower-level eth0".into();
        assert!(c.check().is_err());
        c = KupCfg {
            key: "short".into(),
            ..Default::default()
        };
        assert!(c.check().is_err());
        c = KupCfg {
            key: "a1b2c3d4e5f60718 --clear".into(),
            ..Default::default()
        };
        assert!(c.check().is_err());
        let mut bad = spec("entry");
        bad.host = "1.2.3.4\n-s".into();
        set_desired(vec![bad]);
        assert!(
            guard().want.is_empty(),
            "an address with a new line is refused"
        );
    }

    /// connected or not, from udp2raw's own log lines
    /// 3.85: the counting rules follow the port, a quoted comment is deleted, a rule twice goes
    #[test]
    fn counting_rules_follow_the_port_and_quoted_rules_are_deleted() {
        let mut e = spec("entry");
        e.listen = 5000;
        let rules = acct_wanted(&[e.clone()]);
        let c = format!("kup:{}:{}:in", short(&e.tid), e.idx);
        let co = format!("kup:{}:{}:out", short(&e.tid), e.idx);
        // as iptables -S lists them: the comment in quotes
        let listed = format!(
            "-N {a}\n-A {a} -p udp -m udp --dport 4000 -m comment --comment \"{c}\"\n-A {a} -p udp -m udp --sport 5000 -m comment --comment \"{co}\"\n-A {a} -p udp -m udp --sport 5000 -m comment --comment \"{co}\"\n",
            a = ACCT
        );
        let (del, add) = acct_plan(&listed, &rules);
        // the old port of "in" and the second "out" go; "in" is made again on the new port
        assert_eq!(del.len(), 2);
        assert!(
            del[0].contains(&"4000".to_string()) && del[0].contains(&c),
            "{:?}",
            del[0]
        );
        assert!(
            del.iter().all(|w| w.iter().all(|x| !x.contains('"'))),
            "no quotes reach iptables -D"
        );
        assert_eq!(add, vec![c.clone()]);
        // all in place: nothing to do
        let ok = format!("-A {a} -p udp -m udp --dport 5000 -m comment --comment {c}\n-A {a} -p udp -m udp --sport 5000 -m comment --comment {co}\n", a = ACCT);
        assert_eq!(acct_plan(&ok, &rules), (vec![], vec![]));
    }

    /// 3.85: a tunnel with only its measuring pair here (a smart test) reports; one with users' pairs reports
    /// those only; what is kept of tunnels gone is let go; a leading '-' is no host
    #[test]
    fn a_test_alone_reports_and_gone_tunnels_leave_nothing() {
        let mut p = spec("entry");
        p.probe = true;
        p.tid = "probeonly".into();
        let mut q = spec("entry");
        q.probe = true;
        let n = spec("entry");
        let g = status_groups(vec![p.clone(), q.clone(), n.clone()]);
        assert_eq!(g.len(), 2);
        assert!(g
            .iter()
            .any(|x| x.0 == "probeonly" && x.2.len() == 1 && x.2[0].probe));
        assert!(g
            .iter()
            .any(|x| x.0 == n.tid && x.2.iter().all(|w| !w.probe)));

        let mut sh = Shared::default();
        for w in [&p, &n] {
            sh.errors.insert(w.unit(), String::new());
            sh.since.insert(w.unit(), 1);
        }
        sh.errors.insert("kanki-up-gone-0".into(), "x".into());
        sh.local.insert("probeonly".into(), 40000);
        sh.local.insert("gone".into(), 40001);
        prune(&mut sh, &[p.clone(), n.clone()]);
        assert_eq!(sh.errors.len(), 2);
        assert_eq!(sh.local.keys().collect::<Vec<_>>(), vec!["probeonly"]);
        prune(&mut sh, &[]);
        assert!(sh.errors.is_empty() && sh.since.is_empty() && sh.local.is_empty());

        assert!(!host_ok("-oProxyCommand") && host_ok("exit-1.example.com"));
    }

    /// 3.85: an exit flooded with handshakes keeps at most READY_MAX entries
    #[test]
    fn the_connected_entries_are_bounded() {
        let mut st = LogState::default();
        for i in 0..1000 {
            feed(
                &mut st,
                "exit",
                &format!(
                    "[2026][INFO][10.0.{}.{}:4000]changed state to server_ready",
                    i / 250,
                    i % 250
                ),
            );
        }
        assert_eq!(st.ready.len(), READY_MAX);
        assert!(st.connected("exit"));
    }

    #[test]
    fn the_log_says_when_it_is_connected() {
        let c = "[INFO]state changed from client_idle to client_tcp_handshake\n[INFO]changed state from to client_handshake2 to client_ready\n";
        assert!(ready_from_log("entry", c).0);
        let back = format!("{}[INFO]state back to client_idle from  client_ready bc of server-->client direction timeout\n", c);
        assert!(!ready_from_log("entry", &back).0);
        // an older run before the last start does not count
        let restarted = format!("{}Started KANKI-UP tunnel x (entry 0).\n[INFO]state changed from client_idle to client_tcp_handshake\n", c);
        assert!(!ready_from_log("entry", &restarted).0);
        assert!(ready_from_log("exit", "[INFO][1.2.3.4:5]changed state to server_ready\n").0);
        let (up, err) = ready_from_log("exit", "[FATAL]bind fail\n");
        assert!(!up && err.contains("bind fail"));
    }

    /// (3.63.2) many users: lines of their flows do not hide the state; a server line names its entry
    #[test]
    fn the_state_holds_through_many_flows() {
        let mut st = LogState::default();
        feed(
            &mut st,
            "entry",
            "[2026-11-25 10:00:00][INFO]changed state from to client_handshake2 to client_ready",
        );
        for i in 0..5000 {
            feed(
                &mut st,
                "entry",
                &format!(
                    "[2026-11-25 10:00:01][INFO]new packet from 10.0.0.{}:4{},conv_id=abc",
                    i % 200,
                    i
                ),
            );
            feed(
                &mut st,
                "entry",
                "[2026-11-25 10:03:01][INFO]conv abc cleared",
            );
        }
        assert!(st.connected("entry"));
        feed(&mut st, "entry", "[2026-11-25 10:09:00][INFO]state back to client_idle from  client_ready bc of server-->client direction timeout");
        assert!(!st.connected("entry"));

        // the exit: an entry that came back on a new port, the old one cleared later: still connected
        let mut x = LogState::default();
        feed(
            &mut x,
            "exit",
            "[2026-11-25 10:00:00][INFO][1.2.3.4:5000]changed state to server_ready",
        );
        feed(
            &mut x,
            "exit",
            "[2026-11-25 10:05:00][INFO][1.2.3.4:6000]changed state to server_ready",
        );
        feed(
            &mut x,
            "exit",
            "[2026-11-25 10:09:00][INFO][1.2.3.4:5000]inactive conn cleared ",
        );
        assert!(x.connected("exit"));
        feed(
            &mut x,
            "exit",
            "[2026-11-25 10:15:00][INFO][1.2.3.4:6000]inactive conn cleared ",
        );
        assert!(!x.connected("exit"));
        assert_eq!(
            peer_before(
                "[t][INFO][9.9.9.9:1]changed state to server_ready",
                "]changed state to server_ready"
            )
            .as_deref(),
            Some("9.9.9.9:1")
        );
        assert_eq!(peer_before("no marker", "]x"), None);
    }

    /// (3.63.2) renaming a tunnel does not restart its udp2raw; another port does
    #[test]
    fn a_new_name_is_no_reconnect() {
        let a = spec("entry");
        let mut b = a.clone();
        b.name = "another name".into();
        assert_ne!(unit_text(&a), unit_text(&b));
        assert_eq!(run_lines(&unit_text(&a)), run_lines(&unit_text(&b)));
        let mut c = a.clone();
        c.idx = 3;
        assert_ne!(run_lines(&unit_text(&a)), run_lines(&unit_text(&c)));
    }

    /// the carried binary is the official file of the release
    #[test]
    fn the_carried_binary_is_the_official_one() {
        let mut b = vec![];
        flate2::read::GzDecoder::new(BIN_GZ)
            .read_to_end(&mut b)
            .unwrap();
        assert_eq!(sha256_hex(&b), BIN_SHA256);
        assert!(b.starts_with(b"\x7fELF"));
    }
}

/// The real thing (scripts/kup_lab.sh): writes the options files the agents would write for one pair into
/// KUP_LAB (a directory), with the exit at KUP_EXIT and a raw mode from KUP_MODE
#[cfg(test)]
mod lab {
    use super::*;

    #[test]
    #[ignore]
    fn kup_lab_files() {
        let Ok(dir) = std::env::var("KUP_LAB") else {
            return;
        };
        let exit = std::env::var("KUP_EXIT").unwrap_or_else(|_| "10.77.0.2".into());
        let mode = std::env::var("KUP_MODE").unwrap_or_else(|_| "faketcp".into());
        let cfg = KupCfg {
            key: "a1b2c3d4e5f60718293a4b5c6d7e8f90".into(),
            raw_mode: mode,
            ..Default::default()
        };
        cfg.check().unwrap();
        let e = KupSpec {
            tid: "lab".into(),
            name: "lab".into(),
            role: "entry".into(),
            idx: 0,
            listen: 51820,
            host: exit.clone(),
            port: 29000,
            cfg: cfg.clone(),
            probe: false,
        };
        let x = KupSpec {
            tid: "lab".into(),
            name: "lab".into(),
            role: "exit".into(),
            idx: 0,
            listen: 29000,
            host: String::new(),
            port: 51820,
            cfg,
            probe: false,
        };
        std::fs::write(format!("{}/entry.conf", dir), conf_text(&e, &exit)).unwrap();
        std::fs::write(format!("{}/exit.conf", dir), conf_text(&x, "127.0.0.1")).unwrap();
        // (3.63) the measuring pair: entry 127.0.0.1:41000, exit raw 29099, to an echo on the exit's 127.0.0.1:51821
        let pe = KupSpec {
            tid: "lab".into(),
            name: "lab".into(),
            role: "entry".into(),
            idx: 1,
            listen: 41000,
            host: exit.clone(),
            port: 29099,
            cfg: e.cfg.clone(),
            probe: true,
        };
        let px = KupSpec {
            tid: "lab".into(),
            name: "lab".into(),
            role: "exit".into(),
            idx: 1,
            listen: 29099,
            host: String::new(),
            port: 51821,
            cfg: e.cfg.clone(),
            probe: true,
        };
        std::fs::write(format!("{}/pentry.conf", dir), conf_text(&pe, &exit)).unwrap();
        std::fs::write(format!("{}/pexit.conf", dir), conf_text(&px, "127.0.0.1")).unwrap();
    }

    /// Run inside the entry's namespace of scripts/kup_lab.sh: the counting rules and the meter through the
    /// measuring pair (KUP_METER=1)
    #[test]
    #[ignore]
    fn kup_meter_lab() {
        if std::env::var("KUP_METER").is_err() {
            return;
        }
        let mut e = KupSpec {
            tid: "lab".into(),
            name: "lab".into(),
            role: "entry".into(),
            idx: 0,
            listen: 51820,
            host: "10.77.0.2".into(),
            port: 29000,
            ..Default::default()
        };
        e.cfg.key = "a1b2c3d4e5f60718293a4b5c6d7e8f90".into();
        account(&[e.clone()]);
        let q = crate::tunnel::meter::udp_series("127.0.0.1:41000".parse().unwrap()).unwrap();
        println!("measured through the pair: {}", q);
        // users' packets to the entry port, then the counters
        let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        for _ in 0..100 {
            s.send_to(&[7u8; 100], "127.0.0.1:51820").unwrap();
            let mut b = [0u8; 200];
            if let Err(e) = s.recv_from(&mut b) {
                println!("no answer: {}", e);
            }
        }
        println!("counted: {:?}", counters());
        account(&[]);
        println!("after: {:?}", run("iptables", &["-S", ACCT]).0);
    }
}
