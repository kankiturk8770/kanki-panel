//! How the hidden tunnel goes: its protocol, which side connects, at which address and on which port. The admin picks
//! it on the page and the panel holds the controller to exactly that. It never picks another way by itself: a tunnel can
//! be «up» on a line that loses everything it carries, and which way passes there is only seen on that line.
use super::*;
use crate::ports::{Hold, Kind};

/// The protocols of a Kanki link (`TRANSPORTS` of kanki-tunnel)
pub(super) const TRANSPORTS: &[&str] = &["tcp", "wss", "kcp", "hq", "h2", "game", "faketcp"];

/// Where the panel looks for a port of the hidden tunnel (a CDN passes only its own)
const TUNNEL_PORTS: std::ops::Range<u16> = 8447..8547;

/// The unit of the kanki-tunnel agent: a port it listens on is a tunnel's, never another program's
const AGENT_UNIT: &str = "kanki-tunnel-agent.service";

/// What the admin chose. The default is the way of every link before 4.6.9
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Way {
    /// one of `TRANSPORTS`
    pub transport: String,
    /// "reverse": the panel server connects to the Iran server; "direct": the Iran server connects to the panel server
    pub mode: String,
    /// the address of the side that listens: "main" or "cdn"
    pub via: String,
    /// the port on that side; 0 = the panel picks one (`SubIran::tunnel_port` is the one in use)
    pub port: u16,
}

impl Default for Way {
    fn default() -> Self {
        Way {
            transport: "tcp".into(),
            mode: "reverse".into(),
            via: "main".into(),
            port: 0,
        }
    }
}

impl Way {
    /// The way the page sends
    pub(super) fn read(v: &Value) -> Result<Way, String> {
        let known = ["transport", "mode", "via", "port"];
        let o = v.as_object().ok_or("way: a JSON object")?;
        if o.keys().any(|k| !known.contains(&k.as_str())) {
            return Err(format!("way: only {}", known.join(", ")));
        }
        let w: Way = serde_json::from_value(v.clone()).map_err(|e| format!("way: {}", e))?;
        if !TRANSPORTS.contains(&w.transport.as_str()) {
            return Err(format!(
                "way: transport is one of {}",
                TRANSPORTS.join(", ")
            ));
        }
        if !["reverse", "direct"].contains(&w.mode.as_str()) {
            return Err("way: mode is reverse or direct".into());
        }
        if !["main", "cdn"].contains(&w.via.as_str()) {
            return Err("way: via is main or cdn".into());
        }
        Ok(w)
    }

    /// The tunnel's own port is a UDP one
    pub(super) fn udp(&self) -> bool {
        crate::ports::link_udp(&self.transport)
    }
}

/// The server the hidden tunnel listens on
pub(super) fn listens(s: &SubIran) -> &str {
    if s.way.mode == "direct" {
        "local"
    } else {
        &s.server
    }
}

/// Where the other side finds the one that listens ("" = the address the controller sees its agent at).
///
/// The Iran server's main address is the subscription domain here: its A record must point to that server for the SSL
/// certificate, while the address written for its other tunnels may be a name the panel cannot reach this port on (a
/// CDN, an old domain).
pub(super) fn address(app: &App, s: &SubIran) -> Result<String, String> {
    let at = listens(s);
    if s.way.via == "cdn" {
        return crate::tunnelapi::routes::through_cdn(app, at, &s.way.transport, s.way.port.into());
    }
    Ok(if at == "local" {
        crate::agents::main_of(app, at)
    } else {
        s.domain.trim().to_string()
    })
}

/// The hidden tunnel's port on the side that listens: the admin's, which nothing else there may hold, or one the panel
/// picks, which stays while it fits
pub(super) fn port_for(app: &App, s: &SubIran) -> Result<u16, String> {
    let (at, udp) = (listens(s), s.way.udp());
    let holds = crate::ports::book(app);
    let own = |h: &Hold| {
        h.id == AGENT_UNIT
            || (h.kind == Kind::Tunnel && !s.tunnel_id.is_empty() && h.id == s.tunnel_id)
    };
    // what this link itself listens on there (80: the SSL check)
    let link = if at == "local" {
        [80, PANEL_TLS_PORT, panel_target(app).1, 0]
    } else {
        [80, LOCAL_PORT, LOCAL_TLS_PORT, s.port]
    };
    let taken = |p: u16| match crate::ports::holder(&holds, at, p, udp, own) {
        Some(h) => Some(crate::ports::refusal(h)),
        None if !udp && link.contains(&p) => Some(format!(
            "port {} is used by the subscription link itself on that server; pick another one",
            p
        )),
        None => None,
    };
    if s.way.port != 0 {
        return taken(s.way.port).map_or(Ok(s.way.port), Err);
    }
    // not 443 through a CDN: in Cloudflare's «Flexible» mode that one arrives at the server on port 80
    let range: Vec<u16> = if s.way.via == "cdn" {
        let cdn = crate::cdn::CDN_PORTS.into_iter();
        cdn.filter(|p| *p != 443).collect()
    } else {
        TUNNEL_PORTS.collect()
    };
    let now = Some(s.tunnel_port).filter(|p| range.contains(p));
    now.into_iter()
        .chain(range.iter().copied())
        .find(|p| taken(*p).is_none())
        .ok_or_else(|| "no free port is left for the tunnel on that server: write one".into())
}
