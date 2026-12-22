//! Cloudflare WARP as a way out of a server. The panel makes the free accounts itself: one for every Xray server, because
//! two servers with one account's key keep taking its connection from each other.
use super::*;
use std::collections::BTreeMap;

/// WARP's account of one server
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Warp {
    pub secret: String,
    pub address: String,
    pub peer: String,
    pub endpoint: String,
    pub reserved: String,
}

const API: &str = "https://api.cloudflareclient.com/v0a4005/reg";
/// The app version Cloudflare is told
const CLIENT: &str = "a-6.30-3596";

impl Warp {
    /// The account as the fields of a WireGuard outbound
    pub(super) fn over(&self, m: &OutMore) -> OutMore {
        OutMore {
            wg_secret: self.secret.clone(),
            wg_address: self.address.clone(),
            wg_peer: self.peer.clone(),
            wg_endpoint: self.endpoint.clone(),
            wg_reserved: self.reserved.clone(),
            ..m.clone()
        }
    }

    /// Cloudflare's answer to a registration made with key `secret`
    fn read(secret: &str, v: &Value) -> Option<Warp> {
        let c = &v["config"];
        let peer = &c["peers"][0];
        let ip = |k: &str, n: u8| {
            let a = c["interface"]["addresses"][k].as_str()?;
            a.parse::<std::net::IpAddr>().ok()?;
            Some(format!("{}/{}", a, n))
        };
        let address: Vec<String> = [ip("v4", 32), ip("v6", 128)]
            .into_iter()
            .flatten()
            .collect();
        let w = Warp {
            secret: secret.to_string(),
            address: address.join(", "),
            peer: peer["public_key"].as_str()?.to_string(),
            endpoint: peer["endpoint"]["host"].as_str()?.to_string(),
            reserved: c["client_id"].as_str().unwrap_or("").to_string(),
        };
        let ok = !w.address.is_empty()
            && crate::wg::wg_key(&w.peer)
            && host_and_port(&w.endpoint).is_some();
        ok.then_some(w)
    }
}

/// Makes one free account
pub(super) async fn warp_account(app: &App) -> Result<Warp, String> {
    let (secret, public) = crate::wg::genkey();
    let e = |e: reqwest::Error| format!("Cloudflare: {}", crate::pin::error_text(&e.without_url()));
    let r = app
        .http
        .post(API)
        .header("CF-Client-Version", CLIENT)
        .json(&json!({
            "key": public, "tos": crate::util::iso(now()), "type": "PC", "model": "PC", "name": "PC",
        }))
        .send()
        .await
        .map_err(e)?;
    if !r.status().is_success() {
        return Err(format!("Cloudflare answered {}", r.status()));
    }
    let v: Value = r.json().await.map_err(e)?;
    Warp::read(&secret, &v).ok_or_else(|| "Cloudflare's answer does not read".into())
}

/// The accounts the WARP outbounds of `outs` lack on `servers`, made now: outbound tag → server → account. What could not
/// be made is an error; the ones made until then come along.
pub(super) async fn missing(
    app: &App,
    outs: &[XOut],
    servers: &[String],
) -> (BTreeMap<String, BTreeMap<String, Warp>>, Result<(), String>) {
    let mut made: BTreeMap<String, BTreeMap<String, Warp>> = BTreeMap::new();
    for o in outs.iter().filter(|o| o.kind == "warp") {
        for s in servers.iter().filter(|s| !o.more.warp.contains_key(*s)) {
            match warp_account(app).await {
                Ok(w) => {
                    made.entry(o.tag.clone()).or_default().insert(s.clone(), w);
                }
                Err(e) => return (made, Err(e)),
            }
        }
    }
    (made, Ok(()))
}

/// Servers added after the outbound was made get their account too. Hourly.
pub async fn keep_accounts(app: Arc<App>) {
    let mut said = String::new();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        if crate::migrate::frozen() {
            continue;
        }
        let s = settings(&app);
        if !s.outs.iter().any(|o| o.kind == "warp") {
            continue;
        }
        let servers: Vec<String> = s.servers.iter().map(|x| x.server.clone()).collect();
        let (made, r) = missing(&app, &s.outs, &servers).await;
        if let Err(e) = r {
            if e != said {
                eprintln!("warp: {}", e);
                said = e;
            }
        }
        if made.is_empty() {
            continue;
        }
        let (_cfg, mut s) = edit(&app);
        for o in s.outs.iter_mut() {
            if let Some(m) = made.get(&o.tag) {
                o.more.warp.extend(m.clone());
            }
        }
        save(&app, &s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloudflares_answer_becomes_an_outbound() {
        let key = "bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=";
        let v = json!({ "id": "x", "token": "t", "config": {
            "client_id": "AQID",
            "peers": [{ "public_key": key, "endpoint": { "v4": "162.159.192.1:0", "host": "engage.cloudflareclient.com:2408" } }],
            "interface": { "addresses": { "v4": "172.16.0.2", "v6": "2606:4700:110:8f81::2" } },
        } });
        let (secret, _) = crate::wg::genkey();
        let w = Warp::read(&secret, &v).unwrap();
        assert_eq!(w.address, "172.16.0.2/32, 2606:4700:110:8f81::2/128");
        let mut o = XOut {
            tag: "warp".into(),
            kind: "warp".into(),
            ..Default::default()
        };
        assert!(out_json(&o, false, "de").is_err(), "no account yet");
        o.more.warp.insert("de".into(), w);
        let j = out_json(&o, false, "de").unwrap();
        assert_eq!(j["protocol"], "wireguard");
        assert_eq!(j["settings"]["reserved"], json!([1, 2, 3]));
        assert_eq!(j["settings"]["secretKey"], json!(secret));
        // another server never uses this one's key
        assert!(out_json(&o, false, "tr").is_err());
        for bad in [json!({}), json!({ "config": { "peers": [] } })] {
            assert_eq!(Warp::read(&secret, &bad), None);
        }
    }
}
