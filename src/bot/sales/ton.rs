use super::*;

/// How long the amount of a TON order holds (its price is today's)
const PRICE_HOLDS: i64 = 7200;

const NO_TON_PRICE: &str = "⚠️ <b>قیمت TON الان در دسترس نیست</b>\n\n▫️ روش دیگری انتخاب کنید.";
const NOT_WAITING: &str = "این سفارش دیگر منتظر پرداخت نیست.";
const CHAIN_AWAY: &str = "شبکه‌ی TON جواب نداد.\nچند ثانیه بعد دوباره امتحان کنید.";

/// A TON order that waits for its payment
pub(super) struct TonOrder {
    pub(super) id: i64,
    pub(super) tg: i64,
    pub(super) memo: String,
    /// nanoTON
    pub(super) need: u128,
    pub(super) created: i64,
}

impl Bot {
    /// An order paid in TON: a fixed amount at today's price and a comment of its own, so its payment is found
    /// on the chain without a receipt; the bot then checks every 20 seconds (and when the customer asks)
    pub(super) async fn ton_start(&self, uid: i64, chat: i64, mid: i64, p: &Plan, q: &Quoted) {
        let home = self.home_row();
        let rates = crate::pay::rates(&self.app).await;
        let Some(nano) = rates.and_then(|r| crate::pay::ton_nano(q.toman, &r)) else {
            return self.edit(chat, mid, NO_TON_PRICE, home).await;
        };
        let made = self
            .new_order(uid, p, q, Paid::Later("ton"))
            .and_then(|oid| {
                let memo = format!("KANKI-{}-{}", oid, crate::util::rand_digits(4));
                self.order_ref(oid, &format!("{} {}", memo, nano))
                    .map(|()| (oid, memo))
            });
        let (oid, memo) = match made {
            Ok(x) => x,
            Err(why) => return self.edit(chat, mid, &why, home).await,
        };
        self.ask(uid, Wait::TonTx(oid));
        let addr = self.db().get("ton_address").trim().to_string();
        let facts = [
            fact("سفارش", &ltr(&format!("#{}", oid))),
            fact("مبلغ", &ltr(&format!("{} TON", crate::pay::ton_text(nano)))),
            fact("معادل", &toman(q.toman)),
        ]
        .join("\n");
        let code = |t: &str| ltr(&format!("<code>{}</code>", esc(t)));
        let t = page(
            "💎 پرداخت با TON",
            &[
                &facts,
                &format!("👛 آدرس کیف پول:\n{}", code(&addr)),
                &format!("📝 کامنت (<b>حتماً وارد کنید</b>):\n{}", code(&memo)),
                "✅ بعد از پرداخت، اشتراک خودکار فعال می‌شود.\n⏱ این مبلغ تا 2 ساعت معتبر است.",
            ],
        );
        let link = format!(
            "url:https://app.tonkeeper.com/transfer/{}?amount={}&text={}",
            addr, nano, memo
        );
        let rows = vec![
            vec![b("💎 پرداخت با Tonkeeper", &link)],
            vec![b("🔍 بررسی پرداخت", &format!("tchk:{}", oid))],
            vec![b(&self.bt("back"), "home")],
        ];
        self.edit(chat, mid, &t, Some(ik(rows))).await;
    }

    /// `tchk:<order>`: the customer asks whether the payment came
    pub(super) async fn ton_tap(&self, uid: i64, qid: &str, oid: i64) {
        let Some(o) = self.order(oid).filter(|o| o.tg == uid) else {
            return;
        };
        let said = match o.status.as_str() {
            "done" | "paid" => "این سفارش قبلاً پرداخت و فعال شده ✅".to_string(),
            _ => match self.ton_check(oid, None).await {
                Ok(true) => return,
                Ok(false) => {
                    "⏳ هنوز پرداختی ثبت نشده است.\nبعد از پرداخت، خودش تأیید می‌شود.".into()
                }
                Err(e) => e,
            },
        };
        self.answer(qid, &said, true).await
    }

    /// The link or the hash of a transaction, typed under a TON order
    pub(super) async fn ton_typed(&self, uid: i64, chat: i64, oid: i64, text: &str) {
        if !self.may_send_receipt(uid, chat).await {
            return;
        }
        let said = match crate::pay::hash_in(text) {
            None => "🔗 <b>لینک تراکنش را بفرستید</b>\n\n▫️ از Tonkeeper، Tonviewer یا Tonscan\n▫️ هش تراکنش هم قبول است".to_string(),
            Some(h) => match self.ton_check(oid, Some(&h)).await {
                Ok(true) => return,
                Ok(false) if self.ton_order(oid).is_none() => return,
                Ok(false) => "⏳ <b>تراکنش هنوز ثبت نشده است</b>\n\n👇 چند ثانیه بعد «بررسی پرداخت» را بزنید.".into(),
                Err(e) => format!("⚠️ {}", e),
            },
        };
        let mut rows = vec![vec![b(&self.bt("home"), "home")]];
        if self.ton_order(oid).is_some() {
            self.ask(uid, Wait::TonTx(oid));
            rows.insert(0, vec![b("🔍 بررسی پرداخت", &format!("tchk:{}", oid))]);
        }
        self.edit(chat, 0, &said, Some(ik(rows))).await;
    }

