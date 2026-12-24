use super::*;

/// The app files an admin sends to the bot, in order: (type, what to send, file endings)
const APP_STEPS: &[(&str, &str, &[&str])] = &[
    (
        "arm64-v8a",
        "📱 اندروید <b>arm64</b> (گوشی‌های جدید، 64 بیتی) · فایل <code>.apk</code>",
        &["apk"],
    ),
    (
        "armeabi-v7a",
        "📱 اندروید <b>armv7</b> (گوشی‌های قدیمی، 32 بیتی) · فایل <code>.apk</code>",
        &["apk"],
    ),
    (
        "windows",
        "💻 <b>ویندوز</b> · فایل <code>.exe</code>، <code>.msi</code> یا <code>.zip</code>",
        &["exe", "msi", "zip"],
    ),
];

/// AmneziaVPN for Android, on Google Play
pub(super) const AMNEZIA_PLAY: &str =
    "https://play.google.com/store/apps/details?id=org.amnezia.vpn";

/// One step of sending the app's files: what to send now
fn app_step_text(step: usize) -> String {
    let (_, what, _) = APP_STEPS[step.min(APP_STEPS.len() - 1)];
    format!("⬆️ <b>قدم {} از {}</b>\n\n▫️ فایل <b>{}</b> را بفرستید.\n▫️ با «رد شدن»، فایل قبلی می‌ماند.", step + 1, APP_STEPS.len(), what)
}

fn app_step_kb() -> Value {
    ik(vec![
        vec![b("⏭ رد شدن", "f:skip")],
        vec![b("✖️ تمام / انصراف", "a:apps")],
    ])
}

impl Bot {
    /// The Kanki app's downloads: a line and a button for each file the bot has (one a phone type, then Windows), else for
    /// the owner's link of that system
    fn app_files(&self) -> (Vec<String>, Kb) {
        let mut lines = vec![];
        let mut rows: Kb = vec![];
        let mut add = |abi: &str, size: Option<u64>, target: String| {
            let (title, hint) = crate::apps::title(abi);
            let icon = if abi == "windows" { "💻" } else { "🔹" };
            lines.push(format!("{} <b>{}:</b> {}", icon, title, hint));
            let size = size.map(|n| format!(" · {}", mb(n))).unwrap_or_default();
            rows.push(vec![b(&format!("⬇️ {}{}", title, size), &target)]);
        };
        let link = |k: &str| https_link(&self.db().get(k)).map(|l| format!("url:{}", l));
        let phones = crate::apps::phones(&self.app);
        for f in &phones {
            add(&f.abi, Some(f.size), format!("apk:{}", f.abi));
        }
        if let Some(l) = link("app_link").filter(|_| phones.is_empty()) {
            add("universal", None, l);
        }
        match crate::apps::get_file(&self.app, "windows") {
            Some(f) => add("windows", Some(f.size), "apk:windows".into()),
            None => {
                if let Some(l) = link("win_link") {
                    add("windows", None, l);
                }
            }
        }
        (lines, rows)
    }

    /// «📲 دانلود اپلیکیشن Kanki VPN»: every file with what it is for, the connection tutorials and the login code's guide.
    /// `with_back`: a page of the education center (else a message of its own, from the mini app or under an account)
    pub(super) fn app_menu(&self, with_back: bool) -> (String, Kb) {
        let (lines, mut rows) = self.app_files();
        let version = crate::apps::list(&self.app)
            .into_iter()
            .map(|f| f.version)
            .find(|v| !v.is_empty())
            .map(|v| format!(" <i>(نسخه‌ی {})</i>", ltr(&esc(&v))))
            .unwrap_or_default();
        let head = format!("📲 <b>دانلود اپلیکیشن {}</b>{}", self.brand(), version);
        let parts = if lines.is_empty() {
            vec![head, "▫️ فایل نصب به‌زودی اینجا قرار می‌گیرد.".to_string()]
        } else {
            vec![
                head,
                "برای نصب روی دستگاه خود، نسخه‌ی مناسب را انتخاب کنید:".to_string(),
                lines.join("\n"),
                format!(
                    "🍎 <i>کاربر آیفون هستید؟</i> برای {} از سرویس‌های <b>{}</b> یا <b>{}</b> استفاده کنید (راهنما در مرکز آموزش).",
                    ltr("iOS"),
                    ltr("V2Ray"),
                    ltr("Amnezia")
                ),
                self.tx("txt_app"),
            ]
        };
        let videos = self.videos_for(|app, _| app == "k");
        if videos.is_empty() {
            rows.extend(self.guide_row());
        } else {
            rows.extend(videos);
        }
        rows.push(vec![b("🔑 راهنمای کد ورود", "ed:k")]);
        if with_back {
            rows.push(vec![b(&self.bt("back"), "guide")]);
        }
        (parts.join("\n\n"), rows)
    }

