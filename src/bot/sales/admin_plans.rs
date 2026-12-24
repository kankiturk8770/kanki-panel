//! The owner's plans, and the price list of the plans customers put together themselves
use super::*;
use crate::access::Tier;
use rusqlite::types::Value as Sql;

/// What is typed for a plan: (column, its button, what to send)
const FIELDS: &[(&str, &str, &str)] = &[
    ("name", "✏️ نام", "نام پلن"),
    ("days", "✏️ مدت", "مدت به روز، مثل 30"),
    ("gb", "✏️ حجم", "حجم به گیگ (0 = نامحدود)"),
    ("conns", "✏️ کاربر", "تعداد کاربر همزمان"),
    ("toman", "✏️ قیمت", "قیمت به تومان"),
    (
        "old_toman",
        "✏️ قیمت خط‌خورده",
        "قیمت خط‌خورده به تومان (0 = بدون آن)",
    ),
    (
        "badge",
        "🏷 برچسب",
        "برچسب پلن در فروشگاه، مثل 🔥 پیشنهاد ویژه (برای حذف، یک خط تیره -)",
    ),
];

/// What the price list can be changed in: (its place in the JSON, the button, what to send)
const PRICES: &[(&str, &str, &str)] = &[
    ("base", "قیمت ماه اول", "قیمت پایه‌ی یک ماه، به تومان"),
    ("month", "هر ماه بعد", "قیمت هر ماه بعدی، به تومان"),
    (
        "user",
        "هر کاربر اضافه",
        "قیمت هر کاربر اضافه در ماه، به تومان",
    ),
    ("factor", "ضریب حجم", "ضریب قیمت حجم، مثل 1 یا 0.9"),
    ("mult", "ضریب کل", "ضریب کل قیمت این سرویس، از 0.5 تا 5"),
];

/// A new plan of the owner's, off until it is ready
const NEW_PLAN: &str = "INSERT INTO plans(name,days,gb,toman,conns,active,service) VALUES('پلن تازه',30,30,0,1,0,'vip')";

fn tier_of(p: &Plan) -> Tier {
    Tier::of_service(&p.service)
}

impl Bot {
    pub(super) async fn plans_page(&self, chat: i64, mid: i64) {
        // the plans of single custom purchases are not the owner's and are never listed
        let mut list = self.plans(false);
        list.retain(|(p, _)| !p.custom && !p.gone);
        // a tier after the other, the cheap ones first
        list.sort_by_key(|(p, _)| {
            let tier = SERVICES.iter().position(|s| s.0 == p.service);
            (tier, p.toman)
        });
        let mut rows: Kb = list
            .into_iter()
            .map(|(p, on)| vec![b(&plan_label(&p, on), &format!("p:see:{}", p.id))])
            .collect();
        rows.push(vec![
            b("➕ پلن تازه", "p:new"),
            b("🎛 پلن دلخواه", "a:price"),
        ]);
        rows.push(vec![b("⚡ برگرداندن پلن‌های اصلی", "p:std")]);
        rows.push(to_menu());
        let t = "📦 <b>پلن‌ها و قیمت</b>\n\n▫️ 🟢 فعال، ⚪️ غیرفعال\n\n👇 پلن را برای ویرایش انتخاب کنید:";
        self.edit(chat, mid, t, Some(ik(rows))).await
    }

