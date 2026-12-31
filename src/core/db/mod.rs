//! Database (SQLite)
use crate::util::now;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use std::collections::HashSet;
use std::sync::Mutex;

mod accounts;
#[cfg(test)]
mod accounts_tests;
mod migrate;
mod model;
mod settings;
#[cfg(test)]
mod tests;

pub use accounts::TRIAL_KEEP_SECS;
use accounts::*;
pub use migrate::*;
pub use model::*;

pub struct Db(pub Mutex<Connection>, pub Memo, pub Kept);

/// The plans purchases point at: a hidden plan row (a custom purchase, an upgrade invoice) in here stays
pub const PLANS_IN_USE: &str = "SELECT plan_id FROM orders WHERE plan_id IS NOT NULL";

/// Values that never change once made (a key made on first use): read from the database once, then kept
#[derive(Default)]
pub struct Kept(Mutex<std::collections::HashMap<&'static str, String>>);

/// Values computed from the database, kept while nothing in it changed (3.74): each is stamped with the
/// connection's count of changed rows and SQLite's `data_version` (another connection's commit), and is used
/// again only within its time to live and while both are the same. Any write, here or by another process,
/// makes the next read compute it afresh, so an admin's save is seen at once.
#[derive(Default)]
pub struct Memo(Mutex<std::collections::HashMap<&'static str, MemoEntry>>);

type MemoEntry = (
    std::time::Instant,
    (i64, i64),
    std::sync::Arc<dyn std::any::Any + Send + Sync>,
);

/// Serialises picking a free user number + inserting it (and freeing one).
static SLOT: Mutex<()> = Mutex::new(());

/// Serialises the read-change-write of the drained servers' lists (`drain_keep:<node>`). Taken after `SLOT`.
static DRAIN: Mutex<()> = Mutex::new(());

/// The longest time one create / renew may add (100 years): bigger numbers would overflow `days * 86400`.
pub const MAX_DAYS: i64 = 36500;

/// days as given, kept within 0..=MAX_DAYS
fn clamp_days(days: i64) -> i64 {
    days.clamp(0, MAX_DAYS)
}

/// GB as given; not-a-number or negative is 0, and no more than a million GB
fn clamp_gb(gb: f64) -> f64 {
    if gb.is_finite() {
        gb.clamp(0.0, 1_000_000.0)
    } else {
        0.0
    }
}

/// log rows kept while running (the same bounds as at start)
const AUDIT_KEEP: i64 = 5000;

const LOGIN_LOG_KEEP: i64 = 2000;

/// The WireGuard / AmneziaWG address of a user in the server's /16 (`base` is "10.66" or "10.67").
/// Ids below 62500 keep the address they always had (third byte id/250, fourth id%250+2). Bigger ids
/// take the part of the /16 the first form never uses (third byte 250..255, fourth 1..254), so they are
/// still inside the server's network and its NAT. None when the /16 is full.
pub fn peer_ip(base: &str, user_id: i64) -> Option<String> {
    if user_id < 0 {
        return None;
    }
    if user_id < 62500 {
        return Some(format!(
            "{}.{}.{}",
            base,
            (user_id / 250) % 250,
            user_id % 250 + 2
        ));
    }
    let k = user_id - 62500;
    let (third, fourth) = (250 + k / 254, k % 254 + 1);
    (third <= 255).then(|| format!("{}.{}.{}", base, third, fourth))
}

/// Digits of a new subscription code (3.69: 39 = more than 128 bits; accounts from before keep theirs)
/// 3.77: how long a kept value (`Db::memo`: plans, price list, brand, rates) lives at most; any write to the
/// database (an admin's save) drops it at once
pub const MEMO_TTL: std::time::Duration = std::time::Duration::from_secs(30);

/// A whole, tidy copy of the database at `path` (an older copy there is replaced); only root reads it
fn vacuum_into(c: &Connection, path: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = format!("{}.new", path);
    crate::sys::remove(std::path::Path::new(&tmp));
    c.execute("VACUUM INTO ?1", [&tmp])
        .map_err(|e| e.to_string())?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("{}: {}", path, e))
}

impl Db {
    /// Opens (or makes) the database and brings its schema up to date. An error (a file that cannot be opened, a
    /// migration that failed) is given back: the program must not run on half a schema.
    pub fn try_open(path: &str) -> Result<Db, String> {
        let c = Connection::open(path).map_err(|e| format!("database {}: {}", path, e))?;
        // before anything else: another process (a CLI command, the backup) may hold the write lock right now
        c.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("database {}: busy timeout: {}", path, e))?;
        let step = |what: &str, r: rusqlite::Result<()>| {
            r.map_err(|e| format!("database {}: {}: {}", path, what, e))
        };
        let tables = c.execute_batch(
            "PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            CREATE TABLE IF NOT EXISTS users(id INTEGER PRIMARY KEY AUTOINCREMENT, username TEXT UNIQUE, code TEXT,
                limit_gb REAL DEFAULT 0, used_bytes INTEGER DEFAULT 0, expires_at INTEGER DEFAULT 0, max_conn INTEGER DEFAULT 1,
                enabled INTEGER DEFAULT 1, protocols TEXT DEFAULT 'wg,awg,hy2', nodes TEXT DEFAULT '', notes TEXT DEFAULT '',
                tg_id INTEGER DEFAULT 0, created_at INTEGER DEFAULT 0, last_seen INTEGER DEFAULT 0, online INTEGER DEFAULT 0, warned INTEGER DEFAULT 0);
            CREATE TABLE IF NOT EXISTS peers(user_id INTEGER, node_id TEXT, proto TEXT, privkey TEXT, pubkey TEXT, psk TEXT, ip TEXT,
                rx INTEGER DEFAULT 0, tx INTEGER DEFAULT 0, PRIMARY KEY(user_id,node_id,proto));
            CREATE TABLE IF NOT EXISTS nodes(id TEXT PRIMARY KEY, name TEXT, address TEXT, endpoint TEXT, token TEXT,
                enabled INTEGER DEFAULT 1, online INTEGER DEFAULT 0, last_sync INTEGER DEFAULT 0, info TEXT DEFAULT '{}');
            CREATE TABLE IF NOT EXISTS settings(k TEXT PRIMARY KEY, v TEXT);
            CREATE TABLE IF NOT EXISTS bot_users(tg_id INTEGER PRIMARY KEY, name TEXT, joined INTEGER, trial_used INTEGER DEFAULT 0,
                ref_by INTEGER DEFAULT 0, ref_rewarded INTEGER DEFAULT 0, blocked INTEGER DEFAULT 0);
            CREATE TABLE IF NOT EXISTS plans(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, days INTEGER, gb REAL, toman INTEGER,
                conns INTEGER DEFAULT 1, active INTEGER DEFAULT 1);
            CREATE TABLE IF NOT EXISTS orders(id INTEGER PRIMARY KEY AUTOINCREMENT, tg_id INTEGER, plan_id INTEGER, kind TEXT, target INTEGER,
                method TEXT, amount TEXT, status TEXT, ref TEXT, created INTEGER);
            CREATE TABLE IF NOT EXISTS discounts(code TEXT PRIMARY KEY, percent INTEGER, uses_left INTEGER);
            CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY, hash TEXT UNIQUE, username TEXT, ip TEXT, ua TEXT,
                created INTEGER, last_seen INTEGER, expires INTEGER);
            CREATE TABLE IF NOT EXISTS api_tokens(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, hash TEXT UNIQUE, prefix TEXT,
                scopes TEXT, created INTEGER, last_used INTEGER DEFAULT 0);
            CREATE TABLE IF NOT EXISTS login_log(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, username TEXT, ip TEXT, method TEXT, ok INTEGER);
            CREATE TABLE IF NOT EXISTS audit(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, actor TEXT, method TEXT, path TEXT, status INTEGER, ip TEXT);
            CREATE TABLE IF NOT EXISTS devices(user_id INTEGER, id TEXT, bound INTEGER DEFAULT 0, kind TEXT DEFAULT '', app TEXT DEFAULT '',
                ip TEXT DEFAULT '', first_seen INTEGER, last_seen INTEGER, PRIMARY KEY(user_id, id));",
        )
        ;
        step("tables", tables)?;
        step("columns before 3.64", migrate_columns(&c))?;
        step("server roles and user tiers", migrate_access(&c))?;
        step("token expiry and audit chain (3.68)", migrate_hardening(&c))?;
        step(
            "payment ledger, mini app nonces, vip tier (3.70)",
            migrate_phase3(&c),
        )?;
        step(
            "basic / pro / vip tiers and server tier tags (3.78)",
            migrate_tiers(&c),
        )?;
        step(
            "strict tiers and clean plan names (3.82)",
            migrate_strict(&c),
        )?;
        step("indexes (3.85)", migrate_indexes(&c))?;
        step("the panel's events (4.0)", migrate_events(&c))?;
        step(
            "what purchases keep of their plan (4.0)",
            crate::plans::migrate(&c),
        )?;
        step(
            "discount codes and what an order got (4.1)",
            crate::deal::migrate(&c),
        )?;
        step("the gift section (4.4)", crate::bot::migrate_gifts(&c))?;
        step(
            "the code a customer came with (4.6.7)",
            crate::bot::migrate_carried(&c),
        )?;
        // tables go here for the first time: the whole database is kept as it was before (`clean_db` removes the copy)
        if lean_drops(&c).map_err(|e| format!("database {}: {}", path, e))? {
            vacuum_into(&c, &before_lean(path))
                .map_err(|e| format!("database {}: the copy before 4.4: {}", path, e))?;
        }
        step("one shop, one gift section (4.4)", migrate_lean(&c))?;
        step("the plan labels (4.5.2)", migrate_labels_back(&c))?;
        step(
            "a new start for the free trials (4.6.7)",
            crate::bot::migrate_trials(&c),
        )?;
        step(
            "the update messages (4.6.7)",
            crate::bot::migrate_notices(&c),
        )?;
        // keep logs bounded
        trim_logs(&c);
        let db = Db(Mutex::new(c), Memo::default(), Kept::default());
        db.fix_services_once();
        db.retire_cores_once();
        db.retire_settings_once();
        Ok(db)
    }

    /// `try_open` for tests: a temp file that cannot be opened is the test's failure
    #[cfg(test)]
    pub fn open(path: &str) -> Db {
        Db::try_open(path).unwrap_or_else(|e| panic!("{}", e))
    }

    /// Keeps the audit and login logs bounded while the panel runs: called after each insert, it trims
    /// only every 200th row (one cheap delete, not one per request).
    pub fn note_log_row(&self) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        if N.fetch_add(1, Ordering::Relaxed) % 200 == 199 {
            self.with(trim_logs);
        }
    }

    pub fn with<T>(&self, f: impl FnOnce(&Connection) -> T) -> T {
        // a panic inside one query must not leave the database locked out for the rest of the run
        let c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        f(&c)
    }

    /// Every row of `sql` mapped by `f`; Err on the first one that cannot be read (never a silently shorter list)
    pub fn rows<T>(
        &self,
        sql: &str,
        p: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, String> {
        self.with(|c| -> rusqlite::Result<Vec<T>> {
            let mut s = c.prepare(sql)?;
            let v = s.query_map(p, f)?.collect::<rusqlite::Result<Vec<T>>>();
            v
        })
        .map_err(|e| e.to_string())
    }

    /// The stamp of the database's content: rows changed on this connection, and `data_version` (bumped by
    /// another connection's commit)
    fn stamp(&self) -> (i64, i64) {
        self.with(|c| {
            let n: i64 = c
                .query_row("SELECT total_changes()", [], |r| r.get(0))
                .unwrap_or(-1);
            let v: i64 = c
                .query_row("PRAGMA data_version", [], |r| r.get(0))
                .unwrap_or(-1);
            (n, v)
        })
    }

    /// `f()` kept under `key` for at most `ttl` while the database is unchanged (see `Memo`). `f` may read the
    /// database; it must not be called while a `with` closure of this database is running.
    pub fn memo<T: Clone + Send + Sync + 'static>(
        &self,
        key: &'static str,
        ttl: std::time::Duration,
        f: impl FnOnce() -> T,
    ) -> T {
        let st = self.stamp();
        if st.0 >= 0 && st.1 >= 0 {
            let g = self.1 .0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((at, s, v)) = g.get(key) {
                if *s == st && at.elapsed() < ttl {
                    if let Some(x) = v.downcast_ref::<T>() {
                        return x.clone();
                    }
                }
            }
        }
        let v = f();
        // computed from what the database held at `st`; a write made meanwhile changes the stamp, so the
        // stored copy is not used again
        self.1 .0.lock().unwrap_or_else(|e| e.into_inner()).insert(
            key,
            (
                std::time::Instant::now(),
                st,
                std::sync::Arc::new(v.clone()),
            ),
        );
        v
    }

    /// The value kept under `key`, made by `f` the first time (`f` returns None when it cannot be made yet: nothing
    /// is kept then). `f` runs under the lock, so two callers never make two different values.
    pub fn kept(&self, key: &'static str, f: impl FnOnce() -> Option<String>) -> Option<String> {
        let mut g = self.2 .0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = g.get(key) {
            return Some(v.clone());
        }
        let v = f()?;
        g.insert(key, v.clone());
        Some(v)
    }

    /// Forgets every kept value (an admin's save; any write already does this through the stamp)
    pub fn forget(&self) {
        self.1 .0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Runs `f` inside one `BEGIN IMMEDIATE` transaction (the write lock is taken first, so another process on
    /// the same file waits instead of reading half a change): committed when `f` returns Ok, rolled back on Err.
    /// `f` must use only the connection it is given (calling `self.with` inside would wait on itself).
    pub fn immediate<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        /// Rolls the transaction back when `f` panics: the connection (its lock is taken back after a panic) is
        /// never left inside a transaction that a later `BEGIN` would fail on or a later write would join
        struct Open<'a>(&'a Connection, bool);
        impl Drop for Open<'_> {
            fn drop(&mut self) {
                if !self.1 {
                    if let Err(e) = self.0.execute_batch("ROLLBACK") {
                        eprintln!("db: rollback after a failed change: {}", e);
                    }
                }
            }
        }
        let c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        c.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let mut open = Open(&c, false);
        let r = f(&c);
        // from here the result decides (commit or roll back) below
        open.1 = true;
        match r {
            Ok(v) => match c.execute_batch("COMMIT") {
                Ok(()) => Ok(v),
                Err(e) => {
                    let msg = e.to_string();
                    c.execute_batch("ROLLBACK")
                        .map_err(|r| format!("{}; rollback: {}", msg, r))?;
                    Err(msg)
                }
            },
            Err(e) => {
                c.execute_batch("ROLLBACK")
                    .map_err(|r| format!("{}; rollback: {}", e, r))?;
                Err(e)
            }
        }
    }

    pub fn exec(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<usize, String> {
        self.with(|c| c.execute(sql, p).map_err(|e| e.to_string()))
    }

    pub fn count(&self, sql: &str) -> i64 {
        self.with(|c| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0))
    }

    /// A server removed from the panel: its row, its keys and its drained-server list
    pub fn delete_node(&self, id: &str) -> Result<(), String> {
        let _drain = DRAIN.lock().unwrap_or_else(|e| e.into_inner());
        self.immediate(|c| {
            for sql in [
                "DELETE FROM nodes WHERE id=?1",
                "DELETE FROM peers WHERE node_id=?1",
                "DELETE FROM settings WHERE k='drain_keep:'||?1",
            ] {
                c.execute(sql, [id])
                    .map_err(|e| format!("{}: {}", sql, e))?;
            }
            Ok(())
        })
    }

    // ---------------- نودها
    pub fn nodes(&self) -> Vec<Node> {
        self.read_nodes().unwrap_or_else(|e| {
            eprintln!("db: reading servers: {}", e);
            vec![]
        })
    }

    /// `nodes` for a caller that must not take a database that cannot be read for «no server»
    pub fn read_nodes(&self) -> Result<Vec<Node>, String> {
        self.with(|c| -> rusqlite::Result<Vec<Node>> {
            let mut s = c.prepare(&format!(
                "SELECT {} FROM nodes ORDER BY id='local' DESC, name",
                NODE_COLS
            ))?;
            let v = s.query_map([], Node::from_row)?.collect();
            v
        })
        .map_err(|e| e.to_string())
    }

    pub fn node(&self, id: &str) -> Option<Node> {
        let r = self.with(|c| {
            c.query_row(
                &format!("SELECT {} FROM nodes WHERE id=?1", NODE_COLS),
                params![id],
                Node::from_row,
            )
            .optional()
        });
        r.unwrap_or_else(|e| {
            eprintln!("db: reading server {}: {}", id, e);
            None
        })
    }

    /// A drained node (no new users) keeps the users that were on it when it was drained: their ids,
    /// taken once when drain goes on (and for a node drained before this was kept: the first time it
    /// is asked). None = the node is not drained.
    pub fn drain_keep(&self, n: &Node) -> Option<std::collections::HashSet<i64>> {
        if !n.drain {
            return None;
        }
        let key = format!("drain_keep:{}", n.id);
        let _drain = DRAIN.lock().unwrap_or_else(|e| e.into_inner());
        let saved = self.get(&key);
        if let Ok(v) = serde_json::from_str::<Vec<i64>>(&saved) {
            return Some(v.into_iter().collect());
        }
        let ids: Vec<i64> = self
            .users()
            .iter()
            .filter(|u| u.on(n))
            .map(|u| u.id)
            .collect();
        self.set(
            &key,
            &serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into()),
        );
        Some(ids.into_iter().collect())
    }

    /// Drain switched on (the users on the node now stay) or off (the list is forgotten)
    pub fn drain_changed(&self, n: &Node) {
        let key = format!("drain_keep:{}", n.id);
        {
            let _drain = DRAIN.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = self.exec("DELETE FROM settings WHERE k=?1", &[&key]) {
                eprintln!("db: the drained list of {} was not reset: {}", n.id, e);
                return;
            }
        }
        // drained now: the users on it are taken at once (off: nothing is kept)
        if let Some(keep) = self.drain_keep(n) {
            eprintln!("{}: drained, {} users stay on it", n.id, keep.len());
        }
    }

    /// Does this node serve this user? Assigned to it (`User::on`), and on a drained node only users
    /// assigned by name or already there when it was drained. Every core and the links use this.
    pub fn serves(
        &self,
        u: &User,
        n: &Node,
        keep: Option<&std::collections::HashSet<i64>>,
    ) -> bool {
        // a panel or Iran-entry server never carries VPN users (3.70)
        n.role().serves_users()
            && u.on(n)
            && (u.explicit_nodes() || keep.is_none_or(|k| k.contains(&u.id)))
    }

    // ---------------- پیرها
    pub fn peer(&self, user_id: i64, node: &str, proto: &str) -> Option<Peer> {
        self.with(|c| {
            c.query_row(
                "SELECT user_id,node_id,proto,privkey,pubkey,psk,ip,rx,tx FROM peers WHERE user_id=?1 AND node_id=?2 AND proto=?3",
                params![user_id, node, proto],
                |r| {
                    Ok(Peer {
                        user_id: r.get(0)?,
                        node_id: r.get(1)?,
                        proto: r.get(2)?,
                        privkey: crate::secrets::opened(&crate::secrets::peer_label("privkey"), &r.get::<_, String>(3)?),
                        pubkey: r.get(4)?,
                        psk: crate::secrets::opened(&crate::secrets::peer_label("psk"), &r.get::<_, String>(5)?),
                        ip: r.get(6)?,
                        rx: r.get(7)?,
                        tx: r.get(8)?,
                    })
                },
            )
            .optional()
        })
        .unwrap_or_else(|e| {
            eprintln!("db: the {} keys of user {} on {}: {}", proto, user_id, node, e);
            None
        })
    }

    /// Every peer of a server, in one query: a round asked for each of them by itself, twice, and opened both of its keys
    /// each time. The private keys are not even read. A peer that cannot be read is logged and is not in here, so it is
    /// asked for by itself (`ensure_peer`), and so are all of them when the query fails.
    pub fn node_peers(&self, node: &str) -> NodePeers {
        let rows = self.rows(
            "SELECT user_id, proto, pubkey, psk, ip, rx, tx FROM peers WHERE node_id=?1",
            [node],
            |r| {
                let read = || -> rusqlite::Result<((i64, String), SyncPeer)> {
                    Ok((
                        (r.get(0)?, r.get(1)?),
                        SyncPeer {
                            pubkey: r.get(2)?,
                            psk: r.get(3)?,
                            ip: r.get(4)?,
                            rx: r.get(5)?,
                            tx: r.get(6)?,
                        },
                    ))
                };
                Ok(read())
            },
        );
        let rows = rows.unwrap_or_else(|e| {
            eprintln!("db: the keys on {}: {}", node, e);
            vec![]
        });
        // (opened here, where the database is free for others again)
        let label = crate::secrets::peer_label("psk");
        let mut all = NodePeers::with_capacity(rows.len());
        for r in rows {
            match r {
                Ok((of, mut p)) => {
                    p.psk = crate::secrets::opened(&label, &p.psk);
                    all.insert(of, p);
                }
                Err(e) => eprintln!("db: a key on {}: {}", node, e),
            }
        }
        all
    }

    /// پیر کاربر روی یک نود (اگر نبود، کلید ساخته می‌شود)
    pub fn ensure_peer(&self, user_id: i64, node: &str, proto: &str) -> Option<Peer> {
        if let Some(p) = self.peer(user_id, node, proto) {
            return Some(p);
        }
        let (privk, pubk) = crate::wg::genkey();
        let psk = crate::wg::genpsk();
        let base = if proto == "awg" { "10.67" } else { "10.66" };
        let Some(ip) = peer_ip(base, user_id) else {
            eprintln!(
                "{}: user {} has no free address left in {}.0.0/16 (user numbers up to 64023 fit)",
                proto, user_id, base
            );
            return None;
        };
        if let Err(e) = self.exec(
            "INSERT OR IGNORE INTO peers(user_id,node_id,proto,privkey,pubkey,psk,ip) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            &[&user_id, &node, &proto, &crate::secrets::seal(&crate::secrets::peer_label("privkey"), &privk), &pubk, &crate::secrets::seal(&crate::secrets::peer_label("psk"), &psk), &ip],
        ) {
            eprintln!("{}: the keys of user {} on {} were not saved: {}", proto, user_id, node, e);
            return None;
        }
        self.peer(user_id, node, proto)
    }
}

/// The account changes that must happen inside one transaction with other rows (an order, a discount, a claim):
/// each takes the open connection (see `Db::immediate`); `Db`'s own methods of the same names call these.
pub mod txn;

fn trim_logs(c: &Connection) {
    for (sql, keep) in [
        ("DELETE FROM audit WHERE id <= (SELECT id FROM audit ORDER BY id DESC LIMIT 1 OFFSET ?1)", AUDIT_KEEP),
        ("DELETE FROM login_log WHERE id <= (SELECT id FROM login_log ORDER BY id DESC LIMIT 1 OFFSET ?1)", LOGIN_LOG_KEEP),
    ] {
        if let Err(e) = c.execute(sql, [keep]) {
            eprintln!("db: trimming the logs: {}", e);
        }
    }
}
