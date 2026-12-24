//! «📚 مرکز آموزش و دانلود اپ‌ها»: everything a customer installs and learns, by device: the Kanki app, then V2Ray and Amnezia
//! on each device, then the subscription's update and what to do when it does not connect. A tutorial the owner pinned to
//! an app and a device stands on that device's page; one pinned to nothing has a list of its own.
use super::*;

/// The tutorials listed on one page at most (a keyboard longer than the screen is not read)
const MAX_VIDEOS: usize = 10;

/// The devices with a page: (its letter, the head of the page, the pinned tutorials' devices on it)
const DEVICES: &[(&str, &str, &[&str])] = &[
    ("a", "📱 آموزش و دانلود اندروید", &["a"]),
    ("i", "🍎 آموزش و دانلود آیفون", &["i"]),
    ("d", "💻 آموزش و دانلود ویندوز و مک", &["w", "m"]),
];

/// A tutorial's button: «🎬 title»
fn video_btn(g: &Value) -> Vec<(String, String)> {
    let t = format!("🎬 {}", g["title"].as_str().unwrap_or(""));
    vec![b(&t, &format!("gd:{}", g["id"].as_i64().unwrap_or(0)))]
}

impl Bot {
    /// The rows of the tutorials for which `want(app, device)` holds
    pub(super) fn videos_for(&self, want: impl Fn(&str, &str) -> bool) -> Kb {
        self.guides()
            .iter()
            .filter(|g| {
                pins(g)
                    .iter()
                    .filter_map(|p| p.split_once(':'))
                    .any(|(app, os)| want(app, os))
            })
            .take(MAX_VIDEOS)
            .map(video_btn)
            .collect()
    }

    /// `guide`: the center itself
    pub(super) async fn learn_page(&self, chat: i64, mid: i64) -> bool {
        let mut rows: Kb = vec![
            vec![b(
                &format!("⚡ اپلیکیشن اختصاصی {} (اندروید و ویندوز)", self.brand()),
                "app",
            )],
            // two a row: short enough that a phone never cuts them; what is behind each is said in the text
            vec![b("📱 آموزش اندروید", "ed:a"), b("🍎 آموزش آیفون", "ed:i")],
            vec![
                b("💻 آموزش ویندوز و مک", "ed:d"),
                b("🔄 آپدیت و رفع مشکل", "ed:u"),
            ],
        ];
        if self.guides().iter().any(|g| pins(g).is_empty()) {
            rows.push(vec![b("🎬 آموزش‌های ویدیویی", "ed:v")]);
        }
        rows.push(vec![b(&self.bt("home"), "home")]);
        let t = page(
            "📚 مرکز آموزش و دانلود اپ‌ها",
            &[
                &format!(
                    "⚡ <b>اپلیکیشن {}:</b> دانلود، آموزش اتصال و راهنمای کد ورود\n📱 <b>اندروید، آیفون، ویندوز و مک:</b> دانلود و آموزش {} و {}\n🔄 <b>آپدیت ساب‌لینک و رفع مشکل:</b> وقتی سروری وصل نمی‌شود",
                    self.brand(),
                    ltr("V2Ray"),
                    ltr("Amnezia")
                ),
                "👇 دستگاه یا سرویس خود را انتخاب کنید:",
            ],
        );
        self.edit_ok(chat, mid, &t, Some(ik(rows))).await
    }

    /// The tutorials as the mini app's guide lists them: each with its title and the apps and devices it is pinned to
    pub(crate) fn lessons(&self) -> Vec<Value> {
        self.guides()
            .iter()
            .map(|g| json!({ "id": g["id"], "title": g["title"], "for": pins(g) }))
            .collect()
    }

