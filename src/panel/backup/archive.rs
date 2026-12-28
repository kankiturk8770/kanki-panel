//! The archive: what goes in, sealed with the password, and out again
use super::*;

/// Files that make a server reproducible (keys, configs). Missing ones are skipped.
pub(super) const FILES: &[&str] = &[
    "/etc/kanki/kanki.env",
    "/etc/kanki/repo",
    "/etc/wireguard/wg0.conf",
    "/etc/amnezia/amneziawg/awg0.conf",
    "/etc/hysteria/config.yaml",
    "/etc/kanki/tls/fullchain.pem",
    "/etc/kanki/tls/privkey.pem",
];

/// certbot's certificates of this server (Xray … on their own domains)
pub(super) const LE_DIR: &str = "/etc/letsencrypt";

pub(super) const LE_PARTS: &[&str] = &["archive", "live", "renewal", "accounts"];

/// The extra state of this server in a backup folder: certbot's certificates (`letsencrypt.tgz`, links
/// kept). The names of the items made, for tar.
pub(super) fn extra_into(dir: &str) -> Vec<&'static str> {
    let mut items = vec![];
    let live = std::fs::read_dir(format!("{}/live", LE_DIR))
        .map(|r| r.flatten().any(|e| e.path().is_dir()))
        .unwrap_or(false);
    if live {
        let parts: Vec<String> = LE_PARTS
            .iter()
            .filter(|p| std::path::Path::new(&format!("{}/{}", LE_DIR, p)).is_dir())
            .map(|p| format!("letsencrypt/{}", p))
            .collect();
        let tgz = format!("{}/letsencrypt.tgz", dir);
        let mut args: Vec<&str> = vec!["-czf", &tgz, "-C", "/etc"];
        args.extend(parts.iter().map(|s| s.as_str()));
        if run("tar", &args, None).is_ok() {
            items.push("letsencrypt.tgz");
        }
    }
    items
}

/// Puts back what `extra_into` saved, from an unpacked backup in `x` (also `kanki-panel restore-files`,
/// which the installer runs on a new server). Only what this machine lacks: a certificate this machine
/// already has (made afresh for the same domain) is kept. Nothing is written outside /etc/letsencrypt, and
/// the certificate links must point into their own domain's archive. A chat database in an old backup
/// (the emergency chat, gone in 3.65) is left out.
pub fn restore_extra(x: &str) -> Vec<String> {
    restore_extra_to(x, LE_DIR)
}

pub(super) fn restore_extra_to(x: &str, le_dir: &str) -> Vec<String> {
    let mut done = vec![];
    let tgz = format!("{}/letsencrypt.tgz", x);
    if std::fs::symlink_metadata(&tgz)
        .map(|m| m.is_file())
        .unwrap_or(false)
    {
        match le_restore(&tgz, le_dir) {
            Ok(n) if n > 0 => done.push(format!("{} certificates", n)),
            Ok(_) => {}
            Err(e) => eprintln!("restore: certificates: {}", e),
        }
    }
    done
}

/// a file or folder name certbot makes (a domain, `cert1.pem`, an account id): no path tricks
pub(super) fn le_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 255
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.@".contains(&c))
}

/// Copies the plain files of `src` into `dst`, folder by folder (no links), each name checked
pub(super) fn copy_tree(
    src: &std::path::Path,
    dst: &std::path::Path,
    depth: usize,
) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let m = std::fs::symlink_metadata(e.path())?;
        if !le_name(&name) {
            continue;
        }
        if m.is_dir() && depth < 6 {
            copy_tree(&e.path(), &dst.join(&name), depth + 1)?;
        } else if m.is_file() {
            std::fs::copy(e.path(), dst.join(&name))?;
        }
    }
    Ok(())
}

