use super::*;

/// An order as the bot works with it
pub(super) struct Order {
    pub(super) id: i64,
    pub(super) tg: i64,
    pub(super) plan: i64,
    pub(super) kind: String,
    /// the account a renewal or an upgrade is for
    pub(super) target: i64,
    pub(super) method: String,
    /// waiting (TON, Stars) → paid → done; pending (a receipt) → approved → done; or rejected, failed, expired, error
    pub(super) status: String,
    /// toman
    pub(super) amount: i64,
    pub(super) reference: String,
    pub(super) deal: Deal,
    pub(super) created: i64,
}

/// What a receipt is known by when it is sent again (empty = nothing to know it by)
#[derive(Default)]
pub(super) struct Proof {
    /// the photo's own id at Telegram
    pub(super) id: String,
    /// its size in pixels and bytes: the same picture uploaded again has the same one
    pub(super) look: String,
    /// what the admin gets to see
    pub(super) file: String,
}

/// How an order is paid
pub(super) enum Paid {
    /// a card payment: the money was sent, an admin looks at its receipt
    Receipt(Proof),
    /// nothing yet: the payment is found on the chain, or Telegram reports it
    Later(&'static str),
}

/// Why an order was not written, for the customer
const DEAL_GONE: &str =
    "⚠️ <b>این تخفیف دیگر باز نیست</b>\n\n👇 پلن را دوباره انتخاب کنید تا قیمت تازه حساب شود.";
const RECEIPT_USED: &str = "⛔️ <b>این رسید قبلاً ثبت شده است</b>";
const NOT_WRITTEN: &str = "⚠️ <b>سفارش ثبت نشد</b>\n\n▫️ چند لحظه بعد دوباره امتحان کنید.";
/// One receipt at a time: until the admin has decided, nothing else is bought and no second receipt is taken
pub(super) const IN_REVIEW: &str =
    "⏳ <b>رسید شما در حال بررسی است</b>\n\n▫️ بعد از تأیید یا رد آن، می‌توانید دوباره خرید کنید.";

/// Rejected receipts in 24 hours after which a customer's new receipts are refused for the rest of the 24 hours
pub(super) const REJECT_LIMIT: i64 = 2;

/// Whether an order of `tg` waits for an admin
fn in_review(c: &rusqlite::Connection, tg: i64) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM orders WHERE tg_id=?1 AND status='pending')",
        [tg],
        |r| r.get(0),
    )
}

impl Bot {
    pub(super) fn order(&self, oid: i64) -> Option<Order> {
        use rusqlite::OptionalExtension;
        self.db()
            .with(|c| {
                c.query_row(
                    "SELECT id,tg_id,plan_id,kind,COALESCE(target,0),method,status,amount,COALESCE(ref,''),deal,pct,COALESCE(created,0) FROM orders WHERE id=?1",
                    [oid],
                    |r| {
                        Ok(Order {
                            id: r.get(0)?,
                            tg: r.get(1)?,
                            plan: r.get(2)?,
                            kind: r.get(3)?,
                            target: r.get(4)?,
                            method: r.get(5)?,
                            status: r.get(6)?,
                            amount: r.get::<_, String>(7)?.trim().parse::<f64>().unwrap_or(0.0) as i64,
                            reference: r.get(8)?,
                            deal: Deal { key: r.get(9)?, pct: r.get(10)? },
                            created: r.get(11)?,
                        })
                    },
                )
                .optional()
            })
            .unwrap_or_else(|e| {
                eprintln!("bot: order {} not read: {}", oid, e);
                None
            })
    }