    /// What the mini app's guide asks for, sent to the chat: the Kanki app's page (`app`), one device's page (`ed:a|i|d`)
    /// or one tutorial (`gd:<id>`), and whether it got there; `None` when there is no such thing
    pub(crate) async fn send_lesson(&self, uid: i64, kind: &str, which: &str) -> Option<bool> {
        match kind {
            "app" => Some(self.send_app_menu(uid).await),
            "ed" => {
                DEVICES.iter().find(|x| x.0 == which)?;
                Some(self.learn_tap(uid, uid, 0, which).await)
            }
            "gd" => {
                let g = self.guide(which.parse().ok()?)?;
                Some(self.send_guide(uid, &g).await)
            }
            _ => None,
        }
    }

    /// `ed:<page>`: one page of the center
    pub(super) async fn learn_tap(&self, uid: i64, chat: i64, mid: i64, what: &str) -> bool {
        let (t, mut rows, up) = match what {
            "u" => {
                let (t, rows) = self.fix_page();
                (t, rows, "guide")
            }
            "k" => {
                let (t, rows) = self.login_code_page(uid);
                (t, rows, "app")
            }
            "v" => {
                let videos = self.guides();
                let general = videos.iter().filter(|g| pins(g).is_empty());
                let rows = general.take(MAX_VIDEOS).map(video_btn).collect();
                (self.tx("txt_guides"), rows, "guide")
            }
            d => {
                let Some((_, head, oses)) = DEVICES.iter().find(|x| x.0 == d) else {
                    return self.learn_page(chat, mid).await;
                };
                let (t, mut rows) = self.device_page(d, head);
                rows.extend(self.videos_for(|app, os| app != "k" && oses.contains(&os)));
                rows.extend(self.own_row(uid, if d == "d" { "w" } else { d }));
                (t, rows, "guide")
            }
        };
        rows.push(vec![b(&self.bt("back"), up)]);
        self.edit_ok(chat, mid, &t, Some(ik(rows))).await
    }

    /// V2Ray and Amnezia on one device: the app, its steps and its download
    fn device_page(&self, d: &str, head: &str) -> (String, Kb) {
        const FILE: &str = "فایل بکاپ سرویس خود را از «سرویس‌های من» بگیرید و ذخیره کنید";
        let (v2, amnezia, rows): (String, String, Kb) = if d == "d" {
            let get = |label: &str, name: &str, project: &str| {
                store(label, &self.latest(name, project)).remove(0)
            };
            let rows = vec![
                vec![
                    get("⬇️ ویندوز · Hiddify", "hiddify-win", HIDDIFY_PROJECT),
                    get("⬇️ مک · Hiddify", "hiddify-mac", HIDDIFY_PROJECT),
                ],
                vec![
                    get("⬇️ ویندوز · AmneziaVPN", "amnezia-win", AMNEZIA_PROJECT),
                    get("⬇️ مک · AmneziaVPN", "amnezia-mac", AMNEZIA_PROJECT),
                ],
                vec![get("⬇️ ویندوز · v2rayN", "v2rayn-win", V2RAYN_PROJECT)],
            ];
            (
                format!(
                    "🔸 <b>{} · {}</b>\n{}\n▫️ با {} هم روی ویندوز وصل می‌شوید: لینک را کپی کنید و در برنامه <code>Ctrl+V</code> را بزنید.",
                    ltr("V2Ray"), ltr(how_app_name("v", "w")), self.v2ray_steps("w").0, ltr("v2rayN")
                ),
                amnezia_steps("w", FILE),
                rows,
            )
        } else {
            let (steps, v2_get) = self.v2ray_steps(d);
            let rows = vec![[v2_get, self.amnezia_get(d)].concat()];
            let title = format!("🔸 <b>{} · {}</b>", ltr("V2Ray"), ltr(how_app_name("v", d)));
            (
                format!("{}\n{}", title, steps),
                amnezia_steps(d, FILE),
                rows,
            )
        };
        let amnezia = format!(
            "🔹 <b>{} · {}</b>\n{}",
            ltr("Amnezia"),
            ltr("AmneziaVPN"),
            amnezia
        );
        (page(head, &[&v2, &amnezia]), rows)
    }

