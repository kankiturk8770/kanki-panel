use super::*;

impl Bot {
    /// For the mini app: false (and the "join the channel" message in the chat) when the required channel is
    /// not joined, as every button of the bot does
    pub(crate) async fn mini_gate(&self, uid: i64) -> bool {
        if self.joined(uid).await {
            return true;
        }
        self.ask_join(uid).await;
        false
    }

    /// No config name chosen yet: the first purchase or trial asks for one (with the Telegram name as a one-tap answer)
    pub(crate) fn needs_name(&self, uid: i64) -> bool {
        !valid_cfg_name(&self.db().with(|c| {
            c.query_row(
                "SELECT COALESCE(cfg_name,'') FROM bot_users WHERE tg_id=?1",
                [uid],
                |r| r.get::<_, String>(0),
            )
            .unwrap_or_default()
        }))
    }

    /// The name made from the customer's Telegram name (or @username), when it has English letters
    pub(crate) fn name_hint(&self, uid: i64) -> Option<String> {
        let (first, last, uname): (String, String, String) = self.db().with(|c| c.query_row(
            "SELECT COALESCE(name,''), COALESCE(lname,''), COALESCE(uname,'') FROM bot_users WHERE tg_id=?1", [uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok())?;
        cfg_name_from(&format!("{}{}", first, last)).or_else(|| cfg_name_from(&uname))
    }

    /// The "type a name" page: «use my Telegram name» when there is one, and back
    pub(super) async fn ask_name(&self, uid: i64, chat: i64, mid: i64, next: Next) {
        self.ask(uid, Wait::Name(next));
        let mut rows: Kb = vec![];
        if let Some(h) = self.name_hint(uid) {
            let to = if next == Next::Trial { "trial" } else { "buy" };
            rows.push(vec![b(
                &format!("⏭ نام تلگرام: {}", h),
                &format!("cfgsk:{}", to),
            )]);
        }
        rows.push(vec![b(&self.bt("back"), "home")]);
        self.edit(chat, mid, &self.name_prompt(""), Some(ik(rows)))
            .await;
    }

    /// `cfgsk:<buy | trial>`: the Telegram name is taken
    pub(super) async fn take_name_hint(&self, uid: i64, chat: i64, next: &str) {
        if let Some(h) = self.name_hint(uid) {
            self.asked(uid);
            let next = if next == "trial" {
                Next::Trial
            } else {
                Next::Buy
            };
            self.name_chosen(uid, chat, next, &h).await;
        }
    }

    /// The name a customer typed
    pub(super) async fn name_typed(&self, uid: i64, chat: i64, next: Next, text: &str) {
        match self.check_name(text, 0) {
            Ok(n) => self.name_chosen(uid, chat, next, &n).await,
            Err(e) => {
                self.ask(uid, Wait::Name(next));
                self.edit(chat, 0, &e, self.home_row()).await;
            }
        }
    }

    /// The name is kept, then what was asked for goes on
    async fn name_chosen(&self, uid: i64, chat: i64, next: Next, name: &str) {
        if let Err(e) = self.save_name(uid, name) {
            eprintln!("bot: a config name not saved: {}", e);
            let t = "⚠️ <b>نام ذخیره نشد</b>\n\n▫️ چند لحظه بعد دوباره بفرستید.";
            self.send(chat, t, None).await;
            return;
        }
        match next {
            Next::Trial => {
                self.trial(uid, chat, 0).await;
            }
            Next::Buy => self.open_shop(uid, chat, 0).await,
        }
    }

    /// (a customer who never wrote to the bot has no row yet; the names Telegram gave stay as they are)
    fn save_name(&self, uid: i64, name: &str) -> Result<(), String> {
        self.db().exec(
            "INSERT INTO bot_users(tg_id,joined,cfg_name) VALUES(?1,?2,?3) ON CONFLICT(tg_id) DO UPDATE SET cfg_name=excluded.cfg_name",
            &[&uid, &now(), &name],
        )?;
        Ok(())
    }

    /// For the mini app: the config name typed there, checked as the bot checks it (Err = why not)
    pub(crate) fn set_name(&self, uid: i64, name: &str) -> Result<String, String> {
        let n = self.check_name(name.trim(), 0)?;
        self.save_name(uid, &n)?;
        Ok(n)
    }

    /// The config name for a customer: the name they chose, else the English letters and digits of their
    /// Telegram name, else of their @username. None = ask them (see `Wait::CfgName`).
    pub(super) fn cfg_name_for(&self, tg: i64) -> Option<String> {
        let r: Option<(String, String, String, String)> = self.db().with(|c| c.query_row(
            "SELECT COALESCE(cfg_name,''), COALESCE(name,''), COALESCE(lname,''), COALESCE(uname,'') FROM bot_users WHERE tg_id=?1",
            [tg], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).ok());
        let (chosen, first, last, uname) = r?;
        if valid_cfg_name(&chosen) {
            return Some(chosen);
        }
        cfg_name_from(&format!("{}{}", first, last)).or_else(|| cfg_name_from(&uname))
    }

    /// The "type a name for your config" message
    pub(super) fn name_prompt(&self, why: &str) -> String {
        format!("{}✏️ <b>نام اشتراک</b>\n\n▫️ فقط حروف انگلیسی و عدد\n▫️ از 3 تا 12 حرف، مثل <code>mahtab87</code>\n\n👇 نام را بفرستید:", why)
    }

    /// Checks a typed config name: Ok(name) or Err(message to send back)
    pub(super) fn check_name(&self, text: &str, except: i64) -> Result<String, String> {
        let t = text.trim();
        if !valid_cfg_name(t) {
            return Err(self.name_prompt("⚠️ <b>این نام قبول نشد</b>\n\n"));
        }
        if self.db().name_taken(t, except) {
            return Err(format!(
                "⚠️ <b>نام {} قبلاً گرفته شده</b>\n\n▫️ نام دیگری بفرستید، مثل <code>{}7</code>",
                esc(t),
                esc(&t.chars().take(11).collect::<String>())
            ));
        }
        Ok(t.to_string())
    }
}
