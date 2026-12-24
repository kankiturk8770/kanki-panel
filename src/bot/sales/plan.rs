use super::*;

/// May account `u` be renewed with a plan of `service`? Only within its own tier (a free trial, which a purchase
/// turns into a full account, takes any); a move to another tier goes through the upgrade (upgrade.rs), priced with
/// its trade-in credit.
pub(crate) fn renews_with(u: &User, service: &str) -> bool {
    u.notes == "trial" || u.tier() == crate::access::Tier::of_service(service)
}

/// The largest volume and period an admin types in the bot (the panel's plan form takes the same)
pub(super) const MAX_PLAN_GB: f64 = 100_000.0;

pub(super) const MAX_PLAN_DAYS: f64 = 36_500.0;

/// One field of a listed plan as an admin types it: (column, value), checked. «-» clears a text field.
pub(super) fn plan_field(
    f: &str,
    v: &str,
) -> Result<(&'static str, rusqlite::types::Value), String> {
    use rusqlite::types::Value as V;
    let v = v.trim();
    let clear = v == "-" || v == "—";
    let int = |col: &'static str, lo: f64, hi: f64| {
        bounded(v, lo, hi)
            .filter(|x| x.fract() == 0.0)
            .map(|x| (col, V::Integer(x as i64)))
            .ok_or_else(|| format!("{} عدد صحیح {} تا {}", col, lo, hi))
    };
    let real = |col: &'static str, hi: f64| {
        bounded(v, 0.0, hi)
            .map(|x| (col, V::Real(x)))
            .ok_or_else(|| format!("{} عدد 0 تا {}", col, hi))
    };
    let text = |col: &'static str, max: usize, empty_ok: bool| {
        let t = if clear { "" } else { v };
        if (!empty_ok && t.is_empty()) || t.chars().count() > max {
            Err(format!(
                "{}: حداکثر {} حرف{}",
                col,
                max,
                if empty_ok { "" } else { "، خالی نه" }
            ))
        } else {
            Ok((col, V::Text(t.to_string())))
        }
    };
    match f {
        "name" => text("name", 80, false),
        "badge" => text("badge", 24, true),
        "days" => int("days", 0.0, MAX_PLAN_DAYS),
        "conns" => int("conns", 1.0, 100.0),
        "toman" => int("toman", 0.0, 1e9),
        "old_toman" => int("old_toman", 0.0, 1e9),
        "gb" => real("gb", MAX_PLAN_GB),
        _ => Err("unknown field".into()),
    }
}

/// A plan in the admin's list, short: "🟢 🚀 30GB | یک‌ماهه | 85,000 ت"
pub(super) fn plan_label(p: &Plan, active: bool) -> String {
    let vol = if p.gb > 0.0 {
        gb_fa(p.gb)
    } else {
        "نامحدود".into()
    };
    let dur = match p.days {
        0 => "نامحدود".to_string(),
        30 => "یک‌ماهه".to_string(),
        d if d % 30 == 0 => format!("{} ماهه", d / 30),
        d => format!("{} روزه", d),
    };
    let users = if p.conns > 1 {
        format!(" | {} کاربره", p.conns)
    } else {
        String::new()
    };
    // one icon a button: the state first, the service's icon after the price
    format!(
        "{} {} | {}{} | {} · {}",
        if active { "🟢" } else { "⚪️" },
        vol,
        dur,
        users,
        fa_price(p.toman),
        tier_icon(crate::access::Tier::of_service(&p.service))
    )
}

#[derive(Clone)]
pub(super) struct Plan {
    pub(super) id: i64,
    pub(super) name: String,
    pub(super) days: i64,
    pub(super) gb: f64,
    pub(super) toman: i64,
    pub(super) conns: i64,
    /// "" for a plan of the shop; an upgrade's invoice names its account here (`crate::upgrade::target`)
    pub(super) category: String,
    /// made for one custom purchase (any volume and days, from the mini app): never listed, still payable
    pub(super) custom: bool,
    /// deleted by the admin, kept only for a purchase that is still open (`plans::GONE`)
    pub(super) gone: bool,
    /// the tier it sells (3.78): "vip" (every protocol and the Kanki app), "pro" (+ AmneziaVPN / WireGuard) or
    /// "basic" (only the V2Ray subscription)
    pub(super) service: String,
    /// its label in the shop («🔥 پیشنهاد ویژه»), '' = none
    pub(super) badge: String,
    /// a higher price shown struck through (0 = none)
    pub(super) old_toman: i64,
}

