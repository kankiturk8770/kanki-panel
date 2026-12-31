//! «🎁 تست رایگان»: one trial a person, of the kind they choose: the Kanki app (an account with its login code), V2Ray, or
//! Amnezia and WireGuard, each with a size of its own. While it runs its kind may be changed: the same account in the new
//! kind's size, what was used and the time that passed counted, so a phone the first kind does not fit costs nobody their
//! trial and nobody gets the bigger size on the smaller kind.
use super::*;
use crate::access::Tier;
use crate::db::TRIAL_KEEP_SECS;

/// The kinds of a trial in the order they are offered: the tier, the setting that has it on, and what it is
pub(super) const TRIAL_WAYS: &[(Tier, &str, &str)] = &[
    (
        Tier::Vip,
        "trial_vip",
        "⚡ اتصال با یک کلیک؛ فقط کد را وارد می‌کنید\n📱 اندروید · ویندوز",
    ),
    (
        Tier::Basic,
        "trial_basic",
        "🌐 لینک اشتراک پرسرعت برای وب‌گردی، یوتیوب و اینستاگرام\n📱 آیفون · اندروید · ویندوز",
    ),
    (
        Tier::Pro,
        "trial_pro",
        "🛡️ یک فایل آماده؛ پایدار و ضدقطعی، مناسب گیم\n📱 آیفون · اندروید · ویندوز",
    ),
];

/// A trial that moved less than this was not really tried (an app that could not connect moves a little too): another kind
/// then starts with all of its time. What was moved stays counted, so this cannot be had again and again.
const UNTRIED_BYTES: i64 = 10 << 20;

/// The offer comes when this part of the volume is used …
const OFFER_USED: f64 = 0.8;
/// … or when the last sixth of the time runs, at most this long before the end
const OFFER_LAST_SECS: i64 = 12 * 3600;

/// Once (4.6.7): the trial starts again for everybody, those who had one too. The one size there was stays the size of what
/// that trial was, V2Ray and Amnezia / WireGuard; the Kanki app has its own. A trial of the old kind (both in one account)
/// that still runs keeps both to its end, as an account from before the strict tiers.
pub(crate) fn migrate(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    const DONE: &str = "mig_467_trials";
    let done: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE k=?1)",
        [DONE],
        |r| r.get(0),
    )?;
    if done {
        return Ok(());
    }
    let tx = c.unchecked_transaction()?;
    tx.execute("UPDATE bot_users SET trial_used=0 WHERE trial_used<>0", [])?;
    for tier in ["basic", "pro"] {
        // («trial_mb» → «trial_basic_mb»)
        tx.execute(
            "INSERT OR REPLACE INTO settings(k,v) SELECT 'trial_' || ?1 || substr(k,6), v FROM settings WHERE k IN ('trial_mb','trial_hours') AND TRIM(v)<>''",
            [tier],
        )?;
    }
    // (the offer lasts longer now; a longer time that was set stays)
    tx.execute(
        "DELETE FROM settings WHERE k IN ('trial_mb','trial_hours') OR (k='trial_offer_hours' AND CAST(v AS INTEGER)<48)",
        [],
    )?;
    tx.execute(
        "UPDATE users SET strict=0 WHERE notes='trial' AND tier<>'vip'",
        [],
    )?;
    tx.execute("INSERT INTO settings(k,v) VALUES(?1,'1')", [DONE])?;
    tx.commit()
}

/// Where a person stands with the free trial
pub(super) enum Trial {
    /// nobody gets one now: switched off, or no kind has a server
    Off,
    Open,
    Running(Box<User>),
    /// they had theirs
    Over,
}

/// Whether a trial is near enough to its end for the offer
fn ending(u: &User, t: i64) -> bool {
    let last = ((u.expires_at - u.created_at) / 6).clamp(0, OFFER_LAST_SECS);
    !u.active()
        || (u.limit_gb > 0.0 && u.used_gb() >= u.limit_gb * OFFER_USED)
        || (u.expires_at > 0 && u.expires_at - t <= last)
}