    /// The way from a general page to the customer's own link and files (their newest working service)
    fn own_row(&self, uid: i64, os: &str) -> Option<Vec<(String, String)>> {
        let accs = self.db().users_of_tg(uid);
        let u = accs.iter().rev().find(|u| u.active())?;
        Some(vec![b(
            "🔑 لینک و فایل سرویس من",
            &format!("hw:{}:{}", u.id, os),
        )])
    }

    /// `ed:u`: a fresh list of servers in each app, then what to try when it does not connect
    fn fix_page(&self) -> (String, Kb) {
        let update = [
            format!(
                "🤖 <b>{}:</b> منوی ⋮ › <code>Update subscription</code>",
                ltr("v2rayNG")
            ),
            format!(
                "🍎 <b>{}:</b> <code>Configs</code> › دکمه‌ی به‌روزرسانی کنار نام اشتراک",
                ltr("V2Box")
            ),
            format!(
                "💻 <b>{}:</b> دکمه‌ی به‌روزرسانی کنار نام پروفایل",
                ltr("Hiddify")
            ),
            format!(
                "💻 <b>{}:</b> <code>Subscription group › Update subscription</code>",
                ltr("v2rayN")
            ),
            format!(
                "🔹 <b>{} و {}:</b> فایل تازه را از «سرویس‌های من» بگیرید و دوباره وارد برنامه کنید",
                ltr("Amnezia"),
                ltr("WireGuard")
            ),
            format!(
                "⚡ <b>{}:</b> فهرست سرورها خودکار به‌روز می‌شود",
                self.brand()
            ),
        ]
        .join("\n");
        let t = page(
            "🔄 آپدیت ساب‌لینک و رفع مشکل",
            &[
                "اگر سروری وصل نمی‌شود یا سرور تازه‌ای اضافه شده است، ابتدا فهرست سرورها را به‌روز کنید:",
                &update,
                "🛠 <b>هنوز وصل نمی‌شوید؟</b>\n▫️ سرور دیگری را امتحان کنید؛ سرورهای «از راه ایران» روی اینترنت همراه پایدارترند.\n▫️ برنامه‌ی فیلترشکن دیگری همزمان روشن نباشد.\n▫️ تاریخ و ساعت دستگاه را روی حالت خودکار بگذارید.\n▫️ حجم و زمان باقی‌مانده را در «سرویس‌های من» ببینید.",
            ],
        );
        let mut rows = self.videos_for(|app, _| app == "u");
        rows.push(vec![b(&self.bt("support"), "support")]);
        (t, rows)
    }

    /// `ed:k`: what the Kanki app's login code is, and the customer's own codes to copy
    fn login_code_page(&self, uid: i64) -> (String, Kb) {
        let mut rows: Kb = self
            .db()
            .users_of_tg(uid)
            .iter()
            .filter(|u| u.shows_code())
            .map(|u| {
                vec![b(
                    &format!("📋 کپی کد {}", u.username),
                    &format!("copy:{}", u.sub_code()),
                )]
            })
            .collect();
        if rows.is_empty() {
            rows.push(vec![b(&self.bt("buy"), "buy")]);
        }
        let t = page(
            "🔑 راهنمای کد ورود",
            &[
                &format!("کد ورود، همان کد فعال‌سازی سرویس {} شماست و بلافاصله پس از خرید در همین چت فرستاده می‌شود.", self.brand()),
                "1️⃣ اپلیکیشن را نصب و باز کنید\n2️⃣ کد را کپی و در اپلیکیشن وارد کنید\n3️⃣ دکمه‌ی اتصال را بزنید",
                "📌 هر زمان به کد نیاز داشتید، از همین‌جا یا «سرویس‌های من» آن را کپی کنید.",
            ],
        );
        (t, rows)
    }
}
