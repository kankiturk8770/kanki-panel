//! The ports SSH listens on: never closed
use super::*;

/// The port of an address with one: `1.2.3.4:2222`, `[::]:2222` (`::`, `fe80::1` or `0.0.0.0` name none)
pub(super) fn addr_port(a: &str) -> Option<u16> {
    let p = match a.strip_prefix('[') {
        Some(rest) => rest.split_once("]:")?.1,
        None => {
            let (host, p) = a.rsplit_once(':')?;
            if host.contains(':') {
                return None;
            }
            p
        }
    };
    p.parse().ok().filter(|p| *p > 0)
}

/// The SSH port of one sshd_config line, or of a line of `sshd -T`: `Port 2222`, `port=2222`,
/// `  PORT  2222  # moved`, `ListenAddress 1.2.3.4:2222` (sshd reads keywords in any case, with whitespace or
/// `=` between keyword and value; a port in a ListenAddress is used instead of Port for that address)
pub(super) fn sshd_port(line: &str) -> Option<u16> {
    let l = line.split('#').next()?.trim();
    let (k, v) = l.split_once(|c: char| c.is_whitespace() || c == '=')?;
    let v = v
        .trim_start_matches(|c: char| c.is_whitespace() || c == '=')
        .split_whitespace()
        .next()?;
    if k.eq_ignore_ascii_case("port") {
        v.parse().ok().filter(|p| *p > 0)
    } else if k.eq_ignore_ascii_case("listenaddress") {
        addr_port(v)
    } else {
        None
    }
}

/// The port of one `Listen=` value of a systemd socket unit: `[::]:2222 (Stream)`, `0.0.0.0:22 (Stream)`,
/// `2222 (Stream)`
pub(super) fn socket_port(line: &str) -> Option<u16> {
    let a = line.split_whitespace().next()?;
    a.parse()
        .ok()
        .filter(|p: &u16| *p > 0)
        .or_else(|| addr_port(a))
}

/// SSH ports: never closed by Kanki, whatever asked for them. What sshd really uses (`sshd -T`: every
/// Include and Match of its config), the config files when sshd cannot be asked, the socket unit of a socket
/// activated sshd (Ubuntu 22.10 and later: the port is the one of ssh.socket, sshd itself does not listen)
/// and the ports sshd listens on now (a `-p` on its command line, a config changed but not reloaded)
pub(super) fn ssh_ports() -> BTreeSet<u16> {
    let mut c = ssh_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = c.as_ref() {
        if at.elapsed().as_secs() < SSH_CACHE_SECS {
            return v.clone();
        }
    }
    let v = ssh_ports_now();
    *c = Some((Instant::now(), v.clone()));
    v
}

/// `ssh_ports` asks sshd and systemd: at most this often (`sync` runs every few seconds)
pub(super) const SSH_CACHE_SECS: u64 = 30;

pub(super) fn ssh_cache() -> &'static Mutex<Option<(Instant, BTreeSet<u16>)>> {
    static C: OnceLock<Mutex<Option<(Instant, BTreeSet<u16>)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}

/// the next `ssh_ports` asks again (right before ufw is turned on)
pub(super) fn forget_ssh_ports() {
    *ssh_cache().lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(super) fn ssh_ports_now() -> BTreeSet<u16> {
    let mut v: BTreeSet<u16> = [22].into_iter().collect();
    for f in ["/etc/ssh/sshd_config"]
        .into_iter()
        .map(String::from)
        .chain(
            std::fs::read_dir("/etc/ssh/sshd_config.d")
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path().to_string_lossy().to_string()),
        )
    {
        match std::fs::read_to_string(&f) {
            Ok(t) => v.extend(t.lines().filter_map(sshd_port)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("firewall: {} cannot be read: {}", f, e),
        }
    }
    if crate::sys::have("sshd") {
        let (ok, out) = crate::sys::run("sshd", &["-T"], 15);
        if ok {
            v.extend(out.lines().filter_map(sshd_port));
        } else {
            // (a socket activated sshd nobody has used since the start says no: the other ways below find its port) The
            // same answer is logged once, not every minute
            static SAID: Mutex<String> = Mutex::new(String::new());
            let why = crate::sys::last_line(&out);
            let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
            if *said != why {
                eprintln!("firewall: sshd -T failed: {}", why);
                *said = why;
            }
        }
    }
    if crate::sys::have("systemctl") {
        let (ok, out) = crate::sys::run(
            "systemctl",
            &[
                "show",
                "--property=Listen",
                "--value",
                "ssh.socket",
                "sshd.socket",
            ],
            15,
        );
        if ok {
            v.extend(out.lines().filter_map(socket_port));
        } else {
            eprintln!(
                "firewall: the SSH socket units cannot be read: {}",
                crate::sys::last_line(&out)
            );
        }
    }
    for (port, udp, prog, unit) in crate::certbot::public_listeners() {
        if !udp
            && (prog == "sshd"
                || matches!(
                    unit.as_str(),
                    "ssh.service" | "sshd.service" | "ssh.socket" | "sshd.socket"
                ))
        {
            v.insert(port);
        }
    }
    v
}
