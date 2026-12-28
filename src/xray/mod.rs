//! Xray on a server: the panel builds the whole Xray config (inbounds with our own users as clients),
//! the agent installs Xray-core, keeps the service in step with the config and reads each user's
//! traffic from Xray's stats API. No speed limits anywhere.
//!
//! 3.85: every program runs with its arguments as an array (never through a shell) and with a time limit;
//! the files that carry users' keys are written 0600 in a 0700 folder.
mod grpc;
mod guard;
mod install;
mod live;
mod meter;
pub mod panel;
pub mod tool;
pub mod usage;

pub(crate) use guard::cdn_edge;
pub use install::release_url;
pub use live::{set_blocked, set_ip_blocks};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

const BIN: &str = "/usr/local/bin/kanki-xray";
const ASSET_DIR: &str = "/usr/local/share/kanki-xray";
const CONF_DIR: &str = "/etc/kanki/xray";
const CONF_FILE: &str = "/etc/kanki/xray/config.json";
pub(crate) const UNIT: &str = "/etc/systemd/system/kanki-xray.service";
const STATE_DIR: &str = "/var/lib/kanki";
const VER_FILE: &str = "/var/lib/kanki/xray.applied";
const BIN_VER_FILE: &str = "/var/lib/kanki/xray.binver";
const EXTRA_CERTS: &str = "/var/lib/kanki/xray.certs";
/// "Repair" from the panel: restart Xray on the next deploy even when nothing changed
const FORCE_FILE: &str = "/var/lib/kanki/xray.force";
pub const API_PORT: u16 = 10085;
const SERVICE: &str = "kanki-xray.service";

/// How long one call of Xray's API or of systemctl may take
const QUICK: Duration = Duration::from_secs(15);

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct XrayCfg {
    /// the full Xray JSON config
    pub config: Value,
    /// Xray-core release tag to install ("" = the latest release)
    pub version: String,
    /// domains of this server whose certificate certbot gets now (even before an inbound uses it)
    pub certs: Vec<String>,
}

/// Runs a program (arguments as an array) within `limit`: (it exited 0, its output). A program that cannot be
/// started or does not finish in time reads as a failure with the reason as its output.
fn run(prog: &str, args: &[&str], limit: Duration) -> (bool, String) {
    match crate::util::run_cmd(prog, args, &[("XRAY_LOCATION_ASSET", ASSET_DIR)], limit) {
        Ok(r) => r,
        Err(e) => (false, e),
    }
}

fn last_line(out: &str) -> &str {
    out.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
}

/// `systemctl <args>`; Err with what it said
fn systemctl(args: &[&str]) -> Result<(), String> {
    let (ok, out) = run("systemctl", args, QUICK);
    if ok {
        Ok(())
    } else {
        Err(format!("systemctl {}: {}", args.join(" "), last_line(&out)))
    }
}

/// Removes a file; a missing one is fine
fn remove_file(path: &str) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {}", path, e)),
    }
}

/// `remove_file` with the failure logged (for clean-ups after the work is done)
fn remove_logged(path: &str) {
    if let Err(e) = remove_file(path) {
        eprintln!("xray: {}", e);
    }
}

/// The folder of the agent's own state files
fn state_dir() -> Result<(), String> {
    std::fs::create_dir_all(STATE_DIR).map_err(|e| format!("cannot make {}: {}", STATE_DIR, e))
}

/// Xray's config folder: only root enters it (the config holds every user's keys)
fn conf_dir() -> Result<(), String> {
    crate::util::private_dir(CONF_DIR).map_err(|e| format!("cannot make {}: {}", CONF_DIR, e))
}

/// One request file for Xray's API (users' keys in it): 0600, removed by the caller
fn write_req(name: &str, body: &Value) -> Result<String, String> {
    conf_dir()?;
    let path = format!("{}/{}", CONF_DIR, name);
    crate::util::write_private(&path, &body.to_string())
        .map_err(|e| format!("cannot write {}: {}", path, e))?;
    Ok(path)
}

pub fn running() -> bool {
    crate::sys::service_pid(SERVICE).is_some()
}

