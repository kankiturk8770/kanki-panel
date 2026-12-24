use super::*;

/// The ways to pay, in the order of the buttons: (its key in a button, the button's text)
pub(super) const METHODS: &[(&str, &str)] = &[
    ("card", "pay_card"),
    ("ton", "pay_ton"),
    ("stars", "pay_stars"),
];

impl Bot {
    /// Is this way of paying offered for this price? (the same test for the buttons and for the payment)
    pub(super) fn method_ok(&self, method: &str, toman: i64) -> bool {
        let db = self.db();
        toman > 0
            && match method {
                "card" => db.on("card_on") && !db.get("card_number").is_empty(),
                // priced from the toman price at today's rate; checked on the chain / by Telegram, never by hand
                "ton" => {
                    db.on("ton_on") && crate::pay::raw_address(&db.get("ton_address")).is_some()
                }
                "stars" => db.on("stars_on"),
                _ => false,
            }
    }

    /// The one row that leads home
    pub(super) fn home_row(&self) -> Option<Value> {
        Some(ik(vec![vec![b(&self.bt("back"), "home")]]))
    }

    /// `pay:<method>`: the purchase that is open is paid this way
    pub(super) async fn pay(&self, uid: i64, chat: i64, mid: i64, method: &str) {
        let home = self.home_row();
        let mut pe = self.pending(uid);
        let Some(p) = self.plan_on_sale(pe.plan) else {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>این خرید دیگر باز نیست</b>\n\n▫️ دوباره «خرید اشتراک جدید» را بزنید.",
                    home,
                )
                .await;
        };
        if !self.plan_fits(&p, &pe) {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>این پلن برای این خرید نیست</b>\n\n▫️ دوباره «خرید اشتراک جدید» را بزنید.",
                    home,
                )
                .await;
        }
        // the code was used up, deleted or ended since it was typed: the plan again, at its price now
        if !pe.code.is_empty() && self.code_for(uid, &pe.code, &pe) != Ok(pe.pct) {
            let gone = format!(
                "⚠️ <b>کد {} دیگر معتبر نیست</b>\n\n▫️ قیمت بدون آن حساب شد.",
                esc(&pe.code)
            );
            (pe.code, pe.pct) = (String::new(), 0);
            self.set_pending(uid, pe.clone());
            self.send(chat, &gone, None).await;
            self.show_plan(chat, 0, uid).await;
            return;
        }
        if let Some(why) = self.quote_problem(p.id) {
            return self.edit(chat, mid, &why, home).await;
        }
        let (toman, deal) = self.price(uid, &p, &pe);
        // an old button (the method was switched off since)
        if !self.method_ok(method, toman) {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>این روش پرداخت الان فعال نیست</b>\n\n▫️ روش دیگری انتخاب کنید.",
                    home,
                )
                .await;
        }
        let q = Quoted {
            pe,
            toman,
            deal,
            at: now(),
        };
        match method {
            "ton" => self.ton_start(uid, chat, mid, &p, &q).await,
            "stars" => self.stars_start(uid, chat, mid, &p, &q).await,
            _ => self.card_start(uid, chat, mid, q).await,
        }
    }

    /// Card to card: the card, then the next message is the receipt
    async fn card_start(&self, uid: i64, chat: i64, mid: i64, q: Quoted) {
        let db = self.db();
        let card = card_digits(&db.get("card_number"));
        let t = page(
            "💳 کارت به کارت",
            &[
                &format!("💰 مبلغ: <b>{}</b>", toman(q.toman)),
                &format!(
                    "▫️ شماره کارت:\n<code>{}</code>\n{}",
                    esc(&card),
                    fact("به نام", &esc(&db.get("card_holder")))
                ),
                "📸 بعد از واریز، عکس رسید را همین‌جا بفرستید.",
            ],
        );
        self.ask(uid, Wait::Receipt(Box::new(q)));
        self.edit(
            chat,
            mid,
            &t,
            Some(ik(vec![
                vec![b("📋 کپی شماره کارت", &format!("copy:{}", card))],
                vec![b(&self.bt("back"), "home")],
            ])),
        )
        .await;
    }
}
