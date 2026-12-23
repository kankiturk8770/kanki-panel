//! A backup put back: the database, the certificates, the services
use super::*;

/// A restored database waiting in the data folder for the next start
pub(super) const PENDING: &str = "restore.db.pending";

/// At start, before the database is opened: a restored database waiting from the last run takes the
/// place of the old one (and the old one's write-ahead log goes with it).
pub fn take_pending(data: &str) {
    let p = format!("{}/{}", data, PENDING);
    // its header only (the file may be large): "SQLite format 3\0"
    let ok = (|| -> std::io::Result<bool> {
        use std::io::Read;
        let mut head = [0u8; 16];
        std::fs::File::open(&p)?.read_exact(&mut head)?;
        Ok(&head == b"SQLite format 3\0")
    })();
    match ok {
        Ok(true) => {}
        Ok(false) => {
            eprintln!("the waiting restore is not a database: dropped");
            crate::sys::remove(std::path::Path::new(&p));
            return;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            eprintln!("the waiting restore cannot be read ({}): dropped", e);
            crate::sys::remove(std::path::Path::new(&p));
            return;
        }
    }
    crate::sys::remove(std::path::Path::new(&format!("{}/kanki.db-wal", data)));
    crate::sys::remove(std::path::Path::new(&format!("{}/kanki.db-shm", data)));
    match std::fs::rename(&p, format!("{}/kanki.db", data)) {
        Ok(()) => eprintln!("the restored database is in place"),
        Err(e) => eprintln!("the restored database could not be put in place: {}", e),
    }
}

/// What a restore did: a message, and the meta of the backup (Null for an old one)
pub struct Restored {
    pub message: String,
    pub meta: Value,
}

/// Accepts .kbk (encrypted), .tar.gz, or a raw SQLite file from older versions
pub fn restore(app: &App, data: &[u8], pass: &str, full: bool) -> Result<Restored, String> {
    let dir = format!("{}/kanki-rs-{}", work_dir(&app.data_dir()), rand_token(12));
    private_dir(&dir)?;
    std::fs::create_dir_all(format!("{}/x", dir)).map_err(|e| e.to_string())?;
    let ddir = app.data_dir();
    let tmp = format!("{}/restore.db", ddir);
    let res = (|| -> Result<Restored, String> {
        let dbfile: String;
        let mut meta = Value::Null;
        let x = format!("{}/x", dir);
        let unpacked;
        if data.len() > 16 && &data[..15] == b"SQLite format 3" {
            dbfile = format!("{}/kanki.db", dir);
            write_private_bytes(&dbfile, data).map_err(|e| e.to_string())?;
            unpacked = false;
        } else {
            let tgz = format!("{}/in.tar.gz", dir);
            if crate::bkcrypt::is_sealed(data) {
                if pass.is_empty() {
                    return Err("this backup is encrypted, enter the passphrase".to_string());
                }
                let plain = crate::bkcrypt::open(data, pass)?;
                write_private_bytes(&tgz, &plain).map_err(|e| e.to_string())?;
            } else if data.len() > 8 && &data[..8] == b"Salted__" {
                // a backup from before 3.69 (openssl AES-256-CBC, no MAC): still read
                if pass.is_empty() {
                    return Err("this backup is encrypted, enter the passphrase".to_string());
                }
                let enc = format!("{}/in.kbk", dir);
                write_private_bytes(&enc, data).map_err(|e| e.to_string())?;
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
                        &tgz,
                        "-pass",
                        "env:KANKI_BK_PASS",
                    ],
                    Some(pass),
                )
                .map_err(|_| "wrong passphrase or damaged file".to_string())?;
            } else if data.len() > 2 && data[0] == 0x1f && data[1] == 0x8b {
                write_private_bytes(&tgz, data).map_err(|e| e.to_string())?;
            } else {
                return Err("not a Kanki backup file".to_string());
            }
            // 3.69: unpacked in Rust, entry by entry: no link, no path out of the folder (Zip-Slip)
            let packed = std::fs::read(&tgz).map_err(|e| e.to_string())?;
            crate::bkcrypt::unpack(&packed, std::path::Path::new(&x), false)?;
            dbfile = format!("{}/kanki.db", x);
            meta = std::fs::read_to_string(format!("{}/meta.json", x))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or(Value::Null);
            unpacked = true;
        }
        // the database is checked whole and made ready BEFORE anything of this server is touched: a damaged
        // backup leaves every server file as it was
        prepare_db(&dbfile, &tmp)?;
        let mut extra: Vec<String> = vec![];
        if full && unpacked {
            put_server_files(&x, &ddir, &mut extra)?;
        }
        // put in place by the next start (`take_pending`), not now: this running panel still has the
        // old database open, and what it writes before it stops (its write-ahead log) must never land
        // on the restored one
        std::fs::rename(&tmp, format!("{}/{}", ddir, PENDING)).map_err(|e| e.to_string())?;
        crate::util::sync_path(&ddir).map_err(|e| e.to_string())?;
        let mut message = if full {
            "database + server files restored".to_string()
        } else {
            "database restored".to_string()
        };
        if !extra.is_empty() {
            message.push_str(&format!(" ({})", extra.join(", ")));
        }
        Ok(Restored { message, meta })
    })();
    if res.is_err() {
        for f in [tmp.clone(), format!("{}-wal", tmp), format!("{}-shm", tmp)] {
            if let Err(e) = crate::util::shred_remove(&f) {
                eprintln!("restore: {}: {}", f, e);
            }
        }
    }
    shred_dir(&dir);
    res
}

