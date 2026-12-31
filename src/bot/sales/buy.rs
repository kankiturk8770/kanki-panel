use super::*;

/// The head of «🛒 خرید اشتراک» (the owner's copy, V2Ray first; the Latin names isolated, every line opened right to left)
pub(super) const BUY_HEAD: &str = "🛒 <b>انتخاب نوع اشتراک</b>\n\n\u{200F}💠 <b>اشتراک \u{2066}V2Ray\u{2069} · اقتصادی</b>\n\u{200F}لینک اشتراک پرسرعت برای وب‌گردی، دانلود، یوتیوب و اینستاگرام\n\n\u{200F}💠 <b>اشتراک آمنزیا و وایرگارد · حرفه‌ای</b>\n\u{200F}اتصال پایدار و ضدقطعی با یک فایل آماده؛ مناسب گیم\n\n\u{200F}👑 <b>اپلیکیشن \u{2066}Kanki VPN\u{2069} · اختصاصی</b>\n\u{200F}اتصال با یک کلیک، پینگ پایین و سرورهای خلوت اختصاصی\n\n👇 سرویس خود را انتخاب کنید:";

const NO_PLANS: &str = "⛔️ <b>الان پلنی برای فروش نیست</b>";

/// What lowers a price, on a line of its own ("" = nothing)
fn deal_line(d: &Deal) -> String {
    match d.key.as_str() {
        "" => String::new(),
        "offer" => format!("🎁 تخفیف خرید اول: <b>{}</b>", pct_fa(d.pct)),
        _ => format!("🎟 کد تخفیف: <b>{}</b>", pct_fa(d.pct)),
    }
}

impl Bot {
    /// A button into the mini app's shop: with `svc` its custom-plan tab of that tier, without it the whole shop; on
    /// renewing account `renew` when it is not 0. None when the mini app cannot open or custom plans are off.
    fn shop_btn(&self, renew: i64, svc: &str) -> Option<(String, String)> {
        let mini = crate::miniapp::url(&self.app);
        if !mini.starts_with("https://") || (!svc.is_empty() && !crate::shop::custom_on(self.db()))
        {
            return None;
        }
        let mut url = format!("webapp:shop:{}?buy=1", mini);
        if !svc.is_empty() {
            url.push_str(&format!("&shop={}&tab=custom", svc));
        }
        if renew > 0 {
            url.push_str(&format!("&renew={}", renew));
        }
        let key = if svc.is_empty() { "shop_all" } else { "shop" };
        Some(b(&self.bt(key), &url))
    }

    /// The shop for a new purchase: open, the customer's name known, then the kinds of plans; `Next::Deal`: straight to the
    /// plans of the code they came with, when it is for one kind
    pub(super) async fn open_shop(&self, uid: i64, chat: i64, mid: i64, next: Next) {
        if let Some(why) = self.shut(uid) {
            return self.edit(chat, mid, why, self.home_row()).await;
        }
        if self.needs_name(uid) {
            return self.ask_name(uid, chat, mid, next).await;
        }
        self.set_pending(uid, Pending::default());
        let carried = self.carried(uid).filter(|_| next == Next::Deal);
        let svc = match carried.as_ref().map(|g| &g.new[..]) {
            Some([one]) => one,
            _ => "",
        };
        self.plans_menu(chat, mid, 0, svc).await
    }

    /// A purchase for account `id` (0 = a new account). A free trial is not renewed but bought: a first purchase, with its
    /// offer, and the delivery makes this same account the bought one (`deliver_tx`).
    fn purchase_for(&self, id: i64) -> Pending {
        let trial = |u: User| u.notes == "trial";
        if id > 0 && !self.db().user(id).is_some_and(trial) {
            Pending::renew(id)
        } else {
            Pending::default()
        }
    }

    /// «تمدید» of account `id`, with the win-back code when its owner has one
    pub(super) async fn open_renewal(&self, uid: i64, chat: i64, mid: i64, id: i64, code: bool) {
        if self.account(uid, id).is_none() {
            return;
        }
        let mut pe = self.purchase_for(id);
        if pe.kind == "new" {
            return self.open_shop(uid, chat, mid, Next::Buy).await;
        }
        if code {
            pe.code = self.back_code();
            pe.pct = self.personal_code(uid, &pe.code).unwrap_or(0);
            if pe.pct == 0 {
                pe.code.clear();
            }
        }
        self.set_pending(uid, pe);
        self.plans_menu(chat, mid, id, "").await
    }