/// A trial's size: megabytes and hours
pub(super) type Size = (i64, i64);

/// «📦 500 مگابایت · 2 ساعت»
fn size_line((mb, hours): Size) -> String {
    format!("📦 {} · {}", mb_fa(mb), hours_fa(hours))
}

/// When the running trial `u` started and ends as a kind of this size (None = nothing of that kind is left for it)
fn as_kind(u: &User, (mb, hours): Size, t: i64) -> Option<(i64, i64)> {
    let start = if u.used_bytes < UNTRIED_BYTES {
        t
    } else {
        u.created_at
    };
    let end = start + hours * 3600;
    (end > t && u.used_bytes < mb << 20).then_some((start, end))
}

impl Bot {
    /// The kinds a trial can be now: switched on by the owner, and some server takes new accounts of the tier
    pub(super) fn trial_ways(&self) -> Vec<Tier> {
        TRIAL_WAYS
            .iter()
            .filter(|w| self.db().on(w.1) && crate::api::tier_open(&self.app, w.0))
            .map(|w| w.0)
            .collect()
    }

    /// The size of one kind: enough to see the speed and the ping, not enough to live on
    pub(super) fn trial_size(&self, of: Tier) -> Size {
        let n =
            |what: &str, lo, hi| self.num_set(&format!("trial_{}_{}", of.as_str(), what), lo, hi);
        (n("mb", 10, 10_240), n("hours", 1, 720))
    }

    /// One free trial per Telegram account, for everyone (admins too): a flag in bot_users, or an existing trial account.
    /// The flag stays after the finished trial is deleted, so it cannot be taken again.
    pub(super) fn trial_of(&self, uid: i64) -> Trial {
        let mine = self
            .db()
            .users_of_tg(uid)
            .into_iter()
            .find(|u| u.notes == "trial");
        match mine {
            Some(u) if u.active() => return Trial::Running(Box::new(u)),
            Some(_) => return Trial::Over,
            None => {}
        }
        let used = self.db().rows(
            "SELECT COALESCE(trial_used,0) FROM bot_users WHERE tg_id=?1",
            [uid],
            |r| r.get::<_, i64>(0),
        );
        match used {
            Ok(v) if v.first().is_none_or(|x| *x == 0) => {
                if self.db().on("trial_on") && !self.trial_ways().is_empty() {
                    Trial::Open
                } else {
                    Trial::Off
                }
            }
            Ok(_) => Trial::Over,
            // a trial that cannot be read is not «no trial»
            Err(e) => {
                eprintln!("bot: the trial of {} was not read: {}", uid, e);
                Trial::Off
            }
        }
    }

    /// For the mini app: can this customer still get the free trial?
    pub(crate) fn trial_open(&self, uid: i64) -> bool {
        matches!(self.trial_of(uid), Trial::Open)
    }

