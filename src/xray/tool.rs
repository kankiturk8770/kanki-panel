//! The pinned Xray as a tool of the panel: it serves nobody here. It says whether Xray takes what the admin wrote, in its
//! own words and before anything is saved, and makes the keys that only it can make.
//!
//! 4.3: until then a config was only tried on the server it went to: one wrong value, and that server kept its old config
//! until somebody saw the error, with every account made meanwhile left out.
use super::{install, last_line, ASSET_DIR, BIN, BIN_VER_FILE, QUICK};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::OnceLock;

/// Where the panel keeps a copy when no Xray runs on its own server
const DIR: &str = "/var/lib/kanki/xraycheck";

/// The program to ask and the folder of its geo files
fn program() -> Option<(String, String)> {
    let is = |bin: &str, ver: &str| {
        Path::new(bin).exists()
            && std::fs::read_to_string(ver).is_ok_and(|v| v.trim() == crate::release::XRAY_VERSION)
    };
    if is(BIN, BIN_VER_FILE) {
        return Some((BIN.into(), ASSET_DIR.into()));
    }
    let own = format!("{}/xray", DIR);
    is(&own, &format!("{}/version", DIR)).then(|| (own, DIR.into()))
}

/// Fetches the copy when there is none yet (one try at a time). Blocking.
pub fn fetch() -> Result<(), String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if program().is_some() {
        return Ok(());
    }
    install::copy_to(DIR)
}

/// `xray <args>`: what it wrote, or why it failed
fn ask(args: &[&str]) -> Result<String, String> {
    ask_with(args, None)
}

/// … with the lists of folder `lists`
fn ask_with(args: &[&str], lists: Option<String>) -> Result<String, String> {
    let (bin, assets) =
        program().ok_or("Xray is not on the panel's server yet: try again in a minute")?;
    let assets = lists.unwrap_or(assets);
    match crate::util::run_cmd(
        &bin,
        args,
        &[("XRAY_LOCATION_ASSET", assets.as_str())],
        QUICK,
    ) {
        Ok((true, out)) => Ok(out),
        Ok((false, out)) => Err(refusal(&out)),
        Err(e) => Err(e),
    }
}

/// The reason in Xray's answer: «Failed to start: main: failed to load config files: [/tmp/x] > infra/conf: failed to
/// build inbound config with tag in-a > infra/conf: unknown network: abc» → its last two steps
fn refusal(out: &str) -> String {
    let line = out
        .lines()
        .rev()
        .find(|l| l.contains("Failed to start") || l.contains(" > "))
        .unwrap_or_else(|| last_line(out));
    let steps: Vec<&str> = line
        .split(" > ")
        .map(|s| s.trim())
        .map(|s| s.rsplit_once("infra/conf: ").map_or(s, |x| x.1))
        .collect();
    steps[steps.len().saturating_sub(2)..]
        .join(": ")
        .chars()
        .take(300)
        .collect()
}

/// A certificate for nobody: the server's own files are not here
fn stand_in() -> Option<&'static Value> {
    static CERT: OnceLock<Option<Value>> = OnceLock::new();
    CERT.get_or_init(|| {
        let out = ask(&["tls", "cert", "--domain=check.invalid"]).ok()?;
        serde_json::from_str(&out).ok()
    })
    .as_ref()
}

/// Every certificate read from a file is another one here
fn without_files(conf: &mut Value) {
    let Some(cert) = stand_in() else { return };
    for ib in conf["inbounds"].as_array_mut().into_iter().flatten() {
        let certs = ib["streamSettings"]["tlsSettings"]["certificates"].as_array_mut();
        for c in certs.into_iter().flatten() {
            if c.get("certificateFile").is_some() {
                *c = cert.clone();
            }
        }
    }
}

/// The folder with the lists of `geo` on the panel's server (None = the ones that came with Xray): fetched when they are not
/// here or a month old. Blocking, for as long as 25 MB take.
pub fn lists_of(geo: &str) -> Result<Option<String>, String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Some((ip, site)) = crate::xray::panel::geo_urls(geo) else {
        return Ok(None);
    };
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = format!("{}/{}", DIR, geo);
    for (f, url) in [("geoip.dat", ip), ("geosite.dat", site)] {
        let here = std::fs::metadata(format!("{}/{}", dir, f));
        let age = here
            .as_ref()
            .ok()
            .and_then(|m| m.modified().ok()?.elapsed().ok());
        if age.is_some_and(|a| a.as_secs() < 30 * 86_400) {
            continue;
        }
        match install::fetch_list(url, &dir, f, None) {
            // an old list still answers what Xray takes
            Err(e) if here.is_ok() => eprintln!("xray: {}", e),
            r => r?,
        }
    }
    Ok(Some(dir))
}

