//! What a database of an older version needs once
use super::*;

/// Adds a column when the table does not have it yet (a real error, unlike «already there», is returned)
/// 3.68: every API token ends (tokens made before get 90 days from now), and each audit row carries the hash of
/// the row before it (tamper evidence)
pub(super) fn migrate_hardening(c: &Connection) -> rusqlite::Result<()> {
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
pub(super) fn migrate_phase3(c: &Connection) -> rusqlite::Result<()> {
    // when an admin decided an order (approved / rejected): rejected receipts limit new ones
    add_column(c, "orders", "decided", "INTEGER NOT NULL DEFAULT 0")?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS pay_tx(id TEXT PRIMARY KEY, method TEXT NOT NULL, oid INTEGER NOT NULL, at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS tg_nonces(nonce TEXT PRIMARY KEY, tg_id INTEGER NOT NULL, at INTEGER NOT NULL);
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

/// Whether a table has this column
pub(super) fn column(c: &Connection, table: &str, col: &str) -> rusqlite::Result<bool> {
    let mut st = c.prepare(&format!("PRAGMA table_info({})", table))?;
    let have = st
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(have.iter().any(|n| n == col))
}

pub(crate) fn add_column(
    c: &Connection,
    table: &str,
    col: &str,
    decl: &str,
) -> rusqlite::Result<()> {
    if !column(c, table, col)? {
        c.execute(
            &format!("ALTER TABLE {} ADD COLUMN {} {}", table, col, decl),
            [],
        )?;
    }
    Ok(())
}

/// 3.64 schema: the tier of each account and the role of each server, both with a default that keeps
/// what runs today (servers: hybrid; accounts: the tier their protocols already make, set once)
pub(super) fn migrate_access(c: &Connection) -> rusqlite::Result<()> {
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
pub(super) fn migrate_columns(c: &Connection) -> rusqlite::Result<()> {
    for (table, col, decl) in [
        ("nodes", "note", "TEXT DEFAULT ''"),
        ("nodes", "insecure", "INTEGER DEFAULT 0"),
        ("nodes", "drain", "INTEGER DEFAULT 0"),
        ("nodes", "maint", "INTEGER DEFAULT 0"),
        ("nodes", "accept_all", "INTEGER DEFAULT 1"),
        ("nodes", "endpoint_mode", "TEXT DEFAULT 'custom'"),
        ("nodes", "sync_state", "TEXT DEFAULT ''"),
        ("plans", "category", "TEXT DEFAULT ''"),
        // 3.26: what a plan sells ('vip', or 'v2ray': only the subscription link). Plans made before stay 'vip'.
        ("plans", "service", "TEXT DEFAULT 'vip'"),
        // 3.28: a plan's label in the shop («🔥 پیشنهاد ویژه») and a higher price shown struck through
        ("plans", "badge", "TEXT DEFAULT ''"),
        ("plans", "old_toman", "INTEGER DEFAULT 0"),
        // 3.85: when a hidden plan row (a custom purchase, an upgrade invoice) was made, and an upgrade invoice's quote:
        // until when its credit holds and what was left of the account when it was priced
        ("plans", "made", "INTEGER NOT NULL DEFAULT 0"),
        ("plans", "quote_exp", "INTEGER NOT NULL DEFAULT 0"),
        ("plans", "quote_ratio", "REAL NOT NULL DEFAULT 0"),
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
pub(super) fn migrate_indexes(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE INDEX IF NOT EXISTS users_code ON users(code);
         CREATE INDEX IF NOT EXISTS users_tg ON users(tg_id);
         CREATE INDEX IF NOT EXISTS orders_tg_target_status ON orders(tg_id, target, status);
         CREATE INDEX IF NOT EXISTS orders_target_status ON orders(target, status);",
    )
}

/// 4.0: what went wrong and what was done (events.rs)
pub(super) fn migrate_events(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, last INTEGER NOT NULL,
             n INTEGER NOT NULL DEFAULT 1, level INTEGER NOT NULL, sid TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL,
             key TEXT NOT NULL, args TEXT NOT NULL DEFAULT '{}', open INTEGER NOT NULL DEFAULT 0, closed INTEGER NOT NULL DEFAULT 0);
         CREATE INDEX IF NOT EXISTS events_key ON events(key, open);
         CREATE INDEX IF NOT EXISTS events_open ON events(open, last);",
    )
}

/// The settings nothing reads any more (4.4)
pub(super) const GONE_KEYS: &[&str] = &[
    "np_on",
    "np_key",
    "np_coins",
    "zp_on",
    "zp_merchant",
    "zp_callback",
    "wallet_on",
    "wallet_text",
    "usdt_address",
    "ai_on",
    "ai_key",
    "ai_model",
    "ai_provider",
    "ai_brief",
    "ai_recent",
    "ai_status",
    "app_device_key",
    "app_trial_mb",
    "app_trial_hours",
    "app_offer_pct",
    "app_offer_hours",
    "giveaway_secret",
    "gift_log",
    "txt_gift",
    "txt_plans",
    "btn_pay_np",
    "btn_pay_zp",
    "btn_pay_wallet",
    "btn_rename",
    "btn_other_plans",
    "menu_text_v",
    "pricing_v374",
    "kanki_plans_v1",
    "kanki_plans_v3",
    "game_protocols",
    "cp_days",
    "cp_min_gb",
    "cp_max_gb",
    "cp_users",
    "price_rules",
    "api_key",
    "api_key_hint",
    "join_token",
    "join_expires",
    "twin_auto_v1",
    "btn_cfg_h",
    "btn_cfg_l",
    "btn_renew",
    "bst_renew",
    "hide_renew",
    "hide_app",
];

fn table(c: &Connection, name: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )
}

/// Whether `migrate_lean` has tables to drop: the first start of 4.4 on a database of before
pub(super) fn lean_drops(c: &Connection) -> rusqlite::Result<bool> {
    Ok(table(c, "app_orders")? || table(c, "campaigns")?)
}

/// The copy of the database `path` from just before that
pub fn before_lean(path: &str) -> String {
    format!("{}.before-4.4", path)
}

/// 4.4: what the app sold by itself stays in the books as orders like any other; then its tables go, with the ones of
/// the campaigns and of the giveaway claims, and the settings of everything that was taken out. A database that never had
/// them (or had this step) is left as it is.
pub(super) fn migrate_lean(c: &Connection) -> rusqlite::Result<()> {
    let tx = c.unchecked_transaction()?;
    if table(&tx, "app_orders")? {
        add_column(&tx, "app_orders", "plan_was", "TEXT NOT NULL DEFAULT ''")?;
        tx.execute(
            "INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,created,plan_was)
             SELECT 0, plan_id, CASE WHEN target>0 THEN 'renew' ELSE 'new' END, user_id, 'ton', toman, 'done',
                    memo||' '||ton_nano||' '||COALESCE(tx_hash,''), created, plan_was
               FROM app_orders WHERE status='paid'",
            [],
        )?;
    }
    // a code an order was given before 4.1 is kept the way the others are
    if column(&tx, "orders", "discount")? {
        tx.execute(
            "UPDATE orders SET deal='code:'||discount WHERE deal='' AND COALESCE(discount,'')<>''",
            [],
        )?;
    }
    tx.execute_batch(
        "DROP TABLE IF EXISTS app_orders; DROP TABLE IF EXISTS app_intents; DROP TABLE IF EXISTS app_trials;
         DROP TABLE IF EXISTS claims; DROP TABLE IF EXISTS campaign_gifts; DROP TABLE IF EXISTS campaigns;
         DROP TABLE IF EXISTS gift_nonces;
         DELETE FROM settings WHERE k GLOB 'ch_*' OR k GLOB 'app_msg*' OR k GLOB 'bot_ux_v*';",
    )?;
    for k in GONE_KEYS {
        tx.execute("DELETE FROM settings WHERE k=?1", [k])?;
    }
    tx.commit()
}

/// 3.82: the strict tiers. `users.strict` is 1 for every account made from now on (the column's default) and 0 for
/// every account that exists when the column arrives (once): those keep what they have until their next renewal.
/// The stored plan names with a Latin tier word in the middle («BASIC · 30 گیگ · …», «دلخواه VIP · 25 گیگ …»,
/// whose bidi broke in Telegram) are renamed once to Persian-first titles («30 گیگ · 30 روزه · 1 کاربر»).
pub(super) fn migrate_strict(c: &Connection) -> rusqlite::Result<()> {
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

/// The long plan's label of the original catalog says what it is («⭐ به‌صرفه‌ترین»); once, and only where the label is still
/// the catalog's own
pub(super) fn migrate_plan_labels(c: &Connection) -> rusqlite::Result<()> {
    const DONE: &str = "plan_labels_v2";
    let tx = c.unchecked_transaction()?;
    let fresh = tx.execute("INSERT OR IGNORE INTO settings(k,v) VALUES(?1,'1')", [DONE])? == 1;
    if fresh {
        tx.execute(
            "UPDATE plans SET badge=?1 WHERE badge='⭐ ویژه'",
            [crate::shop::BADGE_BEST],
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
pub(super) fn migrate_tiers(c: &Connection) -> rusqlite::Result<()> {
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

impl Db {
    /// Once (3.85): the retired cores go from every account and every protocol list — microtun and KPING (3.60) and
    /// the removed gaming core `kmix` — with all of their settings and secrets. An account left with no protocol gets
    /// its tier's own list, so nobody ends up with an empty account. Errors leave the flag unset: it runs again next start.
    pub(super) fn retire_cores_once(&self) {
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
    pub(super) fn retire_settings_once(&self) {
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
            "DELETE FROM settings WHERE k IN ('tgb_on','tgb_token','tgb_chat','tgb_mode','tgb_hours','tgb_day','tgb_at','bot_backup_day','auto_update','auto_update_day','auto_update_last','autodel_on','autodel_hours','autodel_iran','offline_since','kp_obfs','kp_secret','mt_obfs','mt_secret','trial_days','trial_gb','kanki_plans_v2','plans_curated_v1','plans_curated_v2') OR k LIKE 'tun\\_peer\\_ip:%' ESCAPE '\\'",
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

    pub(super) fn retire_cores(&self) -> Result<(), String> {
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
    pub(super) fn fix_services_once(&self) {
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
}

/// Cores that no longer exist: stripped from every account and protocol list once (`retire_cores_once`)
pub(super) const RETIRED_CORES: &[&str] = &["mtun", "kping", "kmix", "dns"];
