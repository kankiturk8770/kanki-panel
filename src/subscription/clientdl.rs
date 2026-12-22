//! 3.80: one-tap client downloads for the mini app and the subscription page. `GET /dl/<name>` answers `302 Found`
//! straight to the file of the client's latest official release (GitHub Releases API, one call per client every six
//! hours at most, 5 s timeout), so a tap starts the download instead of opening a releases page. When GitHub cannot be
//! reached (or names no matching file) the answer is a fixed official address, kept for ten minutes before asking again
//! (and cached by browsers for no longer than that). One request per client asks GitHub at a time; the others wait
//! for its answer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde_json::Value;

use crate::App;

/// How long a resolved file stays in memory, and how long a fallback does before GitHub is asked again
const TTL: Duration = Duration::from_secs(6 * 3600);
const RETRY: Duration = Duration::from_secs(600);
const TIMEOUT: Duration = Duration::from_secs(5);
/// The largest release answer read (GitHub's are ~30–200 KB)
const MAX_BODY: usize = 2 << 20;

/// One client on one system: its public name, the official repository, the fixed address used when GitHub is out of reach,
/// and its files in a release, best first: the name contains all of a rule's words and ends with the last
pub struct Client {
    pub name: &'static str,
    repo: &'static str,
    fallback: &'static str,
    files: &'static [&'static [&'static str]],
}

pub const CLIENTS: &[Client] = &[
    Client {
        name: "v2rayn-win",
        repo: "2dust/v2rayN",
        fallback: "https://github.com/2dust/v2rayN/releases/latest/download/v2rayN-windows-64.zip",
        files: &[
            &["v2rayn-windows-64.zip"],
            &["v2rayn-windows-64-selfcontained.zip"],
            &["windows-64", ".zip"],
            &["v2rayn-with-core.zip"],
        ],
    },
    Client {
        name: "v2rayn-mac",
        repo: "2dust/v2rayN",
        fallback: "https://github.com/2dust/v2rayN/releases/latest",
        files: &[
            &["v2rayn-macos-arm64.dmg"],
            &["macos", ".dmg"],
            &["macos", ".zip"],
        ],
    },
    Client {
        name: "v2rayn-linux",
        repo: "2dust/v2rayN",
        fallback: "https://github.com/2dust/v2rayN/releases/latest",
        files: &[&["v2rayn-linux-64.deb"], &["linux-64", ".zip"]],
    },
    Client {
        name: "v2rayng-apk",
        repo: "2dust/v2rayNG",
        fallback: "https://github.com/2dust/v2rayNG/releases/latest",
        files: &[&["universal", ".apk"], &["arm64-v8a", ".apk"], &[".apk"]],
    },
    Client {
        name: "hiddify-apk",
        repo: "hiddify/hiddify-app",
        fallback: "https://github.com/hiddify/hiddify-app/releases/latest",
        files: &[&["android", "universal.apk"], &["android", ".apk"]],
    },
    Client {
        name: "hiddify-win",
        repo: "hiddify/hiddify-app",
        fallback: "https://github.com/hiddify/hiddify-app/releases/latest",
        files: &[&["windows-setup", ".exe"], &["windows", ".exe"]],
    },
    Client {
        name: "hiddify-mac",
        repo: "hiddify/hiddify-app",
        fallback: "https://github.com/hiddify/hiddify-app/releases/latest",
        files: &[&["macos", ".dmg"], &["macos", ".pkg"]],
    },
    Client {
        name: "hiddify-linux",
        repo: "hiddify/hiddify-app",
        fallback: "https://github.com/hiddify/hiddify-app/releases/latest",
        files: &[&["linux-x64.appimage"], &["debian-x64.deb"]],
    },
    Client {
        name: "flclash-apk",
        repo: "chen08209/FlClash",
        fallback: "https://github.com/chen08209/FlClash/releases/latest",
        files: &[&["android-arm64", ".apk"], &["android", ".apk"]],
    },
    Client {
        name: "flclash-win",
        repo: "chen08209/FlClash",
        fallback: "https://github.com/chen08209/FlClash/releases/latest",
        files: &[&["windows-amd64-setup.exe"], &["windows", ".exe"]],
    },
    Client {
        name: "flclash-mac",
        repo: "chen08209/FlClash",
        fallback: "https://github.com/chen08209/FlClash/releases/latest",
        files: &[&["macos-arm64.dmg"], &["macos", ".dmg"]],
    },
    Client {
        name: "flclash-linux",
        repo: "chen08209/FlClash",
        fallback: "https://github.com/chen08209/FlClash/releases/latest",
        files: &[&["linux-amd64.appimage"], &["linux-amd64.deb"]],
    },
    Client {
        name: "amnezia-win",
        repo: "amnezia-vpn/amnezia-client",
        fallback: "https://github.com/amnezia-vpn/amnezia-client/releases/latest",
        files: &[&["windows", "x64", ".exe"], &["windows", ".exe"], &[".exe"]],
    },
    Client {
        name: "amnezia-apk",
        repo: "amnezia-vpn/amnezia-client",
        fallback: "https://play.google.com/store/apps/details?id=org.amnezia.vpn",
        files: &[
            &["android11", "arm64", ".apk"],
            &["android", "arm64", ".apk"],
            &["android", ".apk"],
            &[".apk"],
        ],
    },
    Client {
        name: "amnezia-mac",
        repo: "amnezia-vpn/amnezia-client",
        fallback: "https://github.com/amnezia-vpn/amnezia-client/releases/latest",
        files: &[&["macos", ".pkg"], &["macos", ".dmg"]],
    },
    Client {
        name: "amnezia-linux",
        repo: "amnezia-vpn/amnezia-client",
        fallback: "https://github.com/amnezia-vpn/amnezia-client/releases/latest",
        files: &[&["linux", ".run"], &["linux", ".tar"]],
    },
    Client {
        name: "amneziawg-win",
        repo: "amnezia-vpn/amneziawg-windows-client",
        fallback: "https://github.com/amnezia-vpn/amneziawg-windows-client/releases/latest",
        files: &[&["amd64", ".msi"], &[".msi"]],
    },
];

/// The names that were in links before 4.3 (`/dl/<name>`); all of them are under `/dl/app/` now
pub const OLD: [&str; 4] = ["v2rayn-win", "v2rayng-apk", "amnezia-win", "amnezia-apk"];

/// Is this path one of the app downloads (open on the subscription domain and the Iran relay)?
pub fn is_app(path: &str) -> bool {
    path.strip_prefix("/dl/app/")
        .is_some_and(|n| client(n).is_some())
        || path.strip_prefix("/dl/").is_some_and(|n| OLD.contains(&n))
}

pub fn client(name: &str) -> Option<&'static Client> {
    CLIENTS.iter().find(|c| c.name == name)
}

