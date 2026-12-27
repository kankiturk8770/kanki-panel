//! The admin page as the browser gets it: its files, compressed once, and the headers of every answer
use super::*;

/// The page files compressed once, for the browsers that take it
pub(super) fn gzip(b: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let _ = e.write_all(b);
    e.finish().unwrap_or_default()
}

/// The panel's look: the shell, then the parts every page is built of, then what one page has alone
pub const PANEL_CSS: &str = concat!(
    include_str!("../../../assets/panel/css/1-base.css"),
    include_str!("../../../assets/panel/css/2-parts.css"),
    include_str!("../../../assets/panel/css/3-pages.css"),
);

/// The panel's script: the parts in assets/panel/js, joined in the order of their numbers into one file
/// (each part is a slice of the one script, so a function of a later part may use one of an earlier part)
pub const PANEL_JS: &str = concat!(
    include_str!("../../../assets/panel/js/01-tiers.js"),
    include_str!("../../../assets/panel/js/02-components.js"),
    include_str!("../../../assets/panel/js/02-controls.js"),
    include_str!("../../../assets/panel/js/03-xray-inbound.js"),
    include_str!("../../../assets/panel/js/03-xray.js"),
    include_str!("../../../assets/panel/js/04-dashboard.js"),
    include_str!("../../../assets/panel/js/04-net-chart.js"),
    include_str!("../../../assets/panel/js/05-firewall.js"),
    include_str!("../../../assets/panel/js/06-logs.js"),
    include_str!("../../../assets/panel/js/07-cores.js"),
    include_str!("../../../assets/panel/js/08-translations.js"),
    include_str!("../../../assets/panel/js/09-base-login-shell.js"),
    include_str!("../../../assets/panel/js/10-backup.js"),
    include_str!("../../../assets/panel/js/10-security.js"),
    include_str!("../../../assets/panel/js/10-settings.js"),
    include_str!("../../../assets/panel/js/10-trials.js"),
    include_str!("../../../assets/panel/js/10-user-form.js"),
    include_str!("../../../assets/panel/js/10-user-sheet.js"),
    include_str!("../../../assets/panel/js/10-users.js"),
    include_str!("../../../assets/panel/js/11-bots.js"),
    include_str!("../../../assets/panel/js/11-traffic.js"),
    include_str!("../../../assets/panel/js/12-tunnel-map.js"),
    include_str!("../../../assets/panel/js/12-tunnel-window.js"),
    include_str!("../../../assets/panel/js/12-tunnels.js"),
    include_str!("../../../assets/panel/js/13-menu.js"),
    include_str!("../../../assets/panel/js/14-server-window.js"),
    include_str!("../../../assets/panel/js/14-servers.js"),
    include_str!("../../../assets/panel/js/14-update-all.js"),
    include_str!("../../../assets/panel/js/15-xray-options.js"),
    include_str!("../../../assets/panel/js/16-vpn-services.js"),
    include_str!("../../../assets/panel/js/17-removals.js"),
    include_str!("../../../assets/panel/js/17-shell.js"),
    // the start code stays last
    include_str!("../../../assets/panel/js/18-start.js")
);

/// The gzipped copy when the browser takes gzip, else the plain one
pub(super) fn maybe_gzip(
    h: &HeaderMap,
    plain: &'static [u8],
    gz: &'static [u8],
    ctype: &'static str,
    cache: &'static str,
    deny_frame: bool,
) -> Response {
    let takes = h
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.contains("gzip"))
        .unwrap_or(false);
    let mut r = if takes && !gz.is_empty() {
        ([(header::CONTENT_ENCODING, "gzip")], gz).into_response()
    } else {
        plain.into_response()
    };
    let hs = r.headers_mut();
    hs.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(ctype),
    );
    hs.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static(cache),
    );
    hs.insert(
        header::VARY,
        header::HeaderValue::from_static("Accept-Encoding"),
    );
    if deny_frame {
        hs.insert(
            header::X_FRAME_OPTIONS,
            header::HeaderValue::from_static("DENY"),
        );
    }
    r
}

pub(super) fn admin_page() -> &'static str {
    static PAGE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PAGE.get_or_init(|| {
        versioned(
            include_str!("../../../assets/panel/index.html"),
            crate::VERSION,
        )
    })
}

pub(super) fn versioned(html: &str, v: &str) -> String {
    let mut out = String::with_capacity(html.len() + 512);
    let mut rest = html;
    // the next src="/assets/… or href="/assets/…
    let next = |r: &str| {
        [
            r.find("src=\"/assets/").map(|i| (i, 5)),
            r.find("href=\"/assets/").map(|i| (i, 6)),
        ]
        .into_iter()
        .flatten()
        .min()
    };
    while let Some((i, skip)) = next(rest) {
        let (head, tail) = rest.split_at(i);
        out.push_str(head);
        let end = tail[skip..]
            .find('"')
            .map(|e| e + skip)
            .unwrap_or(tail.len());
        out.push_str(&tail[..end]);
        if !tail[..end].contains('?') {
            out.push_str("?v=");
            out.push_str(v);
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// The admin page's Content-Security-Policy (3.68): only this panel's own script, styles, fonts and API; no
/// frames, plugins or other origins. (The panel's markup still has inline handlers, hence 'unsafe-inline'.)
pub const ADMIN_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'";

/// The browser's subscription page (`assets/sub/sub.html`): its own inline script and styles, its own font, logo and QR
/// image; nothing from elsewhere, never framed
pub const SUB_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'";

/// Every SVG answer (QR codes) is a sandboxed document: a script inside one can never run on the panel's origin
pub const SVG_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// Headers every answer of the panel gets (3.68): the CSP of the admin page and of SVG images, nosniff, and
/// `no-store` on every subscription answer that did not set its own caching
pub(super) async fn security_headers(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = req.uri().path().to_string();
    let mut r = next.run(req).await;
    let svg = r
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.starts_with("image/svg"))
        .unwrap_or(false);
    let h = r.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    if svg {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            header::HeaderValue::from_static(SVG_CSP),
        );
    } else if path == "/admin" {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            header::HeaderValue::from_static(ADMIN_CSP),
        );
        h.insert(
            header::X_FRAME_OPTIONS,
            header::HeaderValue::from_static("DENY"),
        );
    }
    if path.starts_with("/sub/") && !h.contains_key(header::CACHE_CONTROL) {
        h.insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
    }
    r
}