pub fn applied_ver() -> String {
    std::fs::read_to_string(VER_FILE)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// The next deploy restarts Xray whatever it finds, until one did
fn restart_due() -> Result<(), String> {
    std::fs::write(FORCE_FILE, "1").map_err(|e| format!("cannot write {}: {}", FORCE_FILE, e))
}

/// The panel asked for a repair: the next deploy checks the Xray binary again (and reinstalls a
/// missing or broken one right away), writes the service again and restarts Xray.
pub fn repair_prep() -> Result<(), String> {
    state_dir()?;
    restart_due()?;
    install::forget_failure();
    if !run(BIN, &["version"], QUICK).0 {
        remove_file(BIN_VER_FILE)?;
    }
    Ok(())
}

/// The Xray service, its config and its rules go from this server
fn remove_all(old_domains: Vec<String>) -> Result<(), String> {
    let mut errs = vec![];
    if std::path::Path::new(UNIT).exists() {
        eprintln!("xray: stopping");
        if let Err(e) = systemctl(&["disable", "--now", "-q", SERVICE]) {
            errs.push(e);
        }
        if let Err(e) = remove_file(UNIT).and_then(|_| systemctl(&["daemon-reload"])) {
            errs.push(e);
        }
    }
    for f in [CONF_FILE, VER_FILE, EXTRA_CERTS] {
        if let Err(e) = remove_file(f) {
            errs.push(e);
        }
    }
    // removed from this server: its ports are closed and its certificates are no longer renewed
    crate::fw::close("xray");
    if let Err(e) = guard::set(None) {
        errs.push(e);
    }
    for d in old_domains {
        crate::certbot::forget(&d, SERVICE);
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

/// The service. 4.3: it has only the rights it needs (its files and the network), and waits longer between starts that
/// fail. (certificates are root's own files: it reads them as root, without root's other powers; it writes nothing but the
/// lists of sites and countries it renews itself)
fn unit_text() -> String {
    format!(
        "# written by kanki-panel\n[Unit]\nDescription=Kanki Xray\nAfter=network-online.target\nWants=network-online.target\nStartLimitIntervalSec=0\n\n\
        [Service]\nEnvironment=XRAY_LOCATION_ASSET={}\nExecStart={} run -c {}\nRestart=always\nRestartSec=2\nRestartSteps=6\nRestartMaxDelaySec=60\nLimitNOFILE=1048576\n\
        CapabilityBoundingSet=CAP_NET_BIND_SERVICE CAP_NET_ADMIN CAP_NET_RAW\nNoNewPrivileges=yes\nProtectSystem=strict\nReadWritePaths=-{}\nProtectHome=read-only\nPrivateTmp=yes\nPrivateDevices=yes\n\
        ProtectKernelTunables=yes\nProtectKernelModules=yes\nProtectKernelLogs=yes\nProtectControlGroups=yes\nProtectClock=yes\nProtectHostname=yes\n\
        RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK\nRestrictNamespaces=yes\nRestrictRealtime=yes\nRestrictSUIDSGID=yes\nLockPersonality=yes\nMemoryDenyWriteExecute=yes\nSystemCallArchitectures=native\nUMask=0077\n\n\
        [Install]\nWantedBy=multi-user.target\n",
        ASSET_DIR, BIN, CONF_FILE, ASSET_DIR
    )
}

/// Puts the service in place. A running Xray is not restarted for it: a changed one is in force from its next start
fn put_unit(again: bool) -> Result<(), String> {
    let unit = unit_text();
    let same = std::fs::read_to_string(UNIT).is_ok_and(|t| t == unit);
    if same && !again {
        return Ok(());
    }
    std::fs::write(UNIT, &unit).map_err(|e| format!("cannot write {}: {}", UNIT, e))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "-q", SERVICE])
}

/// Is a newer Xray program in place than the one that runs? (it is used from the next restart)
fn waits_for_restart(pid: &str) -> bool {
    std::fs::read_link(format!("/proc/{}/exe", pid))
        .is_ok_and(|p| p.to_string_lossy().ends_with(" (deleted)"))
}

/// Keep Xray in step with the config (None = remove it). `panel` = (url, id, token) of the agent, for
/// downloading Xray-core through the panel. Blocking.
pub fn deploy(
    cfg: Option<(&XrayCfg, &str)>,
    panel: Option<(&str, &str, &str)>,
) -> Result<(), String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let old_domains = cert_domains_on_disk();
    let Some((c, ver)) = cfg else {
        let _api = live::api_lock();
        return remove_all(old_domains);
    };
    // domains no inbound uses any more: their certificates are no longer renewed
    {
        let mut now = acme_domains(&c.config);
        now.extend(c.certs.iter().cloned());
        for d in old_domains.iter().filter(|d| !now.contains(d)) {
            crate::certbot::forget(d, SERVICE);
        }
    }
    state_dir()?;
    install::install(&c.version, panel)?;
    install::lists(&c.config, panel)?;
    conf_dir()?;
    // automatic SSL: certbot gets the certificates the config uses; an inbound whose certificate is
    // not there (yet) is left out, so the rest still runs
    let mut config = c.config.clone();
    std::fs::write(EXTRA_CERTS, c.certs.join("\n"))
        .map_err(|e| format!("cannot write {}: {}", EXTRA_CERTS, e))?;
    let partial = certs_for(&mut config, &c.certs);
    let text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
    let old_text = std::fs::read_to_string(CONF_FILE).ok();
    let changed = old_text.as_deref().map(|t| t != text).unwrap_or(true);
    if changed {
        // 3.85: the new config is checked first, before anything of it reaches the running Xray (a live user change
        // included): a config Xray refuses changes nothing. Xray tells the format by the extension: .json.
        let tmp = format!("{}/config.new.json", CONF_DIR);
        crate::util::write_private(&tmp, &text)
            .map_err(|e| format!("cannot write {}: {}", tmp, e))?;
        let (ok, out) = run(BIN, &["run", "-test", "-c", &tmp], Duration::from_secs(60));
        if !ok {
            remove_logged(&tmp);
            return Err(format!("Xray refused the config: {}", last_line(&out)));
        }
    }
    // only from here on: a download or a certificate may take minutes, and this server's reports ask the running Xray
    // through the same lock (the panel showed the server as offline until it was done)
    let _api = live::api_lock();
    let forced = std::path::Path::new(FORCE_FILE).exists();
    // what can change without a restart does (3.72: users; 4.3: inbounds, outbounds and rules too): a restart drops
    // everyone's connections. What stops half way is put right by one
    let mut done = !changed;
    if changed && !forced && running() {
        let old: Value = old_text
            .as_deref()
            .and_then(|t| serde_json::from_str(t).ok())
            .unwrap_or(Value::Null);
        match live::change(&old, &config) {
            Ok(live) => done = live,
            Err(e) => eprintln!(
                "xray: the change could not be made live ({}): Xray restarts instead",
                e
            ),
        }
    }
    if changed {
        // stopped between here and the restart (an update of this program, a failed command): the next deploy must not
        // take the file for what Xray runs
        if !done {
            restart_due()?;
        }
        let tmp = format!("{}/config.new.json", CONF_DIR);
        std::fs::rename(&tmp, CONF_FILE)
            .map_err(|e| format!("cannot put {} in place: {}", CONF_FILE, e))?;
    }
    put_unit(forced)?;
    if forced || !done || !running() {
        // the traffic not read yet would be lost with the restart
        if let Err(e) = meter::collect() {
            eprintln!(
                "xray: the traffic before the restart could not be read: {}",
                e
            );
        }
        systemctl(&["restart", SERVICE])?;
        eprintln!("xray: (re)started");
        remove_file(FORCE_FILE)?;
    }
    // the inbound ports (a deleted inbound's port is closed again)
    // with the protocol each one really speaks (TCP inbounds had their UDP port opened too)
    let rules = inbound_ports(&c.config)
        .into_iter()
        .map(|(p, udp)| crate::fw::rule(p, udp));
    crate::fw::sync("xray", rules);
    guard::set(Some(&config))?;
    // missing certificates: deploy again on the next round (certbot waits 10 minutes after a failure)
    std::fs::write(
        VER_FILE,
        if partial {
            format!("{}-nocert", ver)
        } else {
            ver.to_string()
        },
    )
    .map_err(|e| format!("cannot write {}: {}", VER_FILE, e))?;
    Ok(())
}