    /// The plans, for a new account or to renew account `renew` (0 = new). `svc` is the tier chosen first ("" = not yet):
    /// a new customer picks the tier, then sees only its plans; a renewal lists only the plans of its account's tier (a
    /// trial, which a purchase makes a full account, any). The prices are what this customer pays, a discount taken off.
    pub(super) async fn plans_menu(&self, chat: i64, mid: i64, renew: i64, svc: &str) {
        let mut list: Vec<Plan> = self.plans(true).into_iter().map(|x| x.0).collect();
        let on_sale: Vec<_> = SERVICES
            .iter()
            .filter(|s| list.iter().any(|p| p.service == s.0))
            .collect();
        let own = self
            .db()
            .user(renew)
            .filter(|u| renew > 0 && u.notes != "trial")
            .map(|u| u.tier().as_str());
        if on_sale.is_empty() {
            return self.edit(chat, mid, NO_PLANS, self.home_row()).await;
        }
        if own.is_some_and(|t| !on_sale.iter().any(|s| s.0 == t)) {
            let t = "⚠️ <b>الان پلنی برای تمدید این سرویس نیست</b>\n\n▫️ به پشتیبانی پیام دهید.";
            return self.edit(chat, mid, t, self.home_row()).await;
        }
        // only one tier to choose from: straight on to its plans
        let single = own.or((on_sale.len() == 1).then(|| on_sale[0].0));
        let back = self.bt("back");
        let svc = single.unwrap_or(svc);
        if !on_sale.iter().any(|s| s.0 == svc) {
            // one full-width button a tier (no price on it, so a phone never cuts it), then the mini app's shop
            let mut rows: Kb = on_sale
                .iter()
                .map(|s| vec![b(s.1, &format!("psv:{}:{}", renew, s.0))])
                .collect();
            rows.extend(self.shop_btn(renew, "").map(|x| vec![x]));
            rows.push(vec![b(&back, "home")]);
            let t = match self.carried_line(chat, renew > 0) {
                line if line.is_empty() => self.tx("txt_cats"),
                line => format!("{}\n\n{}", line, self.tx("txt_cats")),
            };
            return self.edit(chat, mid, &t, Some(ik(rows))).await;
        }
        list.retain(|p| p.service == svc);
        list.sort_by(|x, y| {
            (x.days, x.gb, x.conns, x.toman)
                .partial_cmp(&(y.days, y.gb, y.conns, y.toman))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // what a purchase here is priced with: the code of this renewal or the one they came with, or the first-purchase offer
        let mut pe = self.purchase_for(renew);
        let open = self.pending(chat);
        if pe.kind == "renew" && open.kind == "renew" && open.target == renew {
            pe = open;
        }
        let pe = self.with_carried(chat, pe, svc);
        let deal = self.deal(chat, svc, &pe);
        // the head says what the service is; the plans are only on their buttons, one a row
        let mut rows: Kb = list
            .iter()
            .map(|p| {
                let t = plan_button(p, deal.off(p.toman));
                vec![b(&t, &format!("pl:{}:{}", p.id, renew))]
            })
            .collect();
        // came with a code that is for renewals too, and has such an account: that way as well
        let again = pe.kind == "new"
            && !deal.code().is_empty()
            && self.carried(chat).is_some_and(|g| g.renew.contains(&svc))
            && self
                .db()
                .users_of_tg(chat)
                .iter()
                .any(|u| u.notes != "trial" && u.tier().as_str() == svc);
        if again {
            rows.push(vec![b("🔄 تمدید سرویس فعلی با همین تخفیف", "renew")]);
        }
        let mut shop: Vec<_> = self.shop_btn(renew, svc).into_iter().collect();
        if single.is_some() {
            shop.extend(self.shop_btn(renew, ""));
        }
        rows.push(shop);
        let to = if single.is_some() {
            "home".to_string()
        } else {
            format!("psv:{}:", renew)
        };
        rows.push(vec![b(&back, &to)]);
        let mut off = deal_line(&deal);
        if !off.is_empty() {
            off.push_str("\n▫️ قیمت‌ها با تخفیف نوشته شده‌اند.");
        }
        let head = tier_head(&self.app, svc);
        let parts = [head.as_str(), &off, "👇 پلن خود را انتخاب کنید:"];
        let t: Vec<&str> = parts.into_iter().filter(|x| !x.is_empty()).collect();
        self.edit(chat, mid, &t.join("\n\n"), Some(ik(rows))).await;
    }

    /// `pl:<plan>:<renewed account, 0 = new>`: a plan was chosen
    pub(super) async fn plan_tap(&self, uid: i64, chat: i64, mid: i64, pid: i64, renew: i64) {
        // the account in the button must be the buyer's own (or the buyer is an admin)
        if renew > 0 && self.account(uid, renew).is_none() {
            return;
        }
        let was = self.pending(uid);
        let mut pe = self.purchase_for(renew);
        // the win-back code of this same renewal stays; anything else from before is dropped
        if pe.kind == "renew" && was.kind == "renew" && was.target == renew {
            pe = was;
        }
        let pe = Pending {
            plan: pid,
            at: now(),
            ..pe
        };
        let Some(p) = self.plan_on_sale(pid).filter(|p| self.plan_fits(p, &pe)) else {
            let t = "⚠️ <b>این پلن الان ارائه نمی‌شود</b>\n\n▫️ برای سطح بالاتر، «ارتقا» را بزنید.";
            return self.edit(chat, mid, t, self.home_row()).await;
        };
        self.set_pending(uid, self.with_carried(uid, pe, &p.service));
        self.show_plan(chat, mid, uid).await;
    }

    /// From the mini app: buy plan `pid` (a new account, or more for the buyer's account `renew`); the bot shows the plan
    /// and the payment methods in the chat, exactly as after tapping the plan in the bot. False when the bot could not
    /// message the customer.
    pub(crate) async fn start_purchase(&self, uid: i64, pid: i64, renew: i64) -> bool {
        let mine = renew > 0 && self.db().user(renew).is_some_and(|u| u.tg_id == uid);
        let pe = Pending {
            plan: pid,
            ..self.purchase_for(if mine { renew } else { 0 })
        };
        let pe = match self.plan_on_sale(pid) {
            Some(p) => self.with_carried(uid, pe, &p.service),
            None => pe,
        };
        self.set_pending(uid, pe);
        self.show_plan(uid, 0, uid).await
    }

    /// The invoice of the purchase that is open, with its payment methods; true when the customer got it
    pub(super) async fn show_plan(&self, chat: i64, mid: i64, uid: i64) -> bool {
        let pe = self.pending(uid);
        let Some(p) = self.plan_on_sale(pe.plan) else {
            return false;
        };
        let (price, deal) = self.price(uid, &p, &pe);
        let upgrade = pe.kind == "upgrade";
        let methods = METHODS
            .iter()
            .filter(|(m, _)| self.method_ok(m, price))
            .map(|(m, k)| b(&self.bt(k), &format!("pay:{}", m)))
            .collect();
        let mut rows: Kb = grid(methods, 2);
        // no discount code on an upgrade (its price is an invoice); a better one than the code they came with can be typed
        if !upgrade && (pe.code.is_empty() || self.is_carried(uid, &pe)) {
            rows.push(vec![b(&self.bt("disc"), "disc")]);
        }
        rows.push(vec![b(&self.bt("back"), "home")]);
        let also = self.also(price).await;
        let list = p.old_toman.max(p.toman);
        let t = if upgrade {
            // the transparent invoice: the plan's price, the trade-in credit, what is paid, the fresh period
            page(
                "⬆️ فاکتور ارتقا",
                &[
                    &plan_facts(&p),
                    &format!(
                        "💰 قیمت پلن: <b>{}</b>\n🎁 اعتبار اشتراک فعلی: <b>{}</b>\n✅ قابل پرداخت: <b>{}</b>{}",
                        toman(list),
                        ltr(&format!("-{}", toman(list - p.toman))),
                        toman(price),
                        also
                    ),
                    "🔄 دوره و حجم از نو شروع می‌شود؛ لینک و کد همان می‌ماند.",
                    "👇 روش پرداخت را انتخاب کنید:",
                ],
            )
        } else {
            let mut facts = plan_facts(&p);
            if let Some(u) = self.db().user(pe.target).filter(|_| pe.kind == "renew") {
                facts = format!("{}\n{}", fact("اشتراک", &ltr(&esc(&u.username))), facts);
            }
            let was = if list > price {
                format!("<s>{}</s> ", toman(list))
            } else {
                String::new()
            };
            page(
                if pe.kind == "renew" {
                    "🧾 فاکتور تمدید"
                } else {
                    "🧾 فاکتور خرید"
                },
                &[
                    &facts,
                    &format!("💰 مبلغ: {}<b>{}</b>{}", was, toman(price), also),
                    &deal_line(&deal),
                    "👇 روش پرداخت را انتخاب کنید:",
                ],
            )
        };
        self.edit_ok(chat, mid, &t, Some(ik(rows))).await
    }

    /// The same price in TON and in Stars at today's rate, each on a line of its own (when they are offered)
    async fn also(&self, price: i64) -> String {
        let (ton, stars) = (self.method_ok("ton", price), self.method_ok("stars", price));
        let mut t = String::new();
        if !ton && !stars {
            return t;
        }
        let Some(r) = crate::pay::rates(&self.app).await else {
            return t;
        };
        if let Some(nano) = crate::pay::ton_nano(price, &r).filter(|_| ton) {
            let n = format!("{} TON", crate::pay::ton_text(nano));
            t.push_str(&format!("\n💎 معادل: <b>{}</b>", ltr(&n)));
        }
        if stars {
            let n = crate::pay::stars_for(price, &r, crate::pay::star_usd(self.db()));
            t.push_str(&format!(
                "\n⭐️ معادل: <b>{}</b>",
                ltr(&format!("{} Stars", n))
            ));
        }
        t
    }
}
