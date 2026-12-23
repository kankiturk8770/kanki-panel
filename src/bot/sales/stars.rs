use super::*;

const NO_STARS_PRICE: &str = "⚠️ <b>قیمت استارز الان در دسترس نیست</b>\n\n▫️ روش دیگری انتخاب کنید.";

impl Bot {
    /// An order paid in Telegram Stars: Telegram's own invoice; the account is made only when Telegram reports
    /// the payment done (successful_payment), never when the button is tapped
    pub(super) async fn stars_start(&self, uid: i64, chat: i64, mid: i64, p: &Plan, q: &Quoted) {
        let home = self.home_row();
        let Some(r) = crate::pay::rates(&self.app).await else {
            return self.edit(chat, mid, NO_STARS_PRICE, home).await;
        };
        let n = crate::pay::stars_for(q.toman, &r, crate::pay::star_usd(self.db()));
        let nonce = crate::util::rand_token(10);
        let made = self
            .new_order(uid, p, q, Paid::Later("stars"))
            .and_then(|oid| {
                self.order_ref(oid, &format!("{} {}", nonce, n))
                    .map(|()| oid)
            });
        let oid = match made {
            Ok(oid) => oid,
            Err(why) => return self.edit(chat, mid, &why, home).await,
        };
        let facts = [
            fact("سفارش", &ltr(&format!("#{}", oid))),
            fact("مبلغ", &ltr(&format!("{} ⭐️", n))),
            fact("معادل", &toman(q.toman)),
        ]
        .join("\n");
        let t = page(
            "⭐️ پرداخت با استارز",
            &[&facts, "👇 در پیام زیر، دکمه‌ی پرداخت را بزنید."],
        );
        self.edit(chat, mid, &t, home).await;
        let short = |t: &str, n: usize| t.chars().take(n).collect::<String>();
        let what = format!("{} · {}", p.name, crate::shop::service_name(&p.service));
        let sent = self
            .call_res(
                "sendInvoice",
                json!({
                    "chat_id": chat, "title": format!("{} · #{}", brand_raw(self.db()), oid), "description": short(&what, 250),
                    "payload": format!("kk:{}:{}", oid, nonce), "currency": "XTR", "prices": [{"label": short(&p.name, 30), "amount": n}],
                }),
            )
            .await;
        if let Err(e) = sent {
            self.order_failed(oid, &e);
            let t = "⚠️ <b>فاکتور استارز ساخته نشد</b>\n\n▫️ روش دیگری انتخاب کنید.";
            self.send(chat, t, None).await;
        }
    }

    /// The Stars order a payment is for: its payload, its customer, its currency and its exact amount, still waiting
    pub(super) fn stars_order(&self, uid: i64, pay: &Value, payload: &str) -> Option<Order> {
        let (oid, nonce) = pay[payload]
            .as_str()?
            .strip_prefix("kk:")?
            .split_once(':')?;
        let o = self.order(oid.parse().ok()?)?;
        let mut w = o.reference.split_whitespace();
        let ok = o.tg == uid
            && o.method == "stars"
            && o.status == "waiting"
            && pay["currency"] == "XTR"
            && w.next() == Some(nonce)
            && w.next().and_then(|x| x.parse::<i64>().ok()) == pay["total_amount"].as_i64()
            && now() - o.created < 86_400;
        ok.then_some(o)
    }

    /// Telegram asks before taking the Stars: yes only for a real, waiting order of this customer at its price
    pub(super) async fn on_pre_checkout(&self, q: &Value) {
        let uid = q["from"]["id"].as_i64().unwrap_or(0);
        let mut body = json!({"pre_checkout_query_id": q["id"], "ok": true});
        let why = if self.stars_order(uid, q, "invoice_payload").is_none() {
            "این فاکتور دیگر معتبر نیست. دوباره خرید کنید."
        } else if self.in_review(uid) {
            "رسید قبلی شما در حال بررسی است. بعد از نتیجه پرداخت کنید."
        } else {
            ""
        };
        if !why.is_empty() {
            body["ok"] = json!(false);
            body["error_message"] = json!(why);
        }
        self.best_effort("answerPreCheckoutQuery", body).await;
    }

    /// The Stars were really paid (Telegram's own message): the order is delivered once; a payment that fits
    /// no waiting order is given back
    pub(super) async fn on_stars_paid(&self, m: &Value) {
        let paid = &m["successful_payment"];
        let uid = m["from"]["id"].as_i64().unwrap_or(0);
        let charge = paid["telegram_payment_charge_id"].as_str().unwrap_or("");
        let total = paid["total_amount"].as_i64().unwrap_or(0);
        if charge.is_empty() || paid["currency"] != "XTR" || self.tx_used(charge) {
            return;
        }
        let Some(o) = self.stars_order(uid, paid, "invoice_payload") else {
            return self.stars_back(uid, total, charge).await;
        };
        let rf = format!("{} {}", o.reference, charge);
        match self.claim_payment(o.id, &rf, "stars", charge) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                let t = format!(
                    "⚠️ پرداخت استارز سفارش #{} ثبت نشد: <code>{}</code>\nشناسه: <code>{}</code>",
                    o.id,
                    esc(&e),
                    esc(charge)
                );
                return self.notify_admins(&t, None).await;
            }
        }
        self.paid_page(uid, o.id, &format!("{} ⭐️", total)).await;
        self.fulfill(o.id).await;
    }

    /// A payment no order waits for goes back to the customer
    async fn stars_back(&self, uid: i64, total: i64, charge: &str) {
        let body = json!({"user_id": uid, "telegram_payment_charge_id": charge});
        let back = self.call_res("refundStarPayment", body).await.is_ok();
        let (t, note) = if back {
            ("↩️ <b>استارزهای شما برگشت</b>\n\n▫️ آن فاکتور دیگر باز نبود.\n▫️ دوباره خرید کنید.", "برگردانده شد")
        } else {
            (
                "⚠️ <b>آن فاکتور دیگر باز نبود</b>\n\n▫️ پشتیبانی پرداخت شما را پیگیری می‌کند.",
                "برگردانده نشد",
            )
        };
        self.send(uid, t, None).await;
        let t = format!(
            "⚠️ پرداخت {} استارز از <code>{}</code> به سفارش بازی نخورد و {}.\nشناسه: <code>{}</code>",
            total,
            uid,
            note,
            esc(charge)
        );
        self.notify_admins(&t, None).await;
    }

    /// «Your payment is here», while the account is made
    pub(super) async fn paid_page(&self, uid: i64, oid: i64, amount: &str) {
        let facts = [
            fact("مبلغ", &ltr(amount)),
            fact("سفارش", &ltr(&format!("#{}", oid))),
        ]
        .join("\n");
        let t = page(
            "✅ پرداخت شما رسید",
            &[&facts, "⏳ اشتراک در حال ساخت است…"],
        );
        self.edit(uid, 0, &t, None).await;
    }
}
