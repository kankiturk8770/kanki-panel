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

/// The time of one `ping` reply ("... time=12.3 ms") in whole ms
pub fn ping_ms(out: &str) -> Option<u64> {
    let t = out.split("time=").nth(1)?;
    let v: f64 = t
        .split(|c: char| c.is_whitespace() || c == 'm')
        .next()?
        .parse()
        .ok()?;
    v.is_finite().then(|| v.round() as u64)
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
        assert_eq!(
            ping_ms("64 bytes from 10.88.1.2: icmp_seq=1 ttl=64 time=12.6 ms"),
            Some(13)
        );
        assert_eq!(ping_ms("1 packets transmitted, 0 received"), None);
        assert_eq!(last_line("a\nb\n\n"), "b");
    }
}