/// Does Xray take this config? False = it could not be asked (it is not here yet): then only the server it goes to will
/// say. An error is Xray's own. Blocking.
pub fn check(conf: &Value) -> Result<bool, String> {
    check_with(conf, "")
}

/// `check` with the lists of `geo`
pub fn check_with(conf: &Value, geo: &str) -> Result<bool, String> {
    if program().is_none() {
        return Ok(false);
    }
    let mut conf = conf.clone();
    without_files(&mut conf);
    let t = install::TempDir::new()?;
    let file = t.path("check.json");
    crate::util::write_private(&file, &conf.to_string()).map_err(|e| format!("{}: {}", file, e))?;
    ask_with(&["run", "-test", "-c", &file], lists_of(geo)?).map(|_| true)
}

/// Does Xray take this inbound? (alone, so the answer is about it)
pub fn check_inbound(ib: &Value) -> Result<bool, String> {
    check(&json!({ "inbounds": [ib], "outbounds": [{ "protocol": "freedom" }] }))
}

/// How long it takes to open `url` through the first outbound of `outs` (the others are the ones it goes through), in ms.
/// A second Xray of its own does it, on loopback, behind a password, for as long as it takes: at most half a minute, one
/// at a time. Nobody's traffic is near it. Blocking.
pub fn try_out(outs: &[Value], url: &str) -> Result<u64, String> {
    use std::time::{Duration, Instant};
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (bin, assets) =
        program().ok_or("Xray is not on the panel's server yet: try again in a minute")?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map_err(|e| format!("no free port: {}", e))?
        .port();
    let pass = crate::util::rand_token(20);
    let t = install::TempDir::new()?;
    let (file, log) = (t.path("try.json"), t.path("try.log"));
    let said = |log: &str| why_not(&std::fs::read_to_string(log).unwrap_or_default());
    let conf = json!({
        "log": { "loglevel": "info", "access": "none", "error": log },
        "inbounds": [{ "listen": "127.0.0.1", "port": port, "protocol": "http", "settings": { "accounts": [{ "user": "try", "pass": pass }] } }],
        "outbounds": outs,
    });
    crate::util::write_private(&file, &conf.to_string()).map_err(|e| format!("{}: {}", file, e))?;
    let mut child = std::process::Command::new(&bin)
        .args(["run", "-c", &file])
        .env("XRAY_LOCATION_ASSET", &assets)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {}", bin, e))?;
    let at = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let end = Instant::now() + Duration::from_secs(8);
    let up = loop {
        if std::net::TcpStream::connect_timeout(&at, Duration::from_millis(200)).is_ok() {
            break Ok(());
        }
        match child.try_wait() {
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => break Err("Xray did not start in time".to_string()),
            Ok(Some(_)) => break Err(said(&log)),
            Err(e) => break Err(e.to_string()),
        }
    };
    let r = up.and_then(|()| {
        // the password stays out of the process list
        let curl = t.path("curl.conf");
        let opts = format!(
            "proxy = \"http://127.0.0.1:{}\"\nproxy-user = \"try:{}\"\noutput = \"/dev/null\"\nmax-time = 15\nsilent\nwrite-out = \"%{{http_code}} %{{time_total}}\"\n",
            port, pass
        );
        crate::util::write_private(&curl, &opts).map_err(|e| format!("{}: {}", curl, e))?;
        let (ok, out) = super::run("curl", &["-K", &curl, "--", url], Duration::from_secs(20));
        let mut w = out.split_whitespace();
        let code: u16 = w.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        let secs: f64 = w.next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
        if ok && (200..400).contains(&code) {
            Ok((secs * 1000.0) as u64)
        } else if code >= 400 {
            Err(format!("the page answered {}", code))
        } else {
            Err(said(&log))
        }
    });
    if let Err(e) = child.kill().and_then(|()| child.wait().map(|_| ())) {
        eprintln!("xray: the try-out could not be stopped: {}", e);
    }
    r
}

/// Why nothing came back, in the words of a try-out's log: «… failed to process outbound traffic > proxy/socks: failed to
/// find an available destination > common/retry: [… > dial tcp 1.2.3.4:9: connect: connection refused] > common/retry: all
/// retry attempts failed» → the last step that says something
fn why_not(log: &str) -> String {
    let lost = "failed to process outbound traffic > ";
    let last = log
        .lines()
        .rev()
        .find_map(|l| l.split_once(lost))
        .and_then(|(_, l)| {
            l.split(" > ")
                .filter(|s| !s.contains("all retry attempts"))
                .last()
        });
    match last {
        Some(s) => s.trim_matches(['[', ']']).chars().take(200).collect(),
        None => "nothing came back".into(),
    }
}

