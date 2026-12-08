//! Paying in TON and in Telegram Stars: today's prices (the dollar and TON in toman, from Iranian and world
//! markets) and checking a TON payment on the chain, read only: the bot never holds a key of the wallet,
//! it only reads the public list of payments that came into the owner's address.

use serde_json::Value;
use std::time::Duration;

/// A plan priced in toman, in TON and in Stars at today's rates
#[derive(Clone)]
pub struct Rates {
    /// toman for one dollar (USDT on Iranian exchanges)
    pub usd_toman: f64,
    /// dollars for one TON
    pub ton_usd: f64,
    /// where the prices came from, for the buyer ("Exir, Nobitex · 12:30")
    pub src: String,
    /// when they were read
    pub at: i64,
}

impl Rates {
    pub fn ton_toman(&self) -> f64 {
        self.ton_usd * self.usd_toman
    }
}

/// What Telegram pays the bot owner for one Star, in dollars (setting `star_usd`, by default Telegram's own
/// rate for developers: 1000 Stars = 13 dollars)
pub fn star_usd(db: &crate::db::Db) -> f64 {
    db.get("star_usd")
        .replace(',', ".")
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|x| *x > 0.0005 && *x < 1.0)
        .unwrap_or(0.013)
}

/// The amount in nanoTON for a toman price: rounded up to 0.001 TON, so the owner never gets less than the price
/// (at least 0.001 TON). None when the price or the rates give no sane amount (zero, negative, not a number, too big).
pub fn ton_nano(toman: i64, r: &Rates) -> Option<u64> {
    let rate = r.ton_toman();
    if toman <= 0 || !rate.is_finite() || rate <= 0.0 {
        return None;
    }
    let milli = (toman as f64 / rate * 1000.0).ceil();
    // the whole TON supply is far below u64 nanoTON: anything near it is a broken rate
    if !milli.is_finite() || !(0.0..=1e12).contains(&milli) {
        return None;
    }
    let nano = (milli as u128).checked_mul(1_000_000)?.max(MIN_NANO);
    u64::try_from(nano).ok()
}

/// The smallest TON amount an order asks for: 0.001 TON
const MIN_NANO: u128 = 1_000_000;

/// The number of Stars for a toman price (rounded up, at least 1)
pub fn stars_for(toman: i64, r: &Rates, star_usd: f64) -> i64 {
    let star_toman = star_usd * r.usd_toman;
    ((toman as f64 / star_toman).ceil() as i64).max(1)
}

/// "0.252" from nanoTON
pub fn ton_text(nano: u64) -> String {
    let s = format!("{:.3}", nano as f64 / 1e9);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() {
        "0".into()
    } else {
        s.to_string()
    }
}

/// "317,655"
pub fn group(n: f64) -> String {
    grouped(if n.is_finite() { n.round() as i64 } else { 0 })
}

/// "317,655", "-1,200": digits in threes (the sign before them)
pub fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut o = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if n < 0 {
        o.push('-');
    }
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            o.push(',');
        }
        o.push(c);
    }
    o
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    v.retain(|x| x.is_finite() && *x > 0.0);
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    })
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| {
        v.as_str()
            .and_then(|s| s.replace(',', "").trim().parse().ok())
    })
}

async fn get_json(http: &reqwest::Client, url: &str) -> Option<Value> {
    let r = http
        .get(url)
        .timeout(Duration::from_secs(7))
        .header("User-Agent", "Mozilla/5.0 (kanki-panel)")
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json::<Value>().await.ok()
}

