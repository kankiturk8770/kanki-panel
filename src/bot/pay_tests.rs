//! Tests of `pay`
use super::*;
use serde_json::json;

/// The real markets (needs the internet): `cargo test live_markets -- --ignored --nocapture`
#[tokio::test]
#[ignore]
async fn live_markets() {
    let (usd, ton) = read_markets(&reqwest::Client::new()).await;
    println!("dollar: {:?}\nTON: {:?}", usd, ton);
    assert!(agree(&usd).is_some() && agree(&ton).is_some());
}

/// Real payments of a busy wallet read the same way (needs the internet)
#[tokio::test]
#[ignore]
async fn live_toncenter() {
    let v: Value = reqwest::get("https://toncenter.com/api/v3/transactions?account=UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBI&limit=30&sort=desc")
            .await.unwrap().json().await.unwrap();
    let got = incoming(&v);
    println!(
        "{} of {}: {:?}",
        got.len(),
        v["transactions"].as_array().map(|a| a.len()).unwrap_or(0),
        got.iter().take(3).collect::<Vec<_>>()
    );
    assert!(got
        .iter()
        .all(|t| t.account
            == raw_address("UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBI").unwrap()));
}

#[test]
fn prices_round_up_for_the_owner() {
    let r = Rates {
        usd_toman: 271_500.0,
        ton_usd: 1.17,
        src: String::new(),
        at: 0,
    };
    // 80,000 toman / 317,655 = 0.25185 TON → 0.252
    assert_eq!(ton_nano(80_000, &r), Some(252_000_000));
    // never under 0.001 TON, never from a broken rate or price
    assert_eq!(ton_nano(1, &r), Some(1_000_000));
    assert_eq!(ton_nano(0, &r), None);
    assert_eq!(ton_nano(-5, &r), None);
    assert_eq!(
        ton_nano(
            80_000,
            &Rates {
                usd_toman: f64::NAN,
                ton_usd: 1.0,
                src: String::new(),
                at: 0
            }
        ),
        None
    );
    assert_eq!(
        ton_nano(
            i64::MAX,
            &Rates {
                usd_toman: 1e-300,
                ton_usd: 1e-300,
                src: String::new(),
                at: 0
            }
        ),
        None
    );
    assert_eq!(grouped(-1_200), "-1,200");
    assert_eq!(grouped(-120), "-120");
    assert_eq!(group(f64::NAN), "0");
    assert!(
        usd_ok(271_500.0) && !usd_ok(f64::INFINITY) && !usd_ok(5_000.0) && !usd_ok(60_000_000.0)
    );
    assert_eq!(ton_text(252_000_000), "0.252");
    assert_eq!(ton_text(2_000_000_000), "2");
    // a Star is 0.013 $ = 3,529.5 toman → 80,000 toman = 22.67 → 23 Stars
    assert_eq!(stars_for(80_000, &r, 0.013), 23);
    assert_eq!(group(317_655.4), "317,655");
}

#[test]
fn a_wrong_market_price_is_left_out() {
    // the main source (first) sets the price while the others agree with it
    let (v, s) = agree(&[
        ("Nobitex", 270_000.0),
        ("Wallex", 271_500.0),
        ("Exir", 272_000.0),
    ])
    .unwrap();
    assert_eq!((v, s), (270_000.0, vec!["Nobitex", "Wallex", "Exir"]));
    // a broken main source is skipped: the first backup that agrees is used
    let (v, s) = agree(&[
        ("Nobitex", 27_000.0),
        ("Wallex", 271_500.0),
        ("Exir", 272_000.0),
    ])
    .unwrap();
    assert_eq!((v, s), (271_500.0, vec!["Wallex", "Exir"]));
    // only backups answered: the first of them
    assert_eq!(agree(&[("Exir", 295_875.0)]).map(|x| x.0), Some(295_875.0));
    // a halted market's stale price (Binance TONUSDT at 1.60 while TON trades near 0.986) never sets it
    let (v, s) = agree(&[
        ("Stale", 1.60),
        ("CoinGecko", 0.9859),
        ("TonAPI", 0.9861),
        ("Exir", 0.9889),
    ])
    .unwrap();
    assert_eq!((v, s), (0.9859, vec!["CoinGecko", "TonAPI", "Exir"]));
    // two that do not agree at all: no price (the caller keeps the last one, then the admin's rate)
    assert!(agree(&[("A", 1.0), ("B", 1.6)]).is_none());
    assert!(agree(&[]).is_none());
}

#[test]
fn addresses_both_ways() {
    let raw = "0:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8";
    assert_eq!(
        raw_address("UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBI").as_deref(),
        Some(raw)
    );
    assert_eq!(
        raw_address("EQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqB2N").as_deref(),
        Some(raw)
    );
    assert_eq!(raw_address(&raw.to_lowercase()).as_deref(), Some(raw));
    // one letter changed: the checksum fails
    assert!(raw_address("UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBJ").is_none());
    assert!(raw_address("hello").is_none());
    // another workchain, or a testnet tag
    assert!(
        raw_address("5:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8").is_none()
    );
    assert_eq!(
        raw_address("-1:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8")
            .as_deref(),
        Some("-1:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8")
    );
    let mut b = vec![0x91u8, 0x00];
    b.extend(
        hex::decode("83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8").unwrap(),
    );
    let c = crc16(&b);
    b.extend(c.to_be_bytes());
    let testnet = crate::util::b64(&b).replace('+', "-").replace('/', "_");
    assert!(raw_address(&testnet).is_none(), "{}", testnet);
}