/// The backup's database `dbfile`, checked whole (an SQLite file that opens, passes its integrity check and has
/// the panel's tables), copied to `tmp` (0600), unfrozen and with its write-ahead log folded in and gone
pub(super) fn prepare_db(dbfile: &str, tmp: &str) -> Result<(), String> {
    let head = std::fs::read(dbfile).map_err(|_| "database missing in backup".to_string())?;
    if head.len() < 100 || &head[..15] != b"SQLite format 3" {
        return Err("database in backup is invalid".to_string());
    }
    {
        let c = rusqlite::Connection::open_with_flags(
            dbfile,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|_| "database in backup is invalid".to_string())?;
        let check: String = c
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(|_| "database in backup is damaged".to_string())?;
        if check != "ok" {
            return Err(format!(
                "database in backup is damaged ({})",
                check.chars().take(80).collect::<String>()
            ));
        }
        let ok: Result<i64, _> = c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0));
        let ok2: Result<i64, _> = c.query_row("SELECT COUNT(*) FROM settings", [], |r| r.get(0));
        if ok.is_err() || ok2.is_err() {
            return Err("database in backup is damaged (no users / settings table)".to_string());
        }
    }
    write_private_bytes(tmp, &head).map_err(|e| e.to_string())?;
    // a backup taken by a move was made with the panel frozen: the restored panel must run
    {
        let c = rusqlite::Connection::open(tmp)
            .map_err(|e| format!("the restored database cannot be opened: {}", e))?;
        c.execute("DELETE FROM settings WHERE k IN ('mig_frozen','mig_token','mig_pass','mig_cmd','mig_exp','mig_fetched')", [])
            .map_err(|e| format!("the restored database cannot be unfrozen: {}", e))?;
        // one file, no log beside it: what the next start opens is all there is
        c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(|e| format!("the restored database: {}", e))?;
        c.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()))
            .map_err(|e| format!("the restored database: {}", e))?;
    }
    for f in [format!("{}-wal", tmp), format!("{}-shm", tmp)] {
        crate::sys::remove(std::path::Path::new(&f));
    }
    crate::util::sync_path(tmp).map_err(|e| e.to_string())
}

