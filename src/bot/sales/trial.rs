use super::*;

impl Bot {
    /// For the mini app: can this customer still get the free trial?
    pub(crate) fn trial_open(&self, uid: i64) -> bool {
        self.db().on("trial_on") && !self.trial_taken(uid)
    }

    /// «تست رایگان»: the name first, when the customer has none
    pub(super) async fn trial_tap(&self, uid: i64, chat: i64, mid: i64) {
        if self.trial_open(uid) && self.needs_name(uid) {
            return self.ask_name(uid, chat, mid, Next::Trial).await;
        }
        self.trial(uid, chat, mid).await;
    }

    /// One free trial per Telegram user, for everyone (admins too): a flag in bot_users, or an existing trial account.
    /// The flag stays after the finished trial is deleted, so it cannot be taken again.
    pub(super) fn trial_taken(&self, uid: i64) -> bool {
        let used: i64 = self.db().with(|c| {
            c.query_row(
                "SELECT trial_used FROM bot_users WHERE tg_id=?1",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0)
        });
        used == 1
            || self
                .db()
                .users_of_tg(uid)
                .iter()
                .any(|u| u.notes == "trial")
    }

    /// The free trial; true when the customer got the new account in the chat (when the bot cannot message them the trial
    /// is not used up)
    pub(crate) async fn trial(&self, uid: i64, chat: i64, mid: i64) -> bool {
        let back = Some(ik(vec![
            vec![b(&self.bt("buy"), "buy")],
            vec![b(&self.bt("back"), "home")],
        ]));
        if !self.db().on("trial_on") {
            self.edit(chat, mid, "🎁 <b>تست رایگان</b>\n\n▫️ الان فعال نیست.", back)
                .await;
            return false;
        }
        let again = "🎁 <b>تست رایگان</b>\n\n▫️ شما قبلاً تست خود را گرفته‌اید.";
        if self.trial_taken(uid) {
            self.edit(chat, mid, again, back).await;
            return false;
        }
        // small and short: enough to see the speed and the ping, not enough to live on
        let mb = self.num_set("trial_mb", 10, 10240);
        let hours = self.num_set("trial_hours", 1, 720);
        let name = match self.cfg_name_for(uid) {
            Some(n) => format!("pick:{}", n),
            None => "auto-test".to_string(),
        };
        // both services in one account (V2Ray + AmneziaWG / WireGuard), to see which one suits
        let protos = format!(
            "{},{}",
            self.db().service_protocols("basic"),
            self.db().service_protocols("pro")
        );
        // the claim and the account in ONE transaction: a double tap (or the bot and the mini app at once) gets
        // one trial, and a failed account leaves the trial unclaimed
        let made = self.db().immediate(|c| {
            c.execute(
                "INSERT OR IGNORE INTO bot_users(tg_id,joined) VALUES(?1,?2)",
                rusqlite::params![uid, now()],
            )
            .map_err(sqlerr)?;
            if c.execute(
                "UPDATE bot_users SET trial_used=1 WHERE tg_id=?1 AND COALESCE(trial_used,0)=0",
                [uid],
            )
            .map_err(sqlerr)?
                != 1
            {
                return Ok(None);
            }
            if users_of_tg_tx(c, uid)?.iter().any(|u| u.notes == "trial") {
                return Ok(None);
            }
            let u = crate::db::txn::create_user(
                c,
                &name,
                mb as f64 / 1024.0,
                1,
                1,
                &protos,
                "",
                "trial",
                uid,
            )?;
            c.execute(
                "UPDATE users SET expires_at=?1 WHERE id=?2",
                rusqlite::params![now() + hours * 3600, u.id],
            )
            .map_err(sqlerr)?;
            crate::db::txn::user(c, u.id)
                .map(Some)
                .ok_or_else(|| "not found".to_string())
        });
        let made = match made {
            Ok(Some(u)) => Ok(u),
            Ok(None) => {
                self.edit(chat, mid, again, back).await;
                return false;
            }
            Err(e) => Err(e),
        };
        match made {
            Ok(u) => {
                self.resync();
                let (t, kb) = self.trial_delivery(&u, mb, hours);
                if self.edit_ok(chat, mid, &t, Some(kb)).await {
                    self.set_menu(uid).await;
                    return true;
                }
                // the customer never got it (the bot cannot message them): the account goes and the trial stays theirs
                if let Err(e) = crate::api::delete_user(&self.app, u.id) {
                    eprintln!("bot: the undelivered trial {} was not removed: {}", u.id, e);
                    return false;
                }
                if let Err(e) = self
                    .db()
                    .exec("UPDATE bot_users SET trial_used=0 WHERE tg_id=?1", &[&uid])
                {
                    eprintln!("bot: the trial of {} is still marked used: {}", uid, e);
                }
                self.resync();
                false
            }
            Err(e) => {
                // rolled back: nothing was created and the trial is still theirs
                self.notify_admins(&format!("⚠️ خطای ساخت تست: <code>{}</code>", esc(&e)), None)
                    .await;
                self.edit(
                    chat,
                    mid,
                    "⚠️ <b>تست ساخته نشد</b>\n\n▫️ چند دقیقه بعد دوباره امتحان کنید.",
                    back,
                )
                .await;
                false
            }
        }
    }

