//! TON, Telegram Stars and what they brought in: delivered only for the order's own payment, each payment once
use super::*;

const MY_TON: &str = "UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBI";

/// A fake toncenter (v3): /transactions lists `txs`, or the one whose hash is asked for
async fn fake_toncenter(txs: Arc<Mutex<Vec<Value>>>) -> String {
    use axum::extract::Query;
    let list = move |Query(q): Query<HashMap<String, String>>| {
        let all = txs.lock().unwrap().clone();
        async move {
            let hex_of = |t: &Value| {
                let h = t["hash"].as_str().unwrap_or("");
                crate::util::b64decode(h).map(hex::encode)
            };
            let list: Vec<Value> = match q.get("hash") {
                Some(h) => all
                    .into_iter()
                    .filter(|t| hex_of(t).as_ref() == Some(h))
                    .collect(),
                None => all,
            };
            axum::Json(json!({"transactions": list}))
        }
    };
    let none = || async { axum::Json(json!({"transactions": []})) };
    serve(
        axum::Router::new()
            .route("/transactions", axum::routing::get(list))
            .route("/transactionsByMessage", axum::routing::get(none)),
    )
    .await
}

fn ton_tx(hash_byte: u8, nano: u64, comment: &str, at: i64) -> Value {
    let hash = crate::util::b64(&[hash_byte; 32]);
    let me = "0:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8";
    json!({"account": me, "hash": hash, "now": at,
        "description": {"aborted": false, "credit_ph": {"credit": nano.to_string()}},
        "in_msg": {"source": "0:ABCD", "destination": me, "value": nano.to_string(), "bounced": false,
            "message_content": {"decoded": {"type": "text_comment", "comment": comment}}},
        "out_msgs": [], "finality": "finalized"})
}

#[tokio::test]
async fn ton_is_delivered_only_for_its_own_payment_on_the_chain() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let txs = Arc::new(Mutex::new(vec![]));
    let pay = |t: Value| txs.lock().unwrap().push(t);
    db.set("toncenter_url", &fake_toncenter(txs.clone()).await);
    db.set("ton_on", "1");
    db.set("ton_address", MY_TON);
    prices(&bot);
    let p = plan(&bot, "vip", 50.0, 80_000);
    let c = 7301;
    meet(&bot, c, "Ali");
    tap(&bot, c, &format!("pl:{}:0", p)).await;
    assert!(
        has(&log, c, "pay:ton") && plain(&last(&log, c)).contains("💎 معادل: <b>0.252 TON</b>")
    );
    tap(&bot, c, "pay:ton").await;
    let o = last_order(&bot, c);
    assert_eq!(
        (o.method.as_str(), o.status.as_str(), o.amount),
        ("ton", "waiting", 80_000)
    );
    let memo = o.reference.split_whitespace().next().unwrap().to_string();
    assert!(memo.starts_with(&format!("KANKI-{}-", o.id)) && o.reference.ends_with(" 252000000"));
    let t = last(&log, c);
    assert!(
        t.contains("0.252 TON") && t.contains(&memo) && t.contains(MY_TON),
        "{}",
        t
    );
    let to = format!(
        "https://app.tonkeeper.com/transfer/{}?amount=252000000&text={}",
        MY_TON, memo
    );
    assert!(has(&log, c, &to));
    // nothing yet; a payment without its comment, or with the comment in another case, is not this order's
    let check = format!("tchk:{}", o.id);
    pay(ton_tx(1, 252_000_000, "", now()));
    pay(ton_tx(9, 252_000_000, &memo.to_lowercase(), now()));
    tap_id(&bot, c, &check, "q1").await;
    assert!(
        answers(&log, "q1")[0].contains("هنوز"),
        "{:?}",
        answers(&log, "q1")
    );
    assert!(db.users_of_tg(c).is_empty());
    // somebody else asks about it: nothing
    tap_id(&bot, 7399, &check, "q-other").await;
    assert_eq!(answers(&log, "q-other"), [""]);
    // its own comment and amount: delivered once
    pay(ton_tx(2, 252_000_000, &memo, now()));
    tap_id(&bot, c, &check, "q2").await;
    assert_eq!(
        (last_order(&bot, c).status.as_str(), db.users_of_tg(c).len()),
        ("done", 1)
    );
    tap_id(&bot, c, &check, "q3").await;
    assert!(answers(&log, "q3")[0].contains("قبلاً پرداخت"));
    // the same transaction (sent as a link) pays no second order
    tap(&bot, c, &format!("pl:{}:0", p)).await;
    tap(&bot, c, "pay:ton").await;
    let o2 = last_order(&bot, c);
    assert!(o2.id > o.id);
    let link = format!(
        "https://tonviewer.com/transaction/{}",
        hex::encode([2u8; 32])
    );
    say(&bot, c, &link).await;
    assert!(last(&log, c).contains("⚠️"), "{}", last(&log, c));
    assert_eq!(last_order(&bot, c).status, "waiting");
    // the ledger keeps a payment used for good, even when its order no longer names it
    db.exec("UPDATE orders SET ref='' WHERE id=?1", &[&o.id])
        .unwrap();
    assert!(bot.tx_used(&crate::util::b64(&[2u8; 32])));
    // a payment short of the amount: not delivered, the owner decides, and the shop waits for that
    let memo2 = o2.reference.split_whitespace().next().unwrap().to_string();
    pay(ton_tx(3, 200_000_000, &memo2, now()));
    bot.ton_check(o2.id, None).await.unwrap();
    assert_eq!(last_order(&bot, c).status, "pending");
    assert!(bot.in_review(c));
    assert!(
        has(&log, ADMIN, &format!("ap:{}", o2.id)) && last(&log, ADMIN).contains("کمتر از مبلغ")
    );
    // that payment is taken only when the owner approves it, and then no other order can take it
    let short = crate::util::b64(&[3u8; 32]);
    assert!(!bot.tx_used(&short));
    tap(&bot, ADMIN, &format!("ap:{}", o2.id)).await;
    assert_eq!(last_order(&bot, c).status, "done");
    assert!(bot.tx_used(&short));
    let third = order(&bot, c, p, "new", 0, "pending");
    let names_it = format!("KANKI-0-1 1 {}", short);
    db.exec(
        "UPDATE orders SET method='ton', ref=?1 WHERE id=?2",
        &[&names_it, &third],
    )
    .unwrap();
    assert_eq!(
        bot.decide(third, "approved"),
        Err("payment already used".to_string())
    );
    assert_eq!(
        bot.order(third).unwrap().status,
        "pending",
        "the refusal rolls the decision back"
    );
}

