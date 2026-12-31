//! What the gift section says: the message people get, and the buttons that put a gift or a code together
use super::*;

pub(super) fn applies_text(a: &str) -> &'static str {
    match a {
        "new" => "خرید جدید",
        "renew" => "تمدید",
        _ => "خرید و تمدید",
    }
}

pub(super) fn tiers_text(tiers: &[&str]) -> String {
    if tiers.is_empty() {
        return "همه".into();
    }
    let v: Vec<&str> = tiers.iter().map(|t| crate::shop::service_name(t)).collect();
    v.join("، ")
}

pub(super) fn valid_text(days: i64) -> String {
    match days {
        0 => "همیشه".into(),
        n => format!("{} روز", n),
    }
}

/// What a customer reads about a code
pub(super) struct CodeFacts {
    pub(super) pct: i64,
    pub(super) applies: String,
    tiers: String,
    /// "" = it does not end
    until: String,
    /// made for one person
    pub(super) only: bool,
}

impl CodeFacts {
    pub(super) fn of(d: &Draft) -> CodeFacts {
        CodeFacts {
            pct: d.pct,
            applies: d.applies.into(),
            tiers: d.tiers.join(","),
            until: if d.valid == 0 {
                String::new()
            } else {
                crate::util::fa_datetime(now() + d.valid * 86_400).0
            },
            only: matches!(d.to, To::One(_)),
        }
    }

    pub(super) fn read(db: &crate::db::Db, code: &str) -> Option<CodeFacts> {
        use rusqlite::OptionalExtension;
        db.with(|c| {
            c.query_row(
                "SELECT percent, applies, tiers, COALESCE(expires,0), tg<>0 FROM discounts WHERE code=?1",
                [code],
                |r| {
                    let ends: i64 = r.get(3)?;
                    Ok(CodeFacts {
                        pct: r.get(0)?,
                        applies: r.get(1)?,
                        tiers: r.get(2)?,
                        until: if ends > 0 {
                            crate::util::fa_datetime(ends).0
                        } else {
                            String::new()
                        },
                        only: r.get(4)?,
                    })
                },
            )
            .optional()
        })
        .unwrap_or_else(|e| {
            eprintln!("bot: code {} not read: {}", code, e);
            None
        })
    }

    /// The tiers it is for (none = every one)
    fn tiers(&self) -> Vec<&str> {
        self.tiers.split(',').filter(|x| !x.is_empty()).collect()
    }

    pub(super) fn is_for(&self, service: &str) -> bool {
        let tiers = self.tiers();
        tiers.is_empty() || tiers.contains(&service)
    }

    /// «🎟 دریافت 20% تخفیف Kanki VPN»: the button that brings the code along
    pub(super) fn button(&self) -> String {
        let of = match self.tiers()[..] {
            [one] => format!(" {}", ltr(crate::shop::service_name(one))),
            _ => String::new(),
        };
        format!("🎟 دریافت {} تخفیف{}", pct_fa(self.pct), of)
    }

    pub(super) fn text(&self, code: &str) -> String {
        let tiers = self.tiers();
        let mut v = vec![
            fact("کد", &format!("<code>{}</code>", esc(code))),
            fact("تخفیف", &pct_fa(self.pct)),
            fact("برای", applies_text(&self.applies)),
        ];
        if !tiers.is_empty() {
            v.push(fact("سرویس", &tiers_text(&tiers)));
        }
        if !self.until.is_empty() {
            v.push(fact("اعتبار تا", &ltr(&self.until)));
        }
        v.join("\n")
    }
}

/// How a code is used: its button does it, or (one that no button can carry) it is typed
fn how_used(code: &str) -> &'static str {
    if code_word(code).is_some() {
        "👇 دکمه‌ی زیر را بزنید؛ تخفیف خودش روی قیمت‌ها حساب می‌شود."
    } else {
        "✅ کد را در صفحه‌ی پرداخت وارد کنید."
    }
}

/// The channel's post of a code: the owner's own words (without them, what it gives), then what it is good for
pub(super) fn post(code: &str, f: &CodeFacts, note: &str) -> String {
    let head = if note.trim().is_empty() {
        format!("<b>{}</b>", f.button().replace("دریافت ", ""))
    } else {
        esc(note)
    };
    format!("{}\n\n{}\n\n{}", head, f.text(code), how_used(code))
}