    /// The "download the app" message in the customer's chat (from the mini app)
    pub(crate) async fn send_app_menu(&self, chat: i64) -> bool {
        let (t, rows) = self.app_menu(false);
        self.send(chat, &t, Some(ik(rows))).await.is_some()
    }

    /// Sends one install file: by Telegram's id when it was sent before, else uploaded from the panel
    /// (and its id kept, so the next customer gets it at once).
    pub(super) async fn send_apk(&self, chat: i64, abi: &str) {
        let Some(f) = crate::apps::get_file(&self.app, abi) else {
            self.send(
                chat,
                "⚠️ <b>نسخه‌ی تازه‌ای آمده است</b>\n\n▫️ دوباره از «مرکز آموزش و دانلود اپ‌ها» دانلود کنید.",
                None,
            )
            .await;
            return;
        };
        let (title, _) = crate::apps::title(abi);
        let ver = if f.version.is_empty() {
            String::new()
        } else {
            format!(" {}", ltr(&esc(&f.version)))
        };
        let cap = format!(
            "📱 <b>{}{}</b>\n{} · {}\n\n{}",
            self.brand(),
            ver,
            title,
            mb(f.size),
            self.tx("txt_app")
        );
        if !f.tg.is_empty() && self.call("sendDocument", json!({"chat_id": chat, "document": f.tg, "caption": cap, "parse_mode": "HTML"})).await.is_some() {
            return;
        }
        if f.size > crate::apps::TG_MAX {
            let l = self.db().get("app_link");
            self.send(
                chat,
                &format!(
                    "📥 <b>دانلود از لینک</b>\n\n▫️ این فایل برای تلگرام بزرگ است.{}",
                    if l.is_empty() {
                        String::new()
                    } else {
                        format!("\n{}", ltr(&esc(&l)))
                    }
                ),
                None,
            )
            .await;
            return;
        }
        let Some(bytes) = crate::apps::read(&self.app, abi).await else {
            self.send(
                chat,
                "⚠️ <b>فایل فرستاده نشد</b>\n\n▫️ چند دقیقه‌ی دیگر دوباره امتحان کنید.",
                None,
            )
            .await;
            return;
        };
        self.best_effort(
            "sendChatAction",
            json!({"chat_id": chat, "action": "upload_document"}),
        )
        .await;
        let part = match reqwest::multipart::Part::bytes(bytes)
            .file_name(f.file_name())
            .mime_str(crate::apps::mime(abi))
        {
            Ok(p) => p,
            Err(e) => {
                eprintln!("bot: app file {}: {}", abi, e);
                self.send(
                    chat,
                    "⚠️ <b>فایل فرستاده نشد</b>\n\n▫️ چند دقیقه‌ی دیگر دوباره امتحان کنید.",
                    None,
                )
                .await;
                return;
            }
        };
        let form = reqwest::multipart::Form::new()
            .text("chat_id", chat.to_string())
            .text("caption", fa_digits(&cap))
            .text("parse_mode", "HTML")
            .part("document", part);
        let r = self
            .http
            .post(format!("{}/bot{}/sendDocument", self.api, self.token))
            .multipart(form)
            .timeout(std::time::Duration::from_secs(600))
            .send()
            .await;
        let v: Value = match r {
            Ok(r) => r.json().await.unwrap_or(Value::Null),
            Err(_) => Value::Null,
        };
        match v["result"]["document"]["file_id"].as_str() {
            Some(id) => crate::apps::set_tg(&self.app, abi, id),
            None => {
                self.send(
                    chat,
                    "⚠️ <b>فایل فرستاده نشد</b>\n\n▫️ چند دقیقه‌ی دیگر دوباره امتحان کنید.",
                    None,
                )
                .await;
            }
        }
    }

    /// 3.82: the Kanki app's downloads for Android and Windows (the files sent by the bot, else the admin's links)
    pub(super) fn app_dl_rows(&self) -> Kb {
        let mut rows: Kb = vec![];
        if let Some((target, size)) = self.app_dl_target("a") {
            rows.push(vec![b(
                &size
                    .map(|n| format!("🤖 اندروید · {}", mb(n)))
                    .unwrap_or_else(|| "🤖 دانلود اندروید".into()),
                &target,
            )]);
        }
        if let Some((target, size)) = self.app_dl_target("w") {
            rows.push(vec![b(
                &size
                    .map(|n| format!("💻 ویندوز · {}", mb(n)))
                    .unwrap_or_else(|| "💻 دانلود ویندوز".into()),
                &target,
            )]);
        }
        rows
    }

