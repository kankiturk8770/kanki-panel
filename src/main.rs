//! Kanki Panel: WireGuard / AmneziaWG / Hysteria2 panel with a built-in Telegram sales bot
// Handlers return `Result<_, axum::response::Response>` so `?` can short-circuit straight to an HTTP reply
// (boxing it would only add an allocation per error), and the shared-state tuples are private to one module each.
#![allow(clippy::result_large_err, clippy::type_complexity)]
// core: database, shared helpers, SSL, pinned certificates, firewall, live numbers (src/core)
#[path = "core/access.rs"]
mod access;
#[cfg(test)]
#[path = "core/access_tests.rs"]
mod access_tests;
#[path = "core/caddy.rs"]
mod caddy;
#[path = "core/certbot/mod.rs"]
mod certbot;
#[path = "core/counted.rs"]
mod counted;
#[path = "core/creds.rs"]
mod creds;
#[path = "core/db/mod.rs"]
mod db;
#[path = "core/events.rs"]
mod events;
#[path = "core/fw/mod.rs"]
mod fw;
#[path = "core/journal.rs"]
mod journal;
#[path = "core/live.rs"]
mod live;
#[path = "core/netq.rs"]
mod netq;
#[path = "core/nic.rs"]
mod nic;
#[path = "core/pin.rs"]
mod pin;
#[path = "core/plans.rs"]
mod plans;
#[path = "core/release.rs"]
mod release;
#[path = "core/secrets.rs"]
mod secrets;
#[path = "core/selfup.rs"]
mod selfup;
#[path = "core/setup.rs"]
mod setup;
#[path = "core/sign.rs"]
mod sign;
#[cfg(test)]
#[path = "core/sign_tests.rs"]
mod sign_tests;
#[path = "core/sni.rs"]
mod sni;
#[path = "core/sys.rs"]
mod sys;
#[path = "core/util/mod.rs"]
mod util;

// panel: the admin panel's web server and API, login and tokens, request limits, system and updates, backups (src/panel)
#[path = "panel/admin/mod.rs"]
mod admin;
#[path = "panel/api/mod.rs"]
mod api;
#[path = "panel/auth/mod.rs"]
mod auth;
#[path = "panel/backup/mod.rs"]
mod backup;
#[path = "panel/bkcrypt.rs"]
mod bkcrypt;
#[path = "panel/cdn.rs"]
mod cdn;
#[path = "panel/cleanup.rs"]
mod cleanup;
#[path = "panel/limit.rs"]
mod limit;
#[path = "panel/migrate.rs"]
mod migrate;
#[path = "panel/stored.rs"]
mod stored;

// servers: VPN servers (add, edit, remove), cores on/off per server, the second config through a tunnel, exit country (src/servers)
#[path = "servers/awgset.rs"]
mod awgset;
#[path = "servers/cores.rs"]
mod cores;
#[path = "servers/direct.rs"]
mod direct;
#[path = "servers/domain.rs"]
mod domain;
#[path = "servers/exitgeo.rs"]
mod exitgeo;
#[path = "servers/ports.rs"]
mod ports;
#[path = "servers/servers/mod.rs"]
mod servers;
#[path = "servers/traffic.rs"]
mod srvtraffic;
#[path = "servers/twin.rs"]
mod twin;

// subscription: the subscription on an Iran server or its own domain, users' devices, app files (src/subscription)
#[path = "subscription/apps.rs"]
mod apps;
#[path = "subscription/clientdl.rs"]
mod clientdl;
#[path = "subscription/devices.rs"]
mod devices;
#[path = "subscription/formats/mod.rs"]
mod formats;
#[path = "subscription/subdomain.rs"]
mod subdomain;
#[path = "subscription/subiran/mod.rs"]
mod subiran;
#[path = "subscription/sublink.rs"]
mod sublink;

// vpn: the VPN cores and syncing users to the servers (src/vpn)
#[path = "vpn/amnezia.rs"]
mod amnezia;
#[path = "vpn/apply.rs"]
mod apply;
#[path = "vpn/awgconf.rs"]
mod awgconf;
#[path = "vpn/awgsign.rs"]
mod awgsign;
#[path = "vpn/connlimit.rs"]
mod connlimit;
#[path = "vpn/corecfg.rs"]
mod corecfg;
#[path = "vpn/hy2.rs"]
mod hy2;
#[path = "vpn/hy2conf.rs"]
mod hy2conf;
#[path = "vpn/hy2meter.rs"]
mod hy2meter;
#[path = "vpn/isolate.rs"]
mod isolate;
#[path = "vpn/kept.rs"]
mod kept;
#[path = "vpn/mtu.rs"]
mod mtu;
#[path = "vpn/nodecall.rs"]
mod nodecall;
#[path = "vpn/places.rs"]
mod places;
#[path = "vpn/sync/mod.rs"]
mod sync;
#[path = "vpn/wg.rs"]
mod wg;

