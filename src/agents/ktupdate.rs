//! kanki-tunnel's program (the tunnel controller and the tunnel agents) updated by the panel's «Update all» and the
//! nightly update, like the panel's own program. The panel downloads the latest kanki-tunnel release from GitHub and
//! checks its signature (`release::TUNNEL_KEY`) and its sha256 file; for 15 minutes it then tells every server agent
//! which program is current, and an agent whose machine runs kanki-tunnel with another program takes it from the panel
//! (a server inside Iran too, where GitHub is often filtered), checks both again itself (4.6.1: neither the release
//! page nor the panel can hand it a program of somebody else, or an older one), test-runs it, keeps the old one as
//! `.prev` and restarts the kanki-tunnel services that run there. A machine without kanki-tunnel, or with the same program, is left alone.
use crate::App;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where an agent takes the program from the panel (signed like `/tunnel/binary`)
pub const KT_PATH: &str = "/tunnel/kanki-tunnel";
/// The release asset (the only CPU type kanki-tunnel publishes)
const ASSET: &str = "kanki-tunnel-linux-amd64";
pub const ARCH: &str = "x86_64";
/// A real program is a few MiB
pub const MAX_PROGRAM: usize = 64 << 20;
/// Its sha256 file and its signature
const SMALL_FILE: usize = 4096;
const SUM_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);
/// How long agents are told the current program after an update was asked for
const WINDOW_SECS: i64 = 900;
/// The sha256 of the program the panel holds, and until when agents take it
const SHA_KEY: &str = "kt_sha";
const UNTIL_KEY: &str = "kt_until";

/// The files and services of kanki-tunnel on a machine (the paths of its install.sh), and the key its programs are
/// signed with
pub struct Install {
    pub key: String,
    pub bin: PathBuf,
    pub prev: PathBuf,
    /// shared by the agent (root) and the controller (its own user): root 0755
    pub dirs: Vec<PathBuf>,
    pub units: Vec<String>,
}

impl Install {
    pub fn here() -> Install {
        Install {
            key: crate::release::TUNNEL_KEY.into(),
            bin: "/usr/local/bin/kanki-tunnel".into(),
            prev: "/usr/local/bin/kanki-tunnel.prev".into(),
            dirs: vec!["/etc/kanki-tunnel".into(), "/var/lib/kanki-tunnel".into()],
            units: vec![
                "kanki-tunnel-controller.service".into(),
                "kanki-tunnel-agent.service".into(),
            ],
        }
    }
}

fn cache(app: &App) -> PathBuf {
    Path::new(&app.data_dir()).join("kt").join("kanki-tunnel")
}

/// The signature of the program in the cache, beside it
fn cached_sig(app: &App) -> PathBuf {
    cache(app).with_extension("minisig")
}

/// `<64 hex>  name` -> the hex, lowercased
fn sum_of(text: &str) -> Option<String> {
    let w = text.split_whitespace().next()?.to_ascii_lowercase();
    (w.len() == 64 && w.bytes().all(|c| c.is_ascii_hexdigit())).then_some(w)
}

/// One file of the release at `url`, `max` bytes at most
async fn asset(app: &App, url: &str, max: usize, limit: Duration) -> Result<Vec<u8>, String> {
    let name = url.rsplit('/').next().unwrap_or(url);
    let r = app
        .http
        .get(url)
        .timeout(limit)
        .send()
        .await
        .map_err(|e| format!("{}: {}", name, e))?;
    if !r.status().is_success() {
        return Err(format!("{}: GitHub answered {}", name, r.status()));
    }
    crate::util::body_capped(r, max)
        .await
        .map_err(|e| format!("{}: {}", name, e))
}

/// The panel: the latest release in its cache (downloaded only when its sha256 changed), checked against its
/// signature and its sha256 file.
pub async fn fetch(app: &App) -> Result<(), String> {
    let base = format!(
        "https://github.com/{}/releases/latest/download/{}",
        crate::admin::tunnel_repo(),
        ASSET
    );
    fetch_from(app, &base, crate::release::TUNNEL_KEY).await
}

async fn fetch_from(app: &App, base: &str, key: &str) -> Result<(), String> {
    let text = asset(app, &format!("{}.sha256", base), SMALL_FILE, SUM_TIMEOUT).await?;
    let want = sum_of(&String::from_utf8_lossy(&text))
        .ok_or("kanki-tunnel release: its sha256 file holds no sha256")?;
    let sig = asset(app, &format!("{}.minisig", base), SMALL_FILE, SUM_TIMEOUT).await?;
    let sig = String::from_utf8(sig)
        .map_err(|_| "kanki-tunnel release: its signature is not text".to_string())?;
    let file = cache(app);
    let held = std::fs::read(&file)
        .ok()
        .filter(|b| crate::release::matches(b, &want));
    let fresh = held.is_none();
    let bytes = match held {
        Some(b) => b,
        None => asset(app, base, MAX_PROGRAM, DOWNLOAD_TIMEOUT).await?,
    };
    if !crate::release::matches(&bytes, &want) {
        return Err("kanki-tunnel download: the checksum does not match, nothing taken".into());
    }
    crate::release::verify_tunnel(key, &bytes, &sig)
        .map_err(|e| format!("kanki-tunnel download: {}, nothing taken", e))?;
    let dir = file.parent().ok_or("kanki-tunnel: no cache folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    let write = |p: &Path, b: &[u8]| {
        crate::util::write_private_bytes(&p.to_string_lossy(), b)
            .map_err(|e| format!("{}: {}", p.display(), e))
    };
    if fresh {
        write(&file, &bytes)?;
    }
    write(&cached_sig(app), sig.as_bytes())?;
    app.db.set(SHA_KEY, &want);
    Ok(())
}

