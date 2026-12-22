//! Database (SQLite)
use crate::util::now;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use std::sync::Mutex;

pub struct Db(pub Mutex<Connection>, pub Memo, pub Kept);

/// The plans purchases point at: a hidden plan row (a custom purchase, an upgrade invoice) in here stays
pub const PLANS_IN_USE: &str = "SELECT plan_id FROM orders WHERE plan_id IS NOT NULL UNION SELECT plan_id FROM app_orders UNION SELECT plan_id FROM app_intents";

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

#[derive(Clone, Debug, Default, Serialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub code: String,
    pub limit_gb: f64,
    pub used_bytes: i64,
    pub expires_at: i64,
    pub max_conn: i64,
    pub enabled: bool,
    pub protocols: String,
    pub nodes: String,
    pub notes: String,
    pub tg_id: i64,
    pub created_at: i64,
    pub last_seen: i64,
    pub online: i64,
    pub warned: i64,
    /// the stored tier ('basic' | 'pro' | 'vip'; a name before 3.78 still reads; empty = not set yet, see `tier()`)
    #[serde(rename = "tier_stored")]
    pub tier_raw: String,
    /// 3.69: 1 = the Xray / Hysteria2 credentials are keyed by the panel (`creds`); 0 = derived from the code as
    /// before (every account made earlier)
    #[serde(skip)]
    pub cred: i64,
    /// 3.82: true = delivered as a strict tier (V2Ray only / AmneziaWG + WireGuard only / the Kanki app only);
    /// false = an account delivered before 3.82, which keeps what it has and how it was shown until its next renewal
    pub strict: bool,
}

impl User {
    fn from_row(r: &Row) -> rusqlite::Result<User> {
        Ok(User {
            id: r.get(0)?,
            username: r.get(1)?,
            code: r.get(2)?,
            limit_gb: r.get(3)?,
            used_bytes: r.get(4)?,
            expires_at: r.get(5)?,
            max_conn: r.get(6)?,
            enabled: r.get::<_, i64>(7)? == 1,
            protocols: r.get(8)?,
            nodes: r.get(9)?,
            notes: r.get(10)?,
            tg_id: r.get(11)?,
            created_at: r.get(12)?,
            last_seen: r.get(13)?,
            online: r.get(14)?,
            warned: r.get(15)?,
            tier_raw: r.get::<_, Option<String>>(16)?.unwrap_or_default(),
            cred: r.get::<_, Option<i64>>(17)?.unwrap_or(0),
            strict: r.get::<_, Option<i64>>(18)?.unwrap_or(1) == 1,
        })
    }

    /// The account's tier: the stored one, or (a row from before tiers, or one written without it) the
    /// tier its protocols make
    pub fn tier(&self) -> crate::access::Tier {
        crate::access::Tier::parse(&self.tier_raw)
            .unwrap_or_else(|| tier_of_protocols(&self.protocols))
    }

    pub fn sub_code(&self) -> String {
        format!("kanki-{}-{}", self.id, self.code)
    }

    pub fn used_gb(&self) -> f64 {
        crate::util::gb(self.used_bytes)
    }

    pub fn expired(&self) -> bool {
        self.expires_at > 0 && self.expires_at <= now()
    }

    pub fn over_quota(&self) -> bool {
        self.limit_gb > 0.0 && self.used_gb() >= self.limit_gb
    }

    /// کاربر الان اجازه‌ی اتصال دارد؟
    pub fn active(&self) -> bool {
        self.enabled && !self.expired() && !self.over_quota()
    }