/// certbot's folders from a backup: each domain this machine has no certificate for gets its archive,
/// its renewal file and its live links again (made here, each `../../archive/<domain>/<file>`), and the
/// account comes along when this machine has none. The number of domains put back.
pub(super) fn le_restore(tgz: &str, le_dir: &str) -> Result<usize, String> {
    let tmp = format!("{}/kanki-le-{}", work_dir(&env_data_dir()), rand_token(12));
    private_dir(&tmp)?;
    let res = (|| -> Result<usize, String> {
        let data = std::fs::read(tgz).map_err(|e| e.to_string())?;
        crate::bkcrypt::unpack(&data, std::path::Path::new(&tmp), true)?;
        let src = std::path::Path::new(&tmp).join("letsencrypt");
        let dst = std::path::Path::new(le_dir);
        let mut n = 0;
        let live = src.join("live");
        for e in std::fs::read_dir(&live)
            .map_err(|e| e.to_string())?
            .flatten()
        {
            let d = e.file_name().to_string_lossy().to_string();
            if !le_name(&d)
                || !crate::certbot::valid_domain(&d)
                || !std::fs::symlink_metadata(e.path())
                    .map(|m| m.is_dir())
                    .unwrap_or(false)
            {
                continue;
            }
            if dst.join("live").join(&d).exists() {
                continue;
            }
            let arch = src.join("archive").join(&d);
            if !std::fs::symlink_metadata(&arch)
                .map(|m| m.is_dir())
                .unwrap_or(false)
            {
                continue;
            }
            // each live link must name a file of this domain's own archive
            let mut links = vec![];
            for l in std::fs::read_dir(e.path())
                .map_err(|e| e.to_string())?
                .flatten()
            {
                let name = l.file_name().to_string_lossy().to_string();
                let Ok(t) = std::fs::read_link(l.path()) else {
                    continue;
                };
                let t = t.to_string_lossy().to_string();
                let Some(file) = t.strip_prefix(&format!("../../archive/{}/", d)) else {
                    continue;
                };
                if le_name(&name)
                    && le_name(file)
                    && std::fs::symlink_metadata(arch.join(file))
                        .map(|m| m.is_file())
                        .unwrap_or(false)
                {
                    links.push((name, t));
                }
            }
            if !links.iter().any(|l| l.0 == "fullchain.pem")
                || !links.iter().any(|l| l.0 == "privkey.pem")
            {
                continue;
            }
            copy_tree(&arch, &dst.join("archive").join(&d), 0).map_err(|e| e.to_string())?;
            let ld = dst.join("live").join(&d);
            std::fs::create_dir_all(&ld).map_err(|e| e.to_string())?;
            for (name, t) in links {
                let at = ld.join(&name);
                std::os::unix::fs::symlink(&t, &at)
                    .map_err(|e| format!("{}: {}", at.display(), e))?;
            }
            let conf = src.join("renewal").join(format!("{}.conf", d));
            if std::fs::symlink_metadata(&conf)
                .map(|m| m.is_file())
                .unwrap_or(false)
            {
                let at = dst.join("renewal").join(format!("{}.conf", d));
                std::fs::create_dir_all(dst.join("renewal"))
                    .and_then(|_| std::fs::copy(&conf, &at))
                    .map_err(|e| format!("{}: {}", at.display(), e))?;
            }
            n += 1;
        }
        let acc = src.join("accounts");
        if n > 0 && acc.is_dir() && !dst.join("accounts").exists() {
            copy_tree(&acc, &dst.join("accounts"), 0).map_err(|e| e.to_string())?;
        }
        // the private keys stay readable by root only
        for d in ["archive", "accounts"].map(|d| dst.join(d)) {
            if d.exists() {
                let o = Command::new("chmod")
                    .args(["-R", "go-rwx"])
                    .arg(&d)
                    .output()
                    .map_err(|e| format!("chmod: {}", e))?;
                if !o.status.success() {
                    let why = String::from_utf8_lossy(&o.stderr);
                    return Err(format!("{}: {}", d.display(), why.trim()));
                }
            }
        }
        Ok(n)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

/// A consistent copy of the database. 3.68: made only inside `<data>/tmp` (0700; never the shared /tmp), read,
/// then overwritten and removed at once.
pub fn db_snapshot(app: &App) -> Option<Vec<u8>> {
    let base = format!("{}/tmp", app.data_dir());
    if let Err(e) = crate::util::private_dir(&base) {
        eprintln!("backup: {} could not be made: {}", base, e);
        return None;
    }
    let dir = format!("{}/snap-{}", base, rand_token(12));
    if let Err(e) = crate::util::private_dir(&dir) {
        eprintln!("backup: {} could not be made: {}", dir, e);
        return None;
    }
    let path = format!("{}/snap.db", dir);
    // the path is made here from fixed parts and a random token (letters and digits): nothing to quote
    let ok = app
        .db
        .with(|c| c.execute(&format!("VACUUM INTO '{}'", path), []))
        .is_ok();
    // 3.68: the copy carries its secrets opened, so it restores on a server with another master key (the archive
    // has its own protection; the restored panel seals them again at its first start)
    let ok = ok
        && match crate::secrets::plain_copy(&path) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("backup: the snapshot's secrets could not be opened: {}", e);
                false
            }
        };
    let b = if ok { std::fs::read(&path).ok() } else { None };
    if let Err(e) = crate::util::shred_remove(&path) {
        eprintln!("backup: the snapshot could not be wiped: {}", e);
    }
    if let Err(e) = std::fs::remove_dir_all(&dir) {
        eprintln!("backup: {} could not be removed: {}", dir, e);
    }
    b
}

pub(super) fn run(cmd: &str, args: &[&str], pass: Option<&str>) -> Result<(), String> {
    let mut c = Command::new(cmd);
    c.args(args);
    if let Some(p) = pass {
        c.env("KANKI_BK_PASS", p);
    }
    let o = c.output().map_err(|e| format!("{}: {}", cmd, e))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&o.stderr)
            .trim()
            .chars()
            .take(300)
            .collect())
    }
}

