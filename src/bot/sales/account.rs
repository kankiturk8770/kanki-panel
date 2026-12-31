use super::*;

impl Bot {
    pub(super) fn account_text(&self, u: &User) -> String {
        let places = match u.places(self.app.db.conn_limit_on()) {
            n if n > 0 => n.to_string(),
            _ => "∞".into(),
        };
        let facts = [
            fact(
                "وضعیت",
                if u.active() {
                    "🟢 فعال"
                } else {
                    "🔴 غیرفعال"
                },
            ),
            fact("سرویس", &tier_name(u.tier())),
            fact("حجم باقی‌مانده", &left_gb(u)),
            fact("مصرف‌شده", &gb_fa(u.used_gb())),
            fact("زمان باقی‌مانده", &left_text(u)),
            fact("انقضا", &expiry_text(u)),
            fact("دستگاه متصل", &ltr(&format!("{}/{}", u.online, places))),
        ];
        page(
            &format!("👤 {}", esc(&u.username)),
            &[&facts.join("\n"), &self.keys_text(u)],
        )
    }

    /// What a customer connects with: the Kanki app's login code (VIP), the subscription link (V2Ray) or the page with
    /// every file (Amnezia and WireGuard). Each value is isolated left to right outside its `<code>`, so a tap copies the
    /// bare value; the copy buttons (`copy_rows`) do it too.
    pub(super) fn keys_text(&self, u: &User) -> String {
        let mut parts: Vec<String> = vec![];
        let mut add = |title: &str, value: &str| {
            parts.push(format!(
                "{}\n{}",
                title,
                ltr(&format!("<code>{}</code>", esc(value)))
            ))
        };
        // 3.82: each tier only its own; an account from before keeps what 3.81 sent it
        if u.shows_code() {
            add("🔑 <b>کد ورود اپلیکیشن</b>", &u.sub_code());
        }
        let page = crate::api::account_link(&self.app, u);
        if u.shows_v2() {
            add("🔗 <b>لینک اشتراک</b>", &page);
        } else if u.shows_wg() && page.starts_with("http") {
            add("🔗 <b>صفحه‌ی کانفیگ‌ها</b>", &page);
        }
        parts.join("\n\n")
    }

    /// The one-tap copy buttons under a delivery or the service details (Bot API `copy_text`), as for the tier
    pub(super) fn copy_rows(&self, u: &User) -> Kb {
        let mut row: Vec<(String, String)> = vec![];
        if u.shows_code() {
            row.push(b("📋 کپی کد ورود", &format!("copy:{}", u.sub_code())));
        }
        if u.shows_v2() {
            row.push(b(
                "📋 کپی لینک اشتراک",
                &format!("copy:{}", crate::api::account_link(&self.app, u)),
            ));
        }
        let mut rows: Kb = row.into_iter().map(|x| vec![x]).collect();
        // 3.82: a strict PRO account gets the AmneziaVPN backup; a strict VIP the app's downloads (no link at all)
        if u.strict && u.shows_wg() {
            rows.push(vec![b(&self.bt("amz"), &format!("amz:{}", u.id))]);
        }
        if u.strict && u.shows_code() {
            rows.append(&mut self.app_dl_rows());
        }
        rows
    }

    /// The button to the account's own page (hashed link, the code is not in it), when the panel has an address
    pub(super) fn account_btn(&self, u: &User) -> Option<(String, String)> {
        let origin = crate::api::sub_origin(&self.app);
        // (4.2: a Kanki VPN account has no page)
        let has = u.shows_v2() || u.shows_wg();
        (has && (origin.starts_with("https://") || origin.starts_with("http://"))).then(|| {
            b(
                "🌐 صفحه‌ی اشتراک",
                &format!("url:{}", crate::api::account_link(&self.app, u)),
            )
        })
    }

    /// The support chat's link (`@id` or a t.me / https link), if any
    pub(super) fn support_link(&self) -> Option<String> {
        let sup = self.db().get("support").trim().to_string();
        if let Some(id) = sup.strip_prefix('@').filter(|id| {
            !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }) {
            Some(format!("https://t.me/{}", id))
        } else if sup.starts_with("https://") {
            Some(sup)
        } else {
            None
        }
    }

    /// «پشتیبانی»: straight to the chat, or the page when there is no link
    fn support_btn(&self) -> (String, String) {
        let to = self.support_link().map(|l| format!("url:{}", l));
        b(&self.bt("support"), &to.unwrap_or_else(|| "support".into()))
    }