/// The tier's short name for one line («🔸 V2Ray», «🔹 Amnezia و WireGuard», «⚡ Kanki VPN»), a Latin name isolated
pub(super) fn tier_name(t: crate::access::Tier) -> String {
    let (icon, name) = t.badge().split_once(' ').unwrap_or(("", t.badge()));
    if name.is_ascii() {
        format!("{} {}", icon, ltr(name))
    } else {
        t.badge().to_string()
    }
}

/// What a plan is, one thing a line, built from its numbers (never its stored name)
pub(super) fn plan_facts(p: &Plan) -> String {
    [
        fact(
            "سرویس",
            &tier_name(crate::access::Tier::of_service(&p.service)),
        ),
        fact(
            "حجم",
            &if p.gb > 0.0 {
                gb_fa(p.gb)
            } else {
                "نامحدود".into()
            },
        ),
        fact(
            "مدت",
            &if p.days > 0 {
                format!("{} روز", p.days)
            } else {
                "بدون پایان".into()
            },
        ),
        fact("کاربر همزمان", &p.conns.max(1).to_string()),
    ]
    .join("\n")
}

/// The tier's icon alone (beside a service in «سرویس‌های من»)
pub(super) fn tier_icon(t: crate::access::Tier) -> &'static str {
    t.badge().split(' ').next().unwrap_or_default()
}

/// The apps that fit a tier, in the order they are recommended: v = a V2Ray app, k = the Kanki app (VIP only),
/// z = AmneziaVPN, g = WireGuard (PRO and VIP)
pub(super) fn tier_apps(t: crate::access::Tier) -> &'static [&'static str] {
    match t {
        crate::access::Tier::Basic => &["v"],
        crate::access::Tier::Pro => &["z", "v", "g"],
        crate::access::Tier::Vip => &["k", "z", "v", "g"],
    }
}

/// The three tiers a plan can sell, in the shop's order: (tier, its full-width button, the head of its plans). What each one
/// is for and on which devices, never a core's name. Each Latin name is isolated (U+2066 … U+2069), so Telegram on Android,
/// iOS and desktop never reverses the line.
pub(super) const SERVICES: &[(&str, &str, &str)] = &[
    ("vip", "\u{200F}⚡ اپ اختصاصی \u{2066}Kanki VPN\u{2069} (اندروید و ویندوز)",
     "⚡ <b>اپلیکیشن اختصاصی \u{2066}Kanki VPN\u{2069}</b> (اندروید و ویندوز)\n\nاتصال با یک کلیک، بدون نیاز به کپی کانفیگ.\n\n✨ <b>امکانات</b>\n▫️ حالت گیمینگ با پینگ ثابت\n▫️ \u{2066}DNS\u{2069} اختصاصی\n▫️ سیستم هوشمند عبور از اختلال\n▫️ سرورهای خلوت و پرسرعت\n\n🔑 کد فعال‌سازی بلافاصله پس از پرداخت تحویل داده می‌شود.\n🍎 برای آیفون، سرویس \u{2066}V2Ray\u{2069} یا \u{2066}Amnezia\u{2069} را انتخاب کنید."),
    ("pro", "\u{200F}🔹 \u{2066}Amnezia\u{2069} و \u{2066}WireGuard\u{2069} (همه‌ی دستگاه‌ها)",
     "🔹 <b>اشتراک حرفه‌ای \u{2066}Amnezia\u{2069} و \u{2066}WireGuard\u{2069}</b>\n\nبالاترین پایداری در زمان اختلالات شدید اینترنت، اتصال با یک فایل آماده؛ گزینه‌ای ایده‌آل برای گیمرها و کاربران آیفون.\n\n📱 دستگاه‌ها: آیفون · اندروید · ویندوز\n📲 برنامه‌ها: \u{2066}AmneziaVPN · AmneziaWG · WireGuard\u{2069}"),
    ("basic", "\u{200F}🔸 اشتراک \u{2066}V2Ray\u{2069} (به‌صرفه، همه‌ی دستگاه‌ها)",
     "🔸 <b>اشتراک استاندارد \u{2066}V2Ray\u{2069}</b>\n\nلینک اشتراک پرسرعت با قابلیت سوییچ خودکار روی چند لوکیشن؛ عالی برای وب‌گردی، یوتیوب، اینستاگرام و دانلود.\n\n📱 دستگاه‌ها: همه‌ی دستگاه‌ها (آیفون · اندروید · ویندوز · مک)\n📲 برنامه‌ها: \u{2066}V2Box · v2rayNG · v2rayN\u{2069}"),
];