/// One price from each market that answers: (dollar in toman by source, TON in dollars by source)
async fn read_markets(
    http: &reqwest::Client,
) -> (Vec<(&'static str, f64)>, Vec<(&'static str, f64)>) {
    let (ex_usd, ex_ton, nb, wx, tonapi, cg) = tokio::join!(
        get_json(http, "https://api.exir.io/v2/ticker?symbol=usdt-irt"),
        get_json(http, "https://api.exir.io/v2/ticker?symbol=ton-usdt"),
        get_json(
            http,
            "https://api.nobitex.ir/market/stats?srcCurrency=usdt&dstCurrency=rls"
        ),
        get_json(http, "https://api.wallex.ir/v1/markets"),
        get_json(http, "https://tonapi.io/v2/rates?tokens=ton&currencies=usd"),
        get_json(
            http,
            "https://api.coingecko.com/api/v3/simple/price?ids=the-open-network&vs_currencies=usd"
        ),
    );
    // 3.82.2: each list in priority order, the main source first and its backups after it (`agree` takes the first one
    // that agrees with the others). The dollar in toman: only Iranian markets, USDT as it really trades (a world "IRR"
    // rate is the official one, far from the real price): Nobitex, then Wallex, then Exir. TON in dollars: CoinGecko,
    // then TonAPI, Exir and Wallex (Binance's TONUSDT is halted — status BREAK, a stale last price — and OKX, Gate,
    // KuCoin, Bitget and MEXC list no TON pair, December 2026; none of them is asked).
    let mut usd = vec![];
    let mut ton = vec![];
    if let Some(x) = nb
        .as_ref()
        .and_then(|v| num(&v["stats"]["usdt-rls"]["latest"]))
    {
        usd.push(("Nobitex", x / 10.0));
    }
    if let Some(x) = wx
        .as_ref()
        .and_then(|v| num(&v["result"]["symbols"]["USDTTMN"]["stats"]["lastPrice"]))
    {
        usd.push(("Wallex", x));
    }
    if let Some(x) = ex_usd.as_ref().and_then(|v| num(&v["last"])) {
        usd.push(("Exir", x));
    }
    if let Some(x) = cg.as_ref().and_then(|v| num(&v["the-open-network"]["usd"])) {
        ton.push(("CoinGecko", x));
    }
    if let Some(x) = tonapi
        .as_ref()
        .and_then(|v| num(&v["rates"]["TON"]["prices"]["USD"]))
    {
        ton.push(("TonAPI", x));
    }
    if let Some(x) = ex_ton.as_ref().and_then(|v| num(&v["last"])) {
        ton.push(("Exir", x));
    }
    if let Some(x) = wx
        .as_ref()
        .and_then(|v| num(&v["result"]["symbols"]["TONUSDT"]["stats"]["lastPrice"]))
    {
        ton.push(("Wallex", x));
    }
    // a price far outside what a market can be is a broken answer, not a price
    usd.retain(|x| x.1 > 10_000.0 && x.1 < 50_000_000.0);
    ton.retain(|x| x.1 > 0.01 && x.1 < 10_000.0);
    (usd, ton)
}

