//! The panel's own program: swapped, checked, its leftovers
/// The file this program runs from. When it was replaced while running (an update, or the other Kanki
/// service of the same machine updated the shared file), Linux names it "<path> (deleted)": the path
/// itself is what is meant.
pub fn exe_path() -> std::io::Result<std::path::PathBuf> {
    let p = std::env::current_exe()?;
    let s = p.to_string_lossy();
    Ok(match s.strip_suffix(" (deleted)") {
        Some(real) => std::path::PathBuf::from(real),
        None => p,
    })
}

/// Puts `bytes` in place of the program file `path` (mode 755). Written to a temporary file of this
/// process first and renamed over it: a crash never leaves half a program, and two updates of the same
/// file at once (the node and the agent of one server) never write into one temporary file. The new
/// program must start on this server (`version`) before it replaces the old one, so a broken download
/// or a build for another machine leaves the server running as it was. Nothing else is touched: the
/// settings (`/etc/kanki/*.env`, the saved tunnels) stay as they are.
pub fn swap_program(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    // the program that runs now stays next to it: without a way back nothing is replaced
    crate::selfup::keep_prev(path, bytes)?;
    swap_program_as(path, bytes, "kanki-panel")?;
    crate::selfup::swapped();
    Ok(())
}

/// Is this process root?
pub fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail
    unsafe { libc::geteuid() == 0 }
}

/// `swap_program` for a program whose `version` answers "`name` <version>" (kanki-tunnel's too)
pub fn swap_program_as(
    path: &std::path::Path,
    bytes: &[u8],
    name_word: &str,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "kanki-panel".into());
    clean_stale_updates(path, &name);
    let tmp = path.with_file_name(format!(".{}.{}.new", name, std::process::id()));
    let written = (|| {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o755)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        f.sync_all()
    })();
    if let Err(e) = written {
        crate::sys::remove(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = check_program_as(&tmp, std::time::Duration::from_secs(20), name_word) {
        crate::sys::remove(&tmp);
        return Err(format!(
            "the new program does not start on this server, kept the old one: {}",
            e
        ));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        crate::sys::remove(&tmp);
        e.to_string()
    })
}

/// Runs `<path> version` and expects "`name_word` <version>" (kanki-panel, kanki-tunnel) within `limit`: the version
pub fn check_program_as(
    path: &std::path::Path,
    limit: std::time::Duration,
    name_word: &str,
) -> Result<String, String> {
    use std::io::Read;
    // a file written just now can be "busy" for a moment: a fork of another thread made while it was open for
    // writing holds a copy of that descriptor until its exec closes it
    let mut tries = 0;
    let mut child = loop {
        let r = std::process::Command::new(path)
            .arg("version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        match r {
            Ok(c) => break c,
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let end = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it did not answer in time".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let mut out = String::new();
    if let Some(mut o) = child.stdout.take() {
        let _ = o.read_to_string(&mut out);
    }
    out.trim_start()
        .strip_prefix(name_word)
        .filter(|r| status.success() && r.starts_with(' '))
        .map(|r| r.split_whitespace().next().unwrap_or("").to_string())
        .ok_or_else(|| {
            format!(
                "it answered {:?}",
                out.trim().chars().take(80).collect::<String>()
            )
        })
}

/// Temporary files of updates that were cut off (a crash, a full disk) are removed; one younger than
/// ten minutes may belong to an update running right now (the other service of this machine) and stays
pub(super) fn clean_stale_updates(path: &std::path::Path, name: &str) {
    let Some(dir) = path.parent() else { return };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = format!(".{}.", name);
    for e in rd.flatten() {
        let f = e.file_name().to_string_lossy().to_string();
        if !f.starts_with(&prefix) || !f.ends_with(".new") {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|a| a.as_secs() > 600)
            .unwrap_or(false);
        if old {
            crate::sys::remove(&e.path());
        }
    }
}

/// What earlier versions left behind on a server: `etc` = Kanki's settings folder, `bin` = the folder of its programs. Only
/// an empty folder goes, and of the compiled scripts only Kanki's own (the watcher of before 3.0)
pub fn clean_leftovers(etc: &std::path::Path, bin: &std::path::Path) {
    let cache = bin.join("__pycache__");
    if let Ok(rd) = std::fs::read_dir(&cache) {
        for e in rd.flatten() {
            let f = e.file_name().to_string_lossy().to_string();
            if f.starts_with("kanki-watch.") && f.ends_with(".pyc") {
                crate::sys::remove(&e.path());
            }
        }
    }
    for d in [etc.join("hy2tun"), etc.join("kup"), cache] {
        let empty = std::fs::read_dir(&d).is_ok_and(|mut r| r.next().is_none());
        if empty {
            if let Err(e) = std::fs::remove_dir(&d) {
                eprintln!("leftovers: {}: {}", d.display(), e);
            }
        }
    }
}

/// The Kanki service this process runs as
fn own_service() -> &'static str {
    match std::env::args().nth(1).as_deref() {
        Some("node") => "kanki-node",
        Some("tunnel-agent") => "kanki-tunnel",
        _ => "kanki-panel",
    }
}

/// This service starts again, with the program that is in its place now. systemd is asked to do it: a program that just
/// ends counts as one more crash, and the more of them, the longer systemd waits (up to a minute, `RestartSteps`).
/// Where it cannot be asked, ending is enough (`RestartForceExitStatus=0`). Blocking.
pub fn restart_me() -> ! {
    let unit = format!("{}.service", own_service());
    let here = std::fs::read_to_string("/proc/self/cgroup")
        .is_ok_and(|c| c.lines().any(|l| l.ends_with(&format!("/{}", unit))));
    if here {
        crate::sys::logged(
            "restart",
            "systemctl",
            &["--no-block", "restart", &unit],
            15,
        );
    }
    std::process::exit(0)
}

/// After the program file was replaced: the other Kanki services of this machine that run the same
/// file (the node and the tunnel agent) restart onto the new one, so no old copy keeps running (and
/// keeps its disk space) and both parts of the server run one version. Only running ones restart.
pub fn restart_siblings() {
    let me = own_service();
    let others: Vec<&str> = ["kanki-node", "kanki-tunnel"]
        .into_iter()
        .filter(|u| *u != me)
        .collect();
    let mut args = vec!["--no-block", "try-restart"];
    args.extend(others);
    let _ = std::process::Command::new("systemctl")
        .args(&args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}
