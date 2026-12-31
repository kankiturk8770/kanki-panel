//! «🎁 تست رایگان»: its three kinds, once a person, the change of kind, the offer at the end and the owner's page
use super::*;
use crate::access::Tier;

const WAYS: [(Tier, &str); 3] = [
    (Tier::Vip, "try:vip"),
    (Tier::Basic, "try:basic"),
    (Tier::Pro, "try:pro"),
];

fn set_user(bot: &Bot, id: i64, what: &str, v: i64) {
    bot.db()
        .exec(
            &format!("UPDATE users SET {}=?1 WHERE id=?2", what),
            &[&v, &id],
        )
        .unwrap();
}

/// Each kind is an account of its own tier in the size of the settings, for one device, and its message has the way in of
/// that kind only: the code, the V2Ray link, or the files
#[tokio::test]
async fn each_kind_gives_what_it_says() {
    let (bot, log) = bot().await;
    server(&bot);
    for (i, (tier, data)) in WAYS.into_iter().enumerate() {
        let c = 7100 + i as i64;
        meet(&bot, c, ["Sara", "Reza", "Mina"][i]);
        tap(&bot, c, "trial").await;
        let t = plain(&last(&log, c));
        assert!(t.contains("2 گیگ") && t.contains("3 روز"), "{}", t);
        let shown: Vec<String> = buttons(&log, c).into_iter().map(|b| b.1).collect();
        assert_eq!(shown[..3], WAYS.map(|w| w.1.to_string()), "the app first");
        assert!(
            accounts(&bot, c).is_empty(),
            "nothing is made before a kind is chosen"
        );
        tap(&bot, c, data).await;
        let u = bot.db().users_of_tg(c).remove(0);
        assert_eq!(
            (u.tier(), u.strict, u.notes.as_str()),
            (tier, true, "trial")
        );
        assert_eq!((u.limit_gb, u.max_conn), (2.0, 1));
        assert_eq!((u.expires_at - now() + 1800) / 3600, 72);
        let t = last(&log, c);
        let code = u.sub_code();
        assert_eq!(
            [
                t.contains(&code),
                t.contains("🔗 <b>لینک اشتراک</b>"),
                has(&log, c, &format!("amz:{}", u.id))
            ],
            [tier == Tier::Vip, tier == Tier::Basic, tier == Tier::Pro],
            "{}: {}",
            data,
            t
        );
    }
}

/// While it runs the kind may be changed: the same account and code, with the volume used and the end it had
#[tokio::test]
async fn a_running_trial_changes_its_kind_and_nothing_else() {
    let (bot, log) = bot().await;
    server(&bot);
    let c = 7120;
    meet(&bot, c, "Nima");
    tap(&bot, c, "try:vip").await;
    let u = bot.db().users_of_tg(c).remove(0);
    set_user(&bot, u.id, "used_bytes", 700 << 20);
    set_user(&bot, u.id, "expires_at", now() + 7000);
    let was = bot.db().user(u.id).unwrap();
    tap(&bot, c, "trial").await;
    assert!(last(&log, c).contains("تست شما فعال است") && has(&log, c, "try:basic"));
    tap(&bot, c, "try:basic").await;
    let is = bot.db().user(u.id).unwrap();
    assert_eq!((is.tier(), is.strict), (Tier::Basic, true));
    assert_eq!(
        (
            is.used_bytes,
            is.expires_at,
            is.limit_gb,
            &is.code,
            &is.username
        ),
        (
            was.used_bytes,
            was.expires_at,
            was.limit_gb,
            &was.code,
            &was.username
        )
    );
    assert!(last(&log, c).contains("/sub/h/"));
    // the same kind again: its message, no other account
    tap(&bot, c, "try:basic").await;
    assert_eq!(accounts(&bot, c).len(), 1);
    // over: no kind brings it back
    set_user(&bot, u.id, "expires_at", now() - 5);
    for (_, data) in WAYS {
        tap(&bot, c, data).await;
        assert!(
            last(&log, c).contains("قبلاً تست خود را گرفته‌اید"),
            "{}",
            data
        );
    }
    let is = bot.db().user(u.id).unwrap();
    assert!(is.tier() == Tier::Basic && !is.active());
}

