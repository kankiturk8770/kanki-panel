//! Accounts: found, made, extended, deleted
use super::*;

impl Db {
    // ---------------- کاربران
    pub fn users(&self) -> Vec<User> {
        self.users_where("1", &[])
    }

    /// The accounts matching `cond` (a fixed SQL condition with `?` parameters), newest first; an error is logged
    /// and reads as none
    pub(super) fn users_where(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Vec<User> {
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

    /// When the account's running period began: its last delivered purchase (a renewal adds to what is left, so the
    /// whole period is from there to the end), else when the account was made. «Time left» is a part of this period.
    pub fn period_start(&self, u: &User) -> i64 {
        // a renewal or an upgrade names its account; a bought account carries «order #<id>» in its note
        let made_by: i64 = u
            .notes
            .strip_prefix("order #")
            .and_then(|x| x.parse().ok())
            .unwrap_or(0);
        let last = self.with(|c| {
            c.query_row(
                "SELECT MAX(MAX(COALESCE(created,0), decided)) FROM orders WHERE status='done' AND (target=?1 OR id=?2)",
                [u.id, made_by],
                |r| r.get::<_, Option<i64>>(0),
            )
        });
        match last {
            Ok(at) => at.unwrap_or(0).max(u.created_at),
            Err(e) => {
                eprintln!("db: the period of account {} not read: {}", u.id, e);
                u.created_at
            }
        }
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
    pub fn finished_trials(&self) -> Vec<User> {
        self.users().into_iter().filter(|u| u.notes == "trial" && (u.expired() || u.over_quota())).filter(|u| {
            let open: i64 = self.with(|c| c.query_row(
                "SELECT (SELECT COUNT(*) FROM orders WHERE status IN ('pending','waiting','error') AND (target=?1 OR (?2<>0 AND tg_id=?2)))
",
                params![u.id, u.tg_id], |r| r.get(0)).unwrap_or(1));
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
}

/// the new limit when `add` GB is added: on top of what was used when the account is unlimited or over its
/// limit, else on top of the limit
pub(super) fn added_limit(u: &User, add: f64) -> f64 {
    if u.limit_gb <= 0.0 || u.over_quota() {
        u.used_gb() + add
    } else {
        u.limit_gb + add
    }
}