    /// `p:<what>[:<plan>[:<field>]]`
    pub(super) async fn plan_cb(&self, uid: i64, chat: i64, mid: i64, rest: &str) {
        let p: Vec<&str> = rest.split(':').collect();
        let id: i64 = p.get(1).and_then(|x| x.parse().ok()).unwrap_or(0);
        // only a plan of the shop: a custom purchase or an upgrade's invoice (2) keeps what it was sold as
        let set = |sql: &str| {
            let sql = format!("UPDATE plans SET {} WHERE id=?1 AND active IN (0,1)", sql);
            self.db().exec(&sql, &[&id])
        };
        let done = match p[0] {
            "new" => {
                let made = self.db().immediate(|c| {
                    c.execute(NEW_PLAN, []).map_err(sqlerr)?;
                    Ok(c.last_insert_rowid())
                });
                return match made {
                    Ok(id) => self.plan_page(chat, mid, id).await,
                    Err(e) => self.admin_error(chat, mid, "پلن ساخته نشد", &e).await,
                };
            }
            "std" => {
                let list: Vec<String> = crate::shop::standard_plans()
                    .iter()
                    .map(|x| format!("• {} · {}", esc(&x.name), toman(x.toman)))
                    .collect();
                let note = "▫️ پلن‌های فعلی کنار می‌روند.\n▫️ سفارش‌ها و اشتراک‌ها دست نمی‌خورند.";
                let t = page("⚡ پلن‌های اصلی", &[&list.join("\n"), note, "👇 ادامه می‌دهید؟"]);
                let rows = vec![
                    vec![b("✅ بله، جایگزین کن", "p:stdy")],
                    vec![b("⬅️ نه", "a:plans")],
                ];
                return self.edit(chat, mid, &t, Some(ik(rows))).await;
            }
            "stdy" => {
                if crate::shop::load_standard(self.db()) == 0 {
                    let why = "هیچ پلنی تغییر نکرد";
                    return self.admin_error(chat, mid, "جایگزینی انجام نشد", why).await;
                }
                return self.plans_page(chat, mid).await;
            }
            "price" => return self.price_cb(uid, chat, mid, &p[1..]).await,
            "f" => {
                let Some(f) = FIELDS.iter().find(|f| Some(&f.0) == p.get(2)) else {
                    return;
                };
                let w = Wait::PlanField(id, f.0.into());
                let t = format!("✏️ {} را بفرستید:", f.2);
                return self
                    .ask_page(uid, chat, mid, w, &t, &format!("p:see:{}", id))
                    .await;
            }
            // a plan with no price is never on sale
            "on" => set("active=CASE WHEN active=0 AND toman>0 THEN 1 ELSE 0 END"),
            "tier" => set("service=CASE COALESCE(service,'vip') WHEN 'basic' THEN 'pro' WHEN 'pro' THEN 'vip' ELSE 'basic' END"),
            "del" => {
                let rows = vec![
                    vec![b("🗑 بله، حذف کن", &format!("p:dely:{}", id))],
                    vec![b("⬅️ نه", &format!("p:see:{}", id))],
                ];
                let t = "⚠️ این پلن حذف شود؟";
                return self.edit(chat, mid, t, Some(ik(rows))).await;
            }
            "dely" => {
                return match self.db().immediate(|c| crate::plans::remove(c, Some(id))) {
                    Ok(_) => self.plans_page(chat, mid).await,
                    Err(e) => self.admin_error(chat, mid, "پلن حذف نشد", &e).await,
                }
            }
            _ => Ok(0),
        };
        match done {
            Ok(_) => self.plan_page(chat, mid, id).await,
            Err(e) => self.admin_error(chat, mid, "پلن عوض نشد", &e).await,
        }
    }