/// At the start of the panel: an update that is under way, whose program this panel cannot hand out (the version
/// before 4.6.1 kept no signature, and «Update all» ends with the panel's own new version), is fetched again, so the
/// servers that have not taken it yet still get it
pub async fn resume(app: std::sync::Arc<App>) {
    if wanted(&app).is_none() || program(&app).is_ok() {
        return;
    }
    if let Err(e) = fetch(&app).await {
        eprintln!("kanki-tunnel: the update under way: {}", e);
    }
}

/// The update was asked for: agents are told the program for the next 15 minutes
pub fn open_window(app: &App) {
    app.db
        .set(UNTIL_KEY, &(crate::util::now() + WINDOW_SECS).to_string());
}

/// The sha256 agents are told now (None outside an update)
pub fn wanted(app: &App) -> Option<String> {
    let until = app.db.get(UNTIL_KEY).parse::<i64>().unwrap_or(0);
    let sha = app.db.get(SHA_KEY);
    (crate::util::now() < until && sum_of(&sha).is_some()).then_some(sha)
}

/// A program for an agent: the file, its sha256 and its signature
pub struct Program {
    pub bytes: Vec<u8>,
    pub sha: String,
    pub sig: String,
}

/// The program an agent asks for: the cached file, only while it is the announced one
pub fn program(app: &App) -> Result<Program, String> {
    let want = wanted(app).ok_or("no kanki-tunnel update was asked for")?;
    let bytes = std::fs::read(cache(app)).map_err(|e| format!("kanki-tunnel: {}", e))?;
    if !crate::release::matches(&bytes, &want) {
        return Err("kanki-tunnel: the panel's copy changed; press Update all again".into());
    }
    let sig = std::fs::read_to_string(cached_sig(app))
        .map_err(|e| format!("kanki-tunnel: its signature: {}", e))?;
    Ok(Program {
        bytes,
        sha: want,
        sig,
    })
}

/// sha256 of the installed program (None: kanki-tunnel is not installed here)
pub fn installed(i: &Install) -> Option<String> {
    std::fs::read(&i.bin)
        .ok()
        .map(|b| crate::release::sha256_hex(&b))
}

/// What `install` did
#[derive(Debug, PartialEq)]
pub enum Done {
    /// no kanki-tunnel on this machine
    Absent,
    /// it already runs this program
    Current,
    Updated,
}

/// Puts `p` in place of the installed kanki-tunnel: checked (sha256, signature, not older than the installed one),
/// test-run (`kanki-tunnel version`), the old program kept as `.prev` (install.sh `rollback` takes it back), the shared folders made root 0755 again,
/// then the services that are enabled restarted. Blocking.
pub fn install(i: &Install, p: &Program) -> Result<Done, String> {
    let Some(cur) = installed(i) else {
        return Ok(Done::Absent);
    };
    if !crate::release::matches(&p.bytes, &p.sha) {
        return Err("kanki-tunnel: the checksum does not match, nothing installed".into());
    }
    if cur == p.sha {
        return Ok(Done::Current);
    }
    let signed = crate::release::verify_tunnel(&i.key, &p.bytes, &p.sig)
        .map_err(|e| format!("kanki-tunnel: {}, nothing installed", e))?;
    // an old release put up again is signed too: never back to it (install.sh `rollback` is the way back)
    match crate::util::check_program_as(&i.bin, VERSION_TIMEOUT, "kanki-tunnel") {
        Ok(have) if crate::admin::newer(&have, &signed) => {
            return Err(format!(
            "kanki-tunnel: the release ({}) is older than the program here ({}), nothing installed",
            signed, have
        ))
        }
        Ok(_) => {}
        // a program that does not even say its version is what an update is for
        Err(e) => eprintln!("kanki-tunnel: the installed program: {}", e),
    }
    std::fs::copy(&i.bin, &i.prev).map_err(|e| format!("{}: {}", i.prev.display(), e))?;
    crate::util::swap_program_as(&i.bin, &p.bytes, "kanki-tunnel")?;
    for d in i.dirs.iter().filter(|d| d.is_dir()) {
        shared_dir(d)?;
    }
    let mut errs = vec![];
    for u in &i.units {
        if crate::sys::run("systemctl", &["is-enabled", "--quiet", u], 15).0 {
            let (ok, out) = crate::sys::run("systemctl", &["restart", u], 90);
            if !ok {
                errs.push(format!("{}: {}", u, crate::sys::last_line(&out)));
            }
        }
    }
    if errs.is_empty() {
        Ok(Done::Updated)
    } else {
        Err(format!(
            "kanki-tunnel was replaced but did not restart: {} (install.sh rollback takes the old one back)",
            errs.join("; ")
        ))
    }
}

/// root 0755 (an agent before kanki-tunnel 4.0.1 made these 0700 and locked the controller out)
fn shared_dir(d: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if crate::util::is_root() {
        std::os::unix::fs::chown(d, Some(0), Some(0))
            .map_err(|e| format!("{}: {}", d.display(), e))?;
    }
    std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("{}: {}", d.display(), e))
}

/// The panel server's own kanki-tunnel (its agent runs inside the panel): installed from the cache now
pub async fn install_here(app: &App) -> Value {
    let p = match program(app) {
        Ok(p) => p,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    match tokio::task::spawn_blocking(move || install(&Install::here(), &p)).await {
        Ok(Ok(d)) => json!({ "ok": true, "done": format!("{:?}", d).to_lowercase() }),
        Ok(Err(e)) => json!({ "ok": false, "error": e }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

#[cfg(test)]
#[path = "ktupdate_tests.rs"]
mod tests;