    /// A transaction hash already used for an order (one payment pays one order)
    pub(super) fn tx_used(&self, hash: &str) -> bool {
        // 3.70: every used payment has its permanent row in `pay_tx`; the hash is also the last word of a paid
        // order's ref (orders from before; instr: no LIKE wildcards in a payment id). A read error counts as used.
        // a TON hash under its hex key or the base64 older rows kept; a Stars charge id is the same in both. Only a
        // paid order's ref counts: a claim waiting for an admin does not hold the payment (see `decide`)
        let (key, old) = crate::pay::tx_forms(hash);
        self.db().with(|c| {
            let ledger = c.query_row("SELECT COUNT(*) FROM pay_tx WHERE id IN (?1,?2)", [&key, &old], |r| r.get::<_, i64>(0)).unwrap_or(1);
            let refs = c.query_row("SELECT COUNT(*) FROM orders WHERE method IN ('ton','stars') AND status IN ('paid','approved','done','error') AND (instr(ref || ' ', ' ' || ?1 || ' ')>0 OR instr(ref || ' ', ' ' || ?2 || ' ')>0)",
                [&key, &old], |r| r.get::<_, i64>(0)).unwrap_or(1);
            ledger + refs
        }) > 0
    }

    /// Order `oid` moves from `waiting` to `paid` with payment `pay_id` recorded as used, both in one transaction: false
    /// when the order is no longer waiting or the payment already paid another order
    pub(super) fn claim_payment(
        &self,
        oid: i64,
        rf: &str,
        method: &str,
        pay_id: &str,
    ) -> Result<bool, String> {
        let used = "payment already used";
        self.db()
            .immediate(|c| {
                let n = c
                    .execute(
                        "UPDATE orders SET status='paid', ref=?1 WHERE id=?2 AND status='waiting'",
                        rusqlite::params![rf, oid],
                    )
                    .map_err(sqlerr)?;
                if n == 1 && !crate::db::txn::use_payment(c, pay_id, method, oid)? {
                    // rolls the status back as well
                    return Err(used.into());
                }
                Ok(n == 1)
            })
            .or_else(|e| if e == used { Ok(false) } else { Err(e) })
    }

    /// A TON order that is still waiting for its payment
    pub(super) fn ton_order(&self, oid: i64) -> Option<TonOrder> {
        let o = self
            .order(oid)
            .filter(|o| o.method == "ton" && o.status == "waiting")?;
        let mut w = o.reference.split_whitespace();
        Some(TonOrder {
            id: o.id,
            tg: o.tg,
            memo: w.next()?.to_string(),
            need: w.next()?.parse().ok()?,
            created: o.created,
        })
    }

    /// Settles a TON order with a payment found on the chain: delivered when it is its own (its comment), not
    /// used before, at least the amount and within the 2 hours of its price; a late or short payment goes to the
    /// admins to decide. Ok(true) = delivered.
    pub(super) async fn ton_settle(
        &self,
        oid: i64,
        tx: &crate::pay::TonIn,
        by_comment: bool,
    ) -> Result<bool, String> {
        let o = self.ton_order(oid).ok_or(NOT_WAITING)?;
        if self.tx_used(&tx.hash) {
            return Err("این تراکنش قبلاً برای یک سفارش استفاده شده.".into());
        }
        if tx.at < o.created - 120 {
            return Err("این تراکنش قبل از ثبت این سفارش انجام شده.".into());
        }
        let why = if !by_comment {
            "بدون کامنت سفارش"
        } else if tx.nano < o.need {
            "کمتر از مبلغ سفارش"
        } else if tx.at > o.created + PRICE_HOLDS {
            "بعد از 2 ساعت (قیمت قدیمی)"
        } else {
            ""
        };
        let rf = format!("{} {} {}", o.memo, o.need, tx.hash);
        if !why.is_empty() {
            return self.ton_ask_admin(&o, tx, &rf, why).await.map(|()| false);
        }
        // one call only gets past this (the watcher and the button can find it at the same moment)
        if !self.claim_payment(oid, &rf, "ton", &tx.hash)? {
            return Ok(false);
        }
        self.asked(o.tg);
        let came = format!("{} TON", crate::pay::ton_text(tx.nano as u64));
        self.paid_page(o.tg, oid, &came).await;
        self.fulfill(oid).await;
        Ok(true)
    }

