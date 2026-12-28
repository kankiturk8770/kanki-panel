//! An update that can be taken back (4.0). The program that ran until now stays next to the new one as
//! `<program>.prev`; `kanki` › «Go back to the previous version» swaps them. A new program that does not even stay up is
//! taken back by itself: every start after an update is counted in `PENDING` until one has run for `SETTLED`, and at
//! the start after `MAX_STARTS` the previous program is put in its place again.
//!
//! Also here: the `kanki` menu is this program's own installer, so it is written again whenever it differs (before, only
//! the installer wrote it: after months of updates from the panel the menu was months old).
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const PENDING: &str = "/var/lib/kanki/update-pending.json";
const MENU: &str = "/usr/local/bin/kanki";
/// The panel, the node and the server agent of one machine share the program: each of their starts counts
const MAX_STARTS: i64 = 8;
const SETTLED: std::time::Duration = std::time::Duration::from_secs(90);

pub fn prev_of(program: &Path) -> PathBuf {
    let mut s = program.as_os_str().to_owned();
    s.push(".prev");
    PathBuf::from(s)
}

/// Before `next` takes the place of `program`: the one that is there is kept. The same one put in once more (the node and
/// the agent of one server both bring an update, or one is asked for twice) leaves the way back as it is: kept too, it
/// would be a way back to itself
pub fn keep_prev(program: &Path, next: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let now = match std::fs::read(program) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {}", program.display(), e)),
    };
    if now == next {
        return Ok(());
    }
    let prev = prev_of(program);
    std::fs::write(&prev, now)
        .and_then(|()| std::fs::set_permissions(&prev, std::fs::Permissions::from_mode(0o755)))
        .map_err(|e| format!("{}: {}", prev.display(), e))
}

/// The new program is in place: its starts are counted from now
pub fn swapped() {
    let v = json!({ "from": crate::VERSION, "starts": 0, "at": crate::util::now() });
    if let Err(e) = crate::util::write_private(PENDING, &v.to_string()) {
        eprintln!("update: {}: {}", PENDING, e);
    }
}

#[derive(Debug, PartialEq)]
enum Start {
    /// no update waits to settle
    Usual,
    Counted(i64),
    /// the previous program is back in its place
    TakenBack,
}

fn count_start(pending: &Path, program: &Path) -> Result<Start, String> {
    let Ok(t) = std::fs::read_to_string(pending) else {
        return Ok(Start::Usual);
    };
    let mut v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
    let starts = v["starts"].as_i64().unwrap_or(0) + 1;
    let prev = prev_of(program);
    if starts > MAX_STARTS && prev.exists() {
        std::fs::rename(&prev, program).map_err(|e| format!("{}: {}", program.display(), e))?;
        crate::sys::remove(pending);
        return Ok(Start::TakenBack);
    }
    if !v.is_object() {
        v = json!({});
    }
    v["starts"] = json!(starts);
    crate::util::write_private(&pending.to_string_lossy(), &v.to_string())
        .map_err(|e| format!("{}: {}", pending.display(), e))?;
    Ok(Start::Counted(starts))
}

/// First thing at the start of a service: counts it while an update has not settled. Ends the process when the
/// previous program was put back (systemd starts that one).
pub fn boot_guard() {
    let program = match crate::util::exe_path() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("update: this program's path is unknown: {}", e);
            return;
        }
    };
    match count_start(Path::new(PENDING), &program) {
        Ok(Start::TakenBack) => {
            eprintln!(
                "update: version {} did not stay up: the previous program is back in its place",
                crate::VERSION
            );
            std::process::exit(1);
        }
        Ok(_) => {}
        Err(e) => eprintln!("update: the start after an update was not counted: {}", e),
    }
}

/// The service has been up long enough: the update is settled. Gives the version it came from, once
pub async fn settle() -> Option<String> {
    let t = std::fs::read_to_string(PENDING).ok()?;
    tokio::time::sleep(SETTLED).await;
    crate::sys::remove(Path::new(PENDING));
    let v: Value = serde_json::from_str(&t).ok()?;
    v["from"]
        .as_str()
        .filter(|f| *f != crate::VERSION)
        .map(|f| f.to_string())
}

/// The `kanki` command is this program's installer: written when it is missing or another one
pub fn refresh_menu() {
    use std::os::unix::fs::PermissionsExt;
    // only where Kanki is installed (a test or a build machine has no menu to refresh)
    if !Path::new("/etc/kanki").is_dir() || !crate::util::is_root() {
        return;
    }
    let want = crate::servers::INSTALL_SH;
    if std::fs::read_to_string(MENU).is_ok_and(|t| t == want) {
        return;
    }
    let tmp = format!("{}.{}.new", MENU, std::process::id());
    let r = std::fs::write(&tmp, want)
        .and_then(|()| std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)))
        .and_then(|()| std::fs::rename(&tmp, MENU));
    match r {
        Ok(()) => eprintln!(
            "the `kanki` menu is now the one of version {}",
            crate::VERSION
        ),
        Err(e) => {
            crate::sys::remove(Path::new(&tmp));
            eprintln!("{}: {}", MENU, e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_does_not_stay_up_is_taken_back() {
        let d = std::env::temp_dir().join(format!("kanki-selfup-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&d).unwrap();
        let (bin, pending) = (d.join("kanki-panel"), d.join("pending.json"));
        std::fs::write(&bin, "old").unwrap();
        // no update: nothing is counted
        assert_eq!(count_start(&pending, &bin), Ok(Start::Usual));
        keep_prev(&bin, b"the next one").unwrap();
        std::fs::write(&bin, "new").unwrap();
        std::fs::write(&pending, r#"{"from":"1.0.0","starts":0}"#).unwrap();
        for i in 1..=MAX_STARTS {
            assert_eq!(count_start(&pending, &bin), Ok(Start::Counted(i)));
            assert_eq!(std::fs::read_to_string(&bin).unwrap(), "new");
        }
        assert_eq!(count_start(&pending, &bin), Ok(Start::TakenBack));
        assert_eq!(std::fs::read_to_string(&bin).unwrap(), "old");
        assert!(!pending.exists() && !prev_of(&bin).exists());
        // and the old one then starts as always
        assert_eq!(count_start(&pending, &bin), Ok(Start::Usual));
        // no previous program: the new one keeps trying, nothing is lost
        std::fs::write(&pending, r#"{"starts":99}"#).unwrap();
        assert_eq!(count_start(&pending, &bin), Ok(Start::Counted(100)));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