/// What the mini app asks for: the name checked as in the chat, and the choice in the chat
#[tokio::test]
async fn the_mini_app_gives_a_name_and_the_choice() {
    let (bot, log) = bot().await;
    let c = 7101;
    assert!(!bot.trial_open(c), "no server yet: nothing to try");
    server(&bot);
    assert!(bot.needs_name(c));
    for bad in ["1bad", "a", "sa ra", "سارا"] {
        assert!(bot.set_name(c, bad).is_err(), "{}", bad);
    }
    assert_eq!(bot.set_name(c, " Mahtab87 ").as_deref(), Ok("Mahtab87"));
    assert!(!bot.needs_name(c) && bot.trial_open(c));
    assert!(bot.trial_home(c, c, 0).await && has(&log, c, "try:vip"));
    assert!(bot.trial_new(c, c, 0, Tier::Vip).await);
    let a = accounts(&bot, c);
    assert_eq!((a.len(), a[0].1.to_lowercase().as_str()), (1, "mahtab87"));
    assert!(!bot.trial_open(c) && !bot.trial_new(c, c, 0, Tier::Pro).await);
    // switched off, all of it or one kind: an old button gives nothing
    bot.db().set("trial_pro", "0");
    meet(&bot, 7102, "Omid");
    tap(&bot, 7102, "try:pro").await;
    assert!(accounts(&bot, 7102).is_empty() && !has(&log, 7102, "try:pro"));
    bot.db().set("trial_on", "0");
    assert!(!bot.trial_open(7102));
    tap(&bot, 7102, "try:vip").await;
    assert!(accounts(&bot, 7102).is_empty() && last(&log, 7102).contains("الان فعال نیست"));
}

/// Asked many times at once, of every kind, it gives one account
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_trial_asked_at_once_many_times_is_given_once() {
    let (bot, _log) = bot().await;
    server(&bot);
    let c = 7831;
    meet(&bot, c, "Kia");
    let mut tasks = vec![];
    for i in 0..12 {
        let b = bot.clone();
        tasks.push(tokio::spawn(async move {
            b.trial_new(c, c, 0, WAYS[i % 3].0).await
        }));
    }
    let mut given = 0;
    for t in tasks {
        given += i32::from(t.await.unwrap());
    }
    assert_eq!((given, accounts(&bot, c).len()), (1, 1));
}

/// A customer the bot cannot write to did not have a trial: no account stays and it is still theirs
#[tokio::test]
async fn an_undelivered_trial_is_not_used_up() {
    let (bot, _log) = bot().await;
    server(&bot);
    let away = bot_at(bot.app.clone(), "http://127.0.0.1:1", "TEST");
    let c = 7840;
    meet(&bot, c, "Hana");
    assert!(!away.trial_new(c, c, 0, Tier::Vip).await);
    assert!(accounts(&bot, c).is_empty() && bot.trial_open(c));
}

/// The app's button and the channel's (`/start trial`): the choice comes right after the join and the name
#[tokio::test]
async fn the_link_leads_to_the_choice() {
    let (bot, log) = bot().await;
    server(&bot);
    meet(&bot, 7850, "Yasi");
    say(&bot, 7850, "/start trial").await;
    assert!(has(&log, 7850, "try:vip"), "{}", last(&log, 7850));
    tap(&bot, 7850, "try:basic").await;
    assert_eq!(accounts(&bot, 7850).len(), 1);
    // over: the same link says so
    let id = accounts(&bot, 7850)[0].0;
    set_user(&bot, id, "expires_at", now() - 5);
    say(&bot, 7850, "/start trial").await;
    assert!(last(&log, 7850).contains("قبلاً تست خود را گرفته‌اید"));
}

/// The offer comes when most of the volume or of the time is gone, once, and its code works only for that customer
#[tokio::test]
async fn the_offer_of_a_trial() {
    let (bot, log) = bot().await;
    let db = bot.db();
    server(&bot);
    for (c, name) in [(7951, "Sara"), (7953, "Tara")] {
        meet(&bot, c, name);
        tap(&bot, c, "try:basic").await;
    }
    let [u, v] = [7951, 7953].map(|c| db.users_of_tg(c).remove(0));
    // not yet: a day in, half the volume left
    set_user(&bot, u.id, "used_bytes", 1 << 30);
    for id in [u.id, v.id] {
        set_user(&bot, id, "created_at", now() - 86_400);
        set_user(&bot, id, "expires_at", now() + 48 * 3600);
    }
    bot.trial_hook().await;
    assert!([7951, 7953]
        .iter()
        .all(|c| !last(&log, *c).contains("TEST15")));
    // one by its volume, the other by its time
    set_user(&bot, u.id, "used_bytes", (2 << 30) / 100 * 81);
    set_user(&bot, v.id, "expires_at", now() + 11 * 3600);
    set_user(&bot, v.id, "created_at", now() - 61 * 3600);
    bot.trial_hook().await;
    for c in [7951, 7953] {
        let t = last(&log, c);
        for x in [
            "رو به پایان است",
            "<code>TEST15</code>",
            "2 روز",
            "هر دوستتان",
        ] {
            assert!(t.contains(x), "{}: {}", x, t);
        }
        assert!(has(&log, c, "buy") && has(&log, c, "ref"));
    }
    let n = log.lock().unwrap().len();
    bot.trial_hook().await;
    assert_eq!(log.lock().unwrap().len(), n, "once");
    let c = 7951;
    assert_eq!(bot.offer(c).0, 15);
    // the code is theirs alone, and the discount counts by itself on a new purchase
    let codes =
        [(c, "TEST15"), (7952, "TEST15"), (c, "BACK20")].map(|(w, x)| bot.personal_code(w, x));
    assert_eq!(codes, [Some(15), None, None]);
    let p = bot.plan(plan(&bot, "vip", 10.0, 100_000)).unwrap();
    assert_eq!(bot.price(c, &p, &Pending::default()).0, 85_000);
    // two days after its end it goes, without a second offer
    set_user(
        &bot,
        u.id,
        "expires_at",
        now() - crate::db::TRIAL_KEEP_SECS - 5,
    );
    let n = count(&log, "sendMessage", c);
    bot.clean_trials().await;
    assert_eq!(
        (accounts(&bot, c).len(), count(&log, "sendMessage", c)),
        (0, n)
    );
}