/// 3.82.2: the price of the first source in `list` (priority order: the main source, then its backups) that is within
/// 15% of the middle of all the prices that answered, so one market with a broken or stale price never sets it; the
/// sources that agree are named, the one used first. None when nothing answered or nothing agrees.
fn agree(list: &[(&'static str, f64)]) -> Option<(f64, Vec<&'static str>)> {
    let m = median(list.iter().map(|x| x.1).collect())?;
    let good: Vec<&(&str, f64)> = list
        .iter()
        .filter(|x| x.1.is_finite() && (x.1 / m - 1.0).abs() <= 0.15)
        .collect();
    let first = good.first()?;
    Some((first.1, good.iter().map(|x| x.0).collect()))
}

/// The admin's own toman per dollar (Sales), when it is a sane one
pub fn manual_usd(db: &crate::db::Db) -> Option<f64> {
    db.get("usd_rate")
        .replace([',', '٬'], "")
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|x| usd_ok(*x))
}

/// A dollar in toman a market (or the admin) can really have
pub fn usd_ok(x: f64) -> bool {
    x.is_finite() && (10_000.0..50_000_000.0).contains(&x)
}

/// Markets are read by one caller at a time; after a round where none answered, not again for `MARKET_BACKOFF`
static MARKETS: tokio::sync::Mutex<i64> = tokio::sync::Mutex::const_new(0);
const MARKET_BACKOFF: i64 = 60;

/// Today's prices: read again after 5 minutes; when no market answers, the last prices for up to 2 hours,
/// and for the dollar the admin's own rate (Sales › Toman per dollar). None = no price to sell with.
pub async fn rates(app: &crate::App) -> Option<Rates> {
    let db = &app.db;
    let cached = || -> Option<Rates> {
        let usd: f64 = db.get("rate_usd_toman").parse().ok()?;
        let ton: f64 = db.get("rate_ton_usd").parse().ok()?;
        let at: i64 = db.get("rate_at").parse().ok()?;
        (usd_ok(usd) && ton.is_finite() && ton > 0.0).then(|| Rates {
            usd_toman: usd,
            ton_usd: ton,
            src: db.get("rate_src"),
            at,
        })
    };
    // the stored prices, kept in memory for `MEMO_TTL` (a write of new prices drops them at once)
    let fresh = || {
        db.memo("pay_rates", crate::db::MEMO_TTL, cached)
            .filter(|c| crate::util::now() - c.at < 300)
    };
    if let Some(c) = fresh() {
        return Some(c);
    }
    let mut failed_at = MARKETS.lock().await;
    // another caller may have read them while this one waited
    if let Some(c) = fresh() {
        return Some(c);
    }
    let now = crate::util::now();
    let (usd, ton) = if now - *failed_at < MARKET_BACKOFF {
        (vec![], vec![])
    } else {
        read_markets(&app.http).await
    };
    if usd.is_empty() && ton.is_empty() && now - *failed_at >= MARKET_BACKOFF {
        *failed_at = now;
    }
    let manual = manual_usd(db).unwrap_or(0.0);
    let old = cached().filter(|c| now - c.at < 7200);
    let (u, mut src) = match agree(&usd) {
        Some((v, s)) => (v, s),
        None => match &old {
            Some(c) => {
                return Some(Rates {
                    usd_toman: c.usd_toman,
                    ton_usd: agree(&ton).map(|x| x.0).unwrap_or(c.ton_usd),
                    src: c.src.clone(),
                    at: c.at,
                })
            }
            None if manual > 0.0 => (manual, vec!["نرخ دستی"]),
            None => return None,
        },
    };
    let t = match agree(&ton) {
        Some((v, s)) => {
            for x in s {
                if !src.contains(&x) {
                    src.push(x);
                }
            }
            v
        }
        None => old.as_ref().map(|c| c.ton_usd)?,
    };
    if !usd_ok(u) || !t.is_finite() || t <= 0.0 {
        return None;
    }
    let r = Rates {
        usd_toman: u,
        ton_usd: t,
        src: src.join("، "),
        at: now,
    };
    db.set("rate_usd_toman", &r.usd_toman.to_string());
    db.set("rate_ton_usd", &r.ton_usd.to_string());
    db.set("rate_at", &now.to_string());
    db.set("rate_src", &r.src);
    Some(r)
}

// ============================================================ TON on the chain

/// One payment that came into the wallet
#[derive(Debug, Clone, PartialEq)]
pub struct TonIn {
    /// the transaction hash (base64, as toncenter gives it)
    pub hash: String,
    /// what really reached the wallet, in nanoTON
    pub nano: u128,
    /// its text comment ("" = none)
    pub comment: String,
    /// when it was made (unix seconds)
    pub at: i64,
    /// the account it reached (raw "0:HEX")
    pub account: String,
}

/// The raw form "0:HEX" (upper case) of a TON address written either way (UQ…/EQ… or 0:…); None = not an address
pub fn raw_address(a: &str) -> Option<String> {
    let a = a.trim();
    if let Some((wc, h)) = a.split_once(':') {
        let wc: i32 = wc.parse().ok()?;
        if (wc == 0 || wc == -1) && h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(format!("{}:{}", wc, h.to_uppercase()));
        }
        return None;
    }
    if a.len() != 48 {
        return None;
    }
    let t = a.replace('-', "+").replace('_', "/");
    let b = crate::tunnel::link::b64decode(&t)?;
    if b.len() != 36 || crc16(&b[..34]) != u16::from_be_bytes([b[34], b[35]]) {
        return None;
    }
    // the tag: bounceable (0x11) or not (0x51) on the main network (a testnet address is not a wallet to be paid into),
    // and the basic or the master chain
    let wc = b[1] as i8;
    if !(b[0] == 0x11 || b[0] == 0x51) || !(wc == 0 || wc == -1) {
        return None;
    }
    Some(format!("{}:{}", wc, hex::encode_upper(&b[2..34])))
}

