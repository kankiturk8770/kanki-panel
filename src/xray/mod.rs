//! Xray on a server: the panel builds the whole Xray config (inbounds with our own users as clients),
//! the agent installs Xray-core, keeps the service in step with the config and reads each user's
//! traffic from Xray's stats API. No speed limits anywhere.
//!
//! 3.85: every program runs with its arguments as an array (never through a shell) and with a time limit;
//! the files that carry users' keys are written 0600 in a 0700 folder.
pub mod panel;
pub mod usage;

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
/// … a download of Xray-core
const DOWNLOAD: Duration = Duration::from_secs(300);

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

/// `kanki-xray api <cmd> --server=127.0.0.1:<API_PORT> <args>`
fn api(cmd: &str, args: &[&str]) -> (bool, String) {
    let server = format!("--server=127.0.0.1:{}", API_PORT);
    let mut a = vec!["api", cmd, server.as_str()];
    a.extend_from_slice(args);
    run(BIN, &a, QUICK)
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

/// Xray's API and the files it reads are used by one caller at a time (a deploy, the connection limit, the
/// routing rules): one could otherwise add a user back the other just took out
fn api_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn zip_name() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("Xray-linux-64.zip"),
        "aarch64" => Some("Xray-linux-arm64-v8a.zip"),
        "arm" => Some("Xray-linux-arm32-v7a.zip"),
        _ => None,
    }
}

pub fn release_url(version: &str, zip: &str) -> String {
    if version.trim().is_empty() {
        format!(
            "https://github.com/XTLS/Xray-core/releases/latest/download/{}",
            zip
        )
    } else {
        format!(
            "https://github.com/XTLS/Xray-core/releases/download/{}/{}",
            version.trim(),
            zip
        )
    }
}

/// Install Xray-core (from GitHub, or through the panel when GitHub is not reachable). Blocking.
/// 3.69: only the pinned release (`release::XRAY_VERSION`, its zip's SHA-256 checked before it is unpacked or
/// run). An Xray already installed here stays as it is (no restart for the change): "" (the newest) keeps a
/// copy installed as "latest" before.
fn install(version: &str, panel: Option<(&str, &str, &str)>) -> Result<(), String> {
    let asked = version.trim();
    let have = std::fs::read_to_string(BIN_VER_FILE).unwrap_or_default();
    let have = have.trim();
    if std::path::Path::new(BIN).exists()
        && (have == asked
            || (asked.is_empty() && (have == "latest" || have == crate::release::XRAY_VERSION)))
    {
        return Ok(());
    }
    if !asked.is_empty() && asked != crate::release::XRAY_VERSION {
        return Err(format!(
            "Xray-core {} is not the pinned release ({}): choose it or leave the version empty",
            asked,
            crate::release::XRAY_VERSION
        ));
    }
    let want = crate::release::XRAY_VERSION;
    // a failed install is tried again after a pause, not on every round (every 15 s it filled the log)
    if let Some((at, ver, e)) = last_fail()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        if ver == want && at.elapsed() < Duration::from_secs(300) {
            return Err(e);
        }
    }
    let r = install_now(want, panel);
    *last_fail().lock().unwrap_or_else(|e| e.into_inner()) = match &r {
        Err(e) => Some((std::time::Instant::now(), want.to_string(), e.clone())),
        Ok(()) => None,
    };
    r
}

fn last_fail() -> &'static Mutex<Option<(std::time::Instant, String, String)>> {
    static L: std::sync::OnceLock<Mutex<Option<(std::time::Instant, String, String)>>> =
        std::sync::OnceLock::new();
    L.get_or_init(|| Mutex::new(None))
}

/// A folder of its own for one install, removed with everything in it when dropped
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new() -> Result<TempDir, String> {
        let base = format!("{}/tmp", STATE_DIR);
        crate::util::private_dir(&base).map_err(|e| format!("cannot make {}: {}", base, e))?;
        let p = std::path::Path::new(&base).join(format!("xray-{}", crate::util::rand_token(10)));
        std::fs::create_dir(&p).map_err(|e| format!("cannot make {}: {}", p.display(), e))?;
        Ok(TempDir(p))
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("xray: cannot remove {}: {}", self.0.display(), e);
            }
        }
    }
}

/// The zip from GitHub, else from the panel. The request to the panel is signed only once GitHub failed, right
/// before it is sent (3.85: a signature made before a five-minute GitHub attempt could be stale by then).
fn download(
    t: &TempDir,
    version: &str,
    zip: &str,
    panel: Option<(&str, &str, &str)>,
) -> Result<String, String> {
    let out = t.path("x.zip");
    let direct = release_url(version, zip);
    let (ok, why) = run(
        "curl",
        &["-fsSL", "--max-time", "300", "-o", &out, &direct],
        DOWNLOAD + Duration::from_secs(10),
    );
    if ok {
        return Ok(out);
    }
    let Some((url, id, token)) = panel else {
        return Err(format!(
            "the download from GitHub failed: {}",
            last_line(&why)
        ));
    };
    let path = crate::xray::panel::XRAYBIN_PATH;
    let (body, hs) = crate::agents::agent::signed_body(
        id,
        token,
        path,
        json!({ "zip": zip, "version": version }),
    );
    let body_file = t.path("req.json");
    crate::util::write_private_bytes(&body_file, &body)
        .map_err(|e| format!("cannot write {}: {}", body_file, e))?;
    let hdrs: Vec<String> = hs.iter().map(|(k, v)| format!("{}: {}", k, v)).collect();
    let data = format!("@{}", body_file);
    let target = format!("{}{}", url, path);
    let mut args: Vec<&str> = vec![
        "-fsS",
        "--max-time",
        "300",
        "-H",
        "content-type: application/json",
    ];
    for h in &hdrs {
        args.extend(["-H", h.as_str()]);
    }
    args.extend([
        "--data-binary",
        data.as_str(),
        "-o",
        out.as_str(),
        target.as_str(),
    ]);
    let (ok, why2) = run("curl", &args, DOWNLOAD + Duration::from_secs(10));
    if ok {
        Ok(out)
    } else {
        Err(format!(
            "the download failed (GitHub: {}; the panel: {})",
            last_line(&why),
            last_line(&why2)
        ))
    }
}

/// The SHA-256 of a file, in hex
fn file_sha256(path: &str) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {}", path, e))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{}: {}", path, e))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