/// The sealed full backup for a chat (the sales bot's and the report bot's «backup now» and daily backup), made off
/// the async threads, one at a time: a second one asked while one is being made is refused, never a second archive
/// of the whole database in memory
pub async fn sealed_archive(app: std::sync::Arc<App>) -> Result<(Vec<u8>, String), String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static BUSY: AtomicBool = AtomicBool::new(false);
    /// frees the slot however the wait ends (done, failed, or the caller dropped)
    struct Slot;
    impl Drop for Slot {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("a backup is being made".into());
    }
    let _slot = Slot;
    tokio::task::spawn_blocking(move || {
        let pass = backup_pass_res(&app)?;
        make_archive(&app, &pass)
    })
    .await
    .map_err(|e| format!("the backup task stopped: {}", e))?
}

/// Returns (bytes, file name), sealed with `pass` (3.69: an empty one is refused, never a plain archive)
pub fn make_archive(app: &App, pass: &str) -> Result<(Vec<u8>, String), String> {
    make_archive_with(app, pass, false)
}

/// Plain files directly in `src` copied to `dst` (no links, no folders): the app files and the node
/// certificate pins are flat folders, and nothing else may come out of a backup.
pub(super) fn copy_flat(src: &str, dst: &str) -> usize {
    let Ok(rd) = std::fs::read_dir(src) else {
        return 0;
    };
    let _ = std::fs::create_dir_all(dst);
    let mut n = 0;
    for e in rd.flatten() {
        let Ok(m) = std::fs::symlink_metadata(e.path()) else {
            continue;
        };
        let name = e.file_name().to_string_lossy().to_string();
        if !m.is_file() || name.starts_with('.') || name.contains('/') {
            continue;
        }
        if std::fs::copy(e.path(), format!("{}/{}", dst, name)).is_ok() {
            n += 1;
        }
    }
    n
}

/// What a backup holds, written next to it (meta.json): the version, when, the domain and the public
/// IP of the server it was made on (a restore elsewhere replaces that IP), and counts to check it by.
pub(super) fn meta(app: &App, apps: usize) -> Value {
    json!({
        "version": crate::VERSION, "ts": now(), "domain": app.env.get("DOMAIN").cloned().unwrap_or_default(),
        "ip": app.db.get("my_ip"),
        "users": app.db.count("SELECT COUNT(*) FROM users"),
        "nodes": app.db.count("SELECT COUNT(*) FROM nodes"),
        "servers": crate::agents::servers(app).len(),
        "tunnels": crate::tunnelapi::tunnels().len(),
        "apps": apps,
    })
}

