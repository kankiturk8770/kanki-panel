//! One run of the installer (`install.sh`, carried in this program) in the background: the VPN part of a server, or
//! one more core on a server that already runs it. It runs as its own systemd unit, so a restart of the program that
//! started it does not cut it off, and leaves its state in files the next report reads:
//! `<name>.json` (the request and when it started), `.log`, `.exit` (its exit code), `.sh`, `.env` (its settings).
use serde_json::{json, Value};

const DIR: &str = "/var/lib/kanki";
/// A run with no exit code after this long was cut off (a reboot)
const CUT_OFF: i64 = 3600;
/// The lines of the log's end shown in the panel
const TAIL: usize = 12;

/// The files of one kind of run
pub struct Job {
    name: String,
}

impl Job {
    pub fn new(name: &str) -> Job {
        Job {
            name: name.to_string(),
        }
    }

    pub fn file(&self, ext: &str) -> String {
        format!("{}/{}.{}", DIR, self.name, ext)
    }

    /// Every file a run leaves
    pub fn files(&self) -> Vec<String> {
        ["json", "log", "exit", "sh", "env"]
            .iter()
            .map(|x| self.file(x))
            .collect()
    }

    /// Forgets the last run (its files go)
    pub fn clear(&self) {
        for f in self.files() {
            crate::sys::remove(std::path::Path::new(&f));
        }
    }

    /// The last run: {req, started, state: running|done|failed, code, tail} (Null = none)
    pub fn status(&self) -> Value {
        let read = |ext: &str| std::fs::read_to_string(self.file(ext)).ok();
        let Some(v) = read("json").and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
            return Value::Null;
        };
        status_of(
            v,
            &read("log").unwrap_or_default(),
            read("exit").and_then(|c| c.trim().parse().ok()),
            crate::util::now(),
        )
    }

    /// Starts the installer with these settings. The same request (`req`) is started once. Blocking, returns at once.
    pub fn start(&self, req: i64, env: &[(&'static str, String)]) -> Result<(), String> {
        let last = std::fs::read_to_string(self.file("json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v["req"].as_i64());
        if last == Some(req) {
            return Ok(());
        }
        let io = |what: &str, e: std::io::Error| format!("{}: {}", what, e);
        std::fs::create_dir_all(DIR).map_err(|e| io(DIR, e))?;
        let script = self.file("sh");
        crate::util::write_private(&script, crate::servers::INSTALL_SH)
            .map_err(|e| io(&script, e))?;
        crate::hy2::remove_if_present(&self.file("exit")).map_err(|e| io("exit file", e))?;
        crate::util::write_private(&self.file("log"), "").map_err(|e| io("log file", e))?;
        // the settings (a join secret may be among them) go in a file only root reads, never on a command line any
        // user of the machine can list
        let env_file = self.file("env");
        let text: String = env.iter().map(|(k, v)| format!("{}={}\n", k, v)).collect();
        crate::util::write_private(&env_file, &text).map_err(|e| io(&env_file, e))?;
        let inner = self.command();
        let unit = format!("kanki-{}-{}", self.name, req);
        let by_systemd = std::process::Command::new("systemd-run")
            .args([
                "--unit",
                &unit,
                "--collect",
                "--quiet",
                "-p",
                &format!("EnvironmentFile={}", env_file),
                "/bin/sh",
                "-c",
                &inner,
            ])
            .stdin(std::process::Stdio::null())
            .status();
        match by_systemd {
            Ok(st) if st.success() => {}
            _ => {
                // no systemd-run: a detached shell, the settings in its environment
                std::process::Command::new("setsid")
                    .args(["-f", "/bin/sh", "-c", &inner])
                    .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .map_err(|e| e.to_string())?;
            }
        }
        // marked as started only once it really started (a failed start is tried again)
        crate::util::write_private(
            &self.file("json"),
            &json!({ "req": req, "started": crate::util::now() }).to_string(),
        )
        .map_err(|e| io("state file", e))
    }

    /// What the unit runs: only fixed paths of this program, never a setting
    pub fn command(&self) -> String {
        format!(
            "bash {} > {} 2>&1 < /dev/null; echo $? > {}",
            self.file("sh"),
            self.file("log"),
            self.file("exit")
        )
    }
}

fn status_of(mut v: Value, log: &str, exit: Option<i32>, now: i64) -> Value {
    if !v.is_object() {
        return Value::Null;
    }
    // the installer's colours out, the last lines in
    let mut clean = String::with_capacity(log.len());
    let mut rest = log;
    while let Some(i) = rest.find("\u{1b}[") {
        clean.push_str(&rest[..i]);
        rest = &rest[i + 2..];
        match rest.find('m') {
            Some(j) => rest = &rest[j + 1..],
            None => rest = "",
        }
    }
    clean.push_str(rest);
    let lines: Vec<&str> = clean.lines().filter(|l| !l.trim().is_empty()).collect();
    v["tail"] = json!(lines[lines.len().saturating_sub(TAIL)..].join("\n"));
    match exit {
        Some(0) => v["state"] = json!("done"),
        Some(c) => {
            v["state"] = json!("failed");
            v["code"] = json!(c);
        }
        None => {
            let started = v["started"].as_i64().unwrap_or(0);
            v["state"] = json!(if now - started > CUT_OFF {
                "failed"
            } else {
                "running"
            });
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_running_done_failed_or_cut_off() {
        let v = json!({ "req": 7, "started": 1000 });
        let log = "\u{1b}[1;33m>> one\u{1b}[0m\n\n\u{1b}[1;31m[x] two\u{1b}[0m\n";
        let s = status_of(v.clone(), log, None, 1010);
        assert_eq!(
            (s["state"].as_str(), s["tail"].as_str()),
            (Some("running"), Some(">> one\n[x] two"))
        );
        assert_eq!(
            status_of(v.clone(), log, None, 1000 + CUT_OFF + 1)["state"],
            "failed"
        );
        assert_eq!(
            status_of(v.clone(), log, Some(0), 9_999_999)["state"],
            "done"
        );
        let s = status_of(v, log, Some(3), 1010);
        assert_eq!(
            (s["state"].as_str(), s["code"].as_i64()),
            (Some("failed"), Some(3))
        );
        assert_eq!(status_of(json!("x"), "", None, 0), Value::Null);
    }

    #[test]
    fn the_command_holds_fixed_paths_only() {
        let j = Job::new("core-hy2");
        assert_eq!(
            j.command(),
            "bash /var/lib/kanki/core-hy2.sh > /var/lib/kanki/core-hy2.log 2>&1 < /dev/null; echo $? > /var/lib/kanki/core-hy2.exit"
        );
    }
}
