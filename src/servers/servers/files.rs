//! What a server downloads from the panel: the installer, the program and their sums
use super::*;

/// failed download attempts per address: (count, start of the window)
pub(super) fn dl_fails() -> &'static std::sync::Mutex<HashMap<String, (u32, i64)>> {
    static F: std::sync::OnceLock<std::sync::Mutex<HashMap<String, (u32, i64)>>> =
        std::sync::OnceLock::new();
    F.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// wrong tokens one address may send in `DL_WINDOW` seconds before it is refused for the rest of it
pub(super) const DL_MAX_FAILS: u32 = 10;

pub(super) const DL_WINDOW: i64 = 600;

/// 3.85: who may download the panel's program for a new server. The token comes in headers (`X-Kanki-Token`,
/// `X-Kanki-Id`), never in the URL (URLs are logged by every proxy on the way): a join token of a server being
/// installed, the panel's join token, or an agent token of a server that never signed its downloads (one that
/// did signs them from then on: its plain token opens nothing). Wrong tokens are counted per address.
#[allow(clippy::result_large_err)] // the error is the ready axum answer
pub(super) fn dl_ok(app: &App, h: &HeaderMap) -> Result<(), Response> {
    let ip = crate::util::client_ip(h);
    let t = now();
    {
        let mut f = dl_fails().lock().unwrap_or_else(|e| e.into_inner());
        f.retain(|_, (_, at)| t - *at < DL_WINDOW);
        if f.get(&ip).is_some_and(|(n, _)| *n >= DL_MAX_FAILS) {
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                "too many wrong tokens: try again later",
            )
                .into_response());
        }
    }
    let hv = |k: &str| {
        h.get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let (id, token) = (hv("x-kanki-id"), hv("x-kanki-token"));
    if dl_token_ok(app, &id, &token) {
        return Ok(());
    }
    let mut f = dl_fails().lock().unwrap_or_else(|e| e.into_inner());
    let e = f.entry(ip).or_insert((0, t));
    e.0 += 1;
    Err((StatusCode::FORBIDDEN, "not allowed").into_response())
}

pub(super) fn dl_token_ok(app: &App, id: &str, t: &str) -> bool {
    if t.len() < 20 || t.len() > 200 {
        return false;
    }
    if !id.is_empty()
        && tp::servers(app)
            .into_iter()
            .any(|s| s.id == id && !s.signed_dl && crate::util::ct_eq(t, &s.token))
    {
        return true;
    }
    join_server(app, t).is_some()
}

pub(super) async fn dl_script() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/x-shellscript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        INSTALL_SH,
    )
        .into_response()
}

/// The panel's own program for a server being installed (GitHub may be filtered there).
/// ?id=&t=&arch= (the agent token, or a join token)
pub(super) async fn dl_bin(
    State(app): St,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = dl_ok(&app, &h) {
        return r;
    }
    // 3.68: only the two CPU names the installer sends (and only this server's own)
    let arch = q.get("arch").map(|a| a.as_str()).unwrap_or("");
    if !matches!(arch, "x86_64" | "aarch64" | "amd64" | "arm64") {
        return (StatusCode::BAD_REQUEST, "arch: amd64 or arm64").into_response();
    }
    let norm = match arch {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        a => a,
    };
    if norm != std::env::consts::ARCH {
        return (
            StatusCode::CONFLICT,
            "another CPU type: download from GitHub",
        )
            .into_response();
    }
    // sent from the file in pieces, not read whole for every download
    let file = match crate::util::exe_path() {
        Ok(p) => tokio::fs::File::open(p).await.ok(),
        Err(_) => None,
    };
    let Some(file) = file else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "no binary").into_response();
    };
    let Ok(size) = file.metadata().await.map(|m| m.len()) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "no binary").into_response();
    };
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
        ],
        crate::apps::file_body(file),
    )
        .into_response()
}

/// The SHA-256 of the panel's own program, kept while the file stays the same (size and change time)
pub(super) fn own_sum() -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    static CACHE: std::sync::Mutex<Option<((u64, std::time::SystemTime), String)>> =
        std::sync::Mutex::new(None);
    let p = crate::util::exe_path().ok()?;
    let mut f = std::fs::File::open(p).ok()?;
    let m = f.metadata().ok()?;
    let stamp = (m.len(), m.modified().ok()?);
    if let Some((s, sum)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *s == stamp {
            return Some(sum.clone());
        }
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let sum = hex::encode(h.finalize());
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((stamp, sum.clone()));
    Some(sum)
}

pub(super) async fn dl_sum(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = dl_ok(&app, &h) {
        return r;
    }
    match tokio::task::spawn_blocking(own_sum).await.ok().flatten() {
        Some(s) => format!("{}  kanki-panel\n", s).into_response(),
        None => (StatusCode::INTERNAL_SERVER_ERROR, "no binary").into_response(),
    }
}

/// 3.69: the release signature of the program this panel runs (the installer keeps it for the agents)
pub(super) async fn dl_sig(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = dl_ok(&app, &h) {
        return r;
    }
    // only a signature of the very program served at /dl (the file is read and checked off the async workers)
    match tokio::task::spawn_blocking(crate::release::own_signature).await {
        Ok(Some(s)) => ([(header::CONTENT_TYPE, "text/plain")], s).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "no signature").into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}