/// The update gives everybody one more trial, once: not again at the next start
#[tokio::test]
async fn everybody_starts_again_once() {
    let (bot, _log) = bot().await;
    let db = bot.db();
    server(&bot);
    let used = |c: i64| {
        db.exec("UPDATE bot_users SET trial_used=1 WHERE tg_id=?1", &[&c])
            .unwrap()
    };
    meet(&bot, 7960, "Ava");
    used(7960);
    db.exec("DELETE FROM settings WHERE k='mig_467_trials'", &[])
        .unwrap();
    db.set("trial_mb", "500");
    db.set("trial_hours", "2");
    db.set("trial_offer_hours", "12");
    db.with(migrate_trials).unwrap();
    assert!(bot.trial_open(7960));
    assert_eq!(bot.trial_size(), (2048, 72));
    assert_eq!(bot.num_set("trial_offer_hours", 1, 720), 48);
    // what the owner sets from now on, and who had one, stays at every later start
    used(7960);
    db.set("trial_mb", "1024");
    db.with(migrate_trials).unwrap();
    assert!(!bot.trial_open(7960) && bot.trial_size().0 == 1024);
}

/// The owner's page: the switches, the size, and a new start for everybody that a customer cannot ask for
#[tokio::test]
async fn the_owner_runs_the_trial_from_the_bot() {
    let (bot, log) = bot().await;
    let db = bot.db();
    server(&bot);
    db.set("bot_username", "kanki_test_bot");
    let c = 7970;
    meet(&bot, c, "Bita");
    tap(&bot, c, "try:vip").await;
    let u = accounts(&bot, c)[0].0;
    set_user(&bot, u, "expires_at", now() - 5);
    tap(&bot, c, "tq:mb:5120").await;
    tap(&bot, c, "tq:go").await;
    assert!(bot.trial_size().0 == 2048 && !bot.trial_open(c));
    tap(&bot, ADMIN, "a:trial").await;
    assert!(has(
        &log,
        ADMIN,
        "copy:https://t.me/kanki_test_bot?start=trial"
    ));
    for d in ["tq:mb:5120", "tq:hours:168", "tq:mb:99999", "tg:trial_pro"] {
        tap(&bot, ADMIN, d).await;
    }
    assert_eq!(bot.trial_size(), (5120, 168));
    assert_eq!(bot.trial_ways(), [Tier::Vip, Tier::Basic]);
    tap(&bot, ADMIN, "tq:new").await;
    assert!(!bot.trial_open(c), "it is asked first");
    tap(&bot, ADMIN, "tq:go").await;
    assert!(bot.trial_open(c) && accounts(&bot, c).is_empty());
}

/// A trial that is paid for becomes the plan's tier, with the same code: nothing has to be typed again
#[tokio::test]
async fn a_bought_trial_keeps_its_code_and_takes_the_plans_tier() {
    let (bot, _log) = bot().await;
    server(&bot);
    let c = 7980;
    meet(&bot, c, "Dana");
    tap(&bot, c, "try:basic").await;
    let was = bot.db().users_of_tg(c).remove(0);
    let p = plan(&bot, "vip", 30.0, 100_000);
    let o = order(&bot, c, p, "new", 0, "approved");
    bot.fulfill(o).await;
    let is = bot.db().users_of_tg(c);
    assert_eq!(is.len(), 1);
    assert_eq!((is[0].id, &is[0].code), (was.id, &was.code));
    assert_eq!((is[0].tier(), is[0].strict), (Tier::Vip, true));
    assert!(is[0].notes != "trial" && is[0].limit_gb >= 30.0);
}
