use super::*;

impl Bot {
    /// TON and Stars orders nobody paid for a day are over
    pub(super) fn expire_waiting(&self, t: i64) {
        self.note_write(
            "old unpaid orders not closed",
            "UPDATE orders SET status='expired' WHERE status='waiting' AND created<?1",
            &[&(t - 86_400)],
        );
    }

    /// Drops started purchases nobody touched for a day
    pub(super) fn prune_pend(&self, t: i64) {
        self.pend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, p| t - p.at < PEND_TTL);
    }

    /// Keeping customers, once per account and period (`warned` bits; a renewal or a gift clears them):
    /// 2 = the renewal reminder, 48 hours before the end or at 85% of the volume, with `renew_bonus_pct`% extra
    /// volume when renewed now; 4 = the end; 8 = the win-back, 5 days after the end with nothing renewed: the
    /// BACK20 code for `back_hours`.
    pub(super) async fn retention(&self, t: i64) {
        // offers that ran out (the renewal bonus of an account, a win-back of a customer): their rows go
        if let Err(e) = self.db().exec("DELETE FROM settings WHERE (k LIKE 'rbonus:%' OR k LIKE 'pc_back:%') AND CAST(v AS INTEGER)<?1", &[&t]) {
            eprintln!("bot: old renewal offers not removed: {}", e);
        }
        // an account the admin switched off is not reminded or courted
        let users: Vec<User> = self
            .db()
            .users()
            .into_iter()
            .filter(|u| u.tg_id != 0 && u.notes != "trial" && u.enabled)
            .collect();
        let pace = || tokio::time::sleep(std::time::Duration::from_millis(60));
        for u in &users {
            let mut flag = u.warned;
            // the flag first: a message that cannot be marked as sent would go again every round
            let mark = |flag: i64| {
                self.note_write(
                    "a retention message not marked",
                    "UPDATE users SET warned=?1 WHERE id=?2",
                    &[&flag, &u.id],
                )
            };
            let renew = |id: i64, label: &str| vec![vec![b(label, &format!("rnw:{}", id))]];
            if u.active() {
                let near_end = u.expires_at > 0 && u.expires_at - t < 48 * 3600;
                let near_full = u.limit_gb > 0.0 && u.used_gb() >= u.limit_gb * 0.85;
                if (near_end || near_full) && flag & 2 == 0 {
                    flag |= 2 | 1;
                    if !mark(flag) {
                        continue;
                    }
                    let pct = self.num_set("renew_bonus_pct", 0, 100);
                    // the extra volume waits for a renewal until a day after the end
                    let until = if u.expires_at > 0 {
                        u.expires_at.max(t) + 86400
                    } else {
                        t + 3 * 86400
                    };
                    if pct > 0 {
                        self.db()
                            .set(&format!("rbonus:{}", u.id), &until.to_string());
                    }
                    let gift = if pct > 0 {
                        format!("🎁 هدیه‌ی تمدید تا قبل از پایان: <b>{} حجم</b>", pct_fa(pct))
                    } else {
                        String::new()
                    };
                    let msg = page(
                        "⏳ اشتراک شما رو به پایان است",
                        &[&self.left_facts(u), &gift],
                    );
                    self.send(u.tg_id, &msg, Some(ik(renew(u.id, &self.bt("renew_this")))))
                        .await;
                    pace().await;
                }
                continue;
            }
            if flag & 4 == 0 {
                flag |= 4;
                if mark(flag) {
                    self.send(
                        u.tg_id,
                        &page(
                            "⛔️ اشتراک شما تمام شد",
                            &[
                                &fact("اشتراک", &esc(&u.username)),
                                "👇 برای اتصال دوباره، تمدید کنید:",
                            ],
                        ),
                        Some(ik(renew(u.id, &self.bt("renew_this")))),
                    )
                    .await;
                    pace().await;
                }
                continue;
            }
            // the win-back: ended 5 days ago (not long before: an old account is left alone), nothing renewed,
            // no other working account
            let ended =
                u.expires_at > 0 && t - u.expires_at >= 5 * 86400 && t - u.expires_at < 30 * 86400;
            let others = users
                .iter()
                .any(|x| x.tg_id == u.tg_id && x.id != u.id && x.active());
            if ended && flag & 8 == 0 && !others {
                flag |= 8;
                if !mark(flag) {
                    continue;
                }
                let (pct, hours) = (
                    self.num_set("back_pct", 0, 90),
                    self.num_set("back_hours", 1, 720),
                );
                if pct <= 0 {
                    continue;
                }
                self.db().set(
                    &format!("pc_back:{}", u.tg_id),
                    &(t + hours * 3600).to_string(),
                );
                let msg = page(
                    "💙 دلتنگ شما هستیم",
                    &[&[
                        fact("اشتراک", &esc(&u.username)),
                        fact("تخفیف تمدید", &pct_fa(pct)),
                        fact("اعتبار", &format!("{} ساعت", hours)),
                        fact("کد", &format!("<code>{}</code>", self.back_code())),
                    ]
                    .join("\n")],
                );
                self.send(
                    u.tg_id,
                    &msg,
                    Some(ik(vec![vec![b(
                        &format!("🔄 تمدید با {} تخفیف", pct_fa(pct)),
                        &format!("rbk:{}", u.id),
                    )]])),
                )
                .await;
                pace().await;
            }
        }
    }

    pub(super) async fn background(self: Arc<Self>) {
        let mut tick: u64 = 0;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            if crate::migrate::frozen() {
                continue;
            }
            tick += 1;
            // the bot is alive when Telegram accepts its token and the polling is not refused: a long poll
            // that a network on the way cuts while nobody writes must not make it look offline
            if !self.db().on("bot_paused") {
                let refused = {
                    let e = self.db().get("bot_poll_error");
                    e.contains("Conflict")
                        || e.contains("Unauthorized")
                        || e.contains("Not Found")
                        || e.contains("webhook")
                };
                if !refused && self.call_res("getMe", json!({})).await.is_ok() {
                    self.app
                        .bot_alive
                        .store(now(), std::sync::atomic::Ordering::Relaxed);
                }
            }
            // another panel polls this bot (Telegram answered 409): the admins are told, at most every 6 hours
            let conflict: i64 = self.db().get("bot_conflict").parse().unwrap_or(0);
            let told: i64 = self.db().get("bot_conflict_told").parse().unwrap_or(0);
            if now() - conflict < 300 && now() - told > 6 * 3600 {
                self.db().set("bot_conflict_told", &now().to_string());
                self.notify_admins("⚠️ <b>این ربات در جای دیگری هم روشن است</b>\n\n▫️ مثلاً پنل روی سرور قبلی\n▫️ مشتری‌ها دو جواب می‌گیرند\n\n👇 روی سرور قبلی اجرا کنید:\n<code>systemctl disable --now kanki-panel</code>", None).await;
            }
            self.expire_waiting(now());
            self.prune_pend(now());
            self.trial_hook().await;
            self.clean_trials().await;
            self.tell_gifts().await;
            self.tell_awg_news().await;
            self.tell_notices().await;
            // keeping customers (every 5 minutes): one renewal reminder per period, the end, and the win-back
            if tick.is_multiple_of(5) && self.db().on("warn_on") {
                self.retention(now()).await;
            }
        }
    }
}
