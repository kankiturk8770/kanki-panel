use super::*;

/// What one delivery needs, read before the database is locked (`Bot::fulfill`)
pub(super) struct Deliver {
    pub(super) o: Order,
    /// its code is the customer's own (the trial's or the win-back one), not one of the shop
    pub(super) personal: bool,
    pub(super) back: bool,
    pub(super) name: String,
    pub(super) protocols: String,
    pub(super) vip_protocols: String,
    pub(super) bonus_pct: f64,
    pub(super) refs: RefCfg,
}

/// What a delivery did (for the messages sent after the commit)
pub(super) struct Delivered {
    pub(super) user: User,
    pub(super) code_ok: bool,
    pub(super) bonus_gb: f64,
    pub(super) bank: Option<(f64, i64)>,
    pub(super) referral: Option<RefOut>,
}

pub(super) fn sqlerr(e: rusqlite::Error) -> String {
    e.to_string()
}

pub(super) fn users_of_tg_tx(c: &rusqlite::Connection, tg: i64) -> Result<Vec<User>, String> {
    let ids: Vec<i64> = {
        let mut st = c
            .prepare("SELECT id FROM users WHERE tg_id=?1 ORDER BY id")
            .map_err(sqlerr)?;
        let v = st
            .query_map([tg], |r| r.get::<_, i64>(0))
            .map_err(sqlerr)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(sqlerr)?;
        v
    };
    Ok(ids
        .into_iter()
        .filter_map(|id| crate::db::txn::user(c, id))
        .collect())
}

pub(super) fn setting_tx(c: &rusqlite::Connection, k: &str) -> Result<String, String> {
    use rusqlite::OptionalExtension;
    let v = c
        .query_row("SELECT v FROM settings WHERE k=?1", [k], |r| {
            r.get::<_, String>(0)
        })
        .optional()
        .map_err(sqlerr)?
        .unwrap_or_default();
    // a sealed setting reads like `Db::get` reads it
    if crate::secrets::sealed_setting(k) {
        crate::secrets::open(k, &v)
    } else {
        Ok(v)
    }
}

/// The tier and protocols of an account a plan of `service` was delivered to. A plan of the account's own tier
/// keeps its list (an admin may have narrowed it). `upgrade` (a renewal of a paid account): a plan of another
/// tier unlocks it on top, the account becomes `vip` and gets the new service's protocols added (nothing it had
/// is taken away). Else (a trial turned into the purchase) the account takes exactly the plan's tier and protocols.
pub(super) fn service_tx(
    c: &rusqlite::Connection,
    id: i64,
    service: &str,
    add: &str,
    upgrade: bool,
) -> Result<(), String> {
    let u = crate::db::txn::user(c, id).ok_or("not found")?;
    let have = u.tier();
    let bought = crate::access::Tier::of_service(service);
    let next = if upgrade { have.with(bought) } else { bought };
    // 3.82: a strict account of the same tier keeps its list (an admin may have narrowed it); an account from before
    // 3.82 is delivered as a strict tier from this renewal on (PRO: AmneziaWG + WireGuard, no V2Ray)
    if u.strict
        && next == have
        && (upgrade || u.service() == service)
        && u.protocols == next.strict_clamp(&u.protocols)
    {
        return Ok(());
    }
    let mut ps = if next == bought {
        next.strict_clamp(add)
    } else {
        next.strict_clamp(&union_list(&u.protocols, add))
    };
    if ps.is_empty() {
        ps = next.strict_protocols().join(",");
    }
    c.execute(
        "UPDATE users SET protocols=?1, tier=?2, strict=1 WHERE id=?3",
        rusqlite::params![ps, next.as_str(), id],
    )
    .map(|_| ())
    .map_err(sqlerr)
}