/// The number of the running Xray's process ("" = none)
fn xray_pid() -> String {
    crate::sys::service_pid(SERVICE)
        .map(|p| p.to_string())
        .unwrap_or_default()
}

/// The certbot domains of the config this server runs now (before a new one is written)
fn cert_domains_on_disk() -> Vec<String> {
    let mut v = acme_domains(&running_conf());
    for d in std::fs::read_to_string(EXTRA_CERTS)
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
    {
        if !v.contains(&d) {
            v.push(d);
        }
    }
    v
}

/// The config this server runs (Null when there is none or it does not read)
fn running_conf() -> Value {
    match std::fs::read_to_string(CONF_FILE) {
        Ok(t) => serde_json::from_str(&t).unwrap_or_else(|e| {
            eprintln!("xray: {} does not read: {}", CONF_FILE, e);
            Value::Null
        }),
        Err(_) => Value::Null,
    }
}

/// Domains whose certbot certificate the config needs: (domain, file)
fn acme_domains(config: &Value) -> Vec<String> {
    let mut v = vec![];
    for ib in config["inbounds"].as_array().into_iter().flatten() {
        for c in ib["streamSettings"]["tlsSettings"]["certificates"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(d) = c["certificateFile"]
                .as_str()
                .and_then(|f| f.strip_prefix("/etc/letsencrypt/live/"))
                .and_then(|r| r.strip_suffix("/fullchain.pem"))
            {
                if !v.contains(&d.to_string()) {
                    v.push(d.to_string());
                }
            }
        }
    }
    v
}

