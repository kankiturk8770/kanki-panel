//! The owner's money pages: open orders, what was sold, and the ways to pay
use super::*;

impl Bot {
    /// The orders that wait: receipts to judge first, then the ones not paid yet
    pub(super) async fn orders_page(&self, chat: i64, mid: i64) {
        let ids: Vec<i64> = match self.db().rows(
            "SELECT id FROM orders WHERE status IN ('pending','error','waiting') ORDER BY status='waiting', id DESC LIMIT 15",
            [],
            |r| r.get(0),
        ) {
            Ok(v) => v,
            Err(e) => return self.admin_error(chat, mid, "خواندن سفارش‌ها نشد", &e).await,
        };
        let list: Vec<Order> = ids.iter().filter_map(|id| self.order(*id)).collect();
        if list.is_empty() {
            let t = "🧾 <b>سفارش‌های باز</b>\n\n✅ سفارش بازی نیست.";
            return self.edit(chat, mid, t, Some(ik(vec![to_menu()]))).await;
        }
        let mut rows: Kb = vec![];
        let mut lines = vec![];
        for o in &list {
            let state = match o.status.as_str() {
                "pending" => "👀 منتظر شما",
                "error" => "⚠️ تحویل نشده",
                _ => "⏳ پرداخت نشده",
            };
            lines.push(format!(
                "#{} · {} · {} · {}\n<code>{}</code>",
                o.id,
                method_name(&o.method),
                toman(o.amount),
                state,
                o.tg
            ));
            if o.status != "waiting" {
                rows.push(vec![
                    b(&format!("✅ تأیید #{}", o.id), &format!("ap:{}", o.id)),
                    b(&format!("❌ رد #{}", o.id), &format!("rj:{}", o.id)),
                ]);
            }
        }
        rows.push(to_menu());
        let t = page("🧾 سفارش‌های باز", &[&lines.join("\n\n")]);
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    pub(super) async fn stats_page(&self, chat: i64, mid: i64) {
        let db = self.db();
        let users = db.users();
        let nodes = db.nodes();
        let count = |sql: &str, since: i64| -> i64 {
            db.with(|c| c.query_row(sql, [since], |r| r.get(0)).unwrap_or(0))
        };
        let day = count(
            "SELECT COUNT(*) FROM orders WHERE status='done' AND created>?1",
            now() - 86_400,
        );
        let people = count("SELECT COUNT(*) FROM bot_users WHERE joined>?1", -1);
        let active = users.iter().filter(|u| u.active()).count();
        let r = revenue(db);
        let accounts = [
            fact("اشتراک‌ها", &format!("{} ({} فعال)", users.len(), active)),
            fact(
                "آنلاین",
                &users.iter().filter(|u| u.online > 0).count().to_string(),
            ),
            fact("مصرف کل", &gb_fa(users.iter().map(|u| u.used_gb()).sum())),
            fact(
                "سرورها",
                &format!(
                    "{} از {} آنلاین",
                    nodes.iter().filter(|n| n.online).count(),
                    nodes.len()
                ),
            ),
        ];
        let sales = [
            fact("کاربران ربات", &people.to_string()),
            fact("فروش", &r.count.to_string()),
            fact("فروش 24 ساعت", &day.to_string()),
        ];
        let mut money = vec![format!("💰 درآمد کل: <b>{}</b>", toman(r.toman()))];
        for (n, t, x) in [
            ("💳 کارت", r.card, String::new()),
            (
                "💎 TON",
                r.ton,
                format!(
                    " ({})",
                    ltr(&format!("{} TON", crate::pay::ton_text(r.ton_nano)))
                ),
            ),
            ("⭐️ استارز", r.stars, format!(" ({} ⭐️)", r.star_count)),
        ] {
            if t > 0 {
                money.push(format!("{}: {}{}", n, toman(t), x));
            }
        }
        let t = page(
            "📈 آمار فروش",
            &[&accounts.join("\n"), &sales.join("\n"), &money.join("\n")],
        );
        self.edit(chat, mid, &t, Some(ik(vec![to_menu()]))).await
    }

    /// «💳 روش‌های پرداخت»: a switch a way, and what it needs
    pub(super) async fn pay_page(&self, chat: i64, mid: i64) {
        let db = self.db();
        let rate = match crate::pay::rates(&self.app).await {
            Some(r) => format!(
                "📊 هر {} ≈ <b>{} تومان</b>\n⭐️ هر استارز ≈ <b>{} تومان</b>",
                ltr("TON"),
                crate::pay::group(r.ton_toman()),
                crate::pay::group(crate::pay::star_usd(db) * r.usd_toman)
            ),
            None => "⚠️ قیمت لحظه‌ای خوانده نشد؛ TON و استارز فعلاً بسته‌اند.".into(),
        };
        let facts = [
            fact("شماره کارت", &ltr(&or_dash(&db.get("card_number")))),
            fact("به نام", &or_dash(&db.get("card_holder"))),
            fact("کیف پول TON", &ltr(&or_dash(&db.get("ton_address")))),
        ];
        let rows = vec![
            vec![
                self.switch("card_on"),
                b("✏️ شماره", "set:card_number"),
                b("✏️ نام", "set:card_holder"),
            ],
            vec![
                self.switch("ton_on"),
                b("✏️ آدرس", "set:ton_address"),
                b("✏️ کلید شبکه", "set:toncenter_key"),
            ],
            vec![
                self.switch("stars_on"),
                b("✏️ دلارِ هر استارز", "set:star_usd"),
            ],
            vec![b("✏️ نرخ دستی دلار", "set:usd_rate")],
            to_menu(),
        ];
        let t = page(
            "💳 روش‌های پرداخت",
            &[
                &facts.join("\n"),
                &rate,
                "👇 برای روشن یا خاموش کردن بزنید:",
            ],
        );
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }
}

/// A way of paying, for the owner
fn method_name(m: &str) -> &'static str {
    match m {
        "ton" => "💎 TON",
        "stars" => "⭐️ استارز",
        _ => "💳 کارت",
    }
}
