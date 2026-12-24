//! The panel's own update
use super::*;

// ---------------------------------------------------------------- self-update (GitHub Releases "latest")
pub fn repo() -> String {
    std::env::var("KANKI_REPO")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| read("/etc/kanki/repo").trim().to_string())
}

/// The GitHub repository of kanki-tunnel (its install script and releases): KANKI_TUNNEL_REPO, else the default
pub fn tunnel_repo() -> String {
    std::env::var("KANKI_TUNNEL_REPO")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| {
            s.split('/').count() == 2
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
        })
        .unwrap_or_else(|| "kankiturk8770/kanki-tunnel".to_string())
}

pub async fn latest_version(app: &App) -> Result<String, String> {
    let r = repo();
    if r.is_empty() {
        return Err("GitHub repo is not configured (/etc/kanki/repo)".into());
    }
    let url = format!(
        "https://github.com/{}/releases/download/latest/version.txt",
        r
    );
    let res = app
        .http
        .get(&url)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("cannot read {} ({})", url, res.status()));
    }
    let b = crate::util::body_capped(res, 256).await?;
    Ok(String::from_utf8_lossy(&b).trim().to_string())
}

pub fn newer(latest: &str, cur: &str) -> bool {
    let p = |s: &str| -> Vec<u64> {
        s.trim_start_matches('v')
            .split('.')
            .map(|x| x.parse().unwrap_or(0))
            .collect()
    };
    p(latest) > p(cur)
}

/// GET /api/update/check?cached=1 → { current, latest, available, servers: [names of the ones on an older
/// version] }. `cached`: the page asks often, GitHub is asked every half hour
pub(super) async fn update_check(
    State(app): St,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    guard!(app, h, "admin");
    static LAST: std::sync::Mutex<Option<(i64, String)>> = std::sync::Mutex::new(None);
    let t = crate::util::now();
    let held = LAST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .filter(|(at, _)| q.contains_key("cached") && t - at < 1800);
    let (latest, error) = match held {
        Some((_, v)) => (v, String::new()),
        None => match latest_version(&app).await {
            Ok(v) => {
                *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((t, v.clone()));
                (v, String::new())
            }
            Err(e) => (String::new(), e),
        },
    };
    let top = if newer(&latest, crate::VERSION) {
        latest.as_str()
    } else {
        crate::VERSION
    };
    let mut old: Vec<String> = crate::agents::versions(&app)
        .into_iter()
        .filter(|(_, v)| newer(top, v))
        .map(|(name, _)| name)
        .collect();
    // a kanki-tunnel behind another server's is an older version too: «Update all» brings it
    let mut names = crate::agents::server_names(&app);
    names.extend(app.db.node("local").map(|n| (n.id, n.name)));
    for sid in crate::tunnelapi::behind() {
        old.extend(names.remove(&sid).filter(|n| !old.contains(n)));
    }
    Json(json!({
        "current": crate::VERSION, "latest": latest, "error": error, "signed": crate::release::signing_active(),
        "available": !latest.is_empty() && newer(&latest, crate::VERSION), "servers": old,
    }))
    .into_response()
}

/// The largest program an update downloads
pub(super) const UPDATE_MAX: usize = 256 << 20;

/// Download, verify the minisign signature (3.69: with the key built into this program, before the file is ever
/// started), verify sha256, swap binary, restart
pub async fn self_update(app: &App) -> Result<String, String> {
    // a build without the release key updates nothing by itself (an unsigned file would run as root)
    if !crate::release::signing_active() {
        return Err("this build has no update signing key: signed updates are off, update by hand (install.sh)".into());
    }
    let r = repo();
    if r.is_empty() {
        return Err("GitHub repo is not configured".into());
    }
    // 3.85: one update at a time (two would download twice and swap the program under each other); a second one
    // is told so at once
    static UPDATING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = UPDATING
        .try_lock()
        .map_err(|_| "an update is already running".to_string())?;
    let base = format!("https://github.com/{}/releases/download/latest", r);
    // every download is read at most to its limit while it streams, and only after a 2xx answer
    let fetch = |name: &str, max: usize, secs: u64| {
        let req = app
            .http
            .get(format!("{}/{}", base, name))
            .timeout(std::time::Duration::from_secs(secs))
            .send();
        let name = name.to_string();
        async move {
            let res = req.await.map_err(|e| format!("{}: {}", name, e))?;
            if !res.status().is_success() {
                return Err(format!(
                    "{}: the release has no such file ({}): update aborted",
                    name,
                    res.status()
                ));
            }
            crate::util::body_capped(res, max)
                .await
                .map_err(|e| format!("{}: {}", name, e))
        }
    };
    let bytes = fetch("kanki-panel", UPDATE_MAX, 300).await?;
    let sig = String::from_utf8(fetch("kanki-panel.minisig", 4 << 10, 30).await?)
        .map_err(|_| "the signature is not text: update aborted".to_string())?;
    let v = crate::release::verify_update(&bytes, &sig)
        .map_err(|e| format!("signature check failed, update aborted: {}", e))?;
    // never back to an older program: the version is the signed one (a replayed old release is refused)
    let signed_ver = v
        .version()
        .ok_or("the signature names no version: update aborted")?;
    if newer(crate::VERSION, &signed_ver) {
        return Err(format!(
            "the release ({}) is older than this program ({}): not installed",
            signed_ver,
            crate::VERSION
        ));
    }
    let sum = fetch("kanki-panel.sha256", 1 << 10, 30).await?;
    let want = String::from_utf8_lossy(&sum)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase();
    if want.is_empty() || !crate::release::matches(&bytes, &want) {
        return Err("checksum mismatch, update aborted".into());
    }
    let path = crate::util::exe_path().map_err(|e| e.to_string())?;
    // the panel: its database as it is now stays beside it (a later version may change it on its first start)
    if std::env::args().nth(1).as_deref() != Some("node") {
        app.db
            .copy_to(&format!("{}/before-update.db", app.data_dir()))
            .map_err(|e| format!("the database could not be copied, update aborted: {}", e))?;
    }
    // writing the file and test-running it (up to 20 s) must not hold an async worker; only a signed file gets here
    tokio::task::spawn_blocking(move || crate::util::swap_program(&path, &bytes))
        .await
        .map_err(|e| e.to_string())??;
    // the agents that update from this panel check the same signature
    if let Err(e) = crate::release::save_own_signature(&sig) {
        eprintln!("update: {}", e);
    }
    crate::util::restart_siblings();
    restart_self();
    Ok(signed_ver)
}