fn install_now(version: &str, panel: Option<(&str, &str, &str)>) -> Result<(), String> {
    let zip = zip_name().ok_or("this CPU type has no Xray build")?;
    let sum =
        crate::release::xray_sha256(zip).ok_or("no pinned Xray-core release for this CPU type")?;
    state_dir()?;
    let t = TempDir::new()?;
    let file = download(&t, version, zip, panel)?;
    // nothing of the zip is unpacked or run before its SHA-256 is the pinned one
    if !file_sha256(&file)?.eq_ignore_ascii_case(sum.trim()) {
        return Err("installing Xray-core failed: the zip is not the pinned release".into());
    }
    let dir = t.path("x");
    let (ok, out) = if run("unzip", &["-v"], QUICK).0 {
        run(
            "unzip",
            &["-o", "-q", &file, "-d", &dir],
            Duration::from_secs(120),
        )
    } else {
        run(
            "python3",
            &[
                "-c",
                "import zipfile,sys; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])",
                &file,
                &dir,
            ],
            Duration::from_secs(120),
        )
    };
    if !ok {
        return Err(format!(
            "installing Xray-core failed: unpacking: {}",
            last_line(&out)
        ));
    }
    let new_bin = format!("{}/xray", dir);
    match std::fs::metadata(&new_bin) {
        Ok(m) if m.len() > 0 => {}
        _ => return Err("installing Xray-core failed: the zip has no xray program".into()),
    }
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new_bin, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("{}: {}", new_bin, e))?;
    }
    let (ok, out) = run(&new_bin, &["version"], QUICK);
    if !ok {
        return Err(format!(
            "installing Xray-core failed: it does not run here: {}",
            last_line(&out)
        ));
    }
    std::fs::create_dir_all(ASSET_DIR).map_err(|e| format!("cannot make {}: {}", ASSET_DIR, e))?;
    for f in ["geoip.dat", "geosite.dat"] {
        let from = format!("{}/{}", dir, f);
        if !std::path::Path::new(&from).exists() {
            eprintln!(
                "xray: the release has no {} (the rules that use it will not load)",
                f
            );
            continue;
        }
        let tmp = format!("{}/.{}.new", ASSET_DIR, f);
        std::fs::copy(&from, &tmp)
            .and_then(|_| crate::util::sync_path(&tmp))
            .and_then(|_| std::fs::rename(&tmp, format!("{}/{}", ASSET_DIR, f)))
            .map_err(|e| format!("cannot install {}: {}", f, e))?;
    }
    let tmp = format!("{}.new", BIN);
    std::fs::copy(&new_bin, &tmp).map_err(|e| format!("cannot write {}: {}", tmp, e))?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("{}: {}", tmp, e))?;
    }
    crate::util::sync_path(&tmp).map_err(|e| format!("{}: {}", tmp, e))?;
    std::fs::rename(&tmp, BIN).map_err(|e| format!("cannot put {} in place: {}", BIN, e))?;
    std::fs::write(BIN_VER_FILE, version)
        .map_err(|e| format!("cannot write {}: {}", BIN_VER_FILE, e))?;
    Ok(())
}

pub fn running() -> bool {
    run("systemctl", &["is-active", "--quiet", SERVICE], QUICK).0
}

