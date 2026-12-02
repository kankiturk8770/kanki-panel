//! The bank SMS webhook: only a correctly signed, fresh, never-seen request counts; one SMS settles at most one
//! order; amounts held at the same time never collide; a deposit nobody waits for is kept for the admins.
use super::*;
use axum::http::{Method, Request};
use serde_json::Value;
use tower::ServiceExt;

const SECRET: &str = "kanki-bank-hook-test-secret-0123456789abcdef";
const ACCOUNT: &str = "0312572790298";

fn app() -> Arc<App> {
    crate::test_app_env(&[("BANK_WEBHOOK_SECRET", SECRET)])
}

fn body(amount_irr: i64, hash: &str) -> String {
    format!(r#"{{"sender":"TejaratBank","account":"{}","amount_irr":{},"bank_date":"1405/05/11","bank_time":"20:25","sms_hash":"{}"}}"#, ACCOUNT, amount_irr, hash)
}

fn hash(n: u8) -> String {
    hex::encode([n; 32])
}

fn nonce() -> String {
    crate::util::rand_token(24)
}

/// Each call from its own address: the hook's rate limit is per address and shared by every test in the run
fn addr() -> String {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("10.85.{}.{}", (n / 250) % 250, n % 250 + 1)
}

async fn send(app: &Arc<App>, h: HeaderMap, body: &str) -> (StatusCode, Value) {
    let mut r = Request::builder().method(Method::POST).uri(HOOK_PATH).header("x-forwarded-for", addr());
    for (k, v) in h.iter() {
        r = r.header(k, v);
    }
    let res = crate::api::master_router(app.clone()).oneshot(r.body(axum::body::Body::from(body.to_string())).unwrap()).await.unwrap();
    let st = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 16).await.unwrap();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn signed(app: &Arc<App>, body: &str) -> (StatusCode, Value) {
    send(app, signed_headers(SECRET, now(), &nonce(), body), body).await
}

/// A card order of customer `tg` for `toman`, with its unique amount
fn hold(app: &App, tg: i64, toman: i64) -> Reserved {
    let o = CardOrder { tg, plan: 1, kind: "new", target: 0, toman, discount: "", src: "" };
    app.db.immediate(|c| reserve(c, &o, now(), |_| 0)).unwrap().unwrap()
}

fn status(app: &App, oid: i64) -> String {
    app.db.with(|c| c.query_row("SELECT status FROM orders WHERE id=?1", [oid], |r| r.get(0)).unwrap())
}

fn ledger(app: &App) -> Vec<(String, i64, String)> {
    app.db.with(|c| {
        let mut s = c.prepare("SELECT sms_hash, oid, status FROM bank_sms ORDER BY at, sms_hash").unwrap();
        let v = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect();
        v
    })
}

#[test]
fn the_signature_is_over_timestamp_nonce_and_the_raw_body() {
    // a fixed vector, the same the Android app's test checks (HMAC-SHA256, hex)
    let sig = sign(b"secret", "1700000000", "abc", b"{}").unwrap();
    assert_eq!(sig, "c298f98d541d2a5fa6efc81e6cfe35504abeb3847802a5791eeac7a19a12361b");
    let mut m = <HmacSha256 as Mac>::new_from_slice(b"secret").unwrap();
    m.update(b"1700000000.abc.{}");
    assert_eq!(sig, hex::encode(m.finalize().into_bytes()));
    assert!(verify(b"secret", "1700000000", "abc", b"{}", &sig));
    assert!(verify(b"secret", "1700000000", "abc", b"{}", &sig.to_uppercase()));
    assert!(!verify(b"secret", "1700000000", "abd", b"{}", &sig));
    assert!(!verify(b"secret", "1700000001", "abc", b"{}", &sig));
    assert!(!verify(b"secret", "1700000000", "abc", b"{ }", &sig));
    assert!(!verify(b"other", "1700000000", "abc", b"{}", &sig));
    assert!(!verify(b"secret", "1700000000", "abc", b"{}", &sig[..62]));
    assert!(!verify(b"secret", "1700000000", "abc", b"{}", "zz"));
}

#[tokio::test]
async fn a_signed_deposit_of_the_exact_amount_pays_its_order() {
    let app = app();
    let h = hold(&app, 501, 190_000);
    assert!((190_100..=190_990).contains(&h.payable_toman) && h.payable_toman % 10 == 0, "{:?}", h);
    assert_eq!(h.expires_at, now() + RESERVE_TTL);
    let other = hold(&app, 502, 250_000);
    let (st, v) = signed(&app, &body(h.payable_toman * 10, &hash(1))).await;
    assert_eq!((st, v["status"].as_str()), (StatusCode::OK, Some("matched")), "{}", v);
    assert_eq!(status(&app, h.oid), "paid");
    assert_eq!(status(&app, other.oid), "waiting");
    assert_eq!(ledger(&app), vec![(hash(1), h.oid, "matched".to_string())]);
    // a receipt already sent (pending) is matched the same way
    let p = hold(&app, 503, 190_000);
    app.db.exec("UPDATE orders SET status='pending' WHERE id=?1", &[&p.oid]).unwrap();
    let (_, v) = signed(&app, &body(p.payable_toman * 10, &hash(2))).await;
    assert_eq!(v["status"], "matched");
    assert_eq!(status(&app, p.oid), "paid");
}

#[tokio::test]
async fn a_bad_or_missing_signature_is_401_and_changes_nothing() {
    let app = app();
    let h = hold(&app, 511, 100_000);
    let b = body(h.payable_toman * 10, &hash(3));
    // signed with another secret
    let (st, v) = send(&app, signed_headers("another-secret-of-enough-length-0123456789", now(), &nonce(), &b), &b).await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("invalid_signature")));
    // the body changed after signing (another amount)
    let hdr = signed_headers(SECRET, now(), &nonce(), &b);
    let forged = body(h.payable_toman * 10 + 10, &hash(3));
    assert_eq!(send(&app, hdr, &forged).await.0, StatusCode::UNAUTHORIZED);
    // no headers at all; a short nonce; a timestamp that is not a number
    assert_eq!(send(&app, HeaderMap::new(), &b).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(send(&app, signed_headers(SECRET, now(), "short", &b), &b).await.0, StatusCode::UNAUTHORIZED);
    let mut bad_ts = signed_headers(SECRET, now(), &nonce(), &b);
    bad_ts.insert("x-timestamp", axum::http::HeaderValue::from_static("17e8"));
    assert_eq!(send(&app, bad_ts, &b).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(status(&app, h.oid), "waiting");
    assert!(ledger(&app).is_empty());
}

#[tokio::test]
async fn a_timestamp_outside_five_minutes_is_refused() {
    let app = app();
    let h = hold(&app, 521, 100_000);
    let b = body(h.payable_toman * 10, &hash(4));
    for ts in [now() - 301, now() + 301, 0] {
        let (st, v) = send(&app, signed_headers(SECRET, ts, &nonce(), &b), &b).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("stale_timestamp")), "{}", ts);
    }
    assert_eq!(status(&app, h.oid), "waiting");
    // just inside the window
    let (st, _) = send(&app, signed_headers(SECRET, now() - 290, &nonce(), &b), &b).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(status(&app, h.oid), "paid");
}

