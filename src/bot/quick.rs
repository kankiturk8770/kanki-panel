//! 4.2: «🎉 هدیه و کمپین» of the bot's admin, in the chat: a gift for everyone, a gift for the buyers or a discount, in
//! three taps (what, how much, yes). It is an ordinary campaign of today's occasion (`campaign::quick`), so nobody gets a
//! gift twice and a second tap on «yes» starts nothing.
use super::*;
use crate::campaign::Quick;

/// (callback letter, button, whom it is for)
const KINDS: &[(&str, &str, &str)] = &[
    ("g", "🎁 هدیه به همه", "همه‌ی اشتراک‌های فعال"),
    ("y", "🛒 هدیه به خریدارها", "کسانی که قبلاً خرید کرده‌اند"),
    ("d", "💸 تخفیف خرید و تمدید", "همه‌ی مشتری‌ها"),
];
/// The amounts of the buttons: gigabytes of a gift, percent of a discount
const GB: &[i64] = &[1, 2, 3, 5, 10, 20];
const PCT: &[i64] = &[10, 15, 20, 25, 30, 50];

/// «5 0» of the admin's button or message as a campaign: (volume, days) of a gift, (percent) of a discount
fn read(kind: &str, a: &str, b: &str, note: &str) -> Option<Quick> {
    let (x, days): (f64, i64) = (a.parse().ok()?, b.parse().ok()?);
    if !x.is_finite() || !KINDS.iter().any(|k| k.0 == kind) {
        return None;
    }
    let gift = kind != "d";
    Some(Quick {
        gift,
        buyers: kind == "y",
        gb: if gift { x } else { 0.0 },
        days: if gift { days } else { 0 },
        pct: if gift { 0 } else { x as i64 },
        note: note.to_string(),
    })
}

impl Bot {
    /// The page itself (`a:camp`)
    pub(super) async fn camp_view(&self, chat: i64, mid: i64) {
        let (all, buyers) = crate::campaign::reach(&self.app);
        let (sign, name) = crate::campaign::today(now());
        let mut rows: Kb = KINDS
            .iter()
            .map(|k| vec![b(k.1, &format!("@{}@cq:{}", GREEN, k.0))])
            .collect();
        let mini = crate::miniapp::url(&self.app);
        if mini.starts_with("https://") {
            rows.push(vec![b(
                "🗓 کمپین‌های مناسبتی",
                &format!("webapp:miniapp:{}?admin=bot&tab=camp", mini),
            )]);
        }
        rows.push(vec![b("👤 هدیه به یک نفر", &format!("@{}@a:search", BLUE))]);
        rows.push(vec![b("⬅️ پنل مدیریت", &format!("@{}@adm", RED))]);
        let t = page(
            "🎉 هدیه و کمپین",
            &[
                &[
                    fact("مناسبت امروز", &format!("{} {}", sign, esc(&name))),
                    fact("اشتراک فعال", &all.to_string()),
                    fact("از خریدارها", &buyers.to_string()),
                ]
                .join("\n"),
                "👇 چه می‌خواهید بدهید؟",
            ],
        );
        self.edit(chat, mid, &t, Some(ik(rows))).await;
    }

