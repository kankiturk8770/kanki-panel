use super::*;

/// A send error that means the customer is gone for the bot (blocked it, deleted the account, chat unknown),
/// not a busy moment (429) or a cut connection
pub(super) fn gone_chat(e: &str) -> bool {
    let e = e.to_lowercase();
    e.starts_with("forbidden")
        || e.contains("bot was blocked")
        || e.contains("chat not found")
        || e.contains("user is deactivated")
}

impl Bot {
    /// The bot's @username, asked from Telegram once
    pub(super) async fn my_username(&self) -> String {
        let known = self
            .me_name
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !known.is_empty() {
            return known;
        }
        let me = self
            .call("getMe", json!({}))
            .await
            .and_then(|v| v["username"].as_str().map(|s| s.to_string()))
            .unwrap_or_default();
        // 3.73: kept in the database too, so a moment Telegram does not answer never gives «https://t.me/?start=…»
        let me = if valid_bot_name(&me) {
            if self.db().get("bot_username") != me {
                self.db().set("bot_username", &me);
            }
            me
        } else {
            let saved = self.db().get("bot_username");
            if valid_bot_name(&saved) {
                saved
            } else {
                String::new()
            }
        };
        if !me.is_empty() {
            *self.me_name.lock().unwrap_or_else(|e| e.into_inner()) = me.clone();
        }
        me
    }