// bot: the Telegram sales bot, its shop and mini app, and the report bot (src/bot)
#[path = "bot/sales/mod.rs"]
mod bot;
#[path = "bot/buttons.rs"]
mod buttons;
#[path = "bot/deal.rs"]
mod deal;
#[path = "bot/miniapp.rs"]
mod miniapp;
#[path = "bot/monitor.rs"]
mod monitor;
#[path = "bot/pay.rs"]
mod pay;
#[path = "bot/shop.rs"]
mod shop;
#[path = "bot/upgrade.rs"]
mod upgrade;

// agents: the server registry, the server agent (Xray, firewall guard, updates) and server removals (src/agents)
#[path = "agents/mod.rs"]
mod agents;
// tunnelapi: the client of the kanki-tunnel controller (tunnels, agents, routes) and its panel pages (src/tunnelapi)
#[path = "tunnelapi/mod.rs"]
mod tunnelapi;

// xray: Xray-core on the servers and its part of the panel
mod xray;

use std::collections::HashMap;
use std::sync::atomic::AtomicI64;
use std::sync::{Arc, Mutex};

pub const ENV_PATH: &str = "/etc/kanki/kanki.env";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct App {
    pub db: db::Db,
    pub env: HashMap<String, String>,
    /// sub code -> username (Hysteria2 users allowed on this server)
    pub hy2_allowed: Mutex<HashMap<String, String>>,
    /// failed logins per IP: (count, first failure ts)
    pub login_fails: Mutex<HashMap<String, (u32, i64)>>,
    /// only one sync round at a time (prevents double-counted traffic)
    pub sync_lock: tokio::sync::Mutex<()>,
    /// last time the Telegram bot polled successfully
    pub bot_alive: AtomicI64,
    /// strict TLS client
    pub http: reqwest::Client,
    /// pinned (TOFU) clients for nodes with self-signed certificates, one per node
    pub pin_clients: Mutex<HashMap<String, Arc<reqwest::Client>>>,
    /// what every server's network card counted
    pub traffic: srvtraffic::Memory,
    /// which devices were written to their accounts' lists lately
    pub devices: devices::Noted,
}

/// A panel with an empty database of its own, for the tests
#[cfg(test)]
pub(crate) fn test_app() -> std::sync::Arc<App> {
    test_app_env(&[])
}

/// `test_app` with more settings of kanki.env (a node's NODE_TOKEN …)
#[cfg(test)]
pub(crate) fn test_app_env(extra: &[(&str, &str)]) -> std::sync::Arc<App> {
    test_app_on(extra, |_| {})
}

/// `test_app_env` whose database file `before` makes first (an older version's), before the panel opens it
#[cfg(test)]
pub(crate) fn test_app_on(
    extra: &[(&str, &str)],
    before: impl FnOnce(&std::path::Path),
) -> std::sync::Arc<App> {
    // the start comes before any request, as in `main`: set by the first one that is checked, it was a second after that one
    // was signed when the clock moved on in between
    sign::floor();
    let dir = std::env::temp_dir().join(format!("kanki-test-{}", util::rand_token(8)));
    std::fs::create_dir_all(&dir).unwrap();
    // DATA_DIR in the test's own directory: a test never writes to the real /var/lib/kanki (nor needs root for it)
    let mut env = HashMap::from([
        ("DOMAIN".to_string(), "fi.example.com".to_string()),
        (
            "BACKUP_PASS_FILE".to_string(),
            dir.join("backup.pass").to_string_lossy().to_string(),
        ),
        ("DATA_DIR".to_string(), dir.to_string_lossy().to_string()),
    ]);
    env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    before(&dir.join("kanki.db"));
    let db = db::Db::open(dir.join("kanki.db").to_str().unwrap());
    creds::init(&db).unwrap();
    sublink::init(&db).unwrap();
    std::sync::Arc::new(App {
        db,
        env,
        hy2_allowed: Mutex::new(Default::default()),
        login_fails: Mutex::new(Default::default()),
        sync_lock: tokio::sync::Mutex::new(()),
        bot_alive: AtomicI64::new(0),
        http: reqwest::Client::new(),
        pin_clients: Mutex::new(Default::default()),
        traffic: Default::default(),
        devices: Default::default(),
    })
}

