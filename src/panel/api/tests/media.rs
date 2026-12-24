use axum::http::{Request, StatusCode};
use tower::ServiceExt;

async fn get(
    app: &std::sync::Arc<crate::App>,
    path: &str,
    hs: &[(&str, &str)],
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    // (an address of its own: the limit of a page is counted an address, and other tests ask at the same time)
    let mut r = Request::get(path).header("x-forwarded-for", "203.0.113.77");
    for (k, v) in hs {
        r = r.header(*k, *v);
    }
    let res = super::master_router(app.clone())
        .oneshot(r.body(axum::body::Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = res.into_parts();
    (
        parts.status,
        parts.headers,
        axum::body::to_bytes(body, 4 << 20).await.unwrap().to_vec(),
    )
}

const LOGO: &[u8] = include_bytes!("../../../../assets/sub/kanki-logo.webp");

/// The width and height in a WebP's first chunk (lossy VP8, lossless VP8L or extended VP8X)
fn webp_size(f: &[u8]) -> Option<(u32, u32)> {
    let le = |b: &[u8]| b.iter().rev().fold(0u32, |a, x| (a << 8) | *x as u32);
    match f.get(12..16)? {
        b"VP8 " => Some((le(f.get(26..28)?) & 0x3fff, le(f.get(28..30)?) & 0x3fff)),
        b"VP8L" => {
            let b = le(f.get(21..25)?);
            Some(((b & 0x3fff) + 1, ((b >> 14) & 0x3fff) + 1))
        }
        b"VP8X" => Some((le(f.get(24..27)?) + 1, le(f.get(27..30)?) + 1)),
        _ => None,
    }
}

/// The K shield comes out of the binary with its type and a week of immutable cache; 4.2: no music, effects script or
/// video is in the program any more
#[tokio::test]
async fn the_logo_is_the_only_media() {
    let app = crate::test_app();
    let (st, h, b) = get(&app, "/assets/kanki-logo.webp", &[]).await;
    assert_eq!((st, b.as_slice()), (StatusCode::OK, LOGO));
    assert_eq!(h["content-type"], "image/webp");
    assert_eq!(h["cache-control"], "public, max-age=604800, immutable");
    assert!(LOGO.len() <= 40 * 1024, "{}", LOGO.len());
    assert!(&LOGO[..4] == b"RIFF" && &LOGO[8..12] == b"WEBP");
    assert_eq!(webp_size(LOGO), Some((256, 256)));
    for gone in [
        "/assets/kanki-ambient.mp3",
        "/assets/kanki-fx.js",
        "/assets/kanki-logo.mp4",
    ] {
        let (st, _, _) = get(&app, gone, &[]).await;
        assert_ne!(st, StatusCode::OK, "{}", gone);
    }
    for (name, html) in [
        (
            "miniapp",
            include_str!("../../../../assets/bot/miniapp.html"),
        ),
        ("sub", include_str!("../../../../assets/sub/sub.html")),
        (
            "app-page",
            include_str!("../../../../assets/sub/app-page.html"),
        ),
    ] {
        for x in ["<audio", "<video", "AudioContext", ".mp3", "kanki-fx"] {
            assert!(!html.contains(x), "{} has {}", name, x);
        }
    }
}

/// The mini app and the browser's account page are sent with a CSP that lets in their own images and nothing from
/// elsewhere; both say «KANKI VPN», never «KANKI PING»
#[tokio::test]
async fn the_pages_take_their_own_media_and_say_kanki_vpn() {
    let app = crate::test_app();
    for csp in [super::SUB_CSP, crate::miniapp::MINIAPP_CSP] {
        assert!(
            csp.contains("img-src 'self'")
                && csp.contains("default-src 'self'")
                && csp.contains("object-src 'none'"),
            "{}",
            csp
        );
        assert!(!csp.contains('*') && !csp.contains("http:"), "{}", csp);
        // neither page may play anything: refused, or not allowed by its own list
        assert!(
            csp.contains("media-src 'none'") || !csp.contains("media-src"),
            "{}",
            csp
        );
    }
    let (st, h, b) = get(&app, "/tg/", &[]).await;
    assert_eq!(
        (st, h["content-security-policy"].to_str().unwrap()),
        (StatusCode::OK, crate::miniapp::MINIAPP_CSP)
    );
    let mini = String::from_utf8(b).unwrap();
    assert!(
        mini.contains("KANKI <span>VPN</span>")
            && mini.contains("<img src=\"/assets/kanki-logo.webp\"")
    );
    let u = app
        .db
        .create_user("vpn1", 10.0, 30, 1, "xray,hy2", "", "", 0)
        .unwrap();
    let path = format!("/sub/h/{}", crate::sublink::hash_of(&app, &u));
    let (st, h, b) = get(
        &app,
        &path,
        &[("user-agent", "Mozilla/5.0 (Linux; Android 14)")],
    )
    .await;
    assert_eq!(
        (st, h["content-security-policy"].to_str().unwrap()),
        (StatusCode::OK, super::SUB_CSP)
    );
    let page = String::from_utf8(b).unwrap();
    assert!(page.contains("<img src=\"/assets/kanki-logo.webp\"") && !page.contains("{{V}}"));
    for (name, html) in [
        ("miniapp", mini.as_str()),
        ("sub", page.as_str()),
        (
            "miniapp.html",
            include_str!("../../../../assets/bot/miniapp.html"),
        ),
        ("sub.html", include_str!("../../../../assets/sub/sub.html")),
    ] {
        assert!(
            !html.to_ascii_uppercase().contains("KANKI PING") && html.contains("KANKI"),
            "{}",
            name
        );
        // 3.80: the static emblem only — no video loop, no poster, no coloured balls anywhere
        assert!(
            !html.contains("kanki-logo.mp4")
                && !html.contains("kanki-logo-poster")
                && !html.contains("<video"),
            "{}",
            name
        );
        for ball in ["🔵", "🟣", "🟡"] {
            assert!(!html.contains(ball), "{} {}", name, ball);
        }
    }
    // the copy-all button fetches the plain list; every download goes through /dl/ or an official store
    let tpl = include_str!("../../../../assets/sub/sub.html");
    assert!(!tpl.contains("github.com"));
    assert!(tpl.contains("BASE+'/v2all'") && tpl.matches("'/dl/app/").count() > 12);
    // (every one of them is there)
    for x in tpl.split("'/dl/app/").skip(1) {
        let name = x.split('\'').next().unwrap_or("");
        assert!(crate::clientdl::client(name).is_some(), "{}", name);
    }
    // the mini app's downloads are the panel's own too, or an official store
    let mini = include_str!("../../../../assets/bot/miniapp.js");
    assert!(!mini.contains("github.com"));
    for x in mini.split("'/dl/").skip(1) {
        let name = x.split('\'').next().unwrap_or("");
        let app = name.strip_prefix("app/").unwrap_or("");
        assert!(crate::clientdl::client(app).is_some(), "{}", name);
    }
}
