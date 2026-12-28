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
        if let Ok(it) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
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

/// How often an account got a new code since this program started
static CODES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `CODES` now: who read the accounts after asking for this number has every code counted in it. (The number goes up while
/// the change still holds the database, so a reader that sees it waits for the change.)
pub fn codes_made() -> u64 {
    CODES.load(std::sync::atomic::Ordering::SeqCst)
}

fn code_made() {
    CODES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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
    code_made();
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
    code_made();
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
            // its one-time file tickets would hand the next holder of the number its files
            "DELETE FROM tg_tickets WHERE uid=?1",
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