    /// Copies one message to every bot user (optionally pinning it in each chat); returns how many got it.
    pub(super) async fn broadcast(&self, from: i64, msg_id: i64, pin: bool) -> i64 {
        let db = &self.app.db;
        let ids: Vec<i64> = match db.rows("SELECT tg_id FROM bot_users WHERE blocked=0", [], |r| {
            r.get(0)
        }) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("bot: broadcast list not read: {}", e);
                return 0;
            }
        };
        let mut ok = 0;
        for t in ids {
            match self
                .call_res(
                    "copyMessage",
                    json!({"chat_id": t, "from_chat_id": from, "message_id": msg_id}),
                )
                .await
            {
                Ok(res) => {
                    ok += 1;
                    if pin {
                        if let Some(nid) = res["message_id"].as_i64() {
                            self.best_effort("pinChatMessage", json!({"chat_id": t, "message_id": nid, "disable_notification": true})).await;
                        }
                    }
                }
                Err(e) => self.mark_gone(t, &e),
            }
            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        }
        ok
    }

    /// The reason getUpdates last failed ("" = it works). A refusal by Telegram (wrong token, another
    /// program polling the bot, a webhook) is kept apart from a connection cut on the way.
    pub(super) fn set_poll_error(&self, e: &str) {
        if self.db().get("bot_poll_error") != e {
            self.db().set("bot_poll_error", e);
        }
    }

    pub(super) async fn call(&self, m: &str, body: Value) -> Option<Value> {
        self.call_res(m, body).await.ok()
    }

    /// A Bot API call with Telegram's reason when it fails
    pub(super) async fn call_res(&self, m: &str, mut body: Value) -> Result<Value, String> {
        en_body(&mut body);
        rtl_body(&mut body);
        let plain = body.clone();
        let mut painted = body;
        self.paint(&mut painted, true);
        let had_icons = painted.to_string().contains("icon_custom_emoji_id");
        match self.call_raw(m, painted).await {
            // a premium emoji Telegram does not take (the owner's Premium ended, the emoji was removed): the message
            // still goes, with the buttons' plain emoji
            Err(why) if had_icons && why.to_lowercase().contains("emoji") => {
                let mut b = plain;
                self.paint(&mut b, false);
                self.call_raw(m, b).await
            }
            r => r,
        }
    }

    /// `call_res` without the fallback: the preview of a premium emoji must fail when Telegram refuses it
    pub(super) async fn call_strict(&self, m: &str, mut body: Value) -> Result<Value, String> {
        self.paint(&mut body, true);
        self.call_raw(m, body).await
    }

    pub(super) async fn call_raw(&self, m: &str, body: Value) -> Result<Value, String> {
        // a lost message is worse than a late one: Telegram's «too many requests» (429, it says how long to wait),
        // its own errors (5xx) and a connection that never started are tried again, up to 3 more times. getUpdates is
        // not: its loop asks again by itself. An error never carries the request's address (it holds the bot token).
        let tries = if m == "getUpdates" { 1 } else { 4 };
        let mut v = Value::Null;
        for i in 0..tries {
            let last = i + 1 == tries;
            match self
                .http
                .post(format!("{}/bot{}/{}", self.api, self.token, m))
                .json(&body)
                .send()
                .await
            {
                Err(e) if !last && e.is_connect() => {
                    tokio::time::sleep(std::time::Duration::from_millis(700 * (i as u64 + 1)))
                        .await;
                    continue;
                }
                Err(e) => return Err(e.without_url().to_string()),
                Ok(r) => {
                    let status = r.status().as_u16();
                    v = r.json().await.map_err(|e| e.without_url().to_string())?;
                    if v["ok"].as_bool() == Some(true) || last {
                        break;
                    }
                    let wait = match v["error_code"].as_i64().unwrap_or(status as i64) {
                        429 => {
                            v["parameters"]["retry_after"]
                                .as_u64()
                                .unwrap_or(1)
                                .clamp(1, 30)
                                * 1000
                        }
                        500..=599 => 700 * (i as u64 + 1),
                        _ => break,
                    };
                    tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                }
            }
        }
        if v["ok"].as_bool() == Some(true) {
            return Ok(v["result"].clone());
        }
        let why = v["description"]
            .as_str()
            .unwrap_or("telegram error")
            .to_string();
        // 409 on getUpdates: another program polls this bot (an old panel still running after a move):
        // both would answer customers and both would post to the channel
        if m == "getUpdates" && v["error_code"].as_i64() == Some(409) {
            self.db().set("bot_conflict", &now().to_string());
        }
        Err(why)
    }

    pub(super) async fn send(&self, chat: i64, text: &str, kb: Option<Value>) -> Option<Value> {
        let mut body = json!({"chat_id": chat, "text": text, "parse_mode": "HTML", "disable_web_page_preview": true});
        if let Some(k) = kb {
            body["reply_markup"] = k;
        }
        self.call("sendMessage", body).await
    }

    pub(super) async fn edit(&self, chat: i64, mid: i64, text: &str, kb: Option<Value>) {
        self.edit_ok(chat, mid, text, kb).await;
    }

    /// `edit`, with whether the customer has the text now (edited, or sent as a new message).
    /// Every menu is a «screen»: the chat keeps one, and a new one takes the place of the last (see `screens`).
    pub(super) async fn edit_ok(&self, chat: i64, mid: i64, text: &str, kb: Option<Value>) -> bool {
        // 0: no message to edit (or one that must stay, see `keeps`): a new one
        if mid == 0 {
            let Some(m) = self.send(chat, text, kb).await else {
                return false;
            };
            self.new_screen(chat, m["message_id"].as_i64().unwrap_or(0), text)
                .await;
            return true;
        }
        let mut body = json!({"chat_id": chat, "message_id": mid, "text": text, "parse_mode": "HTML", "disable_web_page_preview": true});
        if let Some(k) = kb.clone() {
            body["reply_markup"] = k;
        }
        // a message that cannot be edited any more gets a new one; the same text again (a button tapped
        // twice) is not a reason to send a second message
        match self.call_res("editMessageText", body).await {
            Ok(_) => {}
            Err(e) if e.contains("message is not modified") => {}
            Err(_) => {
                let Some(m) = self.send(chat, text, kb).await else {
                    return false;
                };
                self.new_screen(chat, m["message_id"].as_i64().unwrap_or(0), text)
                    .await;
                return true;
            }
        }
        self.new_screen(chat, mid, text).await;
        true
    }

    /// `mid` is now the chat's menu: the one before it (another message) is deleted. A message that delivered
    /// something (a link, a config) is never kept as a screen, so it is never deleted later.
    pub(super) async fn new_screen(&self, chat: i64, mid: i64, text: &str) {
        if chat == 0 || mid == 0 {
            return;
        }
        let keep = has_config(text);
        let old = {
            let mut g = self.screens.lock().unwrap_or_else(|e| e.into_inner());
            if g.len() > 100_000 {
                g.clear();
            }
            if keep {
                g.remove(&chat)
            } else {
                g.insert(chat, mid)
            }
        };
        if let Some(o) = old.filter(|o| *o != mid) {
            self.best_effort("deleteMessage", json!({"chat_id": chat, "message_id": o}))
                .await;
        }
    }

    /// The chat's menu goes away (before a purchase is delivered: the payment page is not needed any more)
    pub(super) async fn close_screen(&self, chat: i64) {
        let old = self
            .screens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&chat);
        if let Some(o) = old {
            self.best_effort("deleteMessage", json!({"chat_id": chat, "message_id": o}))
                .await;
        }
    }

    /// A customer's typed answer (a name, a code, a link) is removed once it is read, so the chat stays one page
    pub(super) async fn drop_typed(&self, m: &Value) {
        let (chat, id) = (
            m["chat"]["id"].as_i64().unwrap_or(0),
            m["message_id"].as_i64().unwrap_or(0),
        );
        if chat != 0 && id != 0 {
            self.best_effort("deleteMessage", json!({"chat_id": chat, "message_id": id}))
                .await;
        }
    }

    /// Answers a button tap. Telegram takes only the first answer, so a tap is answered once: the first
    /// call wins and later ones do nothing (`on_callback` gives an empty answer at the end when none was given).
    pub(super) async fn answer(&self, id: &str, text: &str, alert: bool) {
        if !id.is_empty() {
            let t = now();
            let mut g = self.answered.lock().unwrap_or_else(|e| e.into_inner());
            g.retain(|_, at| t - *at < ANSWER_KEEP);
            if g.insert(id.to_string(), t).is_some() {
                return;
            }
        }
        self.call(
            "answerCallbackQuery",
            json!({"callback_query_id": id, "text": text, "show_alert": alert}),
        )
        .await;
    }

    /// This customer's menu button: "my panel" with a working account, else "open the app / buy"
    pub(super) async fn set_menu(&self, tg: i64) {
        let mini = crate::miniapp::url(&self.app);
        if !mini.starts_with("https://") || self.db().get("mini_menu") == "0" || tg <= 0 {
            return;
        }
        let mine = self.db().users_of_tg(tg).iter().any(|u| u.active());
        let text = if mine { MENU_MINE } else { MENU_NEW };
        self.best_effort("setChatMenuButton", json!({"chat_id": tg, "menu_button": {"type": "web_app", "text": text, "web_app": {"url": mini}}})).await;
    }

    /// An order that waits for a decision, to every admin with its two buttons (and its receipt's `photo`), remembering
    /// each copy so the decision can be written on all of them
    pub(super) async fn notify_order(&self, oid: i64, text: &str, photo: Option<&str>) {
        let kb = ik(vec![vec![
            b("✅ تأیید", &format!("ap:{}", oid)),
            b("❌ رد", &format!("rj:{}", oid)),
        ]]);
        let mut copies = vec![];
        for a in &self.admins {
            let sent = match photo {
                Some(p) => self.call("sendPhoto", json!({"chat_id": a, "photo": p, "caption": text, "parse_mode": "HTML", "reply_markup": kb})).await,
                None => self.send(*a, text, Some(kb.clone())).await,
            };
            if let Some(mid) = sent.as_ref().and_then(|m| m["message_id"].as_i64()) {
                copies.push((*a, mid, photo.is_some(), text.to_string()));
            }
        }
        self.order_msgs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(oid, copies);
    }

    /// Writes an order's decision under every admin's copy of it (and the copy that was tapped, e.g. in the open
    /// orders list); with no buttons, so it cannot be tapped again
    pub(super) async fn mark_order(&self, oid: i64, q: &Value, note: &str) {
        let mut list = self
            .order_msgs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&oid)
            .cloned()
            .unwrap_or_default();
        let msg = &q["message"];
        let (chat, mid) = (
            msg["chat"]["id"].as_i64().unwrap_or(0),
            msg["message_id"].as_i64().unwrap_or(0),
        );
        if mid > 0 && !list.iter().any(|c| c.0 == chat && c.1 == mid) {
            let photo = msg["photo"].is_array();
            let text = esc(msg[if photo { "caption" } else { "text" }]
                .as_str()
                .unwrap_or(""));
            list.push((chat, mid, photo, text));
        }
        for (chat, mid, photo, text) in list {
            let body = format!("{}\n\n{}", text, note);
            if photo {
                self.call("editMessageCaption", json!({"chat_id": chat, "message_id": mid, "caption": body, "parse_mode": "HTML"})).await;
            } else {
                self.call("editMessageText", json!({"chat_id": chat, "message_id": mid, "text": body, "parse_mode": "HTML", "disable_web_page_preview": true})).await;
            }
        }
    }

    pub(super) async fn notify_admins(&self, text: &str, kb: Option<Value>) {
        for a in &self.admins {
            self.send(*a, text, kb.clone()).await;
        }
    }

    /// Sends a file; true when Telegram took it
    pub(super) async fn send_doc(
        &self,
        chat: i64,
        bytes: Vec<u8>,
        name: &str,
        caption: &str,
    ) -> bool {
        // tried again as call_res does: Telegram's «too many requests» and its 5xx, and a connection that never started
        for i in 0..4u64 {
            let part = reqwest::multipart::Part::bytes(bytes.clone()).file_name(name.to_string());
            let form = reqwest::multipart::Form::new()
                .text("chat_id", chat.to_string())
                .text("caption", fa_digits(caption))
                .part("document", part);
            let wait = match self
                .http
                .post(format!("{}/bot{}/sendDocument", self.api, self.token))
                .multipart(form)
                .timeout(std::time::Duration::from_secs(600))
                .send()
                .await
            {
                Ok(r) => {
                    let status = r.status().as_u16() as i64;
                    let v = r.json::<Value>().await.unwrap_or(Value::Null);
                    if v["ok"].as_bool() == Some(true) {
                        return true;
                    }
                    match v["error_code"].as_i64().unwrap_or(status) {
                        429 => {
                            v["parameters"]["retry_after"]
                                .as_u64()
                                .unwrap_or(1)
                                .clamp(1, 30)
                                * 1000
                        }
                        500..=599 => 700 * (i + 1),
                        _ => return false,
                    }
                }
                Err(e) if e.is_connect() => 700 * (i + 1),
                Err(_) => return false,
            };
            if i < 3 {
                tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            }
        }
        false
    }

    /// Whether this person is in the channel customers must join (true when there is none)
    pub(super) async fn joined(&self, uid: i64) -> bool {
        let ch = self.db().get("channel");
        if ch.is_empty() || self.admin(uid) {
            return true;
        }
        // a member is not asked again for 10 minutes (every tap asked Telegram before); one who is not is asked each time
        if self
            .members
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&uid)
            .map(|t| *t > now())
            .unwrap_or(false)
        {
            return true;
        }
        let ok = match self
            .call("getChatMember", json!({"chat_id": ch, "user_id": uid}))
            .await
        {
            Some(v) => matches!(
                v["status"].as_str(),
                Some("member") | Some("administrator") | Some("creator")
            ),
            None => return true,
        };
        if ok {
            let mut m = self.members.lock().unwrap_or_else(|e| e.into_inner());
            if m.len() > 50_000 {
                let t = now();
                m.retain(|_, until| *until > t);
            }
            m.insert(uid, now() + 600);
        }
        ok
    }

    /// The required channel's page; «عضو شدم» goes on to `next` (a button's data)
    pub(super) async fn ask_join(&self, chat: i64, next: &str) {
        let ch = self.db().get("channel");
        let link = format!("url:https://t.me/{}", ch.trim_start_matches('@'));
        self.send(
            chat,
            &page(
                "📢 عضویت در کانال",
                &[
                    &fact("کانال", &ltr(&esc(&ch))),
                    "👇 عضو شوید و «عضو شدم» را بزنید.",
                ],
            ),
            Some(ik(vec![
                vec![b("📢 عضویت در کانال", &link)],
                vec![b("✅ عضو شدم", &format!("@{}@{}", GREEN, next))],
            ])),
        )
        .await;
    }

    /// A database write whose failure changes nothing for the customer (a name, a flag): logged under `what`
    pub(super) fn note_write(&self, what: &str, sql: &str, p: &[&dyn rusqlite::ToSql]) -> bool {
        match self.db().exec(sql, p) {
            Ok(_) => true,
            Err(e) => {
                eprintln!("bot: {}: {}", what, e);
                false
            }
        }
    }

    /// A Bot API call nothing waits on (a chat action, removing an old message): its failure is logged
    pub(super) async fn best_effort(&self, m: &str, body: Value) {
        if let Err(e) = self.call_res(m, body).await {
            eprintln!(
                "bot: {} failed: {}",
                m,
                e.chars().take(200).collect::<String>()
            );
        }
    }

    /// A chat Telegram says is gone for the bot is not written to again (a busy moment or a cut connection is not that)
    pub(super) fn mark_gone(&self, tg: i64, why: &str) {
        if gone_chat(why) {
            self.note_write(
                "a gone chat not marked",
                "UPDATE bot_users SET blocked=1 WHERE tg_id=?1",
                &[&tg],
            );
        }
    }

    /// One message of many; false when it did not arrive
    pub(super) async fn send_or_mark(&self, tg: i64, text: &str, kb: Value) -> bool {
        let body = json!({"chat_id": tg, "text": text, "parse_mode": "HTML", "disable_web_page_preview": true, "reply_markup": kb});
        match self.call_res("sendMessage", body).await {
            Ok(_) => true,
            Err(e) => {
                self.mark_gone(tg, &e);
                false
            }
        }
    }

    /// Something an admin asked for did not work: what, and why
    pub(super) async fn admin_error(&self, chat: i64, mid: i64, what: &str, why: &str) {
        let t = format!("⚠️ {}: <code>{}</code>", what, esc(why));
        let back = Some(ik(vec![vec![b("⬅️ پنل مدیریت", "adm")]]));
        self.edit(chat, mid, &t, back).await
    }
}