impl App {
    /// HTTP client for one node: CA-checked, or certificate-pinned (TOFU) when the node has a
    /// self-signed certificate. The pin lives in {data_dir}/nodepins/<key>.pin: the first
    /// certificate seen is kept and any later change is refused (a MITM cannot keep
    /// impersonating the node after first contact).
    pub fn node_client(&self, key: &str, insecure: bool) -> Arc<reqwest::Client> {
        if !insecure {
            return Arc::new(self.http.clone());
        }
        let key = pin_key(key);
        let mut g = self.pin_clients.lock().unwrap_or_else(|e| e.into_inner());
        g.entry(key.clone())
            .or_insert_with(|| {
                Arc::new(crate::pin::pinned_client(
                    &self.node_pin_file(&key),
                    std::time::Duration::from_secs(125),
                ))
            })
            .clone()
    }
    /// {data_dir}/nodepins/<key>.pin
    pub fn node_pin_file(&self, key: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(self.data_dir())
            .join("nodepins")
            .join(format!("{}.pin", pin_key(key)))
    }
    /// Forgets the certificate pins of a node (by id and by address, files and cached clients):
    /// on delete, on a new address / certificate setting, and when a reinstalled node joins again
    /// (its self-signed certificate is new). The next contact pins again.
    pub fn forget_node_pins(&self, id: &str, addr: &str) {
        let mut g = self.pin_clients.lock().unwrap_or_else(|e| e.into_inner());
        for key in [id, addr] {
            crate::sys::remove(&self.node_pin_file(key));
            g.remove(&pin_key(key));
        }
        drop(g);
        // 3.69: a reinstalled node starts its signing ratchet again (with its new token)
        crate::nodecall::forget_node_sig(self, &[id, addr]);
    }
    /// The pin a node's first contact made (keyed by address) also becomes the pin of its id,
    /// so the certificate the admin added is the one later syncs expect.
    pub fn adopt_node_pin(&self, addr: &str, id: &str) {
        if let Err(e) = std::fs::copy(self.node_pin_file(addr), self.node_pin_file(id)) {
            eprintln!("{}: the certificate pin of {} not kept: {}", id, addr, e);
        }
        self.pin_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&pin_key(id));
    }
    /// The pin a joining node's first contact made under the one-off key `probe` becomes the pin of its
    /// address and id (their old pins go only now, once the new node answered with its token); the probe's
    /// own pin, client and signing state go.
    pub fn take_probe_pin(&self, probe: &str, id: &str, old_addr: &str, addr: &str) {
        self.forget_node_pins(id, old_addr);
        self.forget_node_pins(id, addr);
        let from = self.node_pin_file(probe);
        if from.exists() {
            for key in [addr, id] {
                if let Err(e) = std::fs::copy(&from, self.node_pin_file(key)) {
                    eprintln!("{}: the certificate pin not kept: {}", key, e);
                }
            }
        }
        self.forget_node_pins(probe, probe);
    }
    pub fn data_dir(&self) -> String {
        self.env
            .get("DATA_DIR")
            .cloned()
            .unwrap_or_else(|| "/var/lib/kanki".into())
    }
}