/// The server files, node pins, app files and certificates of an unpacked backup `x` put in place (only the
/// known server files, and only as plain files: a backup must not be able to write anywhere else)
pub(super) fn put_server_files(x: &str, ddir: &str, extra: &mut Vec<String>) -> Result<(), String> {
    for f in FILES {
        let src = format!("{}/files{}", x, f);
        let is_plain = std::fs::symlink_metadata(&src)
            .map(|m| m.is_file())
            .unwrap_or(false);
        if !is_plain {
            continue;
        }
        if let Some(parent) = std::path::Path::new(f).parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {}", parent.display(), e))?;
        }
        // 3.68: secrets come back 0600 with the owner the file had (Hysteria's config stays the
        // `hysteria` user's); the TLS files keep the mode they had (Caddy's group reads them)
        let data = std::fs::read(&src).map_err(|e| format!("{}: {}", f, e))?;
        let keep = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(f)
                .ok()
                .map(|m| m.permissions().mode() & 0o7777)
        };
        write_private_bytes(f, &data).map_err(|e| format!("{}: {}", f, e))?;
        if *f == "/etc/hysteria/config.yaml" {
            crate::util::service_readable(f, "hysteria").map_err(|e| format!("{}: {}", f, e))?;
        } else if f.starts_with("/etc/kanki/tls/") || *f == "/etc/kanki/repo" {
            let mode = keep.unwrap_or(if *f == "/etc/kanki/repo" {
                0o644
            } else {
                0o640
            });
            crate::util::chmod_if_present(f, mode).map_err(|e| format!("{}: {}", f, e))?;
        }
    }
    let pins = copy_flat(&format!("{}/nodepins", x), &format!("{}/nodepins", ddir));
    if pins > 0 {
        extra.push(format!("{} node certificate pins", pins));
    }
    if std::path::Path::new(&format!("{}/apps", x)).is_dir() {
        let n = copy_flat(&format!("{}/apps", x), &format!("{}/apps", ddir));
        if n > 0 {
            extra.push(format!("{} app files", n));
        }
    }
    extra.extend(restore_extra(x));
    Ok(())
}

/// A work folder that held a plain database and keys: every file in it overwritten with zeros, then the folder
/// removed (a snapshot never stays readable in free blocks)
pub(super) fn shred_dir(dir: &str) {
    fn walk(p: &std::path::Path) {
        let Ok(rd) = std::fs::read_dir(p) else { return };
        for e in rd.flatten() {
            let path = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&path),
                Ok(t) if t.is_file() => {
                    if let Err(err) = crate::util::shred_remove(&path.to_string_lossy()) {
                        eprintln!("backup: {} not wiped: {}", path.display(), err);
                    }
                }
                _ => {}
            }
        }
    }
    walk(std::path::Path::new(dir));
    if let Err(e) = std::fs::remove_dir_all(dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("backup: {}: {}", dir, e);
        }
    }
}

/// Marks in the restored settings file that this start follows a restore: from another server (its
/// IP is replaced in the panel's addresses, see `migrate::after_move`) or this one.
/// `old_ip` comes from the backup's own meta: only an IP address goes into kanki.env (never a line of its own).
pub(super) fn mark_restored(old_ip: &str) -> Result<(), String> {
    mark_restored_in(crate::ENV_PATH, old_ip)
}

pub(super) fn mark_restored_in(path: &str, old_ip: &str) -> Result<(), String> {
    let t = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {}", path, e)),
    };
    let mut lines: Vec<String> = t
        .lines()
        .filter(|l| !l.starts_with("MOVED_FROM=") && !l.starts_with("RESTORED_AT="))
        .map(|l| l.to_string())
        .collect();
    match old_ip.parse::<std::net::IpAddr>() {
        Ok(ip) => lines.push(format!("MOVED_FROM={}", ip)),
        Err(_) if old_ip.is_empty() => {}
        Err(_) => eprintln!(
            "restore: the backup names no IP address as its server ({:?}): not taken",
            old_ip.chars().take(60).collect::<String>()
        ),
    }
    lines.push(format!("RESTORED_AT={}", now()));
    crate::util::write_private(path, &(lines.join("\n") + "\n"))
        .map_err(|e| format!("{}: {}", path, e))
}

pub(super) const CADDYFILE: &str = "/etc/caddy/Caddyfile";

