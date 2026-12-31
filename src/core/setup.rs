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

    /// The last run: {req, started, version (of the program that started it), state: running|done|failed, code, tail}
    /// (Null = none)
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
            &json!({ "req": req, "started": crate::util::now(), "version": env!("CARGO_PKG_VERSION") }).to_string(),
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

    const SH: &str = include_str!("../../install.sh");

    /// The installer and the program write the same files: whichever wrote last, the server runs the same way
    #[test]
    fn the_installer_writes_what_the_program_writes() {
        assert!(SH.contains(crate::admin::SERVICE_RULES));
        assert!(SH.contains(crate::hy2::UNIT_MORE));
        // one hook, for a new server and for a restored one: whole files, and nobody on Hysteria2 is disconnected
        let hook = crate::domain::tls_hook("$1")
            .replace("$f", "\\$f")
            .replace(crate::domain::TLS_DIR, "$TLS");
        assert!(SH.contains(&hook), "{}", hook);
        assert_eq!(SH.matches("cp -L /etc/letsencrypt/live/").count(), 1);
        assert_eq!(SH.matches("\n    cert_hook \"$DOMAIN\"\n").count(), 1);
    }

    /// One function of install.sh, its paths under `root`
    fn sh_function(name: &str, root: &str) -> String {
        let at = SH
            .find(&format!("\n{}(){{", name))
            .unwrap_or_else(|| panic!("no {}", name));
        let line = 1 + SH[at + 1..].find('\n').expect("its first line");
        let end = if SH[at..at + line].ends_with('}') {
            line + 1
        } else {
            SH[at..].find("\n}\n").expect("its end") + 3
        };
        ["/etc/", "/sys/", "/boot"]
            .iter()
            .fold(SH[at..at + end].to_string(), |f, dir| {
                f.replace(dir, &format!("{}{}", root, dir))
            })
    }

    /// A folder for a test to play a server in
    fn folder() -> (std::path::PathBuf, String) {
        let root = std::env::temp_dir().join(format!("kanki-setup-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&root).unwrap();
        let at = root.to_string_lossy().to_string();
        (root, at)
    }

    /// `renew_amneziawg` on a server with an older AmneziaWG (`play` says what is different there): apt, dkms, the services
    /// and the kernel only write down what they are asked. What it did, and what it said last
    fn renewal(play: &str) -> (Vec<String>, String) {
        let (root, at) = folder();
        for d in ["sys/module/amneziawg", "boot"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("sys/module/amneziawg/srcversion"), "old\n").unwrap();
        for f in ["awg0.conf", "calls", "boot/vmlinuz-5.15.0-91-generic"] {
            std::fs::write(root.join(f), "").unwrap();
        }
        let mut sh = format!(
            r#"set -e
AWG_CONF={at}/awg0.conf; did(){{ echo "$*" >> {at}/calls; }}
say(){{ :; }}; ok(){{ echo "ok: $*"; }}; warn(){{ echo "warn: $*"; }}; die(){{ echo "die: $*"; exit 1; }}
uname(){{ echo 5.15.0-91-generic; }}
apt-get(){{ case "$*" in *download*) touch amneziawg-dkms_2_all.deb ;; *amneziawg-dkms*) did install ;; esac; }}
apt-cache(){{ echo "  Candidate: 2"; }}
apt-mark(){{ did "$1"; }}
dpkg-query(){{ printf "${{HAVE:-1}}"; }}
dpkg-deb(){{ mkdir -p usr/src/amneziawg-1.0.0; }}
dkms(){{ did "build a copy"; [ -z "$NO_BUILD" ]; }}
modinfo(){{ if [ "$1" = -k ]; then [ -z "$NEXT_WITHOUT" ]; else echo new; fi; }}
modprobe(){{ did "modprobe $*"; }}
systemctl(){{ if [ "$1" = is-active ]; then echo "${{AWG0:-active}}"; else did "$1 awg0"; fi; }}
ip(){{ echo "3: awg0: <UP>"; if [ -n "$TUNNEL" ]; then echo "4: $TUNNEL: <UP>"; fi; }}
add-apt-repository(){{ :; }}
"#
        );
        for f in [
            "awg_dkms",
            "next_kernel",
            "awg_source",
            "awg_install",
            "awg_fits",
            "renew_amneziawg",
        ] {
            sh += &sh_function(f, &at);
        }
        let (_, out) = crate::sys::run(
            "bash",
            &["-c", &format!("{}\n{}\nrenew_amneziawg\n", sh, play)],
            20,
        );
        let calls = std::fs::read_to_string(root.join("calls")).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        (
            calls.lines().map(str::to_string).collect(),
            out.lines().last().unwrap_or_default().to_string(),
        )
    }

    /// 4.6.8: the package of AmneziaWG takes the module that works off the disk before it builds its own. Where that failed
    /// (4.6.7, old kernels of Ubuntu 22.04), the server had none after its next reboot, and apt failed from then on
    #[test]
    fn an_amneziawg_that_works_is_only_given_up_for_one_that_can_be_built() {
        let (did, said) = renewal("NO_BUILD=1");
        assert_eq!(did, ["build a copy", "hold"], "{}", said);
        assert!(
            said.contains("cannot be built") && said.contains("stays"),
            "{}",
            said
        );
        let fits = ["build a copy", "unhold", "install"];
        let swap = ["modprobe -r amneziawg", "modprobe amneziawg"];
        let (did, said) = renewal("");
        let all = [&fits[..], &["stop awg0"], &swap, &["start awg0"]].concat();
        assert_eq!(did, all, "{}", said);
        // one the admin stopped stays so; one that did not come up, as its module was not there, comes up now
        assert_eq!(renewal("AWG0=inactive").0, [&fits[..], &swap].concat());
        let (did, said) =
            renewal("AWG0=failed; rm \"${AWG_CONF%/*}/sys/module/amneziawg/srcversion\"");
        let up = ["modprobe amneziawg", "start awg0"];
        assert_eq!(did, [&fits[..], &up].concat(), "{}", said);
        // the newest is here already: nothing is built for it again
        assert_eq!(renewal("HAVE=2 AWG0=inactive").0[0], "install");
    }

    /// A tunnel on the same module is never cut: a reboot finishes it, and is only asked for when the tunnel comes back
    #[test]
    fn a_tunnel_on_amneziawg_is_not_cut_by_the_update() {
        for (play, asks) in [
            ("TUNNEL=awgt1", "Restart this server once"),
            ("TUNNEL=awgt1 NEXT_WITHOUT=1", "Do not restart this server"),
        ] {
            let (did, said) = renewal(play);
            assert_eq!(did, ["build a copy", "unhold", "install"], "{}", said);
            assert!(said.contains(asks) && said.contains("awgt1"), "{}", said);
        }
    }

    #[test]
    fn only_the_older_kernels_of_ubuntu_22_04_get_the_older_name_of_the_timer() {
        let (root, at) = folder();
        let conf = root.join("etc/dkms/amneziawg.conf");
        let write = || {
            let (ok, out) = crate::sys::run(
                "bash",
                &["-c", &(sh_function("awg_dkms", &at) + "awg_dkms")],
                20,
            );
            assert!(ok, "{}", out);
        };
        write();
        for (kernel, ubuntu, knows, given) in [
            ("5.15.0-91-generic", true, false, true),
            ("5.15.0-94-generic", true, true, false),
            ("5.15.148", false, false, false),
            ("6.8.0-31-generic", true, false, false),
        ] {
            let h = root.join(kernel).join("include");
            for d in ["generated", "linux"] {
                std::fs::create_dir_all(h.join(d)).unwrap();
            }
            let release = if ubuntu {
                "#define UTS_UBUNTU_RELEASE_ABI 1\n"
            } else {
                ""
            };
            std::fs::write(h.join("generated/utsrelease.h"), release).unwrap();
            let timer = if knows {
                "extern int timer_delete(struct timer_list *t);\n"
            } else {
                "int del_timer();\n"
            };
            std::fs::write(h.join("linux/timer.h"), timer).unwrap();
            let sh = format!(
                "kernelver={k} kernel_source_dir={at}/{k} dkms_tree=/t module=amneziawg module_version=1; . {c}; echo \"make: ${{MAKE[0]}}\"",
                k = kernel,
                c = conf.display()
            );
            let (_, out) = crate::sys::run("bash", &["-c", &sh], 20);
            let want = format!("make: make -C {at}/{kernel} M=/t/amneziawg/1/build KCFLAGS=-Dtimer_delete=del_timer");
            assert_eq!(
                out.trim(),
                if given { &want } else { "make:" },
                "{}",
                kernel
            );
        }
        // a file of the admin's own is not written over
        std::fs::write(&conf, "MAKE[0]=mine\n").unwrap();
        write();
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), "MAKE[0]=mine\n");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `update` in a folder of its own: the Caddy that runs is left alone when it is the pinned one, old units become
    /// today's (not one the admin changed), and the network settings are written
    #[test]
    fn an_update_restarts_only_what_changed() {
        let (root, at) = folder();
        let units = root.join("etc/systemd/system");
        std::fs::create_dir_all(&units).unwrap();
        std::fs::create_dir_all(root.join("etc/caddy")).unwrap();
        std::fs::write(root.join("etc/caddy/Caddyfile"), "").unwrap();
        std::fs::write(root.join("env"), "MODE=panel\n").unwrap();
        let old = |start: &str| format!("[Service]\nExecStart={}\nRestart=always\n", start);
        std::fs::write(
            units.join("kanki-panel.service"),
            old(&format!("{}/kp serve", at)),
        )
        .unwrap();
        std::fs::write(units.join("kanki-node.service"), old("/opt/mine node")).unwrap();
        let run = |caddy: &str| {
            let mut sh = format!(
                "set -e\nENV={at}/env; BIN={at}/kp; CADDY_VER=9.9.9; CADDY_BIN={at}/caddy\n\
                printf '#!/bin/sh\\necho \"{caddy} h1:x\"\\n' > {at}/caddy; cp {at}/caddy {at}/kp; chmod +x {at}/caddy {at}/kp\n\
                for f in need_repo download_bin install_caddy restart_kanki tune_net systemctl; do eval \"$f(){{ echo $f \\$*; }}\"; done\n\
                ok(){{ :; }}; say(){{ :; }}; warn(){{ echo warn $*; }}\n"
            );
            for f in ["unit_file", "renew_units", "update_caddy", "update"] {
                sh += &sh_function(f, &at);
            }
            for f in ["caddy_have", "caddy_current"] {
                sh += SH
                    .lines()
                    .find(|l| l.starts_with(&format!("{}()", f)))
                    .expect("one line");
                sh += "\n";
            }
            let (ok, out) = crate::sys::run("bash", &["-c", &(sh + "update\n")], 20);
            assert!(ok, "{}", out);
            out.lines()
                .map(|l| l.trim().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            run("v9.9.9"),
            [
                "need_repo",
                "download_bin",
                "systemctl daemon-reload",
                "restart_kanki",
                "tune_net"
            ]
        );
        let unit = |n: &str| std::fs::read_to_string(units.join(n)).unwrap();
        let panel = unit("kanki-panel.service");
        assert!(panel.contains("/kp serve\nRestart=on-failure\n"));
        assert!(panel.contains(crate::admin::SERVICE_RULES));
        assert_eq!(unit("kanki-node.service"), old("/opt/mine node"));
        assert!(!units.join("kanki-tunnel.service").exists());
        // another version: it is replaced, and restarted once
        let out = run("v9.9.8");
        let caddy: Vec<&str> = out
            .iter()
            .filter(|l| l.contains("caddy"))
            .map(|l| l.as_str())
            .collect();
        assert_eq!(caddy, ["install_caddy", "systemctl restart caddy"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