    pub fn status(&self) -> &'static str {
        if !self.enabled {
            "Disabled"
        } else if self.expired() {
            "Expired"
        } else if self.over_quota() {
            "Limited"
        } else {
            "Active"
        }
    }

    pub fn has_proto(&self, p: &str) -> bool {
        self.protocols.split(',').any(|x| x.trim() == p)
    }

    /// The account's service: its stored tier ('basic', 'pro', 'vip'); an account with no readable tier is read
    /// from its protocols (`tier_of_protocols`). 4.0: never from the protocols when a tier is stored (a VIP account
    /// and a PRO account from before 3.82 have the same four cores now that Kanki DNS is gone)
    pub fn service(&self) -> &'static str {
        self.tier().as_str()
    }

    /// 3.82: what the account is shown and sent. A strict account: V2Ray (basic) · AmneziaVPN backup + WireGuard
    /// files (pro) · the Kanki app's code (vip), never another tier's. An account from before keeps exactly what
    /// 3.81 showed it (the V2Ray link for every tier, the backup and files from PRO up, the code for VIP).
    pub fn shows_v2(&self) -> bool {
        if self.combo_trial() {
            return true;
        }
        if self.strict {
            self.tier() == crate::access::Tier::Basic
        } else {
            true
        }
    }

    pub fn shows_wg(&self) -> bool {
        if self.combo_trial() {
            return true;
        }
        if self.strict {
            self.tier() == crate::access::Tier::Pro
        } else {
            self.tier() != crate::access::Tier::Basic
        }
    }

    /// 3.82: the bot's free trial: one account with both services the bot sells, V2Ray and AmneziaWG / WireGuard,
    /// so the customer tries both and buys the one that suits them (the VIP trial is the Kanki app's own)
    pub fn combo_trial(&self) -> bool {
        self.notes == "trial"
            && self.tier() != crate::access::Tier::Vip
            && (self.has_proto("xray") || self.has_proto("hy2"))
            && (self.has_proto("wg") || self.has_proto("awg"))
    }

    pub fn shows_code(&self) -> bool {
        self.tier() == crate::access::Tier::Vip
    }

    /// May this account get `proto`? A strict account only its strict tier's protocols, an older one its tier's
    pub fn fits(&self, proto: &str) -> bool {
        if self.combo_trial() {
            return crate::access::Tier::Basic
                .strict_protocols()
                .contains(&proto)
                || crate::access::Tier::Pro.strict_protocols().contains(&proto);
        }
        if self.strict {
            self.tier().strict_protocols().contains(&proto)
        } else {
            self.tier().allows(proto)
        }
    }

    pub fn explicit_nodes(&self) -> bool {
        !self.nodes.trim().is_empty()
    }

    /// Is server `n` one of this user's, for a core that runs beside its VPN part (Xray): their own list names it, or
    /// they have none and it takes their tier. (`accept_all` is about new peers of the VPN part, not about Xray)
    pub fn takes_server(&self, n: &Node) -> bool {
        if self.explicit_nodes() {
            self.nodes.split(',').any(|x| x.trim() == n.id)
        } else if self.combo_trial() {
            n.takes(crate::access::Tier::Basic) || n.takes(crate::access::Tier::Pro)
        } else {
            n.takes(self.tier())
        }
    }

    /// Users without an explicit node list land on every node that accepts them and is tagged for their tier
    /// (3.78 `allowed_tiers`); an explicit list (the admin's own choice for this account) wins over the tags
    pub fn on(&self, n: &Node) -> bool {
        if self.explicit_nodes() {
            self.nodes.split(',').any(|x| x.trim() == n.id)
        } else if self.combo_trial() {
            // the two-service trial lands on the servers of both tiers it tries
            n.accept_all
                && (n.takes(crate::access::Tier::Basic) || n.takes(crate::access::Tier::Pro))
        } else {
            n.accept_all && n.takes(self.tier())
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Node {
    pub id: String,
    pub name: String,
    pub address: String,
    pub endpoint: String,
    pub token: String,
    pub enabled: bool,
    pub online: bool,
    pub last_sync: i64,
    pub info: String,
    pub note: String,
    pub insecure: bool,
    pub drain: bool,
    pub maint: bool,
    pub accept_all: bool,
    pub endpoint_mode: String,
    pub sync_state: String,
    /// 'gaming' | 'antifilter' | 'hybrid' (see `crate::access::Role`)
    #[serde(rename = "role")]
    pub role_raw: String,
    /// 3.78: the tiers whose accounts this server takes (`basic,pro,vip`; see `crate::access::parse_tiers`)
    pub allowed_tiers: String,
}

impl Node {
    fn from_row(r: &Row) -> rusqlite::Result<Node> {
        Ok(Node {
            id: r.get(0)?,
            name: r.get(1)?,
            address: r.get(2)?,
            endpoint: r.get(3)?,
            token: crate::secrets::opened(
                crate::secrets::NODE_TOKEN,
                &r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            ),
            enabled: r.get::<_, i64>(5)? == 1,
            online: r.get::<_, i64>(6)? == 1,
            last_sync: r.get(7)?,
            info: r.get(8)?,
            note: r.get(9)?,
            insecure: r.get::<_, i64>(10)? == 1,
            drain: r.get::<_, i64>(11)? == 1,
            maint: r.get::<_, i64>(12)? == 1,
            accept_all: r.get::<_, i64>(13)? == 1,
            endpoint_mode: r.get(14)?,
            sync_state: r.get(15)?,
            role_raw: r.get::<_, Option<String>>(16)?.unwrap_or_default(),
            allowed_tiers: r.get::<_, Option<String>>(17)?.unwrap_or_default(),
        })
    }

    /// The tiers this server takes (empty = all three)
    pub fn tiers(&self) -> Vec<crate::access::Tier> {
        crate::access::parse_tiers(&self.allowed_tiers)
    }

    /// Does this server take accounts of tier `t`?
    pub fn takes(&self, t: crate::access::Tier) -> bool {
        self.tiers().contains(&t)
    }

    pub fn role(&self) -> crate::access::Role {
        crate::access::Role::of(&self.role_raw)
    }

    /// Node takes new users and shows on the subscription page (not in maintenance). A node in maintenance is
    /// still synced, so users already on it keep working ("Under maintenance: new users are not sent here").
    pub fn usable(&self) -> bool {
        self.enabled && !self.maint
    }
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub user_id: i64,
    pub node_id: String,
    pub proto: String,
    pub privkey: String,
    pub pubkey: String,
    pub psk: String,
    pub ip: String,
    pub rx: i64,
    pub tx: i64,
}

/// Digits of a new subscription code (3.69: 39 = more than 128 bits; accounts from before keep theirs)
/// 3.77: how long a kept value (`Db::memo`: plans, price list, brand, rates) lives at most; any write to the
/// database (an admin's save) drops it at once
pub const MEMO_TTL: std::time::Duration = std::time::Duration::from_secs(30);

pub const CODE_DIGITS: usize = 39;

/// The protocol list with `p` added or removed; None when it is already that way.
pub(crate) fn toggle_proto(list: &str, p: &str, add: bool) -> Option<String> {
    let mut v: Vec<&str> = list
        .split(',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .collect();
    if v.contains(&p) == add {
        return None;
    }
    if add {
        v.push(p);
    } else {
        v.retain(|x| *x != p);
    }
    Some(v.join(","))
}

const USER_COLS: &str = "id,username,code,limit_gb,used_bytes,expires_at,max_conn,enabled,protocols,nodes,notes,tg_id,created_at,last_seen,online,warned,tier,cred,strict";
const NODE_COLS: &str = "id,name,address,endpoint,token,enabled,online,last_sync,info,note,insecure,drain,maint,accept_all,endpoint_mode,sync_state,role,allowed_tiers";

/// The tier an account's protocol list makes: what the plans' services gave (`User::service`)
/// The lowest tier whose cores cover `protocols` (3.78): vip with a protocol outside PRO (or no protocol at all, as
/// before), pro with WireGuard or AmneziaWG, else basic (only Xray / Hysteria2). Used where an account has no stored
/// tier (made before tiers, or from a typed protocol list) and as the floor of a stored one.
pub fn tier_of_protocols(protocols: &str) -> crate::access::Tier {
    use crate::access::Tier;
    let ps: Vec<&str> = protocols
        .split(',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .collect();
    if ps.is_empty() || ps.iter().any(|p| !crate::access::PRO_PROTOS.contains(p)) {
        Tier::Vip
    } else if ps.iter().any(|p| matches!(*p, "wg" | "awg")) {
        Tier::Pro
    } else {
        Tier::Basic
    }
}

/// Adds a column when the table does not have it yet (a real error, unlike «already there», is returned)
/// 3.68: every API token ends (tokens made before get 90 days from now), and each audit row carries the hash of
/// the row before it (tamper evidence)
fn migrate_hardening(c: &Connection) -> rusqlite::Result<()> {
    add_column(c, "api_tokens", "expires", "INTEGER NOT NULL DEFAULT 0")?;
    c.execute(
        "UPDATE api_tokens SET expires=?1 WHERE expires=0",
        [crate::util::now() + 90 * 86400],
    )?;
    add_column(c, "audit", "chain", "TEXT NOT NULL DEFAULT ''")?;
    add_column(c, "audit", "detail", "TEXT NOT NULL DEFAULT ''")?;
    // 3.69: accounts made from now on get keyed credentials; every row there is now keeps the old ones (0)
    add_column(c, "users", "cred", "INTEGER NOT NULL DEFAULT 0")?;
    Ok(())
}

/// 3.70: one permanent row per payment id (TON tx hash, Stars charge, gateway id) so a payment can never pay twice;
/// the mini app's replay nonces, gift nonces and one-time download tickets live in SQLite (not in memory); the
/// `combo` tier is called `vip`; an account whose stored tier does not cover a protocol it has gets `vip`
/// (nobody loses a core they have). Antifilter servers that run AmneziaWG today keep it (`antifilter_awg_keep`).
fn migrate_phase3(c: &Connection) -> rusqlite::Result<()> {
    // when an admin decided an order (approved / rejected): rejected receipts limit new ones
    add_column(c, "orders", "decided", "INTEGER NOT NULL DEFAULT 0")?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS pay_tx(id TEXT PRIMARY KEY, method TEXT NOT NULL, oid INTEGER NOT NULL, at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS tg_nonces(nonce TEXT PRIMARY KEY, tg_id INTEGER NOT NULL, at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS gift_nonces(nonce TEXT PRIMARY KEY, at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS tg_tickets(token TEXT PRIMARY KEY, tg_id INTEGER NOT NULL, uid INTEGER NOT NULL, p TEXT NOT NULL, exp INTEGER NOT NULL);",
    )?;
    let tx = c.unchecked_transaction()?;
    // payments already used by a paid order (its id is the last word of its ref)
    let paid: Vec<(i64, String, String, i64)> = {
        let mut st = tx.prepare("SELECT id, method, COALESCE(ref,''), COALESCE(created,0) FROM orders WHERE method IN ('ton','stars') AND status IN ('paid','done','pending','approved','error')")?;
        let v = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        v
    };
    for (oid, method, rf, at) in paid {
        let w: Vec<&str> = rf.split_whitespace().collect();
        if w.len() >= 3 {
            tx.execute(
                "INSERT OR IGNORE INTO pay_tx(id, method, oid, at) VALUES(?1, ?2, ?3, ?4)",
                params![w[w.len() - 1], method, oid, at],
            )?;
        }
    }
    tx.execute("UPDATE users SET tier='vip' WHERE tier='combo'", [])?;
    let rows: Vec<(i64, String, String)> = {
        let mut st =
            tx.prepare("SELECT id, COALESCE(protocols,''), COALESCE(tier,'') FROM users")?;
        let v = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        v
    };
    for (id, protos, tier) in rows {
        // 3.78: the stored tier (its name before 3.78 still reads) never below the lowest tier that covers the
        // account's protocols: nobody loses a core they have
        let t = crate::access::Tier::parse(&tier).unwrap_or_else(|| tier_of_protocols(&protos));
        // a stored tier is kept when the list holds nothing but retired cores (they name no core to keep);
        // an account with no stored tier still gets the one its old cores made (nobody loses a tier)
        let live: Vec<&str> = protos
            .split(',')
            .map(|x| x.trim())
            .filter(|x| !x.is_empty() && !RETIRED_CORES.contains(x))
            .collect();
        let next = if live.is_empty() {
            t
        } else {
            t.max(tier_of_protocols(&live.join(",")))
        };
        if next.as_str() != tier {
            tx.execute(
                "UPDATE users SET tier=?1 WHERE id=?2",
                params![next.as_str(), id],
            )?;
        }
    }
    // 3.71: the pages refresh every 15 s by default; a panel still on the old defaults (5 or 10 s) moves to 15 once
    if tx
        .query_row(
            "SELECT 1 FROM settings WHERE k='mig_371_refresh'",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_none()
    {
        tx.execute(
            "UPDATE settings SET v='15' WHERE k='refresh' AND v IN ('5','10')",
            [],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO settings(k,v) VALUES('mig_371_refresh','1')",
            [],
        )?;
    }
    let done: bool = tx
        .query_row(
            "SELECT 1 FROM settings WHERE k='mig_370_awg_keep'",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !done {
        let off: std::collections::HashMap<String, Vec<String>> = tx
            .query_row("SELECT v FROM settings WHERE k='core_off'", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();
        let ids: Vec<String> = {
            let mut st = tx.prepare("SELECT id FROM nodes WHERE role='antifilter'")?;
            let v = st
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            v
        };
        let keep: Vec<String> = ids
            .into_iter()
            .filter(|id| !off.get(id).is_some_and(|l| l.iter().any(|c| c == "awg")))
            .collect();
        let v = serde_json::to_string(&keep)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        tx.execute(
            "INSERT OR REPLACE INTO settings(k,v) VALUES('antifilter_awg_keep', ?1)",
            [v],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO settings(k,v) VALUES('mig_370_awg_keep','1')",
            [],
        )?;
    }
    tx.commit()
}

pub(crate) fn add_column(
    c: &Connection,
    table: &str,
    col: &str,
    decl: &str,
) -> rusqlite::Result<()> {
    let mut st = c.prepare(&format!("PRAGMA table_info({})", table))?;
    let have = st
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    if !have.iter().any(|n| n == col) {
        c.execute(
            &format!("ALTER TABLE {} ADD COLUMN {} {}", table, col, decl),
            [],
        )?;
    }
    Ok(())
}

/// 3.64 schema: the tier of each account and the role of each server, both with a default that keeps
/// what runs today (servers: hybrid; accounts: the tier their protocols already make, set once)
fn migrate_access(c: &Connection) -> rusqlite::Result<()> {
    add_column(c, "nodes", "role", "TEXT NOT NULL DEFAULT 'hybrid'")?;
    add_column(c, "users", "tier", "TEXT NOT NULL DEFAULT ''")?;
    c.execute("UPDATE nodes SET role='hybrid' WHERE role IS NULL OR role NOT IN ('gaming','antifilter','hybrid','panel','iran')", [])?;
    // once: a tier set later (by an admin, a sale, an upgrade) is never recomputed from the protocols again
    if c.query_row(
        "SELECT 1 FROM settings WHERE k='mig_364_access'",
        [],
        |_| Ok(()),
    )
    .optional()?
    .is_some()
    {
        return Ok(());
    }
    let tx = c.unchecked_transaction()?;
    let rows: Vec<(i64, String)> = {
        let mut st = tx.prepare("SELECT id, protocols FROM users WHERE tier IS NULL OR tier NOT IN ('v2ray','gaming','game','combo','basic','pro','vip')")?;
        let v = st
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        v
    };
    for (id, protos) in rows {
        tx.execute(
            "UPDATE users SET tier=?1 WHERE id=?2",
            params![tier_of_protocols(&protos).as_str(), id],
        )?;
    }
    // 3.65: the emergency chat is gone; its settings (the message signing key, the admin password hash,
    // its certificate and key) are not kept
    tx.execute(
        r"DELETE FROM settings WHERE k LIKE 'emer\_%' ESCAPE '\'",
        [],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO settings(k,v) VALUES('mig_364_access','1')",
        [],
    )?;
    tx.commit()
}

/// The columns added over time (before 3.64) and the cleanups of their old values, each once or idempotent
fn migrate_columns(c: &Connection) -> rusqlite::Result<()> {
    for (table, col, decl) in [
        ("nodes", "note", "TEXT DEFAULT ''"),
        ("nodes", "insecure", "INTEGER DEFAULT 0"),
        ("nodes", "drain", "INTEGER DEFAULT 0"),
        ("nodes", "maint", "INTEGER DEFAULT 0"),
        ("nodes", "accept_all", "INTEGER DEFAULT 1"),
        ("nodes", "endpoint_mode", "TEXT DEFAULT 'custom'"),
        ("nodes", "sync_state", "TEXT DEFAULT ''"),
        // v2.5: plans carry how many countries (servers) they give; discount codes can expire
        ("plans", "countries", "INTEGER DEFAULT 0"),
        ("plans", "category", "TEXT DEFAULT ''"),
        // 3.23: the colour of a plan's button in the bot (success / primary / danger, '' = the one of every plan)
        ("plans", "style", "TEXT DEFAULT ''"),
        // 3.26: what a plan sells ('vip', or 'v2ray': only the subscription link). Plans made before stay 'vip'.
        ("plans", "service", "TEXT DEFAULT 'vip'"),
        // 3.28: a plan's label in the shop («🔥 پیشنهاد ویژه») and a higher price shown struck through
        ("plans", "badge", "TEXT DEFAULT ''"),
        ("plans", "old_toman", "INTEGER DEFAULT 0"),
        ("discounts", "expires", "INTEGER DEFAULT 0"),
        // v2.9.4: the config name a customer chose, and the Telegram @username / last name (to suggest one)
        ("bot_users", "cfg_name", "TEXT DEFAULT ''"),
        ("bot_users", "uname", "TEXT DEFAULT ''"),
        ("bot_users", "lname", "TEXT DEFAULT ''"),
        // 3.47: referrals pay on every purchase of a friend; a reward for someone without an account waits in the
        // bank; what they earned; a first-purchase offer (an invited friend, a finished trial)
        ("bot_users", "ref_bank_gb", "REAL DEFAULT 0"),
        ("bot_users", "ref_bank_days", "INTEGER DEFAULT 0"),
        ("bot_users", "ref_earned_gb", "REAL DEFAULT 0"),
        ("bot_users", "offer_pct", "INTEGER DEFAULT 0"),
        ("bot_users", "offer_until", "INTEGER DEFAULT 0"),
    ] {
        add_column(c, table, col, decl)?;
    }
    c.execute_batch(
        "UPDATE nodes SET note='' WHERE note IS NULL;
         UPDATE nodes SET endpoint_mode='custom' WHERE endpoint_mode IS NULL;
         UPDATE nodes SET sync_state='' WHERE sync_state IS NULL;
         UPDATE nodes SET insecure=0 WHERE insecure IS NULL;
         UPDATE nodes SET drain=0 WHERE drain IS NULL;
         UPDATE nodes SET maint=0 WHERE maint IS NULL;
         UPDATE nodes SET accept_all=1 WHERE accept_all IS NULL;
         UPDATE settings SET v='Kanki Panel' WHERE k='panel_name' AND v IN ('KANKI VPN','KANKI-VPN','Kanki VPN');
         UPDATE settings SET v=trim(replace(','||v||',', ',ovpn,', ','), ',') WHERE k='default_protocols' AND ','||v||',' LIKE '%,ovpn,%';
         UPDATE users SET protocols=trim(replace(','||protocols||',', ',ovpn,', ','), ',') WHERE ','||protocols||',' LIKE '%,ovpn,%';
         DELETE FROM settings WHERE k IN ('kgame_cfg','khq_cfg','kftcp_cfg','kc_door','kc_secret');",
    )?;
    // 3.19: MIX+ (and the Game-FEC / HQ-QUIC / FakeTCP names it came from) is gone from the protocol lists
    for p in ["kgame", "khq", "kftcp"] {
        let pat = format!(",{},", p);
        c.execute("UPDATE settings SET v=trim(replace(','||v||',', ?1, ','), ',') WHERE k='default_protocols' AND instr(','||v||',', ?1) > 0", [&pat])?;
        c.execute("UPDATE users SET protocols=trim(replace(','||protocols||',', ?1, ','), ',') WHERE instr(','||protocols||',', ?1) > 0", [&pat])?;
    }
    // v2.9.4: a trial is a user whose note is "trial"; an old trial that was extended / renewed kept that note:
    // cleared once on those accounts (they are customers now and must never be removed)
    if c.query_row(
        "SELECT 1 FROM settings WHERE k='mig_trial_notes'",
        [],
        |_| Ok(()),
    )
    .optional()?
    .is_none()
    {
        let tx = c.unchecked_transaction()?;
        tx.execute(
            "UPDATE users SET notes='' WHERE notes='trial' AND UPPER(username) NOT LIKE '%-TEST'",
            [],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO settings(k,v) VALUES('mig_trial_notes','1')",
            [],
        )?;
        tx.commit()?;
    }
    Ok(())
}

/// The lookups made on every request (a subscription code, a Telegram user's accounts, their orders) and while
/// an order is decided: indexed, so they do not scan the tables
fn migrate_indexes(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE INDEX IF NOT EXISTS users_code ON users(code);
         CREATE INDEX IF NOT EXISTS users_tg ON users(tg_id);
         CREATE INDEX IF NOT EXISTS orders_tg_target_status ON orders(tg_id, target, status);
         CREATE INDEX IF NOT EXISTS orders_target_status ON orders(target, status);",
    )
}

/// 4.0: what went wrong and what was done (events.rs)
fn migrate_events(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, last INTEGER NOT NULL,
             n INTEGER NOT NULL DEFAULT 1, level INTEGER NOT NULL, sid TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL,
             key TEXT NOT NULL, args TEXT NOT NULL DEFAULT '{}', open INTEGER NOT NULL DEFAULT 0, closed INTEGER NOT NULL DEFAULT 0);
         CREATE INDEX IF NOT EXISTS events_key ON events(key, open);
         CREATE INDEX IF NOT EXISTS events_open ON events(open, last);",
    )
}

/// 3.77: the Kanki app's own tables. `app_trials`: one row per device (its keyed hash, UNIQUE) that ever took a free
/// trial, kept after the trial account is gone so a device never gets a second one. `app_orders`: TON orders made from
/// the app (unique memo, unique transaction hash). `app_intents`: a short single-use token an app hands to the bot for a
/// toman payment (3.84: `oid` the order its receipt made, `uid` the account it delivered). `orders.src`:
/// 'app' for an order that came from the app through the bot.
fn migrate_app(c: &Connection) -> rusqlite::Result<()> {
    migrate_app_tables(c)?;
    // 3.82.3: the app trial's first-purchase offer goes with a toman handover to the bot
    add_column(c, "app_intents", "pct", "INTEGER NOT NULL DEFAULT 0")?;
    // 3.84: the app reads its toman purchase's status itself (no «back to the app» link any more)
    add_column(c, "app_intents", "uid", "INTEGER NOT NULL DEFAULT 0")?;
    // 3.84.1: the keyed hash of the device that made the handover (only it reads the status)
    add_column(c, "app_intents", "dev", "TEXT NOT NULL DEFAULT ''")?;
    // 3.85: an app order is read only by the device that made it; the account's code is shown for a day after the
    // delivery (and never after the code was made again or the account deleted); the trial's first-purchase offer
    // is spent by the purchase that used it; a TON order holds its discount code's use until it is paid or dropped
    add_column(c, "app_orders", "dev", "TEXT NOT NULL DEFAULT ''")?;
    add_column(c, "app_orders", "offer_dev", "TEXT NOT NULL DEFAULT ''")?;
    add_column(
        c,
        "app_orders",
        "reveal_until",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column(c, "app_intents", "offer_dev", "TEXT NOT NULL DEFAULT ''")?;
    add_column(
        c,
        "app_intents",
        "reveal_until",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column(c, "app_trials", "offer_used", "INTEGER NOT NULL DEFAULT 0")?;
    // 3.85: when a hidden plan row (a custom purchase, an upgrade invoice) was made, and an upgrade invoice's quote:
    // until when its credit holds and what was left of the account when it was priced
    add_column(c, "plans", "made", "INTEGER NOT NULL DEFAULT 0")?;
    add_column(c, "plans", "quote_exp", "INTEGER NOT NULL DEFAULT 0")?;
    add_column(c, "plans", "quote_ratio", "REAL NOT NULL DEFAULT 0")?;
    c.execute_batch("DROP TABLE IF EXISTS app_returns;")
}

fn migrate_app_tables(c: &Connection) -> rusqlite::Result<()> {
    add_column(c, "orders", "src", "TEXT NOT NULL DEFAULT ''")?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS app_trials(device_hash TEXT NOT NULL UNIQUE, user_id INTEGER NOT NULL, created INTEGER NOT NULL,
             expires INTEGER NOT NULL, ip TEXT NOT NULL DEFAULT '');
         CREATE TABLE IF NOT EXISTS app_orders(id INTEGER PRIMARY KEY AUTOINCREMENT, public_id TEXT NOT NULL UNIQUE, plan_id INTEGER NOT NULL,
             target INTEGER NOT NULL DEFAULT 0, discount TEXT NOT NULL DEFAULT '', toman INTEGER NOT NULL, ton_nano TEXT NOT NULL,
             memo TEXT NOT NULL UNIQUE, wallet TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', tx_hash TEXT UNIQUE,
             created INTEGER NOT NULL, paid_at INTEGER NOT NULL DEFAULT 0, user_id INTEGER NOT NULL DEFAULT 0, ip TEXT NOT NULL DEFAULT '');
         CREATE TABLE IF NOT EXISTS app_intents(token TEXT PRIMARY KEY, plan_id INTEGER NOT NULL, target INTEGER NOT NULL DEFAULT 0,
             created INTEGER NOT NULL, exp INTEGER NOT NULL, used INTEGER NOT NULL DEFAULT 0, oid INTEGER NOT NULL DEFAULT 0);",
    )
}

/// 3.82: the strict tiers. `users.strict` is 1 for every account made from now on (the column's default) and 0 for
/// every account that exists when the column arrives (once): those keep what they have until their next renewal.
/// The stored plan names with a Latin tier word in the middle («BASIC · 30 گیگ · …», «دلخواه VIP · 25 گیگ …»,
/// whose bidi broke in Telegram) are renamed once to Persian-first titles («30 گیگ · 30 روزه · 1 کاربر»).
fn migrate_strict(c: &Connection) -> rusqlite::Result<()> {
    let mut st = c.prepare("PRAGMA table_info(users)")?;
    let have = st
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    drop(st);
    let tx = c.unchecked_transaction()?;
    if !have.iter().any(|n| n == "strict") {
        tx.execute(
            "ALTER TABLE users ADD COLUMN strict INTEGER NOT NULL DEFAULT 1",
            [],
        )?;
        tx.execute("UPDATE users SET strict=0", [])?;
    }
    let done: Option<String> = tx
        .query_row(
            "SELECT v FROM settings WHERE k='plan_names_v382'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if done.as_deref() != Some("1") {
        let rows: Vec<(i64, String)> = {
            let mut st = tx.prepare("SELECT id, COALESCE(name,'') FROM plans")?;
            let v = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
            v
        };
        for (id, name) in rows {
            if let Some(clean) = clean_plan_name(&name) {
                tx.execute("UPDATE plans SET name=?1 WHERE id=?2", params![clean, id])?;
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO settings(k,v) VALUES('plan_names_v382','1')",
            [],
        )?;
    }
    tx.commit()
}

/// A stored plan name with a Latin tier word before the volume, Persian first (None = already clean)
pub fn clean_plan_name(name: &str) -> Option<String> {
    const WORDS: &[&str] = &["BASIC", "PRO", "VIP", "V2Ray", "Basic", "Pro", "Vip"];
    let n = name.trim();
    for w in WORDS {
        if let Some(rest) = n
            .strip_prefix(&format!("{} · ", w))
            .filter(|r| r.contains(" گیگ"))
        {
            return Some(rest.to_string());
        }
        if let Some(rest) = n
            .strip_prefix(&format!("دلخواه {} · ", w))
            .filter(|r| r.contains(" گیگ"))
        {
            return Some(format!("دلخواه {}", rest));
        }
    }
    None
}

/// 3.78: the three nested tiers. Servers get their tier tags (`nodes.allowed_tiers`, every tier on every server that
/// exists, so nobody moves); plans sell `basic` / `pro` / `vip` (the old names `v2ray` / `game` renamed in place, the
/// orders keep their plans); the «new user» default tier follows. The accounts' tiers are renamed by `migrate_phase3`.
fn migrate_tiers(c: &Connection) -> rusqlite::Result<()> {
    add_column(
        c,
        "nodes",
        "allowed_tiers",
        "TEXT NOT NULL DEFAULT 'basic,pro,vip'",
    )?;
    let tx = c.unchecked_transaction()?;
    tx.execute("UPDATE nodes SET allowed_tiers='basic,pro,vip' WHERE allowed_tiers IS NULL OR TRIM(allowed_tiers)=''", [])?;
    tx.execute("UPDATE plans SET service='basic' WHERE service='v2ray'", [])?;
    tx.execute(
        "UPDATE plans SET service='pro' WHERE service IN ('game','gaming')",
        [],
    )?;
    tx.execute(
        "UPDATE settings SET v='basic' WHERE k='default_tier' AND v='v2ray'",
        [],
    )?;
    tx.execute(
        "UPDATE settings SET v='pro' WHERE k='default_tier' AND v IN ('gaming','game')",
        [],
    )?;
    tx.commit()
}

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
                usd REAL, conns INTEGER DEFAULT 1, active INTEGER DEFAULT 1);
            CREATE TABLE IF NOT EXISTS orders(id INTEGER PRIMARY KEY AUTOINCREMENT, tg_id INTEGER, plan_id INTEGER, kind TEXT, target INTEGER,
                method TEXT, amount TEXT, status TEXT, ref TEXT, discount TEXT DEFAULT '', created INTEGER);
            CREATE TABLE IF NOT EXISTS discounts(code TEXT PRIMARY KEY, percent INTEGER, uses_left INTEGER);
            CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY, hash TEXT UNIQUE, username TEXT, ip TEXT, ua TEXT,
                created INTEGER, last_seen INTEGER, expires INTEGER);
            CREATE TABLE IF NOT EXISTS api_tokens(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, hash TEXT UNIQUE, prefix TEXT,
                scopes TEXT, created INTEGER, last_used INTEGER DEFAULT 0);
            CREATE TABLE IF NOT EXISTS login_log(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, username TEXT, ip TEXT, method TEXT, ok INTEGER);
            CREATE TABLE IF NOT EXISTS audit(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, actor TEXT, method TEXT, path TEXT, status INTEGER, ip TEXT);
            CREATE TABLE IF NOT EXISTS claims(id TEXT PRIMARY KEY, tg_id INTEGER, user_id INTEGER DEFAULT 0, created INTEGER);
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
            "app trials, app orders, toman handover (3.77)",
            migrate_app(&c),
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
            "occasion campaigns and rules of discount codes (4.1)",
            crate::campaign::migrate(&c),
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

    /// Once (3.85): the retired cores go from every account and every protocol list — microtun and KPING (3.60) and
    /// the removed gaming core `kmix` — with all of their settings and secrets. An account left with no protocol gets
    /// its tier's own list, so nobody ends up with an empty account. Errors leave the flag unset: it runs again next start.
    fn retire_cores_once(&self) {
        if self.get("mig_400_cores") == "1" {
            return;
        }
        match self.retire_cores() {
            Ok(()) => self.set("mig_400_cores", "1"),
            Err(e) => eprintln!(
                "db: retiring old cores failed (retried on the next start): {}",
                e
            ),
        }
    }

    /// Once (4.0): the settings of what the panel no longer has go from the table: the nightly update, the removal of
    /// servers that stay offline, the shared secrets of the retired gaming cores, one-time flags nothing reads. An
    /// error leaves the flag unset: it runs again on the next start.
    fn retire_settings_once(&self) {
        if self.get("mig_400_settings") == "1" {
            return;
        }
        // one backup a day, sent by the report bot in the morning (monitor.rs): the panel's own Telegram backup and the
        // sales bot's go. A time chosen for the morning is kept, one in the night was only that bot's
        if self.get("tgb_on") == "1" {
            self.set("backup_on", "1");
        }
        let at = self.get("tgb_at");
        if crate::monitor::minutes_of(&at).is_some_and(|m| (5 * 60..12 * 60).contains(&m)) {
            self.set("backup_at", &at);
        }
        let r = self.exec(
            "DELETE FROM settings WHERE k IN ('tgb_on','tgb_token','tgb_chat','tgb_mode','tgb_hours','tgb_day','tgb_at','bot_backup_day','auto_update','auto_update_day','auto_update_last','autodel_on','autodel_hours','autodel_iran','offline_since','kp_obfs','kp_secret','mt_obfs','mt_secret','trial_days','trial_gb','kanki_plans_v2','plans_curated_v1','plans_curated_v2','mig_370_awg_keep','mig_371_refresh','mig_trial_notes','plan_names_v382') OR k LIKE 'tun\\_peer\\_ip:%' ESCAPE '\\'",
            &[],
        );
        match r {
            Ok(_) => self.set("mig_400_settings", "1"),
            Err(e) => eprintln!(
                "db: retiring old settings failed (retried on the next start): {}",
                e
            ),
        }
    }

    fn retire_cores(&self) -> Result<(), String> {
        let retired = |p: &str| RETIRED_CORES.contains(&p);
        let clean = |v: &str| -> (String, bool) {
            let had = v.split(',').any(|x| retired(x.trim()));
            let l: Vec<&str> = v
                .split(',')
                .map(|x| x.trim())
                .filter(|x| !x.is_empty() && !retired(x))
                .collect();
            (l.join(","), had)
        };
        for u in self.users() {
            let (mut now, had) = clean(&u.protocols);
            if !had {
                continue;
            }
            if now.is_empty() {
                now = self.service_protocols(u.tier().as_str());
            }
            self.exec("UPDATE users SET protocols=?1 WHERE id=?2", &[&now, &u.id])?;
        }
        let keys: Vec<String> = self.with(|c| -> Result<Vec<String>, String> {
            let mut st = c
                .prepare("SELECT k FROM settings WHERE k LIKE '%\\_protocols' ESCAPE '\\'")
                .map_err(|e| e.to_string())?;
            let v = st
                .query_map([], |r| r.get(0))
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<Vec<String>>>();
            v.map_err(|e| e.to_string())
        })?;
        for k in keys {
            let (now, had) = clean(&self.get(&k));
            if had {
                self.set(&k, &now);
            }
        }
        self.exec(
            "DELETE FROM settings WHERE k LIKE 'kping%' OR k LIKE 'mtun%' OR k LIKE 'microtun%' OR k LIKE 'kmix%' OR k LIKE 'dns\\_%' ESCAPE '\\' OR k IN ('mig_360_cores','mig_385_cores','allow_plain_http_kdns','vip_tunnels')",
            &[],
        )?;
        Ok(())
    }

    /// 3.58.1, once: the defaults of the three services (V2Ray with Hysteria2), and the V2Ray accounts that «give
    /// everyone» buttons turned into VIP (WireGuard … added to them) back to V2Ray: an account whose last
    /// delivered order was a V2Ray plan keeps only Xray and Hysteria2
    fn fix_services_once(&self) {
        if self.get("mig_3581_services") == "1" {
            return;
        }
        if self.get("v2ray_protocols").trim() == "xray" {
            self.set("v2ray_protocols", "xray,hy2");
        }
        let v2: String = self.service_protocols("basic");
        let users = self.users();
        let last_plan: Vec<(i64, String)> = self.with(|c| {
            let Ok(mut st) = c.prepare(
                "SELECT o.id, o.target, COALESCE(p.service,'vip') FROM orders o JOIN plans p ON p.id=o.plan_id WHERE o.status='done' ORDER BY o.id",
            ) else { return vec![] };
            st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)))
                .map(|it| it.flatten().collect::<Vec<_>>()).unwrap_or_default()
                .into_iter()
                .filter_map(|(oid, target, svc)| {
                    // a renewal names its account; a new account carries «order #<id>» in its note
                    let uid = if target > 0 { target } else { users.iter().find(|u| u.notes == format!("order #{}", oid))?.id };
                    Some((uid, svc))
                })
                .collect()
        });
        let mut last: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
        for (uid, svc) in last_plan {
            last.insert(uid, svc);
        }
        for u in &users {
            if !matches!(last.get(&u.id).map(|s| s.as_str()), Some("v2ray" | "basic"))
                || u.service() == "basic"
            {
                continue;
            }
            let list: Vec<String> = v2
                .split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
            if let Err(e) = self.exec(
                "UPDATE users SET protocols=?1 WHERE id=?2",
                &[&list.join(","), &u.id],
            ) {
                eprintln!(
                    "db: services of user {} not fixed (retried on the next start): {}",
                    u.id, e
                );
                return;
            }
        }
        // a user's own server list without the servers that serve nobody (VPN off); none left = all servers
        let serving: Vec<String> = self
            .nodes()
            .into_iter()
            .filter(|n| n.enabled)
            .map(|n| n.id)
            .collect();
        for u in &users {
            if u.nodes.trim().is_empty() {
                continue;
            }
            let kept: Vec<&str> = u
                .nodes
                .split(',')
                .map(|x| x.trim())
                .filter(|x| serving.iter().any(|s| s == x))
                .collect();
            let now = kept.join(",");
            if now != u.nodes {
                if let Err(e) = self.exec("UPDATE users SET nodes=?1 WHERE id=?2", &[&now, &u.id]) {
                    eprintln!(
                        "db: servers of user {} not fixed (retried on the next start): {}",
                        u.id, e
                    );
                    return;
                }
            }
        }
        self.set("mig_3581_services", "1");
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

    // ---------------- تنظیمات
    /// The protocols an account of a plan's tier gets ('basic', 'pro' or 'vip'; the names before 3.78 read too). The
    /// tier decides, never the «New user» defaults: basic = Xray (+ Hysteria2, setting `v2ray_protocols`), pro = basic +
    /// the admin's WireGuard / AmneziaWG choice (`game_protocols`), vip = every core.
    pub fn service_protocols(&self, service: &str) -> String {
        let basic = {
            let v = self.get("v2ray_protocols");
            let ok: Vec<&str> = v
                .split(',')
                .map(|x| x.trim())
                .filter(|x| matches!(*x, "xray" | "hy2"))
                .collect();
            if ok.contains(&"xray") {
                ok.join(",")
            } else {
                "xray".into()
            }
        };
        match crate::access::Tier::of_service(service) {
            crate::access::Tier::Basic => basic,
            crate::access::Tier::Pro => {
                let v = self.get("game_protocols");
                let mut ok: Vec<&str> = v
                    .split(',')
                    .map(|x| x.trim())
                    .filter(|x| matches!(*x, "wg" | "awg"))
                    .collect();
                if ok.is_empty() {
                    ok = vec!["awg", "wg"];
                }
                // 3.82: no V2Ray in PRO
                ok.join(",")
            }
            crate::access::Tier::Vip => crate::access::VIP_PROTOS.join(","),
        }
    }

    /// The value stored under `k` exactly as it is in the database (still sealed), None when there is none
    pub fn stored(&self, k: &str) -> Result<Option<String>, String> {
        self.with(|c| {
            c.query_row("SELECT v FROM settings WHERE k=?1", params![k], |r| {
                r.get::<_, String>(0)
            })
            .optional()
        })
        .map_err(|e| e.to_string())
    }

    pub fn get(&self, k: &str) -> String {
        self.with(|c| {
            c.query_row("SELECT v FROM settings WHERE k=?1", params![k], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .ok()
            .flatten()
            .map(|v| {
                if crate::secrets::sealed_setting(k) {
                    crate::secrets::opened(k, &v)
                } else {
                    v
                }
            })
            .unwrap_or_else(|| default_setting(k).to_string())
        })
    }

    /// See `vacuum_into`
    pub fn copy_to(&self, path: &str) -> Result<(), String> {
        self.with(|c| vacuum_into(c, path))
    }

    /// Removes a setting (gone from the table, not left empty)
    pub fn del(&self, k: &str) {
        if let Err(e) = self.exec("DELETE FROM settings WHERE k=?1", &[&k]) {
            eprintln!("db: setting {} not removed: {}", k, e);
        }
    }

    /// The names of the settings that start with `prefix`
    pub fn keys_with(&self, prefix: &str) -> Vec<String> {
        let r = self.with(|c| -> rusqlite::Result<Vec<String>> {
            let mut st = c.prepare("SELECT k FROM settings WHERE substr(k,1,length(?1))=?1")?;
            let v = st.query_map([prefix], |r| r.get(0))?.collect();
            v
        });
        r.unwrap_or_else(|e| {
            eprintln!("db: settings {}*: {}", prefix, e);
            vec![]
        })
    }

    pub fn set(&self, k: &str, v: &str) {
        // 3.68: secrets are stored sealed (secrets.rs); everything else as it is
        let stored = if crate::secrets::sealed_setting(k) {
            crate::secrets::seal(k, v)
        } else {
            v.to_string()
        };
        let r = self.with(|c| {
            c.execute(
                "INSERT INTO settings(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
                params![k, stored],
            )
        });
        if let Err(e) = r {
            eprintln!("db: setting {} not saved: {}", k, e);
        }
    }

    /// 3.68: seals the secrets written before (plain settings, peer keys, 3.85: servers' tokens), in one
    /// transaction. Idempotent: only a value already sealed with this key is skipped.
    pub fn migrate_secrets(&self) {
        use crate::secrets::{is_sealed, peer_label, seal, NODE_TOKEN};
        let r: rusqlite::Result<(usize, usize)> = self.with(|c| {
            let tx = c.unchecked_transaction()?;
            let mut n = 0;
            for k in crate::secrets::SEALED_SETTINGS {
                let v: Option<String> = tx
                    .query_row("SELECT v FROM settings WHERE k=?1", params![k], |r| {
                        r.get(0)
                    })
                    .optional()?;
                if let Some(v) = v.filter(|v| !v.is_empty() && !is_sealed(k, v)) {
                    tx.execute(
                        "UPDATE settings SET v=?1 WHERE k=?2",
                        params![seal(k, &v), k],
                    )?;
                    n += 1;
                }
            }
            let rows: Vec<(i64, String, String)> = {
                let mut st =
                    tx.prepare("SELECT rowid, COALESCE(privkey,''), COALESCE(psk,'') FROM peers")?;
                let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                it.collect::<rusqlite::Result<_>>()?
            };
            let (lp, ls) = (peer_label("privkey"), peer_label("psk"));
            let mut p = 0;
            for (id, pk, psk) in &rows {
                // each column on its own: one already sealed is never sealed twice
                let (spk, spsk) = (is_sealed(&lp, pk), is_sealed(&ls, psk));
                if spk && spsk {
                    continue;
                }
                let pk = if spk || pk.is_empty() {
                    pk.clone()
                } else {
                    seal(&lp, pk)
                };
                let psk = if spsk || psk.is_empty() {
                    psk.clone()
                } else {
                    seal(&ls, psk)
                };
                tx.execute(
                    "UPDATE peers SET privkey=?1, psk=?2 WHERE rowid=?3",
                    params![pk, psk, id],
                )?;
                p += 1;
            }
            let nodes: Vec<(String, String)> = {
                let mut st = tx.prepare(
                    "SELECT id, COALESCE(token,'') FROM nodes WHERE COALESCE(token,'')<>''",
                )?;
                let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                it.collect::<rusqlite::Result<_>>()?
            };
            for (id, tok) in nodes.iter().filter(|(_, t)| !is_sealed(NODE_TOKEN, t)) {
                tx.execute(
                    "UPDATE nodes SET token=?1 WHERE id=?2",
                    params![seal(NODE_TOKEN, tok), id],
                )?;
                n += 1;
            }
            tx.commit()?;
            Ok((n, p))
        });
        match r {
            Ok((0, 0)) => {}
            Ok((s, p)) => eprintln!(
                "secrets: {} settings and server tokens and {} peer keys sealed at rest",
                s, p
            ),
            Err(e) => eprintln!(
                "secrets: sealing the stored secrets failed (nothing changed): {}",
                e
            ),
        }
    }

    pub fn on(&self, k: &str) -> bool {
        self.get(k) == "1"
    }

    // ---------------- کاربران
    pub fn users(&self) -> Vec<User> {
        self.users_where("1", &[])
    }

    /// The accounts matching `cond` (a fixed SQL condition with `?` parameters), newest first; an error is logged
    /// and reads as none
    fn users_where(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Vec<User> {
        let r = self.with(|c| -> rusqlite::Result<Vec<User>> {
            let mut s = c.prepare(&format!(
                "SELECT {} FROM users WHERE {} ORDER BY id DESC",
                USER_COLS, cond
            ))?;
            let v = s.query_map(p, User::from_row)?.collect();
            v
        });
        r.unwrap_or_else(|e| {
            eprintln!("db: reading users: {}", e);
            vec![]
        })
    }

    pub fn user(&self, id: i64) -> Option<User> {
        self.with(|c| txn::user(c, id))
    }

    /// «Give everyone» / «take from everyone» protocol `proto`: each account whose tier has it gets it (or loses
    /// it), read and written in one transaction, so a change to an account's list made meanwhile is never written
    /// over with what it was before. The number of accounts changed.
    pub fn proto_all(&self, proto: &str, add: bool) -> Result<usize, String> {
        self.immediate(|c| {
            let users: Vec<User> = {
                let mut s = c
                    .prepare(&format!("SELECT {} FROM users", USER_COLS))
                    .map_err(|e| e.to_string())?;
                let v = s
                    .query_map([], User::from_row)
                    .map_err(|e| e.to_string())?
                    .collect::<rusqlite::Result<Vec<User>>>();
                v.map_err(|e| e.to_string())?
            };
            let mut changed = 0;
            for u in users {
                if add && !u.fits(proto) {
                    continue;
                }
                let Some(list) = toggle_proto(&u.protocols, proto, add) else {
                    continue;
                };
                c.execute(
                    "UPDATE users SET protocols=?1 WHERE id=?2",
                    params![list, u.id],
                )
                .map_err(|e| e.to_string())?;
                changed += 1;
            }
            Ok(changed)
        })
    }

    pub fn user_by_code(&self, id: i64, code: &str) -> Option<User> {
        // constant time (3.68): how much of a guessed code is right cannot be timed
        self.user(id).filter(|u| crate::util::ct_eq(&u.code, code))
    }

    /// The account whose code part is `code` (an app sent only the digits, without `kanki-<id>-`): None when
    /// it is not 10 to 39 digits, or when no account or more than one account has it.
    pub fn user_by_bare_code(&self, code: &str) -> Option<User> {
        if !(10..=CODE_DIGITS).contains(&code.len()) || !code.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let ids: Vec<i64> = self.with(|c| {
            let mut out = vec![];
            if let Ok(mut st) = c.prepare("SELECT id FROM users WHERE code=?1 LIMIT 2") {
                if let Ok(it) = st.query_map(params![code], |r| r.get::<_, i64>(0)) {
                    out.extend(it.flatten());
                }
            }
            out
        });
        let [id] = ids.as_slice() else { return None };
        self.user(*id).filter(|u| crate::util::ct_eq(&u.code, code))
    }

    pub fn users_of_tg(&self, tg: i64) -> Vec<User> {
        self.users_where("tg_id=?1", &[&tg])
    }

    /// Lowest free user number: id n is unused, no user is called USERn / USERn-TEST, and it is not resting.
    /// Deleted users free their number, so a new user takes it again (4.3: ten minutes later).
    pub fn next_slot(&self) -> i64 {
        self.with(txn::next_slot)
    }

    /// Is this name used by another user (any upper / lower case)?
    pub fn name_taken(&self, name: &str, except: i64) -> bool {
        self.with(|c| txn::name_taken(c, name, except))
    }

    /// `base` when it is free, else base2, base3, … (kept within 12 characters)
    pub fn free_name(&self, base: &str) -> String {
        self.with(|c| txn::free_name(c, base))
    }

    /// Free trials whose time or data is over: they are deleted so their number is given to the next new user.
    /// A trial whose owner has an order that is not settled yet (a receipt waiting for approval, a payment
    /// being checked) is kept: the order may renew exactly this account.
    /// The same for the app: an old TON order still waiting for its payment, or an app renewal handover not settled, that renews it.
    pub fn finished_trials(&self) -> Vec<User> {
        self.users().into_iter().filter(|u| u.notes == "trial" && (u.expired() || u.over_quota())).filter(|u| {
            let open: i64 = self.with(|c| c.query_row(
                "SELECT (SELECT COUNT(*) FROM orders WHERE status IN ('pending','waiting','error') AND (target=?1 OR (?2<>0 AND tg_id=?2)))
                      + (SELECT COUNT(*) FROM app_orders WHERE status='pending' AND target=?1)
                      + (SELECT COUNT(*) FROM app_intents i WHERE i.target=?1 AND (i.oid=0 AND i.exp>?3
                            OR EXISTS(SELECT 1 FROM orders o WHERE o.id=i.oid AND o.status IN ('pending','waiting','error'))))",
                params![u.id, u.tg_id, now()], |r| r.get(0)).unwrap_or(1));
            open == 0
        }).collect()
    }

    /// Creates a user. An empty username (or "auto") gives USER<n>; "auto-test" gives USER<n>-TEST
    /// (a free trial); "pick:<name>" gives that name, or name2, name3… when it is taken.
    /// The user's id is the lowest free number, so the numbers of deleted users are used again (ten minutes later).
    #[allow(clippy::too_many_arguments)]
    pub fn create_user(
        &self,
        username: &str,
        limit_gb: f64,
        days: i64,
        max_conn: i64,
        protocols: &str,
        nodes: &str,
        notes: &str,
        tg_id: i64,
    ) -> Result<User, String> {
        let _g = SLOT.lock().unwrap_or_else(|e| e.into_inner());
        self.with(|c| {
            txn::create_user(
                c, username, limit_gb, days, max_conn, protocols, nodes, notes, tg_id,
            )
        })
    }

    /// Accounts made in ONE transaction while no other account takes a number: `f` makes them (`txn::create_user`
    /// and whatever else each needs); an error in any of them makes none.
    pub fn create_users<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let _g = SLOT.lock().unwrap_or_else(|e| e.into_inner());
        self.immediate(f)
    }

    /// A trial that is bought / renewed / extended becomes a normal account (never deleted as a finished trial);
    /// an old style name USER<n>-TEST becomes USER<n>.
    pub fn promote_trial(&self, id: i64) {
        if let Err(e) = self.with(|c| txn::promote_trial(c, id)) {
            eprintln!("promote trial {}: {}", id, e);
        }
    }

    pub fn exec(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<usize, String> {
        self.with(|c| c.execute(sql, p).map_err(|e| e.to_string()))
    }

    /// تمدید: روز به انقضا (یا از الان اگر گذشته) و حجم به سقف اضافه می‌شود
    pub fn extend(&self, id: i64, days: i64, add_gb: f64) -> Result<(), String> {
        // read and written in one transaction: two extensions at once both count
        self.immediate(|c| txn::extend(c, id, days, add_gb))
    }

    /// Renewal with a plan: like `extend`, but 0 means what it means in a plan (and in create_user):
    /// days 0 = no end date, GB 0 = unlimited volume. An unlimited account renewed with a limited plan
    /// gets the plan's GB on top of what it already used, so it is not cut off right after paying.
    pub fn renew_plan(&self, id: i64, days: i64, gb: f64) -> Result<(), String> {
        self.with(|c| txn::renew_plan(c, id, days, gb))
    }

    /// هدیه (جبران قطعی): روز به انقضا و حجم به سقف اضافه می‌شود، ولی زمان یا حجم نامحدود
    /// نامحدود می‌ماند (برخلاف extend که از نامحدود، محدود می‌سازد). true = چیزی عوض شد.
    pub fn gift(&self, id: i64, days: i64, add_gb: f64) -> Result<bool, String> {
        self.with(|c| txn::gift(c, id, days, add_gb))
    }

    pub fn count(&self, sql: &str) -> i64 {
        self.with(|c| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0))
    }

    /// Removes a user completely: account, keys / peers and rejected orders. Every other order stays but
    /// no longer points at the (now free) user number: a paid one keeps its amount for the sales total,
    /// and one still open (a receipt waiting for approval, a payment being checked, a failed delivery)
    /// gives the buyer a new account when it is approved.
    /// Every row goes in one transaction, or none: a failure half way can never leave peers or tickets of a number
    /// the next new user takes. SLOT is held, so no new account takes the number while it is being freed.
    pub fn delete_user(&self, id: i64) -> Result<(), String> {
        let _slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
        let _drain = DRAIN.lock().unwrap_or_else(|e| e.into_inner());
        self.immediate(|c| txn::delete_user(c, id))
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
        let r = self.with(|c| -> rusqlite::Result<Vec<Node>> {
            let mut s = c.prepare(&format!(
                "SELECT {} FROM nodes ORDER BY id='local' DESC, name",
                NODE_COLS
            ))?;
            let v = s.query_map([], Node::from_row)?.collect();
            v
        });
        r.unwrap_or_else(|e| {
            eprintln!("db: reading servers: {}", e);
            vec![]
        })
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
            .ok()
            .flatten()
        })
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

/// the new limit when `add` GB is added: on top of what was used when the account is unlimited or over its
/// limit, else on top of the limit
fn added_limit(u: &User, add: f64) -> f64 {
    if u.limit_gb <= 0.0 || u.over_quota() {
        u.used_gb() + add
    } else {
        u.limit_gb + add
    }
}

/// The account changes that must happen inside one transaction with other rows (an order, a discount, a claim):
/// each takes the open connection (see `Db::immediate`); `Db`'s own methods of the same names call these.
pub mod txn {
    use super::*;

    pub fn user(c: &Connection, id: i64) -> Option<User> {
        c.query_row(
            &format!("SELECT {} FROM users WHERE id=?1", USER_COLS),
            params![id],
            User::from_row,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn name_taken(c: &Connection, name: &str, except: i64) -> bool {
        c.query_row(
            "SELECT COUNT(*) FROM users WHERE UPPER(username)=UPPER(?1) AND id<>?2",
            params![name, except],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(1)
            > 0
    }

    /// How long the number of a deleted user rests. 4.3: it went to the next new user at once, who inherited what the
    /// running program knew of the old one by it: with their connections still open, a new one-device account had no
    /// place anywhere for a minute. (Traffic a server counted for the old one is kept apart by `fresh_numbers`.)
    const REST: i64 = 600;

    /// The numbers that rest, and since when
    fn resting(c: &Connection) -> std::collections::BTreeMap<i64, i64> {
        let v: Option<String> = c
            .query_row("SELECT v FROM settings WHERE k='freed_numbers'", [], |r| {
                r.get(0)
            })
            .optional()
            .unwrap_or_else(|e| {
                eprintln!("db: the numbers of deleted users: {}", e);
                None
            });
        let mut m: std::collections::BTreeMap<i64, i64> = v
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();
        let t = now();
        m.retain(|_, at| (0..REST).contains(&(t - *at)));
        m
    }

    /// See `Db::next_slot`
    pub fn next_slot(c: &Connection) -> i64 {
        let mut rows: Vec<(i64, String)> = vec![];
        if let Ok(mut st) = c.prepare("SELECT id, username FROM users") {
            if let Ok(it) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            {
                rows.extend(it.flatten());
            }
        }
        let ids: std::collections::HashSet<i64> = rows.iter().map(|x| x.0).collect();
        let names: std::collections::HashSet<String> =
            rows.iter().map(|x| x.1.to_uppercase()).collect();
        let rest = resting(c);
        let mut n = 1i64;
        while ids.contains(&n)
            || rest.contains_key(&n)
            || names.contains(&format!("USER{}", n))
            || names.contains(&format!("USER{}-TEST", n))
        {
            n += 1;
        }
        n
    }

    /// `base` when it is free, else base2, base3, … (kept within 12 characters)
    pub fn free_name(c: &Connection, base: &str) -> String {
        if !name_taken(c, base, 0) {
            return base.to_string();
        }
        for i in 2..10_000 {
            let suf = i.to_string();
            let cand = format!(
                "{}{}",
                base.chars().take(12 - suf.len()).collect::<String>(),
                suf
            );
            if !name_taken(c, &cand, 0) {
                return cand;
            }
        }
        format!(
            "{}{}",
            base.chars().take(6).collect::<String>(),
            crate::util::rand_digits(6)
        )
    }

    /// See `Db::create_user`. The tier is the one the protocols make (the caller sets another one when it sells one).
    #[allow(clippy::too_many_arguments)]
    pub fn create_user(
        c: &Connection,
        username: &str,
        limit_gb: f64,
        days: i64,
        max_conn: i64,
        protocols: &str,
        nodes: &str,
        notes: &str,
        tg_id: i64,
    ) -> Result<User, String> {
        // 3.69: 39 digits = more than 128 bits (19 gave 63)
        let code = crate::util::rand_digits(CODE_DIGITS);
        let (days, limit_gb, max_conn) = (clamp_days(days), clamp_gb(limit_gb), max_conn.max(0));
        let exp = if days > 0 { now() + days * 86400 } else { 0 };
        let n = next_slot(c);
        let name = match username.trim() {
            "" | "auto" => format!("USER{}", n),
            "auto-test" => format!("USER{}-TEST", n),
            x => match x.strip_prefix("pick:") {
                Some(base) => free_name(c, base),
                None => x.to_string(),
            },
        };
        // mahtab87 and MAHTAB87 would look like the same customer
        if name_taken(c, &name, 0) {
            return Err("this name is already used by another user".into());
        }
        c.execute(
            "INSERT INTO users(id,username,code,limit_gb,expires_at,max_conn,protocols,nodes,notes,tg_id,created_at,tier,cred) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![n, name, code, limit_gb, exp, max_conn, protocols, nodes, notes, tg_id, now(), tier_of_protocols(protocols).as_str(), crate::creds::KEYED],
        )
        .map_err(|e| if e.to_string().contains("UNIQUE") { "this username already exists".to_string() } else { e.to_string() })?;
        let id = c.last_insert_rowid();
        // what a server's Xray had counted by this number until now was somebody else's (`usage::count_report`)
        c.execute(
            "INSERT INTO settings(k,v) VALUES('fresh_numbers',json_object(?1,json_object('t',?2,'seen',json('[]'))))
             ON CONFLICT(k) DO UPDATE SET v=json_patch(CASE WHEN json_valid(v) THEN v ELSE '{}' END, excluded.v)",
            params![id.to_string(), now()],
        )
        .map_err(|e| e.to_string())?;
        user(c, id).ok_or_else(|| "not found".into())
    }

    /// See `Db::extend`
    pub fn extend(c: &Connection, id: i64, days: i64, add_gb: f64) -> Result<(), String> {
        let u = user(c, id).ok_or("user not found")?;
        let (days, add_gb) = (clamp_days(days), clamp_gb(add_gb));
        let base = if u.expires_at > now() {
            u.expires_at
        } else {
            now()
        };
        let exp = if days > 0 {
            base.saturating_add(days * 86400)
        } else {
            u.expires_at
        };
        let lim = if add_gb > 0.0 {
            added_limit(&u, add_gb)
        } else {
            u.limit_gb
        };
        c.execute(
            "UPDATE users SET expires_at=?1, limit_gb=?2, warned=0 WHERE id=?3",
            params![exp, lim, id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// A new link for the account: a new code (keyed credentials from now on), its WireGuard keys and its device
    /// list start again, and the app shows the old code to nobody any more
    pub fn regen(c: &Connection, id: i64) -> Result<(), String> {
        let n = c
            .execute(
                "UPDATE users SET code=?1, cred=?2 WHERE id=?3",
                params![
                    crate::util::rand_digits(CODE_DIGITS),
                    crate::creds::KEYED,
                    id
                ],
            )
            .map_err(|e| e.to_string())?;
        if n != 1 {
            return Err("user not found".into());
        }
        for sql in [
            "DELETE FROM peers WHERE user_id=?1",
            "DELETE FROM devices WHERE user_id=?1",
            "DELETE FROM tg_tickets WHERE uid=?1",
            "UPDATE app_intents SET reveal_until=0 WHERE uid=?1 OR target=?1",
            "UPDATE app_orders SET reveal_until=0 WHERE user_id=?1 OR target=?1",
        ] {
            c.execute(sql, [id])
                .map_err(|e| format!("{}: {}", sql, e))?;
        }
        Ok(())
    }

    /// See `Db::delete_user`
    pub fn delete_user(c: &Connection, id: i64) -> Result<(), String> {
        for sql in [
            "DELETE FROM users WHERE id=?1",
            "DELETE FROM peers WHERE user_id=?1",
            "DELETE FROM devices WHERE user_id=?1",
            "DELETE FROM orders WHERE target=?1 AND status NOT IN ('done','approved','pending','waiting','error')",
            "UPDATE orders SET target=0 WHERE target=?1",
            // its one-time file tickets and its account claims would hand the next holder of the number its files
            "DELETE FROM tg_tickets WHERE uid=?1",
            "DELETE FROM claims WHERE user_id=?1",
            // the app's payments and handovers stay (the ledger, a TON order still being paid gives a new account)
            // but no longer name the number, nor show its code; a device keeps its used trial
            "UPDATE app_intents SET reveal_until=0 WHERE uid=?1 OR target=?1",
            "UPDATE app_orders SET reveal_until=0 WHERE user_id=?1 OR target=?1",
            "UPDATE app_intents SET uid=0 WHERE uid=?1",
            "UPDATE app_intents SET target=0 WHERE target=?1",
            "UPDATE app_orders SET user_id=0 WHERE user_id=?1",
            "UPDATE app_orders SET target=0 WHERE target=?1",
            "UPDATE app_trials SET user_id=0 WHERE user_id=?1",
        ] {
            c.execute(sql, [id]).map_err(|e| format!("{}: {}", sql, e))?;
        }
        let mut rest = resting(c);
        rest.insert(id, now());
        let rest = serde_json::to_string(&rest).map_err(|e| e.to_string())?;
        c.execute(
            "INSERT INTO settings(k,v) VALUES('freed_numbers',?1) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
            [rest],
        )
        .map_err(|e| e.to_string())?;
        // its number goes to another user one day: that one must not inherit a place on a drained server
        let keys: Vec<(String, String)> = {
            let mut s = c
                .prepare("SELECT k,v FROM settings WHERE k LIKE 'drain\\_keep:%' ESCAPE '\\'")
                .map_err(|e| e.to_string())?;
            let v = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<Vec<_>>>();
            v.map_err(|e| e.to_string())?
        };
        for (k, v) in keys {
            if let Ok(mut ids) = serde_json::from_str::<Vec<i64>>(&v) {
                if ids.contains(&id) {
                    ids.retain(|x| *x != id);
                    let v = serde_json::to_string(&ids).map_err(|e| e.to_string())?;
                    c.execute("UPDATE settings SET v=?1 WHERE k=?2", params![v, k])
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    }

    /// See `Db::promote_trial`
    pub fn promote_trial(c: &Connection, id: i64) -> Result<(), String> {
        c.execute(
            "UPDATE users SET notes='' WHERE id=?1 AND notes='trial'",
            [id],
        )
        .map_err(|e| e.to_string())?;
        if let Some(u) = user(c, id) {
            let up = u.username.to_uppercase();
            if let Some(base) = up.strip_suffix("-TEST") {
                let taken: i64 = c
                    .query_row(
                        "SELECT COUNT(*) FROM users WHERE UPPER(username)=?1",
                        [base],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if base.starts_with("USER") && taken == 0 {
                    c.execute(
                        "UPDATE users SET username=?1 WHERE id=?2",
                        params![base, id],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    }

    /// See `Db::renew_plan`
    pub fn renew_plan(c: &Connection, id: i64, days: i64, gb: f64) -> Result<(), String> {
        let u = user(c, id).ok_or("user not found")?;
        let (days, gb) = (clamp_days(days), clamp_gb(gb));
        let base = if u.expires_at > now() {
            u.expires_at
        } else {
            now()
        };
        let exp = if days > 0 {
            base.saturating_add(days * 86400)
        } else {
            0
        };
        let lim = if gb > 0.0 { added_limit(&u, gb) } else { 0.0 };
        // what is carried over of earlier gifts is still a gift (what is used counts as paid volume first)
        let left_gb = (u.limit_gb - u.used_gb()).max(0.0);
        let left_days = ((u.expires_at - now()).max(0) + 86399) / 86400;
        c.execute(
            "UPDATE users SET expires_at=?1, limit_gb=?2, warned=0, gift_gb=MIN(gift_gb,?4), gift_days=MIN(gift_days,?5) WHERE id=?3",
            params![exp, lim, id, left_gb, left_days],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    /// See `Db::gift`
    pub fn gift(c: &Connection, id: i64, days: i64, add_gb: f64) -> Result<bool, String> {
        let u = user(c, id).ok_or("user not found")?;
        let (days, add_gb) = (clamp_days(days), clamp_gb(add_gb));
        let exp = if days > 0 && u.expires_at > 0 {
            u.expires_at.max(now()).saturating_add(days * 86400)
        } else {
            u.expires_at
        };
        let lim = if add_gb > 0.0 && u.limit_gb > 0.0 {
            if u.over_quota() {
                u.used_gb() + add_gb
            } else {
                u.limit_gb + add_gb
            }
        } else {
            u.limit_gb
        };
        if exp == u.expires_at && lim == u.limit_gb {
            return Ok(false);
        }
        let given_gb = if lim == u.limit_gb { 0.0 } else { add_gb };
        let given_days = if exp == u.expires_at { 0 } else { days };
        c.execute(
            "UPDATE users SET expires_at=?1, limit_gb=?2, warned=0, gift_gb=gift_gb+?4, gift_days=gift_days+?5 WHERE id=?3",
            params![exp, lim, id, given_gb, given_days],
        )
        .map(|_| true)
        .map_err(|e| e.to_string())
    }

    /// In-place upgrade of account `id` to tier `to` (only v2ray/gaming -> vip): the protocols `add` join what it
    /// has, the tier changes; its id, subscription code, credentials, volume, usage and end date stay exactly.
    pub fn upgrade_tier(
        c: &Connection,
        id: i64,
        to: crate::access::Tier,
        add: &str,
    ) -> Result<User, String> {
        let u = user(c, id).ok_or("user not found")?;
        let from = u.tier();
        if !from.upgrades_to(to) {
            return Err(format!(
                "an account of tier {} cannot be upgraded to {}",
                from.as_str(),
                to.as_str()
            ));
        }
        let mut list: Vec<String> = u
            .protocols
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect();
        for p in add.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()) {
            if !list.iter().any(|x| x == p) {
                list.push(p.to_string());
            }
        }
        let mut ps = to.strict_clamp(&list.join(","));
        if ps.is_empty() {
            ps = to.strict_protocols().join(",");
        }
        // only from the tier read above: two upgrades at once change it once (3.82: as a strict account)
        let n = c
            .execute(
                "UPDATE users SET protocols=?1, tier=?2, strict=1 WHERE id=?3 AND tier=?4",
                params![ps, to.as_str(), id, u.tier_raw],
            )
            .map_err(|e| e.to_string())?;
        if n != 1 {
            return Err("the account changed meanwhile".into());
        }
        user(c, id).ok_or_else(|| "not found".into())
    }

    /// Records a payment id (TON tx hash, Stars charge, gateway payment) as used by order `oid`; false when it
    /// already paid an order (the row is permanent, so a payment can never pay twice)
    pub fn use_payment(c: &Connection, id: &str, method: &str, oid: i64) -> Result<bool, String> {
        if id.trim().is_empty() {
            return Err("empty payment id".into());
        }
        c.execute(
            "INSERT OR IGNORE INTO pay_tx(id, method, oid, at) VALUES(?1, ?2, ?3, ?4)",
            params![id.trim(), method, oid, now()],
        )
        .map(|n| n == 1)
        .map_err(|e| e.to_string())
    }
}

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

/// Cores that no longer exist: stripped from every account and protocol list once (`retire_cores_once`)
const RETIRED_CORES: &[&str] = &["mtun", "kping", "kmix", "dns"];

pub fn default_setting(k: &str) -> &'static str {
    match k {
        "dns" => "1.1.1.1, 8.8.8.8",
        "mtu" => "1380",
        "mtu_auto" => "1",
        "mtu_budget" => "1380",
        "default_protocols" => "wg,awg,hy2",
        // 3.70: the tier of a user made in the panel without one (its protocols come from the tier)
        "default_tier" => "vip",
        // 3.78: the trade-in credit of a mid-cycle upgrade, percent of what is left of the paid price
        "upgrade_credit_pct" => "85",
        // what a 'v2ray' plan gives: the links the v2ray clients read (Xray and Hysteria2)
        "v2ray_protocols" => "xray,hy2",
        // what a 'game' plan gives: WireGuard and AmneziaWG, no v2ray link
        "game_protocols" => "awg,wg",
        "wg_tunnel_on" => "1",
        "panel_name" => "Kanki Panel",
        "lang" => "fa",
        "theme" => "dark",
        "color" => "gold",
        "refresh" => "15",
        "session_hours" => "24",
        "awg_compat" => "0",
        "sales_on" => "1",
        "cp_on" => "1",
        "mini_menu" => "1",
        "trial_on" => "1",
        "card_on" => "1",
        "np_coins" => "usdttrc20,trx,ton",
        // 3.82: the bot's trial (V2Ray + AmneziaWG / WireGuard in one account): 500 MB for 2 hours; the Kanki app's own
        // VIP trial 2 GB for 48 hours
        "trial_mb" => "500",
        "trial_hours" => "2",
        "app_trial_mb" => "2048",
        "app_trial_hours" => "48",
        // 3.82.3: the app trial's first-purchase offer: 15 % from the claim to 24 hours after the trial ends
        "app_offer_pct" => "15",
        "app_offer_hours" => "24",
        "ref_gb" => "5",
        "ref_days" => "7",
        "ref_pct" => "10",
        "ref_new_pct" => "10",
        "trial_offer_pct" => "15",
        "trial_offer_hours" => "12",
        "back_pct" => "20",
        "back_hours" => "48",
        "renew_bonus_pct" => "10",
        "warn_on" => "1",
        "backup_on" => "1",
        "welcome" => "به ربات فروش خوش آمدید 🌟",
        "def_gb" => "30",
        "def_days" => "30",
        "def_conns" => "1",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3.82: every account that exists when `users.strict` arrives keeps what it has (0); every account made after
    /// is strict (1, the column's default); the old plan names with a Latin tier word before the volume are renamed
    /// Persian first, once (the admin's own names stay)
    #[test]
    fn the_strict_column_keeps_old_accounts_and_plan_names_are_cleaned_once() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE users(id INTEGER PRIMARY KEY, username TEXT, protocols TEXT);
            CREATE TABLE settings(k TEXT PRIMARY KEY, v TEXT);
            CREATE TABLE plans(id INTEGER PRIMARY KEY, name TEXT);
            INSERT INTO users(username, protocols) VALUES('oldpro','xray,hy2,awg,wg'),('oldvip','xray,hy2,awg,wg,dns');
            INSERT INTO plans(name) VALUES('BASIC · 30 گیگ · 30 روزه · 1 کاربر'),('دلخواه VIP · 25 گیگ · 30 روزه'),('Std'),('PRO · 40 گیگ · 30 روزه · 1 کاربر'),('VIP Gold');").unwrap();
        migrate_strict(&c).unwrap();
        let strict = |name: &str| {
            c.query_row("SELECT strict FROM users WHERE username=?1", [name], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!((strict("oldpro"), strict("oldvip")), (0, 0));
        c.execute(
            "INSERT INTO users(username, protocols) VALUES('newpro','awg,wg')",
            [],
        )
        .unwrap();
        assert_eq!(strict("newpro"), 1);
        let names: Vec<String> = c
            .prepare("SELECT name FROM plans ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "30 گیگ · 30 روزه · 1 کاربر",
                "دلخواه 25 گیگ · 30 روزه",
                "Std",
                "40 گیگ · 30 روزه · 1 کاربر",
                "VIP Gold"
            ]
        );
        // once: a name the admin writes later in the old shape stays, and a second run changes no account
        c.execute(
            "UPDATE plans SET name='BASIC · 99 گیگ · 30 روزه · 1 کاربر' WHERE id=3",
            [],
        )
        .unwrap();
        migrate_strict(&c).unwrap();
        assert_eq!(
            c.query_row("SELECT name FROM plans WHERE id=3", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "BASIC · 99 گیگ · 30 روزه · 1 کاربر"
        );
        assert_eq!((strict("oldpro"), strict("newpro")), (0, 1));
        assert_eq!(clean_plan_name("30 گیگ · 30 روزه · 1 کاربر"), None);
    }

    fn temp_db() -> (std::path::PathBuf, Db) {
        let dir =
            std::env::temp_dir().join(format!("kanki-db-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(dir.join("kanki.db").to_str().unwrap());
        (dir, db)
    }

    #[test]
    fn peer_addresses_stay_and_never_repeat() {
        // the addresses existing users have today
        assert_eq!(peer_ip("10.66", 1).unwrap(), "10.66.0.3");
        assert_eq!(peer_ip("10.66", 251).unwrap(), "10.66.1.3");
        assert_eq!(peer_ip("10.67", 62499).unwrap(), "10.67.249.251");
        // bigger numbers: inside the same /16, never one of the old addresses
        let mut seen = std::collections::HashSet::new();
        for id in 0..64024 {
            let ip = peer_ip("10.66", id).unwrap();
            assert!(ip != "10.66.0.1" && !ip.ends_with(".255.255"), "{}", ip);
            assert!(seen.insert(ip.clone()), "{} repeats", ip);
        }
        assert_eq!(peer_ip("10.66", 62500).unwrap(), "10.66.250.1");
        assert!(peer_ip("10.66", 64024).is_none());
    }

    /// 3.78: a database from before the three tiers: plans and the default tier renamed in place (the orders keep
    /// their plans), every server takes every tier, every account keeps every core it had
    #[test]
    fn an_old_database_moves_to_the_three_tiers_without_losing_anything() {
        let (dir, db) = temp_db();
        db.exec("INSERT INTO plans(name,days,gb,toman,service) VALUES('v',30,10,1000,'v2ray'),('g',30,10,2000,'game'),('x',30,10,3000,'vip')", &[]).unwrap();
        db.exec(
            "INSERT INTO orders(tg_id,plan_id,kind,status,created) VALUES(1,2,'new','done',0)",
            &[],
        )
        .unwrap();
        db.exec("INSERT INTO nodes(id,name,address,endpoint,token) VALUES('n1','DE','https://x','','t')", &[]).unwrap();
        db.exec("UPDATE nodes SET allowed_tiers=''", &[]).unwrap();
        db.set("default_tier", "gaming");
        let g = db
            .create_user("oldg", 10.0, 30, 1, "awg,wg,dns", "", "", 0)
            .unwrap();
        let v = db
            .create_user("oldv", 10.0, 30, 1, "xray,hy2,awg", "", "", 0)
            .unwrap();
        db.exec("UPDATE users SET tier='gaming' WHERE id=?1", &[&g.id])
            .unwrap();
        db.exec("UPDATE users SET tier='v2ray' WHERE id=?1", &[&v.id])
            .unwrap();
        drop(db);
        let db = Db::open(dir.join("kanki.db").to_str().unwrap());
        let svc: Vec<String> = db.with(|c| {
            let mut s = c.prepare("SELECT service FROM plans ORDER BY id").unwrap();
            let v = s
                .query_map([], |r| r.get(0))
                .unwrap()
                .filter_map(|x| x.ok())
                .collect();
            v
        });
        assert_eq!(svc, vec!["basic", "pro", "vip"]);
        let plan_of_order: i64 = db.with(|c| {
            c.query_row("SELECT plan_id FROM orders", [], |r| r.get(0))
                .unwrap()
        });
        assert_eq!(plan_of_order, 2);
        assert_eq!(db.get("default_tier"), "pro");
        assert_eq!(db.node("n1").unwrap().allowed_tiers, "basic,pro,vip");
        let (g2, v2) = (db.user(g.id).unwrap(), db.user(v.id).unwrap());
        // 4.0: a retired name (Kanki DNS) is no core: it lifts nobody
        assert_eq!(
            (g2.tier_raw.as_str(), g2.protocols.as_str()),
            ("pro", "awg,wg,dns")
        );
        assert_eq!(
            (v2.tier_raw.as_str(), v2.protocols.as_str()),
            ("pro", "xray,hy2,awg")
        );
        // opening it again changes nothing more
        drop(db);
        let db = Db::open(dir.join("kanki.db").to_str().unwrap());
        assert_eq!(
            (
                db.user(g.id).unwrap().tier_raw,
                db.user(v.id).unwrap().tier_raw
            ),
            ("pro".to_string(), "pro".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_services() {
        let (dir, db) = temp_db();
        // a plan made before 3.26 sells the full service
        db.exec(
            "INSERT INTO plans(name,days,gb,toman) VALUES('old',30,10,1000)",
            &[],
        )
        .unwrap();
        let s: String = db.with(|c| {
            c.query_row("SELECT service FROM plans WHERE name='old'", [], |r| {
                r.get(0)
            })
            .unwrap()
        });
        assert_eq!(s, "vip");
        // 3.70: vip is every core, whatever the «New user» defaults say
        assert_eq!(db.service_protocols("vip"), "xray,hy2,awg,wg");
        // 3.78: basic = Xray (+ Hysteria2); the names before 3.78 read as their tier
        assert_eq!(db.service_protocols("basic"), "xray,hy2");
        assert_eq!(db.service_protocols("v2ray"), "xray,hy2");
        db.set("v2ray_protocols", "xray,hy2,wg");
        assert_eq!(db.service_protocols("basic"), "xray,hy2");
        db.set("v2ray_protocols", "wg");
        assert_eq!(db.service_protocols("basic"), "xray");
        db.set("v2ray_protocols", "xray,hy2");
        let u = db
            .create_user("v2u", 10.0, 30, 1, "xray", "", "", 0)
            .unwrap();
        assert_eq!(
            (u.service(), u.tier()),
            ("basic", crate::access::Tier::Basic)
        );
        let u = db.create_user("hy", 10.0, 30, 1, "hy2", "", "", 0).unwrap();
        assert_eq!(u.service(), "basic");
        // 3.82: pro = the admin's WireGuard / AmneziaWG choice only (no V2Ray); never Kanki DNS
        assert_eq!(db.service_protocols("pro"), "awg,wg");
        assert_eq!(db.service_protocols("game"), "awg,wg");
        db.set("game_protocols", "awg,dns");
        assert_eq!(db.service_protocols("pro"), "awg");
        db.set("game_protocols", "dns");
        assert_eq!(db.service_protocols("pro"), "awg,wg");
        let u = db
            .create_user("gm", 10.0, 30, 1, "wg,awg", "", "", 0)
            .unwrap();
        assert_eq!(u.service(), "pro");
        let u = db
            .create_user("gm2", 10.0, 30, 1, "xray,hy2,awg", "", "", 0)
            .unwrap();
        assert_eq!(u.service(), "pro");
        // a protocol outside PRO (a retired one, before its cleanup ran) reads vip, and so does nothing at all
        let u = db
            .create_user("vipu", 10.0, 30, 1, "wg,awg,hy2,dns,xray", "", "", 0)
            .unwrap();
        assert_eq!(u.service(), "vip");
        let u = db.create_user("none", 10.0, 30, 1, "", "", "", 0).unwrap();
        assert_eq!(u.service(), "vip");
        let u = db
            .create_user("dn", 10.0, 30, 1, "xray,dns", "", "", 0)
            .unwrap();
        assert_eq!(u.service(), "vip");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renewal_with_a_plan() {
        let (dir, db) = temp_db();
        // unlimited volume, limited plan: the plan's GB on top of what was used
        let u = db.create_user("a", 0.0, 30, 1, "wg", "", "", 0).unwrap();
        db.exec(
            "UPDATE users SET used_bytes=?1 WHERE id=?2",
            &[&(50i64 * 1024 * 1024 * 1024), &u.id],
        )
        .unwrap();
        db.renew_plan(u.id, 30, 20.0).unwrap();
        let v = db.user(u.id).unwrap();
        assert!((v.limit_gb - (v.used_gb() + 20.0)).abs() < 0.01 && !v.over_quota());
        // a plan with 0 GB and 0 days: unlimited volume and no end date
        db.renew_plan(u.id, 0, 0.0).unwrap();
        let v = db.user(u.id).unwrap();
        assert_eq!((v.limit_gb, v.expires_at), (0.0, 0));
        // extend keeps 0 as "add nothing"
        let w = db.create_user("b", 10.0, 30, 1, "wg", "", "", 0).unwrap();
        db.extend(w.id, 0, 5.0).unwrap();
        let x = db.user(w.id).unwrap();
        assert_eq!((x.limit_gb, x.expires_at), (15.0, w.expires_at));
        // huge numbers do not overflow into the past
        db.extend(w.id, i64::MAX, f64::INFINITY).unwrap();
        let x = db.user(w.id).unwrap();
        assert!(x.expires_at > now() && x.limit_gb == 15.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Until 4.2 a new account got the number of one that was deleted a second ago, and with it everything the running
    /// program and the servers still knew by that number
    #[test]
    fn the_number_of_a_deleted_user_rests_for_a_while() {
        let (dir, db) = temp_db();
        let new = |n: &str| db.create_user(n, 1.0, 30, 1, "wg", "", "", 0).unwrap().id;
        let (a, b) = (new("a"), new("b"));
        db.delete_user(a).unwrap();
        assert!(new("c") > b);
        db.set("freed_numbers", &format!("{{\"{}\":{}}}", a, now() - 601));
        assert_eq!(new("d"), a);
        // a setting that does not read holds nothing back
        db.delete_user(a).unwrap();
        db.set("freed_numbers", "?");
        assert_eq!(new("e"), a);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_a_user_keeps_open_orders() {
        let (dir, db) = temp_db();
        let u = db.create_user("a", 1.0, 30, 1, "wg", "", "", 0).unwrap();
        for st in ["pending", "waiting", "error", "done", "rejected"] {
            db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,status,created) VALUES(1,1,'renew',?1,?2,0)", &[&u.id, &st]).unwrap();
        }
        db.delete_user(u.id).unwrap();
        let left: Vec<(String, i64)> = db.with(|c| {
            let mut s = c
                .prepare("SELECT status, target FROM orders ORDER BY id")
                .unwrap();
            let v: Vec<(String, i64)> = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .flatten()
                .collect();
            v
        });
        let want: Vec<(String, i64)> = ["pending", "waiting", "error", "done"]
            .iter()
            .map(|s| (s.to_string(), 0))
            .collect();
        assert_eq!(left, want);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_deleted_user_leaves_nothing_the_next_holder_of_its_number_could_use() {
        let (dir, db) = temp_db();
        let u = db.create_user("a", 1.0, 30, 1, "wg", "", "", 7).unwrap();
        let t = now() + 600;
        for sql in [
            "INSERT INTO tg_tickets(token,tg_id,uid,p,exp) VALUES('t1',7,?1,'a',0)",
            "INSERT INTO claims(id,tg_id,user_id,created) VALUES('c1',7,?1,0)",
            "INSERT INTO app_intents(token,plan_id,target,created,exp,uid) VALUES('i1',1,?1,0,0,?1)",
            "INSERT INTO app_orders(public_id,plan_id,target,toman,ton_nano,memo,wallet,created,user_id) VALUES('p1',1,?1,1,'1','m1','w',0,?1)",
            "INSERT INTO app_trials(device_hash,user_id,created,expires) VALUES('d1',?1,0,0)",
            "INSERT INTO devices(user_id,id,first_seen,last_seen) VALUES(?1,'dev',0,0)",
        ] {
            db.exec(sql, &[&u.id]).unwrap();
        }
        db.set("drain_keep:n1", &format!("[{},99]", u.id));
        // a failure half way (the last table refuses the change): nothing at all is changed
        db.exec("CREATE TRIGGER no_trials BEFORE UPDATE ON app_trials BEGIN SELECT RAISE(ABORT, 'refused'); END", &[]).unwrap();
        assert!(db.delete_user(u.id).is_err());
        assert!(db.user(u.id).is_some());
        assert_eq!(
            db.count("SELECT COUNT(*) FROM tg_tickets")
                + db.count("SELECT COUNT(*) FROM claims")
                + db.count("SELECT COUNT(*) FROM devices"),
            3
        );
        assert_eq!(db.get("drain_keep:n1"), format!("[{},99]", u.id));
        db.exec("DROP TRIGGER no_trials", &[]).unwrap();
        // then all of it at once
        db.delete_user(u.id).unwrap();
        assert!(db.user(u.id).is_none());
        assert_eq!(
            db.count("SELECT COUNT(*) FROM tg_tickets")
                + db.count("SELECT COUNT(*) FROM claims")
                + db.count("SELECT COUNT(*) FROM devices"),
            0
        );
        assert_eq!(
            db.count("SELECT COUNT(*) FROM app_intents WHERE uid<>0 OR target<>0"),
            0
        );
        assert_eq!(
            db.count("SELECT COUNT(*) FROM app_orders WHERE user_id<>0 OR target<>0"),
            0
        );
        // the device keeps its used trial, the payment row stays
        assert_eq!(
            db.count("SELECT COUNT(*) FROM app_trials WHERE device_hash='d1' AND user_id=0"),
            1
        );
        assert_eq!(db.count("SELECT COUNT(*) FROM app_orders"), 1);
        assert_eq!(db.get("drain_keep:n1"), "[99]");
        // (its rest is over)
        db.set("freed_numbers", "");
        let again = db.create_user("b", 1.0, 30, 1, "wg", "", "", 0).unwrap();
        assert_eq!(again.id, u.id);
        assert!(t > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_panic_inside_a_transaction_rolls_it_back() {
        let (dir, db) = temp_db();
        let u = db.create_user("a", 1.0, 30, 1, "wg", "", "", 0).unwrap();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            db.immediate(|c| -> Result<(), String> {
                c.execute("UPDATE users SET limit_gb=99 WHERE id=?1", [u.id])
                    .map_err(|e| e.to_string())?;
                panic!("in the middle of a change");
            })
        }));
        assert!(r.is_err());
        // the half change is gone and the next transaction opens normally
        assert_eq!(db.user(u.id).unwrap().limit_gb, 1.0);
        db.immediate(|c| {
            c.execute("UPDATE users SET limit_gb=2 WHERE id=?1", [u.id])
                .map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(db.user(u.id).unwrap().limit_gb, 2.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extensions_at_once_all_count_and_bad_numbers_are_clamped() {
        let (dir, db) = temp_db();
        let db = std::sync::Arc::new(db);
        let u = db.create_user("a", 10.0, 0, 1, "wg", "", "", 0).unwrap();
        let hs: Vec<_> = (0..16)
            .map(|_| {
                let db = db.clone();
                std::thread::spawn(move || db.extend(u.id, 0, 1.0).unwrap())
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert_eq!(db.user(u.id).unwrap().limit_gb, 26.0);
        assert!(db.extend(9999, 1, 1.0).is_err());
        let w = db
            .create_user("w", f64::NAN, 30, -5, "wg", "", "", 0)
            .unwrap();
        assert_eq!((w.limit_gb, w.max_conn), (0.0, 0));
        let h = db.create_user("h", 1e12, 30, 1, "wg", "", "", 0).unwrap();
        assert_eq!(h.limit_gb, 1_000_000.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tier_migration_is_marked_done_and_lookups_are_indexed() {
        let (dir, db) = temp_db();
        let u = db.create_user("a", 1.0, 30, 1, "xray", "", "", 5).unwrap();
        // the first open sets the tiers and marks it done; an account the admin made vip stays vip on a restart
        assert_eq!(db.get("mig_364_access"), "1");
        db.exec("UPDATE users SET tier='vip' WHERE id=?1", &[&u.id])
            .unwrap();
        drop(db);
        let db = Db::open(dir.join("kanki.db").to_str().unwrap());
        assert_eq!(db.user(u.id).unwrap().tier_raw, "vip");
        assert_eq!(db.users_of_tg(5).len(), 1);
        assert!(db.users_of_tg(6).is_empty());
        for ix in [
            "users_code",
            "users_tg",
            "orders_tg_target_status",
            "orders_target_status",
        ] {
            assert_eq!(
                db.count(&format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='{}'",
                    ix
                )),
                1,
                "{}",
                ix
            );
        }
        assert!(Db::try_open(dir.join("no/such/dir/kanki.db").to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn logs_are_trimmed_while_running() {
        let (dir, db) = temp_db();
        db.with(|c| {
            for _ in 0..(AUDIT_KEEP + 10) {
                c.execute("INSERT INTO audit(ts,actor,method,path,status,ip) VALUES(0,'a','POST','/x',200,'')", []).unwrap();
            }
        });
        // the trim runs on every 200th row (the counter is shared with other tests running at once)
        for _ in 0..100_000 {
            db.note_log_row();
            if db.count("SELECT COUNT(*) FROM audit") == AUDIT_KEEP {
                break;
            }
        }
        assert_eq!(db.count("SELECT COUNT(*) FROM audit"), AUDIT_KEEP);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.85: the retired cores (microtun, KPING, the removed gaming core) go from every account, every protocol list
    /// and every setting; an account left with none gets its tier's list; it runs once and survives a reopen
    #[test]
    fn retired_cores_are_gone_from_accounts_and_settings() {
        let dir =
            std::env::temp_dir().join(format!("kanki-db-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kanki.db");
        let only;
        {
            let db = Db::open(path.to_str().unwrap());
            db.create_user("a", 1.0, 30, 1, "wg,mtun", "", "", 0)
                .unwrap();
            db.create_user("b", 1.0, 30, 1, "xray,kmix,kping,awg", "", "", 0)
                .unwrap();
            db.create_user("c", 1.0, 30, 1, "xray,dns", "", "", 0)
                .unwrap();
            only = db.create_user("d", 1.0, 30, 1, "kmix", "", "", 0).unwrap();
            db.exec("UPDATE users SET tier='pro' WHERE id=?1", &[&only.id])
                .unwrap();
            db.exec("UPDATE users SET tier='pro' WHERE username='c'", &[])
                .unwrap();
            db.set("default_protocols", "wg,awg,hy2,kmix,mtun");
            db.set("game_protocols", "wg,awg,kmix");
            db.set("vip_protocols", "kmix,dns");
            for k in [
                "kping_cfg",
                "mtun_cfg",
                "kmix_port",
                "kmix_secret",
                "kmix_nodes",
                "kmix_on",
                "dns_cfg",
                "dns_prev_s1",
                "allow_plain_http_kdns",
                "vip_tunnels",
            ] {
                db.set(k, "x");
            }
            // the WireGuard clients' resolvers are not Kanki DNS: they stay
            db.set("dns", "9.9.9.9");
            db.set("mig_400_cores", "");
        }
        let db = Db::open(path.to_str().unwrap());
        let mut protos: Vec<(String, String)> = db
            .users()
            .iter()
            .map(|u| (u.username.clone(), u.protocols.clone()))
            .collect();
        protos.sort();
        assert_eq!(
            protos,
            vec![
                ("a".into(), "wg".into()),
                ("b".into(), "xray,awg".into()),
                ("c".into(), "xray".into()),
                ("d".into(), "wg,awg".into())
            ]
        );
        assert_eq!(
            (
                db.get("default_protocols"),
                db.get("game_protocols"),
                db.get("vip_protocols")
            ),
            ("wg,awg,hy2".into(), "wg,awg".into(), "".into())
        );
        assert_eq!(db.get("dns"), "9.9.9.9");
        // the stored tier survives a restart: a list of only the old gaming core lifts nobody to VIP, and a PRO
        // account whose list is only Xray is not cut back to basic
        let tiers: Vec<(String, String)> = db
            .users()
            .iter()
            .filter(|u| u.username == "c" || u.username == "d")
            .map(|u| (u.username.clone(), u.tier_raw.clone()))
            .collect();
        assert_eq!(tiers.len(), 2);
        assert!(tiers.iter().all(|(_, t)| t == "pro"), "{:?}", tiers);
        for k in [
            "kping_cfg",
            "mtun_cfg",
            "kmix_port",
            "kmix_secret",
            "kmix_nodes",
            "kmix_on",
            "dns_cfg",
            "dns_prev_s1",
            "allow_plain_http_kdns",
            "vip_tunnels",
        ] {
            assert_eq!(
                db.count(&format!("SELECT COUNT(*) FROM settings WHERE k='{}'", k)),
                0,
                "{}",
                k
            );
        }
        assert_eq!(db.get("mig_400_cores"), "1");
        // a second open finds nothing to do and changes nothing
        db.set("default_protocols", "wg,kmix");
        drop(db);
        let db = Db::open(path.to_str().unwrap());
        assert_eq!(db.get("default_protocols"), "wg,kmix");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mixplus_is_cleaned_out() {
        let dir =
            std::env::temp_dir().join(format!("kanki-db-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kanki.db");
        {
            let db = Db::open(path.to_str().unwrap());
            db.create_user("a", 1.0, 30, 1, "wg,kgame,dns", "", "", 0)
                .unwrap();
            db.create_user("b", 1.0, 30, 1, "kgame", "", "", 0).unwrap();
            db.create_user("c", 1.0, 30, 1, "awg,khq", "", "", 0)
                .unwrap();
            db.set("default_protocols", "wg,awg,kgame");
            db.set("kgame_cfg", "{}");
            db.set("kc_door", "x");
        }
        // the cleanup runs when the database is opened again (on the next start)
        let db = Db::open(path.to_str().unwrap());
        let mut protos: Vec<(String, String)> = db
            .users()
            .iter()
            .map(|u| (u.username.clone(), u.protocols.clone()))
            .collect();
        protos.sort();
        assert_eq!(
            protos,
            vec![
                ("a".into(), "wg,dns".into()),
                ("b".into(), "".into()),
                ("c".into(), "awg".into())
            ]
        );
        assert_eq!(db.get("default_protocols"), "wg,awg");
        assert_eq!(db.get("kgame_cfg"), "");
        assert_eq!(db.get("kc_door"), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