    /// A real payment into the wallet that does not fit its order by itself: the admins decide. It is only named in the
    /// order; it is taken as used when an admin approves it, so an unverified claim never blocks the order the money
    /// was really for.
    async fn ton_ask_admin(
        &self,
        o: &TonOrder,
        tx: &crate::pay::TonIn,
        rf: &str,
        why: &str,
    ) -> Result<(), String> {
        let marked = self.db().exec(
            "UPDATE orders SET status='pending', ref=?1 WHERE id=?2 AND status='waiting'",
            &[&rf, &o.id],
        )?;
        if marked != 1 {
            return Ok(());
        }
        self.asked(o.tg);
        let ton = |n: u128| ltr(&format!("{} TON", crate::pay::ton_text(n as u64)));
        let cap = format!("🧾 <b>سفارش #{} · TON</b> ({})\n👤 <code>{}</code>\n💎 رسیده: <b>{}</b> · لازم: {}\n📝 کامنت: <code>{}</code> (باید: <code>{}</code>)\n🔗 https://tonviewer.com/transaction/{}",
            o.id, why, o.tg, ton(tx.nano), ton(o.need), esc(&tx.comment), o.memo, tx.hash);
        self.notify_order(o.id, &cap, None).await;
        let facts = [
            fact("سفارش", &ltr(&format!("#{}", o.id))),
            fact("وضعیت", why),
        ]
        .join("\n");
        let t = page(
            "👀 پرداخت شما دیده شد",
            &[&facts, "⏳ پشتیبانی آن را بررسی و تأیید می‌کند."],
        );
        self.send(o.tg, &t, None).await;
        Ok(())
    }

    /// The payment of a TON order among the wallet's last ones: its exact comment, never one already used, a full
    /// one before a short one (a short one goes to the admins)
    pub(super) fn pick_ton<'a>(
        &self,
        list: &'a [crate::pay::TonIn],
        memo: &str,
        need: u128,
    ) -> Option<&'a crate::pay::TonIn> {
        let mine: Vec<&crate::pay::TonIn> = list
            .iter()
            .filter(|t| crate::pay::same_memo(&t.comment, memo) && !self.tx_used(&t.hash))
            .collect();
        mine.iter()
            .find(|t| t.nano >= need)
            .or_else(|| mine.first())
            .copied()
    }

    /// Looks for the payment of one TON order: by its comment among the wallet's last payments, then (when the
    /// customer sent one) by the transaction's hash. Ok(true) delivered, Ok(false) not found yet.
    pub(super) async fn ton_check(&self, oid: i64, hash: Option<&str>) -> Result<bool, String> {
        let o = self.ton_order(oid).ok_or(NOT_WAITING)?;
        let addr = self.db().get("ton_address");
        let list = crate::pay::recent(&self.app, &addr, o.created - 120)
            .await
            .map_err(|_| CHAIN_AWAY)?;
        if let Some(tx) = self.pick_ton(&list, &o.memo, o.need) {
            return self.ton_settle(oid, tx, true).await;
        }
        let Some(h) = hash else { return Ok(false) };
        let tx = crate::pay::by_hash(&self.app, &addr, h)
            .await
            .map_err(|_| CHAIN_AWAY)?
            .ok_or("این تراکنش پیدا نشد.\nچند ثانیه بعد دوباره بفرستید.")?;
        let own = crate::pay::same_memo(&tx.comment, &o.memo);
        // a payment with another order's comment belongs to that order
        if !own && tx.comment.trim().to_uppercase().starts_with("KANKI-") {
            return Err("این تراکنش با کامنت سفارش دیگری است.".into());
        }
        self.ton_settle(oid, &tx, own).await
    }

    /// Every 20 seconds while a TON order waits (up to 3 hours): one read of the wallet settles them all
    pub(super) async fn ton_watch(&self) {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
            if crate::migrate::frozen() {
                continue;
            }
            let ids: Vec<i64> = self
                .db()
                .rows(
                    "SELECT id FROM orders WHERE method='ton' AND status='waiting' AND created>?1",
                    [now() - 3 * 3600],
                    |r| r.get(0),
                )
                .unwrap_or_else(|e| {
                    eprintln!("bot: waiting TON orders not read: {}", e);
                    vec![]
                });
            let open: Vec<TonOrder> = ids.iter().filter_map(|id| self.ton_order(*id)).collect();
            let Some(since) = open.iter().map(|o| o.created).min() else {
                continue;
            };
            let addr = self.db().get("ton_address");
            // (a chain that does not answer is asked again at the next round)
            let Ok(list) = crate::pay::recent(&self.app, &addr, since - 120).await else {
                continue;
            };
            for o in open {
                if let Some(tx) = self.pick_ton(&list, &o.memo, o.need) {
                    if let Err(e) = self.ton_settle(o.id, tx, true).await {
                        eprintln!("bot: TON order {} not settled: {}", o.id, e);
                    }
                }
            }
        }
    }
}
