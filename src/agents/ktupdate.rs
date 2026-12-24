//! kanki-tunnel's program (the tunnel controller and the tunnel agents) updated by the panel's «Update all» and the
//! nightly update, like the panel's own program. The panel downloads the latest kanki-tunnel release from GitHub and
//! checks it against its sha256 file; for 15 minutes it then tells every server agent which program is current, and
//! an agent whose machine runs kanki-tunnel with another program takes it from the panel (a server inside Iran too,
//! where GitHub is often filtered), checks the sha256 again, test-runs it, keeps the old one as `.prev` and restarts
//! the kanki-tunnel services that run there. A machine without kanki-tunnel, or with the same program, is left alone.
use crate::App;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Where an agent takes the program from the panel (signed like `/tunnel/binary`)
pub const KT_PATH: &str = "/tunnel/kanki-tunnel";
/// The release asset (the only CPU type kanki-tunnel publishes)
const ASSET: &str = "kanki-tunnel-linux-amd64";
pub const ARCH: &str = "x86_64";
/// A real program is a few MiB
const MAX_PROGRAM: usize = 64 << 20;
const SUM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);
/// How long agents are told the current program after an update was asked for
const WINDOW_SECS: i64 = 900;
/// The sha256 of the program the panel holds, and until when agents take it
const SHA_KEY: &str = "kt_sha";
const UNTIL_KEY: &str = "kt_until";
/// The same for one server at a time: {server id: until}
const ONE_KEY: &str = "kt_until_one";

/// The files and services of kanki-tunnel on a machine (the paths of its install.sh)
pub struct Install {
    pub bin: PathBuf,
    pub prev: PathBuf,
    /// shared by the agent (root) and the controller (its own user): root 0755
    pub dirs: Vec<PathBuf>,
    pub units: Vec<String>,
}