pub(super) const VPN_CONFS: &[&str] = &[
    "/etc/wireguard/wg0.conf",
    "/etc/amnezia/amneziawg/awg0.conf",
];

/// Every `reverse_proxy 127.0.0.1:<port>` of a Caddyfile sent to `port`.
pub(super) fn set_proxy_port(cf: &str, port: &str) -> String {
    cf.lines()
        .map(|l| match l.find("reverse_proxy 127.0.0.1:") {
            Some(i) => {
                let head = &l[..i + "reverse_proxy 127.0.0.1:".len()];
                let rest = &l[head.len()..];
                let tail = rest.trim_start_matches(|c: char| c.is_ascii_digit());
                format!("{}{}{}", head, port, tail)
            }
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
        + if cf.ends_with('\n') { "\n" } else { "" }
}

/// The network card in the NAT rules of a VPN config (`-o <card> -j MASQUERADE`) set to `eth`.
pub(super) fn set_masq_iface(conf: &str, eth: &str) -> String {
    let mut out = String::new();
    let mut rest = conf;
    while let Some(i) = rest.find(" -o ") {
        let after = &rest[i + 4..];
        let end = after.find(' ').unwrap_or(after.len());
        if after[end..].starts_with(" -j MASQUERADE") {
            out.push_str(&rest[..i + 4]);
            out.push_str(eth);
            rest = &after[end..];
        } else {
            out.push_str(&rest[..i + 4]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The network card of the default route.
pub(super) fn default_iface() -> String {
    for l in std::fs::read_to_string("/proc/net/route")
        .unwrap_or_default()
        .lines()
        .skip(1)
    {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() > 1 && f[1] == "00000000" {
            return f[0].to_string();
        }
    }
    String::new()
}

/// After a full restore the server files are the old server's: Caddy still sends the panel's
/// requests to the port of the install made here (the panel page answered 502), and the VPN
/// configs name the old server's network card. Both are set to this server.
/// Blocking (the Caddyfile lock is taken the blocking way): call it from `spawn_blocking`.
pub(super) fn after_full_restore() {
    let env = crate::util::load_env(crate::ENV_PATH);
    if let Some(port) = env.get("PANEL_PORT").filter(|p| p.parse::<u16>().is_ok()) {
        // the Caddyfile is shared with the subscription and CDN blocks: their lock, and only a file Caddy accepts
        let _caddy = crate::caddy::lock().blocking_lock();
        if let Ok(cf) = std::fs::read_to_string(CADDYFILE) {
            let n = set_proxy_port(&cf, port);
            if n != cf {
                if let Err(e) = crate::caddy::write_validated(&n) {
                    eprintln!("restore: the Caddyfile keeps its old panel port: {}", e);
                }
            }
        }
    }
    let eth = default_iface();
    if !eth.is_empty() {
        for c in VPN_CONFS {
            if let Ok(t) = std::fs::read_to_string(c) {
                let n = set_masq_iface(&t, &eth);
                if n != t {
                    // the VPN configs hold private keys: owner only, written whole
                    if let Err(e) = crate::util::write_private(c, &n) {
                        eprintln!("restore: {}: {}", c, e);
                    }
                }
            }
        }
    }
}

/// The VPN services and Caddy restarted with the restored files (Hysteria2 stopped when the
/// restored settings have it off). Blocking.
pub(super) fn restart_services() {
    let sc = |args: &[&str]| {
        crate::sys::logged("restore", "systemctl", args, 90);
    };
    if std::path::Path::new(VPN_CONFS[0]).exists() {
        sc(&["restart", "wg-quick@wg0"]);
    }
    if std::path::Path::new(VPN_CONFS[1]).exists() {
        sc(&["restart", "awg-quick@awg0"]);
    }
    let env = crate::util::load_env(crate::ENV_PATH);
    if env
        .get("HY2_PORT")
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
    {
        sc(&["disable", "--now", "hysteria-server"]);
    } else {
        sc(&["restart", "hysteria-server"]);
    }
    if std::path::Path::new(CADDYFILE).exists() {
        sc(&["restart", "caddy"]);
    }
}
