//! The video tutorials: their list (setting `guides`), and the owner's page for each
use super::*;

/// What the owner sends next for a tutorial
#[derive(Clone, Copy)]
pub(super) enum GuideStep {
    New,
    Title(i64),
    Caption(i64),
    File(i64),
}

/// The media of a message the admin sent for a tutorial: (kind, file id or text).
fn media_of(m: &Value) -> Option<(String, String)> {
    let id = |v: &Value| v["file_id"].as_str().map(|s| s.to_string());
    if let Some(f) = id(&m["video"]) {
        return Some(("video".into(), f));
    }
    if let Some(f) = id(&m["animation"]) {
        return Some(("animation".into(), f));
    }
    if let Some(f) = id(&m["document"]) {
        return Some(("document".into(), f));
    }
    if let Some(f) = m["photo"].as_array().and_then(|a| a.last()).and_then(id) {
        return Some(("photo".into(), f));
    }
    let t = m["text"].as_str().unwrap_or("").trim();
    if !t.is_empty() {
        return Some(("text".into(), String::new()));
    }
    None
}

fn kind_title(k: &str) -> &'static str {
    match k {
        "video" => "ویدیو",
        "animation" => "گیف",
        "document" => "فایل",
        "photo" => "عکس",
        _ => "متن",
    }
}