fn cert_errors() -> &'static Mutex<HashMap<String, String>> {
    static E: std::sync::OnceLock<Mutex<HashMap<String, String>>> = std::sync::OnceLock::new();
    E.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Get the missing certificates; drop the inbounds whose certificate is still missing. true = some were dropped.
fn certs_for(config: &mut Value, extra: &[String]) -> bool {
    let mut domains = acme_domains(config);
    for d in extra {
        if !domains.contains(d) {
            domains.push(d.clone());
        }
    }
    if domains.is_empty() {
        cert_errors()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        return false;
    }
    // whatever holds port 80 (an Xray inbound too) is set aside for certbot and given back right after
    let mut errs = HashMap::new();
    for d in &domains {
        if let Err(e) = crate::certbot::ensure(d, &[SERVICE]) {
            errs.insert(d.clone(), e);
        }
    }
    let missing: Vec<String> = domains
        .into_iter()
        .filter(|d| !crate::certbot::have(d))
        .collect();
    *cert_errors().lock().unwrap_or_else(|e| e.into_inner()) = errs;
    if missing.is_empty() {
        return false;
    }
    if let Some(a) = config["inbounds"].as_array_mut() {
        a.retain(|ib| {
            !ib["streamSettings"]["tlsSettings"]["certificates"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|c| {
                    c["certificateFile"]
                        .as_str()
                        .map(|f| missing.iter().any(|d| f == crate::certbot::files(d).0))
                        .unwrap_or(false)
                })
        });
    }
    true
}

/// Restart Xray (if this server runs it), e.g. after the ports it needs were freed.
pub fn restart_if_installed() {
    if std::path::Path::new(UNIT).exists() {
        if let Err(e) = systemctl(&["restart", SERVICE]) {
            eprintln!("xray: {}", e);
        }
    }
}

/// Does this inbound listen on UDP (mKCP; XHTTP over HTTP/3 alone; QUIC of older configs)?
fn udp_inbound(ib: &Value) -> bool {
    let st = &ib["streamSettings"];
    let h3 = st["network"] == "xhttp" && st["tlsSettings"]["alpn"] == serde_json::json!(["h3"]);
    h3 || matches!(
        ib["streamSettings"]["network"].as_str(),
        Some("kcp") | Some("mkcp") | Some("quic")
    )
}

