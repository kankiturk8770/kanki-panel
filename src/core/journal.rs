//! Emptying the logs of this machine, on the admin's order: the journal of systemd (every unit's, which is where Kanki,
//! its cores and the web server write), the copy rsyslog keeps of it, and Kanki's own files.
//!
//! A log somebody is writing to is emptied, never removed: what is written next is there. The record of who signed in on
//! the machine (auth.log, wtmp) stays: it is what tells of a stranger.
use std::path::{Path, PathBuf};

/// Folders and the beginnings of the files in them that are logs
const FILES: &[(&str, &str)] = &[
    ("/var/log/caddy", ""),
    ("/var/log", "syslog"),
    ("/var/lib/kanki", "core-"),
    ("/var/lib/kanki", "upkeep-"),
];

/// Is this name an old part of a log (`syslog.1`, `access.log.3.gz`, `x-2026-10-05T10.log.gz`)?
fn rotated(name: &str) -> bool {
    name.ends_with(".gz")
        || name
            .rsplit_once('.')
            .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}

/// Empties the logs in `dir` whose name begins with `head`; old parts go. What could not be done is an error.
fn empty(dir: &Path, head: &str) -> Vec<String> {
    let Ok(list) = std::fs::read_dir(dir) else {
        // no such folder: nothing logs there
        return vec![];
    };
    let mut errs = vec![];
    for f in list.flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        let is_file = f.file_type().is_ok_and(|t| t.is_file());
        let is_log = name.contains(".log") || name.starts_with("syslog");
        if !is_file || !is_log || !name.starts_with(head) {
            continue;
        }
        let path: PathBuf = f.path();
        let r = if rotated(&name) {
            std::fs::remove_file(&path)
        } else {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .and_then(|f| f.set_len(0))
        };
        if let Err(e) = r {
            errs.push(format!("{}: {}", path.display(), e));
        }
    }
    errs
}

/// Empties every log of this machine. Blocking.
pub fn clear() -> Result<(), String> {
    let mut errs: Vec<String> = FILES
        .iter()
        .flat_map(|(dir, head)| empty(Path::new(dir), head))
        .collect();
    // the open journal files are closed first: only closed ones can go
    if crate::sys::have("journalctl") {
        let (ok, out) = crate::sys::run("journalctl", &["--rotate", "--vacuum-size=1"], 60);
        if !ok {
            errs.push(format!("journalctl: {}", crate::sys::last_line(&out)));
        }
    }
    if errs.is_empty() {
        eprintln!("the logs of this server were cleared by the admin");
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_in_use_is_emptied_and_its_old_parts_go() {
        use std::io::Write;
        let d = std::env::temp_dir().join(format!("kanki-logs-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(d.join("a.log.d")).unwrap();
        for f in [
            "core-hy2.log",
            "core-hy2.log.1",
            "core-wg.log.2.gz",
            "core-hy2.json",
            "other.log",
        ] {
            std::fs::write(d.join(f), "text\n").unwrap();
        }
        let mut open = std::fs::OpenOptions::new()
            .append(true)
            .open(d.join("core-hy2.log"))
            .unwrap();
        assert!(empty(&d, "core-").is_empty());
        open.write_all(b"new\n").unwrap();
        let read = |f: &str| std::fs::read_to_string(d.join(f)).unwrap_or_else(|_| "gone".into());
        assert_eq!(read("core-hy2.log"), "new\n");
        assert_eq!(
            (read("core-hy2.log.1"), read("core-wg.log.2.gz")),
            ("gone".into(), "gone".into())
        );
        assert_eq!(
            (read("core-hy2.json"), read("other.log")),
            ("text\n".into(), "text\n".into())
        );
        assert!(empty(&d.join("nowhere"), "").is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
