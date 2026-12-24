use super::*;

/// The referral settings
#[derive(Clone, Copy)]
pub(super) struct RefCfg {
    pub(super) pct: f64,
    pub(super) gb: f64,
    pub(super) days: i64,
}

impl RefCfg {
    pub(super) fn read(db: &crate::db::Db) -> RefCfg {
        RefCfg {
            pct: db
                .get("ref_pct")
                .parse::<f64>()
                .unwrap_or(0.0)
                .clamp(0.0, 100.0),
            gb: db
                .get("ref_gb")
                .parse::<f64>()
                .unwrap_or(0.0)
                .clamp(0.0, 1000.0),
            days: db.get("ref_days").parse::<i64>().unwrap_or(0).clamp(0, 365),
        }
    }
}

/// An inviter's reward: who, how much, and the account it went to (None = kept in their bank)
pub(super) struct RefOut {
    pub(super) by: i64,
    pub(super) first: bool,
    pub(super) gb: f64,
    pub(super) days: i64,
    pub(super) account: Option<String>,
}

/// A friend `tg` bought `gb` GB: the inviter gets `pct`% of that volume on every purchase, and on the friend's first
/// one also `gb`/`days` of the settings. Never for an invite of oneself or an invite loop (A invited B and B, A).
pub(super) fn referral_tx(
    c: &rusqlite::Connection,
    tg: i64,
    gb: f64,
    cfg: &RefCfg,
) -> Result<Option<RefOut>, String> {
    use rusqlite::OptionalExtension;
    let row: Option<(i64, i64)> = c
        .query_row(
            "SELECT COALESCE(ref_by,0), COALESCE(ref_rewarded,0) FROM bot_users WHERE tg_id=?1",
            [tg],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(sqlerr)?;
    let Some((by, done)) = row else {
        return Ok(None);
    };
    if by == 0 || by == tg {
        return Ok(None);
    }
    let back: i64 = c
        .query_row(
            "SELECT COALESCE(ref_by,0) FROM bot_users WHERE tg_id=?1",
            [by],
            |r| r.get(0),
        )
        .optional()
        .map_err(sqlerr)?
        .unwrap_or(0);
    if back == tg {
        return Ok(None);
    }
    let mut add_gb = ((gb.max(0.0) * cfg.pct / 100.0) * 2.0).round() / 2.0;
    let mut add_days = 0i64;
    let first = done == 0
        && c.execute(
            "UPDATE bot_users SET ref_rewarded=1 WHERE tg_id=?1 AND COALESCE(ref_rewarded,0)=0",
            [tg],
        )
        .map_err(sqlerr)?
            == 1;
    if first {
        add_gb += cfg.gb;
        add_days += cfg.days;
    }
    if add_gb <= 0.0 && add_days <= 0 {
        return Ok(None);
    }
    c.execute(
        "UPDATE bot_users SET ref_earned_gb=COALESCE(ref_earned_gb,0)+?1 WHERE tg_id=?2",
        rusqlite::params![add_gb, by],
    )
    .map_err(sqlerr)?;
    // the inviter's account that gains from it: an active one, a limited volume first (it can take the GB)
    let target = users_of_tg_tx(c, by)?
        .into_iter()
        .filter(|u| u.active() && u.notes != "trial")
        .max_by_key(|u| (u.limit_gb > 0.0, u.id));
    if let Some(u) = target {
        if crate::db::txn::gift(c, u.id, add_days, add_gb)? {
            return Ok(Some(RefOut {
                by,
                first,
                gb: add_gb,
                days: add_days,
                account: Some(u.username),
            }));
        }
    }
    c.execute(
        "INSERT OR IGNORE INTO bot_users(tg_id,joined) VALUES(?1,?2)",
        rusqlite::params![by, now()],
    )
    .map_err(sqlerr)?;
    c.execute("UPDATE bot_users SET ref_bank_gb=COALESCE(ref_bank_gb,0)+?1, ref_bank_days=COALESCE(ref_bank_days,0)+?2 WHERE tg_id=?3",
        rusqlite::params![add_gb, add_days, by]).map_err(sqlerr)?;
    Ok(Some(RefOut {
        by,
        first,
        gb: add_gb,
        days: add_days,
        account: None,
    }))
}

/// The ready message a customer sends with the invite link (Telegram puts the link above it): what the service is, and what
/// the friend gets
fn invite_text(brand: &str, discount: i64, trial: bool) -> String {
    let mut t = format!(
        "⚡ {}؛ دسترسی آزاد، پایدار و بدون افت سرعت\n\n🔹 اتصال با یک کلیک در اندروید و ویندوز\n🔹 V2Ray و Amnezia برای آیفون و همه‌ی دستگاه‌ها\n🔹 تحویل آنی و خودکار",
        brand
    );
    let mut gifts = vec![];
    if trial {
        gifts.push("تست رایگان".to_string());
    }
    if discount > 0 {
        gifts.push(format!("{}% تخفیف خرید اول", discount));
    }
    if !gifts.is_empty() {
        t.push_str(&format!("\n\n🎁 هدیه‌ی شما: {}", gifts.join(" + ")));
    }
    t.push_str("\n👆 برای شروع، روی لینک بالا بزنید.");
    t
}

impl Bot {
    /// Tells an inviter what their friend's purchase gave them
    pub(super) async fn tell_referrer(&self, r: &RefOut) {
        let what = gift_text(r.days, r.gb);
        let title = if r.first {
            "🎉 دوست شما اولین خرید را انجام داد"
        } else {
            "🎉 دوست شما دوباره خرید کرد"
        };
        let (facts, go) = match &r.account {
            Some(name) => (
                [fact("پاداش", &what), fact("به اشتراک", &esc(name))].join("\n"),
                "ref",
            ),
            None => (
                [
                    fact("پاداش", &what),
                    "▫️ با خرید یا تمدید بعدی به اشتراک شما اضافه می‌شود".to_string(),
                ]
                .join("\n"),
                "buy",
            ),
        };
        self.send(
            r.by,
            &page(title, &[&facts]),
            Some(ik(vec![vec![b(&self.bt(go), go)]])),
        )
        .await;
    }

    /// A new customer from a friend's link: the first-purchase discount, and the friend hears of it
    pub(super) async fn welcome_friend(&self, uid: i64, by: i64, name: &str) {
        let pct: i64 = self.db().get("ref_new_pct").parse().unwrap_or(0);
        if self.give_offer(uid, pct, 7 * 86400) {
            self.send(
                uid,
                &page(
                    "🎁 هدیه‌ی خوش‌آمد",
                    &[&[
                        fact("تخفیف خرید اول", &pct_fa(pct)),
                        fact("اعتبار", "7 روز"),
                    ]
                    .join("\n")],
                ),
                Some(ik(vec![vec![b(&self.bt("buy"), "buy")]])),
            )
            .await;
        }
        let n = if name.trim().is_empty() {
            "یک نفر".to_string()
        } else {
            esc(name.trim())
        };
        self.send(
            by,
            &page(
                "👋 یک دوست با لینک شما آمد",
                &[&[
                    fact("نام", &n),
                    "▫️ با هر خرید او، پاداش شما اضافه می‌شود".to_string(),
                ]
                .join("\n")],
            ),
            None,
        )
        .await;
    }

    /// The invite page: what both sides get, the link with a share button, and how it went so far
    pub(super) async fn ref_page(&self, uid: i64) -> (String, Value) {
        let me = self.my_username().await;
        let db = self.db();
        let (invited, buyers, earned, bank): (i64, i64, f64, f64) = db.with(|c| {
            let invited = c.query_row("SELECT COUNT(*) FROM bot_users WHERE ref_by=?1", [uid], |r| r.get(0)).unwrap_or(0);
            let buyers = c.query_row("SELECT COUNT(*) FROM bot_users WHERE ref_by=?1 AND ref_rewarded=1", [uid], |r| r.get(0)).unwrap_or(0);
            let (e, k) = c.query_row("SELECT COALESCE(ref_earned_gb,0), COALESCE(ref_bank_gb,0) FROM bot_users WHERE tg_id=?1", [uid], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0.0, 0.0));
            (invited, buyers, e, k)
        });
        let (pct, newp) = (
            db.get("ref_pct"),
            db.get("ref_new_pct").parse::<i64>().unwrap_or(0),
        );
        let (gb, days) = (
            db.get("ref_gb").parse::<f64>().unwrap_or(0.0),
            db.get("ref_days").parse::<i64>().unwrap_or(0),
        );
        let mut gives: Vec<String> = vec![];
        if newp > 0 {
            gives.push(format!(
                "🎁 دوست شما: <b>{} تخفیف</b> خرید اول",
                pct_fa(newp)
            ));
        }
        if gb > 0.0 || days > 0 {
            gives.push(format!(
                "🥇 شما، با اولین خرید او: <b>{}</b>",
                gift_text(days, gb)
            ));
        }
        let pf = pct.trim().parse::<f64>().unwrap_or(0.0);
        if pf > 0.0 {
            gives.push(format!(
                "♾ شما، با هر خرید او: <b>{} حجم</b> همان خرید",
                ltr(&format!("{}%", pf))
            ));
        }
        let mut now_ = vec![
            fact("دعوت‌شده", &invited.to_string()),
            fact("خریدار", &buyers.to_string()),
            fact("پاداش گرفته‌شده", &gb_fa((earned * 10.0).round() / 10.0)),
        ];
        if bank > 0.0 {
            now_.push(fact(
                "ذخیره برای خرید بعدی",
                &gb_fa((bank * 10.0).round() / 10.0),
            ));
        }
        let mut t = page("💎 دعوت دوستان", &[&gives.join("\n"), &now_.join("\n")]);
        let mut rows: Kb = vec![];
        if me.is_empty() {
            // Telegram did not say the bot's name yet and none is saved: no broken link, a retry instead
            t.push_str("\n\n⚠️ لینک دعوت چند لحظه‌ی دیگر آماده می‌شود.");
        } else {
            let link = format!("https://t.me/{}?start=ref_{}", me, uid);
            t.push_str(&format!(
                "\n\n🔗 <b>لینک دعوت شما</b> (برای کپی، یک بار لمس کنید)\n{}",
                ltr(&format!("<code>{}</code>", esc(&link)))
            ));
            let share = format!(
                "https://t.me/share/url?url={}&text={}",
                url_enc(&link),
                url_enc(&invite_text(&brand_raw(db), newp, db.on("trial_on")))
            );
            rows.push(vec![b("📋 کپی لینک دعوت", &format!("copy:{}", link))]);
            rows.push(vec![b("📤 ارسال برای دوستان", &format!("url:{}", share))]);
        }
        rows.push(vec![b(&self.bt("back"), "home")]);
        (t, ik(rows))
    }
}