    /// Why this customer cannot buy now (None = the shop is open): sales are closed, or their last receipt is still being
    /// looked at
    pub(super) fn shut(&self, uid: i64) -> Option<&'static str> {
        if !self.db().on("sales_on") && !self.admin(uid) {
            return Some(SALES_CLOSED);
        }
        self.in_review(uid).then_some(IN_REVIEW)
    }

    /// Whether the last receipt of this customer still waits for the owner's decision
    pub(crate) fn in_review(&self, uid: i64) -> bool {
        self.db().with(|c| in_review(c, uid)).unwrap_or_else(|e| {
            eprintln!("bot: open receipts of {} not read: {}", uid, e);
            false
        })
    }

    /// The order of a purchase, written before any payment starts, with the deal it was priced with. Err (for the
    /// customer) when it cannot be written: a receipt is being looked at, the upgrade quote ran out, or the deal was taken
    /// meanwhile (the last use, another order of the same person). Nothing is charged then.
    pub(super) fn new_order(
        &self,
        uid: i64,
        p: &Plan,
        q: &Quoted,
        paid: Paid,
    ) -> Result<i64, String> {
        let at = now();
        let (method, proof) = match paid {
            Paid::Receipt(x) => ("card", x),
            Paid::Later(m) => (m, Proof::default()),
        };
        // a receipt is for money already sent: it is kept whatever changed meanwhile, the admin decides
        let sent = method == "card";
        if !sent {
            if let Some(why) = self.quote_problem(p.id) {
                return Err(why);
            }
        }
        let b = buy_of(uid, p, &q.pe);
        let written = self.db().immediate(|c| {
            if in_review(c, uid).map_err(sqlerr)? {
                return Ok(Err(IN_REVIEW));
            }
            if !sent && !crate::deal::still_open(c, &q.deal, &b, at).map_err(sqlerr)? {
                return Ok(Err(DEAL_GONE));
            }
            // one receipt, one order (a rejected one may be sent once more)
            let used: bool = !proof.id.is_empty()
                && c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM orders WHERE proof=?1 AND status NOT IN ('rejected','failed'))",
                    [&proof.id],
                    |r| r.get(0),
                )
                .map_err(sqlerr)?;
            if used {
                return Ok(Err(RECEIPT_USED));
            }
            c.execute(
                "INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,created,deal,pct,proof,proof_look) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                rusqlite::params![uid, p.id, q.pe.kind, q.pe.target, method, q.toman.to_string(), if sent { "pending" } else { "waiting" },
                    proof.file, at, q.deal.key, q.deal.pct, proof.id, proof.look],
            )
            .map_err(sqlerr)?;
            Ok(Ok(c.last_insert_rowid()))
        });
        match written {
            Ok(Ok(oid)) => {
                // the purchase is an order now: an old button of it cannot use its code again
                self.pend
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&uid);
                Ok(oid)
            }
            Ok(Err(why)) => Err(why.into()),
            Err(e) => {
                eprintln!("bot: order of {} not written: {}", uid, e);
                Err(NOT_WRITTEN.into())
            }
        }
    }

    /// The reference of a waiting order (its comment on the chain, the invoice's nonce). Without it the payment could
    /// never be matched, so it does not start.
    pub(super) fn order_ref(&self, oid: i64, reference: &str) -> Result<(), String> {
        let done = self
            .db()
            .exec("UPDATE orders SET ref=?1 WHERE id=?2", &[&reference, &oid]);
        let why = match done {
            Ok(1) => return Ok(()),
            Ok(_) => "it is gone".to_string(),
            Err(e) => e,
        };
        self.order_failed(oid, &why);
        Err(NOT_WRITTEN.into())
    }

    /// A waiting order whose payment never started: `failed`, so it never counts as open
    pub(super) fn order_failed(&self, oid: i64, why: &str) {
        eprintln!("bot: order {} failed to start: {}", oid, why);
        self.note_write(
            "a failed order not marked",
            "UPDATE orders SET status='failed' WHERE id=?1 AND status='waiting'",
            &[&oid],
        );
    }

    /// Why an upgrade invoice can no longer be paid (its quote ran out or the account changed since), for the customer;
    /// None for every other plan
    pub(super) fn quote_problem(&self, pid: i64) -> Option<String> {
        match crate::upgrade::still_good(self.db(), pid, now()) {
            Ok(()) => None,
            Err(why) if why == "expired" || why == "changed" => Some(
                "⏱ <b>قیمت این ارتقا دیگر معتبر نیست</b>\n\n▫️ دوباره «ارتقا» را بزنید.".into(),
            ),
            Err(why) => {
                eprintln!("bot: upgrade quote {} not checked: {}", pid, why);
                Some(NOT_WRITTEN.into())
            }
        }
    }

    /// Receipts of `uid` an admin rejected in the last 24 hours (a read error counts as the limit)
    pub(super) fn rejected_recently(&self, uid: i64) -> i64 {
        self.db().with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM orders WHERE tg_id=?1 AND status='rejected' AND decided>?2",
                rusqlite::params![uid, now() - 86_400],
                |r| r.get(0),
            )
            .unwrap_or(REJECT_LIMIT)
        })
    }

    /// An admin's decision on a pending (or failed-delivery) order, in one transaction: `to` is approved or rejected.
    /// An approved TON order the chain did not match by itself takes its transaction now (`pay_tx`): one another
    /// order already took is refused (Err "payment already used"). Ok(false) when someone decided first.
    pub(super) fn decide(&self, oid: i64, to: &str) -> Result<bool, String> {
        self.db().immediate(|c| {
            let n = c.execute("UPDATE orders SET status=?1, decided=?3 WHERE id=?2 AND status IN ('pending','error')", rusqlite::params![to, oid, now()]).map_err(sqlerr)?;
            if n != 1 {
                return Ok(false);
            }
            let (method, rf): (String, String) = c.query_row("SELECT method, COALESCE(ref,'') FROM orders WHERE id=?1", [oid], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sqlerr)?;
            if to != "approved" || method != "ton" {
                return Ok(true);
            }
            // «memo nano hash»: an order paid by the chain alone has its hash already taken for itself
            let Some(h) = rf.split_whitespace().nth(2) else { return Ok(true) };
            let (key, old) = crate::pay::tx_forms(h);
            let owner: Option<i64> = rusqlite::OptionalExtension::optional(
                c.query_row("SELECT oid FROM pay_tx WHERE id IN (?1,?2) LIMIT 1", [&key, &old], |r| r.get(0))).map_err(sqlerr)?;
            match owner {
                Some(x) if x == oid => Ok(true),
                None if crate::db::txn::use_payment(c, &key, "ton", oid)? => Ok(true),
                _ => Err("payment already used".into()),
            }
        })
    }
}
