//! Port 80 for a certificate: who holds it, and how it is lent
use super::*;

/// Who listens on TCP port 80 now.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Port80 {
    /// systemd services (stopped and started again)
    pub(super) units: Vec<String>,
    /// Docker containers (stopped and started again)
    pub(super) containers: Vec<String>,
    /// programs that are not a service: cannot be set aside safely
    pub(super) other: Vec<String>,
    /// this program itself (a Kanki tunnel that carries port 80): cannot stop itself
    pub(super) me: bool,
}

/// socket inodes listening on TCP `port` in /proc/net/tcp or tcp6 text
pub(super) fn listen_inodes(text: &str, port: u16) -> Vec<String> {
    let hex = format!(":{:04X}", port);
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() > 9 && f[1].ends_with(&hex) && f[3] == "0A").then(|| f[9].to_string())
        })
        .filter(|i| i != "0")
        .collect()
}

/// (program, pid) of everything listening on TCP port 80 (read from /proc, no tools needed)
pub(super) fn holders() -> Vec<(String, u32)> {
    let mut inodes = vec![];
    for f in ["/proc/net/tcp", "/proc/net/tcp6"] {
        inodes.extend(
            listen_inodes(&std::fs::read_to_string(f).unwrap_or_default(), 80)
                .into_iter()
                .map(|i| format!("socket:[{}]", i)),
        );
    }
    let mut v = vec![];
    if inodes.is_empty() {
        return v;
    }
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(format!("/proc/{}/fd", pid)) else {
            continue;
        };
        if fds.flatten().any(|fd| {
            std::fs::read_link(fd.path())
                .map(|l| inodes.iter().any(|i| Path::new(i) == l))
                .unwrap_or(false)
        }) {
            v.push((
                std::fs::read_to_string(format!("/proc/{}/comm", pid))
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                pid,
            ));
        }
    }
    v
}

/// the systemd service or scope of a process, from /proc/<pid>/cgroup
pub(super) fn unit_of(cgroup: &str) -> String {
    cgroup
        .lines()
        .flat_map(|l| l.split('/'))
        .rfind(|s| s.ends_with(".service") || s.ends_with(".scope"))
        .unwrap_or("")
        .to_string()
}

pub(super) fn port80() -> Port80 {
    let mut p = Port80::default();
    let me = own_unit();
    for (name, pid) in holders() {
        let unit =
            unit_of(&std::fs::read_to_string(format!("/proc/{}/cgroup", pid)).unwrap_or_default());
        if pid == std::process::id() || (!me.is_empty() && unit == me && me.ends_with(".service")) {
            p.me = true;
        } else if let Some(id) = unit
            .strip_prefix("docker-")
            .and_then(|s| s.strip_suffix(".scope"))
        {
            // a container on the host network
            p.containers.push(id.chars().take(12).collect());
        } else if unit == "docker.service" || unit == "containerd.service" {
            // docker-proxy of a published port: that container is stopped below, not Docker
        } else if unit == "kanki-xray.service" {
            // 3.85: an Xray inbound on port 80 is a service like any other: set aside for those seconds and started
            // again (it was refused as "Kanki itself", so no certificate could ever be taken there)
            p.units.push(unit);
        } else if unit.starts_with("kanki") {
            // another Kanki service (a tunnel carrying port 80): never stopped for the certificate,
            // like judge() says; it counts as Kanki itself
            p.me = true;
            p.other.push(unit);
        } else if unit.ends_with(".service") && safe(&unit) {
            p.units.push(unit);
        } else {
            p.other.push(format!(
                "{} (pid {})",
                if name.is_empty() { "?" } else { &name },
                pid
            ));
        }
    }
    // containers publishing port 80 (also without docker-proxy, when Docker forwards the port itself)
    if crate::sys::have("docker") {
        let (ok, ids) = crate::sys::run(
            "docker",
            &["ps", "--filter", "publish=80", "--format", "{{.ID}}"],
            20,
        );
        if ok {
            p.containers.extend(
                ids.lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty()),
            );
        } else {
            eprintln!("certbot: docker ps failed: {}", crate::sys::last_line(&ids));
        }
    }
    p.containers.retain(|c| safe(c));
    for v in [&mut p.units, &mut p.containers, &mut p.other] {
        v.sort();
        v.dedup();
    }
    p
}

/// A program and its arguments
pub(super) type Argv = Vec<String>;

/// certbot's options for port 80, and the commands (argument lists, run without a shell) that give port 80 back
/// afterwards
pub(super) fn port80_plan(p: &Port80) -> (Vec<String>, Vec<Argv>) {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let units: Vec<&str> = p
        .units
        .iter()
        .map(|u| u.as_str())
        .filter(|u| safe(u))
        .collect();
    let containers: Vec<&str> = p
        .containers
        .iter()
        .map(|c| c.as_str())
        .filter(|c| safe(c))
        .collect();
    let mut start: Vec<Argv> = units
        .iter()
        .map(|u| s(&["systemctl", "start", u]))
        .collect();
    start.extend(containers.iter().map(|c| s(&["docker", "start", c])));
    let mut how = s(&["--standalone"]);
    if !start.is_empty() {
        // certbot keeps these for its own renewals and runs them through its own shell: only names `safe` lets
        // through (letters, digits, @ . _ - :, never a leading "-") are in them
        let stop: Vec<String> = units
            .iter()
            .map(|u| format!("systemctl stop {} || true", u))
            .chain(
                containers
                    .iter()
                    .map(|c| format!("docker stop {} || true", c)),
            )
            .collect();
        let back: Vec<String> = units
            .iter()
            .map(|u| format!("systemctl start {} || true", u))
            .chain(
                containers
                    .iter()
                    .map(|c| format!("docker start {} || true", c)),
            )
            .collect();
        how.extend([
            "--pre-hook".to_string(),
            stop.join("; "),
            "--post-hook".to_string(),
            back.join("; "),
        ]);
    }
    (how, start)
}