/// a node id or address as a file name
fn pin_key(key: &str) -> String {
    key.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn usage() {
    println!("kanki-panel {}\n\nCommands:\n  serve                      run the main panel (default)\n  node                       run the node agent\n  tunnel-agent               run the server agent (Xray, firewall guard, updates) on a server without a node\n  hash-password <pass>       print a password hash\n  reset-admin <user> <pass>  reset admin login, sessions and 2FA\n  reset-security             clear IP allow/deny lists and disable 2FA\n  set-bot <token> <admins>   set / change the Telegram sales bot (empty token = remove)\n  version", VERSION);
}

/// A secret given to the command line: "-" or nothing = the first line of stdin (3.68: so it is not in the
/// process list for other users to read); anything else is taken as it is, for scripts of older versions
fn secret_arg(a: Option<&String>) -> String {
    match a.map(|s| s.as_str()) {
        Some(v) if v != "-" => v.to_string(),
        _ => {
            let mut line = String::new();
            // a secret that could not be read is never taken as an empty one (it would clear the setting)
            if let Err(e) = std::io::stdin().read_line(&mut line) {
                eprintln!("could not read stdin: {}", e);
                std::process::exit(1);
            }
            line.trim_end_matches(['\n', '\r']).to_string()
        }
    }
}

/// The data folder 0700; the database, its WAL and shared memory, the env file and the WireGuard configs 0600;
/// Hysteria's config root:hysteria 0640 (its service reads it). Logged, never fatal: the panel must start.
fn secure_files(data: &str) {
    if let Err(e) = util::private_dir(data) {
        eprintln!("permissions: {}: {}", data, e);
    }
    if let Err(e) = util::private_dir(&format!("{}/tmp", data)) {
        eprintln!("permissions: {}/tmp: {}", data, e);
    }
    for f in ["kanki.db", "kanki.db-wal", "kanki.db-shm"] {
        if let Err(e) = util::chmod_if_present(&format!("{}/{}", data, f), 0o600) {
            eprintln!("permissions: {}/{}: {}", data, f, e);
        }
    }
    for f in [
        ENV_PATH,
        "/etc/wireguard/wg0.conf",
        "/etc/amnezia/amneziawg/awg0.conf",
    ] {
        if let Err(e) = util::chmod_if_present(f, 0o600) {
            eprintln!("permissions: {}: {}", f, e);
        }
    }
    if let Err(e) = util::service_readable("/etc/hysteria/config.yaml", "hysteria") {
        eprintln!("permissions: /etc/hysteria/config.yaml: {}", e);
    }
    harden_units();
}

/// What earlier versions left on this server
fn clean_leftovers() {
    let p = std::path::Path::new;
    util::clean_leftovers(p("/etc/kanki"), p("/usr/local/bin"));
}

/// Units installed before 3.68 get the hardening of new installs as a drop-in (PrivateTmp, NoNewPrivileges);
/// it takes effect at their next restart
const HARDENED: [&str; 3] = ["kanki-panel", "kanki-node", "kanki-tunnel"];

fn hardening_file(unit: &str) -> String {
    format!(
        "/etc/systemd/system/{}.service.d/10-kanki-hardening.conf",
        unit
    )
}

fn harden_units() {
    const DROP: &str =
        "# written by kanki-panel 3.68\n[Service]\nPrivateTmp=true\nNoNewPrivileges=true\n";
    let mut wrote = false;
    for unit in HARDENED {
        if !std::path::Path::new(&format!("/etc/systemd/system/{}.service", unit)).exists() {
            continue;
        }
        let f = hardening_file(unit);
        let dir = std::path::Path::new(&f).with_file_name("");
        if std::fs::read_to_string(&f)
            .map(|t| t == DROP)
            .unwrap_or(false)
        {
            continue;
        }
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&f, DROP)) {
            eprintln!("hardening: {}: {}", f, e);
            continue;
        }
        wrote = true;
    }
    if wrote {
        match std::process::Command::new("systemctl")
            .arg("daemon-reload")
            .status()
        {
            Ok(s) if s.success() => {}
            other => eprintln!("hardening: systemctl daemon-reload: {:?}", other),
        }
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("serve");
    // the three services: a new program that does not stay up is taken back
    if matches!(cmd, "serve" | "node" | "tunnel-agent") {
        selfup::boot_guard();
    }
    match cmd {
        "hash-password" => {
            // 3.68: the password comes on stdin ("-" or no argument), never as an argument other users could read
            let p = secret_arg(args.get(2));
            println!("{}", util::hash_password(&p));
            return;
        }
        // what this binary understands, for install.sh (it may be newer or older than the binary it runs)
        "features" => {
            println!("stdin-secrets");
            return;
        }
        // the installer: the values a new server's AmneziaWG starts with
        "awg-values" => {
            println!("{}", awgconf::first_values());
            return;
        }
        "version" | "--version" | "-v" => {
            println!("kanki-panel {}", VERSION);
            return;
        }
        "help" | "--help" | "-h" => {
            usage();
            return;
        }
        "tunnel-agent" => {
            netq::spawn();
            clean_leftovers();
            tokio::task::spawn_blocking(selfup::refresh_menu);
            tokio::spawn(selfup::settle());
            agents::agent::run(VERSION).await;
            return;
        }
        // the installer, after it put a moved or restored panel's database in place: the certificates of
        // the backup (only what this machine lacks)
        "restore-files" => {
            let Some(dir) = args.get(2) else {
                eprintln!("usage: kanki-panel restore-files <unpacked backup folder>");
                std::process::exit(1);
            };
            for d in backup::restore_extra(dir) {
                println!("restored: {}", d);
            }
            return;
        }
        // 3.69: the installer opens a backup with these (any format the panel ever made), never with
        // `openssl` + `tar` straight: the archive is authenticated and unpacked entry by entry
        // usage: KANKI_BK_PASS=… kanki-panel backup-unpack <backup file> <empty folder>
        "backup-unpack" => {
            let (Some(file), Some(dir)) = (args.get(2), args.get(3)) else {
                eprintln!("usage: KANKI_BK_PASS=<passphrase> kanki-panel backup-unpack <backup file> <empty folder>");
                std::process::exit(1);
            };
            let pass = std::env::var("KANKI_BK_PASS").unwrap_or_default();
            match backup::unpack_file(file, dir, &pass) {
                Ok(n) => println!("unpacked {} entries", n),
                Err(e) => {
                    eprintln!("{}", e);
                    std::process::exit(1);
                }
            }
            return;
        }
        _ => {}
    }

    // the one-shot commands: their arguments are checked before anything is opened or written, and they change
    // only the settings they name (no restore is put in place, no file or unit is touched, the floor of signed
    // requests is left to the running panel)
    let one_shot = match parse_one_shot(cmd, &args, secret_arg) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(1);
        }
    };

    let env = util::load_env(ENV_PATH);
    let data = env
        .get("DATA_DIR")
        .cloned()
        .unwrap_or_else(|| "/var/lib/kanki".into());
    if let Err(e) = util::private_dir(&data) {
        eprintln!("{}: {}", data, e);
        std::process::exit(1);
    }
    // a restore made in the panel last run is put in place before the database is opened (by the service only:
    // a command run beside it must not swap the database under it)
    if one_shot.is_none() {
        backup::take_pending(&data);
    }
    // 3.68: secrets at rest are sealed with the master key of the env file (made once when missing)
    let sealed = secrets::init(ENV_PATH);
    let db = match db::Db::try_open(&format!("{}/kanki.db", data)) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(1);
        }
    };
    if sealed {
        db.migrate_secrets();
    }
    // 3.69: the keys of the accounts' credentials and of their links (made once; one stored but unreadable stops the
    // start)
    if let Err(e) = creds::init(&db).and_then(|()| sublink::init(&db)) {
        eprintln!("the panel does not start: a key cannot be read: {}", e);
        std::process::exit(1);
    }

    match one_shot {
        Some(OneShot::ResetAdmin(u, p)) => {
            auth::audit_db(&db, "cli", "CLI", "reset-admin", 0, "local", "");
            db.set("admin_user", &u);
            db.set("admin_pass", &util::hash_password(&p));
            db.set("totp_on", "0");
            db.set("force_2fa", "0");
            if let Err(e) = db.exec("DELETE FROM sessions", &[]) {
                eprintln!(
                    "the admin was reset but the open sessions were not ended: {}",
                    e
                );
                std::process::exit(1);
            }
            println!("Admin reset. Restart the panel: systemctl restart kanki-panel");
            return;
        }
        Some(OneShot::SetBot(token, admins)) => {
            auth::audit_db(&db, "cli", "CLI", "set-bot", 0, "local", "");
            db.set("bot_token", &token);
            db.set("bot_admins", &admins);
            db.set("bot_paused", "0");
            println!(
                "{}",
                if token.is_empty() {
                    "Telegram bot removed."
                } else {
                    "Telegram bot saved."
                }
            );
            return;
        }
        Some(OneShot::ResetSecurity) => {
            auth::audit_db(&db, "cli", "CLI", "reset-security", 0, "local", "");
            db.set("ip_allow", "");
            db.set("ip_deny", "");
            db.set("totp_on", "0");
            db.set("force_2fa", "0");
            println!("IP policy cleared and 2FA disabled.");
            return;
        }
        None => {}
    }
    // 3.68: the data folder (database, its WAL, keys, backups' work files) is root's alone
    secure_files(&data);
    clean_leftovers();
    // 3.69: no signed request made before this start is taken (the nonces seen before a restart are gone)
    sign::init_floor(&format!(
        "{}/sig-floor-{}",
        data,
        if cmd == "node" { "node" } else { "panel" }
    ));

    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .connect_timeout(crate::pin::CONNECT_TIMEOUT)
        .pool_idle_timeout(crate::pin::POOL_IDLE)
        .tcp_keepalive(crate::pin::TCP_KEEPALIVE)
        .build()
        .unwrap_or_else(|e| {
            eprintln!("http client: {}", e);
            std::process::exit(1);
        });
    let app = Arc::new(App {
        db,
        env,
        hy2_allowed: Mutex::new(HashMap::new()),
        login_fails: Mutex::new(HashMap::new()),
        sync_lock: tokio::sync::Mutex::new(()),
        bot_alive: AtomicI64::new(0),
        http,
        pin_clients: Mutex::new(HashMap::new()),
        traffic: Default::default(),
        devices: Default::default(),
    });

    // short, fair network queues (games): panel and VPN node alike
    netq::spawn();
    tokio::task::spawn_blocking(selfup::refresh_menu);
    {
        let a = app.clone();
        tokio::spawn(async move {
            if let Some(from) = selfup::settle().await {
                eprintln!("update: version {} is settled (it was {})", VERSION, from);
                if a.db.node("local").is_some() {
                    events::note(
                        &a,
                        events::INFO,
                        "local",
                        "updated",
                        serde_json::json!({ "from": from, "to": VERSION }),
                    );
                }
            }
        });
    }

    // the users of the last sync are served from the first moment, and Hysteria2's counters are read from now on
    kept::restore(&app);
    hy2meter::start(app.clone());
    tokio::task::spawn_blocking(domain::mend_hook);
    fw::again_loop();

    if cmd == "node" {
        let port = app
            .env
            .get("NODE_PORT")
            .cloned()
            .unwrap_or_else(|| "2096".into());
        // new installs put Caddy (TLS) in front and bind locally; old installs listened publicly
        // 3.68: without NODE_BIND a node with Caddy in front (NODE_PUBLIC_PORT set by the installer) binds only to
        // 127.0.0.1; an old plain-HTTP node (no Caddy) keeps 0.0.0.0 so the panel still reaches it
        let bind = app.env.get("NODE_BIND").cloned().unwrap_or_else(|| {
            if app.env.get("NODE_PUBLIC_PORT").is_some_and(|p| !p.trim().is_empty()) {
                "127.0.0.1".into()
            } else {
                eprintln!("kanki node: NODE_BIND is not set and there is no TLS front: listening on 0.0.0.0 (reinstall the node to get TLS)");
                "0.0.0.0".into()
            }
        });
        serve_on("kanki node agent", &bind, &port, api::node_router(app)).await;
        return;
    }

    if let Err(e) = stored::check(&app) {
        eprintln!("the panel does not start: {}. Nothing was changed. Put a backup back, or go back to the previous version (the `kanki` menu)", e);
        std::process::exit(1);
    }

    // the panel server itself
    if app.db.node("local").is_none() {
        let name = app
            .env
            .get("LOCAL_NAME")
            .cloned()
            .unwrap_or_else(|| "Main".into());
        if let Err(e) = app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online) VALUES('local',?1,'','','',1)", &[&name]) {
            eprintln!("the panel server could not be added: {}", e);
        }
    }
    // the first start on a new server after a move or a restore
    migrate::after_move(&app);
    migrate::load_frozen(&app);
    tokio::spawn(migrate::freeze_loop(app.clone()));
    {
        let a = app.clone();
        std::thread::spawn(move || {
            subdomain::ensure_on_start(&a);
            cdn::ensure_on_start(&a);
        });
    }

    // 3.61: the typed Iran addresses of the second config go once (the tunnels give them)
    agents::forget_old_tunnels(&app);
    tokio::spawn(sync::run(app.clone()));
    // the deletions of servers that are over leave nothing behind
    tokio::spawn(agents::removal_loop(app.clone()));
    // where each VPN server's traffic leaves (country and city for the app's map)
    tokio::spawn(exitgeo::run(app.clone()));
    // what every server's network card moved (the traffic table of the servers)
    tokio::spawn(srvtraffic::run(app.clone()));
    tokio::spawn(agents::local_loop(app.clone()));
    tokio::spawn(agents::ktupdate::resume(app.clone()));
    // the kanki-tunnel controller's tunnels, agents and routes, read every 10 seconds
    tokio::spawn(tunnelapi::refresh_loop(app.clone()));
    // a node and an agent of the same machine (added apart before 3.9) are shown as one server
    tokio::spawn(servers::link_loop(app.clone()));
    // the direct names of the servers (fr.example.com …) for the app's direct configs, checked every 5 minutes
    tokio::spawn(direct::run(app.clone()));
    // this server's public IP, written into every backup
    tokio::spawn(migrate::ip_loop(app.clone()));
    plans::purge_hidden_once(&app.db);
    xray::panel::cdn_moves_once(&app);
    xray::panel::lists_follow_once(&app);
    tokio::spawn(xray::panel::local_loop(app.clone()));
    // a REALITY target that moved to a shared CDN (it would make the server a free relay)
    tokio::spawn(xray::panel::watch_targets(app.clone()));
    tokio::spawn(xray::panel::keep_accounts(app.clone()));
    // the pinned Xray as the panel's own checker (it serves nobody here)
    if !xray::panel::settings(&app).servers.is_empty() {
        tokio::task::spawn_blocking(|| {
            if let Err(e) = xray::tool::fetch() {
                eprintln!("xray: the panel has no copy to try configs with: {}", e);
            }
        });
    }
    // the panel's own log: what is wrong now and why
    tokio::spawn(events::watch(app.clone()));
    // certificates of this server (Xray) that are close to their end
    certbot::renew_loop();
    // 3.72: the Iran subscription relay's TLS passthrough (the panel holds the certificate and opens TLS)
    tokio::spawn(subiran::panel_loop(app.clone()));
    servers::install_cores(&app);
    // 4.6.7: every server's AmneziaWG gets values of the newest generation once
    tokio::spawn(awgset::renew_awg_loop(app.clone()));
    tokio::spawn(cleanup::sweep_loop(app.clone()));
    // the sales bot
    if let Some(b) = bot::Bot::new(app.clone()) {
        tokio::spawn(b.run());
        eprintln!("telegram bot started");
    }
    // the alerts (servers, tunnels, paths) and the report bot when it has its own token
    monitor::start(app.clone());

    let port = app
        .env
        .get("PANEL_PORT")
        .cloned()
        .unwrap_or_else(|| "8080".into());
    let bind = app
        .env
        .get("PANEL_BIND")
        .cloned()
        .unwrap_or_else(|| "127.0.0.1".into());
    serve_on("kanki panel", &bind, &port, api::master_router(app)).await;
}

