use super::*;

/// Every app of the connection guide on every device it is offered on: (app, device), for pinning a tutorial
pub(super) const HOW_TARGETS: &[(&str, &str)] = &[
    ("k", "a"),
    ("k", "w"),
    ("z", "a"),
    ("z", "i"),
    ("z", "w"),
    ("v", "a"),
    ("v", "i"),
    ("v", "w"),
    ("g", "a"),
    ("g", "i"),
    ("g", "w"),
];

/// The icon of an app in the device menu
pub(super) fn app_icon(app: &str) -> &'static str {
    match app {
        "k" => "📱",
        "z" => "🛡️",
        "v" => "🚀",
        _ => "🔐",
    }
}

pub(super) fn how_app_name(app: &str, os: &str) -> &'static str {
    match (app, os) {
        ("k", _) => "اپلیکیشن کانکی",
        ("z", _) => "AmneziaVPN",
        ("v", "i") => "V2Box",
        ("v", "w") => "v2rayN",
        ("v", _) => "v2rayNG",
        _ => "WireGuard",
    }
}

/// «AmneziaVPN · آیفون» for a pin target
pub(super) fn how_target_title(app: &str, os: &str) -> String {
    format!(
        "{} · {}",
        how_app_name(app, os),
        match os {
            "i" => "آیفون",
            "w" => "ویندوز",
            _ => "اندروید",
        }
    )
}