    /// «🎁 تست رایگان»: the kinds to choose from, or how it stands with the trial this customer has or had; true when they
    /// got the page
    pub(crate) async fn trial_home(&self, uid: i64, chat: i64, mid: i64) -> bool {
        let title = "🎁 تست رایگان";
        let go = |to: Tier, text: &str| vec![b(text, &format!("try:{}", to.as_str()))];
        let buy = vec![b(&self.bt("buy"), "buy")];
        let (t, mut rows): (String, Kb) = match self.trial_of(uid) {
            Trial::Open => {
                let ways = self.trial_ways();
                let mut parts = vec![self.tx("txt_trial"), fact("کاربر همزمان", "1")];
                for (to, _, what) in TRIAL_WAYS.iter().filter(|w| ways.contains(&w.0)) {
                    let size = size_line(self.trial_size(*to));
                    parts.push(format!("<b>{}</b>\n{}\n{}", tier_name(*to), size, what));
                }
                parts.push("👇 یکی را انتخاب کنید؛ هر نفر یک تست:".into());
                let rows = ways
                    .iter()
                    .map(|to| go(*to, &format!("{} تست {}", tier_icon(*to), ltr(to.label()))))
                    .collect();
                (parts.join("\n\n"), rows)
            }
            Trial::Running(u) => {
                let facts = [
                    fact("نوع تست", &tier_name(u.tier())),
                    fact("حجم باقی‌مانده", &left_volume(&u)),
                    fact("زمان باقی‌مانده", &left_hours(&u)),
                ]
                .join("\n");
                let mut rows: Kb = vec![go(u.tier(), "🔑 مشخصات اتصال من")];
                let mut change = vec![];
                for to in self.trial_ways().into_iter().filter(|t| *t != u.tier()) {
                    let size = self.trial_size(to);
                    if as_kind(&u, size, now()).is_some() {
                        rows.push(go(to, &format!("🔄 تغییر به {}", ltr(to.label()))));
                        change.push(format!("<b>{}</b>\n{}", tier_name(to), size_line(size)));
                    }
                }
                if !change.is_empty() {
                    let how = "🔄 نوع تست را می‌توانید عوض کنید. حجم و زمان، مال همان نوع می‌شود و مصرف شما حساب می‌ماند:";
                    change.insert(0, how.into());
                }
                rows.push(buy);
                let change = change.join("\n\n");
                (page("🎁 تست شما فعال است", &[&facts, &change]), rows)
            }
            Trial::Over => {
                let offer = match self.offer(uid).0 {
                    0 => String::new(),
                    n => format!("🎁 تخفیف خرید شما: <b>{}</b>", pct_fa(n)),
                };
                let why = "▫️ شما قبلاً تست خود را گرفته‌اید؛ هر نفر یک تست.";
                let t = page(title, &[why, &offer, "👇 برای ادامه، یک پلن انتخاب کنید:"]);
                (t, vec![buy])
            }
            Trial::Off => (page(title, &["▫️ الان فعال نیست."]), vec![buy]),
        };
        rows.push(vec![b(&self.bt("back"), "home")]);
        self.edit_ok(chat, mid, &t, Some(ik(rows))).await
    }

    /// `try:<tier>`: a kind was chosen. The first time the name is asked (when there is none) and the account made; with a
    /// running trial, its message again or its kind changed.
    pub(super) async fn trial_tap(&self, uid: i64, chat: i64, mid: i64, to: Tier) {
        match self.trial_of(uid) {
            Trial::Running(u) if u.tier() == to => {
                let (t, kb) = self.trial_delivery(&u);
                self.edit(chat, mid, &t, Some(kb)).await
            }
            // (an old button of a kind that is off now: the page as it is)
            Trial::Running(_) | Trial::Open if !self.trial_ways().contains(&to) => {
                self.trial_home(uid, chat, mid).await;
            }
            Trial::Running(u) => self.trial_change(uid, chat, mid, u.id, to).await,
            Trial::Open if self.needs_name(uid) => {
                self.ask_name(uid, chat, mid, Next::Trial(Some(to))).await
            }
            Trial::Open => {
                self.trial_new(uid, chat, mid, to).await;
            }
            Trial::Over | Trial::Off => {
                self.trial_home(uid, chat, mid).await;
            }
        }
    }