/// The gifts kept in `tg`'s bank go to account `uid` (taken once; kept when the account cannot take them)
pub(super) fn bank_tx(
    c: &rusqlite::Connection,
    tg: i64,
    uid: i64,
) -> Result<Option<(f64, i64)>, String> {
    use rusqlite::OptionalExtension;
    let row: Option<(f64, i64)> = c.query_row("SELECT COALESCE(ref_bank_gb,0), COALESCE(ref_bank_days,0) FROM bot_users WHERE tg_id=?1", [tg],
        |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(sqlerr)?;
    let Some((gb, days)) = row else {
        return Ok(None);
    };
    if gb <= 0.0 && days <= 0 {
        return Ok(None);
    }
    if !crate::db::txn::gift(c, uid, days, gb)? {
        return Ok(None);
    }
    c.execute(
        "UPDATE bot_users SET ref_bank_gb=0, ref_bank_days=0 WHERE tg_id=?1",
        [tg],
    )
    .map_err(sqlerr)?;
    Ok(Some((gb, days)))
}

/// Every database change of one delivery (inside `Db::immediate`); Ok(None) = already delivered / not deliverable
pub(super) fn deliver_tx(
    c: &rusqlite::Connection,
    d: &Deliver,
    p: &Plan,
) -> Result<Option<Delivered>, String> {
    use crate::db::txn;
    // an upgrade plan pays only the upgrade of its own account, and an upgrade only with such a plan (never a
    // new account with «no end, no limit» for the price of an upgrade)
    match (d.o.kind == "upgrade", crate::upgrade::target(&p.category)) {
        (true, Some(t)) if t == d.o.target => {}
        (false, None) => {}
        _ => return Err("the plan and the order do not match (upgrade)".into()),
    }
    // only the call that really flips the status delivers (a double tap, the watcher and the button at once)
    let claimed = c.execute("UPDATE orders SET status='done' WHERE id=?1 AND status NOT IN ('done','rejected','failed')", [d.o.id]).map_err(sqlerr)?;
    if claimed != 1 {
        return Ok(None);
    }
    let mut bonus_gb = 0.0;
    let user = if d.o.kind == "upgrade" {
        let u = txn::user(c, d.o.target).ok_or("the account to upgrade is gone")?;
        if u.tg_id != d.o.tg {
            return Err("the account to upgrade is not the buyer's".into());
        }
        let to = crate::access::Tier::of_service(&p.service);
        if crate::upgrade::fresh(&p.category) {
            // 3.78: the same account and code with the new tier's cores and a fresh full period (no leftover days)
            crate::upgrade::fulfil(
                c,
                d.o.target,
                to,
                &d.protocols,
                crate::upgrade::Fresh {
                    days: p.days,
                    gb: p.gb,
                    users: p.conns,
                },
                now(),
            )?
        } else {
            // an upgrade bought before 3.78: the same code, volume and end date, only the tier and its protocols
            txn::upgrade_tier(c, d.o.target, to, &d.vip_protocols)?
        }
    } else if d.o.kind == "renew" && d.o.target > 0 {
        let u = txn::user(c, d.o.target).ok_or("the account to renew is gone")?;
        if !renews_with(&u, &p.service) {
            return Err("a renewal with another tier's plan (that is an upgrade)".into());
        }
        txn::renew_plan(c, d.o.target, p.days, p.gb)?;
        // a plan for more users raises the account to it (a renewal never lowers it)
        c.execute(
            "UPDATE users SET max_conn=?1 WHERE id=?2 AND max_conn>0 AND max_conn<?1",
            rusqlite::params![p.conns, d.o.target],
        )
        .map_err(sqlerr)?;
        txn::promote_trial(c, d.o.target)?;
        // (a trial was given, not bought: its tier is no part of what the plan pays for)
        service_tx(c, d.o.target, &p.service, &d.protocols, u.notes != "trial")?;
        // renewed after the reminder: the promised extra volume (`renew_bonus_pct` of the plan), once
        let k = format!("rbonus:{}", d.o.target);
        let until: i64 = setting_tx(c, &k)?.parse().unwrap_or(0);
        let add = ((p.gb * d.bonus_pct / 100.0) * 2.0).round() / 2.0;
        if until > now() && add > 0.0 {
            c.execute("UPDATE settings SET v='' WHERE k=?1", [&k])
                .map_err(sqlerr)?;
            if txn::gift(c, d.o.target, 0, add)? {
                bonus_gb = add;
            }
        }
        txn::user(c, d.o.target).ok_or("not found")?
    } else if let Some(t) = users_of_tg_tx(c, d.o.tg)?
        .into_iter()
        .find(|u| u.notes == "trial" || u.username.to_uppercase().ends_with("-TEST"))
    {
        // a buyer who still has a free-trial account gets that same account (USER<n>-TEST -> USER<n>)
        let exp = if p.days > 0 {
            now() + p.days * 86400
        } else {
            0
        };
        let lim = if p.gb > 0.0 { t.used_gb() + p.gb } else { 0.0 };
        let note = format!("order #{}", d.o.id);
        c.execute("UPDATE users SET expires_at=?1, limit_gb=?2, max_conn=?3, notes=?4, warned=0, enabled=1, gift_gb=0, gift_days=0 WHERE id=?5",
            rusqlite::params![exp, lim, p.conns, note, t.id]).map_err(sqlerr)?;
        txn::promote_trial(c, t.id)?;
        service_tx(c, t.id, &p.service, &d.protocols, false)?;
        txn::user(c, t.id).ok_or("not found")?
    } else {
        let u = txn::create_user(
            c,
            &d.name,
            p.gb,
            p.days,
            p.conns,
            &d.protocols,
            "",
            &format!("order #{}", d.o.id),
            d.o.tg,
        )?;
        let tier = crate::access::Tier::of_service(&p.service);
        c.execute(
            "UPDATE users SET tier=?1 WHERE id=?2",
            rusqlite::params![tier.as_str(), u.id],
        )
        .map_err(sqlerr)?;
        txn::user(c, u.id).ok_or("not found")?
    };
    // one use of the code for this paid order, taken only while the code is still good; the price was already
    // paid, so the order is delivered either way and the admin is told when it was not
    let mut code_ok = true;
    if d.personal {
        if d.back {
            c.execute(
                "UPDATE settings SET v='' WHERE k=?1",
                [format!("pc_back:{}", d.o.tg)],
            )
            .map_err(sqlerr)?;
        }
    } else if !d.o.deal.code().is_empty() {
        code_ok = crate::deal::spend(c, d.o.deal.code(), now()).map_err(sqlerr)?;
    }
    let bank = bank_tx(c, d.o.tg, user.id)?;
    let referral = if d.o.kind == "upgrade" {
        None
    } else {
        referral_tx(c, d.o.tg, p.gb, &d.refs)?
    };
    // a first-purchase offer is used up by the first purchase
    c.execute(
        "UPDATE bot_users SET offer_pct=0, offer_until=0 WHERE tg_id=?1",
        [d.o.tg],
    )
    .map_err(sqlerr)?;
    let user = txn::user(c, user.id).ok_or("not found")?;
    Ok(Some(Delivered {
        user,
        code_ok,
        bonus_gb,
        bank,
        referral,
    }))
}

pub(super) fn union_list(a: &str, b: &str) -> String {
    let mut v: Vec<&str> = a
        .split(',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .collect();
    for x in b.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()) {
        if !v.contains(&x) {
            v.push(x);
        }
    }
    v.join(",")
}

impl Bot {
    /// Delivers a paid / approved order exactly once. Everything the order changes in the database happens in ONE
    /// `BEGIN IMMEDIATE` transaction: the order flips to `done`, the account is made / renewed / upgraded, the
    /// discount code loses one use, the gifts kept in the bank and the inviter's reward are applied. Any failure
    /// rolls all of it back (the order is then marked `error` for the admins, nothing half done stays). A
    /// rejected or failed order is never delivered.
    pub(super) async fn fulfill(&self, oid: i64) {
        let Some(o) = self.order(oid) else { return };
        if matches!(o.status.as_str(), "done" | "rejected" | "failed") {
            return;
        }
        let tg = o.tg;
        // the plan was deleted after the order was placed: the paid order stays (as an error, in the admin's
        // open orders) and both sides are told, instead of being closed with nothing delivered
        let Some(p) = self.plan(o.plan) else {
            let why = format!(
                "پلن آن (#{}) حذف شده است؛ اشتراک را دستی بسازید یا تمدید کنید",
                o.plan
            );
            return self.not_delivered(&o, &why).await;
        };
        let code = o.deal.code();
        let ctx = Deliver {
            personal: !code.is_empty() && self.is_personal(code),
            back: !code.is_empty() && code == self.back_code(),
            name: match self.cfg_name_for(tg) {
                Some(n) => format!("pick:{}", n),
                None => "auto".to_string(),
            },
            protocols: self.db().service_protocols(&p.service),
            vip_protocols: self.db().service_protocols("vip"),
            bonus_pct: self.num_set("renew_bonus_pct", 0, 100) as f64,
            refs: RefCfg::read(self.db()),
            o,
        };
        let out = match self.db().immediate(|c| deliver_tx(c, &ctx, &p)) {
            Ok(Some(out)) => out,
            // another call delivered it (or it was rejected) meanwhile
            Ok(None) => return,
            Err(e) => return self.not_delivered(&ctx.o, &esc(&e)).await,
        };
        let mut head = match ctx.o.kind.as_str() {
            "upgrade" if crate::upgrade::fresh(&p.category) => {
                "✅ <b>ارتقای شما انجام شد</b>".to_string()
            }
            "upgrade" => "✅ <b>ارتقای شما انجام شد</b>\n▫️ لینک، حجم و تاریخ همان است".into(),
            "renew" => self.tx("txt_renewed"),
            _ => self.tx("txt_bought"),
        };
        if out.bonus_gb > 0.0 {
            head.push_str(&format!(
                "\n🎁 هدیه‌ی تمدید به‌موقع: <b>{}</b>",
                gb_fa(out.bonus_gb)
            ));
        }
        self.resync();
        let (t, kb) = self.delivery(&head, &out.user, &p.name);
        // the payment page is done with: the chat ends on what was bought
        self.close_screen(tg).await;
        self.send(tg, &t, Some(kb)).await;
        if !out.code_ok {
            let t = format!("⚠️ سفارش #{} با کد تخفیف <code>{}</code> پرداخت و تحویل شد، ولی این کد موقع تحویل دیگر معتبر نبود (تمام، حذف یا منقضی شده).", oid, esc(ctx.o.deal.code()));
            self.notify_admins(&t, None).await;
        }
        if let Some((gb, days)) = out.bank {
            let facts = [
                fact("مقدار", &gift_text(days, gb)),
                fact("به اشتراک", &esc(&out.user.username)),
            ];
            let t = page("🎁 پاداش دعوت‌ها اضافه شد", &[&facts.join("\n")]);
            self.send(tg, &t, None).await;
        }
        if let Some(r) = out.referral {
            self.tell_referrer(&r).await;
        }
        self.set_menu(tg).await;
    }

    /// A paid order that could not be delivered stays open for the admins as an error, and both sides hear of it
    async fn not_delivered(&self, o: &Order, why: &str) {
        self.note_write("a failed delivery not marked", "UPDATE orders SET status='error' WHERE id=?1 AND status NOT IN ('done','rejected','failed')", &[&o.id]);
        let t = format!(
            "⚠️ سفارش #{} پرداخت شد ولی تحویل نشد: {}\n👤 <code>{}</code>",
            o.id, why, o.tg
        );
        self.notify_admins(&t, None).await;
        let t = page(
            "✅ پرداخت شما ثبت شد",
            &[
                &fact("سفارش", &ltr(&format!("#{}", o.id))),
                "⏳ ساخت اشتراک کمی طول می‌کشد؛ پشتیبانی پیگیر است.",
            ],
        );
        self.send(o.tg, &t, None).await;
    }

    /// The tier and protocols of an account a plan of `service` was delivered to (see `service_tx`)
    #[cfg(test)]
    pub(super) fn set_service(&self, id: i64, service: &str, upgrade: bool) -> Result<(), String> {
        let add = self.db().service_protocols(service);
        self.db()
            .immediate(|c| service_tx(c, id, service, &add, upgrade))
    }
}