impl Install {
    pub fn here() -> Install {
        Install {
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

/// `<64 hex>  name` -> the hex, lowercased
fn sum_of(text: &str) -> Option<String> {
    let w = text.split_whitespace().next()?.to_ascii_lowercase();
    (w.len() == 64 && w.bytes().all(|c| c.is_ascii_hexdigit())).then_some(w)
}

/// The panel: the latest release in its cache (downloaded only when its sha256 changed), checked against its
/// sha256 file. Returns that sha256.
pub async fn fetch(app: &App) -> Result<String, String> {
    let base = format!(
        "https://github.com/{}/releases/latest/download/{}",
        crate::admin::tunnel_repo(),
        ASSET
    );
    let r = app
        .http
        .get(format!("{}.sha256", base))
        .timeout(SUM_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("kanki-tunnel release: {}", e))?;
    if !r.status().is_success() {
        return Err(format!(
            "kanki-tunnel release: GitHub answered {}",
            r.status()
        ));
    }
    let text = crate::util::body_capped(r, 4096).await?;
    let want = sum_of(&String::from_utf8_lossy(&text))
        .ok_or("kanki-tunnel release: its sha256 file holds no sha256")?;
    let file = cache(app);
    let held = std::fs::read(&file)
        .ok()
        .filter(|b| crate::release::matches(b, &want))
        .is_some();
    if !held {
        let r = app
            .http
            .get(&base)
            .timeout(DOWNLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("kanki-tunnel download: {}", e))?;
        if !r.status().is_success() {
            return Err(format!(
                "kanki-tunnel download: GitHub answered {}",
                r.status()
            ));
        }
        let bytes = crate::util::body_capped(r, MAX_PROGRAM).await?;
        if !crate::release::matches(&bytes, &want) {
            return Err("kanki-tunnel download: the checksum does not match, nothing taken".into());
        }
        let dir = file.parent().ok_or("kanki-tunnel: no cache folder")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
        crate::util::write_private_bytes(&file.to_string_lossy(), &bytes)
            .map_err(|e| format!("{}: {}", file.display(), e))?;
    }
    app.db.set(SHA_KEY, &want);
    Ok(want)
}

/// The update was asked for: agents are told the program for the next 15 minutes
pub fn open_window(app: &App) {
    app.db
        .set(UNTIL_KEY, &(crate::util::now() + WINDOW_SECS).to_string());
}

/// The update of one server was asked for: only its agent is told the program
pub(super) fn open_window_of(app: &App, sid: &str) {
    super::update::allow_one(app, ONE_KEY, sid);
}

/// The sha256 server `sid` is told now (None outside an update)
pub fn wanted(app: &App, sid: &str) -> Option<String> {
    let all = app.db.get(UNTIL_KEY).parse::<i64>().unwrap_or(0);
    let until = all.max(super::update::until_of(app, ONE_KEY, sid));
    let sha = app.db.get(SHA_KEY);
    (crate::util::now() < until && sum_of(&sha).is_some()).then_some(sha)
}

/// The program the agent of server `sid` asks for: the cached file, only while it is the announced one
pub fn program(app: &App, sid: &str) -> Result<(Vec<u8>, String), String> {
    let want = wanted(app, sid).ok_or("no kanki-tunnel update was asked for")?;
    let bytes = std::fs::read(cache(app)).map_err(|e| format!("kanki-tunnel: {}", e))?;
    if !crate::release::matches(&bytes, &want) {
        return Err("kanki-tunnel: the panel's copy changed; press Update all again".into());
    }
    Ok((bytes, want))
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

/// Puts `bytes` (sha256 `want`) in place of the installed kanki-tunnel: checked, test-run (`kanki-tunnel version`),
/// the old program kept as `.prev` (install.sh `rollback` takes it back), the shared folders made root 0755 again,
/// then the services that are enabled restarted. Blocking.
pub fn install(i: &Install, bytes: &[u8], want: &str) -> Result<Done, String> {
    let Some(cur) = installed(i) else {
        return Ok(Done::Absent);
    };
    if !crate::release::matches(bytes, want) {
        return Err("kanki-tunnel: the checksum does not match, nothing installed".into());
    }
    if cur == want {
        return Ok(Done::Current);
    }
    std::fs::copy(&i.bin, &i.prev).map_err(|e| format!("{}: {}", i.prev.display(), e))?;
    crate::util::swap_program_as(&i.bin, bytes, "kanki-tunnel")?;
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
    let (bytes, want) = match program(app, "local") {
        Ok(x) => x,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    match tokio::task::spawn_blocking(move || install(&Install::here(), &bytes, &want)).await {
        Ok(Ok(d)) => json!({ "ok": true, "done": format!("{:?}", d).to_lowercase() }),
        Ok(Err(e)) => json!({ "ok": false, "error": e }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prog(text: &str) -> Vec<u8> {
        format!("#!/bin/sh\necho kanki-tunnel {}\n", text).into_bytes()
    }

    fn setup() -> (PathBuf, Install) {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("kt-upd-{}", crate::util::rand_token(8)));
        let etc = dir.join("etc");
        std::fs::create_dir_all(&etc).unwrap();
        std::fs::set_permissions(&etc, std::fs::Permissions::from_mode(0o700)).unwrap();
        let i = Install {
            bin: dir.join("kanki-tunnel"),
            prev: dir.join("kanki-tunnel.prev"),
            dirs: vec![etc, dir.join("missing")],
            units: vec![],
        };
        (dir, i)
    }

    #[test]
    fn only_a_checked_new_program_replaces_kanki_tunnel() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, i) = setup();
        let new = prog("4.0.1");
        let want = crate::release::sha256_hex(&new);
        // not installed on this machine: nothing is written
        assert_eq!(install(&i, &new, &want), Ok(Done::Absent));
        assert!(!i.bin.exists());
        let old = prog("4.0.0");
        std::fs::write(&i.bin, &old).unwrap();
        std::fs::set_permissions(&i.bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        // a file that is not the announced one, or not a kanki-tunnel program: the old one stays
        assert!(install(&i, b"tampered", &want).is_err());
        let wrong = b"#!/bin/sh\necho kanki-panel 9.9.9\n".to_vec();
        assert!(install(&i, &wrong, &crate::release::sha256_hex(&wrong)).is_err());
        assert_eq!(std::fs::read(&i.bin).unwrap(), old);
        // the new program: in place, the old one kept, the shared folder enterable again
        assert_eq!(install(&i, &new, &want), Ok(Done::Updated));
        assert_eq!(std::fs::read(&i.bin).unwrap(), new);
        assert_eq!(std::fs::read(&i.prev).unwrap(), old);
        let mode = std::fs::metadata(&i.dirs[0]).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        // asked again (the next agent round): nothing to do
        assert_eq!(install(&i, &new, &want), Ok(Done::Current));
        assert_eq!(std::fs::read(&i.prev).unwrap(), old);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn agents_are_told_only_during_an_update() {
        let app = crate::test_app();
        assert!(wanted(&app, "s1").is_none());
        app.db.set(SHA_KEY, &"a".repeat(64));
        assert!(wanted(&app, "s1").is_none(), "no update asked for");
        open_window(&app);
        assert_eq!(wanted(&app, "s1"), Some("a".repeat(64)));
        // the cache does not hold that program: nothing is handed out
        assert!(program(&app, "s1").is_err());
        let bytes = prog("4.0.1");
        let file = cache(&app);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        app.db.set(SHA_KEY, &crate::release::sha256_hex(&bytes));
        assert_eq!(program(&app, "s1").unwrap().0, bytes);
        app.db.set(UNTIL_KEY, &(crate::util::now() - 1).to_string());
        assert!(program(&app, "s1").is_err(), "the window is over");
        // one server asked for alone: only it takes the program
        open_window_of(&app, "s1");
        assert_eq!(program(&app, "s1").unwrap().0, bytes);
        assert!(program(&app, "s2").is_err(), "nobody asked it to update");
        assert_eq!(
            sum_of(&format!("{}  {}", "AB".repeat(32), ASSET)),
            Some("ab".repeat(32))
        );
        assert!(sum_of("abc file").is_none());
    }
}
