use super::*;

/// The most files one tap sends
const MOST_FILES: usize = 8;

/// Does account `u` get configs of kind `code` (amz = the AmneziaVPN backup, w / a = WireGuard / AmneziaWG files, v = the
/// V2Ray subscription link; a country after ':' is ignored)? Only a working account (an admin may fetch a stopped one's),
/// and only what its tier delivers.
pub(crate) fn delivers(u: &User, code: &str, admin: bool) -> bool {
    let own = match code.split(':').next() {
        Some("amz" | "w" | "a") => u.shows_wg(),
        Some("v") => u.shows_v2(),
        _ => false,
    };
    own && (admin || u.active())
}

/// Which app opens the files, and how
fn files_help(code: &str) -> &'static str {
    if code == "w" {
        "📥 <b>فایل‌های WireGuard</b>\n\n▫️ برنامه: <b>WireGuard</b>\n▫️ در برنامه: <code>➕ › Import from file</code>"
    } else {
        "📥 <b>فایل‌های AmneziaWG</b>\n\n▫️ برنامه: <b>AmneziaWG</b> یا <b>AmneziaVPN</b>\n▫️ در برنامه: <code>➕ › Import from file</code>\n⚠️ آخرین نسخه‌ی برنامه لازم است (AmneziaWG نسخه‌ی 3.1، AmneziaVPN نسخه‌ی 5)\n⚠️ با برنامه‌ی WireGuard معمولی وصل نمی‌شود"
    }
}

impl Bot {
    /// Sends `code` of an account: `v` its V2Ray link, `w` / `a` its WireGuard / AmneziaWG files (`w:TR` only those of one
    /// country) after a word on the app that opens them. True when the customer got something.
    pub(crate) async fn send_configs(&self, chat: i64, qid: &str, u: &User, code: &str) -> bool {
        if !self.may_deliver(chat, qid, u, code).await {
            return false;
        }
        let kind = code.split(':').next().unwrap_or("");
        if kind == "v" {
            return self.send_v2_sub(chat, u).await;
        }
        self.send(chat, files_help(kind), None).await;
        self.send_files(chat, qid, u, code).await
    }

    /// The WireGuard (`w`) or AmneziaWG (`a`) files of an account, one a server (its straight one, then the one through the
    /// tunnel)
    pub(super) async fn send_files(&self, chat: i64, qid: &str, u: &User, code: &str) -> bool {
        let (kind, cc) = code.split_once(':').unwrap_or((code, ""));
        let (proto, title) = if kind == "w" {
            ("wireguard", "WireGuard")
        } else {
            ("amneziawg", "AmneziaWG")
        };
        // ("?" = the servers whose country is not known yet)
        let known = cc.trim().to_uppercase().replace('?', "");
        let mut list: Vec<(crate::db::Node, bool)> = vec![];
        for n in crate::api::user_nodes(&self.app, u) {
            if !cc.is_empty() && crate::exitgeo::cc(&self.app, &n.id).to_uppercase() != known {
                continue;
            }
            if crate::api::node_protos(&self.app, u, &n).contains(&proto) {
                list.push((n.clone(), false));
            }
            if crate::api::twin_protos(&self.app, u, &n).contains(&proto) {
                list.push((n, true));
            }
        }
        list.truncate(MOST_FILES);
        if list.is_empty() {
            self.answer(qid, "این مورد در سرویس شما نیست.", true).await;
            return false;
        }
        let mut sent = false;
        for (n, tunnel) in list {
            let Some((name, text)) = crate::api::bot_config(&self.app, u, &n, proto, tunnel).await
            else {
                continue;
            };
            let server = if tunnel {
                crate::api::twin_name(&self.app, &n)
            } else {
                n.name.clone()
            };
            let cap = page(
                &format!("📥 {}", esc(&server)),
                &[&[
                    fact("برنامه", title),
                    fact("نام", &esc(name.trim_end_matches(".conf"))),
                ]
                .join("\n")],
            );
            sent |= self.send_doc(chat, text.into_bytes(), &name, &cap).await;
        }
        sent
    }

