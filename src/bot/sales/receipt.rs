use super::*;

/// A quote older than this is named to the admin with its receipt
const QUOTE_OLD: i64 = 3 * 3600;

const NO_RECEIPTS: &str = "⛔️ <b>ارسال رسید بسته است</b>\n\n▫️ چند رسید شما در 24 ساعت گذشته رد شده است.\n▫️ برای پیگیری به پشتیبانی پیام دهید.";

/// The photo of a receipt, and what it is known by when it is sent again
fn proof_of(m: &Value) -> Option<Proof> {
    let p = m["photo"].as_array()?.last()?;
    let n = |k: &str| p[k].as_i64().unwrap_or(0);
    Some(Proof {
        file: p["file_id"].as_str()?.to_string(),
        id: p["file_unique_id"]
            .as_str()
            .filter(|x| !x.is_empty())
            .map(|x| format!("photo:{}", x))
            .unwrap_or_default(),
        look: if n("file_size") > 0 {
            format!("{}x{}:{}", n("width"), n("height"), n("file_size"))
        } else {
            String::new()
        },
    })
}

impl Bot {
    /// Whether this customer may send a receipt or a transaction now (false: they were told why not)
    pub(super) async fn may_send_receipt(&self, uid: i64, chat: i64) -> bool {
        if self.admin(uid) || self.rejected_recently(uid) < REJECT_LIMIT {
            return true;
        }
        self.send(chat, NO_RECEIPTS, None).await;
        false
    }

    /// The receipt of a payment the customer was told to make (`q`): an order that waits for the admin. The money is on
    /// its way by now, so nothing that changed since refuses it: the admin sees it with the receipt and decides. Only
    /// a receipt that already stands for an order, or a second one while the first is looked at, is refused.
    pub(super) async fn got_receipt(&self, uid: i64, chat: i64, name: &str, q: Quoted, m: &Value) {
        if !self.may_send_receipt(uid, chat).await {
            return;
        }
        let Some(p) = self.plan(q.pe.plan).filter(|p| self.plan_fits(p, &q.pe)) else {
            self.send(chat, "⚠️ <b>این پلن دیگر موجود نیست</b>\n\n▫️ اگر واریز کرده‌اید، رسید را برای پشتیبانی بفرستید.", None).await;
            return;
        };
        let Some(proof) = proof_of(m) else {
            self.ask(uid, Wait::Receipt(Box::new(q)));
            self.send(chat, "📸 <b>عکس رسید</b> را بفرستید.", None)
                .await;
            return;
        };
        let photo = proof.file.clone();
        let warn = self.receipt_warnings(uid, &p, &q, &proof, m);
        let oid = match self.new_order(uid, &p, &q, Paid::Receipt(proof)) {
            Ok(oid) => oid,
            Err(why) if why == IN_REVIEW => {
                self.edit(chat, 0, &why, self.home_row()).await;
                return;
            }
            Err(why) => {
                self.ask(uid, Wait::Receipt(Box::new(q)));
                self.send(
                    chat,
                    &format!("{}\n\n▫️ رسید همین پرداخت را دوباره بفرستید.", why),
                    None,
                )
                .await;
                return;
            }
        };
        let t = page(
            "✅ رسید شما ثبت شد",
            &[
                &[
                    fact("سفارش", &ltr(&format!("#{}", oid))),
                    fact("وضعیت", "در حال بررسی"),
                ]
                .join("\n"),
                "⏳ بعد از تأیید، اشتراک همین‌جا فرستاده می‌شود.",
            ],
        );
        self.edit(chat, 0, &t, Some(self.home_kb(uid))).await;
        let mut cap = format!(
            "🧾 <b>سفارش جدید #{}</b>\n👤 {} · <code>{}</code>\n🗂 {}\n📦 {} ({})\n💳 {}",
            oid,
            esc(name),
            uid,
            self.history(uid),
            esc(&p.name),
            match q.pe.kind {
                "renew" => "تمدید",
                "upgrade" => "ارتقای سطح",
                _ => "جدید",
            },
            toman(q.toman),
        );
        match q.deal.key.as_str() {
            "" => {}
            "offer" => cap.push_str(&format!("\n🎁 تخفیف خرید اول {}%", q.deal.pct)),
            _ => cap.push_str(&format!("\n🎟 {} ({}%)", esc(q.deal.code()), q.deal.pct)),
        }
        for w in &warn {
            cap.push_str(&format!("\n{}", w));
        }
        self.notify_order(oid, &cap, Some(&photo)).await;
    }

