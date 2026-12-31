//! The owner's pages of the free trial: its kinds, each with its own size, the offer at the end, the texts, and a new start
//! for everybody
use super::*;
use crate::access::Tier;

/// The sizes on buttons: megabytes and hours (any other is typed)
const VOLUMES: [i64; 6] = [200, 500, 1024, 2048, 3072, 5120];
const TIMES: [i64; 6] = [2, 6, 24, 48, 72, 168];

impl Bot {
    pub(super) async fn trial_page(&self, chat: i64, mid: i64) {
        let pct = self.num_set("trial_offer_pct", 0, 90);
        let offer = if pct > 0 {
            let time = hours_fa(self.num_set("trial_offer_hours", 1, 720));
            format!(
                "{} تا {} (کد {})",
                pct_fa(pct),
                time,
                ltr(&self.test_code())
            )
        } else {
            "خاموش".into()
        };
        let mut facts: Vec<String> = TRIAL_WAYS
            .iter()
            .map(|(tier, key, _)| {
                let (mb, hours) = self.trial_size(*tier);
                let size = format!("{} · {}", mb_fa(mb), hours_fa(hours));
                let now = if self.db().on(key) {
                    &size
                } else {
                    "خاموش"
                };
                fact(&tier_name(*tier), now)
            })
            .collect();
        facts.push(fact("تخفیف آخر تست", &offer));
        // what keeps a kind that is on from being offered, or from being of use
        for (tier, key, _) in TRIAL_WAYS.iter().filter(|w| self.db().on(w.1)) {
            if !crate::api::tier_open(&self.app, *tier) {
                facts.push(format!(
                    "⚠️ {}: سروری ندارد و نشان داده نمی‌شود",
                    tier_name(*tier)
                ));
            } else if *key == "trial_vip"
                && self.app_dl_target("a").is_none()
                && self.app_dl_target("w").is_none()
            {
                facts.push("⚠️ فایل یا لینک اپ در ربات نیست (تنظیمات › فایل‌های اپ)".into());
            }
        }
        let mut rows = vec![vec![self.switch("trial_on")]];
        // (two in a row: the longest name is cut in a third of the width)
        rows.extend(TRIAL_WAYS.chunks(2).map(|pair| {
            pair.iter()
                .map(|w| {
                    b(
                        &format!("⚙️ {}", ltr(w.0.label())),
                        &format!("tq:{}", w.0.as_str()),
                    )
                })
                .collect()
        }));
        rows.push(vec![
            b("✏️ درصد تخفیف", "set:trial_offer_pct"),
            b("✏️ مهلت تخفیف", "set:trial_offer_hours"),
        ]);
        rows.push(vec![
            b("📝 متن صفحه‌ی تست", "tv:txt_trial"),
            b("📝 متن تحویل", "tv:txt_trial_ready"),
        ]);
        let me = self.my_username().await;
        if !me.is_empty() {
            let link = format!("copy:https://t.me/{}?start=trial", me);
            rows.push(vec![b("📋 کپی لینک مستقیم تست", &link)]);
        }
        rows.push(vec![b("♻️ شروع دوباره برای همه", "tq:new")]);
        rows.push(vec![b("⬅️ تنظیمات", "a:set")]);
        let t = page(
            "🎁 تست رایگان",
            &[
                &facts.join("\n"),
                "▫️ هر حساب تلگرام فقط یک تست می‌گیرد؛ نوعش را خودش انتخاب می‌کند.",
                "👇 حجم و مدت هر تست در صفحه‌ی خودش است:",
            ],
        );
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    /// One kind: on or off, and its size
    async fn trial_kind_page(&self, chat: i64, mid: i64, tier: Tier, switch: &str) {
        let (mb, hours) = self.trial_size(tier);
        let kind = tier.as_str();
        let pick = |of: &str, now: i64, all: &[i64], text: fn(i64) -> String| {
            let all: Vec<_> = all
                .iter()
                .map(|n| mark(now == *n, &text(*n), &format!("tq:{}:{}:{}", kind, of, n)))
                .collect();
            all.chunks(3).map(<[_]>::to_vec).collect::<Kb>()
        };
        let mut rows = vec![vec![self.switch(switch)]];
        rows.extend(pick("mb", mb, &VOLUMES, mb_fa));
        rows.extend(pick("hours", hours, &TIMES, hours_fa));
        rows.push(vec![
            b("✏️ حجم دلخواه", &format!("set:trial_{}_mb", kind)),
            b("✏️ مدت دلخواه", &format!("set:trial_{}_hours", kind)),
        ]);
        rows.push(vec![b("⬅️ تست رایگان", "a:trial")]);
        let facts = [fact("حجم", &mb_fa(mb)), fact("مدت", &hours_fa(hours))].join("\n");
        let t = page(
            &format!("🎁 تست {}", ltr(tier.label())),
            &[&facts, "▫️ تغییر حجم و مدت برای تست‌های بعدی است."],
        );
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    /// `tq:<kind>` its page, `tq:<kind>:mb:<n>` | `tq:<kind>:hours:<n>` a size from its button; `tq:new` the question of a
    /// new start, `tq:go` its yes
    pub(super) async fn trial_set(&self, chat: i64, mid: i64, rest: &str) {
        let (what, v) = rest.split_once(':').unwrap_or((rest, ""));
        if let Some((tier, switch, _)) = TRIAL_WAYS.iter().find(|w| w.0.as_str() == what) {
            let (of, v) = v.split_once(':').unwrap_or((v, ""));
            let n: i64 = v.parse().unwrap_or(0);
            if (of == "mb" && VOLUMES.contains(&n)) || (of == "hours" && TIMES.contains(&n)) {
                self.db().set(&format!("trial_{}_{}", what, of), v);
            }
            return self.trial_kind_page(chat, mid, *tier, switch).await;
        }
        match what {
            "new" => return self.trial_ask_anew(chat, mid).await,
            "go" => {
                let back = Some(ik(vec![vec![b("⬅️ تست رایگان", "a:trial")]]));
                let t = match self.trials_anew().await {
                    Ok(n) => page(
                        "✅ تست برای همه از نو باز شد",
                        &[
                            &fact("دوباره می‌توانند بگیرند", &format!("{} نفر", n)),
                            "▫️ با «📣 پیام همگانی» می‌توانید خبرشان کنید.",
                        ],
                    ),
                    Err(e) => page("⚠️ انجام نشد", &[&format!("<code>{}</code>", esc(&e))]),
                };
                return self.edit(chat, mid, &t, back).await;
            }
            _ => {}
        }
        self.trial_page(chat, mid).await
    }

    async fn trial_ask_anew(&self, chat: i64, mid: i64) {
        let had = self
            .db()
            .count("SELECT COUNT(*) FROM bot_users WHERE trial_used<>0");
        let t = page(
            "♻️ تست برای همه از نو باز شود؟",
            &[
                &fact("تا حالا تست گرفته‌اند", &format!("{} نفر", had)),
                "▫️ همه‌ی این‌ها می‌توانند یک بار دیگر تست بگیرند.\n▫️ تست‌هایی که الان فعال‌اند دست نمی‌خورند.",
            ],
        );
        let rows = vec![
            vec![b("✅ بله، از نو باز شود", &format!("@{}@tq:go", GREEN))],
            vec![b("⬅️ بازگشت", "a:trial")],
        ];
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }
}