/// The file of a release (`assets[].{name, browser_download_url}`) this client downloads, best first; None when none
/// matches. Only `https://github.com/<repo>/releases/download/…` addresses are taken (never another host).
pub fn pick(name: &str, repo: &str, release: &Value) -> Option<String> {
    let assets = release.get("assets")?.as_array()?;
    let files: Vec<(String, String)> = assets
        .iter()
        .filter_map(|a| {
            let n = a.get("name")?.as_str()?.to_string();
            let u = a.get("browser_download_url")?.as_str()?.to_string();
            let ok = u.starts_with(&format!("https://github.com/{}/releases/download/", repo))
                && !u.contains("..")
                && u.len() <= 400
                && u[8..].bytes().all(|b| b.is_ascii_graphic());
            ok.then_some((n.to_ascii_lowercase(), u))
        })
        .collect();
    let rules = client(name)?.files;
    rules.iter().find_map(|need| {
        files
            .iter()
            .find(|(n, _)| {
                need.iter().enumerate().all(|(i, w)| {
                    if i == need.len() - 1 {
                        n.ends_with(w)
                    } else {
                        n.contains(w)
                    }
                }) && !n.contains("fdroid")
                    && !n.ends_with(".sha256")
                    && !n.ends_with(".sig")
            })
            .map(|(_, u)| u.clone())
    })
}