/// 3.82: a tier's head with its locations: the exit countries of the servers tagged for it in the panel
/// (`allowed_tiers`), flag and Persian name, «   ·   » between them; no block when the tier has no server yet
pub(super) fn tier_head(app: &crate::App, svc: &str) -> String {
    let head = SERVICES
        .iter()
        .find(|s| s.0 == svc)
        .map(|s| s.2)
        .unwrap_or("");
    let locs = crate::api::tier_locations(app, crate::access::Tier::of_service(svc));
    if locs.is_empty() {
        return head.to_string();
    }
    let line = locs
        .iter()
        .map(|(_, f, n)| format!("{} {}", f, n))
        .collect::<Vec<_>>()
        .join("   ·   ");
    format!("{}\n\n{}📍 لوکیشن‌ها:\n{}{}", head, RLM, RLM, line)
}

/// A plan's button inside its category, one a row, short enough for a phone: its size and price, and what its badge says
/// beside its icon: «🔥 80 گیگ · 30 روزه · 2 کاربر | 200,000 ت (پرفروش)»
pub(super) fn plan_button(p: &Plan) -> String {
    let vol = if p.gb > 0.0 {
        gb_fa(p.gb)
    } else {
        "نامحدود".into()
    };
    let dur = if p.days > 0 {
        format!("{} روزه", p.days)
    } else {
        "نامحدود".into()
    };
    let (mark, says) = match p.badge.trim().split_once(' ') {
        Some((icon, says)) if icon_word(icon) => (icon, says.trim()),
        _ if icon_word(p.badge.trim()) => (p.badge.trim(), ""),
        _ => ("", p.badge.trim()),
    };
    let t = format!(
        "{} · {} · {} کاربر | {}",
        vol,
        dur,
        p.conns.max(1),
        fa_price(p.toman)
    );
    let mut out = String::from(RLM);
    if !mark.is_empty() {
        out.push_str(mark);
        out.push(' ');
    }
    out.push_str(&t);
    if !says.is_empty() {
        out.push_str(&format!(" ({})", says));
    }
    out
}

/// Every plan with whether it is on sale (active = 1; custom ones are active = 2)
pub(super) fn all_plans(db: &crate::db::Db) -> Vec<(Plan, bool)> {
    // kept while the database is unchanged (a new custom plan, an admin's edit: computed afresh at once)
    db.memo("bot_all_plans", crate::db::MEMO_TTL, || all_plans_now(db))
}