#[tokio::test]
async fn a_replayed_request_is_refused_and_a_retried_sms_never_pays_twice() {
    let app = app();
    let a = hold(&app, 531, 120_000);
    let b = body(a.payable_toman * 10, &hash(5));
    let hdr = signed_headers(SECRET, now(), &nonce(), &b);
    assert_eq!(send(&app, hdr.clone(), &b).await.1["status"], "matched");
    // the very same request again (same nonce): a replay
    let (st, v) = send(&app, hdr, &b).await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("replayed_nonce")));
    // the app's retry of the same SMS (new nonce): 200, nothing changes
    let (st, v) = signed(&app, &b).await;
    assert_eq!((st, v["status"].as_str()), (StatusCode::OK, Some("duplicate")));
    // even when another order now waits with exactly that amount (the first one is paid, its amount free again
    // after a day): the same SMS does not pay it
    app.db.exec("UPDATE orders SET created=created-90000 WHERE id=?1", &[&a.oid]).unwrap();
    let again = app.db.immediate(|c| {
        c.execute("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created,payable_amount_irr,expires_at) VALUES(532,1,'new',0,'card','120000','waiting','','',?1,?2,?3)",
            params![now(), a.payable_toman * 10, now() + 600]).map_err(|e| e.to_string())?;
        Ok(c.last_insert_rowid())
    }).unwrap();
    assert_eq!(signed(&app, &b).await.1["status"], "duplicate");
    assert_eq!(status(&app, again), "waiting");
    assert_eq!(ledger(&app).len(), 1);
}