/// The one-shot command `cmd` with its arguments checked (`secret` reads a secret argument, "-" = stdin), None for
/// the services (`serve`, `node`), an error for a command nobody knows
fn parse_one_shot(
    cmd: &str,
    args: &[String],
    secret: impl Fn(Option<&String>) -> String,
) -> Result<Option<OneShot>, String> {
    match cmd {
        "reset-admin" => {
            let Some(u) = args.get(2).map(|u| u.trim().to_string()).filter(|u| {
                !u.is_empty() && u.chars().count() <= 64 && !u.chars().any(char::is_control)
            }) else {
                return Err("usage: kanki-panel reset-admin <user> -   (the password on stdin; the user is 1 to 64 characters)".into());
            };
            if auth::reserved_admin_name(&u) {
                return Err("this username is reserved (api-key, token:…), pick another".into());
            }
            let p = secret(args.get(3));
            if p.chars().count() < auth::MIN_PASSWORD {
                return Err(format!(
                    "the password must be at least {} characters",
                    auth::MIN_PASSWORD
                ));
            }
            Ok(Some(OneShot::ResetAdmin(u, p)))
        }
        "set-bot" => {
            let token = secret(args.get(2)).trim().to_string();
            let admins = args
                .get(3)
                .map(|a| a.trim().to_string())
                .unwrap_or_default();
            // a bot token is <digits>:<letters, digits, - and _>; the admins are Telegram ids, comma separated
            let token_ok = token.is_empty()
                || token.split_once(':').is_some_and(|(id, k)| {
                    !id.is_empty()
                        && id.bytes().all(|c| c.is_ascii_digit())
                        && (30..=64).contains(&k.len())
                        && k.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
                });
            let admins_ok = admins
                .split(',')
                .map(|a| a.trim())
                .filter(|a| !a.is_empty())
                .all(|a| a.len() <= 20 && a.bytes().all(|c| c.is_ascii_digit()));
            if !token_ok || !admins_ok {
                return Err("usage: kanki-panel set-bot <token|-> [admin id,admin id]   (a token from @BotFather, numeric Telegram ids)".into());
            }
            Ok(Some(OneShot::SetBot(token, admins)))
        }
        "reset-security" => Ok(Some(OneShot::ResetSecurity)),
        // the two services
        "serve" | "node" => Ok(None),
        // 4.0: an unknown command never falls through to starting a panel (a leftover `kanki-panel dns` unit did)
        _ => Err(format!(
            "unknown command: {} (kanki-panel help)",
            cmd.chars().take(40).collect::<String>()
        )),
    }
}

