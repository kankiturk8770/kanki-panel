use super::*;

/// Buttons whose handler may answer the tap with its own alert (a payment check, a missing config, an admin's
/// decision): only these wait for the handler's answer; every other tap is answered the moment it arrives
const ALERTS: &[&str] = &["hw", "cfg", "amp", "tchk", "upg", "upq", "ap", "rj"];

/// Buttons that sell: an old message must not sell while the shop is closed for this customer
const SELLS: &[&str] = &["psv", "pl", "rpl", "pay", "rnw", "rbk", "upg", "upq"];

/// «12:a:v» = the number, then the words after it
fn split(rest: &str) -> (i64, Vec<&str>) {
    let mut it = rest.split(':');
    let id = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    (id, it.collect())
}

impl Bot {
    pub(super) async fn on_callback(&self, q: &Value) {
        let qid = q["id"].as_str().unwrap_or("");
        let data = q["data"].as_str().unwrap_or("");
        let head = data.split(':').next().unwrap_or("");
        if ALERTS.contains(&head) {
            self.on_tap(q, data).await;
        } else {
            // answered at once (the button stops loading), side by side with the work it starts
            tokio::join!(self.answer(qid, "", false), self.on_tap(q, data));
        }
        // every tap gets exactly one answer: the handler's alert, or an empty one
        self.answer(qid, "", false).await;
        self.answered
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(qid);
    }

    async fn on_tap(&self, q: &Value, d: &str) {
        let uid = q["from"]["id"].as_i64().unwrap_or(0);
        let chat = q["message"]["chat"]["id"].as_i64().unwrap_or(uid);
        let private = q["message"]["chat"]["type"]
            .as_str()
            .is_none_or(|t| t == "private");
        // a tap under a message in a group or a channel (or without a sender) is not a customer's: nothing runs
        if uid <= 0 || chat != uid || !private {
            return;
        }
        // a menu button under a message that delivered something (a config, a file, a subscription link) opens the
        // menu as a new message: editing would wipe what the customer got. Other menus are edited in place, and so is
        // the way back from a page the customer opened (only a file or a picture cannot become a text).
        let msg = &q["message"];
        let (d, stays) = if let Some(d) = d.strip_prefix(AS_NEW) {
            (d, true)
        } else if let Some(d) = d.strip_prefix(IN_PLACE) {
            (d, is_media(msg))
        } else {
            (d, opens_page(d) && keeps(msg))
        };
        let mid = if stays {
            0
        } else {
            msg["message_id"].as_i64().unwrap_or(0)
        };
        self.touch(uid, &q["from"], 0);
        if !self.joined(uid).await {
            return self.ask_join(chat).await;
        }
        let qid = q["id"].as_str().unwrap_or("");
        let (head, rest) = d.split_once(':').unwrap_or((d, ""));
        if SELLS.contains(&head) {
            if let Some(why) = self.shut(uid) {
                self.edit(chat, mid, why, self.home_row()).await;
                return;
            }
        }
        let (n, more) = split(rest);
        match head {
            "home" => {
                self.asked(uid);
                self.edit(chat, mid, &self.tx("welcome"), Some(self.home_kb(uid)))
                    .await
            }
            // ---- buying
            "buy" => self.open_shop(uid, chat, mid).await,
            "psv" => {
                let svc = more.first().copied().unwrap_or("");
                self.plans_menu(chat, mid, n, svc).await
            }
            "pl" | "rpl" => {
                let renew = more.first().and_then(|x| x.parse().ok()).unwrap_or(0);
                self.plan_tap(uid, chat, mid, n, renew).await
            }
            "rnw" => self.open_renewal(uid, chat, mid, n, false).await,
            "rbk" => self.open_renewal(uid, chat, mid, n, true).await,
            "upg" => self.upgrade_page(uid, chat, mid, qid, n).await,
            "upq" => {
                let plan = more.first().and_then(|x| x.parse().ok()).unwrap_or(0);
                self.upgrade_tap(uid, qid, n, plan).await
            }
            "disc" => {
                self.ask(uid, Wait::Code);
                let t = "🎟 <b>کد تخفیف</b>\n\n👇 کد خود را بفرستید:";
                self.edit(chat, mid, t, self.home_row()).await
            }
            "pay" => self.pay(uid, chat, mid, rest).await,
            "tchk" => self.ton_tap(uid, qid, n).await,
            "cfgsk" => self.take_name_hint(uid, chat, rest).await,
            "trial" => self.trial_tap(uid, chat, mid).await,
            // ---- the customer's services
            "my" | "renew" => self.services_page(uid, chat, mid, head == "renew").await,
            "acc" => {
                if let Some(u) = self.account(uid, n) {
                    let back = vec![vec![b(&self.bt("back"), &format!("{}my", IN_PLACE))]];
                    self.edit(
                        chat,
                        mid,
                        &self.account_msg(&u),
                        Some(self.acct_kb(&u, back)),
                    )
                    .await
                }
            }
            "cfg" => {
                if let Some(u) = self.account(uid, n) {
                    let code = more.first().copied().unwrap_or("");
                    self.send_configs(chat, qid, &u, code).await;
                }
            }
            // the AmneziaVPN backup: first the platform, then the file
            "amz" => {
                if let Some(u) = self.account(uid, n) {
                    let row = crate::amnezia::PLATFORMS
                        .iter()
                        .map(|p| b(p.2, &format!("amp:{}:{}", u.id, p.0)))
                        .collect();
                    let t = "📦 <b>بکاپ AmneziaVPN</b>\n\n▫️ همه‌ی سرورها در یک فایل\n\n👇 دستگاه خود را انتخاب کنید:";
                    self.send(chat, t, Some(ik(vec![row]))).await;
                }
            }
            "amp" => {
                if let Some(u) = self.account(uid, n) {
                    let to = more.first().copied().unwrap_or("");
                    self.send_amnezia(chat, qid, &u, to).await;
                }
            }
            // ---- help
            "ref" => {
                let (t, kb) = self.ref_page(uid).await;
                self.edit(chat, mid, &t, Some(kb)).await
            }
            "app" => {
                let (t, rows) = self.app_menu(true);
                self.edit(chat, mid, &t, Some(ik(rows))).await
            }
            "app2" => {
                self.send_app_menu(chat).await;
            }
            "apk" => self.send_apk(chat, rest).await,
            "guide" => {
                self.learn_page(chat, mid).await;
            }
            "ed" => {
                self.learn_tap(uid, chat, mid, rest).await;
            }
            "guide1" => {
                if let Some(g) = self.guides().first() {
                    self.send_guide(chat, g).await;
                }
            }
            "gd" => {
                if let Some(g) = self.guide(n) {
                    self.send_guide(chat, &g).await;
                }
            }
            "hw" => {
                if let Some(u) = self.account(uid, n) {
                    self.how_tap(chat, qid, &u, &more).await
                }
            }
            "support" => self.support_page(chat, mid).await,
            // ---- the owner
            "ap" | "rj" if self.admin(uid) => self.review(q, head == "ap", n).await,
            _ if self.admin(uid) => self.admin_tap(uid, chat, mid, head, rest).await,
            // a button of a message from an earlier version: the menu as it is now
            _ => {
                self.edit(chat, 0, &self.tx("txt_menu"), Some(self.home_kb(uid)))
                    .await
            }
        }
    }