impl Bot {
    /// The apps offered on a device for this account, in the order shown (the first is the recommended one)
    pub(super) fn how_apps(&self, u: &User, os: &str) -> Vec<&'static str> {
        let have = self.protos_of(u);
        let wg = have.contains(&"wireguard") || have.contains(&"amneziawg");
        let v2 = u.tier() == crate::access::Tier::Basic;
        let links = u.shows_v2() && (v2 || !crate::api::v2_links(&self.app, u).is_empty());
        let kanki = u.shows_code()
            && match os {
                "a" => {
                    !crate::apps::phones(&self.app).is_empty()
                        || https_link(&self.db().get("app_link")).is_some()
                }
                "w" => {
                    crate::apps::get_file(&self.app, "windows").is_some()
                        || https_link(&self.db().get("win_link")).is_some()
                }
                _ => false,
            };
        // AmneziaVPN holds WireGuard, AmneziaWG and the Xray links (not Hysteria2): one backup file
        let amz = u.shows_wg()
            && (wg
                || crate::xray::panel::links_meta(&self.app, u)
                    .iter()
                    .any(|m| crate::amnezia::server(&m.link, "").is_some()));
        // in the order most customers use: a V2Ray app first, then AmneziaVPN, the Kanki app, WireGuard
        let mut v: Vec<&'static str> = vec![];
        if links {
            v.push("v");
        }
        if amz {
            v.push("z");
        }
        if kanki {
            v.push("k");
        }
        if have.contains(&"wireguard") && u.shows_wg() {
            v.push("g");
        }
        // the apps of the account's tier first, in the tier's order (3.66); the rest keep theirs
        let fit = tier_apps(u.tier());
        v.sort_by_key(|a| fit.iter().position(|f| f == a).unwrap_or(fit.len()));
        v
    }

    /// The device menu: which app to connect with, each said in one line, the recommended one first
    pub(super) fn how_device(&self, u: &User, os: &str) -> (String, Kb) {
        let apps = self.how_apps(u, os);
        let dev = match os {
            "i" => "🍏 آیفون",
            "w" => "💻 ویندوز",
            _ => "🤖 اندروید",
        };
        let facts = [
            fact("اشتراک", &esc(&u.username)),
            fact("سرویس", &tier_name(u.tier())),
        ]
        .join("\n");
        let t = page(
            dev,
            &[
                &facts,
                if apps.is_empty() {
                    "⚠️ برای این دستگاه برنامه‌ای نیست؛ دستگاه دیگری را انتخاب کنید."
                } else {
                    "👇 برنامه‌ی خود را انتخاب کنید:"
                },
            ],
        );
        // the first one is the recommended one of the tier
        let fit = tier_apps(u.tier());
        let mut rows: Kb = vec![];
        for (i, a) in apps.iter().enumerate() {
            let name = how_app_name(a, os).replace("کانکی", &self.brand());
            let first = i == 0 && fit.contains(a) && apps.len() > 1;
            rows.push(vec![b(
                &format!(
                    "{} {}{}",
                    app_icon(a),
                    name,
                    if first { " · پیشنهادی" } else { "" }
                ),
                &format!("@{}@hw:{}:{}:{}", GREEN, u.id, os, a),
            )]);
        }
        rows.push(vec![b("🔄 تغییر دستگاه", &format!("hw:{}", u.id))]);
        (t, rows)
    }

    /// «راهنمای اتصال»: the tutorials; without one, the written guide of the newest account
    pub(super) async fn guides_page(&self, uid: i64, chat: i64, mid: i64) {
        let back = vec![b(&self.bt("back"), "home")];
        let videos = self.guides();
        if let [one] = &videos[..] {
            return self.send_guide(chat, one).await;
        }
        if !videos.is_empty() {
            let mut rows: Kb = videos
                .iter()
                .map(|x| {
                    let t = format!("🎬 {}", x["title"].as_str().unwrap_or(""));
                    vec![b(&t, &format!("gd:{}", x["id"].as_i64().unwrap_or(0)))]
                })
                .collect();
            rows.push(back);
            return self
                .edit(chat, mid, &self.tx("txt_guides"), Some(ik(rows)))
                .await;
        }
        let accs = self.db().users_of_tg(uid);
        let Some(u) = accs.iter().find(|u| u.active()).or(accs.first()) else {
            let rows = vec![
                vec![b(&self.bt("buy"), "buy"), b(&self.bt("trial"), "trial")],
                back,
            ];
            let t = "📖 <b>راهنمای اتصال</b>\n\n▫️ اول یک اشتراک یا تست رایگان بگیرید.";
            return self.edit(chat, mid, t, Some(ik(rows))).await;
        };
        let t = page(
            "📖 راهنمای اتصال",
            &[
                &fact("اشتراک", &esc(&u.username)),
                "👇 دستگاه خود را انتخاب کنید:",
            ],
        );
        let rows = vec![self.how_devices_kb(u.id), back];
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    /// `hw:<account>` the devices, `hw:<account>:<device>` its apps, `hw:<account>:<device>:<app>` one of them
    pub(super) async fn how_tap(&self, chat: i64, qid: &str, u: &User, p: &[&str]) {
        match *p {
            [os @ ("a" | "i" | "w"), app] => self.how_app(chat, qid, u, os, app).await,
            [os @ ("a" | "i" | "w")] => {
                let (t, rows) = self.how_device(u, os);
                self.send(chat, &t, Some(ik(rows))).await;
            }
            _ => {
                let t = "📲 <b>دستگاه خود را انتخاب کنید</b>";
                self.send(chat, t, Some(ik(vec![self.how_devices_kb(u.id)])))
                    .await;
            }
        }
    }

    /// The device chooser (under the delivery and the account)
    pub(super) fn how_devices_kb(&self, id: i64) -> Vec<(String, String)> {
        vec![
            b("🤖 اندروید", &format!("hw:{}:a", id)),
            b("🍏 آیفون", &format!("hw:{}:i", id)),
            b("💻 ویندوز", &format!("hw:{}:w", id)),
        ]
    }

    /// One app on one device: where to get it, the steps, what to put in it (the file, the code or the link), and the
    /// admin's video tutorials pinned to it
    pub(super) async fn how_app(&self, chat: i64, qid: &str, u: &User, os: &str, app: &str) {
        if !self.how_apps(u, os).contains(&app) {
            return self
                .answer(qid, "این برنامه برای سرویس شما نیست.", true)
                .await;
        }
        let (text, mut rows) = match app {
            "k" => self.kanki_guide(u, os),
            "z" => self.amnezia_guide(os),
            "v" => self.v2ray_guide(u, os),
            _ => wireguard_guide(os),
        };
        rows.push(vec![b("🔄 برنامه‌ی دیگر", &format!("hw:{}:{}", u.id, os))]);
        self.send(chat, &text, Some(ik(rows))).await;
        // the files the steps speak of come right after them
        match app {
            "z" => {
                self.send_amnezia(chat, qid, u, os).await;
            }
            "g" => {
                self.send_files(chat, qid, u, "w").await;
            }
            _ => {}
        }
        // the admin's tutorials for this app on this device (Bot › tutorials › «📌 where it shows»)
        let target = format!("{}:{}", app, os);
        for g in self.guides().iter().filter(|g| pins(g).contains(&target)) {
            self.send_guide(chat, g).await;
        }
    }

    /// The panel's own download of an app's latest release (`/dl/…`), else the project's page
    fn latest(&self, name: &str, project: &str) -> String {
        let origin = crate::api::sub_origin(&self.app);
        match origin.strip_prefix("https://") {
            Some(host) if !host.is_empty() => format!("{}/dl/{}", origin, name),
            _ => project.into(),
        }
    }

    /// The Kanki app: its files sent to the bot, else the admin's link; then the login code
    fn kanki_guide(&self, u: &User, os: &str) -> (String, Kb) {
        let (files, link, get) = if os == "w" {
            let f = crate::apps::get_file(&self.app, "windows");
            (
                f.into_iter().collect(),
                "win_link",
                "برنامه را دانلود و نصب کنید",
            )
        } else {
            let get = "نسخه‌ی «64 بیتی» را دانلود و نصب کنید";
            (crate::apps::phones(&self.app), "app_link", get)
        };
        let mut rows: Kb = vec![vec![b("📋 کپی کد ورود", &format!("copy:{}", u.sub_code()))]];
        for f in &files {
            let (title, _) = crate::apps::title(&f.abi);
            rows.push(vec![b(
                &format!("⬇️ {} · {}", title, mb(f.size)),
                &format!("apk:{}", f.abi),
            )]);
        }
        if files.is_empty() {
            rows.push(store(
                &format!("⬇️ دانلود {}", self.brand()),
                self.db().get(link).trim(),
            ));
        }
        let t = page(
            &format!("📱 اپلیکیشن {}", self.brand()),
            &[
                &format!(
                    "1️⃣ {}\n2️⃣ کد زیر را وارد کنید\n3️⃣ دکمه‌ی اتصال را بزنید",
                    get
                ),
                &format!(
                    "🔑 <b>کد ورود</b>\n{}",
                    ltr(&format!("<code>{}</code>", esc(&u.sub_code())))
                ),
            ],
        );
        (t, rows)
    }

    fn amnezia_guide(&self, os: &str) -> (String, Kb) {
        let get = match os {
            "i" => store(
                "⬇️ دانلود از App Store",
                "https://apps.apple.com/app/amneziavpn/id1600529900",
            ),
            "w" => {
                let project = "https://github.com/amnezia-vpn/amnezia-client/releases/latest";
                store("⬇️ دانلود AmneziaVPN", &self.latest("amnezia-win", project))
            }
            _ => store("⬇️ دانلود از Google Play", AMNEZIA_PLAY),
        };
        let save = if os == "i" {
            " (<code>Save to Files</code>)"
        } else {
            ""
        };
        let t = format!("🛡️ <b>AmneziaVPN</b>\n\n1️⃣ برنامه را نصب کنید\n2️⃣ فایل پیام بعدی را ذخیره کنید{}\n3️⃣ در برنامه: <code>Settings › Backup › Restore from backup</code>\n4️⃣ یک سرور انتخاب کنید و وصل شوید\n\n⚠️ برنامه باید نسخه‌ی 5 یا بالاتر باشد\n⚠️ سرورهای قبلی برنامه پاک می‌شوند.", save);
        (t, vec![get])
    }

    fn v2ray_guide(&self, u: &User, os: &str) -> (String, Kb) {
        let link = crate::api::account_link(&self.app, u);
        let (steps, get) = match os {
            "i" => ("1️⃣ برنامه را نصب کنید\n2️⃣ لینک اشتراک را کپی کنید\n3️⃣ در برنامه: <code>Configs › ➕ › Add subscription</code>\n4️⃣ یک سرور انتخاب کنید و وصل شوید",
                store("⬇️ دانلود V2Box", "https://apps.apple.com/app/v2box-v2ray-client/id6446814690")),
            "w" => ("1️⃣ برنامه را دانلود کنید و از حالت فشرده درآورید\n2️⃣ لینک اشتراک را کپی کنید\n3️⃣ در برنامه: <code>Subscription group › Settings › Add</code>\n4️⃣ <code>Update subscription</code> و بعد <code>Set system proxy</code>",
                store("⬇️ دانلود v2rayN", &self.latest("v2rayn-win", "https://github.com/2dust/v2rayN/releases/latest"))),
            _ => ("1️⃣ برنامه را نصب کنید\n2️⃣ لینک اشتراک را کپی کنید\n3️⃣ در برنامه: <code>➕ › Import config from Clipboard</code>\n4️⃣ از منوی <b>⋮</b>: <code>Update subscription</code>\n5️⃣ یک سرور انتخاب کنید و وصل شوید",
                store("⬇️ دانلود v2rayNG", &self.latest("v2rayng-apk", "https://github.com/2dust/v2rayNG/releases/latest"))),
        };
        let t = page(
            &format!("🚀 {}", how_app_name("v", os)),
            &[
                steps,
                &format!(
                    "🔗 <b>لینک اشتراک</b>\n{}",
                    ltr(&format!("<code>{}</code>", esc(&link)))
                ),
            ],
        );
        let copy = vec![b("📋 کپی لینک اشتراک", &format!("copy:{}", link))];
        (t, vec![copy, get])
    }
}

fn wireguard_guide(os: &str) -> (String, Kb) {
    let (url, add) = match os {
        "i" => (
            "https://apps.apple.com/app/wireguard/id1441195209",
            "➕ › Create from file or archive",
        ),
        "w" => (
            "https://www.wireguard.com/install/",
            "Import tunnel(s) from file",
        ),
        _ => (
            "https://play.google.com/store/apps/details?id=com.wireguard.android",
            "➕ › Import from file or archive",
        ),
    };
    let t = format!("🔐 <b>WireGuard</b>\n\n1️⃣ برنامه را نصب کنید\n2️⃣ فایل‌های پیام بعدی را ذخیره کنید\n3️⃣ در برنامه: <code>{}</code>\n4️⃣ کلید کنار نام سرور را روشن کنید", add);
    (t, vec![store("⬇️ دانلود WireGuard", url)])
}

/// A row with the one button that leads to a download
fn store(label: &str, url: &str) -> Vec<(String, String)> {
    vec![b(label, &format!("url:{}", url))]
}