/// Encrypted Client Hello for a TLS inbound that shows the world the name `outer`: (the server's keys, what a link says)
pub fn ech(outer: &str) -> Result<(String, String), String> {
    let out = ask(&["tls", "ech", "--serverName", outer])?;
    let after = |head: &str| {
        let mut l = out.lines().skip_while(|l| !l.starts_with(head)).skip(1);
        l.next().map(|x| x.trim().to_string())
    };
    match (after("ECH server keys"), after("ECH config list")) {
        (Some(k), Some(l)) if !k.is_empty() && !l.is_empty() => Ok((k, l)),
        _ => Err("Xray's answer does not read".into()),
    }
}

/// REALITY's second signature, safe from quantum computers: (the server's seed, what a link says)
pub fn mldsa() -> Result<(String, String), String> {
    let out = ask(&["mldsa65"])?;
    let of = |head: &str| {
        out.lines()
            .find_map(|l| l.trim().strip_prefix(head))
            .map(|x| x.trim().to_string())
    };
    match (of("Seed:"), of("Verify:")) {
        (Some(s), Some(v)) if !s.is_empty() && !v.is_empty() => Ok((s, v)),
        _ => Err("Xray's answer does not read".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xrays_reason_is_short_and_says_where() {
        let out = "Xray 26.11.9 (Xray, Penetrates Everything.)\nA unified platform for anti-censorship.\n2026/12/22 11:38:12 [Info] infra/conf/serial: Reading config: &{Name:/tmp/x Format:json}\nFailed to start: main: failed to load config files: [/tmp/x] > infra/conf: failed to build inbound config with tag in-ab > infra/conf: unknown transport protocol: abc\n";
        assert_eq!(
            refusal(out),
            "failed to build inbound config with tag in-ab: unknown transport protocol: abc"
        );
        assert_eq!(refusal("no such program\n"), "no such program");
    }

    #[test]
    fn a_try_out_says_why_nothing_came_back() {
        let log = "2026/12/22 12:42:20 [Info] [1] transport/internet/tcp: dialing TCP to tcp:127.0.0.1:9\n2026/12/22 12:42:21 [Info] [1] app/proxyman/outbound: app/proxyman/outbound: failed to process outbound traffic > proxy/socks: failed to find an available destination > common/retry: [transport/internet/tcp: failed to dial to dest > dial tcp 127.0.0.1:9: connect: connection refused] > common/retry: all retry attempts failed\n";
        assert_eq!(
            why_not(log),
            "dial tcp 127.0.0.1:9: connect: connection refused"
        );
        assert_eq!(why_not("[Info] dialing\n"), "nothing came back");
    }

    /// `KX_XRAY=1 cargo test xray_itself -- --ignored`: with the real program (Actions fetch it)
    #[test]
    #[ignore]
    fn xray_itself_says_what_it_takes() {
        fetch().unwrap();
        let ib = |net: &str| json!({ "tag": "in-a", "port": 443, "protocol": "vless", "settings": { "clients": [], "decryption": "none" }, "streamSettings": { "network": net } });
        assert_eq!(check_inbound(&ib("tcp")), Ok(true));
        assert!(check_inbound(&ib("abc")).unwrap_err().contains("abc"));
        // a certificate that is only on its server is no fault here
        let mut tls = ib("tcp");
        tls["streamSettings"]["security"] = json!("tls");
        tls["streamSettings"]["tlsSettings"] =
            json!({ "certificates": [{ "certificateFile": "/no/such", "keyFile": "/no/such" }] });
        assert_eq!(check_inbound(&tls), Ok(true));
        let (keys, list) = ech("www.example.com").unwrap();
        tls["streamSettings"]["tlsSettings"]["echServerKeys"] = json!(keys);
        assert_eq!(check_inbound(&tls), Ok(true));
        assert!(list.len() > 60);
        // an outbound is tried for real: a page of our own through a direct one, and through one that leads nowhere
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for c in l.incoming().take(1) {
                let mut c = c.unwrap();
                let mut b = [0u8; 2048];
                let _n = c.read(&mut b).unwrap();
                c.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                    .unwrap();
            }
        });
        // (loopback is private: Xray's freedom only goes there when it is told to)
        let open =
            json!({ "protocol": "freedom", "settings": { "finalRules": [{ "action": "allow" }] } });
        let page = format!("http://{}/", at);
        assert!(try_out(&[open], &page).is_ok());
        let nowhere = json!({ "protocol": "blackhole" });
        assert!(try_out(&[nowhere], &page).is_err());
        let (seed, verify) = mldsa().unwrap();
        assert_eq!((seed.len(), verify.len() > 2000), (43, true));
    }
}
