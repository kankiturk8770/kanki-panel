use super::*;

impl Bot {
    pub(super) async fn on_message(&self, m: &Value) {
        let uid = m["from"]["id"].as_i64().unwrap_or(0);
        let chat = m["chat"]["id"].as_i64().unwrap_or(uid);
        // only a person in a private chat with the bot: a group, a channel post or a message without a sender
        // never reaches the shop or the admin tools
        if uid <= 0 || chat != uid || m["chat"]["type"].as_str().is_some_and(|t| t != "private") {
            return;
        }
        // whatever keyboard a number is typed on, the bot reads the same one
        let text = fa_digits(m["text"].as_str().unwrap_or("").trim());
        if text.starts_with("/start") {
            return self
                .on_start(uid, chat, text.split_whitespace().nth(1), m)
                .await;
        }
        self.touch(uid, &m["from"], 0);
        match self.asked(uid) {
            None => {
                self.edit(chat, 0, &self.tx("txt_menu"), Some(self.home_kb(uid)))
                    .await
            }
            Some(Wait::Receipt(q)) => {
                let name = m["from"]["first_name"].as_str().unwrap_or("");
                self.got_receipt(uid, chat, name, *q, m).await
            }
            Some(Wait::TonTx(oid)) => {
                self.drop_typed(m).await;
                self.ton_typed(uid, chat, oid, &text).await
            }
            Some(Wait::Name(next)) => {
                self.drop_typed(m).await;
                self.name_typed(uid, chat, next, &text).await
            }
            Some(Wait::Code) => {
                self.drop_typed(m).await;
                self.code_typed(uid, chat, &text.to_uppercase()).await
            }
            Some(w) if self.admin(uid) => self.admin_typed(uid, chat, w, &text, m).await,
            Some(_) => {}
        }
    }

    /// `/start [what]`: the menu; `ref_<id>` a friend's invite, `buy` the shop, `trial` the free trial (the Kanki app's own
    /// button), `app` the app's downloads, `off_<code>` a discount's button
    async fn on_start(&self, uid: i64, chat: i64, what: Option<&str>, m: &Value) {
        let what = what.unwrap_or("");
        let known = |id: &i64| -> bool {
            self.db().with(|c| {
                c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM bot_users WHERE tg_id=?1)",
                    [id],
                    |r| r.get(0),
                )
                .unwrap_or(false)
            })
        };
        // only someone who really uses the bot can invite; only a newcomer can be invited
        let by = what
            .strip_prefix("ref_")
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|r| *r != uid && known(r))
            .unwrap_or(0);
        let fresh = self.touch(uid, &m["from"], by);
        self.asked(uid);
        // a new customer from a friend's link: a first-purchase discount, and the friend hears of it
        if fresh && by > 0 {
            let name = m["from"]["first_name"].as_str().unwrap_or("");
            self.welcome_friend(uid, by, name).await;
        }
        let code = word_code(what);
        if !self.joined(uid).await {
            // the button under it goes on to what they came for
            let next = match (&code, what) {
                (Some(c), _) => format!("off:{}", c),
                (None, "buy" | "trial" | "app") => what.to_string(),
                _ => "home".into(),
            };
            return self.ask_join(chat, &next).await;
        }
        if let Some(code) = code {
            return self.came_with(uid, chat, 0, &code).await;
        }
        match what {
            "buy" => self.open_shop(uid, chat, 0, Next::Buy).await,
            "trial" => {
                self.trial_home(uid, chat, 0).await;
            }
            "app" => {
                let (t, rows) = self.app_menu(true);
                self.send(chat, &t, Some(ik(rows))).await;
            }
            _ => {
                self.drop_typed(m).await;
                self.edit(chat, 0, &self.tx("welcome"), Some(self.home_kb(uid)))
                    .await;
                self.set_menu(uid).await;
            }
        }
    }

    /// A discount code typed for the purchase that is open: the invoice with it, or why it is not taken
    async fn code_typed(&self, uid: i64, chat: i64, code: &str) {
        // 5 tries an hour: a code cannot be found by guessing
        if !self.admin(uid) && !crate::limit::hit("disc", &uid.to_string(), 5, 3600) {
            let t = "⏳ <b>چند بار کد اشتباه زده شد</b>\n\n▫️ یک ساعت بعد دوباره امتحان کنید.";
            return self.edit(chat, 0, t, Some(self.home_kb(uid))).await;
        }
        let pe = self.pending(uid);
        match self.code_for(uid, code, &pe) {
            Ok(pct) if pe.plan > 0 => {
                self.set_pending(
                    uid,
                    Pending {
                        code: code.into(),
                        pct,
                        at: now(),
                        ..pe
                    },
                );
                self.show_plan(chat, 0, uid).await;
            }
            // a good code before a plan was chosen: the shop, the code is typed on the invoice
            Ok(_) => self.open_shop(uid, chat, 0, Next::Buy).await,
            Err(why) => {
                self.ask(uid, Wait::Code);
                let back = match (pe.plan, pe.target) {
                    (0, _) => "home".to_string(),
                    (p, t) => format!("pl:{}:{}", p, if pe.kind == "renew" { t } else { 0 }),
                };
                let t = page(
                    "❌ کد تخفیف قبول نشد",
                    &[&format!("▫️ {}", why), "👇 کد دیگری بفرستید:"],
                );
                let kb = ik(vec![vec![b(&self.bt("back"), &back)]]);
                self.edit(chat, 0, &t, Some(kb)).await
            }
        }
    }
}