    /// The message after a purchase or renewal: plan and end date, the code and link in a collapsible box, the
    /// one-tap copy buttons, then the device chooser, the account page, the mini app, a tutorial and support.
    /// A VIP account (the Kanki app, code only) gets its own short keyboard (`vip_delivery_kb`).
    pub(super) fn delivery(&self, head: &str, u: &User, plan: &str) -> (String, Value) {
        let mut facts = vec![];
        if !plan.trim().is_empty() {
            facts.push(fact("پلن", &esc(plan)));
        }
        facts.push(fact("سرویس", &tier_name(u.tier())));
        facts.push(fact("انقضا", &expiry_text(u)));
        let facts = facts.join("\n");
        let keys = self.keys_text(u);
        if u.shows_code() {
            let t = [
                head,
                &facts,
                &keys,
                "👇 برنامه را نصب کنید و کد را وارد کنید:",
            ]
            .join("\n\n");
            return (t, ik(self.vip_delivery_kb(u)));
        }
        let t = [head, &facts, &keys, "👇 دستگاه خود را انتخاب کنید:"].join("\n\n");
        let mut rows: Kb = self.copy_rows(u);
        rows.push(self.how_devices_kb(u.id));
        let mut mid: Vec<(String, String)> = vec![];
        if let Some(a) = self.account_btn(u) {
            mid.push(a);
        }
        let mini = crate::miniapp::url(&self.app);
        if mini.starts_with("https://") {
            mid.push(b("👤 مدیریت اشتراک", &format!("webapp:miniapp:{}", mini)));
        }
        if !mid.is_empty() {
            rows.push(mid);
        }
        // the video tutorial (a general one, not pinned to one app and device) beside support
        let mut last: Vec<(String, String)> = vec![];
        if self
            .guides()
            .iter()
            .any(|g| g["for"].as_array().map(|a| a.is_empty()).unwrap_or(true))
        {
            last.push(b(&self.bt("guide_acc"), "guide1"));
        }
        last.push(self.support_btn());
        rows.push(last);
        (t, ik(rows))
    }

    /// 3.83: the VIP delivery / renewal keyboard, short: the app code, the app for Android and Windows side by side,
    /// subscription management and support side by side (no device chooser, iPhone, account page or tutorial; those
    /// stay in the main menu). The order's «back to the app» row is added by the caller when the purchase came from it.
    pub(super) fn vip_delivery_kb(&self, u: &User) -> Kb {
        let mut rows: Kb = vec![vec![b("📋 کپی کد ورود", &format!("copy:{}", u.sub_code()))]];
        let dl: Vec<(String, String)> = [("a", "🤖 دانلود اندروید"), ("w", "💻 دانلود ویندوز")]
            .iter()
            .filter_map(|(os, label)| self.app_dl_target(os).map(|(target, _)| b(label, &target)))
            .collect();
        if !dl.is_empty() {
            rows.push(dl);
        }
        let mut manage: Vec<(String, String)> = vec![];
        let mini = crate::miniapp::url(&self.app);
        if mini.starts_with("https://") {
            manage.push(b("👤 مدیریت اشتراک", &format!("webapp:miniapp:{}", mini)));
        }
        manage.push(self.support_btn());
        rows.push(manage);
        rows
    }

    /// The trial's message: its size, what its kind connects with, and how. The Kanki app: the login code and three steps;
    /// V2Ray and Amnezia: each device's button leads straight to the kind's own app.
    pub(super) fn trial_delivery(&self, u: &User) -> (String, Value) {
        let facts = [
            fact("سرویس", &tier_name(u.tier())),
            fact("حجم", &left_volume(u)),
            fact("اعتبار", &left_hours(u)),
            fact("نام اشتراک", &esc(&u.username)),
        ]
        .join("\n");
        let (how, rows) = if u.shows_code() {
            (
                "1️⃣ برنامه را نصب کنید (اندروید یا ویندوز)\n2️⃣ کد را در صفحه‌ی ورود برنامه بزنید\n3️⃣ دکمه‌ی اتصال را بزنید و تمام",
                self.vip_delivery_kb(u),
            )
        } else {
            let app = tier_apps(u.tier())[0];
            let mut rows: Kb = self.copy_rows(u);
            rows.push(
                self.how_devices_kb(u.id)
                    .into_iter()
                    .map(|(t, d)| (t, format!("{}:{}", d, app)))
                    .collect(),
            );
            rows.push(
                self.account_btn(u)
                    .into_iter()
                    .chain([self.support_btn()])
                    .collect(),
            );
            (
                "👇 دستگاه خود را بزنید؛ برنامه و راهنمای اتصال همان‌جاست:",
                rows,
            )
        };
        let t = [
            self.tx("txt_trial_ready").as_str(),
            &facts,
            &self.keys_text(u),
            how,
        ]
        .join("\n\n");
        (t, ik(rows))
    }

