use super::*;

/// This purchase as a code judges it
pub(super) fn buy_of<'a>(uid: i64, p: &'a Plan, pe: &Pending) -> Buy<'a> {
    Buy {
        tg: uid,
        kind: pe.kind,
        service: &p.service,
    }
}

impl Bot {
    /// The price of a plan for this buyer in toman, and the deal it comes from: their code, or on a new purchase their
    /// first-purchase offer. What cannot be read is no deal: the plan's own price.
    pub(super) fn price(&self, uid: i64, p: &Plan, pe: &Pending) -> (i64, Deal) {
        let offer = if pe.kind == "new" {
            self.offer(uid).0
        } else {
            0
        };
        let b = buy_of(uid, p, pe);
        let d = self
            .db()
            .with(|c| crate::deal::best(c, &b, (&pe.code, pe.pct), offer, now()))
            .unwrap_or_else(|e| {
                eprintln!("bot: the deal of {} was not worked out: {}", uid, e);
                Deal::default()
            });
        (d.off(p.toman), d)
    }

    /// Has this customer ever got a paid order delivered?
    pub(super) fn bought(&self, uid: i64) -> bool {
        self.db().with(|c| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM orders WHERE tg_id=?1 AND status='done')",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(false)
        })
    }

    /// The first-purchase offer of a customer who never bought: (percent, until); (0, 0) when none.
    /// An invited friend gets it on arrival, a finished trial gets it for some hours.
    pub(crate) fn offer(&self, uid: i64) -> (i64, i64) {
        let (pct, until): (i64, i64) = self.db().with(|c| c.query_row(
            "SELECT COALESCE(offer_pct,0), COALESCE(offer_until,0) FROM bot_users WHERE tg_id=?1", [uid], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0)));
        if pct <= 0 || until <= now() || self.bought(uid) {
            return (0, 0);
        }
        (pct.clamp(1, 90), until)
    }

    /// Gives a customer a first-purchase offer (only a larger one replaces what they have)
    pub(super) fn give_offer(&self, uid: i64, pct: i64, secs: i64) -> bool {
        if pct <= 0 || self.bought(uid) || self.offer(uid).0 >= pct {
            return false;
        }
        self.note_write(
            "a first-purchase offer not saved",
            "UPDATE bot_users SET offer_pct=?1, offer_until=?2 WHERE tg_id=?3",
            &[&pct.clamp(1, 90), &(now() + secs), &uid],
        )
    }

    /// A setting as a whole number in [lo, hi] (0 when unset or not a number)
    pub(super) fn num_set(&self, k: &str, lo: i64, hi: i64) -> i64 {
        let x: f64 = self.db().get(k).trim().parse().unwrap_or(0.0);
        (x as i64).clamp(lo, hi)
    }

    /// The finished trial's code («TEST15») and the win-back code («BACK20»), named after their percent
    pub(super) fn test_code(&self) -> String {
        format!("TEST{}", self.num_set("trial_offer_pct", 0, 90))
    }

    pub(super) fn back_code(&self) -> String {
        format!("BACK{}", self.num_set("back_pct", 0, 90))
    }

    pub(super) fn is_personal(&self, code: &str) -> bool {
        code == self.test_code() || code == self.back_code()
    }

    /// The percent of a personal code typed by the customer it was given to, while it is good: the trial's code is
    /// their first-purchase offer (until it ends or they buy), the win-back code is theirs for `back_hours`
    pub(super) fn personal_code(&self, uid: i64, code: &str) -> Option<i64> {
        let pct = if code == self.test_code() {
            self.offer(uid).0
        } else {
            let until = self.db().get(&format!("pc_back:{}", uid));
            if code == self.back_code() && until.parse().unwrap_or(0) > now() {
                self.num_set("back_pct", 0, 90)
            } else {
                0
            }
        };
        (pct > 0).then_some(pct)
    }

    /// What a code gives on this purchase: its percent, or why it is not taken (for the customer)
    pub(super) fn code_for(&self, uid: i64, code: &str, pe: &Pending) -> Result<i64, String> {
        if let Some(pct) = self.personal_code(uid, code) {
            return Ok(pct);
        }
        // (read before the database is taken)
        let plan = self.plan(pe.plan);
        let read = self.db().with(|c| {
            let Some(pct) = crate::deal::code_pct(c, code, now())? else {
                return Ok(None);
            };
            let why = match &plan {
                Some(p) => crate::deal::refusal(c, code, &buy_of(uid, p, pe), now())?,
                None => None,
            };
            Ok::<_, rusqlite::Error>(Some((pct, why)))
        });
        match read {
            Ok(Some((pct, None))) => Ok(pct),
            Ok(Some((_, Some(why)))) => Err(why),
            Ok(None) => Err("این کد تخفیف معتبر نیست یا به پایان رسیده است.".into()),
            Err(e) => {
                eprintln!("bot: a code was not checked: {}", e);
                Err("این کد الان بررسی نشد؛ چند لحظه بعد دوباره امتحان کنید.".into())
            }
        }
    }
}