    /// The V2Ray subscription link of an account with how to add it: one link brings every Xray and Hysteria2
    /// config into v2rayNG / V2Box / v2rayN, and keeps them up to date
    async fn send_v2_sub(&self, chat: i64, u: &User) -> bool {
        let link = crate::api::account_link(&self.app, u);
        let t = page(
            "🔗 لینک اشتراک",
            &[
                &ltr(&format!("<code>{}</code>", esc(&link))),
                "▫️ همه‌ی سرورها با همین لینک اضافه می‌شوند\n▫️ در برنامه: <code>Import from Clipboard</code>",
            ],
        );
        let rows = vec![
            vec![b("📋 کپی لینک اشتراک", &format!("copy:{}", link))],
            self.how_devices_kb(u.id),
        ];
        self.send(chat, &t, Some(ik(rows))).await.is_some()
    }

    /// May `code` of account `u` go to `chat`? Refused (with an alert on the tap, or a message) when it may not
    async fn may_deliver(&self, chat: i64, qid: &str, u: &User, code: &str) -> bool {
        if delivers(u, code, self.admin(chat)) {
            return true;
        }
        let why = if !u.active() {
            "⛔ این اشتراک فعال نیست.\nاول آن را تمدید کنید."
        } else {
            "این نوع کانفیگ جزو سرویس شما نیست."
        };
        if qid.is_empty() {
            self.send(chat, why, None).await;
        } else {
            self.answer(qid, why, true).await;
        }
        false
    }

    /// The AmneziaVPN backup of an account for one platform (i, a, w), with how to restore it.
    /// True when the customer got the file.
    pub(crate) async fn send_amnezia(&self, chat: i64, qid: &str, u: &User, code: &str) -> bool {
        if !self.may_deliver(chat, qid, u, "amz").await {
            return false;
        }
        let Some(plat) = crate::amnezia::platform(code) else {
            return false;
        };
        let cfgs = crate::api::amnezia_configs(&self.app, u).await;
        let Some(body) = crate::amnezia::backup(&cfgs, plat) else {
            self.answer(qid, "برای سرویس شما بکاپ AmneziaVPN فعال نیست.", true)
                .await;
            return false;
        };
        self.send_amnezia_file(chat, u, &cfgs, body).await
    }

    /// The AmneziaVPN backup `body` (made from `cfgs`) with its install steps
    pub(crate) async fn send_amnezia_file(
        &self,
        chat: i64,
        u: &User,
        cfgs: &[(String, String)],
        body: String,
    ) -> bool {
        // the servers in the file, in its order (straight AmneziaWG, through Iran, WireGuard, Xray), with their flags
        let mut list = String::new();
        for (i, (name, _)) in cfgs.iter().enumerate() {
            let line = format!("▫️ {}\n", esc(name));
            // Telegram's caption is at most 1024 characters: the steps below matter more than a long list
            if list.chars().count() + line.chars().count() > 420 {
                list.push_str(&format!("… و {} سرور دیگر\n", cfgs.len() - i));
                break;
            }
            list.push_str(&line);
        }
        let cap = format!(
            "📦 <b>بکاپ AmneziaVPN</b>\n\n{}\n1️⃣ این فایل را ذخیره کنید\n2️⃣ در برنامه: <code>Settings › Backup › Restore from backup</code>\n3️⃣ یک سرور انتخاب کنید و وصل شوید\n\n⚠️ برنامه باید نسخه‌ی 5 یا بالاتر باشد\n⚠️ سرورهای قبلی برنامه پاک می‌شوند.",
            list
        );
        self.send_doc(
            chat,
            body.into_bytes(),
            &crate::amnezia::file_name(&u.username),
            &cap,
        )
        .await
    }
}
