//! The sites REALITY hides behind: suggestions, the test before one is used, and the watch over the ones in use.
use super::*;

/// Sites the inbound editor suggests as a REALITY target: big sites abroad, then Iranian ones. Any of them
/// may stop fitting (no TLS 1.3, no HTTP/2, blocked, moved to a shared CDN), so the editor tests them before one is
/// picked. The page reads this list from the panel (`targets`).
pub const REALITY_TARGETS: &[&str] = &[
    "www.samsung.com:443",
    "www.amd.com:443",
    "www.dell.com:443",
    "www.lenovo.com:443",
    "www.microsoft.com:443",
    "dl.google.com:443",
    "www.apple.com:443",
    "www.yahoo.com:443",
    "www.cisco.com:443",
    "www.intel.com:443",
    "www.oracle.com:443",
    "www.digikala.com:443",
    "www.aparat.com:443",
    "divar.ir:443",
    "www.filimo.com:443",
    "www.namava.ir:443",
];

/// The big CDNs that serve any of their sites from any of their addresses, each with a site of its own: a target
/// whose address also answers, with a valid certificate, for that site is on that CDN
pub(super) const RELAY_PROBES: &[(&str, &str)] = &[
    ("Cloudflare", "www.cloudflare.com"),
    ("CloudFront", "docs.aws.amazon.com"),
    ("Akamai", "www.akamai.com"),
    ("Fastly", "www.fastly.com"),
];

/// Why a target on a shared CDN is refused
pub(super) fn relay_error(cdn: &str) -> String {
    format!("this site is on {}: strangers could reach every other site of that CDN through your server and use up its traffic; pick a site with servers of its own", cdn)
}

pub(super) type Relays = HashMap<String, (String, String)>;

/// Inbound id -> (its target when it was looked at, the CDN it is on)
pub(super) fn relays() -> &'static Mutex<Relays> {
    static R: OnceLock<Mutex<Relays>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// The shared CDN the REALITY target of an inbound is on ("" = none, or not looked at yet). What was found belongs to
/// the target it was found for: one that was changed since is not called a relay any more
pub(super) fn relay_of(ib: &Inbound) -> String {
    relays()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&ib.id)
        .filter(|x| ib.security == "reality" && x.0 == ib.dest.trim())
        .map(|x| x.1.clone())
        .unwrap_or_default()
}

/// Every running REALITY inbound whose target is on a shared CDN: (id, name, server, target)
pub fn relayed_targets(app: &App) -> Vec<(String, String, String, String)> {
    runnable(app)
        .inbounds
        .into_iter()
        .filter(|ib| ib.enabled && !relay_of(ib).is_empty())
        .map(|ib| (ib.id, ib.remark, ib.server, ib.dest))
        .collect()
}

/// Looks at the targets of the running REALITY inbounds every hour (a site can move to a CDN any day)
pub async fn watch_targets(app: Arc<App>) {
    tokio::time::sleep(std::time::Duration::from_secs(45)).await;
    loop {
        let mut found: Relays = HashMap::new();
        for ib in runnable(&app)
            .inbounds
            .into_iter()
            .filter(|ib| ib.enabled && ib.security == "reality")
        {
            let target = ib.dest.trim().to_string();
            match shared_cdn(&target).await {
                Ok(Some(cdn)) => {
                    found.insert(ib.id, (target, cdn.to_string()));
                }
                Ok(None) => {}
                // the site cannot be looked at now: what was found before stays
                Err(_) => {
                    let was = relays()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&ib.id)
                        .cloned();
                    if let Some(w) = was.filter(|w| w.0 == target) {
                        found.insert(ib.id, w);
                    }
                }
            }
        }
        *relays().lock().unwrap_or_else(|e| e.into_inner()) = found;
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    }
}

/// The addresses of "host[:port]" (public ones only: a target is never this server or a private network)
pub(super) async fn target_addrs(target: &str) -> Result<Vec<std::net::SocketAddr>, String> {
    let (host, port) = split_target(target)?;
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        crate::util::public_host(&host, port, false),
    )
    .await
    .map_err(|_| "timeout".to_string())?
}

