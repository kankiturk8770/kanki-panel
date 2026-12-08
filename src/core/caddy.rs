//! The Caddyfile the panel shares with the installer: the subscription domain (`subdomain`) and the CDN domain
//! (`cdn`) each keep a block of their own in it. Every read-change-write of it holds `lock()`, so two of them
//! (a press in the panel while the other is written again at start) never write over each other, and every
//! write goes through a temp file of its own that Caddy validates before it replaces the live file atomically.
use std::io::Write;
use std::path::{Path, PathBuf};

pub const CADDYFILE: &str = "/etc/caddy/Caddyfile";

/// Held across one whole change of the Caddyfile (read, write, reload, the check after it, the way back)
pub fn lock() -> &'static tokio::sync::Mutex<()> {
    static L: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// The last lines of a tool's output, on one line
pub fn tail(s: &str, n: usize) -> String {
    let v: Vec<&str> = s
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(n)
        .collect();
    v.into_iter().rev().collect::<Vec<_>>().join(" | ")
}

/// `content` in a new file next to `path` with a name of its own (two writers never share one), synced to disk
/// and readable by Caddy (it runs as its own user)
fn stage(path: &Path, content: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Caddyfile");
    let tmp = dir.join(format!(
        ".{}.{}.{}.kanki-new",
        name,
        std::process::id(),
        crate::util::rand_token(8)
    ));
    let res = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()
    })();
    match res {
        Ok(()) => Ok(tmp),
        Err(e) => {
            crate::sys::remove(&tmp);
            Err(e)
        }
    }
}

/// The staged file becomes `path` in one step (a reader sees the old file or the new one, never half of one)
fn commit(tmp: &Path, path: &Path) -> std::io::Result<()> {
    if let Err(e) = std::fs::rename(tmp, path) {
        crate::sys::remove(tmp);
        return Err(e);
    }
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::File::open(dir)?.sync_all()
}

/// Writes `content` to `path` atomically, without validating it (the way back to a file Caddy ran with)
pub fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let tmp = stage(path, content)?;
    commit(&tmp, path)
}

/// Reload Caddy, or restart it when a reload is refused
pub fn reload() -> Result<(), String> {
    if crate::sys::run("systemctl", &["reload", "caddy"], 60).0 {
        return Ok(());
    }
    let (ok, out) = crate::sys::run("systemctl", &["restart", "caddy"], 90);
    if ok {
        Ok(())
    } else {
        Err(format!("Caddy did not start: {}", tail(&out, 5)))
    }
}

/// The new Caddyfile, validated by Caddy in a file of its own first: the live file only ever holds a config Caddy
/// accepted. Not reloaded (the caller restarts Caddy). Hold `lock()`.
pub fn write_validated(content: &str) -> Result<(), String> {
    let path = Path::new(CADDYFILE);
    let tmp =
        stage(path, content).map_err(|e| format!("cannot write next to {}: {}", CADDYFILE, e))?;
    let t = tmp.to_string_lossy().to_string();
    let (ok, out) = crate::sys::run(
        "caddy",
        &["validate", "--config", &t, "--adapter", "caddyfile"],
        60,
    );
    if !ok {
        crate::sys::remove(&tmp);
        return Err(format!("Caddy rejected the new config: {}", tail(&out, 5)));
    }
    commit(&tmp, path).map_err(|e| format!("cannot write {}: {}", CADDYFILE, e))
}

/// `write_validated`, then Caddy reloads. Hold `lock()`.
pub fn write_and_reload(content: &str) -> Result<(), String> {
    write_validated(content)?;
    reload()
}

/// Puts `old` back (a change that did not work) and reloads Caddy; a failure is logged under `what`. Hold `lock()`.
pub fn restore(what: &str, old: &str) {
    if let Err(e) = write_atomic(Path::new(CADDYFILE), old) {
        eprintln!("{}: the old Caddyfile could not be put back: {}", what, e);
        return;
    }
    if let Err(e) = reload() {
        eprintln!("{}: the old Caddyfile is back but {}", what, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_are_whole_and_leave_no_temp_files() {
        let dir = std::env::temp_dir().join(format!("kanki-caddy-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("Caddyfile");
        write_atomic(&f, "a {\n}\n").unwrap();
        // two writers at once: each through a temp file of its own, the result is one of the two whole
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let f = f.clone();
                std::thread::spawn(move || {
                    write_atomic(&f, &format!("site{} {{\n}}\n", i).repeat(200))
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap().unwrap();
        }
        let t = std::fs::read_to_string(&f).unwrap();
        let first = t.lines().next().unwrap().to_string();
        assert_eq!(t, format!("{}\n}}\n", first).repeat(200));
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "a temp file was left"
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o644
        );
        // a file that cannot be written leaves the old one as it was
        assert!(write_atomic(&dir.join("no/such/dir/Caddyfile"), "x").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(tail("a\nb\n\nc\nd\n", 2), "c | d");
    }

    #[test]
    fn one_change_of_the_caddyfile_at_a_time() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let g = lock().lock().await;
            assert!(lock().try_lock().is_err());
            drop(g);
            assert!(lock().try_lock().is_ok());
        });
    }
}