    /// «سرویس‌های من و تمدید»: the customer's accounts, two a row: «🟢 sara · ⚡». `renew` (a renewal gift's button): a tap
    /// goes straight to that account's renewal
    pub(super) async fn services_page(&self, uid: i64, chat: i64, mid: i64, renew: bool) {
        let accs = self.db().users_of_tg(uid);
        let back = vec![b(&self.bt("back"), "home")];
        if accs.is_empty() {
            let rows = vec![vec![b(&self.bt("buy"), "buy")], back];
            let t = "👤 <b>سرویس‌های من و تمدید</b>\n\n▫️ هنوز سرویسی ندارید.";
            return self.edit(chat, mid, t, Some(ik(rows))).await;
        }
        let to = if renew { "rnw" } else { "acc" };
        let mut rows = grid(
            accs.iter()
                .map(|u| {
                    let t = format!("{} {} · {}", state_icon(u), u.username, tier_icon(u.tier()));
                    b(&t, &format!("{}:{}", to, u.id))
                })
                .collect(),
            2,
        );
        rows.push(back);
        let t = if renew {
            "🔄 <b>تمدید اشتراک</b>\n\n👇 سرویس خود را انتخاب کنید:"
        } else {
            "👤 <b>سرویس‌های من و تمدید</b>\n\n▫️ مشاهده‌ی حجم و زمان، دریافت لینک و فایل، تمدید و ارتقا\n\n👇 سرویس خود را انتخاب کنید:"
        };
        self.edit(chat, mid, t, Some(ik(rows))).await
    }

    /// «پشتیبانی»: a button that opens the chat; the @id isolated (never «kanki_support@»)
    async fn support_page(&self, chat: i64, mid: i64) {
        let sup = self.db().get("support").trim().to_string();
        let id = if sup.is_empty() {
            "—".into()
        } else {
            ltr(&esc(&sup))
        };
        let mut rows: Kb = vec![];
        if let Some(l) = self.support_link() {
            rows.push(vec![b("🎧 پیام به پشتیبانی", &format!("url:{}", l))]);
        }
        rows.push(vec![b(&self.bt("back"), "home")]);
        let t = page(
            "🎧 پشتیبانی آنلاین",
            &[
                &fact("آیدی", &id),
                "👇 نام اشتراک و مشکل خود را بنویسید تا سریع‌تر راهنمایی شوید.",
            ],
        );
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }
}