#[tokio::test]
async fn the_same_sms_sent_at_once_many_times_pays_one_order_once() {
    let app = app();
    let a = hold(&app, 541, 80_000);
    let b = body(a.payable_toman * 10, &hash(6));
    let mut tasks = vec![];
    for _ in 0..8 {
        let (app, b) = (app.clone(), b.clone());
        tasks.push(tokio::spawn(async move { signed(&app, &b).await }));
    }
    let mut seen = vec![];
    for t in tasks {
        let (st, v) = t.await.unwrap();
        assert_eq!(st, StatusCode::OK);
        seen.push(v["status"].as_str().unwrap().to_string());
    }
    assert_eq!(seen.iter().filter(|s| *s == "matched").count(), 1, "{:?}", seen);
    assert_eq!(seen.iter().filter(|s| *s == "duplicate").count(), 7, "{:?}", seen);
    assert_eq!(status(&app, a.oid), "paid");
}

#[tokio::test]
async fn amounts_held_at_once_never_collide() {
    let app = app();
    let t = now();
    let mut seen = std::collections::HashSet::new();
    // 90 offsets per price (100 … 990 tomans): 90 customers get 90 different amounts, the 91st gets none
    for i in 0..90 {
        let o = CardOrder { tg: 10_000 + i, plan: 1, kind: "new", target: 0, toman: 190_000, discount: "", src: "" };
        let r = app.db.immediate(|c| reserve(c, &o, t, |n| (i as usize * 7) % n)).unwrap().unwrap();
        assert!(seen.insert(r.payable_toman), "{} twice", r.payable_toman);
    }
    let o = CardOrder { tg: 20_000, plan: 1, kind: "new", target: 0, toman: 190_000, discount: "", src: "" };
    assert_eq!(app.db.immediate(|c| reserve(c, &o, t, |_| 0)).unwrap(), Err(NoSlot::Full));
    // another price whose offsets overlap (190,500 + 100 = 190,600 is held): only the free ones are offered
    let free = app.db.with(|c| free_amounts(c, 190_500, t)).unwrap();
    assert!(free.iter().all(|a| *a > 190_990) && free.len() == 50, "{:?}", free);
    // held amounts free up when they expire
    assert_eq!(app.db.with(|c| free_amounts(c, 190_000, t + RESERVE_TTL + 1)).unwrap().len(), 90);
    // held from several threads at the same moment: still all different
    let app2 = crate::test_app_env(&[("BANK_WEBHOOK_SECRET", SECRET)]);
    let mut hs = vec![];
    for i in 0..30 {
        let a = app2.clone();
        hs.push(std::thread::spawn(move || hold(&a, 30_000 + i, 99_000).payable_toman));
    }
    let got: std::collections::HashSet<i64> = hs.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(got.len(), 30);
}

#[tokio::test]
async fn one_customer_holds_at_most_three_amounts() {
    let app = app();
    for _ in 0..3 {
        hold(&app, 551, 50_000);
    }
    let o = CardOrder { tg: 551, plan: 1, kind: "new", target: 0, toman: 50_000, discount: "", src: "" };
    assert_eq!(app.db.immediate(|c| reserve(c, &o, now(), |_| 0)).unwrap(), Err(NoSlot::TooMany));
    let o = CardOrder { tg: 552, ..o };
    assert!(app.db.immediate(|c| reserve(c, &o, now(), |_| 0)).unwrap().is_ok());
}

