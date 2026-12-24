use super::*;
use crate::upgrade::{Basis, Quote};

/// The button of a mid-cycle upgrade under an account
pub(super) const UPGRADE_BTN: &str = "⬆️ ارتقا به سطح بالاتر";

/// Why an upgrade cannot be offered, for the customer (`crate::upgrade::refusal` / `quote`)
fn upgrade_why(e: &str) -> &'static str {
    match e {
        "trial" => "تست رایگان ارتقا ندارد؛ از «خرید اشتراک جدید» یک پلن انتخاب کنید.",
        "top" => "این اشتراک در بالاترین سطح (⚡ Kanki VPN) است.",
        "inactive" => "اول اشتراک را تمدید کنید، بعد ارتقا دهید.",
        "plan" => "این پلن برای ارتقای این اشتراک ارائه نمی‌شود.",
        _ => "این اشتراک پیدا نشد.",
    }
}

/// The upgrade menu of account `u`: what is left of it, how the credit works, one full-width button a target
/// plan with the price to pay (each Latin name and number isolated)
pub(super) fn upgrade_menu(u: &User, bs: &Basis, qs: &[Quote], back: &str) -> (String, Value) {
    let end = if qs.is_empty() {
        "⚠️ الان پلنی برای ارتقا موجود نیست."
    } else {
        "👇 پلن جدید را انتخاب کنید:"
    };
    let t = page(
        "⬆️ ارتقا به سطح بالاتر",
        &[
            &[
                fact("اشتراک", &ltr(&esc(&u.username))),
                fact("سرویس فعلی", &tier_name(u.tier())),
                fact(
                    "باقی‌مانده",
                    &format!("{} روز · {}", bs.remaining_days.floor() as i64, left_gb(u)),
                ),
            ]
            .join("\n"),
            "🎁 ارزش باقی‌مانده از قیمت پلن جدید کم شده است.\n🔄 دوره و حجم از نو شروع می‌شود.",
            end,
        ],
    );
    let mut rows: Kb = qs
        .iter()
        .map(|q| {
            let what = format!(
                "{}{} · {} · {} روز · {} کاربر | {}",
                RLM,
                tier_name(q.tier),
                gb_fa(q.gb),
                q.days,
                q.users,
                fa_price(q.payable)
            );
            vec![b(&what, &format!("upq:{}:{}", u.id, q.plan_id))]
        })
        .collect();
    rows.push(vec![b(back, &format!("acc:{}", u.id))]);
    (t, ik(rows))
}

impl Bot {
    /// `upg:<account>`: the plans of the tiers above one of the customer's own accounts, with their credit
    pub(super) async fn upgrade_page(&self, uid: i64, chat: i64, mid: i64, qid: &str, id: i64) {
        let Some(u) = self.db().user(id).filter(|u| u.tg_id == uid) else {
            return self.answer(qid, upgrade_why(""), true).await;
        };
        match crate::upgrade::quotes(self.db(), &u, now()) {
            Ok((bs, qs)) => {
                let (t, kb) = upgrade_menu(&u, &bs, &qs, &self.bt("back"));
                self.edit(chat, mid, &t, Some(kb)).await;
            }
            Err(e) => self.answer(qid, upgrade_why(&e), true).await,
        }
    }

    /// `upq:<account>:<target plan>`: the invoice of that upgrade, then the payment methods
    pub(super) async fn upgrade_tap(&self, uid: i64, qid: &str, id: i64, plan: i64) {
        if let Err(e) = self.start_upgrade(uid, id, plan).await {
            self.answer(qid, upgrade_why(&e), true).await;
        }
    }

    /// An upgrade of the customer's account `id` to the listed plan `plan` of a higher tier (also from the mini app): the
    /// payable price (the plan's less the trade-in credit) as a hidden plan, then the invoice and the payment methods in
    /// the chat as for any plan. Ok(false) when the bot could not message the customer; Err says why it cannot be upgraded.
    pub(crate) async fn start_upgrade(&self, uid: i64, id: i64, plan: i64) -> Result<bool, String> {
        let u = self
            .db()
            .user(id)
            .filter(|u| u.tg_id == uid && uid > 0)
            .ok_or("account")?;
        let (pid, _) = crate::upgrade::invoice(self.db(), &u, plan, now())?;
        self.set_pending(
            uid,
            Pending {
                plan: pid,
                kind: "upgrade",
                target: u.id,
                ..Default::default()
            },
        );
        Ok(self.show_plan(uid, 0, uid).await)
    }
}