/// A command run once from the shell, its arguments already checked
#[derive(Debug, PartialEq)]
enum OneShot {
    ResetAdmin(String, String),
    SetBot(String, String),
    ResetSecurity,
}

/// Serves `router` on `bind`:`port` (an IPv6 address in brackets) until SIGTERM or Ctrl-C: the requests that are
/// running finish, then the program ends. A port that cannot be bound ends the program with an error.
async fn serve_on(what: &str, bind: &str, port: &str, router: axum::Router) {
    let Ok(port) = port.trim().parse::<u16>() else {
        eprintln!("{}: the port {:?} is not a port", what, port);
        std::process::exit(1);
    };
    let addr = util::host_port(
        bind.trim().trim_start_matches('[').trim_end_matches(']'),
        port,
    );
    eprintln!("{} {} on {}", what, VERSION, addr);
    let l = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{}: {}: {}", what, addr, e);
            std::process::exit(1);
        }
    };
    let r = axum::serve(
        l,
        router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(stop_signal())
    .await;
    if let Err(e) = r {
        eprintln!("{}: {}", what, e);
        std::process::exit(1);
    }
    eprintln!("{}: stopped", what);
}

/// SIGTERM (systemctl stop / restart) or Ctrl-C
async fn stop_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    match signal(SignalKind::terminate()) {
        Ok(mut term) => {
            tokio::select! {
                _ = term.recv() => {}
                r = tokio::signal::ctrl_c() => if let Err(e) = r { eprintln!("Ctrl-C: {}", e) },
            }
        }
        Err(e) => {
            eprintln!(
                "SIGTERM cannot be caught ({}): only Ctrl-C stops gracefully",
                e
            );
            if let Err(e) = tokio::signal::ctrl_c().await {
                eprintln!("Ctrl-C: {}", e);
                std::future::pending::<()>().await;
            }
        }
    }
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn one_shot_commands_are_checked_before_anything_is_opened() {
        let a = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let pw = |_: Option<&String>| "a-long-enough-password".to_string();
        // the name is saved trimmed
        assert_eq!(
            parse_one_shot(
                "reset-admin",
                &a(&["k", "reset-admin", "  boss  ", "-"]),
                pw
            ),
            Ok(Some(OneShot::ResetAdmin(
                "boss".into(),
                "a-long-enough-password".into()
            )))
        );
        for bad in [
            &["k", "reset-admin"][..],
            &["k", "reset-admin", "   "],
            &["k", "reset-admin", "a\nb"],
        ] {
            assert!(
                parse_one_shot("reset-admin", &a(bad), pw).is_err(),
                "{:?}",
                bad
            );
        }
        assert!(parse_one_shot(
            "reset-admin",
            &a(&["k", "reset-admin", "boss", "-"]),
            |_| "short".into()
        )
        .is_err());
        let tok = format!("123456:{}", "A".repeat(35));
        assert_eq!(
            parse_one_shot("set-bot", &a(&["k", "set-bot", "-", " 1,2 "]), |_| tok
                .clone()),
            Ok(Some(OneShot::SetBot(tok.clone(), "1,2".into())))
        );
        assert_eq!(
            parse_one_shot("set-bot", &a(&["k", "set-bot", "-"]), |_| String::new()),
            Ok(Some(OneShot::SetBot(String::new(), String::new())))
        );
        assert!(
            parse_one_shot("set-bot", &a(&["k", "set-bot", "-"]), |_| "not a token"
                .into())
            .is_err()
        );
        assert!(
            parse_one_shot("set-bot", &a(&["k", "set-bot", "-", "1;rm"]), |_| tok
                .clone())
            .is_err()
        );
        assert_eq!(parse_one_shot("serve", &a(&["k"]), pw), Ok(None));
        assert_eq!(parse_one_shot("node", &a(&["k", "node"]), pw), Ok(None));
        // a removed command (Kanki DNS) or a typo is refused, never run as the panel
        for bad in ["dns", "srve", ""] {
            assert!(
                parse_one_shot(bad, &a(&["k", bad]), pw).is_err(),
                "{:?}",
                bad
            );
        }
    }
}