/// The ports the Xray inbounds listen on from outside ((port, udp)), from a config. 3.85: an mKCP inbound is UDP.
fn inbound_ports(conf: &Value) -> Vec<(u16, bool)> {
    let mut v: Vec<(u16, bool)> = conf["inbounds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|ib| {
            !matches!(
                ib["listen"].as_str(),
                Some("127.0.0.1") | Some("::1") | Some("localhost")
            )
        })
        .filter_map(|ib| {
            ib["port"]
                .as_u64()
                .and_then(|p| u16::try_from(p).ok())
                .filter(|p| *p > 0)
                .map(|p| (p, ib))
        })
        .flat_map(|(p, ib)| {
            let udp = udp_inbound(ib);
            // Shadowsocks relays UDP on the same port as its TCP
            let both = !udp
                && ib["protocol"] == "shadowsocks"
                && ib["settings"]["network"]
                    .as_str()
                    .is_some_and(|n| n.split(',').any(|x| x.trim() == "udp"));
            [
                (!udp).then_some((p, false)),
                (udp || both).then_some((p, true)),
            ]
            .into_iter()
            .flatten()
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

/// The ports the Xray inbounds listen on from outside ((port, udp)), from the running config.
pub fn needed_ports() -> Vec<(u16, bool)> {
    inbound_ports(&running_conf())
}

/// The guards around Xray are in the kernel (4.5.3): asked at startup, before anything waits, and with every status, so a
/// reboot never leaves a CDN-only port open to everyone. Blocking.
pub fn heal_guards() {
    if std::path::Path::new(UNIT).exists() {
        guard::heal(running_conf);
    }
}

/// What the agent reports about Xray on this server (Null = not installed here). Blocking.
pub fn status() -> Value {
    if !std::path::Path::new(UNIT).exists() {
        return Value::Null;
    }
    heal_guards();
    let active = running();
    if active {
        for r in [meter::collect(), live::verify()] {
            if let Err(e) = r {
                eprintln!("xray: {}", e);
            }
        }
    }
    let conf = running_conf();
    let errors = cert_errors()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut certs: Vec<String> = acme_domains(&conf)
        .into_iter()
        .filter(|d| crate::certbot::have(d))
        .collect();
    certs.extend(
        std::fs::read_to_string(EXTRA_CERTS)
            .unwrap_or_default()
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|d| !d.is_empty() && crate::certbot::have(d)),
    );
    certs.extend(errors.keys().filter(|d| crate::certbot::have(d)).cloned());
    certs.sort();
    certs.dedup();
    let mut st = meter::report();
    st["active"] = json!(active);
    st["ver"] = json!(applied_ver());
    st["core"] = json!(std::fs::read_to_string(BIN_VER_FILE)
        .unwrap_or_default()
        .trim());
    st["old_core"] = json!(active && waits_for_restart(&xray_pid()));
    st["certs"] = json!(certs);
    st["cert_errors"] = json!(errors);
    // inbound ports that another program holds
    st["taken"] = crate::certbot::taken_json(&crate::certbot::taken_cached(
        &inbound_ports(&conf),
        SERVICE,
    ));
    // devices of each user by address (a config copied to several devices is several connections)
    if active {
        if let Some(at) = meter::online() {
            // (the addresses alone for a panel from before 4.3)
            st["online_ips"] = at
                .iter()
                .map(|(id, v)| {
                    let ips: Vec<&String> = v.iter().map(|x| &x.0).collect();
                    (id.to_string(), json!(ips))
                })
                .collect();
            st["online_idle"] = at
                .into_iter()
                .map(|(id, v)| (id.to_string(), v.into_iter().collect::<Value>()))
                .collect();
        }
    } else {
        let (_, out) = run(
            "journalctl",
            &["-u", SERVICE, "-n", "5", "--no-pager", "-o", "cat"],
            QUICK,
        );
        st["error"] = json!(out.lines().last().unwrap_or("not running").to_string());
    }
    st
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_mkcp_inbound_needs_its_port_on_udp() {
        let c = serde_json::json!({ "inbounds": [
            { "port": 443, "streamSettings": { "network": "tcp" } },
            { "port": 8443, "streamSettings": { "network": "kcp" } },
            { "port": 9000, "listen": "127.0.0.1", "streamSettings": { "network": "kcp" } },
            { "port": 70000 },
            { "port": 2096, "streamSettings": { "network": "xhttp", "tlsSettings": { "alpn": ["h3"] } } },
            { "port": 9443, "protocol": "shadowsocks", "settings": { "network": "tcp,udp" } }
        ] });
        // Shadowsocks needs its UDP too
        assert_eq!(
            super::inbound_ports(&c),
            vec![
                (443, false),
                (2096, true),
                (8443, true),
                (9443, false),
                (9443, true)
            ]
        );
    }

    #[test]
    fn the_service_has_only_the_rights_it_needs() {
        let u = super::unit_text();
        for line in [
            "ExecStart=/usr/local/bin/kanki-xray run -c /etc/kanki/xray/config.json",
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
            "RestartMaxDelaySec=60",
        ] {
            assert!(u.lines().any(|l| l == line), "{} in {}", line, u);
        }
        assert!(u.lines().all(|l| !l.starts_with(' ')));
    }
}