    /// The protocols an account really has on its servers (direct or through a tunnel)
    pub(super) fn protos_of(&self, u: &User) -> Vec<&'static str> {
        let mut have: Vec<&'static str> = vec![];
        for n in crate::api::user_nodes(&self.app, u) {
            for p in crate::api::node_protos(&self.app, u, &n)
                .into_iter()
                .chain(crate::api::twin_protos(&self.app, u, &n))
            {
                if !have.contains(&p) {
                    have.push(p);
                }
            }
        }
        have
    }

    /// What the customer gets after a purchase / trial / "my service": the account plus a hint about the config buttons.
    pub(super) fn account_msg(&self, u: &User) -> String {
        format!("{}\n\n{}", self.account_text(u), self.tx("txt_cfg"))
    }

    /// Buttons that send the config files, in a fixed order, followed by `extra` rows.
    pub(super) fn acct_kb(&self, u: &User, mut extra: Kb) -> Value {
        let have = self.protos_of(u);
        // green: copy, renew and upgrade
        let mut rows: Kb = self.copy_rows(u);
        let mut go = vec![b(&self.bt("renew_this"), &format!("rnw:{}", u.id))];
        // 3.78: a BASIC / PRO account can go up a tier with a trade-in credit (same code, a fresh full period)
        if crate::upgrade::refusal(u).is_none() && self.db().on("sales_on") {
            go.push(b(UPGRADE_BTN, &format!("upg:{}", u.id)));
        }
        rows.push(go);
        // blue: the guide by device, the files, the pages
        rows.push(self.how_devices_kb(u.id));
        // every WireGuard / AmneziaWG config and Xray link in one AmneziaVPN restore file (PRO)
        let amz = u.shows_wg()
            && !u.strict
            && (have.contains(&"wireguard")
                || have.contains(&"amneziawg")
                || crate::xray::panel::links_meta(&self.app, u)
                    .iter()
                    .any(|m| crate::amnezia::server(&m.link, "").is_some()));
        if amz {
            rows.push(vec![b(&self.bt("amz"), &format!("amz:{}", u.id))]);
        }
        let files: Vec<(String, String)> = [("wireguard", "w"), ("amneziawg", "a")]
            .iter()
            .filter(|(p, _)| u.shows_wg() && have.contains(p))
            .map(|(_, c)| {
                b(
                    &self.bt(&format!("cfg_{}", c)),
                    &format!("cfg:{}:{}", u.id, c),
                )
            })
            .collect();
        if !files.is_empty() {
            rows.push(files);
        }
        let mut pages: Vec<(String, String)> = vec![];
        // the mini app: the account and its configs in one page (Telegram opens only https)
        let mini = crate::miniapp::url(&self.app);
        if mini.starts_with("https://") {
            pages.push(b(&self.bt("miniapp"), &format!("webapp:miniapp:{}", mini)));
        }
        pages.extend(self.account_btn(u));
        if !pages.is_empty() {
            rows.push(pages);
        }
        // the app's install files (sent as a new message, so this account message stays) and the video tutorial
        let mut more: Vec<(String, String)> = vec![];
        if !crate::apps::phones(&self.app).is_empty() && u.shows_code() && !u.strict {
            more.push(b(&self.bt("app"), "app2"));
        }
        more.extend(self.guide_row().into_iter().flatten());
        if !more.is_empty() {
            rows.push(more);
        }
        rows.append(&mut extra);
        ik(rows)
    }

    /// What is left of one account, for a gift or a reminder
    pub(super) fn left_facts(&self, u: &User) -> String {
        [
            fact("اشتراک", &esc(&u.username)),
            fact("حجم باقی‌مانده", &left_gb(u)),
            fact("زمان باقی‌مانده", &left_text(u)),
        ]
        .join("\n")
    }
}