/// `with_apps`: also the app install files uploaded in the panel (a download and a move take them;
/// the nightly Telegram backup does not, a bot cannot send files over 50 MB).
pub fn make_archive_with(
    app: &App,
    pass: &str,
    with_apps: bool,
) -> Result<(Vec<u8>, String), String> {
    if pass.is_empty() {
        return Err("no backup passphrase: a backup is never made unencrypted".into());
    }
    let dir = format!("{}/kanki-bk-{}", work_dir(&app.data_dir()), rand_token(12));
    private_dir(&dir)?;
    std::fs::create_dir_all(format!("{}/files", dir)).map_err(|e| e.to_string())?;
    let res = (|| -> Result<(Vec<u8>, String), String> {
        let db = db_snapshot(app).ok_or("database snapshot failed")?;
        write_private_bytes(&format!("{}/kanki.db", dir), &db).map_err(|e| e.to_string())?;
        for f in FILES {
            if std::path::Path::new(f).exists() {
                let dst = format!("{}/files{}", dir, f);
                let body = std::fs::read(f).map_err(|e| format!("{}: {}", f, e))?;
                if let Some(parent) = std::path::Path::new(&dst).parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("{}: {}", parent.display(), e))?;
                }
                write_private_bytes(&dst, &body).map_err(|e| format!("{}: {}", dst, e))?;
            }
        }
        let data = app.data_dir();
        // the certificates of nodes with a self-signed one, as first seen: the new server keeps
        // trusting exactly those
        let pins = copy_flat(&format!("{}/nodepins", data), &format!("{}/nodepins", dir));
        let apps = if with_apps {
            copy_flat(&format!("{}/apps", data), &format!("{}/apps", dir))
        } else {
            0
        };
        let extra = extra_into(&dir);
        std::fs::write(format!("{}/meta.json", dir), meta(app, apps).to_string())
            .map_err(|e| e.to_string())?;
        let tgz = format!("{}/out.tar.gz", dir);
        // a panel without a self-signed node has no nodepins folder, and tar fails on a missing item
        let mut items = vec!["kanki.db", "files", "meta.json"];
        if pins > 0 {
            items.push("nodepins");
        }
        if apps > 0 {
            items.push("apps");
        }
        items.extend(extra);
        let mut args = vec!["-czf", tgz.as_str(), "-C", dir.as_str()];
        args.extend(items);
        run("tar", &args, None)?;
        let name_base = format!("kanki-backup-{}", stamp(now()));
        // 3.69: never a plain archive (it holds every secret opened), sealed with AES-256-GCM
        let plain = std::fs::read(&tgz).map_err(|e| e.to_string())?;
        if let Err(e) = crate::util::shred_remove(&tgz) {
            eprintln!("backup: the plain archive could not be wiped: {}", e);
        }
        Ok((
            crate::bkcrypt::seal(&plain, pass)?,
            format!("{}.kbk", name_base),
        ))
    })();
    // the plain database and the keys copied for the archive are wiped, not only unlinked
    shred_dir(&dir);
    res
}

/// The installer's restore and move (`kanki-panel backup-unpack`): a backup file of any format (sealed, the
/// openssl one from before 3.69, a plain .tar.gz from very old panels) unpacked into the empty folder `dir`
pub fn unpack_file(file: &str, dir: &str, pass: &str) -> Result<usize, String> {
    let data = std::fs::read(file).map_err(|e| format!("{}: {}", file, e))?;
    private_dir(dir)?;
    if std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .next()
        .is_some()
    {
        return Err(format!("{} is not empty", dir));
    }
    let tgz = if crate::bkcrypt::is_sealed(&data) {
        crate::bkcrypt::open(&data, pass)?
    } else if data.len() > 8 && &data[..8] == b"Salted__" {
        let w = format!("{}/kanki-un-{}", work_dir(&env_data_dir()), rand_token(12));
        private_dir(&w)?;
        let (enc, out) = (format!("{}/in.kbk", w), format!("{}/in.tgz", w));
        let r = std::fs::write(&enc, &data)
            .map_err(|e| e.to_string())
            .and_then(|_| {
                run(
                    "openssl",
                    &[
                        "enc",
                        "-d",
                        "-aes-256-cbc",
                        "-pbkdf2",
                        "-iter",
                        "200000",
                        "-in",
                        &enc,
                        "-out",
                        &out,
                        "-pass",
                        "env:KANKI_BK_PASS",
                    ],
                    Some(pass),
                )
                .map_err(|_| "wrong passphrase or damaged file".to_string())
            })
            .and_then(|_| std::fs::read(&out).map_err(|e| e.to_string()));
        if let Err(e) = std::fs::remove_dir_all(&w) {
            eprintln!("backup: {} could not be removed: {}", w, e);
        }
        r?
    } else if data.len() > 2 && data[0] == 0x1f && data[1] == 0x8b {
        data
    } else {
        return Err("not a Kanki backup file".into());
    };
    crate::bkcrypt::unpack(&tgz, std::path::Path::new(dir), false)
}