#[tokio::test]
async fn stars_are_delivered_only_when_telegram_says_paid() {
    let (bot, log) = bot().await;
    let db = bot.db();
    db.set("stars_on", "1");
    prices(&bot);
    let p = plan(&bot, "vip", 50.0, 80_000);
    let c = 7401;
    meet(&bot, c, "Ali");
    tap(&bot, c, &format!("pl:{}:0", p)).await;
    assert!(
        last(&log, c).contains("\n⭐️ معادل: <b>\u{2066}23 Stars\u{2069}</b>"),
        "{}",
        last(&log, c)
    );
    tap(&bot, c, "pay:stars").await;
    let o = last_order(&bot, c);
    assert_eq!((o.method.as_str(), o.status.as_str()), ("stars", "waiting"));
    let sent = |m: &str, key: &str, val: &str| -> Value {
        let l = log.lock().unwrap();
        let found = l
            .iter()
            .rev()
            .find(|(x, v)| x == m && (key.is_empty() || v[key] == val));
        found.map(|x| x.1.clone()).unwrap_or_default()
    };
    let inv = sent("sendInvoice", "", "");
    assert_eq!(
        (&inv["currency"], &inv["prices"][0]["amount"]),
        (&json!("XTR"), &json!(23))
    );
    let payload = inv["payload"].as_str().unwrap().to_string();
    // Telegram asks first: a changed amount, another customer or a made-up order are refused
    for (id, who, total, payload, ok) in [
        ("p1", c, 1, payload.clone(), false),
        ("p2", 9999, 23, payload.clone(), false),
        ("p3", c, 23, format!("kk:{}:guess", o.id), false),
        ("p4", c, 23, payload.clone(), true),
    ] {
        bot.on_pre_checkout(&json!({"id": id, "from": {"id": who}, "currency": "XTR", "total_amount": total, "invoice_payload": payload})).await;
        assert_eq!(
            sent("answerPreCheckoutQuery", "pre_checkout_query_id", id)["ok"],
            ok,
            "{}",
            id
        );
    }
    // tapping pay is not paying: nothing until Telegram's own successful_payment, then once
    assert!(db.users_of_tg(c).is_empty());
    let paid = |charge: &str| {
        json!({"from": {"id": c, "first_name": "Ali"}, "chat": {"id": c}, "successful_payment":
        {"currency": "XTR", "total_amount": 23, "invoice_payload": payload, "telegram_payment_charge_id": charge}})
    };
    bot.on_stars_paid(&paid("ch1")).await;
    bot.on_stars_paid(&paid("ch1")).await;
    assert_eq!(
        (last_order(&bot, c).status.as_str(), db.users_of_tg(c).len()),
        ("done", 1)
    );
    // a payment for an order that no longer waits goes back
    bot.on_stars_paid(&paid("ch2")).await;
    assert_eq!(
        sent("refundStarPayment", "telegram_payment_charge_id", "ch2")["user_id"],
        c
    );
    assert_eq!(db.users_of_tg(c).len(), 1);
}

