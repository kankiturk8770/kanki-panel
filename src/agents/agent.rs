//! The server agent (`kanki-panel tunnel-agent`): runs on every server next to its VPN part. Every 5 seconds it
//! reports to the panel (signed) and gets what this machine should run: Xray, the Iran subscription listener,
//! the firewall guard, the VPN part's setup and program updates. 4.0: tunnels are not run here any more; they
//! run in kanki-tunnel's own agent.

use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const ENV_FILE: &str = "/etc/kanki/tunnel.env";
/// The tunnel list an agent before 4.0 kept (removed at start)
const OLD_TUNNELS: &str = "/var/lib/kanki/tunnels.json";
/// TOFU pin of the panel's certificate for INSECURE installs (see `panel_client`)
pub const PIN_FILE: &str = "/etc/kanki/panel.pin";

/// The panel's addresses the panel itself named: its own and the CDN one(s) (`cdn.rs`), kept for when it
/// cannot be reached
const ALT_FILE: &str = "/etc/kanki/panel.alt";

/// 3.69: what this agent learned about signing, kept across restarts (a restart must not reopen the fallback):
/// `signed_ok` = the panel took a signed report (the bare token is never sent with a report again);
/// `panel_signs` = the panel signs its answers (from then on an unsigned or wrongly signed answer is refused,
/// and the token never goes in a body again)
const SIG_STATE: &str = "/var/lib/kanki/agent-sig.json";

#[derive(serde::Serialize, serde::Deserialize, Default, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct SigState {
    pub signed_ok: bool,
    pub panel_signs: bool,
}

fn sig_cell() -> &'static Mutex<Option<SigState>> {
    static S: Mutex<Option<SigState>> = Mutex::new(None);
    &S
}

/// What is kept at `path`: nothing learned yet when there is no file. One that does not read is no reason to trust more
/// than before: the panel is held to signing, and the token stays here.
fn kept_sig(path: &str) -> SigState {
    let e = match std::fs::read_to_string(path) {
        Ok(t) => match serde_json::from_str(&t) {
            Ok(s) => return s,
            Err(e) => e.to_string(),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return SigState::default(),
        Err(e) => e.to_string(),
    };
    eprintln!(
        "agent: {} does not read ({}): only signed answers are taken",
        path, e
    );
    SigState {
        signed_ok: true,
        panel_signs: true,
    }
}

pub fn sig_state() -> SigState {
    let mut g = sig_cell().lock().unwrap_or_else(|e| e.into_inner());
    *g.get_or_insert_with(|| kept_sig(SIG_STATE))
}

/// Moves the ratchet forward (never back) and keeps it on disk
fn raise_sig_state(f: impl Fn(&mut SigState)) {
    let mut g = sig_cell().lock().unwrap_or_else(|e| e.into_inner());
    let mut st = g.unwrap_or_else(|| kept_sig(SIG_STATE));
    let before = st;
    f(&mut st);
    st.signed_ok |= before.signed_ok;
    st.panel_signs |= before.panel_signs;
    *g = Some(st);
    if st != before {
        if let Err(e) =
            crate::util::write_private(SIG_STATE, &serde_json::to_string(&st).unwrap_or_default())
        {
            eprintln!("agent: {} could not be written: {}", SIG_STATE, e);
        }
    }
}

/// 3.69: the body and signature headers of a download request to the panel (`path`): `fields` plus the server id;
/// the token goes in the body only to a panel not yet known to sign its answers (an older one reads only that)
pub fn signed_body(
    id: &str,
    token: &str,
    path: &str,
    fields: Value,
) -> (Vec<u8>, Vec<(&'static str, String)>) {
    let mut b = if fields.is_object() {
        fields
    } else {
        json!({})
    };
    b["id"] = json!(id);
    if !sig_state().panel_signs {
        b["token"] = json!(token);
    }
    let raw = serde_json::to_vec(&b).unwrap_or_default();
    let headers = crate::sign::headers(token, "POST", path, &raw);
    (raw, headers)
}

/// 3.69: an answer of the panel to a signed request: a signed one must check out (and teaches the agent that the
/// panel signs); an unsigned one is taken only from a panel never seen signing
pub fn check_reply(
    token: &str,
    nonce: &str,
    h: &reqwest::header::HeaderMap,
    status: u16,
    body: &[u8],
) -> Result<(), String> {
    if crate::sign::reply_signed(h) {
        crate::sign::verify_reply(token, nonce, h, status, body, crate::util::now())
            .map_err(|r| format!("the panel's answer: {}", r.text()))?;
        if !sig_state().panel_signs {
            eprintln!("the panel signs its answers: unsigned ones are refused from now on");
            raise_sig_state(|s| s.panel_signs = true);
        }
        return Ok(());
    }
    if sig_state().panel_signs {
        return Err("the panel's answer is not signed (the panel signed before): refused".into());
    }
    Ok(())
}

fn good_url(u: &str) -> bool {
    u.starts_with("https://")
        && u.len() <= 200
        && u[8..]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c))
}

/// What the panel named: (its own address, its CDN addresses)
fn named(v: &Value) -> (String, Vec<String>) {
    let main = v["panel"]
        .as_str()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| good_url(s))
        .unwrap_or_default();
    let alt = v["panel_alt"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| good_url(s))
        .take(3)
        .collect();
    (main, alt)
}

fn load_named() -> (String, Vec<String>) {
    std::fs::read_to_string(ALT_FILE)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| named(&v))
        .unwrap_or_default()
}

fn save_named(main: &str, alt: &[String]) {
    if let Err(e) = crate::util::write_private(
        ALT_FILE,
        &json!({ "panel": main, "panel_alt": alt }).to_string(),
    ) {
        eprintln!("agent: {}: {}", ALT_FILE, e);
    }
}