/// The address a client's download goes to, and whether it is the fixed one (GitHub not reached)
#[derive(Clone)]
struct Found {
    url: String,
    fallback: bool,
}

type Cache = Mutex<HashMap<&'static str, (Found, Instant)>>;

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached(name: &str) -> Option<Found> {
    let c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.get(name)
        .filter(|(_, until)| Instant::now() < *until)
        .map(|(f, _)| f.clone())
}

fn remember(name: &'static str, f: &Found, ttl: Duration) {
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.insert(name, (f.clone(), Instant::now() + ttl));
}

/// One lock per client: while one request asks GitHub, the others for the same client wait for its answer
fn flight(name: &'static str) -> Arc<tokio::sync::Mutex<()>> {
    static F: OnceLock<Mutex<HashMap<&'static str, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut m = F
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    m.entry(name).or_default().clone()
}

/// GitHub's latest release of a repository; Err with the reason (logged once by the caller)
async fn latest(http: &reqwest::Client, repo: &str) -> Result<Value, String> {
    // tests never touch the network: the fallback path is what they exercise
    if cfg!(test) {
        return Err("offline (test)".into());
    }
    let r = http
        .get(format!(
            "https://api.github.com/repos/{}/releases/latest",
            repo
        ))
        .header(header::USER_AGENT, "kanki-panel")
        .header(header::ACCEPT, "application/vnd.github+json")
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    let b = tokio::time::timeout(TIMEOUT, crate::util::body_capped(r, MAX_BODY))
        .await
        .map_err(|_| "answer too slow".to_string())??;
    serde_json::from_slice(&b).map_err(|e| e.to_string())
}

/// Where a client's download goes now: the cached file, else GitHub's latest release, else the fixed address
async fn resolve(http: &reqwest::Client, c: &'static Client) -> Found {
    if let Some(f) = cached(c.name) {
        return f;
    }
    let lock = flight(c.name);
    let _one = lock.lock().await;
    // another request may have asked GitHub while this one waited
    if let Some(f) = cached(c.name) {
        return f;
    }
    let fixed = Found {
        url: c.fallback.to_string(),
        fallback: true,
    };
    let f = match latest(http, c.repo)
        .await
        .map(|rel| pick(c.name, c.repo, &rel))
    {
        Ok(Some(url)) => {
            let f = Found {
                url,
                fallback: false,
            };
            remember(c.name, &f, TTL);
            return f;
        }
        Ok(None) => {
            eprintln!("client download {}: no matching file in the latest release; using the fixed address", c.name);
            fixed
        }
        Err(e) => {
            eprintln!(
                "client download {}: GitHub not reached ({}); using the fixed address",
                c.name, e
            );
            fixed
        }
    };
    remember(c.name, &f, RETRY);
    f
}

async fn download(app: Arc<App>, name: &str) -> Response {
    let Some(c) = client(name) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let to = resolve(&app.http, c).await;
    let mut r = StatusCode::FOUND.into_response();
    match header::HeaderValue::from_str(&to.url) {
        Ok(v) => {
            r.headers_mut().insert(header::LOCATION, v);
        }
        Err(_) => return (StatusCode::BAD_GATEWAY, "bad address").into_response(),
    }
    // the fixed address stands in only until GitHub answers again: browsers keep it no longer than this panel does
    let keep = if to.fallback {
        "public, max-age=600"
    } else {
        "public, max-age=3600"
    };
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static(keep),
    );
    r.headers_mut().insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    r
}