    /// A plan with a button for everything in it
    async fn plan_page(&self, chat: i64, mid: i64, id: i64) {
        let found = self
            .plans(false)
            .into_iter()
            .find(|(p, _)| p.id == id && !p.gone && !p.custom);
        let Some((p, on)) = found else {
            return self.plans_page(chat, mid).await;
        };
        let state = match (on, p.toman > 0) {
            (true, _) => "🟢 فعال",
            (_, true) => "⚪️ غیرفعال",
            _ => "⚪️ غیرفعال (اول قیمت را بگذارید)",
        };
        let or = |t: &str| if t.is_empty() { "—".into() } else { esc(t) };
        let old = if p.old_toman > 0 {
            toman(p.old_toman)
        } else {
            "—".into()
        };
        let facts = [
            fact("وضعیت", state),
            plan_facts(&p),
            fact("قیمت", &toman(p.toman)),
            fact("قیمت خط‌خورده", &old),
            fact("برچسب", &or(&p.badge)),
        ]
        .join("\n");
        let next = match tier_of(&p) {
            Tier::Basic => Tier::Pro,
            Tier::Pro => Tier::Vip,
            Tier::Vip => Tier::Basic,
        };
        let mut rows = grid(
            FIELDS
                .iter()
                .map(|f| b(f.1, &format!("p:f:{}:{}", id, f.0)))
                .collect(),
            2,
        );
        let turn = format!("🔁 سرویس: {}", tier_name(next));
        rows.push(vec![b(&turn, &format!("p:tier:{}", id))]);
        let switch = if on {
            "⏸ غیرفعال کن"
        } else {
            "▶️ فعال کن"
        };
        rows.push(vec![
            b(switch, &format!("p:on:{}", id)),
            b("🗑 حذف", &format!("p:del:{}", id)),
        ]);
        rows.push(vec![b("⬅️ پلن‌ها", "a:plans")]);
        let t = page(&format!("📦 {}", esc(&p.name)), &[&facts]);
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    pub(super) async fn plan_typed(&self, uid: i64, chat: i64, id: i64, f: &str, text: &str) {
        let done = plan_field(f, text).and_then(|(col, val): (&str, Sql)| {
            let sql = format!(
                "UPDATE plans SET {}=?1 WHERE id=?2 AND active IN (0,1)",
                col
            );
            self.db().exec(&sql, &[&val, &id])
        });
        match done {
            Ok(_) => self.plan_page(chat, 0, id).await,
            Err(e) => {
                let t = format!("⚠️ مقدار نادرست است: {}\n\n👇 دوباره بفرستید:", esc(&e));
                let w = Wait::PlanField(id, f.into());
                self.ask_page(uid, chat, 0, w, &t, &format!("p:see:{}", id))
                    .await
            }
        }
    }

    /// «🎛 پلن دلخواه»: the switch, and what each part of its price is
    pub(super) async fn price_page(&self, chat: i64, mid: i64) {
        let p = crate::shop::pricing(self.db());
        let tiers: Vec<String> = p
            .tiers
            .iter()
            .map(|(to, rate)| match *to {
                x if x > 0.0 => format!("تا {} گیگ: {}", x, toman(*rate as i64)),
                _ => format!("بیشتر: {}", toman(*rate as i64)),
            })
            .collect();
        let limits = [
            fact("حجم", &format!("{} تا {} گیگ", p.min_gb, p.max_gb)),
            fact(
                "مدت",
                &format!(
                    "{} تا {} روز، هر {} روز",
                    p.min_days, p.max_days, p.step_days
                ),
            ),
            fact("کاربر", &format!("تا {}", p.max_users)),
            fact("سود روی قیمت", &pct_fa(p.margin as i64)),
            fact("بالاتر از پلن آماده", &pct_fa(p.floor_pct as i64)),
            fact("گرد کردن", &toman(p.round as i64)),
        ];
        let mut rows = vec![vec![self.switch("cp_on")]];
        rows.extend(SERVICES.iter().map(|s| {
            let name = crate::shop::service_name(s.0);
            vec![b(
                &format!("✏️ قیمت‌های {}", name),
                &format!("p:price:svc:{}", s.0),
            )]
        }));
        rows.push(vec![
            b("✏️ قیمت هر گیگ", "p:price:set:tiers"),
            b("✏️ سود %", "p:price:set:margin"),
        ]);
        rows.push(vec![
            b("✏️ بازه‌ی حجم", "p:price:set:gb"),
            b("✏️ بازه‌ی مدت", "p:price:set:days"),
        ]);
        rows.push(vec![
            b("✏️ حداکثر کاربر", "p:price:set:users"),
            b("✏️ گرد کردن", "p:price:set:round"),
        ]);
        rows.push(vec![b(
            "✏️ درصد بالاتر از پلن آماده",
            "p:price:set:floor_pct",
        )]);
        let dot = if p.even { "🟢" } else { "⚪️" };
        rows.push(vec![b(
            &format!("{} هماهنگ با پلن‌های آماده", dot),
            "p:price:even",
        )]);
        rows.push(vec![b("⬅️ پلن‌ها", "a:plans")]);
        let t = page(
            "🎛 پلن دلخواه",
            &[
                "▫️ مشتری در مینی‌اپ حجم، روز و کاربر را خودش انتخاب می‌کند.",
                &limits.join("\n"),
                &format!("💰 <b>هر گیگ</b>\n{}", tiers.join("\n")),
                "▫️ هم‌اندازه‌ی پلن آماده، هم‌قیمت همان پلن است.\n▫️ «هماهنگ با پلن‌های آماده»: حجم‌های کمتر هم از روی قیمت پلن‌های آماده حساب می‌شوند، تا کسی با چند گیگ کمتر پلن شما را دور نزند.",
            ],
        );
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    /// `p:price:svc:<tier>` one service's prices; `p:price:set:<key>` a value to type; `p:price:even` the switch
    async fn price_cb(&self, uid: i64, chat: i64, mid: i64, p: &[&str]) {
        let key = p.get(1).copied().unwrap_or("");
        if p.first() == Some(&"even") {
            let list = crate::shop::pricing(self.db());
            let mut v = list.to_json();
            v["even"] = json!(!list.even);
            return match crate::api::setting_value("pricing", &v, "") {
                Ok(v) => {
                    self.db().set("pricing", &v);
                    self.price_page(chat, mid).await
                }
                Err(e) => self.admin_error(chat, mid, "ذخیره نشد", &e).await,
            };
        }
        if p.first() == Some(&"svc") {
            let all = crate::shop::pricing(self.db());
            let s = all.svc(key);
            let value = |k: &str| match k {
                "base" => toman(s.base as i64),
                "month" => toman(s.month as i64),
                "user" => toman(s.user as i64),
                "factor" => s.factor.to_string(),
                _ => s.mult.to_string(),
            };
            let facts: Vec<String> = PRICES.iter().map(|x| fact(x.1, &value(x.0))).collect();
            let (days, samples) = all.samples(key);
            let samples: Vec<String> = samples
                .into_iter()
                .map(|(gb, t)| format!("{} گیگ: {}", gb, toman(t)))
                .collect();
            let mut rows = grid(
                PRICES
                    .iter()
                    .map(|x| {
                        let to = format!("p:price:set:{}.{}", key, x.0);
                        b(&format!("✏️ {}", x.1), &to)
                    })
                    .collect(),
                2,
            );
            rows.push(vec![b("⬅️ پلن دلخواه", "a:price")]);
            let t = page(
                &format!("💰 {}", crate::shop::service_name(key)),
                &[
                    &facts.join("\n"),
                    &format!(
                        "🧮 <b>قیمت برای مشتری</b> ({} روز، 1 کاربر)\n{}",
                        days,
                        samples.join("\n")
                    ),
                ],
            );
            return self.edit(chat, mid, &t, Some(ik(rows))).await;
        }
        let what = match key.split_once('.') {
            Some((_, f)) => PRICES.iter().find(|x| x.0 == f).map(|x| x.2).unwrap_or(""),
            None => match key {
                "tiers" => "قیمت هر گیگ را پله‌پله، مثل <code>20:1500 50:1000 0:800</code> (0 = بیشتر از آن)",
                "margin" => "درصد سود روی قیمت (0 تا 100)",
                "floor_pct" => "پلن دلخواه چند درصد بالاتر از پلن آماده‌ی مشابه باشد (0 تا 100)",
                "gb" => "کمترین و بیشترین حجم، مثل <code>10 300</code>",
                "days" => "کمترین و بیشترین روز و فاصله‌ی آن‌ها، مثل <code>15 180 15</code>",
                "users" => "بیشترین تعداد کاربر (1 تا 10)",
                "round" => "قیمت به چند تومان گرد شود، مثل 5000",
                _ => return self.price_page(chat, mid).await,
            },
        };
        let t = format!("✏️ {} را بفرستید:", what);
        self.ask_page(uid, chat, mid, Wait::Price(key.into()), &t, "a:price")
            .await
    }

    pub(super) async fn price_typed(&self, uid: i64, chat: i64, key: &str, text: &str) {
        let now = crate::shop::pricing(self.db()).to_json();
        let saved =
            with_price(now, key, text).and_then(|v| crate::api::setting_value("pricing", &v, ""));
        match saved {
            Ok(v) => {
                self.db().set("pricing", &v);
                self.price_page(chat, 0).await
            }
            Err(e) => {
                let t = format!("⚠️ مقدار نادرست است ({})\n\n👇 دوباره بفرستید:", esc(&e));
                self.ask_page(uid, chat, 0, Wait::Price(key.into()), &t, "a:price")
                    .await
            }
        }
    }
}

/// The price list with the value typed for `key` in its place («vip.base», «gb», «tiers»)
fn with_price(mut v: Value, key: &str, text: &str) -> Result<Value, String> {
    let nums = |t: &str| -> Result<Vec<f64>, String> {
        t.split([' ', ':', '-', '،'])
            .filter(|x| !x.is_empty())
            .map(|x| {
                x.replace(',', "")
                    .parse()
                    .map_err(|_| "عدد بفرستید".to_string())
            })
            .collect()
    };
    let n = nums(text)?;
    let one = || match n[..] {
        [x] => Ok(json!(x)),
        _ => Err("یک عدد بفرستید".to_string()),
    };
    match key {
        "tiers" => {
            if n.is_empty() || n.len() % 2 != 0 {
                return Err("هر پله دو عدد است".into());
            }
            v["tiers"] = n.chunks(2).map(|c| json!([c[0], c[1]])).collect();
        }
        "gb" if n.len() == 2 => v["gb"] = json!(n),
        "days" if n.len() == 3 => v["days"] = json!(n),
        "gb" | "days" => return Err("تعداد عددها درست نیست".into()),
        "margin" | "floor_pct" | "round" | "users" => v[key] = one()?,
        _ => {
            let (svc, f) = key.split_once('.').ok_or("unknown")?;
            if v["services"][svc][f].is_null() {
                return Err("unknown".into());
            }
            v["services"][svc][f] = one()?;
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_is_put_in_its_place_or_refused() {
        let list = || crate::shop::Pricing::default().to_json();
        let set = |k: &str, t: &str| with_price(list(), k, t).and_then(|v| crate::shop::parse(&v));
        assert_eq!(set("vip.base", "60,000").unwrap().vip.base, 60_000.0);
        assert_eq!(set("margin", "25").unwrap().margin, 25.0);
        assert_eq!(set("floor_pct", "5").unwrap().floor_pct, 5.0);
        let p = set("gb", "5 500").unwrap();
        assert_eq!((p.min_gb, p.max_gb), (5, 500));
        assert_eq!(
            set("tiers", "20:1500 50:1000 0:800").unwrap().tiers,
            vec![(20.0, 1500.0), (50.0, 1000.0), (0.0, 800.0)]
        );
        for (k, t) in [
            ("vip.base", "x"),
            ("vip.nope", "1"),
            ("margin", "500"),
            ("floor_pct", "101"),
            ("even", "1"),
            ("gb", "5"),
            ("days", "15 180"),
            ("tiers", "20"),
            ("users", "99"),
            ("", "1"),
        ] {
            assert!(set(k, t).is_err(), "{} {}", k, t);
        }
    }
}
