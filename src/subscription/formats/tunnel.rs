//! One WireGuard or AmneziaWG config of an account, in one place: every file, link and app config is written from it.
use crate::db::{Node, User};
use crate::twin::Twin;
use crate::util::pct;
use crate::App;
use axum::http::StatusCode;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WgConf {
    pub awg: bool,
    pub key: String,
    /// its address in the tunnel, without the /32
    pub ip: String,
    pub dns: String,
    pub mtu: u16,
    /// AmneziaWG's parameters, in the order a config lists them
    pub params: Vec<(String, String)>,
    pub peer: String,
    pub psk: String,
    /// `host:port`
    pub endpoint: String,
    pub keepalive: u16,
}

impl WgConf {
    /// The config of `u` on server `n`, straight to it or through its tunnel (`tw`). Who may have it is the caller's
    /// question; what is refused here is not there: the core, or its keys.
    pub fn of(
        app: &App,
        u: &User,
        n: &Node,
        awg: bool,
        tw: Option<&Twin>,
    ) -> Result<WgConf, (StatusCode, &'static str)> {
        let core = if awg { "awg" } else { "wg" };
        let info = crate::api::node_info(n);
        let of = |k: &str| {
            let v = info[format!("{}_{}", core, k)].as_str().unwrap_or("");
            v.to_string()
        };
        let (peer, port) = (of("pub"), of("port"));
        if peer.is_empty() {
            return Err((
                StatusCode::NOT_FOUND,
                "protocol not installed on this server",
            ));
        }
        let Some(mine) = app.db.ensure_peer(u.id, &n.id, core) else {
            return Err((StatusCode::INTERNAL_SERVER_ERROR, "keys"));
        };
        let params = if awg {
            let server: Vec<(String, String)> =
                serde_json::from_value(info["awg"].clone()).unwrap_or_default();
            crate::corecfg::awg_params(app, &server, &mine.pubkey)
        } else {
            vec![]
        };
        Ok(WgConf {
            awg,
            key: mine.privkey,
            ip: mine.ip,
            dns: app.db.get("dns"),
            mtu: crate::mtu::client(app, n, core, tw.is_some()),
            params,
            peer,
            psk: mine.psk,
            endpoint: match tw {
                Some(t) => t.addr(t.port(app, port.parse().unwrap_or(0), false)),
                None => crate::api::host_port(&crate::api::endpoint(app, n), &port),
            },
            keepalive: crate::corecfg::keepalive(app, core),
        })
    }

    /// The .conf file
    pub fn text(&self) -> String {
        let mut s = format!(
            "[Interface]\nPrivateKey = {}\nAddress = {}/32\nDNS = {}\nMTU = {}\n",
            self.key, self.ip, self.dns, self.mtu
        );
        for (k, v) in &self.params {
            s.push_str(&format!("{} = {}\n", k, v));
        }
        s.push_str(&format!(
            "\n[Peer]\nPublicKey = {}\nPresharedKey = {}\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = {}\nPersistentKeepalive = {}\n",
            self.peer, self.psk, self.endpoint, self.keepalive
        ));
        s
    }

    /// The wireguard:// link (AmneziaWG has no link other apps read)
    pub fn uri(&self, name: &str) -> String {
        // (no spaces: an app may split the list at the commas and take each part as it is)
        let dns = match self.dns.replace(' ', "") {
            d if d.is_empty() => d,
            d => format!("&dns={}", pct(&d)),
        };
        format!(
            "wireguard://{}@{}?publickey={}&presharedkey={}&address={}&mtu={}{}#{}",
            pct(&self.key),
            self.endpoint,
            pct(&self.peer),
            pct(&self.psk),
            pct(&format!("{}/32", self.ip)),
            self.mtu,
            dns,
            pct(name)
        )
    }

    /// The endpoint's (host, port)
    pub fn place(&self) -> Option<(String, u16)> {
        let (h, p) = self.endpoint.rsplit_once(':')?;
        Some((
            h.trim_matches(['[', ']']).to_string(),
            p.parse().ok().filter(|p| *p > 0)?,
        ))
    }
}