/// The message of a gift or a code: what it is, then the owner's own words
pub(super) fn message(
    gb: f64,
    days: i64,
    code: &str,
    facts: Option<&CodeFacts>,
    note: &str,
) -> String {
    let note = esc(note);
    match facts.filter(|_| !code.is_empty()) {
        Some(f) => page(
            "🎟 کد تخفیف برای شما",
            &[&note, &f.text(code), how_used(code)],
        ),
        None => page(
            "🎁 یک هدیه برای شما",
            &[&note, &fact("هدیه", &gift_text(days, gb))],
        ),
    }
}

/// A button that is the draft's value now has a tick in the place of its icon (a button shows one)
pub(super) fn mark(on: bool, text: &str, data: &str) -> (String, String) {
    if on {
        let words = crate::buttons::without_lead_emoji(text);
        b(&format!("✅ {}", words), data)
    } else {
        b(text, data)
    }
}

pub(super) fn gift_rows(d: &Draft) -> Kb {
    vec![
        vec![
            mark(d.to == To::All, "👥 همه", "g:to:all"),
            mark(d.to == To::Buyers, "🛒 خریدارها", "g:to:buyers"),
            mark(d.to == To::Due, "⏳ موعد تمدید", "g:to:due"),
        ],
        [1, 2, 5, 10]
            .iter()
            .map(|n| b(&format!("+{} گیگ", n), &format!("g:gb:{}", n)))
            .collect(),
        [1, 2, 3, 7]
            .iter()
            .map(|n| b(&format!("+{} روز", n), &format!("g:day:{}", n)))
            .collect(),
        vec![b("✏️ مقدار دلخواه", "g:own"), b("♻️ صفر کردن", "g:zero")],
    ]
}

/// Where a code is sent
pub(super) fn send_row(to: Option<To>) -> Vec<(String, String)> {
    vec![
        mark(to == Some(To::Channel), "📢 کانال", "g:to:channel"),
        mark(to == Some(To::All), "👥 کاربران ربات", "g:to:all"),
        mark(to == Some(To::Due), "⏳ موعد تمدید", "g:to:due"),
    ]
}

pub(super) fn code_rows(d: &Draft) -> Kb {
    let mut rows: Kb = vec![];
    if !d.made {
        const PCTS: [i64; 4] = [10, 20, 30, 50];
        let own = !PCTS.contains(&d.pct);
        let own_text = if own {
            format!("{}%", d.pct)
        } else {
            "✏️ دلخواه".into()
        };
        rows.push(
            PCTS.iter()
                .map(|n| mark(d.pct == *n, &format!("{}%", n), &format!("g:pct:{}", n)))
                .chain([mark(own, &own_text, "g:opct")])
                .collect(),
        );
        rows.push(vec![
            mark(d.applies == "all", "خرید و تمدید", "g:for:all"),
            mark(d.applies == "new", "خرید", "g:for:new"),
            mark(d.applies == "renew", "تمدید", "g:for:renew"),
        ]);
        rows.push(
            SERVICES
                .iter()
                .map(|s| {
                    mark(
                        d.tiers.contains(&s.0),
                        crate::shop::service_name(s.0),
                        &format!("g:tier:{}", s.0),
                    )
                })
                .collect(),
        );
        rows.push(
            [
                (0, "نامحدود"),
                (10, "10 بار"),
                (50, "50 بار"),
                (100, "100 بار"),
            ]
            .iter()
            .map(|(n, t)| mark(d.uses == *n, t, &format!("g:uses:{}", n)))
            .collect(),
        );
        rows.push(
            [
                (1, "1 روز"),
                (3, "3 روز"),
                (7, "7 روز"),
                (30, "30 روز"),
                (0, "همیشه"),
            ]
            .iter()
            .map(|(n, t)| mark(d.valid == *n, t, &format!("g:valid:{}", n)))
            .collect(),
        );
        rows.push(vec![
            mark(d.once, "هر نفر یک بار", "g:once"),
            b("✏️ نام کد", "g:name"),
        ]);
    }
    rows.push(send_row(Some(d.to)));
    rows.push(vec![
        mark(d.to == To::Buyers, "🛒 خریدارها", "g:to:buyers"),
        mark(d.to == To::Nobody, "💾 فقط بساز", "g:to:nobody"),
    ]);
    rows
}
