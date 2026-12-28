//! What a server deleted in the panel kept after its services were gone (seen on a real removal): the rules Kanki put in
//! the kernel, its additions to units, the web server in front of the node agent, the users made for the services
use super::*;
use std::path::Path as File;

pub(super) const CADDYFILE: &str = "/etc/caddy/Caddyfile";
const CADDY_UNIT: &str = "/etc/systemd/system/caddy.service";

/// A folder and everything in it (one that is not there is gone already)
pub(super) fn dir_gone(d: &str) {
    if let Err(e) = std::fs::remove_dir_all(d) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("wipe: {}: {}", d, e);
        }
    }
}

/// `file` goes, and its folder with it when nothing else is in there
pub(super) fn file_and_empty_dir(file: &str) {
    let file = File::new(file);
    crate::sys::remove(file);
    let Some(dir) = file.parent() else {
        return;
    };
    match std::fs::remove_dir(dir) {
        Ok(()) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
            ) => {}
        Err(e) => eprintln!("wipe: {}: {}", dir.display(), e),
    }
}

/// The firewall chains, address sets and packet size rules of the VPN cores (their services are off). Blocking.
pub(super) fn kernel_rules() {
    for (what, r) in [
        ("isolation", crate::isolate::clear()),
        ("connection limit", crate::connlimit::clear()),
        ("packet size", crate::mtu::clear()),
        ("hopping ports", crate::hy2conf::hop(None, "")),
    ] {
        if let Err(e) = r {
            eprintln!("wipe: {}: {}", what, e);
        }
    }
}

/// Does this Caddyfile serve the node agent on `port` and nothing else?
pub(super) fn serves_only_node(caddyfile: &str, port: u16) -> bool {
    crate::certbot::caddy_sites(caddyfile) == [format!("https://:{}", port)]
}

/// The web server in front of the node agent: its service, its settings and, when Kanki brought it, its program and user.
/// Blocking.
pub(super) fn web_server() {
    unit_off("caddy");
    crate::sys::remove(File::new(CADDYFILE));
    dir_gone("/var/lib/caddy/.config/caddy");
    if read(CADDY_UNIT).starts_with("# written by Kanki") {
        crate::sys::remove(File::new(CADDY_UNIT));
        crate::sys::remove(File::new("/usr/local/bin/caddy"));
        // the distribution's own Caddy keeps the user it came with
        if !File::new("/usr/bin/caddy").exists() {
            user_gone("caddy", "/var/lib/caddy");
        }
    }
}

/// The home folder of `name` in the lines of /etc/passwd
fn home_of<'a>(passwd: &'a str, name: &str) -> Option<&'a str> {
    passwd
        .lines()
        .map(|l| l.split(':').collect::<Vec<_>>())
        .find(|f| f.first() == Some(&name))
        .and_then(|f| f.get(5).copied())
}

/// The user made for a service goes with its home, unless it lives somewhere else (then it is somebody's own). Blocking.
pub(super) fn user_gone(name: &str, home: &str) {
    if home_of(&read("/etc/passwd"), name) != Some(home) {
        return;
    }
    if crate::sys::logged("wipe", "userdel", &[name], 60) {
        dir_gone(home);
    }
}

/// The group that may read the node's certificate, made by the installer. Blocking.
pub(super) fn cert_group_gone() {
    let there = read("/etc/group")
        .lines()
        .any(|l| l.split(':').next() == Some(crate::domain::TLS_GROUP));
    if there {
        crate::sys::logged("wipe", "groupdel", &[crate::domain::TLS_GROUP], 60);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_web_server_of_the_node_alone_goes() {
        let node = "{\n  auto_https off\n}\nhttps://:2096 {\n  tls /a /b\n  header {\n    -Server\n  }\n  reverse_proxy 127.0.0.1:29127\n}\n";
        assert!(serves_only_node(node, 2096));
        assert!(!serves_only_node(node, 2097));
        // somebody's own page beside it: Caddy keeps running (it was stopped when that page used no reverse_proxy)
        let two = format!(
            "{}shop.example.com {{\n  root * /srv/shop\n  file_server\n}}\n",
            node
        );
        assert!(!serves_only_node(&two, 2096));
        assert!(!serves_only_node("", 2096));
    }

    #[test]
    fn a_user_with_another_home_is_somebody_else() {
        let p = "root:x:0:0:root:/root:/bin/bash\nhysteria:x:996:991::/var/lib/hysteria:/usr/sbin/nologin\nbroken\n";
        assert_eq!(home_of(p, "hysteria"), Some("/var/lib/hysteria"));
        assert_eq!(home_of(p, "caddy"), None);
        assert_eq!(home_of(p, "broken"), None);
    }

    #[test]
    fn a_folder_goes_only_when_it_is_empty() {
        let d = std::env::temp_dir().join(format!("kanki-left-{}", crate::util::rand_token(12)));
        let sub = d.join("x.service.d");
        std::fs::create_dir_all(&sub).unwrap();
        for f in ["ours.conf", "theirs.conf"] {
            std::fs::write(sub.join(f), "").unwrap();
        }
        let at = |f: &str| sub.join(f).to_string_lossy().to_string();
        file_and_empty_dir(&at("ours.conf"));
        assert!(!sub.join("ours.conf").exists() && sub.join("theirs.conf").exists());
        file_and_empty_dir(&at("theirs.conf"));
        assert!(!sub.exists());
        // again: nothing to say, nothing breaks
        file_and_empty_dir(&at("theirs.conf"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