    /// The running trial `id` of `uid` as another kind: the same account and code in that kind's size (`as_kind`)
    async fn trial_change(&self, uid: i64, chat: i64, mid: i64, id: i64, to: Tier) {
        let protos = self.db().service_protocols(to.as_str());
        let size = self.trial_size(to);
        let changed = self.db().immediate(|c| {
            let mine = crate::db::txn::user(c, id)
                .filter(|u| u.notes == "trial" && u.tg_id == uid && u.active());
            let Some((start, end)) = mine.and_then(|u| as_kind(&u, size, now())) else {
                return Ok(None);
            };
            c.execute(
                "UPDATE users SET limit_gb=?1, created_at=?2, expires_at=?3 WHERE id=?4",
                rusqlite::params![size.0 as f64 / 1024.0, start, end, id],
            )
            .map_err(sqlerr)?;
            service_tx(c, id, to.as_str(), &protos, false)?;
            Ok(crate::db::txn::user(c, id))
        });
        match changed {
            Ok(Some(u)) => {
                self.resync();
                let (t, kb) = self.trial_delivery(&u);
                self.edit(chat, mid, &t, Some(kb)).await
            }
            Ok(None) => {
                self.trial_home(uid, chat, mid).await;
            }
            Err(e) => {
                eprintln!(
                    "bot: the trial {} did not become {}: {}",
                    id,
                    to.as_str(),
                    e
                );
                let t = "⚠️ <b>نوع تست عوض نشد</b>\n\n▫️ چند دقیقه بعد دوباره امتحان کنید.";
                let kb = ik(vec![vec![b(&self.bt("back"), "trial")]]);
                self.edit(chat, mid, t, Some(kb)).await
            }
        }
    }

    /// A new trial of the kind `to`; true when the customer got it in the chat (when the bot cannot message them the trial is
    /// not used up)
    pub(super) async fn trial_new(&self, uid: i64, chat: i64, mid: i64, to: Tier) -> bool {
        let (mb, hours) = self.trial_size(to);
        let name = match self.cfg_name_for(uid) {
            Some(n) => format!("pick:{}", n),
            None => "auto-test".to_string(),
        };
        let protos = self.db().service_protocols(to.as_str());
        // the claim and the account in ONE transaction: a double tap (or two messages at once) gets one trial, and a
        // failed account leaves the trial unclaimed
        let made = self.db().immediate(|c| {
            c.execute(
                "INSERT OR IGNORE INTO bot_users(tg_id,joined) VALUES(?1,?2)",
                rusqlite::params![uid, now()],
            )
            .map_err(sqlerr)?;
            let claimed = c
                .execute(
                    "UPDATE bot_users SET trial_used=1 WHERE tg_id=?1 AND COALESCE(trial_used,0)=0",
                    [uid],
                )
                .map_err(sqlerr)?;
            if claimed != 1 || users_of_tg_tx(c, uid)?.iter().any(|u| u.notes == "trial") {
                return Ok(None);
            }
            let gb = mb as f64 / 1024.0;
            let u = crate::db::txn::create_user(c, &name, gb, 1, 1, &protos, "", "trial", uid)?;
            c.execute(
                "UPDATE users SET expires_at=?1, tier=?2 WHERE id=?3",
                rusqlite::params![now() + hours * 3600, to.as_str(), u.id],
            )
            .map_err(sqlerr)?;
            crate::db::txn::user(c, u.id)
                .map(Some)
                .ok_or_else(|| "not found".to_string())
        });
        let u = match made {
            Ok(Some(u)) => u,
            // another tap was first, and its account is on the way: nothing is written over it
            Ok(None) if matches!(self.trial_of(uid), Trial::Running(_)) => return false,
            Ok(None) => {
                self.trial_home(uid, chat, mid).await;
                return false;
            }
            Err(e) => {
                // rolled back: nothing was created and the trial is still theirs
                self.notify_admins(&format!("⚠️ خطای ساخت تست: <code>{}</code>", esc(&e)), None)
                    .await;
                let t = "⚠️ <b>تست ساخته نشد</b>\n\n▫️ چند دقیقه بعد دوباره امتحان کنید.";
                self.edit(chat, mid, t, self.home_row()).await;
                return false;
            }
        };
        self.resync();
        let (t, kb) = self.trial_delivery(&u);
        if self.edit_ok(chat, mid, &t, Some(kb)).await {
            self.set_menu(uid).await;
            return true;
        }
        // the customer never got it (the bot cannot message them): the account goes and the trial stays theirs
        if let Err(e) = crate::api::delete_user(&self.app, u.id) {
            eprintln!("bot: the undelivered trial {} was not removed: {}", u.id, e);
            return false;
        }
        self.note_write(
            "an undelivered trial is still marked used",
            "UPDATE bot_users SET trial_used=0 WHERE tg_id=?1",
            &[&uid],
        );
        self.resync();
        false
    }

