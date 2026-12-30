//! Files that hold secrets, and commands of the system
use super::*;

/// An exclusive `flock` on a lock file of its own (0600), held until dropped: one read-change-write of a shared file
/// at a time across processes (the panel, a CLI command, the node, the tunnel agent)
pub struct ExLock(pub(super) std::fs::File);

impl ExLock {
    /// Waits for the lock on `path` (made when missing)
    pub fn take(path: &str) -> std::io::Result<ExLock> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(path)?;
        // SAFETY: the descriptor belongs to `f`, which the guard keeps open until it unlocks it
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(ExLock(f))
    }
}

impl Drop for ExLock {
    fn drop(&mut self) {
        unlock(&self.0);
    }
}

/// A shared `flock` on the lock file of another program (kanki-tunnel), held until dropped: that program changes nothing
/// of what the file guards meanwhile
#[derive(Debug)]
pub struct SharedLock(std::fs::File);

impl SharedLock {
    /// Never waits: the other program may be asking for this one's lock at the same moment. `WouldBlock` = it is changing
    /// things right now, None = there is no such file
    pub fn try_take(path: &str) -> std::io::Result<Option<SharedLock>> {
        use std::os::unix::io::AsRawFd;
        let f = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        // SAFETY: the descriptor belongs to `f`, which the guard keeps open until it unlocks it
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Some(SharedLock(f)))
    }
}

impl Drop for SharedLock {
    fn drop(&mut self) {
        unlock(&self.0);
    }
}

fn unlock(f: &std::fs::File) {
    use std::os::unix::io::AsRawFd;
    // SAFETY: the file is open; a child that is just being started may still hold a copy, so it is unlocked by name
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_UN) } != 0 {
        eprintln!(
            "a file lock could not be released: {}",
            std::io::Error::last_os_error()
        );
    }
}

/// Writes `text` to `path` readable by its owner only (0600): a temp file in the same directory (made 0600 before
/// a byte is written), fsync, then rename over the old file, so a reader never sees half a file and a crash never
/// leaves an empty one.
pub fn write_private(path: &str, text: &str) -> std::io::Result<()> {
    write_private_bytes(path, text.as_bytes())
}

pub fn write_private_bytes(path: &str, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let p = std::path::Path::new(path);
    // the file keeps its owner (Hysteria's config belongs to the `hysteria` user, which must still read it)
    let owner = std::fs::metadata(p).ok().map(|m| (m.uid(), m.gid()));
    let dir = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(
        ".{}.{}.{}.tmp",
        name,
        std::process::id(),
        rand_token(6)
    ));
    let res = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        if let Some((u, g)) = owner {
            std::os::unix::fs::fchown(&f, Some(u), Some(g))?;
        }
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, p)?;
        if let Ok(d) = std::fs::File::open(dir) {
            d.sync_all()?;
        }
        Ok(())
    })();
    if res.is_err() {
        if let Err(e) = std::fs::remove_file(&tmp) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("could not remove {}: {}", tmp.display(), e);
            }
        }
    }
    res
}

/// Overwrites a file with zeros (synced) before removing it: a snapshot of the database or a key never stays
/// readable in free blocks of the data folder as long as the filesystem writes in place
pub fn shred_remove(path: &str) -> std::io::Result<()> {
    use std::io::Write;
    let len = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    {
        let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
        let zero = vec![0u8; 64 << 10];
        let mut left = len;
        while left > 0 {
            let n = left.min(zero.len() as u64) as usize;
            f.write_all(&zero[..n])?;
            left -= n as u64;
        }
        f.sync_all()?;
    }
    std::fs::remove_file(path)
}

