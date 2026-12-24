use super::*;

/// The head of the shop: what each service is for and on which devices, the Kanki app first (the order of `SERVICES`; the
/// Latin names isolated)
pub(super) const BUY_HEAD: &str = "🛒 <b>انتخاب نوع سرویس</b>\nمتناسب با دستگاه و نوع مصرف خود، بهترین گزینه را انتخاب کنید:\n\n⚡ <b>1. اپلیکیشن اختصاصی \u{2066}Kanki VPN\u{2069}</b> <i>(توصیه‌شده برای اندروید و ویندوز)</i>\nاتصال با یک کلیک بدون نیاز به کپی کانفیگ، دارای حالت گیمینگ (پینگ ثابت)، \u{2066}DNS\u{2069} اختصاصی و سیستم هوشمند عبور از اختلال.\n\n🔹 <b>2. اشتراک حرفه‌ای \u{2066}Amnezia\u{2069} و \u{2066}WireGuard\u{2069}</b> <i>(مناسب آیفون، اندروید و ویندوز)</i>\nبالاترین پایداری در زمان اختلالات شدید اینترنت، اتصال با یک فایل آماده؛ گزینه‌ای ایده‌آل برای گیمرها و کاربران آیفون.\n\n🔸 <b>3. اشتراک استاندارد \u{2066}V2Ray\u{2069}</b> <i>(به‌صرفه و همه‌کاره · همه‌ی دستگاه‌ها)</i>\nلینک اشتراک پرسرعت با قابلیت سوییچ خودکار روی چند لوکیشن؛ عالی برای وب‌گردی، یوتیوب، اینستاگرام و دانلود.\n\n👇 سرویس مورد نظرتان را انتخاب کنید:";

const NO_PLANS: &str = "⛔️ <b>الان پلنی برای فروش نیست</b>";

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

    /// The shop for a new purchase: open, the customer's name known, then the plans
    pub(super) async fn open_shop(&self, uid: i64, chat: i64, mid: i64) {
        if let Some(why) = self.shut(uid) {
            return self.edit(chat, mid, why, self.home_row()).await;
        }
        if self.needs_name(uid) {
            return self.ask_name(uid, chat, mid, Next::Buy).await;
        }
        self.set_pending(uid, Pending::default());
        self.plans_menu(chat, mid, 0, "").await
    }

    /// «تمدید» of account `id`, with the win-back code when its owner has one
    pub(super) async fn open_renewal(&self, uid: i64, chat: i64, mid: i64, id: i64, code: bool) {
        if self.account(uid, id).is_none() {
            return;
        }
        let mut pe = Pending::renew(id);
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
    /// trial, which a purchase makes a full account, any).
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
            return self
                .edit(chat, mid, &self.tx("txt_cats"), Some(ik(rows)))
                .await;
        }
        list.retain(|p| p.service == svc);
        list.sort_by(|x, y| {
            (x.days, x.gb, x.conns, x.toman)
                .partial_cmp(&(y.days, y.gb, y.conns, y.toman))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // the head says what the service is; the plans are only on their buttons, one a row
        let mut rows: Kb = list
            .iter()
            .map(|p| vec![b(&plan_button(p), &format!("pl:{}:{}", p.id, renew))])
            .collect();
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
        let offer = if renew == 0 { self.offer(chat).0 } else { 0 };
        let offer = if offer > 0 {
            format!("🎁 تخفیف خرید اول: <b>{}</b>", pct_fa(offer))
        } else {
            String::new()
        };
        let head = tier_head(&self.app, svc);
        let parts = [head.as_str(), &offer, "👇 پلن خود را انتخاب کنید:"];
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
        // the win-back code of this same renewal stays; anything else from before is dropped
        let pe = if renew > 0 && was.kind == "renew" && was.target == renew {
            Pending {
                plan: pid,
                at: now(),
                ..was
            }
        } else if renew > 0 {
            Pending {
                plan: pid,
                ..Pending::renew(renew)
            }
        } else {
            Pending {
                plan: pid,
                ..Default::default()
            }
        };
        let fits = self
            .plan_on_sale(pid)
            .is_some_and(|p| self.plan_fits(&p, &pe));
        if !fits {
            let t = "⚠️ <b>این پلن الان ارائه نمی‌شود</b>\n\n▫️ برای سطح بالاتر، «ارتقا» را بزنید.";
            return self.edit(chat, mid, t, self.home_row()).await;
        }
        self.set_pending(uid, pe);
        self.show_plan(chat, mid, uid).await;
    }

    /// From the mini app: buy plan `pid` (a new account, or more for the buyer's account `renew`); the bot shows the plan
    /// and the payment methods in the chat, exactly as after tapping the plan in the bot. False when the bot could not
    /// message the customer.
    pub(crate) async fn start_purchase(&self, uid: i64, pid: i64, renew: i64) -> bool {
        let mine = renew > 0 && self.db().user(renew).is_some_and(|u| u.tg_id == uid);
        let pe = if mine {
            Pending::renew(renew)
        } else {
            Pending::default()
        };
        self.set_pending(uid, Pending { plan: pid, ..pe });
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
        // no discount code on an upgrade (its price is an invoice)
        if pe.code.is_empty() && !upgrade {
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
            let got = match deal.key.as_str() {
                "" => String::new(),
                "offer" => format!("🎁 تخفیف خرید اول: <b>{}</b>", pct_fa(deal.pct)),
                _ => format!("🎟 کد تخفیف: <b>{}</b>", pct_fa(deal.pct)),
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
                    &got,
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