/// An upgrade's invoice whose price ran out starts no payment, whichever way
#[tokio::test]
async fn a_stale_upgrade_invoice_starts_no_payment() {
    let (bot, log) = bot().await;
    let db = bot.db();
    db.set("ton_on", "1");
    db.set("ton_address", MY_TON);
    prices(&bot);
    let c = 7361;
    meet(&bot, c, "Ali");
    let u = account(&bot, c, "basic", "order #1");
    let t = now();
    let inv = db.with(|x| {
        x.execute("INSERT INTO plans(name,days,gb,toman,conns,active,category,service,old_toman,made,quote_exp,quote_ratio) VALUES('up',30,50,90000,1,2,?1,'vip',190000,?2,?3,0.5)",
            rusqlite::params![format!("upgrade:{}:1", u.id), t - 3 * 3600, t - 3600]).unwrap();
        x.last_insert_rowid()
    });
    let open = || {
        let pe = Pending {
            plan: inv,
            kind: "upgrade",
            target: u.id,
            ..Default::default()
        };
        bot.set_pending(c, pe)
    };
    for m in ["pay:card", "pay:ton"] {
        open();
        tap(&bot, c, m).await;
        let t = last(&log, c);
        assert!(t.contains("قیمت این ارتقا دیگر معتبر نیست"), "{}: {}", m, t);
    }
    assert_eq!(orders_of(&bot, c), 0);
    // the same invoice within its time: the card is shown
    db.exec(
        "UPDATE plans SET quote_exp=?1, quote_ratio=0 WHERE id=?2",
        &[&(t + 3600), &inv],
    )
    .unwrap();
    open();
    tap(&bot, c, "pay:card").await;
    assert!(last(&log, c).contains("شماره کارت"));
    // the owner's edit never reaches it: its price stays what the customer was told
    tap(&bot, ADMIN, &format!("p:f:{}:toman", inv)).await;
    say(&bot, ADMIN, "1").await;
    assert_eq!(bot.plan(inv).unwrap().toman, 90_000);
}

#[tokio::test]
async fn revenue_is_counted_a_way_of_paying() {
    let (bot, _log) = bot().await;
    let db = bot.db();
    let p = plan(&bot, "vip", 50.0, 80_000);
    for (m, amount, rf, status) in [
        ("card", "184000", "", "done"),
        ("card", "50000", "", "done"),
        ("ton", "120000", "KANKI-1-1234 3500000000 abc", "done"),
        ("stars", "90000", "nonce 450 charge", "done"),
        ("card", "999999", "", "pending"),
    ] {
        let o = order(&bot, 1, p, "new", 0, status);
        db.exec(
            "UPDATE orders SET method=?1, amount=?2, ref=?3 WHERE id=?4",
            &[&m, &amount, &rf, &o],
        )
        .unwrap();
    }
    let r = revenue(db);
    let want = Revenue {
        count: 4,
        card: 234_000,
        ton: 120_000,
        ton_nano: 3_500_000_000,
        stars: 90_000,
        star_count: 450,
    };
    assert_eq!((r.toman(), r), (444_000, want));
}