/// The apps and devices a tutorial is pinned to («v:a»)
pub(super) fn pins(g: &Value) -> Vec<String> {
    g["for"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t.as_str())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

impl Bot {
    /// Tutorials, in order; the first one is the "connection tutorial" under the account message.
    /// Kept as JSON in the setting `guides`: [{id, title, kind, file, caption}].
    pub(super) fn guides(&self) -> Vec<Value> {
        serde_json::from_str::<Value>(&self.db().get("guides"))
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn save_guides(&self, g: &[Value]) {
        self.edit_guides(|x| *x = g.to_vec());
    }

    /// Every change of the tutorial list: read, changed by `f` and saved under one lock (two admins editing at once
    /// never lose each other's change)
    pub(super) fn edit_guides<T>(&self, f: impl FnOnce(&mut Vec<Value>) -> T) -> T {
        static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _held = L.lock().unwrap_or_else(|e| e.into_inner());
        let mut g = self.guides();
        let out = f(&mut g);
        self.db().set("guides", &Value::Array(g).to_string());
        out
    }

    pub(super) fn guide(&self, id: i64) -> Option<Value> {
        self.guides()
            .into_iter()
            .find(|g| g["id"].as_i64() == Some(id))
    }

    /// Changes one field of a tutorial.
    fn guide_set(&self, id: i64, field: &str, value: Value) {
        self.edit_guides(|g| {
            for x in g.iter_mut() {
                if x["id"].as_i64() == Some(id) {
                    x[field] = value.clone();
                }
            }
        });
    }

    /// Sends one tutorial (video, gif, file, photo or text) with a button back to the main menu; whether it got there.
    pub(super) async fn send_guide(&self, chat: i64, g: &Value) -> bool {
        let kind = g["kind"].as_str().unwrap_or("text");
        let file = g["file"].as_str().unwrap_or("");
        let title = g["title"].as_str().unwrap_or("");
        let cap = g["caption"]
            .as_str()
            .filter(|c| !c.trim().is_empty())
            .unwrap_or(title)
            .to_string();
        let kb = ik(vec![vec![b(&self.bt("home"), "home")]]);
        let (method, field) = match kind {
            "video" => ("sendVideo", "video"),
            "animation" => ("sendAnimation", "animation"),
            "photo" => ("sendPhoto", "photo"),
            "document" => ("sendDocument", "document"),
            _ => ("", ""),
        };
        if method.is_empty() || file.is_empty() {
            return self.send(chat, &esc(&cap), Some(kb)).await.is_some();
        }
        let short: String = cap.chars().take(1000).collect();
        let mut body = json!({"chat_id": chat, "caption": esc(&short), "parse_mode": "HTML", "reply_markup": kb});
        body[field] = json!(file);
        if kind == "video" {
            body["supports_streaming"] = json!(true);
        }
        let sent = self.call(method, body).await.is_some();
        if !sent {
            self.send(
                chat,
                "⚠️ <b>آموزش فرستاده نشد</b>\n\n▫️ به پشتیبانی پیام دهید.",
                None,
            )
            .await;
        }
        sent
    }

    /// The tutorial button for under the account / app messages (only when a tutorial exists).
    pub(super) fn guide_row(&self) -> Option<Vec<(String, String)>> {
        if self.guides().is_empty() {
            None
        } else {
            Some(vec![b(&self.bt("guide_acc"), "guide1")])
        }
    }

    pub(super) async fn videos_page(&self, chat: i64, mid: i64) {
        let list = self.guides();
        let mut rows: Kb = list
            .iter()
            .enumerate()
            .map(|(i, x)| {
                let t = format!(
                    "{} {} · {}",
                    if i == 0 { "⭐️" } else { "🎬" },
                    x["title"].as_str().unwrap_or(""),
                    kind_title(x["kind"].as_str().unwrap_or(""))
                );
                vec![b(&t, &format!("v:see:{}", x["id"].as_i64().unwrap_or(0)))]
            })
            .collect();
        rows.push(vec![b("➕ آموزش تازه", "v:new")]);
        rows.push(to_menu());
        let t = if list.is_empty() {
            "🎬 <b>آموزش‌ها</b>\n\n▫️ هنوز آموزشی نیست.\n▫️ با اولین آموزش، دکمه‌اش برای کاربرها روشن می‌شود."
        } else {
            "🎬 <b>آموزش‌ها</b>\n\n▫️ ⭐️ آموزش اصلی، زیر پیام اشتراک\n\n👇 آموزش را انتخاب کنید:"
        };
        self.edit(chat, mid, t, Some(ik(rows))).await
    }

    /// `v:<what>[:<tutorial>[:<app>:<device>]]`
    pub(super) async fn video_cb(&self, uid: i64, chat: i64, mid: i64, rest: &str) {
        let p: Vec<&str> = rest.splitn(3, ':').collect();
        let id: i64 = p.get(1).and_then(|x| x.parse().ok()).unwrap_or(0);
        let ask = match p[0] {
            "new" => Some((GuideStep::New, "🎬 <b>آموزش تازه</b>\n\n▫️ ویدیو، گیف، فایل، عکس یا متن\n▫️ خط اول متن، عنوان آموزش می‌شود\n\n👇 بفرستید:")),
            "title" => Some((GuideStep::Title(id), "✏️ عنوان تازه‌ی آموزش را بفرستید:")),
            "cap" => Some((GuideStep::Caption(id), "✏️ متن زیر آموزش را بفرستید (برای پاک کردن، یک خط تیره -):")),
            "file" => Some((GuideStep::File(id), "🔄 ویدیو، گیف، فایل، عکس یا متن تازه را بفرستید:")),
            _ => None,
        };
        if let Some((step, t)) = ask {
            let back = if id > 0 {
                format!("v:see:{}", id)
            } else {
                "a:guides".into()
            };
            return self
                .ask_page(uid, chat, mid, Wait::Guide(step), t, &back)
                .await;
        }
        match p[0] {
            "play" => {
                if let Some(g) = self.guide(id) {
                    self.send_guide(chat, &g).await;
                }
                return;
            }
            "first" => self.edit_guides(|g| {
                if let Some(i) = g.iter().position(|x| x["id"].as_i64() == Some(id)) {
                    let x = g.remove(i);
                    g.insert(0, x);
                }
            }),
            "del" => {
                let rows = vec![
                    vec![b("🗑 بله، حذف کن", &format!("v:dely:{}", id))],
                    vec![b("⬅️ نه", &format!("v:see:{}", id))],
                ];
                let t = "⚠️ این آموزش حذف شود؟";
                return self.edit(chat, mid, t, Some(ik(rows))).await;
            }
            "dely" => {
                self.edit_guides(|g| g.retain(|x| x["id"].as_i64() != Some(id)));
                return self.videos_page(chat, mid).await;
            }
            "pin" => return self.pins_page(chat, mid, id, p.get(2).copied()).await,
            _ => {}
        }
        self.video_page(chat, mid, id).await
    }

    async fn video_page(&self, chat: i64, mid: i64, id: i64) {
        let list = self.guides();
        let Some(pos) = list.iter().position(|x| x["id"].as_i64() == Some(id)) else {
            return self.videos_page(chat, mid).await;
        };
        let x = &list[pos];
        let or = |t: &str, none: &str| {
            if t.trim().is_empty() {
                none.to_string()
            } else {
                esc(t)
            }
        };
        let pinned: Vec<String> = pins(x)
            .iter()
            .filter_map(|t| t.split_once(':'))
            .map(|(a, o)| how_target_title(a, o))
            .collect();
        let facts = [
            fact("نوع", kind_title(x["kind"].as_str().unwrap_or(""))),
            fact(
                "متن",
                &or(x["caption"].as_str().unwrap_or(""), "همان عنوان"),
            ),
            fact(
                "در راهنمای اتصال",
                &or(&pinned.join("، "), "فقط فهرست آموزش‌ها"),
            ),
        ];
        let to = |what: &str| format!("v:{}:{}", what, id);
        let mut rows: Kb = vec![
            vec![b("▶️ پیش‌نمایش", &to("play"))],
            vec![b("✏️ عنوان", &to("title")), b("✏️ متن", &to("cap"))],
            vec![
                b("🔄 فایل تازه", &to("file")),
                b("📌 جای نمایش", &to("pin")),
            ],
        ];
        if pos > 0 {
            rows.push(vec![b("⭐️ آموزش اصلی کن", &to("first"))]);
        }
        rows.push(vec![b("🗑 حذف", &to("del"))]);
        rows.push(vec![b("⬅️ آموزش‌ها", "a:guides")]);
        let star = if pos == 0 { "⭐️" } else { "🎬" };
        let title = format!("{} {}", star, esc(x["title"].as_str().unwrap_or("")));
        let t = page(&title, &[&facts.join("\n")]);
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    /// Where a tutorial shows in the connection guide: a switch per app and device (`turn` = the one tapped)
    async fn pins_page(&self, chat: i64, mid: i64, id: i64, turn: Option<&str>) {
        let Some(g) = self.guide(id) else {
            return self.videos_page(chat, mid).await;
        };
        let mut on = pins(&g);
        let known = |t: &str| HOW_TARGETS.iter().any(|x| format!("{}:{}", x.0, x.1) == t);
        if let Some(t) = turn.filter(|t| known(t)) {
            match on.iter().position(|x| x == t) {
                Some(i) => {
                    on.remove(i);
                }
                None => on.push(t.into()),
            }
            self.guide_set(id, "for", json!(on));
        }
        let mut rows = grid(
            HOW_TARGETS
                .iter()
                .map(|(a, o)| {
                    let t = format!("{}:{}", a, o);
                    let mark = if on.contains(&t) { "✅" } else { "▫️" };
                    let name = format!("{} {}", mark, how_target_title(a, o));
                    b(&name, &format!("v:pin:{}:{}", id, t))
                })
                .collect(),
            2,
        );
        rows.push(vec![b("⬅️ همین آموزش", &format!("v:see:{}", id))]);
        let t = page(
            &format!("📌 {}", esc(g["title"].as_str().unwrap_or(""))),
            &[
                "▫️ در راهنمای اتصال و صفحه‌ی همان دستگاه در مرکز آموزش، این آموزش هم دیده می‌شود.\n▫️ بدون جای مشخص، در «آموزش‌های ویدیویی» می‌ماند.",
                "👇 برنامه‌ها را انتخاب کنید:",
            ],
        );
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    pub(super) async fn video_typed(
        &self,
        uid: i64,
        chat: i64,
        step: GuideStep,
        text: &str,
        m: &Value,
    ) {
        let short: String = text.chars().take(40).collect();
        let id = match step {
            GuideStep::Title(id) if !short.is_empty() => {
                self.guide_set(id, "title", json!(short));
                id
            }
            GuideStep::Caption(id) => {
                let v = if text == "-" || text == "—" {
                    ""
                } else {
                    text
                };
                self.guide_set(id, "caption", json!(v));
                id
            }
            _ => match media_of(m) {
                Some((kind, file)) => self.save_video(step, &kind, &file, m),
                None => {
                    let t = "⚠️ ویدیو، گیف، فایل، عکس یا متن بفرستید:";
                    return self
                        .ask_page(uid, chat, 0, Wait::Guide(step), t, "a:guides")
                        .await;
                }
            },
        };
        self.video_page(chat, 0, id).await
    }

    /// A new tutorial, or another file for one; its number
    fn save_video(&self, step: GuideStep, kind: &str, file: &str, m: &Value) -> i64 {
        let cap = m["caption"].as_str().or_else(|| m["text"].as_str());
        let cap = cap.unwrap_or("").trim().to_string();
        if let GuideStep::File(id) = step {
            self.guide_set(id, "kind", json!(kind));
            self.guide_set(id, "file", json!(file));
            if !cap.is_empty() {
                self.guide_set(id, "caption", json!(cap));
            }
            return id;
        }
        self.edit_guides(|g| {
            let id = g.iter().filter_map(|x| x["id"].as_i64()).max().unwrap_or(0) + 1;
            let first: String = cap.lines().next().unwrap_or("").chars().take(40).collect();
            let title = if first.trim().is_empty() {
                format!("آموزش {}", g.len() + 1)
            } else {
                first.trim().to_string()
            };
            g.push(json!({"id": id, "title": title, "kind": kind, "file": file, "caption": cap}));
            id
        })
    }
}
