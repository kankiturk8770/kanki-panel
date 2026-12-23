//! The timer and the hook of the system
use super::*;

pub(super) const DEPLOY_HOOK: &str = "/etc/letsencrypt/renewal-hooks/deploy/kanki-restart.sh";

pub(super) fn write_units(domain: &str, u: &[String]) {
    if let Err(e) = std::fs::write(units_file(domain), u.join("\n") + "\n") {
        eprintln!("certbot: {}: {}", units_file(domain), e);
    }
}

pub(super) fn units_file(domain: &str) -> String {
    format!("{}/{}.units", STATE_DIR, domain)
}

pub(super) fn units(domain: &str) -> Vec<String> {
    std::fs::read_to_string(units_file(domain))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| safe(l))
        .collect()
}

/// Programs that read a renewed certificate from its files by themselves (Xray within the hour, Hysteria2 with the next
/// connection). 4.3: they were restarted for it, which disconnected everyone on them, for every domain, every two months.
pub(super) const READS_AGAIN: [&str; 2] = ["kanki-xray.service", "hysteria-server.service"];

/// The hook an older version wrote restarts them: written anew when the program starts
pub fn mend_deploy_hook() {
    if Path::new(DEPLOY_HOOK).exists() {
        write_deploy_hook();
    }
}

/// certbot's own renewals tell what uses the certificate (read from the state dir at that time)
pub(super) fn write_deploy_hook() {
    let script = format!(
        "#!/bin/sh\n# written by kanki-panel: the services that use a renewed certificate and do not read it again by themselves\nf={}/$(basename \"$RENEWED_LINEAGE\").units\n[ -f \"$f\" ] || exit 0\nwhile read -r u || [ -n \"$u\" ]; do case \"$u\" in {}) ;; *.service) systemctl reload-or-restart \"$u\";; esac; done < \"$f\"\nexit 0\n",
        STATE_DIR,
        READS_AGAIN.join("|")
    );
    if std::fs::read_to_string(DEPLOY_HOOK)
        .map(|t| t != script)
        .unwrap_or(true)
    {
        use std::os::unix::fs::PermissionsExt;
        let res = (|| {
            if let Some(dir) = Path::new(DEPLOY_HOOK).parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(DEPLOY_HOOK, &script)?;
            std::fs::set_permissions(DEPLOY_HOOK, std::fs::Permissions::from_mode(0o755))
        })();
        if let Err(e) = res {
            eprintln!("certbot: {}: {}", DEPLOY_HOOK, e);
        }
    }
}