    /// What the admin should know besides the receipt itself
    fn receipt_warnings(
        &self,
        uid: i64,
        p: &Plan,
        q: &Quoted,
        proof: &Proof,
        m: &Value,
    ) -> Vec<String> {
        let mut v = vec![];
        let b = buy_of(uid, p, &q.pe);
        let open = self
            .db()
            .with(|c| crate::deal::still_open(c, &q.deal, &b, now()))
            .unwrap_or_else(|e| {
                eprintln!("bot: the deal of a receipt was not checked: {}", e);
                false
            });
        let code = q.deal.code();
        if !open || (!code.is_empty() && self.code_for(uid, code, &q.pe) != Ok(q.pe.pct)) {
            v.push("⚠️ تخفیف این سفارش دیگر معتبر نیست (تمام، حذف یا منقضی شده، یا سهم این مشتری پر شده)".into());
        }
        if now() - q.at > QUOTE_OLD {
            v.push(format!(
                "⏱ مشتری این مبلغ را {} ساعت پیش دیده است",
                (now() - q.at) / 3600
            ));
        }
        if !m["forward_origin"].is_null() || !m["forward_date"].is_null() {
            v.push("↪️ این رسید فوروارد شده است".into());
        }
        let alike = self.alike(&proof.look);
        if !alike.is_empty() {
            v.push(format!(
                "⚠️ این عکس عین رسید سفارش {} است؛ دقیق بررسی کنید",
                ltr(&alike)
            ));
        }
        v
    }

    /// The orders whose receipt was a picture of the very same size: «#12, #15» ("" = none)
    fn alike(&self, look: &str) -> String {
        if look.is_empty() {
            return String::new();
        }
        let ids: Vec<i64> = self
            .db()
            .rows(
                "SELECT id FROM orders WHERE proof_look=?1 ORDER BY id DESC LIMIT 3",
                [look],
                |r| r.get(0),
            )
            .unwrap_or_else(|e| {
                eprintln!("bot: earlier receipts not read: {}", e);
                vec![]
            });
        let v: Vec<String> = ids.iter().map(|x| format!("#{}", x)).collect();
        v.join(", ")
    }

    /// The customer in one line for the admin who judges a receipt: purchases and rejected receipts
    fn history(&self, uid: i64) -> String {
        let n = |st: &str| -> i64 {
            self.db().with(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM orders WHERE tg_id=?1 AND status=?2",
                    rusqlite::params![uid, st],
                    |r| r.get(0),
                )
                .unwrap_or_else(|e| {
                    eprintln!("bot: a customer's orders not read: {}", e);
                    0
                })
            })
        };
        let mut t = match n("done") {
            0 => "اولین خرید".to_string(),
            x => format!("{} خرید", x),
        };
        let bad = n("rejected");
        if bad > 0 {
            t.push_str(&format!(" · ⚠️ {} رسید ردشده", bad));
        }
        t
    }

    /// `ap:<order>` / `rj:<order>`: an admin's decision
    pub(super) async fn review(&self, q: &Value, approve: bool, oid: i64) {
        let qid = q["id"].as_str().unwrap_or("").to_string();
        let Some(o) = self.order(oid) else {
            return self
                .answer(
                    &qid,
                    "این سفارش دیگر وجود ندارد (مثلاً حسابِ آن حذف شده).",
                    true,
                )
                .await;
        };
        // approve and reject tapped together (or twice): only the first decision counts
        let why = match self.decide(oid, if approve { "approved" } else { "rejected" }) {
            Ok(true) => None,
            Ok(false) => Some("این سفارش قبلاً بررسی شده.".to_string()),
            Err(e) if e == "payment already used" => {
                Some("⚠️ این تراکنش TON قبلاً برای سفارش دیگری پذیرفته شده؛ تأیید نشد.".into())
            }
            Err(e) => Some(format!("⚠️ ثبت تصمیم نشد: {}", e)),
        };
        if let Some(why) = why {
            return self.answer(&qid, &why, true).await;
        }
        let what = if approve { "approved" } else { "rejected" };
        self.audited(
            q["from"]["id"].as_i64().unwrap_or(0),
            &format!("order:{}:{}", oid, what),
        );
        // the button stops loading at once: making the account and sending it can take a few seconds
        let said = if approve {
            "✅ سفارش تأیید شد؛ کانفیگ برای مشتری ارسال می‌شود"
        } else {
            "❌ سفارش رد شد"
        };
        self.answer(&qid, said, false).await;
        let (date, time) = crate::util::fa_datetime(now());
        let when = format!("{} ساعت {}", date, time);
        if approve {
            self.mark_order(oid, q, "⏳ تأیید شد؛ در حال ساخت و ارسال کانفیگ…")
                .await;
            self.fulfill(oid).await;
            let note = if self.order(oid).is_some_and(|o| o.status == "done") {
                format!("✅ {} تأیید و تحویل شد", when)
            } else {
                format!("⚠️ {} تأیید شد ولی تحویل نشد (خطا جدا فرستاده شد)", when)
            };
            self.mark_order(oid, q, &note).await;
        } else {
            self.mark_order(oid, q, &format!("❌ {} رد شد", when)).await;
            let mut facts = vec![
                fact("سفارش", &ltr(&format!("#{}", oid))),
                fact("پشتیبانی", &ltr(&esc(&self.db().get("support")))),
            ];
            if self.rejected_recently(o.tg) >= REJECT_LIMIT {
                facts.push("▫️ تا 24 ساعت رسید تازه پذیرفته نمی‌شود.".into());
            }
            self.send(
                o.tg,
                &page("❌ رسید شما تأیید نشد", &[&facts.join("\n")]),
                None,
            )
            .await;
        }
        self.order_msgs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&oid);
    }
}