    /// Where the Kanki app's download for `os` ("a" Android, "w" Windows) goes: the file sent to the bot (with its
    /// size), else the admin's https link; None when there is neither
    pub(super) fn app_dl_target(&self, os: &str) -> Option<(String, Option<u64>)> {
        if os == "w" {
            if let Some(f) = crate::apps::get_file(&self.app, "windows") {
                return Some(("apk:windows".into(), Some(f.size)));
            }
            return https_link(&self.db().get("win_link")).map(|l| (format!("url:{}", l), None));
        }
        let phones = crate::apps::phones(&self.app);
        if let Some(f) = phones
            .iter()
            .find(|f| f.abi == "arm64-v8a")
            .or_else(|| phones.first())
        {
            return Some((format!("apk:{}", f.abi), Some(f.size)));
        }
        https_link(&self.db().get("app_link")).map(|l| (format!("url:{}", l), None))
    }

    /// The owner's page of the app's files: each one the bot gives (type, version, size, date), and new ones
    pub(super) async fn apps_page(&self, uid: i64, chat: i64, mid: i64) {
        self.asked(uid);
        let files = crate::apps::list(&self.app);
        let mut lines = vec![];
        let mut rows: Kb = vec![vec![b("⬆️ فرستادن نسخه‌ی تازه", "f:new")]];
        for f in &files {
            let (title, _) = crate::apps::title(&f.abi);
            let version = if f.version.is_empty() {
                String::new()
            } else {
                format!(" · v{}", esc(&f.version))
            };
            let (day, _) = crate::util::fa_datetime(f.at);
            lines.push(fact(title, &format!("{}{} · {}", mb(f.size), version, day)));
            rows.push(vec![b(
                &format!("🗑 حذف {}", title),
                &format!("f:del:{}", f.abi),
            )]);
        }
        let none = if files.is_empty() {
            "▫️ هنوز فایلی نیست."
        } else {
            ""
        };
        rows.push(vec![
            b("✏️ لینک اندروید", "set:app_link"),
            b("✏️ لینک ویندوز", "set:win_link"),
        ]);
        rows.push(vec![b("⬅️ تنظیمات", "a:set")]);
        let t = page(
            "📱 فایل‌های اپ",
            &[
                "▫️ ربات این فایل‌ها را با یک دکمه به مشتری می‌دهد.\n▫️ لینک‌ها فقط وقتی به کار می‌آیند که فایل نباشد.",
                &lines.join("\n"),
                none,
            ],
        );
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    /// `f:new`, `f:skip`, `f:del:<type>`: the files are sent one by one (arm64, armv7, Windows), each can be skipped
    pub(super) async fn app_file_cb(&self, uid: i64, chat: i64, mid: i64, rest: &str) {
        if let Some(abi) = rest.strip_prefix("del:") {
            crate::apps::drop_type(&self.app, abi);
            return self.apps_page(uid, chat, mid).await;
        }
        let step = match (rest, self.asked(uid)) {
            ("skip", Some(Wait::AppFile(n))) => n + 1,
            ("new", _) => 0,
            _ => APP_STEPS.len(),
        };
        self.app_step(uid, chat, mid, step, "").await
    }

    /// Asks for file `step`, or ends with the page when there is none left
    async fn app_step(&self, uid: i64, chat: i64, mid: i64, step: usize, note: &str) {
        if step >= APP_STEPS.len() {
            return self.apps_page(uid, chat, mid).await;
        }
        self.ask(uid, Wait::AppFile(step));
        let t = [note, &app_step_text(step)].join("\n\n");
        self.edit(chat, mid, t.trim_start(), Some(app_step_kb()))
            .await
    }

    pub(super) async fn app_file_typed(&self, uid: i64, chat: i64, step: usize, m: &Value) {
        let Some((abi, _, ends)) = APP_STEPS.get(step) else {
            return;
        };
        let doc = &m["document"];
        let id = doc["file_id"].as_str().unwrap_or("");
        let name = doc["file_name"].as_str().unwrap_or("");
        // a name without a dot has no ending (never the whole name taken as one)
        let ext = name.rsplit_once('.').map(|x| x.1.to_ascii_lowercase());
        if id.is_empty() || !ext.is_some_and(|e| ends.contains(&e.as_str())) {
            let note = format!("⚠️ این فایل نیست: .{}", ends.join(" / ."));
            return self.app_step(uid, chat, 0, step, &note).await;
        }
        let size = doc["file_size"].as_u64().unwrap_or(0);
        let f = match crate::apps::put_tg(&self.app, abi, id, name, size) {
            Ok(f) => f,
            Err(e) => return self.admin_error(chat, 0, "فایل ذخیره نشد", &e).await,
        };
        let mut note = format!("✅ <b>{}</b> ذخیره شد", esc(&f.label()));
        // an Android file named for the other phone type is probably the wrong one: say so, keep it anyway
        if *abi != "windows" && crate::apps::abi_of(name).is_some_and(|a| a != *abi) {
            note.push_str("\n⚠️ اسم فایل نوع دیگری را نشان می‌دهد؛ اگر اشتباه است دوباره بفرستید.");
        }
        self.app_step(uid, chat, 0, step + 1, &note).await
    }
}