    /// `cq:<kind>` how much, `cq:<kind>:own` an amount of one's own, `cq:<kind>:<amount>:<days>` is that right,
    /// `cq:<kind>:<amount>:<days>:go` start it
    pub(super) async fn camp_cb(&self, uid: i64, chat: i64, mid: i64, rest: &str) {
        let p: Vec<&str> = rest.split(':').collect();
        let Some(k) = KINDS.iter().find(|k| Some(&k.0) == p.first()) else {
            return self.camp_view(chat, mid).await;
        };
        match p[1..] {
            [] => {
                let discount = k.0 == "d";
                let (list, unit) = if discount {
                    (PCT, "%")
                } else {
                    (GB, " گیگ")
                };
                let mut rows = grid(
                    list.iter()
                        .map(|n| {
                            b(
                                &format!("{}{}", n, unit),
                                &format!("@{}@cq:{}:{}:0", GREEN, k.0, n),
                            )
                        })
                        .collect(),
                    3,
                );
                rows.push(vec![b(
                    "✏️ مقدار دلخواه",
                    &format!("@{}@cq:{}:own", BLUE, k.0),
                )]);
                rows.push(vec![b("⬅️ هدیه و کمپین", &format!("@{}@a:camp", RED))]);
                let t = page(k.1, &[&fact("برای", k.2), "👇 مقدار را انتخاب کنید:"]);
                self.edit(chat, mid, &t, Some(ik(rows))).await;
            }
            ["own"] => {
                self.waits
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(uid, Wait::Camp(k.0.to_string()));
                let how = if k.0 == "d" {
                    "▫️ درصد را بفرستید، مثل <code>35</code>"
                } else {
                    "▫️ گیگ و روز را بفرستید، مثل <code>5 0</code> یا <code>10 7</code>\n▫️ بعد از آن می‌توانید یک متن هم بنویسید"
                };
                let t = page(k.1, &[&fact("برای", k.2), how]);
                self.edit(
                    chat,
                    mid,
                    &t,
                    Some(ik(vec![vec![b(
                        "⬅️ انصراف",
                        &format!("@{}@cq:{}", RED, k.0),
                    )]])),
                )
                .await;
            }
            [a, d] => self.camp_ask(uid, chat, mid, k.0, a, d, "").await,
            [a, d, "go"] => {
                let note = self
                    .camp_notes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&uid)
                    .unwrap_or_default();
                let Some(q) = read(k.0, a, d, &note) else {
                    return self.camp_view(chat, mid).await;
                };
                let done = Some(ik(vec![vec![b(
                    "⬅️ هدیه و کمپین",
                    &format!("@{}@a:camp", RED),
                )]]));
                let id = match crate::campaign::quick(&self.app, &q, now()) {
                    Ok(id) => id,
                    Err(e) => {
                        let t = page("⚠️ شروع نشد", &[&format!("▫️ {}", esc(&e))]);
                        return self.edit(chat, mid, &t, done).await;
                    }
                };
                self.edit(chat, mid, "⏳ در حال انجام…", None).await;
                // now, not at the bot's next minute; what is left of a long list goes on there
                crate::campaign::round(&self.app, self).await;
                let t = if q.gift {
                    page(
                        "✅ هدیه داده شد",
                        &[&[
                            fact("مقدار", &gift_text(q.days, q.gb)),
                            fact(
                                "اشتراک‌ها",
                                &crate::campaign::given(&self.app, id).to_string(),
                            ),
                        ]
                        .join("\n")],
                    )
                } else {
                    page("✅ تخفیف شروع شد", &[&fact("مقدار", &pct_fa(q.pct))])
                };
                self.edit(chat, mid, &t, done).await;
            }
            _ => self.camp_view(chat, mid).await,
        }
    }

    /// The admin's own amount, typed
    pub(super) async fn camp_typed(&self, uid: i64, chat: i64, kind: &str, text: &str) {
        let text = fa_digits(text);
        let mut it = text.split_whitespace();
        let a = it.next().unwrap_or("").trim_end_matches('%').to_string();
        // a second number is the days of a gift; everything after it is the words under the message
        let mut rest: Vec<&str> = it.collect();
        let d = match rest.first().and_then(|x| x.parse::<i64>().ok()) {
            Some(d) if kind != "d" => {
                rest.remove(0);
                d
            }
            _ => 0,
        };
        let note: String = rest.join(" ").chars().take(300).collect();
        self.camp_ask(uid, chat, 0, kind, &a, &d.to_string(), &note)
            .await
    }

    /// «Is that right?»: what is given, to how many, and the message they get
    #[allow(clippy::too_many_arguments)]
    async fn camp_ask(
        &self,
        uid: i64,
        chat: i64,
        mid: i64,
        kind: &str,
        a: &str,
        d: &str,
        note: &str,
    ) {
        let back = vec![b("⬅️ بازگشت", &format!("@{}@cq:{}", RED, kind))];
        let made = read(kind, a, d, note)
            .ok_or_else(|| "مقدار را درست بنویسید.".to_string())
            .and_then(|q| crate::campaign::preview(&q, now()).map(|t| (q, t)));
        let (q, text) = match made {
            Ok(x) => x,
            Err(e) => {
                let t = page("⚠️ این مقدار قبول نشد", &[&format!("▫️ {}", esc(&e))]);
                self.edit(chat, mid, &t, Some(ik(vec![back]))).await;
                return;
            }
        };
        self.camp_notes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(uid, note.to_string());
        let (all, buyers) = crate::campaign::reach(&self.app);
        let facts = if q.gift {
            [
                fact("هدیه", &gift_text(q.days, q.gb)),
                fact(
                    "گیرنده",
                    &format!("{} اشتراک", if q.buyers { buyers } else { all }),
                ),
            ]
            .join("\n")
        } else {
            [fact("تخفیف", &pct_fa(q.pct)), fact("برای", "خرید و تمدید")].join("\n")
        };
        let t = page(
            if q.gift {
                "🎁 این هدیه داده شود؟"
            } else {
                "💸 این تخفیف شروع شود؟"
            },
            &[
                &facts,
                &format!("پیام به مشتری:\n<blockquote>{}</blockquote>", text),
            ],
        );
        self.edit(
            chat,
            mid,
            &t,
            Some(ik(vec![
                vec![b(
                    "✅ بله، شروع کن",
                    &format!("@{}@cq:{}:{}:{}:go", GREEN, kind, a, d),
                )],
                back,
            ])),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::read;

    #[test]
    fn an_amount_is_read_or_refused() {
        let q = read("g", "5", "0", "").unwrap();
        assert!(q.gift && !q.buyers && q.gb == 5.0 && q.days == 0 && q.pct == 0);
        let q = read("y", "2.5", "7", "سلام").unwrap();
        assert!(q.buyers && q.gb == 2.5 && q.days == 7 && q.note == "سلام");
        let q = read("d", "20", "0", "").unwrap();
        assert!(!q.gift && q.pct == 20 && q.gb == 0.0);
        for (k, a, d) in [
            ("g", "x", "0"),
            ("g", "5", "x"),
            ("z", "5", "0"),
            ("g", "inf", "0"),
        ] {
            assert!(read(k, a, d, "").is_none(), "{} {} {}", k, a, d);
        }
    }
}