pub fn applied_ver() -> String {
    std::fs::read_to_string(VER_FILE)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// The panel asked for a repair: the next deploy checks the Xray binary again (and reinstalls a
/// missing or broken one right away), writes the service again and restarts Xray.
pub fn repair_prep() -> Result<(), String> {
    state_dir()?;
    std::fs::write(FORCE_FILE, "1").map_err(|e| format!("cannot write {}: {}", FORCE_FILE, e))?;
    *last_fail().lock().unwrap_or_else(|e| e.into_inner()) = None;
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
    if let Err(e) = loopback_guard(None) {
        errs.push(e);
    }
    if let Err(e) = cdn_guard(&Value::Null) {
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

/// Keep Xray in step with the config (None = remove it). `panel` = (url, id, token) of the agent, for
/// downloading Xray-core through the panel. Blocking.
pub fn deploy(
    cfg: Option<(&XrayCfg, &str)>,
    panel: Option<(&str, &str, &str)>,
) -> Result<(), String> {
    let _api = api_lock();
    let old_domains = cert_domains_on_disk();
    let Some((c, ver)) = cfg else {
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
    install(&c.version, panel)?;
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
    // 3.72: only users came or went (nothing else of the config changed): done live with Xray's API, nobody else is
    // disconnected (a restart dropped every user's connections); a revoked user's new connections and mux streams are
    // refused at once by a routing rule
    let old: Value = old_text
        .as_deref()
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or(Value::Null);
    let live = changed
        && !partial
        && running()
        && !std::path::Path::new(FORCE_FILE).exists()
        && std::fs::read_to_string(UNIT).is_ok()
        && same_but_users(&old, &config);
    let mut hot = false;
    if live {
        let (add, gone) = user_diff(&old, &config);
        match apply_users(&add, &gone) {
            Ok(()) => {
                hot = true;
                note_revoked(&gone, &config);
                // users the connection limit holds out stay out, also when their client was just added again
                reblock(&add);
            }
            Err(e) => eprintln!(
                "xray: the users could not be changed live ({}): Xray restarts instead",
                e
            ),
        }
    }
    if changed {
        let tmp = format!("{}/config.new.json", CONF_DIR);
        std::fs::rename(&tmp, CONF_FILE)
            .map_err(|e| format!("cannot put {} in place: {}", CONF_FILE, e))?;
    }
    let unit = format!(
        "# written by kanki-panel\n[Unit]\nDescription=Kanki Xray\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nEnvironment=XRAY_LOCATION_ASSET={}\nExecStart={} run -c {}\nRestart=always\nRestartSec=3\nLimitNOFILE=1048576\nAmbientCapabilities=CAP_NET_BIND_SERVICE\n\n[Install]\nWantedBy=multi-user.target\n",
        ASSET_DIR, BIN, CONF_FILE
    );
    let forced = std::path::Path::new(FORCE_FILE).exists();
    let unit_changed = std::fs::read_to_string(UNIT)
        .map(|t| t != unit)
        .unwrap_or(true);
    if unit_changed || forced {
        std::fs::write(UNIT, &unit).map_err(|e| format!("cannot write {}: {}", UNIT, e))?;
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", "-q", SERVICE])?;
    }
    let active = running();
    if (changed && !hot) || unit_changed || forced || !active {
        // the traffic not read yet would be lost with the restart
        if let Err(e) = collect() {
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
    loopback_guard(Some(&c.config))?;
    cdn_guard(&c.config)?;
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

/// The certbot domains of the config this server runs now (before a new one is written)
const LO_CHAIN: &str = "KANKI-XRAY-LO";

/// The loopback ports the config itself needs: fallback targets ("80", "127.0.0.1:2002"), outbounds to a
/// local proxy, and DNS (53)
fn loopback_ports(config: &Value) -> Vec<u16> {
    let local = |h: &str| {
        matches!(
            h.trim_matches(|c| c == '[' || c == ']'),
            "127.0.0.1" | "localhost" | "::1" | ""
        )
    };
    let mut v = vec![53u16];
    for ib in config["inbounds"].as_array().into_iter().flatten() {
        for f in ib["settings"]["fallbacks"].as_array().into_iter().flatten() {
            match &f["dest"] {
                Value::Number(n) => v.extend(n.as_u64().and_then(|p| u16::try_from(p).ok())),
                Value::String(d) => {
                    if let Some((h, p)) = d.rsplit_once(':') {
                        if local(h) {
                            v.extend(p.parse::<u16>().ok());
                        }
                    } else {
                        v.extend(d.parse::<u16>().ok());
                    }
                }
                _ => {}
            }
        }
    }
    for o in config["outbounds"].as_array().into_iter().flatten() {
        for srv in o["settings"]["servers"]
            .as_array()
            .into_iter()
            .chain(o["settings"]["vnext"].as_array())
            .flatten()
        {
            if srv["address"].as_str().map(local).unwrap_or(false) {
                v.extend(srv["port"].as_u64().and_then(|p| u16::try_from(p).ok()));
            }
        }
    }
    // a local DNS server ("127.0.0.1:5353", "https://localhost:8053/dns-query", {address, port}) and a
    // freedom outbound that redirects to a local port
    let host_port = |a: &str| -> Option<u16> {
        let rest = a.split_once("://").map(|x| x.1).unwrap_or(a);
        let hp = rest.split('/').next().unwrap_or("");
        let (h, p) = hp.rsplit_once(':')?;
        if !local(h) {
            return None;
        }
        p.parse::<u16>().ok()
    };
    for d in config["dns"]["servers"].as_array().into_iter().flatten() {
        match d {
            Value::String(a) => v.extend(host_port(a)),
            Value::Object(_) => {
                let a = d["address"].as_str().unwrap_or("");
                if let Some(p) = d["port"].as_u64().and_then(|p| u16::try_from(p).ok()) {
                    if local(
                        a.split_once("://")
                            .map(|x| x.1)
                            .unwrap_or(a)
                            .split('/')
                            .next()
                            .unwrap_or(""),
                    ) {
                        v.push(p);
                    }
                }
                v.extend(host_port(a));
            }
            _ => {}
        }
    }
    for o in config["outbounds"].as_array().into_iter().flatten() {
        v.extend(o["settings"]["redirect"].as_str().and_then(host_port));
    }
    v.retain(|p| *p > 0 && *p != API_PORT);
    v.sort();
    v.dedup();
    v
}

/// What the loopback guard of one tool holds: (tool, destinations). 3.85: the unspecified addresses too
/// (a connection to 0.0.0.0 or :: reaches this server's own services).
const LO_DESTS: [(&str, &[&str]); 2] = [
    ("iptables", &["127.0.0.0/8", "0.0.0.0/8"]),
    ("ip6tables", &["::1/128", "::/128"]),
];

/// The rules of the guard chain: the ports the config needs, then REJECT
fn lo_chain_rules(ports: &[u16]) -> Vec<Vec<String>> {
    let mut v = vec![];
    for p in ports {
        for proto in ["tcp", "udp"] {
            v.push(vec![
                "-A".into(),
                LO_CHAIN.into(),
                "-p".into(),
                proto.into(),
                "--dport".into(),
                p.to_string(),
                "-j".into(),
                "RETURN".into(),
            ]);
        }
    }
    v.push(vec![
        "-A".into(),
        LO_CHAIN.into(),
        "-j".into(),
        "REJECT".into(),
    ]);
    v
}

/// The OUTPUT match that sends the Xray service's new loopback connections to the guard chain
fn lo_match(dest: &str) -> Vec<String> {
    [
        "-o",
        "lo",
        "-d",
        dest,
        "-m",
        "cgroup",
        "--path",
        "system.slice/kanki-xray.service",
        "-m",
        "conntrack",
        "--ctstate",
        "NEW",
        "-j",
        LO_CHAIN,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// `iptables -w <args>`
fn ipt(t: &str, args: &[String]) -> (bool, String) {
    let mut a: Vec<&str> = vec!["-w"];
    a.extend(args.iter().map(String::as_str));
    run(t, &a, QUICK)
}

fn with(head: &[&str], rest: &[String]) -> Vec<String> {
    head.iter()
        .map(|s| s.to_string())
        .chain(rest.iter().cloned())
        .collect()
}

/// Removes every OUTPUT jump to the guard chain, then the chain
fn lo_drop(t: &str) -> Result<(), String> {
    for (tool, dests) in LO_DESTS {
        if tool != t {
            continue;
        }
        for d in dests {
            let m = lo_match(d);
            while ipt(t, &with(&["-C", "OUTPUT"], &m)).0 {
                let (ok, out) = ipt(t, &with(&["-D", "OUTPUT"], &m));
                if !ok {
                    return Err(format!("{} -D OUTPUT: {}", t, last_line(&out)));
                }
            }
        }
    }
    if ipt(t, &with(&["-S", LO_CHAIN], &[])).0 {
        for a in [["-F", LO_CHAIN], ["-X", LO_CHAIN]] {
            let (ok, out) = ipt(t, &with(&a, &[]));
            if !ok {
                return Err(format!("{} {} {}: {}", t, a[0], LO_CHAIN, last_line(&out)));
            }
        }
    }
    Ok(())
}

/// Xray must not open connections to this server's own loopback (its control API has no password; the
/// panel and the other local services listen there) except to the ports its own config needs. A domain
/// that resolves to 127.0.0.1 gets past routing rules, so this is done by the kernel for the Xray service
/// only (its cgroup). Without iptables' cgroup match it stays with the routing rules. Blocking.
fn loopback_guard(config: Option<&Value>) -> Result<(), String> {
    static WARNED: std::sync::Once = std::sync::Once::new();
    let mut errs = vec![];
    for (t, dests) in LO_DESTS {
        if !run(t, &["-V"], QUICK).0 {
            continue;
        }
        let Some(cfg) = config else {
            if let Err(e) = lo_drop(t) {
                errs.push(e);
            }
            continue;
        };
        // the chain: made when missing, filled anew
        if !ipt(t, &with(&["-S", LO_CHAIN], &[])).0 {
            let (ok, out) = ipt(t, &with(&["-N", LO_CHAIN], &[]));
            if !ok {
                errs.push(format!("{} -N {}: {}", t, LO_CHAIN, last_line(&out)));
                continue;
            }
        }
        let (ok, out) = ipt(t, &with(&["-F", LO_CHAIN], &[]));
        if !ok {
            errs.push(format!("{} -F {}: {}", t, LO_CHAIN, last_line(&out)));
            continue;
        }
        if let Some(e) = lo_chain_rules(&loopback_ports(cfg)).iter().find_map(|r| {
            let (ok, out) = ipt(t, r);
            (!ok).then(|| format!("{} {}: {}", t, r.join(" "), last_line(&out)))
        }) {
            errs.push(e);
            continue;
        }
        // the kernel ties the rule to the service's cgroup of that moment, and a restart makes a new one:
        // the jump is always put in again
        for d in dests {
            let m = lo_match(d);
            while ipt(t, &with(&["-C", "OUTPUT"], &m)).0 {
                let (ok, out) = ipt(t, &with(&["-D", "OUTPUT"], &m));
                if !ok {
                    errs.push(format!("{} -D OUTPUT: {}", t, last_line(&out)));
                    break;
                }
            }
            let (ok, out) = ipt(t, &with(&["-I", "OUTPUT"], &m));
            if !ok {
                // no cgroup match here (or Xray is not running): nothing is blocked by the kernel, the
                // routing rules stay
                if let Err(e) = lo_drop(t) {
                    errs.push(e);
                }
                WARNED.call_once(|| eprintln!("xray: the kernel loopback guard is not available ({}); the routing rules still block 127.0.0.1", last_line(&out)));
                break;
            }
        }
    }
    *guard_pid().lock().unwrap_or_else(|e| e.into_inner()) = if config.is_some() {
        xray_pid()
    } else {
        String::new()
    };
    if errs.is_empty() {
        Ok(())
    } else {
        Err(format!("the loopback guard: {}", errs.join("; ")))
    }
}

/// the Xray process the loopback guard was last set for
fn guard_pid() -> &'static Mutex<String> {
    static P: std::sync::OnceLock<Mutex<String>> = std::sync::OnceLock::new();
    P.get_or_init(|| Mutex::new(String::new()))
}

fn xray_pid() -> String {
    let (ok, out) = run(
        "systemctl",
        &["show", "-p", "MainPID", "--value", SERVICE],
        QUICK,
    );
    if ok {
        out.trim().to_string()
    } else {
        String::new()
    }
}

/// Xray was restarted by systemd (a crash) since the guard was set: set it again for the new process
fn heal_loopback_guard(conf: &Value) {
    let pid = xray_pid();
    if pid.is_empty() || pid == "0" || conf.is_null() {
        return;
    }
    let last = guard_pid()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if pid != last {
        if let Err(e) = loopback_guard(Some(conf)) {
            eprintln!("xray: {}", e);
        }
    }
}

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

/// Traffic counted since this process started: user id -> bytes, inbound tag -> bytes
#[derive(Default)]
struct Counters {
    run: String,
    users: HashMap<i64, u64>,
    inbounds: HashMap<String, u64>,
    online: Vec<i64>,
}

fn counters() -> &'static Mutex<Counters> {
    static C: std::sync::OnceLock<Mutex<Counters>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        Mutex::new(Counters {
            run: crate::util::rand_token(8),
            ..Default::default()
        })
    })
}

/// Read (and reset) Xray's counters into ours. Blocking; the counters are locked only to add what was read.
fn collect() -> Result<(), String> {
    if !std::path::Path::new(BIN).exists() {
        return Ok(());
    }
    let (ok, out) = api("statsquery", &["-reset"]);
    if !ok {
        return Err(format!("statsquery: {}", last_line(&out)));
    }
    let v: Value = serde_json::from_str(&out).map_err(|e| format!("statsquery answered: {}", e))?;
    let mut users: HashMap<i64, u64> = HashMap::new();
    let mut inbounds: HashMap<String, u64> = HashMap::new();
    let mut online = vec![];
    for s in v["stat"].as_array().into_iter().flatten() {
        let name = s["name"].as_str().unwrap_or("");
        let val = s["value"]
            .as_u64()
            .or_else(|| s["value"].as_str().and_then(|x| x.parse().ok()))
            .unwrap_or(0);
        if val == 0 {
            continue;
        }
        let parts: Vec<&str> = name.split(">>>").collect();
        match parts.as_slice() {
            ["user", email, "traffic", _] => {
                if let Some(id) = email.strip_prefix('u').and_then(|x| x.parse::<i64>().ok()) {
                    let e = users.entry(id).or_default();
                    *e = e.saturating_add(val);
                    if !online.contains(&id) {
                        online.push(id);
                    }
                }
            }
            ["inbound", tag, "traffic", _] if *tag != "api" => {
                let e = inbounds.entry(tag.to_string()).or_default();
                *e = e.saturating_add(val);
            }
            _ => {}
        }
    }
    let mut c = counters().lock().unwrap_or_else(|e| e.into_inner());
    for (k, v) in users {
        let e = c.users.entry(k).or_default();
        *e = e.saturating_add(v);
    }
    for (k, v) in inbounds {
        let e = c.inbounds.entry(k).or_default();
        *e = e.saturating_add(v);
    }
    c.online = online;
    Ok(())
}

/// The config with every inbound's clients taken out (what must be equal for a live user change)
fn without_clients(v: &Value) -> Value {
    let mut v = v.clone();
    for ib in v["inbounds"].as_array_mut().into_iter().flatten() {
        if let Some(s) = ib["settings"].as_object_mut() {
            s.remove("clients");
        }
    }
    v
}

/// Do two configs differ only in their inbounds' clients (and are both real configs)?
fn same_but_users(old: &Value, new: &Value) -> bool {
    old["inbounds"].is_array()
        && new["inbounds"].is_array()
        && without_clients(old) == without_clients(new)
}

/// One user of one inbound: (inbound tag, protocol, email, the client object)
type Client = (String, String, String, Value);

fn clients(v: &Value) -> Vec<Client> {
    let mut out = vec![];
    for ib in v["inbounds"].as_array().into_iter().flatten() {
        let (tag, proto) = (
            ib["tag"].as_str().unwrap_or(""),
            ib["protocol"].as_str().unwrap_or(""),
        );
        for c in ib["settings"]["clients"].as_array().into_iter().flatten() {
            if let (false, Some(e)) = (tag.is_empty(), c["email"].as_str()) {
                out.push((tag.to_string(), proto.to_string(), e.to_string(), c.clone()));
            }
        }
    }
    out
}

/// (to add, to remove): a user whose client changed (a new code: new keys) is removed and added again
fn user_diff(old: &Value, new: &Value) -> (Vec<Client>, Vec<Client>) {
    let (o, n) = (clients(old), clients(new));
    let add = n.iter().filter(|x| !o.contains(x)).cloned().collect();
    let gone = o.iter().filter(|x| !n.contains(x)).cloned().collect();
    (add, gone)
}

/// Xray's answer to a removal: a user that is not there (already out by the connection limit) is fine
fn rmu_ok(ok: bool, out: &str) -> bool {
    ok || out.to_ascii_lowercase().contains("not found")
}

/// Removes and adds users in the running Xray. 3.85: a removal that fails (other than «not there») is an error
/// like a failed add: the caller restarts Xray instead, so a revoked user never stays in. Blocking.
fn apply_users(add: &[Client], gone: &[Client]) -> Result<(), String> {
    for (tag, _, email, _) in gone {
        let t = format!("-tag={}", tag);
        let (ok, out) = api("rmu", &[&t, email]);
        if !rmu_ok(ok, &out) {
            return Err(format!(
                "remove {} from {}: {}",
                email,
                tag,
                last_line(&out)
            ));
        }
    }
    if add.is_empty() {
        return Ok(());
    }
    let body = json!({ "inbounds": add.iter().map(|(tag, proto, _, c)| json!({ "tag": tag, "protocol": proto, "settings": { "clients": [c] } })).collect::<Vec<_>>() });
    let tmp = write_req("hot-adu.json", &body)?;
    let (ok, out) = api("adu", &[&tmp]);
    remove_logged(&tmp);
    if ok {
        Ok(())
    } else {
        Err(format!("adu: {}", last_line(&out)))
    }
}

/// Users revoked live (deleted, disabled, out of days or volume) while this Xray process runs: a routing rule
/// sends anything new of theirs to `block` (a new connection, a stream inside an open mux connection). A restart
/// clears it: the restarted Xray does not know them at all.
fn revoked() -> &'static Mutex<(std::collections::BTreeSet<String>, String)> {
    static R: std::sync::OnceLock<Mutex<(std::collections::BTreeSet<String>, String)>> =
        std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

/// The users of `gone` that are in no inbound of `now` any more are revoked (one re-keyed is not)
fn note_revoked(gone: &[Client], now: &Value) {
    let still: std::collections::HashSet<String> = clients(now).into_iter().map(|x| x.2).collect();
    let pid = xray_pid();
    {
        let mut r = revoked().lock().unwrap_or_else(|e| e.into_inner());
        if r.1 != pid {
            r.0.clear();
            r.1 = pid;
        }
        for (_, _, e, _) in gone {
            if !still.contains(e) {
                r.0.insert(e.clone());
            }
        }
        // a user that came back is not blocked any more
        r.0.retain(|e| !still.contains(e));
    }
    refresh_rules_locked();
}

/// The connection limit: the users it wants out, those taken out of the running Xray, and the Xray process that
/// was for
#[derive(Default)]
struct Blocked {
    want: std::collections::HashSet<i64>,
    out: std::collections::HashSet<i64>,
    pid: String,
}

fn blocked() -> &'static Mutex<Blocked> {
    static B: std::sync::OnceLock<Mutex<Blocked>> = std::sync::OnceLock::new();
    B.get_or_init(Default::default)
}

/// The inbounds of the running config that have user `id` (email "u<id>"): (tag, protocol, client)
fn user_inbounds(conf: &Value, id: i64) -> Vec<(String, String, Value)> {
    let email = format!("u{}", id);
    let mut v = vec![];
    for ib in conf["inbounds"].as_array().into_iter().flatten() {
        let tag = ib["tag"].as_str().unwrap_or("");
        for c in ib["settings"]["clients"].as_array().into_iter().flatten() {
            if !tag.is_empty() && c["email"].as_str() == Some(email.as_str()) {
                v.push((
                    tag.to_string(),
                    ib["protocol"].as_str().unwrap_or("").to_string(),
                    c.clone(),
                ));
            }
        }
    }
    v
}

/// The users of a live add that the connection limit holds out: «u<id>»
fn held_out(add: &[Client], out: &std::collections::HashSet<i64>) -> Vec<i64> {
    let mut v: Vec<i64> = add
        .iter()
        .filter_map(|c| c.2.strip_prefix('u')?.parse::<i64>().ok())
        .filter(|id| out.contains(id))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// 3.85: a live user change added back clients of users the connection limit holds out (a re-keyed one): they are
/// not out any more, so the limit takes them out again
fn reblock(add: &[Client]) {
    let want: Vec<i64> = {
        let mut b = blocked().lock().unwrap_or_else(|e| e.into_inner());
        for id in held_out(add, &b.out) {
            b.out.remove(&id);
        }
        b.want.iter().copied().collect()
    };
    set_blocked_locked(&want);
}

/// Connection limit: exactly these users are out of the running Xray (no new connection gets in), taken
/// out and put back with Xray's own API, so nobody else is disconnected. A restart of Xray brings every
/// user back from the config, so they are taken out again. Blocking.
pub fn set_blocked(want: &[i64]) {
    let _api = api_lock();
    set_blocked_locked(want);
}

fn set_blocked_locked(want: &[i64]) {
    let want: std::collections::HashSet<i64> = want.iter().copied().collect();
    blocked().lock().unwrap_or_else(|e| e.into_inner()).want = want.clone();
    if !std::path::Path::new(UNIT).exists() || !running() {
        return;
    }
    static WARNED: std::sync::Once = std::sync::Once::new();
    let conf = running_conf();
    let pid = xray_pid();
    // what to do, read under the lock; Xray's API is called without it
    let (take, give) = {
        let mut b = blocked().lock().unwrap_or_else(|e| e.into_inner());
        if b.pid != pid {
            b.out.clear();
            b.pid = pid.clone();
        }
        (
            want.difference(&b.out).copied().collect::<Vec<_>>(),
            b.out.difference(&want).copied().collect::<Vec<_>>(),
        )
    };
    let mut taken = vec![];
    for id in take {
        let mut ok = true;
        for (tag, _, _) in user_inbounds(&conf, id) {
            let (t, e) = (format!("-tag={}", tag), format!("u{}", id));
            let (r, out) = api("rmu", &[&t, &e]);
            if !rmu_ok(r, &out) {
                ok = false;
                WARNED.call_once(|| {
                    eprintln!(
                        "xray: the connection limit cannot take users out ({})",
                        last_line(&out)
                    )
                });
            }
        }
        if ok {
            taken.push(id);
        }
    }
    let mut back = vec![];
    for id in give {
        let ibs = user_inbounds(&conf, id);
        if ibs.is_empty() {
            back.push(id);
            continue;
        }
        let add = json!({ "inbounds": ibs.iter().map(|(tag, proto, c)| json!({ "tag": tag, "protocol": proto, "settings": { "clients": [c] } })).collect::<Vec<_>>() });
        match write_req("adu.json", &add) {
            Ok(tmp) => {
                let (ok, out) = api("adu", &[&tmp]);
                remove_logged(&tmp);
                if ok {
                    back.push(id);
                } else {
                    eprintln!(
                        "xray: the connection limit cannot let u{} back in: {}",
                        id,
                        last_line(&out)
                    );
                }
            }
            Err(e) => eprintln!("xray: {}", e),
        }
    }
    let mut b = blocked().lock().unwrap_or_else(|e| e.into_inner());
    if b.pid == pid {
        b.out.extend(taken);
        for id in back {
            b.out.remove(&id);
        }
    }
}

/// The addresses each user has open connections from now (Xray's online stats; connections from this
/// server itself, such as a tunnel, are not listed). None when this Xray cannot tell (older build). 3.85: every
/// call has a time limit, at most `ONLINE_MAX` users are asked, and the answer is kept `ONLINE_FOR`.
fn online_ips() -> Option<HashMap<i64, Vec<String>>> {
    const ONLINE_FOR: Duration = Duration::from_secs(20);
    const ONLINE_MAX: usize = 300;
    static CACHE: Mutex<Option<(std::time::Instant, Option<HashMap<i64, Vec<String>>>)>> =
        Mutex::new(None);
    if let Some((at, v)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < ONLINE_FOR {
            return v.clone();
        }
    }
    let (ok, out) = api("statsgetallonlineusers", &[]);
    let got = ok.then(|| {
        let started = std::time::Instant::now();
        let mut m = HashMap::new();
        for id in online_users(&out).into_iter().take(ONLINE_MAX) {
            // the whole round never takes longer than the cache lasts
            if started.elapsed() > ONLINE_FOR {
                break;
            }
            let e = format!("u{}", id);
            let (ok, out) = api("statsonlineiplist", &["-email", &e]);
            if !ok {
                continue;
            }
            let ips = online_ip_list(&out);
            if !ips.is_empty() {
                m.insert(id, ips);
            }
        }
        m
    });
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((std::time::Instant::now(), got.clone()));
    got
}

/// The addresses in a `statsonlineiplist` answer (IPv6 comes as "[2001:db8::1]"). 3.85: a CDN edge is never a
/// device (many users share one, and one phone moves between them): such addresses are left out.
fn online_ip_list(out: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(out).unwrap_or(Value::Null);
    v["ips"]
        .as_object()
        .map(|o| {
            o.keys()
                .map(|k| k.trim_matches(|c| c == '[' || c == ']').to_string())
                .filter(|k| k.parse::<std::net::IpAddr>().is_ok() && !cdn_edge(k))
                .collect()
        })
        .unwrap_or_default()
}

/// Cloudflare's addresses (https://www.cloudflare.com/ips/): the only ones that reach a CDN-only port
const CDN_V4: &[&str] = &[
    "173.245.48.0/20",
    "103.21.244.0/22",
    "103.22.200.0/22",
    "103.31.4.0/22",
    "141.101.64.0/18",
    "108.162.192.0/18",
    "190.93.240.0/20",
    "188.114.96.0/20",
    "197.234.240.0/22",
    "198.41.128.0/17",
    "162.158.0.0/15",
    "104.16.0.0/13",
    "104.24.0.0/14",
    "172.64.0.0/13",
    "131.0.72.0/22",
];
const CDN_V6: &[&str] = &[
    "2400:cb00::/32",
    "2606:4700::/32",
    "2803:f800::/32",
    "2405:b500::/32",
    "2405:8100::/32",
    "2a06:98c0::/29",
    "2c0f:f248::/32",
];

pub(crate) fn cdn_edge(ip: &str) -> bool {
    CDN_V4
        .iter()
        .chain(CDN_V6)
        .any(|c| crate::util::in_cidr(ip, c))
}

const CDN_CHAIN: &str = "KANKI-XRAY-CDN";

/// The TCP ports of inbounds that trust the CDN's header for the user's address (`trustedXForwardedFor`): only
/// the CDN may reach them, or anyone could write that header and pass for any address
fn cdn_ports(config: &Value) -> Vec<u16> {
    let mut v: Vec<u16> = config["inbounds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|ib| {
            ib["streamSettings"]["sockopt"]["trustedXForwardedFor"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        })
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
        })
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The CDN chain for one tool, as `iptables -S` prints it: each CDN-only port takes the CDN's addresses
/// (RETURN: the rest of the firewall decides) and drops every other one
fn cdn_chain_rules(ports: &[u16], v6: bool) -> Vec<String> {
    let mut v = vec![format!("-N {}", CDN_CHAIN)];
    for p in ports {
        for net in if v6 { CDN_V6 } else { CDN_V4 } {
            v.push(format!(
                "-A {} -s {} -p tcp -m tcp --dport {} -j RETURN",
                CDN_CHAIN, net, p
            ));
        }
        v.push(format!(
            "-A {} -p tcp -m tcp --dport {} -j DROP",
            CDN_CHAIN, p
        ));
    }
    v
}

/// 3.85: the ports of inbounds that trust the CDN's header take connections only from the CDN (a chain of its
/// own ahead of the firewall); no such inbound, no chain
fn cdn_guard(config: &Value) -> Result<(), String> {
    let ports = cdn_ports(config);
    let every: &[crate::isolate::Jump] = &[&[]];
    let mut errs = vec![];
    for (t, v6) in [("iptables", false), ("ip6tables", true)] {
        if !run(t, &["-V"], QUICK).0 {
            continue;
        }
        let r = if ports.is_empty() {
            crate::isolate::remove_chain(t, "INPUT", CDN_CHAIN, every)
        } else {
            crate::isolate::ensure_chain(t, "INPUT", CDN_CHAIN, &cdn_chain_rules(&ports, v6), every)
                .and_then(|_| crate::isolate::top_jumps(t, "INPUT", CDN_CHAIN, every))
        };
        if let Err(e) = r {
            errs.push(e);
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(format!("the CDN-only ports: {}", errs.join("; ")))
    }
}

/// user ids in `statsgetallonlineusers` ("user>>>u7>>>online")
fn online_users(out: &str) -> Vec<i64> {
    let v: Value = serde_json::from_str(out).unwrap_or(Value::Null);
    let mut ids: Vec<i64> = v["users"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .filter_map(|n| {
            n.strip_prefix("user>>>u")?
                .strip_suffix(">>>online")?
                .parse()
                .ok()
        })
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Connection limit: extra devices of a user on this server, dropped by address (user, source IP) with a
/// routing rule put in front of the config's own rules, live (Xray's routing API; nobody is disconnected).
/// A restart of Xray loads the config's rules alone, so they are put in again. Blocking.
/// The extra devices dropped now (kept for `refresh_rules`)
fn ip_drop() -> &'static Mutex<Vec<(i64, String)>> {
    static D: std::sync::OnceLock<Mutex<Vec<(i64, String)>>> = std::sync::OnceLock::new();
    D.get_or_init(Default::default)
}

pub fn set_ip_blocks(list: &[(i64, String)]) {
    let mut want: Vec<(i64, String)> = list
        .iter()
        .filter(|(_, ip)| ip.parse::<std::net::IpAddr>().is_ok())
        .cloned()
        .collect();
    want.sort();
    *ip_drop().lock().unwrap_or_else(|e| e.into_inner()) = want;
    let _api = api_lock();
    refresh_rules_locked();
}

/// Loads the routing rules of the connection limit (dropped devices) and of the revoked users in front of the
/// config's own rules, live. Blocking; the caller holds `api_lock`.
fn refresh_rules_locked() {
    if !std::path::Path::new(UNIT).exists() || !running() {
        return;
    }
    static LAST: Mutex<(Vec<(i64, String)>, Vec<String>, String)> =
        Mutex::new((Vec::new(), Vec::new(), String::new()));
    static WARNED: std::sync::Once = std::sync::Once::new();
    let want = ip_drop().lock().unwrap_or_else(|e| e.into_inner()).clone();
    let pid = xray_pid();
    let gone: Vec<String> = {
        let r = revoked().lock().unwrap_or_else(|e| e.into_inner());
        if r.1 == pid {
            r.0.iter().cloned().collect()
        } else {
            vec![]
        }
    };
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        // after a restart the config's rules are loaded without ours
        let fresh = last.2 != pid;
        if (last.0 == want && last.1 == gone && !fresh)
            || (want.is_empty() && gone.is_empty() && fresh)
        {
            last.2 = pid;
            return;
        }
    }
    let routing = with_blocks(&running_conf()["routing"], &want, &gone);
    let ok = match write_req("rules.json", &json!({ "routing": routing })) {
        Ok(tmp) => {
            let (r, out) = api("adrules", &[&tmp]);
            remove_logged(&tmp);
            if !r {
                WARNED.call_once(|| {
                    eprintln!(
                        "xray: the connection limit cannot drop extra devices ({})",
                        last_line(&out)
                    )
                });
            }
            r
        }
        Err(e) => {
            eprintln!("xray: {}", e);
            false
        }
    };
    if ok {
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = (want, gone, pid);
    }
}

/// The config's routing with a rule for each dropped (user, address) in front (all of them are loaded
/// again at once: Xray replaces the whole list)
fn with_blocks(routing: &Value, list: &[(i64, String)], revoked: &[String]) -> Value {
    let mut r = if routing.is_object() {
        routing.clone()
    } else {
        json!({})
    };
    let mut rules: Vec<Value> = vec![];
    // 3.72: revoked users first: nothing new of theirs leaves this server
    if !revoked.is_empty() {
        rules.push(json!({ "type": "field", "ruleTag": "krevoked", "user": revoked, "outboundTag": "block" }));
    }
    rules.extend(list.iter().map(|(id, ip)| json!({ "type": "field", "ruleTag": format!("klimit-{}-{}", id, ip), "user": [format!("u{}", id)], "source": [ip], "outboundTag": "block" })));
    rules.extend(routing["rules"].as_array().cloned().unwrap_or_default());
    r["rules"] = json!(rules);
    r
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

/// What the agent reports about Xray on this server (Null = not installed here). Blocking.
pub fn status() -> Value {
    if !std::path::Path::new(UNIT).exists() {
        return Value::Null;
    }
    let active = running();
    if active {
        if let Err(e) = collect() {
            eprintln!("xray: {}", e);
        }
    }
    // 3.85: the counters are copied and let go at once; nothing below runs with them locked
    let (run_id, users, inbounds, online) = {
        let c = counters().lock().unwrap_or_else(|e| e.into_inner());
        let users: serde_json::Map<String, Value> = c
            .users
            .iter()
            .map(|(k, v)| (k.to_string(), json!([v])))
            .collect();
        (c.run.clone(), users, c.inbounds.clone(), c.online.clone())
    };
    let conf = running_conf();
    if active {
        heal_loopback_guard(&conf);
    }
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
    let mut st = json!({
        "active": active, "run": run_id, "users": users, "inbounds": inbounds, "online": online,
        "ver": applied_ver(), "core": std::fs::read_to_string(BIN_VER_FILE).unwrap_or_default().trim(),
        "certs": certs, "cert_errors": errors,
        // inbound ports that another program holds
        "taken": crate::certbot::taken_json(&crate::certbot::taken_cached(&inbound_ports(&conf), SERVICE)),
    });
    // devices of each user by address (a config copied to several devices is several connections)
    if active {
        if let Some(ips) = online_ips() {
            st["online_ips"] = json!(ips
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect::<HashMap<String, Vec<String>>>());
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
mod loopback_tests {
    #[test]
    fn reads_who_is_online_and_puts_blocks_first() {
        let out = r#"{ "users": ["user>>>u7>>>online", "user>>>u12>>>online", "user>>>x>>>online", "user>>>u7>>>online"] }"#;
        assert_eq!(super::online_users(out), vec![7, 12]);
        let routing = serde_json::json!({ "domainStrategy": "AsIs", "rules": [{ "type": "field", "ip": ["127.0.0.0/8"], "outboundTag": "block" }] });
        let r = super::with_blocks(&routing, &[(7, "5.6.7.8".to_string())], &[]);
        let rules = r["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["user"][0], "u7");
        assert_eq!(rules[0]["source"][0], "5.6.7.8");
        assert_eq!(rules[1]["ip"][0], "127.0.0.0/8");
        assert_eq!(r["domainStrategy"], "AsIs");
    }

    /// 3.72: a change of users alone is done live (removed and added through the API, revoked users blocked by a
    /// routing rule in front); any other change of the config still restarts Xray
    #[test]
    fn users_alone_change_live_and_revoked_ones_are_blocked_first() {
        let base = serde_json::json!({ "log": {"loglevel": "warning"}, "inbounds": [
            { "tag": "vless-1", "protocol": "vless", "port": 443, "settings": { "clients": [{ "id": "a", "email": "u7" }, { "id": "b", "email": "u8" }], "decryption": "none" } },
            { "tag": "ss-1", "protocol": "shadowsocks", "port": 8388, "settings": { "clients": [{ "password": "p", "email": "u7" }] } }
        ], "routing": { "rules": [{ "type": "field", "ip": ["127.0.0.0/8"], "outboundTag": "block" }] } });
        // u7 gone, u9 new, u8 re-keyed
        let mut next = base.clone();
        next["inbounds"][0]["settings"]["clients"] =
            serde_json::json!([{ "id": "c", "email": "u8" }, { "id": "d", "email": "u9" }]);
        next["inbounds"][1]["settings"]["clients"] = serde_json::json!([]);
        assert!(super::same_but_users(&base, &next));
        let (add, gone) = super::user_diff(&base, &next);
        let names = |l: &[super::Client]| {
            let mut v: Vec<String> = l.iter().map(|x| format!("{}/{}", x.0, x.2)).collect();
            v.sort();
            v
        };
        assert_eq!(names(&add), vec!["vless-1/u8", "vless-1/u9"]);
        assert_eq!(names(&gone), vec!["ss-1/u7", "vless-1/u7", "vless-1/u8"]);
        // a port, a setting or an inbound changed: not live
        let mut port = next.clone();
        port["inbounds"][0]["port"] = serde_json::json!(444);
        assert!(!super::same_but_users(&base, &port));
        let mut lvl = next.clone();
        lvl["log"]["loglevel"] = serde_json::json!("debug");
        assert!(!super::same_but_users(&base, &lvl));
        assert!(!super::same_but_users(&serde_json::Value::Null, &next));
        // the revoked rule comes first, then the dropped devices, then the config's own rules
        let r = super::with_blocks(
            &base["routing"],
            &[(8, "5.6.7.8".to_string())],
            &["u7".to_string()],
        );
        let rules = r["rules"].as_array().unwrap();
        assert_eq!(
            (
                rules[0]["ruleTag"].as_str(),
                rules[0]["user"][0].as_str(),
                rules[0]["outboundTag"].as_str()
            ),
            (Some("krevoked"), Some("u7"), Some("block"))
        );
        assert_eq!(rules[1]["user"][0], "u8");
        assert_eq!(rules[2]["ip"][0], "127.0.0.0/8");
    }

    /// 3.85: a removal Xray refused is an error (Xray restarts instead), «not found» is not; users the connection
    /// limit holds out are taken out again when a live change added their client back
    #[test]
    fn a_failed_removal_is_an_error_and_held_out_users_stay_out() {
        assert!(super::rmu_ok(true, ""));
        assert!(super::rmu_ok(false, "rpc error: user u7 not found"));
        assert!(!super::rmu_ok(false, "rpc error: connection refused"));
        let c = |e: &str| {
            (
                "vless-1".to_string(),
                "vless".to_string(),
                e.to_string(),
                serde_json::json!({ "email": e }),
            )
        };
        let out: std::collections::HashSet<i64> = [8, 9].into_iter().collect();
        assert_eq!(
            super::held_out(&[c("u8"), c("u10"), c("x9"), c("u8")], &out),
            vec![8]
        );
        assert!(super::held_out(&[c("u10")], &out).is_empty());
    }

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
    fn the_loopback_guard_lets_through_only_what_the_config_needs() {
        let r = super::lo_chain_rules(&[53, 2002]);
        assert_eq!(r.len(), 5);
        assert_eq!(
            r[0].join(" "),
            "-A KANKI-XRAY-LO -p tcp --dport 53 -j RETURN"
        );
        assert_eq!(
            r.last().map(|x| x.join(" ")),
            Some("-A KANKI-XRAY-LO -j REJECT".to_string())
        );
        // 0.0.0.0 and :: reach this server too
        let all: Vec<&str> = super::LO_DESTS
            .iter()
            .flat_map(|(_, d)| d.iter().copied())
            .collect();
        for d in ["127.0.0.0/8", "0.0.0.0/8", "::1/128", "::/128"] {
            assert!(all.contains(&d), "{}", d);
        }
        assert!(super::lo_match("::/128")
            .join(" ")
            .contains("--path system.slice/kanki-xray.service"));
    }

    /// 3.85: an inbound that trusts the CDN's header is reachable from the CDN only; the others are not touched
    #[test]
    fn only_the_cdn_reaches_an_inbound_that_trusts_its_header() {
        let c = serde_json::json!({ "inbounds": [
            { "port": 2053, "streamSettings": { "network": "ws", "sockopt": { "trustedXForwardedFor": ["CF-Connecting-IP"] } } },
            { "port": 443, "streamSettings": { "network": "tcp", "security": "reality" } },
            { "port": 8080, "listen": "127.0.0.1", "streamSettings": { "sockopt": { "trustedXForwardedFor": ["CF-Connecting-IP"] } } },
            { "port": 2083, "streamSettings": { "sockopt": { "trustedXForwardedFor": [] } } }
        ] });
        assert_eq!(super::cdn_ports(&c), vec![2053]);
        let r = super::cdn_chain_rules(&[2053], false);
        assert_eq!(r[0], "-N KANKI-XRAY-CDN");
        assert!(r.contains(
            &"-A KANKI-XRAY-CDN -s 173.245.48.0/20 -p tcp -m tcp --dport 2053 -j RETURN"
                .to_string()
        ));
        assert_eq!(
            r.last().map(String::as_str),
            Some("-A KANKI-XRAY-CDN -p tcp -m tcp --dport 2053 -j DROP")
        );
        assert!(super::cdn_chain_rules(&[2053], true)
            .iter()
            .any(|x| x.contains("2606:4700::/32")));
        assert!(super::cdn_ports(&serde_json::Value::Null).is_empty());
        // the CDN's edges are not devices
        assert!(
            super::cdn_edge("104.16.1.1")
                && super::cdn_edge("2606:4700::1")
                && !super::cdn_edge("5.6.7.8")
        );
    }

    #[test]
    fn the_online_ip_list_keeps_only_addresses() {
        let out =
            r#"{ "ips": { "1.2.3.4": 1, "[2001:db8::1]": 2, "not-an-ip": 3, "172.64.1.2": 4 } }"#;
        let mut v = super::online_ip_list(out);
        v.sort();
        assert_eq!(v, vec!["1.2.3.4", "2001:db8::1"]);
        assert!(super::online_ip_list("garbage").is_empty());
    }

    #[test]
    fn finds_the_inbounds_of_a_user() {
        let c = serde_json::json!({ "inbounds": [
            { "tag": "vless-1", "protocol": "vless", "settings": { "clients": [{ "id": "a", "email": "u7" }, { "id": "b", "email": "u71" }] } },
            { "tag": "ss-1", "protocol": "shadowsocks", "settings": { "clients": [{ "password": "p", "email": "u7" }] } },
            { "tag": "api", "protocol": "dokodemo-door", "settings": {} }
        ] });
        let v = super::user_inbounds(&c, 7);
        assert_eq!(
            v.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
            vec!["vless-1", "ss-1"]
        );
        assert_eq!(v[0].2["id"], "a");
        assert!(super::user_inbounds(&c, 8).is_empty());
    }

    #[test]
    fn the_ports_the_config_needs_stay_open() {
        let c = serde_json::json!({
            "inbounds": [{ "settings": { "fallbacks": [{ "dest": 8080 }, { "dest": "127.0.0.1:2002" }, { "dest": "80" }, { "dest": "1.2.3.4:443" }, { "dest": 10085 }] } }],
            "outbounds": [{ "settings": { "servers": [{ "address": "127.0.0.1", "port": 1080 }, { "address": "8.8.8.8", "port": 9 }] } }, { "settings": { "redirect": "127.0.0.1:7000" } }],
            "dns": { "servers": ["1.1.1.1", "127.0.0.1:5353", "https://localhost:8053/dns-query", { "address": "127.0.0.1", "port": 5300 }, "https://dns.google/dns-query"] }
        });
        // the API port never, an outside address never
        assert_eq!(
            super::loopback_ports(&c),
            vec![53, 80, 1080, 2002, 5300, 5353, 7000, 8053, 8080]
        );
    }
}