/// The addresses to try, in order: the panel's own (as it named it, then as installed here), then the CDN
/// ones. A CDN address is checked against the public CAs only (never pinned: the CDN's certificate is not the
/// panel's).
fn candidates(env_url: &str, main: &str, alt: &[String]) -> Vec<(String, bool)> {
    let mut v: Vec<(String, bool)> = vec![];
    for u in [main, env_url]
        .into_iter()
        .chain(alt.iter().map(|s| s.as_str()))
    {
        let u = u.trim().trim_end_matches('/');
        if !u.is_empty() && !v.iter().any(|x| x.0 == u) {
            v.push((u.to_string(), alt.iter().any(|a| a == u)));
        }
    }
    v
}

/// The HTTP client for talking to the panel. With INSECURE=1 (the agent's curl could not verify
/// the panel: old CA bundle, IP address, filtering) the certificate is still CA-checked first
/// with built-in roots; when that fails it is pinned instead: the first certificate seen is
/// stored in /etc/kanki/panel.pin and any later change is refused (a MITM cannot keep
/// impersonating the panel after first contact). For zero first-contact trust, copy the pin
/// file to the server by hand.
pub fn panel_client(insecure: bool, timeout: Duration) -> reqwest::Client {
    if insecure {
        crate::pin::pinned_client(std::path::Path::new(PIN_FILE), timeout)
    } else {
        // one kept-alive connection carries every report (no new TCP and TLS handshake each 5 seconds)
        reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(crate::pin::CONNECT_TIMEOUT)
            .pool_idle_timeout(crate::pin::POOL_IDLE)
            .tcp_keepalive(crate::pin::TCP_KEEPALIVE)
            .build()
            .expect("http")
    }
}

/// A file removed when it is there (anything else but «not there» is logged)
fn remove_logged(path: &str) {
    if let Err(e) = std::fs::remove_file(path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("agent: {}: {}", path, e);
        }
    }
}

/// A blocking job off the async workers; a task that failed is logged (None)
async fn off_thread<T: Send + 'static>(
    what: &str,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    match tokio::task::spawn_blocking(f).await {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("agent: {}: the task failed: {}", what, e);
            None
        }
    }
}

/// 3.85: a slow job (a deploy, an update) runs beside the report loop, one of a kind at a time, so the reports go on
/// every 5 seconds while it works; the panel asks again while one runs, and that is skipped
#[derive(Clone, Default)]
struct OneAtATime(Arc<std::sync::atomic::AtomicBool>);

/// Held by the running job: the slot is free again when it goes (also when the job panics)
struct Flight(Arc<std::sync::atomic::AtomicBool>);