/// CRC-16/XMODEM, the checksum of a user-friendly TON address
fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &x in data {
        crc ^= (x as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// The payments in a toncenter v3 answer that really stayed in the wallet: a message from another wallet
/// (not an external one), not bounced, nothing sent back in the same transaction, finished on the chain
pub fn incoming(v: &Value) -> Vec<TonIn> {
    let Some(list) = v["transactions"].as_array() else {
        return vec![];
    };
    list.iter()
        .filter_map(|t| {
            let m = &t["in_msg"];
            let source = m["source"].as_str().unwrap_or("");
            if source.is_empty()
                || m["bounced"].as_bool().unwrap_or(false)
                || t["emulated"].as_bool().unwrap_or(false)
            {
                return None;
            }
            // 3.70: only what the chain finalized (an answer without the field is not taken as final)
            if t["finality"].as_str() != Some("finalized") {
                return None;
            }
            // the message must be addressed to the wallet the transaction belongs to (an answer that does not say: not taken)
            let (dst, acc) = (m["destination"].as_str()?, t["account"].as_str()?);
            if raw_address(dst)
                .as_deref()
                .map(|d| d.eq_ignore_ascii_case(acc))
                != Some(true)
                && !dst.eq_ignore_ascii_case(acc)
            {
                return None;
            }
            // a bounce phase that sent the money back: it did not stay
            if d_bad(&t["description"]) {
                return None;
            }
            // a bounce or any message out of the wallet in the same transaction: the money did not stay
            if t["out_msgs"]
                .as_array()
                .map(|o| !o.is_empty())
                .unwrap_or(false)
            {
                return None;
            }
            let d = &t["description"];
            let value: u128 = m["value"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            // what the credit phase put on the account (an answer without it: not taken); never more than the message carried
            let credit: u128 = d["credit_ph"]["credit"]
                .as_str()
                .and_then(|s| s.parse().ok())?;
            let nano = credit.min(value);
            if nano == 0 {
                return None;
            }
            let dec = &m["message_content"]["decoded"];
            let comment = if dec["type"].as_str() == Some("text_comment") {
                dec["comment"].as_str().unwrap_or("").to_string()
            } else {
                String::new()
            };
            Some(TonIn {
                hash: tx_key(t["hash"].as_str().unwrap_or("")),
                nano,
                comment,
                at: t["now"].as_i64().unwrap_or(0),
                account: t["account"].as_str().unwrap_or("").to_uppercase(),
            })
        })
        .filter(|x| !x.hash.is_empty())
        .collect()
}

/// One spelling of a transaction hash: 64 lowercase hex digits (toncenter answers in base64, explorers show hex; base64
/// is case-sensitive, so it is never lowercased itself). Anything else stays as it is.
pub fn tx_key(h: &str) -> String {
    let h = h.trim();
    if h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        return h.to_ascii_lowercase();
    }
    match crate::tunnel::link::b64decode(h) {
        Some(b) if b.len() == 32 => hex::encode(b),
        _ => h.to_string(),
    }
}

/// The spellings a used payment may be stored under: its key and, for a 32-byte hash, the base64 rows before 3.85 kept
pub fn tx_forms(h: &str) -> (String, String) {
    let key = tx_key(h);
    let old = hex::decode(&key)
        .ok()
        .filter(|b| b.len() == 32)
        .map(|b| crate::util::b64(&b))
        .unwrap_or_else(|| key.clone());
    (key, old)
}

/// 3.70: the order's comment exactly (only spaces around it are ignored; the Tonkeeper button fills it in)
pub fn same_memo(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    !a.is_empty() && crate::util::ct_eq(a, b)
}

/// A transaction whose bounce phase sent the money back (whatever the rest of it says)
fn d_bad(d: &Value) -> bool {
    d["bounce"]["type"].as_str() == Some("ok")
}

/// The transaction hash in what a buyer sent: a Tonviewer / Tonscan / Tonkeeper link or the bare hash
/// (64 hex, or 44 base64); None when there is none
pub fn hash_in(text: &str) -> Option<String> {
    // each word whole (a bare base64 hash has '/' in it), then the parts of a link
    let words: Vec<&str> = text.split_whitespace().collect();
    let parts = words
        .iter()
        .flat_map(|w| w.split(['/', '?', '#', '&', '=']));
    for w in words.iter().copied().chain(parts) {
        let w = w.trim_matches(|c: char| {
            c == '"' || c == '\'' || c == '<' || c == '>' || c == '.' || c == ','
        });
        if w.len() == 64 && w.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(w.to_lowercase());
        }
        if (w.len() == 43 || w.len() == 44)
            && w.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+/-_=".contains(c))
            && w.chars().any(|c| c.is_ascii_digit())
        {
            let t = w.replace('-', "+").replace('_', "/");
            let t = if t.len() == 43 { format!("{}=", t) } else { t };
            if let Some(b) = crate::tunnel::link::b64decode(&t) {
                if b.len() == 32 {
                    return Some(hex::encode(b));
                }
            }
        }
    }
    None
}

fn toncenter(db: &crate::db::Db) -> String {
    let u = db.get("toncenter_url");
    if u.trim().is_empty() {
        "https://toncenter.com/api/v3".into()
    } else {
        u.trim().trim_end_matches('/').to_string()
    }
}

async fn tc_get(app: &crate::App, path: &str) -> Result<Value, String> {
    let url = format!("{}{}", toncenter(&app.db), path);
    let mut rq = app.http.get(&url).timeout(Duration::from_secs(12));
    let key = app.db.get("toncenter_key");
    if !key.trim().is_empty() {
        rq = rq.header("X-API-Key", key.trim());
    }
    let r = rq.send().await.map_err(|e| e.to_string())?;
    let st = r.status();
    let b = crate::util::body_capped(r, 4 << 20).await?;
    let v: Value = serde_json::from_slice(&b).map_err(|e| e.to_string())?;
    if !st.is_success() {
        return Err(format!(
            "toncenter {}: {}",
            st.as_u16(),
            v["error"].as_str().unwrap_or("")
        ));
    }
    Ok(v)
}

/// The payments into the wallet since a time (newest first; up to 256, so a flood of tiny spam payments
/// cannot push an order's payment out of the list within its hours)
pub async fn recent(app: &crate::App, address: &str, since: i64) -> Result<Vec<TonIn>, String> {
    let me = raw_address(address).ok_or("bad address")?;
    let v = tc_get(
        app,
        &format!(
            "/transactions?account={}&start_utime={}&limit=256&sort=desc",
            crate::util::pct(address.trim()),
            since.max(0)
        ),
    )
    .await?;
    // only payments into exactly this wallet
    Ok(incoming(&v)
        .into_iter()
        .filter(|t| t.account == me)
        .collect())
}

/// The payment into this wallet with this hash: the transaction's own hash, or the hash of the message that
/// made it (what some wallets and explorers show)
pub async fn by_hash(
    app: &crate::App,
    address: &str,
    hash_hex: &str,
) -> Result<Option<TonIn>, String> {
    let me = raw_address(address).ok_or("bad address")?;
    if hash_hex.len() != 64 || !hash_hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("bad hash".into());
    }
    for path in [
        format!("/transactions?hash={}", hash_hex),
        format!("/transactionsByMessage?msg_hash={}&direction=in", hash_hex),
    ] {
        let v = tc_get(app, &path).await?;
        if let Some(t) = incoming(&v).into_iter().find(|t| t.account == me) {
            return Ok(Some(t));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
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
        assert!(got.iter().all(|t| t.account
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
            usd_ok(271_500.0)
                && !usd_ok(f64::INFINITY)
                && !usd_ok(5_000.0)
                && !usd_ok(60_000_000.0)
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
            raw_address("5:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8")
                .is_none()
        );
        assert_eq!(
            raw_address("-1:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8")
                .as_deref(),
            Some("-1:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8")
        );
        let mut b = vec![0x91u8, 0x00];
        b.extend(
            hex::decode("83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8")
                .unwrap(),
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
}