#[tokio::test]
async fn a_deposit_nobody_waits_for_is_kept_unmatched() {
    let app = app();
    let (st, v) = signed(&app, &body(1_234_560, &hash(7))).await;
    assert_eq!((st, v["status"].as_str()), (StatusCode::OK, Some("unmatched")));
    assert_eq!(ledger(&app), vec![(hash(7), 0, "unmatched".to_string())]);
    // an expired hold is not paid by a late deposit (the admins decide)
    let h = hold(&app, 561, 70_000);
    app.db.exec("UPDATE orders SET expires_at=?1 WHERE id=?2", &[&(now() - 1), &h.oid]).unwrap();
    assert_eq!(signed(&app, &body(h.payable_toman * 10, &hash(8))).await.1["status"], "unmatched");
    assert_eq!(status(&app, h.oid), "waiting");
    // a rejected order is never paid
    let r = hold(&app, 562, 70_000);
    app.db.exec("UPDATE orders SET status='rejected' WHERE id=?1", &[&r.oid]).unwrap();
    assert_eq!(signed(&app, &body(r.payable_toman * 10, &hash(9))).await.1["status"], "unmatched");
    assert_eq!(status(&app, r.oid), "rejected");
}

#[tokio::test]
async fn bad_bodies_wrong_account_and_a_missing_or_reused_secret_are_refused() {
    let app = app();
    let h = hold(&app, 571, 60_000);
    let good = body(h.payable_toman * 10, &hash(10));
    // another account
    let other = good.replace(ACCOUNT, "0312572790299");
    let (st, v) = signed(&app, &other).await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("wrong_account")));
    // malformed / extra field / negative amount / bad hash / huge sender
    for b in [
        "not json".to_string(),
        good.replace("}", r#","price":1}"#),
        body(-10, &hash(10)),
        body(0, &hash(10)),
        body(10, "xyz"),
        good.replace("TejaratBank", &"A".repeat(65)),
        good.replace("1405/05/11", "<script>"),
    ] {
        let (st, v) = signed(&app, &b).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_body")), "{}", b);
    }
    // a body past the size limit never reaches the handler
    let big = format!(r#"{{"sender":"{}"}}"#, "x".repeat(4096));
    assert_eq!(signed(&app, &big).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(status(&app, h.oid), "waiting");
    // no secret, a short secret, or the bot's token as the secret: the hook is off
    for env in [vec![], vec![("BANK_WEBHOOK_SECRET", "short")]] {
        let a = crate::test_app_env(&env);
        let (st, v) = signed(&a, &good).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::SERVICE_UNAVAILABLE, Some("not_configured")));
        assert!(!enabled(&a));
    }
    let reused = crate::test_app_env(&[("BANK_WEBHOOK_SECRET", SECRET)]);
    reused.db.set("bot_token", SECRET);
    assert!(!enabled(&reused));
    assert_eq!(signed(&reused, &good).await.0, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn the_hook_is_open_to_the_phone_but_rate_limited() {
    let app = app();
    // the admin's address list does not apply (the phone has no fixed address)
    app.db.set("ip_allow", "203.0.113.1");
    let (st, _) = signed(&app, &body(5_550_000, &hash(11))).await;
    assert_eq!(st, StatusCode::OK);
    // one address: 30 requests a minute, then 429 (even with a valid signature)
    let b = body(5_560_000, &hash(12));
    let mut codes = vec![];
    for _ in 0..31 {
        let r = Request::builder().method(Method::POST).uri(HOOK_PATH).header("x-forwarded-for", "10.99.99.99");
        let mut r = r;
        for (k, v) in signed_headers(SECRET, now(), &nonce(), &b).iter() {
            r = r.header(k, v);
        }
        codes.push(crate::api::master_router(app.clone()).oneshot(r.body(axum::body::Body::from(b.clone())).unwrap()).await.unwrap().status());
    }
    assert!(codes[..30].iter().all(|c| *c == StatusCode::OK), "{:?}", codes);
    assert_eq!(codes[30], StatusCode::TOO_MANY_REQUESTS);
}