/// The id of a system group (None when there is no such group)
pub fn gid_of(group: &str) -> Option<u32> {
    let c = std::ffi::CString::new(group).ok()?;
    let mut buf = vec![0 as libc::c_char; 4096];
    loop {
        // SAFETY: an all-zero `group` is a valid value of this plain C struct; getgrnam_r fills it
        let mut gr: libc::group = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::group = std::ptr::null_mut();
        // SAFETY: `c` is NUL-terminated and outlives the call; `gr`, `buf` (with its true length) and `found` are
        // ours and live across it. The reentrant call writes only into them (getgrnam's static buffer is shared by
        // every thread and could be overwritten while it is read).
        let r = unsafe {
            libc::getgrnam_r(c.as_ptr(), &mut gr, buf.as_mut_ptr(), buf.len(), &mut found)
        };
        if r == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 4, 0);
            continue;
        }
        if r != 0 {
            eprintln!("group {}: {}", group, std::io::Error::from_raw_os_error(r));
            return None;
        }
        return (!found.is_null()).then_some(gr.gr_gid);
    }
}

/// `path` flushed to disk (before it is renamed into place: after a crash the new name never holds a file whose
/// data was not written yet)
pub fn sync_path(path: &str) -> std::io::Result<()> {
    std::fs::File::open(path)?.sync_all()
}

/// A config a service of its own reads (Hysteria runs as `hysteria`): owned by root, group of the service,
/// 0640 (no one else reads it). Without that group the file is left as it is.
pub fn service_readable(path: &str, group: &str) -> std::io::Result<()> {
    let Some(gid) = gid_of(group) else {
        return Ok(());
    };
    match std::os::unix::fs::chown(path, Some(0), Some(gid)) {
        Ok(()) => chmod_if_present(path, 0o640),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Sets `mode` on `path` when it exists (a missing file is fine: nothing to protect)
pub fn chmod_if_present(path: &str, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(m) if m.permissions().mode() & 0o7777 == mode => Ok(()),
        Ok(_) => std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Runs `prog` with `args` (never through a shell) and `env`, stdin closed, for at most `limit`: (exit status was 0,
/// stdout followed by stderr, trimmed). A program that does not finish in time is killed: Err. Its output is read
/// while it runs, so a chatty one never blocks on a full pipe.
pub fn run_cmd(
    prog: &str,
    args: &[&str],
    env: &[(&str, &str)],
    limit: std::time::Duration,
) -> Result<(bool, String), String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = std::process::Command::new(prog)
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {}", prog, e))?;
    let pipe = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                // at most 4 MiB is kept; a read error ends the output there
                if let Err(e) = r.by_ref().take(4 << 20).read_to_end(&mut buf) {
                    buf.extend_from_slice(format!("\n(output cut: {})", e).as_bytes());
                }
            }
            buf
        })
    };
    let out = pipe(
        child
            .stdout
            .take()
            .map(|o| Box::new(o) as Box<dyn Read + Send>),
    );
    let err = pipe(
        child
            .stderr
            .take()
            .map(|o| Box::new(o) as Box<dyn Read + Send>),
    );
    let end = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Ok(s),
            Ok(None) if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            Ok(None) => {
                if let Err(e) = child.kill() {
                    eprintln!("{}: could not be stopped: {}", prog, e);
                }
                if let Err(e) = child.wait() {
                    eprintln!("{}: {}", prog, e);
                }
                break Err(format!(
                    "{} did not finish within {} s",
                    prog,
                    limit.as_secs()
                ));
            }
            Err(e) => break Err(format!("{}: {}", prog, e)),
        }
    };
    let mut text = String::from_utf8_lossy(&out.join().unwrap_or_default()).to_string();
    text.push_str(&String::from_utf8_lossy(&err.join().unwrap_or_default()));
    status.map(|s| (s.success(), text.trim().to_string()))
}

/// A directory only its owner can enter (0700), made when missing
pub fn private_dir(path: &str) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
    {
        Ok(()) => chmod_if_present(path, 0o700),
        Err(e) => Err(e),
    }
}

pub fn load_env(path: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    // read as bytes: one line that is not valid UTF-8 (a name typed in another encoding) must not
    // make the whole file unreadable (the panel then came up on the default port behind Caddy)
    if let Ok(raw) = std::fs::read(path) {
        let t = String::from_utf8_lossy(&raw);
        for line in t.lines() {
            let l = line.trim();
            if l.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = l.split_once('=') {
                m.insert(k.trim().to_string(), v.trim().trim_matches('"').to_string());
            }
        }
    }
    m
}