fn tx(hash: &str, value: &str, comment: &str, out: Value, extra: Value) -> Value {
    let mut t = json!({
        "account": "0:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8", "hash": hash, "now": 1_800_000_000,
        "description": {"aborted": false, "credit_ph": {"credit": value}},
        "in_msg": {"source": "0:ADDC", "destination": "0:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8", "value": value, "bounced": false,
            "message_content": {"decoded": {"type": "text_comment", "comment": comment}}},
        "out_msgs": out, "finality": "finalized"
    });
    if let (Some(o), Some(e)) = (t.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            o.insert(k.clone(), v.clone());
        }
    }
    t
}

#[test]
fn only_money_that_stayed_counts() {
    let v = json!({"transactions": [
        tx("A", "252000000", "KANKI-7-X1", json!([]), json!({})),
        // sent back in the same transaction (a bounce)
        tx("B", "252000000", "KANKI-8-X1", json!([{"destination": "0:ADDC"}]), json!({})),
        // an external message (the wallet's own outgoing transfer)
        tx("C", "5", "", json!([]), json!({"in_msg": {"source": null, "value": "0"}})),
        // still being processed
        tx("D", "252000000", "KANKI-9-X1", json!([]), json!({"finality": "pending"})),
        // emulated, not on the chain
        tx("E", "252000000", "KANKI-9-X1", json!([]), json!({"emulated": true})),
        // no finality at all: not taken as final
        tx("F", "252000000", "KANKI-9-X1", json!([]), json!({"finality": null})),
        // bounced (the description says so) or its compute phase failed
        tx("G", "252000000", "KANKI-9-X1", json!([]), json!({"description": {"aborted": false, "bounce": {"type": "ok"}, "credit_ph": {"credit": "252000000"}}})),
        // a message addressed to another wallet
        tx("I", "252000000", "KANKI-9-X1", json!([]), json!({"in_msg": {"source": "0:ADDC", "destination": "0:1111111111111111111111111111111111111111111111111111111111111111", "value": "252000000", "bounced": false}})),
        // no destination, or no credit phase: the answer does not say the money stayed
        tx("J", "252000000", "KANKI-9-X1", json!([]), json!({"in_msg": {"source": "0:ADDC", "value": "252000000", "bounced": false}})),
        tx("K", "252000000", "KANKI-9-X1", json!([]), json!({"description": {"aborted": false}})),
    ]});
    let got = incoming(&v);
    assert_eq!(got.len(), 1, "{:?}", got);
    // not a 32-byte hash: kept as it is (base64 is case-sensitive, never lowercased)
    assert_eq!(got[0].hash, "A");
    // 3.85: one spelling for a hash however it is written; the base64 form older rows kept is found too
    let b = crate::util::b64(&[0xABu8; 32]);
    let h = "ab".repeat(32);
    assert_eq!(tx_key(&b), h);
    assert_eq!(tx_key(&h.to_uppercase()), h);
    assert_eq!(tx_forms(&h), (h.clone(), b.clone()));
    let mixed = crate::util::b64(&(0u8..32).collect::<Vec<u8>>());
    assert_ne!(
        tx_key(&mixed),
        tx_key(&mixed.to_lowercase()),
        "two payments never share a key"
    );
    assert_eq!(got[0].nano, 252_000_000);
    assert_eq!(got[0].comment, "KANKI-7-X1");
    assert!(same_memo(" KANKI-7-X1 ", "KANKI-7-X1"));
    // 3.70: exactly the order's comment
    assert!(!same_memo("kanki-7-x1", "KANKI-7-X1"));
    assert!(!same_memo("KANKI-7-X 1", "KANKI-7-X1"));
    assert!(!same_memo("KANKI-7-X1X", "KANKI-7-X1"));
    assert!(!same_memo("", ""));
}

#[test]
fn hashes_in_links() {
    let h = "a".repeat(64);
    assert_eq!(
        hash_in(&format!("https://tonviewer.com/transaction/{}", h)).as_deref(),
        Some(h.as_str())
    );
    assert_eq!(
        hash_in(&format!("https://tonscan.org/tx/{}", h.to_uppercase())).as_deref(),
        Some(h.as_str())
    );
    // base64 (toncenter's own form) becomes hex
    assert_eq!(
        hash_in("DFx067sIC0AA1VKRRZ4eft/5LQW2QZcCMVfO9ZT46Fo=").map(|x| x.len()),
        Some(64)
    );
    assert_eq!(
        hash_in("https://tonscan.org/tx/DFx067sIC0AA1VKRRZ4eft_5LQW2QZcCMVfO9ZT46Fo")
            .map(|x| x.len()),
        Some(64)
    );
    assert!(hash_in("سلام پرداخت کردم").is_none());
}