pub(super) fn all_plans_now(db: &crate::db::Db) -> Vec<(Plan, bool)> {
    let read = db.rows("SELECT id,name,COALESCE(days,0),COALESCE(gb,0),COALESCE(toman,0),COALESCE(conns,1),COALESCE(active,1),COALESCE(category,''),COALESCE(service,'vip'),COALESCE(badge,''),COALESCE(old_toman,0) FROM plans ORDER BY toman", [], |r| {
        let active: i64 = r.get(6)?;
        Ok((Plan {
            id: r.get(0)?, name: r.get(1)?, days: r.get(2)?, gb: r.get(3)?, toman: r.get(4)?, conns: r.get(5)?,
            category: r.get(7)?, custom: active == 2, gone: active == crate::plans::GONE,
            service: crate::api::plan_service(&r.get::<_, String>(8)?),
            badge: r.get(9)?, old_toman: r.get(10)?,
        }, active == 1))
    });
    // nothing is on sale while the plans cannot be read (never a price from half a list)
    read.unwrap_or_else(|e| {
        eprintln!("bot: plans not read: {}", e);
        vec![]
    })
}

impl Bot {
    /// Whether a pending purchase may pay plan `p`: an upgrade plan only as the upgrade of its own account, and an
    /// upgrade only with its plan
    pub(super) fn plan_fits(&self, p: &Plan, pe: &Pending) -> bool {
        match crate::upgrade::target(&p.category) {
            Some(t) => pe.kind == "upgrade" && pe.target == t,
            None if pe.kind == "renew" && pe.target > 0 => self
                .db()
                .user(pe.target)
                .is_some_and(|u| renews_with(&u, &p.service)),
            None => pe.kind != "upgrade",
        }
    }

    pub(super) fn plans(&self, only_active: bool) -> Vec<(Plan, bool)> {
        all_plans(self.db())
            .into_iter()
            .filter(|(p, a)| (*a && !p.custom) || !only_active)
            .collect()
    }

    pub(super) fn plan(&self, id: i64) -> Option<Plan> {
        self.plans(false)
            .into_iter()
            .map(|x| x.0)
            .find(|p| p.id == id)
    }

    /// A plan that is on sale now. A button can carry any plan id (an old message, or a client that
    /// makes its own buttons): a plan the admin switched off must not be bought. `plan` stays for orders
    /// already placed.
    pub(super) fn plan_on_sale(&self, id: i64) -> Option<Plan> {
        all_plans(self.db())
            .into_iter()
            .find(|(p, a)| p.id == id && (*a || p.custom))
            .map(|x| x.0)
            // the row of an earlier custom purchase is for sale only at today's price
            .filter(|p| {
                !p.custom
                    || crate::upgrade::target(&p.category).is_some()
                    || crate::shop::custom_good(
                        self.db(),
                        &p.service,
                        p.gb,
                        p.days,
                        p.conns,
                        p.toman,
                    )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3.85: what an admin types for a plan, an account or a code is a finite number in range, never a default
    #[test]
    fn typed_numbers_are_finite_and_in_range() {
        assert_eq!(bounded(" 30 ", 0.0, MAX_PLAN_DAYS), Some(30.0));
        for bad in ["NaN", "inf", "-1", "1e9", "abc", ""] {
            assert_eq!(bounded(bad, 0.0, MAX_PLAN_DAYS), None, "{}", bad);
        }
        use rusqlite::types::Value as V;
        assert_eq!(plan_field("days", "30"), Ok(("days", V::Integer(30))));
        assert!(
            plan_field("days", "1.5").is_err()
                && plan_field("days", "99999").is_err()
                && plan_field("conns", "0").is_err()
        );
        assert!(plan_field("gb", "NaN").is_err() && plan_field("gb", "-3").is_err());
        assert!(plan_field("name", "-").is_err() && plan_field("name", &"x".repeat(81)).is_err());
        assert!(
            plan_field("active", "2").is_err(),
            "only the listed columns"
        );
    }

    #[test]
    fn a_download_link_is_a_plain_https_url() {
        assert_eq!(
            https_link(" https://example.com/k.apk "),
            Some("https://example.com/k.apk".into())
        );
        for bad in [
            "http://example.com/k.apk",
            "https://",
            "https:///x",
            "https://a b.com/",
            "https://x.com/\"\u{3e}",
            "https://user@evil.com/",
            "javascript:alert(1)",
        ] {
            assert_eq!(https_link(bad), None, "{}", bad);
        }
    }
}