/// The shared CDN `target` is on, if any: by its address (Cloudflare names its own), else by asking the address for a
/// site of each CDN
pub(super) async fn shared_cdn(target: &str) -> Result<Option<&'static str>, String> {
    let addrs = target_addrs(target).await?;
    if addrs
        .iter()
        .any(|a| crate::xray::cdn_edge(&a.ip().to_canonical().to_string()))
    {
        return Ok(Some(RELAY_PROBES[0].0));
    }
    let Some(addr) = addrs.first().copied() else {
        return Ok(None);
    };
    let (host, _) = split_target(target)?;
    let tries = RELAY_PROBES
        .iter()
        // the site itself is no proof
        .filter(|(_, site)| !site.eq_ignore_ascii_case(&host))
        .map(|(cdn, site)| async move {
            tls_to(addr, site, std::time::Duration::from_secs(5))
                .await
                .is_ok()
                .then_some(*cdn)
        });
    let own = RELAY_PROBES
        .iter()
        .find(|(_, site)| site.eq_ignore_ascii_case(&host))
        .map(|(cdn, _)| *cdn);
    Ok(futures_util::future::join_all(tries)
        .await
        .into_iter()
        .flatten()
        .next()
        .or(own))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct RealityTest {
    targets: Vec<String>,
}

/// POST /api/xray/reality/test {targets: [] = the suggested ones}: can each one be a REALITY target?
/// Tested from the panel server: TLS 1.3 with a valid certificate for the name, HTTP/2 offered, and not on a CDN that
/// serves other people's sites too.
pub(super) async fn reality_test(
    State(app): St,
    h: HeaderMap,
    Json(b): Json<RealityTest>,
) -> Response {
    guard!(app, h, "nodes");
    let list: Vec<String> = if b.targets.is_empty() {
        REALITY_TARGETS.iter().map(|s| s.to_string()).collect()
    } else {
        b.targets
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .take(40)
            .collect()
    };
    let tasks: Vec<_> = list
        .into_iter()
        .map(|t| {
            tokio::spawn(async move {
                let (r, cdn) = tokio::join!(probe_reality(&t), shared_cdn(&t));
                (t, r, cdn.ok().flatten())
            })
        })
        .collect();
    let mut out = Vec::new();
    for task in tasks {
        if let Ok((t, r, cdn)) = task.await {
            out.push(match r {
                Ok((ms, h2)) => json!({ "target": t, "ok": h2 && cdn.is_none(), "tls13": true, "h2": h2, "ms": ms, "cdn": cdn }),
                Err(e) => json!({ "target": t, "ok": false, "error": e }),
            });
        }
    }
    Json(json!({ "results": out })).into_response()
}

/// "host[:port]" → the TLS 1.3 handshake time in ms and whether HTTP/2 was picked
pub(super) async fn probe_reality(target: &str) -> Result<(u64, bool), String> {
    let (host, _) = split_target(target)?;
    let t0 = std::time::Instant::now();
    let addr = target_addrs(target)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| "the name does not resolve".to_string())?;
    let left = std::time::Duration::from_secs(5).saturating_sub(t0.elapsed());
    let t0 = std::time::Instant::now();
    let h2 = tls_to(addr, &host, left).await?;
    Ok((t0.elapsed().as_millis() as u64, h2))
}

/// A TLS 1.3 handshake with `addr` for the site `host`, its certificate checked, within `limit`: was HTTP/2 picked
pub(super) async fn tls_to(
    addr: std::net::SocketAddr,
    host: &str,
    limit: std::time::Duration,
) -> Result<bool, String> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let mut cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|e| e.to_string())?
    .with_root_certificates(roots)
    .with_no_client_auth();
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let name = rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| "bad name".to_string())?;
    let go = async {
        let tcp = tokio::net::TcpStream::connect(addr)
            .await
            .map_err(|e| format!("connect: {}", e))?;
        let tls = tokio_rustls::TlsConnector::from(Arc::new(cfg))
            .connect(name, tcp)
            .await
            .map_err(|e| format!("tls: {}", e))?;
        Ok::<bool, String>(tls.get_ref().1.alpn_protocol() == Some(b"h2".as_slice()))
    };
    tokio::time::timeout(limit, go)
        .await
        .map_err(|_| "timeout".to_string())?
}

pub(super) fn split_target(t: &str) -> Result<(String, u16), String> {
    let t = t.trim();
    match t.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => Ok((
            h.to_string(),
            p.parse::<u16>().map_err(|_| "bad port".to_string())?,
        )),
        _ if !t.is_empty() && !t.contains(':') => Ok((t.to_string(), 443)),
        _ => Err("bad target".into()),
    }
}

#[cfg(test)]
mod reality_tests {
    use super::{split_target, REALITY_TARGETS};

    #[test]
    fn targets_are_host_and_port() {
        assert_eq!(
            split_target("www.apple.com:443").unwrap(),
            ("www.apple.com".to_string(), 443)
        );
        assert_eq!(
            split_target("divar.ir").unwrap(),
            ("divar.ir".to_string(), 443)
        );
        assert!(
            split_target(":443").is_err()
                && split_target("a:b").is_err()
                && split_target("").is_err()
        );
        for t in REALITY_TARGETS {
            assert!(split_target(t).is_ok(), "{}", t);
        }
    }
}