    /// The owner lets everybody have a trial again: how many had one
    pub(super) async fn trials_anew(&self) -> Result<usize, String> {
        let n = self
            .db()
            .exec("UPDATE bot_users SET trial_used=0 WHERE trial_used<>0", &[])?;
        // (one that is over and still kept would stand in the way of the new one)
        self.drop_trials(0).await;
        Ok(n)
    }

    /// Free trials that are over are deleted some days later (their number goes to the next new customer). Until then the
    /// app says that it ended, and a purchase makes this same account, with its code, the bought one.
    pub(super) async fn clean_trials(&self) {
        self.drop_trials(TRIAL_KEEP_SECS).await
    }

    /// The owner of each already got the offer near its end (`trial_hook`); one who did not gets it now
    async fn drop_trials(&self, keep: i64) {
        let done = self.db().finished_trials(keep);
        for u in &done {
            if let Err(e) = crate::api::delete_user(&self.app, u.id) {
                eprintln!("bot: finished trial {} not removed: {}", u.id, e);
                continue;
            }
            if u.tg_id != 0 && u.warned & 16 == 0 {
                self.trial_offer_msg(u.tg_id, true).await;
            }
        }
        if !done.is_empty() {
            sync::sync_all(&self.app).await;
        }
    }

    /// A trial near its end (`ending`): the customer knows the speed now, so the first-purchase offer comes, once
    /// (`trial_offer_pct` for `trial_offer_hours`, code TEST15)
    pub(super) async fn trial_hook(&self) {
        let t = now();
        for u in self
            .db()
            .users()
            .into_iter()
            .filter(|u| u.notes == "trial" && u.tg_id != 0 && u.warned & 16 == 0)
            .filter(|u| ending(u, t))
        {
            // the flag first: a message that cannot be marked as sent would go again every round
            if self.note_write(
                "the trial offer not marked",
                "UPDATE users SET warned=warned|16 WHERE id=?1",
                &[&u.id],
            ) {
                self.trial_offer_msg(u.tg_id, !u.active()).await;
            }
        }
    }

    /// The trial's offer: the discount (given now when the customer has none) with its code, and the invite gift
    async fn trial_offer_msg(&self, tg: i64, over: bool) {
        let pct = self.num_set("trial_offer_pct", 0, 90);
        let hours = self.num_set("trial_offer_hours", 1, 720);
        self.give_offer(tg, pct, hours * 3600);
        let got = self.offer(tg).0;
        let head = if over {
            "⏳ تست رایگان شما تمام شد"
        } else {
            "⏳ تست رایگان شما رو به پایان است"
        };
        let (deal, end, go) = if got > 0 {
            let facts = [
                fact("تخفیف خرید", &pct_fa(got)),
                fact("مهلت", &hours_fa(hours)),
                fact("کد", &format!("<code>{}</code>", self.test_code())),
            ];
            (
                facts.join("\n"),
                "✅ تخفیف خودش حساب می‌شود.",
                format!("🛒 خرید با {} تخفیف", pct_fa(got)),
            )
        } else {
            // already bought (or no discount is given): only the way to the shop
            (
                String::new(),
                "👇 برای ادامه، یک پلن انتخاب کنید:",
                self.bt("buy"),
            )
        };
        let mut rows: Kb = vec![vec![b(&go, "buy")]];
        let gift = RefCfg::read(self.db());
        let gift = gift_text(gift.days, gift.gb);
        let invite = if gift.is_empty() || self.db().on("hide_ref") {
            String::new()
        } else {
            rows.push(vec![b(&self.bt("ref"), "ref")]);
            format!("🤝 با اولین خرید هر دوستتان، <b>{}</b> هدیه بگیرید.", gift)
        };
        self.send(tg, &page(head, &[&deal, end, &invite]), Some(ik(rows)))
            .await;
    }
}