    /// Free trials that are over are deleted (their number goes to the next new customer). The owner already got
    /// the offer when the trial ran out or near its end (`trial_hook`); one who did not gets it now.
    pub(super) async fn clean_trials(&self) {
        let done = self.db().finished_trials();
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

    /// The moment a trial is used up (its volume) or two hours in, whichever comes first: the customer has just
    /// seen the speed, so the first-purchase offer comes now (`trial_offer_pct` for `trial_offer_hours`, code TEST15)
    pub(super) async fn trial_hook(&self) {
        let t = now();
        for u in self
            .db()
            .users()
            .into_iter()
            .filter(|u| u.notes == "trial" && u.tg_id != 0 && u.warned & 16 == 0)
        {
            let used_up = u.limit_gb > 0.0 && u.used_gb() >= u.limit_gb;
            if !used_up && t - u.created_at < 2 * 3600 && !u.expired() {
                continue;
            }
            // the flag first: a message that cannot be marked as sent would go again every round
            if !self.note_write(
                "the trial offer not marked",
                "UPDATE users SET warned=warned|16 WHERE id=?1",
                &[&u.id],
            ) {
                continue;
            }
            self.trial_offer_msg(u.tg_id, used_up || u.expired()).await;
        }
    }

    /// The trial's offer: the discount (given now when the customer has none), its code and two buttons
    pub(super) async fn trial_offer_msg(&self, tg: i64, over: bool) {
        let pct = self.num_set("trial_offer_pct", 0, 90);
        let hours = self.num_set("trial_offer_hours", 1, 720);
        self.give_offer(tg, pct, hours * 3600);
        let got = self.offer(tg).0;
        let head = if over {
            "⏳ تست رایگان شما تمام شد"
        } else {
            "⏳ تست رایگان شما رو به پایان است"
        };
        if got <= 0 {
            // already bought: no offer, only the way to the shop
            self.send(
                tg,
                &page(head, &["👇 برای ادامه، یک پلن انتخاب کنید:"]),
                Some(ik(vec![vec![b(&self.bt("buy"), "buy")]])),
            )
            .await;
            return;
        }
        let t = page(
            head,
            &[
                &[
                    fact("تخفیف خرید", &pct_fa(got)),
                    fact("اعتبار", &format!("{} ساعت", hours)),
                    fact("کد", &format!("<code>{}</code>", self.test_code())),
                ]
                .join("\n"),
                "✅ تخفیف خودش حساب می‌شود.",
            ],
        );
        self.send(
            tg,
            &t,
            Some(ik(vec![vec![b(
                &format!("🛒 خرید با {} تخفیف", pct_fa(got)),
                "buy",
            )]])),
        )
        .await;
    }
}
