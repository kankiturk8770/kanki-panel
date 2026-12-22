//! Running system programs (the firewall, certificates, the tunnel workers): never through a shell, always
//! with a time limit, and a failure is logged with what was being done, never dropped.
use std::time::Duration;

/// `prog args...` for at most `secs`: (exit status 0, stdout + stderr)
pub fn run(prog: &str, args: &[&str], secs: u64) -> (bool, String) {
    match crate::util::run_cmd(prog, args, &[], Duration::from_secs(secs)) {
        Ok(r) => r,
        Err(e) => (false, e),
    }
}

/// The same with environment variables
pub fn run_env(prog: &str, args: &[&str], env: &[(&str, &str)], secs: u64) -> (bool, String) {
    match crate::util::run_cmd(prog, args, env, Duration::from_secs(secs)) {
        Ok(r) => r,
        Err(e) => (false, e),
    }
}

/// Runs it and logs a failure under `what` (its last line); true when it worked
pub fn logged(what: &str, prog: &str, args: &[&str], secs: u64) -> bool {
    let (ok, out) = run(prog, args, secs);
    if !ok {
        eprintln!(
            "{}: {} {} failed: {}",
            what,
            prog,
            args.join(" "),
            last_line(&out)
        );
    }
    ok
}

/// The last line with text in it (what a failing tool says last is usually why)
pub fn last_line(out: &str) -> String {
    out.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("no output")
        .chars()
        .take(300)
        .collect()
}

/// The number of the process a service runs now. 4.3: read from the kernel (a running service has its control group, a
/// stopped one has none), not asked of systemctl: that is a start of a program every few seconds.
pub fn service_pid(unit: &str) -> Option<u32> {
    for slice in [
        "/sys/fs/cgroup/system.slice",
        "/sys/fs/cgroup/systemd/system.slice",
    ] {
        if std::path::Path::new(slice).is_dir() {
            return std::fs::read_to_string(format!("{}/{}/cgroup.procs", slice, unit))
                .ok()
                .and_then(|procs| first_pid(&procs));
        }
    }
    let (ok, out) = run("systemctl", &["show", "-p", "MainPID", "--value", unit], 15);
    first_pid(&out).filter(|_| ok)
}

/// … and that process by a name no other one has: this boot, its number and when it started ("" = none runs)
pub fn service_run(unit: &str) -> String {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    match service_pid(unit) {
        Some(pid) => run_name(
            &read("/proc/sys/kernel/random/boot_id"),
            pid,
            &read(&format!("/proc/{}/stat", pid)),
        ),
        None => String::new(),
    }
}

fn first_pid(procs: &str) -> Option<u32> {
    procs.lines().next()?.trim().parse().ok().filter(|p| *p > 0)
}

/// `stat` is /proc/<pid>/stat: the name in brackets may hold anything, the 20th value after it is the start time
fn run_name(boot: &str, pid: u32, stat: &str) -> String {
    let started = stat
        .rsplit_once(')')
        .and_then(|x| x.1.split_whitespace().nth(19));
    match started {
        Some(t) => format!(
            "{}-{}-{}",
            boot.trim().chars().take(8).collect::<String>(),
            pid,
            t
        ),
        None => String::new(),
    }
}

/// Is `tool` an executable file in PATH (or under the usual system directories)?
pub fn have(tool: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var("PATH").unwrap_or_default();
    let found = path
        .split(':')
        .chain([
            "/usr/local/sbin",
            "/usr/local/bin",
            "/usr/sbin",
            "/usr/bin",
            "/sbin",
            "/bin",
        ])
        .filter(|d| !d.is_empty())
        .any(|d| {
            std::fs::metadata(std::path::Path::new(d).join(tool))
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        });
    found
}

/// A file that should go: logged when it is there and cannot be removed
pub fn remove(path: &std::path::Path) {
    if let Err(e) = std::fs::remove_file(path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("cannot remove {}: {}", path.display(), e);
        }
    }
}

/// `pkg` is there (`here`), or is installed now (apt, without questions; the package list is refreshed once
/// when the first try fails). Failures are logged under `what`. Blocking.
pub fn apt_ensure(what: &str, pkg: &str, here: impl Fn() -> bool) -> bool {
    if here() {
        return true;
    }
    eprintln!("{}: installing {} ...", what, pkg);
    let env = [("DEBIAN_FRONTEND", "noninteractive")];
    let install = || run_env("apt-get", &["install", "-y", "-qq", pkg], &env, 240);
    if !install().0 {
        let (ok, out) = run_env("apt-get", &["update", "-qq"], &env, 240);
        if !ok {
            eprintln!("{}: apt-get update failed: {}", what, last_line(&out));
        }
        let (ok, out) = install();
        if !ok {
            eprintln!(
                "{}: apt-get install {} failed: {}",
                what,
                pkg,
                last_line(&out)
            );
        }
    }
    here()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_run_without_a_shell_and_their_failures_are_seen() {
        let (ok, out) = run("echo", &["a; rm -rf /", "$(id)"], 5);
        assert!(ok);
        assert_eq!(out, "a; rm -rf / $(id)");
        assert!(!run("false", &[], 5).0);
        assert!(!run("/nonexistent/prog", &[], 5).0);
        let (ok, out) = run("sleep", &["5"], 1);
        assert!(!ok && out.contains("did not finish"));
        assert!(have("sh") && !have("no-such-tool-here"));
        assert_eq!(last_line("a\nb\n\n"), "b");
    }

    #[test]
    fn a_running_process_has_a_name_of_its_own() {
        let stat =
            "4711 (xray (x) 9) S 1 4711 4711 0 -1 4194560 9 0 0 0 1 2 0 0 20 0 8 0 88123 126 5";
        assert_eq!(
            run_name("abcdef01-2345\n", 4711, stat),
            "abcdef01-4711-88123"
        );
        assert_eq!(run_name("abcdef01", 4711, ""), "");
        assert_eq!(first_pid("4711\n4712\n"), Some(4711));
        assert_eq!((first_pid("0\n"), first_pid("")), (None, None));
        assert_eq!(service_run("no-such-service-here.service"), "");
        // the kernel's own words about this very process
        let me = std::process::id();
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
        assert!(run_name("b", me, &stat).starts_with(&format!("b-{}-", me)));
    }
}