impl OneAtATime {
    fn try_start(&self) -> Option<Flight> {
        use std::sync::atomic::Ordering;
        self.0
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Flight(self.0.clone()))
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// A deploy in its own blocking task; its error (or none) goes to `err` when it ends
fn deploy_detached(
    job: &OneAtATime,
    err: &Arc<Mutex<Option<String>>>,
    what: &'static str,
    f: impl FnOnce() -> Result<(), String> + Send + 'static,
) {
    let Some(flight) = job.try_start() else {
        return;
    };
    let err = err.clone();
    tokio::task::spawn_blocking(move || {
        let _flight = flight;
        let r = f();
        if let Err(e) = &r {
            eprintln!("{}: {}", what, e);
        }
        *err.lock().unwrap_or_else(|e| e.into_inner()) = r.err();
    });
}

/// What one report brought back. 3.85: only an answer whose signature and JSON check out counts as the panel's: a
/// CDN or proxy in the way that answers 200 with its own page is not the panel (the next address is tried)
#[derive(Debug)]
enum Reply {
    Answer(Value),
    /// the panel removed this server (a checked 410)
    Gone,
    /// another status from the panel, and the refusal in words (`sign::refusal_words`)
    Refused(u16, String),
    /// no answer, or one that is not the panel's
    Unreachable(String),
}

async fn read_reply(res: reqwest::Result<reqwest::Response>, token: &str, nonce: &str) -> Reply {
    let r = match res {
        Ok(r) => r,
        Err(e) => return Reply::Unreachable(crate::pin::error_text(&e)),
    };
    let (status, h) = (r.status(), r.headers().clone());
    match crate::util::body_capped(r, crate::api::NODE_REPLY_MAX).await {
        Ok(b) => classify(token, nonce, status, &h, &b),
        Err(e) => Reply::Unreachable(e),
    }
}

/// 4.6.1: the plain text of a checked answer: opened when the panel sealed it (`"seal": true` in the report asks for
/// that; a panel from before answers in the clear)
fn open_answer(
    token: &str,
    nonce: &str,
    h: &reqwest::header::HeaderMap,
    body: &[u8],
) -> Result<Vec<u8>, String> {
    match h.get(crate::sign::ENC).map(|v| v.to_str().unwrap_or("")) {
        None => Ok(body.to_vec()),
        Some(crate::sign::ENC_V1) => {
            crate::sign::open_body(token, crate::sign::Way::Reply, nonce, body)
                .ok_or_else(|| "the panel's sealed answer does not open".into())
        }
        Some(_) => Err("the panel's answer is sealed in an unknown way".into()),
    }
}

fn classify(
    token: &str,
    nonce: &str,
    code: reqwest::StatusCode,
    h: &reqwest::header::HeaderMap,
    body: &[u8],
) -> Reply {
    let status = code.as_u16();
    if status != 410 && !code.is_success() {
        return Reply::Refused(status, crate::sign::refusal_words(code, body));
    }
    if let Err(e) = check_reply(token, nonce, h, status, body) {
        return Reply::Unreachable(e);
    }
    if status == 410 {
        return Reply::Gone;
    }
    let plain = match open_answer(token, nonce, h, body) {
        Ok(p) => p,
        Err(e) => return Reply::Unreachable(e),
    };
    match serde_json::from_slice::<Value>(&plain) {
        Ok(v) if v.is_object() => Reply::Answer(v),
        _ => Reply::Unreachable("the answer is not the panel's JSON".into()),
    }
}

// ------------------------------------------------------------------ installing the VPN part (asked in the panel)

/// The VPN part's install on this server
fn setup_job() -> crate::setup::Job {
    crate::setup::Job::new("setup")
}

/// The VPN install the panel asked for: {req, state: running|done|failed, code, tail} (Null = none)
pub fn setup_status() -> Value {
    setup_job().status()
}

/// Runs the installer of this very program for the VPN part of this server (the node agent and only the cores the
/// admin chose), the way the panel asked. Blocking, returns at once.
fn start_setup(cfg: &Value) -> Result<(), String> {
    let req = cfg["req"].as_i64().unwrap_or(0);
    let s = |k: &str| cfg[k].as_str().unwrap_or("").trim().to_string();
    let (panel, join, ports, domain, repo, cores) = (
        s("panel"),
        s("join"),
        s("ports"),
        s("domain"),
        s("repo"),
        s("cores"),
    );
    let safe = |v: &str, extra: &[u8]| {
        v.bytes()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
    };
    if req == 0 || join.len() < 20 || !safe(&join, b"") {
        return Err("bad request".into());
    }
    if !panel.starts_with("https://") || !safe(&panel, b":/.-_[]") {
        return Err("bad panel address".into());
    }
    if !safe(&ports, b",") || !safe(&domain, b".-") || !safe(&repo, b"/.-_") || !safe(&cores, b",")
    {
        return Err("bad request".into());
    }
    setup_job().start(
        req,
        &setup_env(&panel, &join, &ports, &domain, &repo, &cores),
    )?;
    eprintln!(
        "installing the VPN part of this server, as the panel asked ({})",
        setup_job().file("log")
    );
    Ok(())
}

/// The installer's settings (each already checked to hold only safe characters)
fn setup_env(
    panel: &str,
    join: &str,
    ports: &str,
    domain: &str,
    repo: &str,
    cores: &str,
) -> Vec<(&'static str, String)> {
    let mut env = vec![
        ("KANKI_PANEL", panel.to_string()),
        ("KANKI_JOIN", join.to_string()),
        ("KANKI_PORTS", ports.to_string()),
        ("KANKI_CORES", cores.to_string()),
        ("KANKI_LOCAL_BIN", "1".to_string()),
    ];
    if !domain.is_empty() {
        env.push(("KANKI_DOMAIN", domain.to_string()));
    }
    if !repo.is_empty() {
        env.push(("KANKI_REPO", repo.to_string()));
    }
    env
}

/// This server was removed from the panel: close the ports Kanki opened, then remove the tunnel agent
/// itself (its service, settings and saved tunnels). The program file stays when the panel or a VPN
/// node of the same machine still uses it. Blocking; does not return when systemd stops the agent.
fn uninstall_self() {
    crate::fw::close_all();
    let systemctl = |args: &[&str]| match std::process::Command::new("systemctl")
        .args(args)
        .stdin(std::process::Stdio::null())
        .status()
    {
        Ok(st) if st.success() => {}
        Ok(st) => eprintln!("agent: systemctl {}: {}", args.join(" "), st),
        Err(e) => eprintln!("agent: systemctl: {}", e),
    };
    let mut files = vec![
        ENV_FILE.to_string(),
        PIN_FILE.into(),
        ALT_FILE.into(),
        SIG_STATE.into(),
        "/var/lib/kanki/subsrv.json".into(),
        "/etc/sysctl.d/90-kanki-tunnel.conf".into(),
        OLD_TUNNELS.into(),
    ];
    files.extend(setup_job().files());
    for f in &files {
        remove_logged(f);
    }
    eprintln!("removed from the panel: the tunnel agent uninstalls itself");
    systemctl(&["disable", "-q", "kanki-tunnel.service"]);
    remove_logged("/etc/systemd/system/kanki-tunnel.service");
    systemctl(&["daemon-reload"]);
    // the VPN part of this machine (when it is still here) takes the rest when it goes
    crate::admin::wipe_all_if_last();
    systemctl(&["stop", "kanki-tunnel.service"]);
    std::process::exit(0);
}

/// Downloads the panel's own binary (same file, same machine type), checks its sha256, swaps it in
/// and exits; systemd starts the new one. Used when the panel asks for an update (Update all).
async fn update_from_panel(
    http: &reqwest::Client,
    panel: &str,
    id: &str,
    token: &str,
) -> Result<(), String> {
    let path = crate::agents::BINARY_PATH;
    let (raw, hs) = signed_body(id, token, path, json!({ "arch": std::env::consts::ARCH }));
    let nonce = hs
        .iter()
        .find(|(k, _)| *k == crate::sign::NONCE)
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let rb = hs.into_iter().fold(
        http.post(format!("{}{}", panel, path))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(raw),
        |rb, (k, v)| rb.header(k, v),
    );
    let r = rb
        .timeout(Duration::from_secs(300))
        .send()
        .await
        .map_err(|e| crate::pin::error_text(&e))?;
    if !r.status().is_success() {
        return Err(format!("the panel answered {}", r.status()));
    }
    let (status, rh) = (r.status().as_u16(), r.headers().clone());
    let want = r
        .headers()
        .get("x-sha256")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    // 3.69: the release signature of the program, checked with the key built into this agent before the file is ever
    // started; a panel without one (installed by hand, an older one) is refused
    let sig = sent_signature(&rh);
    let bytes = crate::util::body_capped(r, crate::admin::UPDATE_MAX).await?;
    check_reply(token, &nonce, &rh, status, &bytes)?;
    if want.is_empty() || !crate::release::matches(&bytes, &want) {
        return Err("checksum mismatch, update aborted".into());
    }
    let sig = sig.ok_or("the panel sent no release signature: update aborted (update the panel first, or this server by hand)")?;
    let v = crate::release::verify_update(&bytes, &sig)
        .map_err(|e| format!("signature check failed, update aborted: {}", e))?;
    // never back to an older program: the version is the signed one (a signature naming none is refused)
    let signed_ver = v
        .version()
        .ok_or("the signature names no version: update aborted")?;
    if crate::admin::newer(crate::VERSION, &signed_ver) {
        return Err("the panel's program is older than this one: not installed".into());
    }
    let path = crate::util::exe_path().map_err(|e| e.to_string())?;
    // off the async workers: they carry the tunnels while the new file is written and test-run
    tokio::task::spawn_blocking(move || crate::util::swap_program(&path, &bytes))
        .await
        .map_err(|e| e.to_string())??;
    if let Err(e) = crate::release::save_own_signature(&sig) {
        eprintln!("update: {}", e);
    }
    crate::util::restart_siblings();
    eprintln!("updated from the panel: restarting");
    crate::util::restart_me();
}

/// The release signature that comes with a program (`x-minisig`: base64 of its .minisig)
fn sent_signature(h: &reqwest::header::HeaderMap) -> Option<String> {
    h.get("x-minisig")
        .and_then(|v| v.to_str().ok())
        .and_then(crate::util::b64decode)
        .map(|b| String::from_utf8_lossy(&b).to_string())
}

/// kanki-tunnel's program `want` (sha256) from the panel, when this machine runs another one
async fn kt_from_panel(
    http: &reqwest::Client,
    panel: &str,
    id: &str,
    token: &str,
    want: &str,
) -> Result<crate::agents::ktupdate::Done, String> {
    use crate::agents::ktupdate::{self as kt, Done, Install, Program};
    let have = tokio::task::spawn_blocking(|| kt::installed(&Install::here()))
        .await
        .map_err(|e| e.to_string())?;
    match have {
        None => return Ok(Done::Absent),
        Some(h) if h == want => return Ok(Done::Current),
        Some(_) => {}
    }
    if std::env::consts::ARCH != kt::ARCH {
        return Err("kanki-tunnel is published for x86_64 only: update it by hand".into());
    }
    let path = kt::KT_PATH;
    let (raw, hs) = signed_body(id, token, path, json!({ "arch": std::env::consts::ARCH }));
    let nonce = hs
        .iter()
        .find(|(k, _)| *k == crate::sign::NONCE)
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let rb = hs.into_iter().fold(
        http.post(format!("{}{}", panel, path))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(raw),
        |rb, (k, v)| rb.header(k, v),
    );
    let r = rb
        .timeout(Duration::from_secs(300))
        .send()
        .await
        .map_err(|e| crate::pin::error_text(&e))?;
    if !r.status().is_success() {
        return Err(format!("the panel answered {}", r.status()));
    }
    let (status, rh) = (r.status().as_u16(), r.headers().clone());
    let sum = rh
        .get("x-sha256")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let bytes = crate::util::body_capped(r, kt::MAX_PROGRAM).await?;
    check_reply(token, &nonce, &rh, status, &bytes)?;
    // the program the panel announced and the one it sent are the same file
    if sum != want {
        return Err("the panel sent another program than it announced: not installed".into());
    }
    // 4.6.1: the signature of the release, which this agent checks itself; a panel before that sends none
    let sig = sent_signature(&rh)
        .ok_or("the panel sent no signature of kanki-tunnel: not installed (update the panel)")?;
    let p = Program {
        bytes,
        sha: sum,
        sig,
    };
    tokio::task::spawn_blocking(move || kt::install(&Install::here(), &p))
        .await
        .map_err(|e| e.to_string())?
}

/// How long the panel must say it does not know the VPN part of this server before the part is removed
const ORPHAN_AFTER: Duration = Duration::from_secs(3600);

/// A digest of the key of the VPN node installed on this machine ("" = none, or the panel itself runs here)
fn node_digest() -> String {
    let env = crate::util::load_env(crate::ENV_PATH);
    if env.get("MODE").map(|m| m.trim()) != Some("node") {
        return String::new();
    }
    env.get("NODE_TOKEN")
        .filter(|t| !t.trim().is_empty())
        .map(|t| crate::agents::node_key_digest(t.trim()))
        .unwrap_or_default()
}

pub async fn run(version: &str) {
    let env = crate::util::load_env(ENV_FILE);
    let panel = env
        .get("PANEL_URL")
        .cloned()
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_string();
    let id = env.get("AGENT_ID").cloned().unwrap_or_default();
    let token = env.get("AGENT_TOKEN").cloned().unwrap_or_default();
    let insecure = env.get("INSECURE").map(|v| v == "1").unwrap_or(false);
    tokio::task::spawn_blocking(crate::certbot::mend_deploy_hook);
    if panel.is_empty() || id.is_empty() || token.is_empty() {
        eprintln!("{} is missing PANEL_URL / AGENT_ID / AGENT_TOKEN. Copy the command from the panel (Tunnels > Add server).", ENV_FILE);
        std::process::exit(1);
    }
    eprintln!(
        "kanki tunnel agent {} for {} (server {})",
        version, panel, id
    );
    // a reboot emptied the kernel's firewall: the guards of Xray are back before the first report
    off_thread("Xray guards", crate::xray::heal_guards).await;
    // 4.0: tunnels run in kanki-tunnel's own agent. What this agent ran before (its saved list and the firewall
    // ports it opened for it) goes once, so the two never hold the same port
    remove_logged(OLD_TUNNELS);
    off_thread("close old tunnel ports", || {
        crate::fw::sync("tunnels", Vec::<String>::new())
    })
    .await;
    // 3.69: the panel's certificate key from the join command (PANEL_PIN=ca:sha256//… | self:sha256//…) is the
    // pin from the very first contact (no trust on first use); a pin file already there (renewals) is kept
    let given = env
        .get("PANEL_PIN")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if let Some((mode, pin)) = given.split_once(':') {
        if !std::path::Path::new(PIN_FILE).exists() {
            match crate::pin::preset(std::path::Path::new(PIN_FILE), pin, mode == "ca") {
                Ok(()) => eprintln!(
                    "the panel's certificate key from the join command is pinned ({})",
                    PIN_FILE
                ),
                Err(e) => eprintln!("PANEL_PIN in {}: {}", ENV_FILE, e),
            }
        }
    }
    // INSECURE=1: a CA-valid certificate is still accepted (and re-pinned), anything else is
    // pinned on first contact (see `panel_client`)
    if insecure {
        eprintln!("warning: INSECURE=1 — a panel certificate that is not CA-valid will be pinned on first contact ({})", PIN_FILE);
    }
    let http = panel_client(insecure, Duration::from_secs(20));
    // the CDN addresses: CA-checked only
    let http_ca = panel_client(false, Duration::from_secs(20));
    let (mut main_named, mut alt_named) = load_named();
    let mut cands = candidates(&panel, &main_named, &alt_named);
    let mut idx = 0usize;
    // reports in a row that did not reach the panel through the address in use
    let mut miss = 0u32;
    let mut probe_at = std::time::Instant::now();
    // certificates close to their end are renewed with what holds port 80 at that moment
    crate::certbot::renew_loop();
    crate::fw::again_loop();
    let mut fails = 0u32;
    // a failed update is tried again after a minute, not on every report (it downloads the whole program)
    let mut update_tried: Option<std::time::Instant> = None;
    // answers in a row that say this server was removed from the panel
    let mut gone = 0u32;
    let (mut stats, mut stats_at) = (serde_json::Value::Null, std::time::Instant::now());
    // the first report already carries the logs
    let mut logs_at = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(120))
        .unwrap_or_else(std::time::Instant::now);
    // the last error of setting up Xray, and the deploys and update running beside the reports
    let xray_err: Arc<Mutex<Option<String>>> = Arc::default();
    let (xray_job, update_job) = (OneAtATime::default(), OneAtATime::default());
    // kanki-tunnel's program, while the panel announces one (`ktupdate`): tried at most once a minute
    let kt_job = OneAtATime::default();
    let mut kt_tried: Option<std::time::Instant> = None;
    // since when the panel says the VPN part here belongs to no server of it
    let mut orphan: Option<std::time::Instant> = None;
    // the subscription's HTTPS listener (when this Iran server serves it)
    let mut subsrv = crate::subiran::Runner::from_disk().await;
    // the panel took a signed report (it never gets the bare token again) / it is older (since when). 3.69: kept
    // on disk, so a restart does not send the token again
    let mut signed_ok = sig_state().signed_ok;
    let (mut listen, mut listen_at) = (serde_json::Value::Null, std::time::Instant::now());
    let mut panel_old: Option<std::time::Instant> = None;
    loop {
        let (xray_ver, mut xray_st) = off_thread("Xray status", || {
            (crate::xray::applied_ver(), crate::xray::status())
        })
        .await
        .unwrap_or_default();
        if let Some(e) = xray_err.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            if xray_st.is_object() {
                xray_st["deploy_error"] = json!(e);
            } else {
                xray_st = json!({ "active": false, "deploy_error": e });
            }
        }
        let fw_st = off_thread("firewall report", crate::fw::report)
            .await
            .unwrap_or_default();
        // what listens here changes rarely: read every 15 seconds, not on every report
        if listen_at.elapsed() >= Duration::from_secs(15) || listen.is_null() {
            listen = off_thread("listeners", crate::certbot::listeners_json)
                .await
                .unwrap_or_default();
            listen_at = std::time::Instant::now();
        }
        let setup_st = off_thread("setup status", setup_status)
            .await
            .unwrap_or_default();
        // the machine (CPU, memory, disk, uptime, sockets) every 30 seconds: Iran servers have no VPN part
        // that reports it
        if stats_at.elapsed() >= std::time::Duration::from_secs(30) || stats.is_null() {
            stats = off_thread("machine stats", crate::admin::node_stats)
                .await
                .unwrap_or_default();
            stats_at = std::time::Instant::now();
        }
        // signed with the token (3.65); the bare token goes along only to a panel from before (`panel_old`)
        if panel_old.is_some_and(|t| t.elapsed() >= Duration::from_secs(600)) {
            panel_old = None;
        }
        // which VPN node runs here, as a digest of its key: the panel says when it knows no such node any more
        let node = off_thread("node key", node_digest)
            .await
            .unwrap_or_default();
        let mut body = json!({ "seal": true, "node": node, "id": id, "version": version, "xray_ver": xray_ver, "xray": xray_st, "subsrv": subsrv.status(), "fw": fw_st, "listen": listen, "setup": setup_st, "stats": stats });
        // the last warnings and errors of Kanki's services here, once a minute, for the panel's Logs page (3.58.1)
        if logs_at.elapsed() >= std::time::Duration::from_secs(60) {
            logs_at = std::time::Instant::now();
            let units: Vec<String> = [
                "kanki-tunnel",
                "kanki-tunnel-agent",
                "kanki-node",
                "kanki-xray",
                "caddy",
                "hysteria-server",
                "wg-quick@wg0",
                "awg-quick@awg0",
            ]
            .iter()
            .map(|u| u.to_string())
            .collect();
            body["logs"] = json!(off_thread("journal", move || crate::admin::journal(
                &units, 40, true
            ))
            .await
            .unwrap_or_default());
        }
        if panel_old.is_some() {
            body["token"] = json!(token);
        }
        let raw = serde_json::to_vec(&body).unwrap_or_default();
        let post = |c: &reqwest::Client, base: &str| {
            let rb = c
                .post(format!("{}{}", base, crate::agents::REPORT_PATH))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(raw.clone());
            crate::sign::sign_nonce(rb, &token, "POST", crate::agents::REPORT_PATH, &raw)
        };
        // on another address: the first one is tried again every five minutes, with a short wait (taken back only
        // when its answer checks out)
        let mut early = None;
        if idx != 0 && probe_at.elapsed() >= Duration::from_secs(300) {
            probe_at = std::time::Instant::now();
            let (b0, a0) = &cands[0];
            let (rb, n0) = post(if *a0 { &http_ca } else { &http }, b0);
            let reply =
                read_reply(rb.timeout(Duration::from_secs(8)).send().await, &token, &n0).await;
            if matches!(reply, Reply::Answer(_)) {
                eprintln!("the panel answers at {} again", b0);
                idx = 0;
                miss = 0;
                early = Some(reply);
            }
        }
        let (base, alt) = cands[idx].clone();
        let http = if alt { &http_ca } else { &http };
        let reply = match early {
            Some(r) => r,
            None => {
                let (rb, n) = post(http, &base);
                read_reply(rb.send().await, &token, &n).await
            }
        };
        // a panel from before 3.65 does not read the signature and wants the token: it goes along for ten
        // minutes, then a signed report alone is tried again. Once a signed report alone was taken, or the panel
        // was seen signing, the token never goes again.
        match &reply {
            Reply::Refused(403, _)
                if panel_old.is_none() && !signed_ok && !sig_state().panel_signs =>
            {
                eprintln!("the panel did not take the signed report: it is older, the token goes along for now");
                panel_old = Some(std::time::Instant::now());
            }
            Reply::Answer(_) if panel_old.is_none() && !signed_ok => {
                signed_ok = true;
                raise_sig_state(|s| s.signed_ok = true);
            }
            _ => {}
        }
        if matches!(reply, Reply::Answer(_) | Reply::Gone) {
            miss = 0;
        } else {
            miss += 1;
            // three reports (15 seconds and more) without the panel: the next address
            if miss >= 3 && cands.len() > 1 {
                idx = (idx + 1) % cands.len();
                miss = 0;
                probe_at = std::time::Instant::now();
                eprintln!(
                    "cannot reach the panel at {}: trying {}",
                    base, cands[idx].0
                );
            }
        }
        let v = match reply {
            Reply::Gone => {
                // this server was removed in the panel: everything Kanki put here is removed (a few answers in a
                // row, so one odd answer does not wipe a working server)
                gone += 1;
                if gone >= 3 {
                    eprintln!("the panel removed this server: removing every service Kanki installed here");
                    if let Some(Err(e)) =
                        off_thread("Xray removal", || crate::xray::deploy(None, None)).await
                    {
                        eprintln!("Xray removal: {}", e);
                    }
                    subsrv.apply(None).await;
                    off_thread("uninstall", uninstall_self).await;
                }
                None
            }
            Reply::Answer(v) => {
                fails = 0;
                gone = 0;
                Some(v)
            }
            Reply::Refused(_, why) => {
                fails += 1;
                if fails % 12 == 1 {
                    eprintln!("the panel answered {}", why);
                }
                None
            }
            Reply::Unreachable(e) => {
                fails += 1;
                if fails % 12 == 1 {
                    eprintln!(
                        "cannot reach the panel ({}); what runs here keeps running",
                        e
                    );
                }
                None
            }
        };
        if v.is_none() {
            // no answer from the panel: the guard's deadline still runs (a server that lost the panel with ufw
            // just turned on rolls back by itself, it does not wait for the panel to say so)
            off_thread("firewall guard", || crate::fw::guard_tick(None, false)).await;
        }
        if let Some(v) = v {
            // the panel's addresses as it names them now (an older panel names none: kept as they were)
            if v.get("panel_alt").is_some() {
                let (m, a) = named(&v);
                if m != main_named || a != alt_named {
                    save_named(&m, &a);
                    (main_named, alt_named) = (m, a);
                    cands = candidates(&panel, &main_named, &alt_named);
                    idx = cands.iter().position(|c| c.0 == base).unwrap_or(0);
                }
            }
            // "Try SSL again" in the panel: no waiting after earlier failures
            if v["ssl_retry"].as_bool() == Some(true) {
                off_thread("SSL retry", crate::certbot::retry_now).await;
            }
            // the firewall guard (a panel without it sends nothing: ufw is left as it is)
            let fw_want = v["fw_guard"].as_bool();
            let (fw_confirm, fw_fresh) = (
                v["fw_confirm"].as_bool() == Some(true),
                v["fw_fresh"].as_bool() == Some(true),
            );
            off_thread("firewall guard", move || {
                if fw_fresh {
                    crate::fw::guard_reset_note();
                }
                crate::fw::guard_tick(fw_want, fw_confirm)
            })
            .await;
            // firewall ports the admin asked to close (open in ufw, nothing listens there)
            if let Some(rules) = v["fw_close"].as_array().filter(|a| !a.is_empty()) {
                let rules: Vec<String> = rules
                    .iter()
                    .filter_map(|u| u.as_str().map(|s| s.to_string()))
                    .collect();
                off_thread("closing ports", move || crate::fw::close_unused(&rules)).await;
            }
            // ports the admin asked to free (Health › Free the ports): the services holding them
            // are stopped and kept off, then Xray restarts onto those ports
            if let Some(units) = v["free"].as_array().filter(|a| !a.is_empty()) {
                let units: Vec<String> = units
                    .iter()
                    .filter_map(|u| u.as_str().map(|s| s.to_string()))
                    .collect();
                off_thread("freeing ports", move || {
                    let need = crate::xray::needed_ports();
                    if !crate::certbot::free_ports(&units, &need).is_empty() {
                        crate::xray::restart_if_installed();
                    }
                })
                .await;
            }
            // Xray: "set" (new config), "keep" (unchanged) or "off"
            match v["xray"]["mode"].as_str() {
                Some("set") => match (
                    serde_json::from_value::<crate::xray::XrayCfg>(v["xray"]["cfg"].clone()),
                    v["xray"]["ver"].as_str().map(|s| s.to_string()),
                ) {
                    (Ok(c), Some(ver)) => {
                        let (p, i, t) = (base.clone(), id.clone(), token.clone());
                        let force = v["xray"]["force"].as_bool() == Some(true);
                        deploy_detached(&xray_job, &xray_err, "Xray", move || {
                            if force {
                                crate::xray::repair_prep()?;
                            }
                            crate::xray::deploy(Some((&c, &ver)), Some((&p, &i, &t)))
                        });
                    }
                    _ => eprintln!("Xray: the panel's config could not be read"),
                },
                Some("off") => deploy_detached(&xray_job, &xray_err, "Xray", || {
                    crate::xray::deploy(None, None)
                }),
                _ => {}
            }
            // the connection limit: users whose Xray is shut here for now (an older panel sends none)
            if let Some(b) = v["xray_block"].as_array() {
                let ids: Vec<i64> = b.iter().filter_map(|x| x.as_i64()).collect();
                // extra devices on one config: (user, address)
                let drop: Vec<(i64, String)> = v["xray_drop"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| Some((x[0].as_i64()?, x[1].as_str()?.to_string())))
                    .collect();
                off_thread("Xray blocks", move || {
                    crate::xray::set_blocked(&ids);
                    crate::xray::set_ip_blocks(&drop);
                })
                .await;
            }
            // the programs beside Kanki's, the system's packages, a reboot: what the admin ordered in the panel
            if v["upkeep"].as_object().is_some_and(|o| !o.is_empty()) {
                let o = v["upkeep"].clone();
                off_thread("upkeep", move || crate::agents::upkeep::obey(&o)).await;
            }
            // a VPN part the panel no longer knows (its removal never reached it, or its join was never finished) must
            // not keep running and holding ports: it goes after an hour of the same answer (time for a join by hand)
            if v["node_unknown"].as_bool() == Some(true) {
                if orphan.get_or_insert_with(std::time::Instant::now).elapsed() >= ORPHAN_AFTER {
                    eprintln!(
                        "the VPN part of this server is not in the panel any more: it is removed"
                    );
                    off_thread("removing the VPN part", crate::admin::strip_vpn).await;
                    orphan = None;
                }
            } else {
                orphan = None;
            }
            // the VPN part of this server, when the admin pressed "Install VPN" in the panel
            if v["setup"].is_object() {
                let c = v["setup"].clone();
                if let Some(Err(e)) = off_thread("VPN install", move || start_setup(&c)).await {
                    eprintln!("VPN install: {}", e);
                }
            }
            // the subscription listener: its config, or Null (none here)
            subsrv
                .apply(serde_json::from_value(v["subsrv"].clone()).ok())
                .await;
            if v["update"].as_bool() == Some(true)
                && update_tried
                    .map(|t| t.elapsed() >= Duration::from_secs(60))
                    .unwrap_or(true)
            {
                if let Some(flight) = update_job.try_start() {
                    update_tried = Some(std::time::Instant::now());
                    let (h, b, i, t) = (http.clone(), base.clone(), id.clone(), token.clone());
                    tokio::spawn(async move {
                        let _flight = flight;
                        if let Err(e) = update_from_panel(&h, &b, &i, &t).await {
                            eprintln!(
                                "update from the panel failed (tried again in a minute): {}",
                                e
                            );
                        }
                    });
                }
            }
            if let Some(want) = v["kt"].as_str().map(|x| x.to_string()) {
                if kt_tried
                    .map(|t| t.elapsed() >= Duration::from_secs(60))
                    .unwrap_or(true)
                {
                    if let Some(flight) = kt_job.try_start() {
                        kt_tried = Some(std::time::Instant::now());
                        let (h, b, i, t) = (http.clone(), base.clone(), id.clone(), token.clone());
                        tokio::spawn(async move {
                            let _flight = flight;
                            match kt_from_panel(&h, &b, &i, &t, &want).await {
                                Ok(crate::agents::ktupdate::Done::Updated) => {
                                    eprintln!("kanki-tunnel: updated from the panel")
                                }
                                Ok(_) => {}
                                Err(e) => eprintln!(
                                    "kanki-tunnel update failed (tried again in a minute): {}",
                                    e
                                ),
                            }
                        });
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

#[cfg(test)]
mod reply_tests {
    use super::*;

    fn code(n: u16) -> reqwest::StatusCode {
        reqwest::StatusCode::from_u16(n).unwrap()
    }

    fn h(pairs: &[(&'static str, &str)]) -> reqwest::header::HeaderMap {
        let mut m = reqwest::header::HeaderMap::new();
        for (k, v) in pairs {
            m.insert(*k, v.parse().unwrap());
        }
        m
    }

    #[test]
    fn only_an_answer_that_checks_out_is_the_panels() {
        let tok = "0123456789abcdef0123456789abcdef";
        assert!(matches!(
            classify(tok, "n1", code(200), &h(&[]), br#"{"tunnels":[]}"#),
            Reply::Answer(_)
        ));
        // a CDN's or proxy's own page with 200: not the panel, so the next address is tried
        assert!(matches!(
            classify(tok, "n1", code(200), &h(&[]), b"<html>blocked</html>"),
            Reply::Unreachable(_)
        ));
        assert!(matches!(
            classify(tok, "n1", code(200), &h(&[]), b"[1,2]"),
            Reply::Unreachable(_)
        ));
        // a forged or replayed signature is refused, for an answer and for «removed» alike
        let forged = h(&[(crate::sign::RTS, "1"), (crate::sign::RSIG, "AAAA")]);
        assert!(matches!(
            classify(tok, "n1", code(200), &forged, br#"{"restart":true}"#),
            Reply::Unreachable(_)
        ));
        assert!(matches!(
            classify(tok, "n1", code(410), &forged, b""),
            Reply::Unreachable(_)
        ));
        assert!(
            !sig_state().panel_signs,
            "a failed check never teaches the agent anything"
        );
        assert!(matches!(
            classify(tok, "n1", code(410), &h(&[]), b""),
            Reply::Gone
        ));
        assert!(matches!(
            classify(tok, "n1", code(403), &h(&[]), b""),
            Reply::Refused(403, _)
        ));
        assert!(matches!(
            classify(tok, "n1", code(502), &h(&[]), b"{}"),
            Reply::Refused(502, _)
        ));
        // a refusal over the time names the clock, not only a number (the server looked deleted, or cut off)
        let expired = json!({ "error": crate::sign::Refusal::Expired.text() }).to_string();
        assert!(matches!(
            classify(tok, "n1", code(401), &h(&[]), expired.as_bytes()),
            Reply::Refused(401, why) if why.contains("clock")
        ));
    }

    /// What it learned about signing and cannot read any more does not open the way back to unsigned answers
    #[test]
    fn a_broken_signing_file_trusts_nobody_more_than_before() {
        let f = std::env::temp_dir().join(format!("kanki-sig-{}", crate::util::rand_token(8)));
        let at = f.to_str().unwrap();
        assert_eq!(kept_sig(at), SigState::default());
        for (text, signs) in [
            ("{\"signed_ok\":true,\"panel_signs\":false}", false),
            ("{\"signed_ok\":true,\"pan", true),
            ("", true),
        ] {
            std::fs::write(&f, text).unwrap();
            let s = kept_sig(at);
            assert_eq!((s.signed_ok, s.panel_signs), (true, signs), "{:?}", text);
        }
        std::fs::remove_file(&f).unwrap();
    }

    /// 4.6.1: a report's answer (it holds the users' keys) cannot be read on the way, by the CDN of the panel's reserve
    /// address: sealed for this server and this report. An agent from before, which does not ask for it, reads it as ever
    #[tokio::test]
    async fn the_answer_to_a_report_is_sealed_for_this_server() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let tok = "agent-secret-for-sealing-0123456789abcd";
        crate::agents::save_servers(
            &app,
            &[crate::agents::TServer {
                id: "se1".into(),
                name: "se1".into(),
                token: tok.into(),
                signed: true,
                ..Default::default()
            }],
        );
        let ask = |seal: Value| {
            let app = app.clone();
            async move {
                let raw = json!({ "id": "se1", "version": "4.6.1", "seal": seal }).to_string();
                let path = crate::agents::REPORT_PATH;
                let nonce = crate::sign::new_nonce();
                let hs = crate::sign::headers_with(tok, &nonce, "POST", path, raw.as_bytes());
                let rq = hs
                    .into_iter()
                    .fold(axum::http::Request::post(path), |r, (k, v)| r.header(k, v))
                    .body(axum::body::Body::from(raw))
                    .unwrap();
                let r = crate::api::master_router(app).oneshot(rq).await.unwrap();
                assert_eq!(r.status(), 200);
                let mut m = reqwest::header::HeaderMap::new();
                for (k, v) in r.headers() {
                    m.insert(
                        reqwest::header::HeaderName::from_bytes(k.as_str().as_bytes()).unwrap(),
                        reqwest::header::HeaderValue::from_bytes(v.as_bytes()).unwrap(),
                    );
                }
                let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
                let now = crate::util::now();
                crate::sign::verify_reply(tok, &nonce, &m, 200, &b, now).unwrap();
                (nonce, m, b.to_vec())
            }
        };
        let in_clear = |b: &[u8]| b.windows(9).any(|w| w == b"\"tunnels\"");
        let (nonce, m, b) = ask(json!(true)).await;
        assert!(!in_clear(&b), "the answer went out in the clear");
        let v: Value = serde_json::from_slice(&open_answer(tok, &nonce, &m, &b).unwrap()).unwrap();
        assert_eq!(v["tunnels"], json!([]));
        assert!(open_answer("another-token", &nonce, &m, &b).is_err());
        assert!(open_answer(tok, &crate::sign::new_nonce(), &m, &b).is_err());
        for older in [Value::Null, json!(false)] {
            let (nonce, m, b) = ask(older).await;
            assert!(in_clear(&b));
            assert_eq!(open_answer(tok, &nonce, &m, &b).unwrap(), b);
        }
    }

    #[test]
    fn one_deploy_of_a_kind_at_a_time_and_a_crash_frees_the_slot() {
        let job = OneAtATime::default();
        let f = job.try_start().unwrap();
        assert!(job.try_start().is_none());
        let j2 = job.clone();
        assert!(std::thread::spawn(move || {
            let _f = f;
            panic!("deploy crashed");
        })
        .join()
        .is_err());
        assert!(j2.try_start().is_some());
    }

    #[test]
    fn the_join_secret_is_in_the_environment_not_the_command() {
        let env = setup_env(
            "https://p.example:2053",
            "JOINSECRET0123456789",
            "51820,51821,8443",
            "",
            "",
            "awg",
        );
        assert!(env.contains(&("KANKI_JOIN", "JOINSECRET0123456789".to_string())));
        assert!(!env
            .iter()
            .any(|(k, _)| *k == "KANKI_DOMAIN" || *k == "KANKI_REPO"));
        assert!(env.contains(&("KANKI_CORES", "awg".to_string())));
        assert!(!setup_job().command().contains("JOINSECRET"));
        let bad = start_setup(
            &json!({ "req": 1, "panel": "https://p.example", "join": "short", "ports": "" }),
        );
        assert!(bad.is_err());
        let inj = start_setup(
            &json!({ "req": 1, "panel": "https://p.example", "join": "JOINSECRET0123456789x'; id", "ports": "" }),
        );
        assert!(inj.is_err());
    }
}