pub fn router() -> Router<Arc<App>> {
    let mut r = Router::new().route(
        "/dl/app/:name",
        get(
            |State(app): State<Arc<App>>, Path(name): Path<String>| async move {
                download(app, &name).await
            },
        ),
    );
    for name in OLD {
        r = r.route(
            &format!("/dl/{}", name),
            get(move |State(app): State<Arc<App>>| download(app, name)),
        );
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use serde_json::json;
    use tower::ServiceExt;

    fn rel(repo: &str, names: &[&str]) -> Value {
        json!({ "assets": names.iter().map(|n| json!({ "name": n, "browser_download_url": format!("https://github.com/{}/releases/download/9.9/{}", repo, n) })).collect::<Vec<_>>() })
    }

    /// each client takes its own file out of a real-shaped release and nothing else: the 64-bit Windows zip of
    /// v2rayN, the universal APK of v2rayNG, the x64 installer and the Android APK of AmneziaVPN; checksums, other
    /// hosts and other repositories are never taken
    #[test]
    fn each_client_takes_its_own_file_of_the_release() {
        let v2n = rel(
            "2dust/v2rayN",
            &[
                "v2rayN-linux-64.zip",
                "v2rayN-windows-64.zip.sha256",
                "v2rayN-windows-64.zip",
                "v2rayN-windows-arm64.zip",
            ],
        );
        assert_eq!(
            pick("v2rayn-win", "2dust/v2rayN", &v2n).as_deref(),
            Some("https://github.com/2dust/v2rayN/releases/download/9.9/v2rayN-windows-64.zip")
        );
        let v2n2 = rel(
            "2dust/v2rayN",
            &["v2rayN-linux-64.zip", "v2rayN-windows-64-SelfContained.zip"],
        );
        assert!(pick("v2rayn-win", "2dust/v2rayN", &v2n2)
            .unwrap()
            .ends_with("v2rayN-windows-64-SelfContained.zip"));
        let ng = rel(
            "2dust/v2rayNG",
            &[
                "v2rayNG_1.9_arm64-v8a.apk",
                "v2rayNG_1.9_universal.apk",
                "v2rayNG_1.9_x86.apk",
            ],
        );
        assert!(pick("v2rayng-apk", "2dust/v2rayNG", &ng)
            .unwrap()
            .ends_with("v2rayNG_1.9_universal.apk"));
        let am = rel(
            "amnezia-vpn/amnezia-client",
            &[
                "AmneziaVPN_4.8_linux_x64.tar",
                "AmneziaVPN_4.8_android9+_arm64-v8a.apk",
                "AmneziaVPN_4.8_windows_x64.exe",
                "AmneziaVPN_4.8_macos.pkg",
            ],
        );
        assert!(pick("amnezia-win", "amnezia-vpn/amnezia-client", &am)
            .unwrap()
            .ends_with("AmneziaVPN_4.8_windows_x64.exe"));
        assert!(pick("amnezia-apk", "amnezia-vpn/amnezia-client", &am)
            .unwrap()
            .ends_with("AmneziaVPN_4.8_android9+_arm64-v8a.apk"));
        // every client of today's releases (their names of 2026-12-22)
        let today: &[(&str, &[&str])] = &[
            (
                "amnezia-vpn/amneziawg-windows-client",
                &[
                    "amneziawg-amd64-3.1.0.msi",
                    "amneziawg-arm64-3.1.0.msi",
                    "amneziawg-x86-3.1.0.msi",
                ],
            ),
            (
                "2dust/v2rayN",
                &[
                    "v2rayN-linux-64.deb",
                    "v2rayN-linux-arm64.deb",
                    "v2rayN-macos-64.dmg",
                    "v2rayN-macos-arm64.dmg",
                    "v2rayN-windows-64-desktop.zip",
                    "v2rayN-windows-64.zip",
                ],
            ),
            (
                "2dust/v2rayNG",
                &[
                    "v2rayNG_2.3.15-fdroid_universal.apk",
                    "v2rayNG_2.3.15_arm64-v8a.apk",
                    "v2rayNG_2.3.15_universal.apk",
                ],
            ),
            (
                "hiddify/hiddify-app",
                &[
                    "Hiddify-Android-arm64.apk",
                    "Hiddify-Android-universal.apk",
                    "Hiddify-Linux-arm64.AppImage",
                    "Hiddify-Linux-x64.AppImage",
                    "Hiddify-Linux-x64.AppImage.tar.gz",
                    "Hiddify-MacOS.dmg",
                    "Hiddify-Windows-Setup-x64.exe",
                    "Hiddify-Windows-Setup-x64.Msix",
                ],
            ),
            (
                "chen08209/FlClash",
                &[
                    "FlClash-0.9.7-android-amd64.apk",
                    "FlClash-0.9.7-android-arm64.apk",
                    "FlClash-0.9.7-linux-amd64.AppImage",
                    "FlClash-0.9.7-macos-amd64.dmg",
                    "FlClash-0.9.7-macos-arm64.dmg",
                    "FlClash-0.9.7-windows-amd64-setup.exe",
                    "FlClash-0.9.7-windows-arm64-setup.exe",
                ],
            ),
            (
                "amnezia-vpn/amnezia-client",
                &[
                    "AmneziaVPN_5.1.1.10_android11+_arm64-v8a.apk",
                    "AmneziaVPN_5.1.1.10_android9-10_arm64-v8a.apk",
                    "AmneziaVPN_5.1.1.10_linux_x64.run",
                    "AmneziaVPN_5.1.1.10_macos_x64.pkg",
                    "AmneziaVPN_5.1.1.10_windows_x64.exe",
                ],
            ),
        ];
        let want = [
            ("amneziawg-win", "amneziawg-amd64-3.1.0.msi"),
            ("v2rayn-win", "v2rayN-windows-64.zip"),
            ("v2rayn-mac", "v2rayN-macos-arm64.dmg"),
            ("v2rayn-linux", "v2rayN-linux-64.deb"),
            ("v2rayng-apk", "v2rayNG_2.3.15_universal.apk"),
            ("hiddify-apk", "Hiddify-Android-universal.apk"),
            ("hiddify-win", "Hiddify-Windows-Setup-x64.exe"),
            ("hiddify-mac", "Hiddify-MacOS.dmg"),
            ("hiddify-linux", "Hiddify-Linux-x64.AppImage"),
            ("flclash-apk", "FlClash-0.9.7-android-arm64.apk"),
            ("flclash-win", "FlClash-0.9.7-windows-amd64-setup.exe"),
            ("flclash-mac", "FlClash-0.9.7-macos-arm64.dmg"),
            ("flclash-linux", "FlClash-0.9.7-linux-amd64.AppImage"),
            ("amnezia-win", "AmneziaVPN_5.1.1.10_windows_x64.exe"),
            (
                "amnezia-apk",
                "AmneziaVPN_5.1.1.10_android11+_arm64-v8a.apk",
            ),
            ("amnezia-mac", "AmneziaVPN_5.1.1.10_macos_x64.pkg"),
            ("amnezia-linux", "AmneziaVPN_5.1.1.10_linux_x64.run"),
        ];
        assert_eq!(want.len(), CLIENTS.len());
        for (name, file) in want {
            let repo = client(name).unwrap().repo;
            let files = today.iter().find(|x| x.0 == repo).unwrap().1;
            let got = pick(name, repo, &rel(repo, files)).unwrap();
            assert_eq!(got.rsplit('/').next(), Some(file), "{}", name);
        }
        // no matching file, a file on another host or of another repository, a broken answer → None
        assert_eq!(
            pick(
                "amnezia-apk",
                "amnezia-vpn/amnezia-client",
                &rel(
                    "amnezia-vpn/amnezia-client",
                    &["AmneziaVPN_4.8_windows_x64.exe"]
                )
            ),
            None
        );
        let evil = json!({ "assets": [{ "name": "v2rayN-windows-64.zip", "browser_download_url": "https://evil.example/v2rayN-windows-64.zip" },
            { "name": "v2rayN-windows-64.zip", "browser_download_url": "https://github.com/other/repo/releases/download/1/v2rayN-windows-64.zip" }] });
        assert_eq!(pick("v2rayn-win", "2dust/v2rayN", &evil), None);
        assert_eq!(
            pick(
                "v2rayn-win",
                "2dust/v2rayN",
                &json!({ "message": "rate limited" })
            ),
            None
        );
        assert_eq!(pick("nope", "2dust/v2rayN", &v2n), None);
    }

    /// `GET /dl/<client>` is a 302 with a Location on the official host of that client (GitHub unreachable in tests →
    /// the fixed address, kept in memory); an unknown client is 404 and never a redirect; the rate limit covers /dl/
    /// a request that waited for another one asking GitHub takes that answer and does not ask again
    #[tokio::test]
    async fn one_request_per_client_asks_github() {
        static T: Client = Client {
            name: "flight-test",
            repo: "example/none",
            fallback: "https://github.com/example/none/releases/latest",
            files: &[],
        };
        let lock = flight(T.name);
        let held = lock.lock().await;
        let waiter = tokio::spawn(async { resolve(&reqwest::Client::new(), &T).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !waiter.is_finished(),
            "the second request waits for the first"
        );
        let first = Found {
            url: "https://github.com/example/none/releases/download/v1/app.apk".into(),
            fallback: false,
        };
        remember(T.name, &first, TTL);
        drop(held);
        let got = waiter.await.unwrap();
        assert_eq!(
            (got.url.as_str(), got.fallback),
            (first.url.as_str(), false)
        );
    }

    #[tokio::test]
    async fn the_download_routes_redirect_to_the_official_file() {
        let app = crate::test_app();
        let want = [
            ("v2rayn-win", "https://github.com/2dust/v2rayN/"),
            ("v2rayng-apk", "https://github.com/2dust/v2rayNG/"),
            (
                "amnezia-win",
                "https://github.com/amnezia-vpn/amnezia-client/",
            ),
            (
                "amnezia-apk",
                "https://play.google.com/store/apps/details?id=org.amnezia.vpn",
            ),
        ];
        for ((name, host), dir) in want.iter().flat_map(|w| [(*w, "/dl/"), (*w, "/dl/app/")]) {
            let r = crate::api::master_router(app.clone())
                .oneshot(
                    Request::get(format!("{}{}", dir, name))
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::FOUND, "{}", name);
            let loc = r.headers()[header::LOCATION].to_str().unwrap();
            assert!(loc.starts_with(host), "{} -> {}", name, loc);
            assert!(cached(name).is_some(), "{} is remembered", name);
            // the fixed address is kept by browsers only as long as the panel keeps it
            assert_eq!(
                r.headers()[header::CACHE_CONTROL],
                "public, max-age=600",
                "{}",
                name
            );
        }
        let r = crate::api::master_router(app.clone())
            .oneshot(
                Request::get("/dl/evil-app")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(r.headers().get(header::LOCATION).is_none() && r.status() != StatusCode::FOUND);
        assert_eq!(
            crate::limit::public_path_limit("/dl/v2rayn-win").map(|x| x.0),
            Some("dl")
        );
        // reachable through the subscription domain and the Iran relay
        assert!(
            crate::subiran::allowed_path("/dl/amnezia-apk")
                && crate::subiran::allowed_path("/dl/app/hiddify-win")
                && !crate::subiran::allowed_path("/dl/app/kanki-panel")
                && !crate::subiran::allowed_path("/dl/kanki-panel")
        );
    }
}
