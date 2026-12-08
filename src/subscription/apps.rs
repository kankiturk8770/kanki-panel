//! The Kanki app's install files (APK), uploaded in the panel: one per phone type (arm64, armv7,
//! universal). Customers download them from their subscription page and the bot sends them as a
//! file, so nobody needs GitHub (private) or another download site.
//!
//! The files are kept in `<DATA_DIR>/apps/<abi>.apk`; a new upload of the same type replaces the old
//! one. Downloads go through `/sub/<code>/app/<abi>`, so only subscribers get them and the Iran
//! subscription server and the separate subscription domain pass them like the rest of the page.
use crate::api::err;
use crate::guard;
use crate::App;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

type St = State<Arc<App>>;

const KEY: &str = "app_files";
/// a bigger file is not an app (and the bot could not send it anyway)
const MAX: usize = 200 * 1024 * 1024;
/// phone types, in the order they are shown (the one most phones need first)
const ABIS: &[&str] = &["arm64-v8a", "armeabi-v7a", "universal", "x86_64", "windows"];
/// Telegram bots may upload files up to 50 MB
pub const TG_MAX: u64 = 50 * 1000 * 1000;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct AppFile {
    pub abi: String,
    pub version: String,
    pub size: u64,
    pub sha256: String,
    /// when it was uploaded
    pub at: i64,
    /// Telegram's id of the file once the bot sent it (sent again by id, without uploading)
    pub tg: String,
    /// 3.48: sent to the bot by an admin; it lives only in Telegram (no copy on this server, no /dl link)
    pub tg_only: bool,
    /// the file's own name when it came through the bot
    pub name: String,
}

impl AppFile {
    /// "KankiVPN-1.15.1-arm64.apk"
    pub fn file_name(&self) -> String {
        // cleaned again: a name saved before 3.85 may still carry a quote (it would end the header's filename)
        let own = clean_name(&self.name);
        if !own.is_empty() {
            return own;
        }
        let v = if self.version.is_empty() {
            String::new()
        } else {
            format!("-{}", self.version)
        };
        let ext = if self.abi == "windows" { "exe" } else { "apk" };
        format!("KankiVPN{}-{}.{}", v, short(&self.abi), ext)
    }

    /// "Kanki VPN 1.15.1 · arm64"
    pub fn label(&self) -> String {
        let v = if self.version.is_empty() {
            String::new()
        } else {
            format!(" {}", self.version)
        };
        format!("Kanki VPN{} · {}", v, short(&self.abi))
    }
}

fn short(abi: &str) -> &str {
    match abi {
        "arm64-v8a" => "arm64",
        "armeabi-v7a" => "armv7",
        "windows" => "Windows",
        x => x,
    }
}

/// Which phones a file is for, in Persian (title, who should take it).
pub fn title(abi: &str) -> (&'static str, &'static str) {
    match abi {
        "arm64-v8a" => (
            "گوشی‌های جدید (64 بیتی)",
            "بیشتر گوشی‌های امروزی؛ اگر مطمئن نیستی همین را بگیر",
        ),
        "armeabi-v7a" => (
            "گوشی‌های قدیمی (32 بیتی)",
            "اگر نسخه‌ی 64 بیتی نصب نشد، این را بگیر",
        ),
        "universal" => ("همه‌ی گوشی‌ها", "روی هر گوشی نصب می‌شود، فقط حجمش بیشتر است"),
        "windows" => ("ویندوز", "برای کامپیوتر ویندوزی (10 و 11)"),
        _ => (
            "گوشی‌ها و شبیه‌سازهای x86",
            "برای شبیه‌ساز اندروید روی کامپیوتر",
        ),
    }
}

/// The phone type in an APK's file name ("app-arm64-v8a-release.apk" -> arm64-v8a).
pub fn abi_of(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    if n.contains("arm64") || n.contains("aarch64") || n.contains("v8a") {
        Some("arm64-v8a")
    } else if n.contains("armeabi")
        || n.contains("armv7")
        || n.contains("arm7")
        || n.contains("v7a")
    {
        Some("armeabi-v7a")
    } else if n.contains("x86_64") || n.contains("x64") {
        Some("x86_64")
    } else if n.contains("universal") {
        Some("universal")
    } else {
        None
    }
}

/// The version in a file name ("KankiVPN-1.15.1-arm64.apk" -> "1.15.1"), or "".
pub fn version_of(name: &str) -> String {
    let b = name.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit()
            && (i == 0 || !b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'v' || b[i - 1] == b'V')
        {
            let mut j = i;
            let mut dots = 0;
            while j < b.len()
                && (b[j].is_ascii_digit()
                    || (b[j] == b'.' && j + 1 < b.len() && b[j + 1].is_ascii_digit()))
            {
                if b[j] == b'.' {
                    dots += 1;
                }
                j += 1;
            }
            if dots >= 1 {
                return name[i..j].to_string();
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    String::new()
}

/// A file name fit for a Content-Disposition header and a Telegram caption: no control characters, no path, no
/// quote, at most 80 characters
fn clean_name(n: &str) -> String {
    n.chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '"'))
        .take(80)
        .collect::<String>()
        .trim()
        .to_string()
}

/// The extension of the Windows file, lower case, when it is one it may have: an installer (.exe) or a zip
fn windows_ext(name: &str) -> Option<&'static str> {
    match name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("exe") => Some("exe"),
        Some("zip") => Some("zip"),
        _ => None,
    }
}

/// The Windows file is what its name says: a PE program (`MZ`) for .exe, a zip (`PK\x03\x04`) for .zip
fn looks_like_windows(b: &[u8], ext: &str) -> bool {
    b.len() > 64 * 1024
        && match ext {
            "exe" => b.starts_with(b"MZ"),
            "zip" => b.starts_with(b"PK\x03\x04"),
            _ => false,
        }
}

/// The type a file of `abi` is sent as: an Android app, or (Windows) plain bytes a browser never opens itself
pub fn mime(abi: &str) -> &'static str {
    if abi == "windows" {
        "application/octet-stream"
    } else {
        "application/vnd.android.package-archive"
    }
}

/// Held across every read-change-write of the list (an upload, the bot's file, an edit, a removal)
fn files_edit() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn clean_version(v: &str) -> String {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .take(24)
        .collect()
}

/// Looks like an Android app: a zip with an AndroidManifest.xml in it.
fn looks_like_apk(b: &[u8]) -> bool {
    b.len() > 64 * 1024
        && b.starts_with(b"PK\x03\x04")
        && b.windows(19).any(|w| w == b"AndroidManifest.xml")
}

fn dir(app: &App) -> String {
    format!("{}/apps", app.data_dir())
}

fn path(app: &App, abi: &str) -> String {
    format!("{}/{}.apk", dir(app), abi)
}

/// The uploaded files whose file is there, the one most phones need first.
pub fn list(app: &App) -> Vec<AppFile> {
    let mut v: Vec<AppFile> = serde_json::from_str(&app.db.get(KEY)).unwrap_or_default();
    v.retain(|f| {
        ABIS.contains(&f.abi.as_str())
            && ((f.tg_only && !f.tg.is_empty())
                || std::path::Path::new(&path(app, &f.abi)).exists())
    });
    v.sort_by_key(|f| ABIS.iter().position(|a| *a == f.abi).unwrap_or(99));
    v
}

fn save(app: &App, v: &[AppFile]) {
    app.db.set(
        KEY,
        &serde_json::to_string(v).unwrap_or_else(|_| "[]".into()),
    );
}

pub fn get_file(app: &App, abi: &str) -> Option<AppFile> {
    list(app).into_iter().find(|f| f.abi == abi)
}

/// The bot sent this file once: Telegram's id is kept to send it again without uploading.
pub fn set_tg(app: &App, abi: &str, file_id: &str) {
    let _g = files_edit();
    let mut v = list(app);
    if let Some(f) = v.iter_mut().find(|f| f.abi == abi) {
        f.tg = file_id.to_string();
        save(app, &v);
    }
}

/// The Android files (phones), without the Windows one
pub fn phones(app: &App) -> Vec<AppFile> {
    list(app)
        .into_iter()
        .filter(|f| f.abi != "windows")
        .collect()
}

/// An app file sent to the bot by an admin: kept by Telegram's id only, in place of the one of its type (the old
/// file of the same type, a server copy too, goes)
pub fn put_tg(
    app: &App,
    abi: &str,
    file_id: &str,
    name: &str,
    size: u64,
) -> Result<AppFile, String> {
    if !ABIS.contains(&abi) || file_id.is_empty() {
        return Err("unknown file type".into());
    }
    if abi == "windows" && windows_ext(name).is_none() {
        return Err("the Windows file is an .exe or a .zip".into());
    }
    let _g = files_edit();
    crate::sys::remove(std::path::Path::new(&path(app, abi)));
    let f = AppFile {
        abi: abi.to_string(),
        version: clean_version(&version_of(name)),
        size,
        sha256: String::new(),
        at: crate::util::now(),
        tg: file_id.to_string(),
        tg_only: true,
        name: clean_name(name),
    };
    let mut v: Vec<AppFile> = serde_json::from_str(&app.db.get(KEY)).unwrap_or_default();
    v.retain(|x| x.abi != abi);
    v.push(f.clone());
    save(app, &v);
    Ok(f)
}

/// Removes the app file of one type (from the list, and its server copy)
pub fn drop_type(app: &App, abi: &str) {
    let _g = files_edit();
    crate::sys::remove(std::path::Path::new(&path(app, abi)));
    let mut v: Vec<AppFile> = serde_json::from_str(&app.db.get(KEY)).unwrap_or_default();
    v.retain(|x| x.abi != abi);
    save(app, &v);
}

pub async fn read(app: &App, abi: &str) -> Option<Vec<u8>> {
    tokio::fs::read(path(app, abi)).await.ok()
}

/// For the subscription page: each file with its download address for this subscriber.
pub fn sub_info(app: &App, code: &str) -> Value {
    // a file that lives only in Telegram has no download address here
    json!(list(app)
        .iter()
        .filter(|f| !f.tg_only)
        .map(|f| {
            let (t, hint) = title(&f.abi);
            json!({ "abi": f.abi, "short": short(&f.abi), "title": t, "hint": hint, "version": f.version, "size": f.size,
                    "name": f.file_name(), "url": format!("/sub/{}/app/{}", code, f.abi) })
        })
        .collect::<Vec<_>>())
}

// ------------------------------------------------------------------ panel API

fn info(f: &AppFile) -> Value {
    let (t, hint) = title(&f.abi);
    json!({ "abi": f.abi, "short": short(&f.abi), "title": t, "hint": hint, "version": f.version, "size": f.size,
            "sha256": f.sha256, "at": f.at, "name": f.file_name(), "label": f.label(), "bot": f.size <= TG_MAX })
}

async fn get_list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    Json(json!({ "files": list(&app).iter().map(info).collect::<Vec<_>>() })).into_response()
}

/// POST /api/apps?name=<file name>&abi=<type, or empty = from the name>&version=<or empty = from the name>
async fn upload(
    State(app): St,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    guard!(app, h, "settings");
    let name = q.get("name").cloned().unwrap_or_default();
    let abi = match q.get("abi").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(a) => match ABIS.iter().find(|x| **x == a) {
            Some(x) => *x,
            None => return err(StatusCode::BAD_REQUEST, "unknown phone type"),
        },
        None => match abi_of(&name) {
            Some(a) => a,
            None => {
                return err(
                    StatusCode::BAD_REQUEST,
                    "choose the phone type of this file (arm64, armv7 or universal)",
                )
            }
        },
    };
    // the Windows file keeps its own name (an installer or a zip, as uploaded); an Android one is named by its type
    let own_name = if abi == "windows" {
        let Some(ext) = windows_ext(&name) else {
            return err(
                StatusCode::BAD_REQUEST,
                "the Windows file is an .exe or a .zip",
            );
        };
        if !looks_like_windows(&body, ext) {
            return err(
                StatusCode::BAD_REQUEST,
                &format!("this is not a Windows .{} file", ext),
            );
        }
        clean_name(&name)
    } else {
        if !looks_like_apk(&body) {
            return err(StatusCode::BAD_REQUEST, "this is not an Android app (.apk)");
        }
        String::new()
    };
    let version = clean_version(
        q.get("version")
            .map(|s| s.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&version_of(&name)),
    );
    // hashing up to 200 MB takes a moment: not on an async worker
    let b = body.clone();
    let sum = match tokio::task::spawn_blocking(move || {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(&b))
    })
    .await
    {
        Ok(h) => h,
        Err(e) => {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("cannot read the file: {}", e),
            )
        }
    };
    if let Err(e) = tokio::fs::create_dir_all(dir(&app)).await {
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("cannot save the file: {}", e),
        );
    }
    let dst = path(&app, abi);
    // a name of its own, so two uploads of one phone type at once do not write into one file
    let tmp = format!("{}.{}.part", dst, crate::util::rand_token(8).to_lowercase());
    let written = async {
        use tokio::io::AsyncWriteExt;
        let mut f = tokio::fs::File::create(&tmp).await?;
        f.write_all(&body).await?;
        f.sync_all().await
    }
    .await;
    if let Err(e) = written {
        crate::sys::remove(std::path::Path::new(&tmp));
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("cannot save the file: {}", e),
        );
    }
    let f = AppFile {
        abi: abi.into(),
        version,
        size: body.len() as u64,
        sha256: sum,
        at: crate::util::now(),
        tg: String::new(),
        name: own_name,
        ..Default::default()
    };
    // the file and its line in the list change together: two uploads of one type never leave the list naming the
    // other's file
    let _g = files_edit();
    if let Err(e) = std::fs::rename(&tmp, &dst) {
        crate::sys::remove(std::path::Path::new(&tmp));
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("cannot save the file: {}", e),
        );
    }
    let mut v = list(&app);
    v.retain(|x| x.abi != abi);
    v.push(f.clone());
    save(&app, &v);
    Json(json!({ "ok": true, "file": info(&f) })).into_response()
}

/// PUT /api/apps/:abi { version }
async fn edit(
    State(app): St,
    h: HeaderMap,
    Path(abi): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "settings");
    let _g = files_edit();
    let mut v = list(&app);
    let Some(f) = v.iter_mut().find(|f| f.abi == abi) else {
        return err(StatusCode::NOT_FOUND, "no such file");
    };
    if let Some(ver) = b["version"].as_str() {
        f.version = clean_version(ver);
    }
    save(&app, &v);
    Json(json!({ "ok": true })).into_response()
}

async fn remove(State(app): St, h: HeaderMap, Path(abi): Path<String>) -> Response {
    guard!(app, h, "settings");
    if !ABIS.contains(&abi.as_str()) {
        return err(StatusCode::NOT_FOUND, "no such file");
    }
    let _g = files_edit();
    crate::sys::remove(std::path::Path::new(&path(&app, &abi)));
    let mut v = list(&app);
    v.retain(|f| f.abi != abi);
    save(&app, &v);
    Json(json!({ "ok": true })).into_response()
}

// ------------------------------------------------------------------ download (subscribers)

/// GET /sub/:code/app/:abi — the file, read from disk in pieces (never whole in memory)
async fn download(State(app): St, Path((code, abi)): Path<(String, String)>) -> Response {
    // 3.68: only the known file kinds, before anything else is looked at
    if !ABIS.contains(&abi.as_str()) {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    // an unknown code is marked like on the other subscription paths, so the limiter counts it
    let Some((id, c)) = crate::api::parse_code(&code) else {
        return crate::devices::miss();
    };
    if app.db.user_by_code(id, &c).is_none() {
        return crate::devices::miss();
    }
    let Some(f) = get_file(&app, &abi) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let Ok(file) = tokio::fs::File::open(path(&app, &abi)).await else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    // the length of the file really opened (a new upload may have replaced it since the list was saved)
    let Ok(size) = file.metadata().await.map(|m| m.len()) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    (
        [
            (header::CONTENT_TYPE, mime(&abi).to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", f.file_name()),
            ),
            (header::CACHE_CONTROL, "private, max-age=3600".to_string()),
        ],
        file_body(file),
    )
        .into_response()
}

/// A body read from an open file in pieces (never whole in memory)
pub fn file_body(file: tokio::fs::File) -> Body {
    Body::from_stream(futures_util::stream::unfold(file, |mut file| async move {
        use tokio::io::AsyncReadExt;
        let mut buf = vec![0u8; 64 * 1024];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), file))
            }
            Err(e) => Some((Err(e), file)),
        }
    }))
}

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route(
            "/api/apps",
            get(get_list).post(upload).layer(DefaultBodyLimit::max(MAX)),
        )
        .route("/api/apps/:abi", put(edit).delete(remove))
        .route("/sub/:code/app/:abi", get(download))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_type_and_version_from_the_file_name() {
        assert_eq!(abi_of("app-arm64-v8a-release.apk"), Some("arm64-v8a"));
        assert_eq!(abi_of("app-armeabi-v7a-release.apk"), Some("armeabi-v7a"));
        assert_eq!(abi_of("KankiVPN-1.15.1-armv7.apk"), Some("armeabi-v7a"));
        assert_eq!(abi_of("app-universal-release.apk"), Some("universal"));
        assert_eq!(abi_of("app-release.apk"), None);
        assert_eq!(version_of("KankiVPN-1.15.1-arm64.apk"), "1.15.1");
        assert_eq!(version_of("kanki_v2.0-armv7.apk"), "2.0");
        assert_eq!(version_of("app-arm64-v8a-release.apk"), "");
        assert_eq!(clean_version(" v1.15.1 "), "1.15.1");
    }

    #[test]
    fn names_people_see() {
        let f = AppFile {
            abi: "arm64-v8a".into(),
            version: "1.15.1".into(),
            ..Default::default()
        };
        assert_eq!(f.file_name(), "KankiVPN-1.15.1-arm64.apk");
        assert_eq!(f.label(), "Kanki VPN 1.15.1 · arm64");
        let g = AppFile {
            abi: "armeabi-v7a".into(),
            ..Default::default()
        };
        assert_eq!(g.file_name(), "KankiVPN-armv7.apk");
    }

    #[tokio::test]
    async fn subscribers_download_the_file() {
        use std::sync::atomic::AtomicI64;
        use std::sync::Mutex;
        use tower::ServiceExt;
        let dir =
            std::env::temp_dir().join(format!("kanki-apps-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(dir.join("apps")).unwrap();
        let db = crate::db::Db::open(dir.join("kanki.db").to_str().unwrap());
        let app = Arc::new(App {
            db,
            env: HashMap::from([("DATA_DIR".to_string(), dir.to_string_lossy().to_string())]),
            hy2_allowed: Mutex::new(HashMap::new()),
            limits: Mutex::new(HashMap::new()),
            reported: Mutex::new(HashMap::new()),
            login_fails: Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: Mutex::new(HashMap::new()),
        });
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(dir.join("apps/arm64-v8a.apk"), &data).unwrap();
        save(
            &app,
            &[AppFile {
                abi: "arm64-v8a".into(),
                version: "1.15.1".into(),
                size: data.len() as u64,
                ..Default::default()
            }],
        );
        let u = app
            .db
            .create_user("ali", 10.0, 30, 1, "wg", "", "", 0)
            .unwrap();
        let get = |p: String| {
            axum::http::Request::builder()
                .uri(p)
                .body(Body::empty())
                .unwrap()
        };
        let r = router()
            .with_state(app.clone())
            .oneshot(get(format!("/sub/{}/app/arm64-v8a", u.sub_code())))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(
            r.headers()[header::CONTENT_DISPOSITION],
            "attachment; filename=\"KankiVPN-1.15.1-arm64.apk\""
        );
        let body = axum::body::to_bytes(r.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(body.as_ref(), data.as_slice());
        // a wrong code or a type that was not uploaded: nothing
        let r = router()
            .with_state(app.clone())
            .oneshot(get("/sub/kanki-1-wrong/app/arm64-v8a".into()))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        let r = router()
            .with_state(app.clone())
            .oneshot(get(format!("/sub/{}/app/armeabi-v7a", u.sub_code())))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        // the subscription page data
        let s = sub_info(&app, &u.sub_code());
        assert_eq!(s[0]["name"], "KankiVPN-1.15.1-arm64.apk");
        assert_eq!(s[0]["url"], format!("/sub/{}/app/arm64-v8a", u.sub_code()));
    }

    #[test]
    fn the_windows_file_is_what_its_name_says_and_its_name_cannot_break_the_header() {
        let mut exe = b"MZ".to_vec();
        exe.extend(vec![0u8; 70 * 1024]);
        let mut zip = b"PK\x03\x04".to_vec();
        zip.extend(vec![0u8; 70 * 1024]);
        assert_eq!(windows_ext("KankiVPN-Setup-1.2.EXE"), Some("exe"));
        assert_eq!(windows_ext("kanki.zip"), Some("zip"));
        assert_eq!(windows_ext("kanki.apk"), None);
        assert_eq!(windows_ext("exe"), None);
        assert!(looks_like_windows(&exe, "exe") && looks_like_windows(&zip, "zip"));
        // a zip named .exe, a program named .zip, an APK or a tiny file are refused
        assert!(!looks_like_windows(&zip, "exe") && !looks_like_windows(&exe, "zip"));
        assert!(!looks_like_windows(b"MZ tiny", "exe"));
        assert_eq!(mime("windows"), "application/octet-stream");
        assert_eq!(mime("arm64-v8a"), "application/vnd.android.package-archive");
        // a quote, a path or a line break never reaches the Content-Disposition header
        let f = AppFile {
            abi: "windows".into(),
            name: "a\"; filename=\"x.html\r\n/../b.exe".into(),
            ..Default::default()
        };
        assert!(
            !f.file_name().contains('"')
                && !f.file_name().contains('/')
                && !f.file_name().contains('\r')
        );
        assert_eq!(
            AppFile {
                abi: "windows".into(),
                version: "1.2".into(),
                ..Default::default()
            }
            .file_name(),
            "KankiVPN-1.2-Windows.exe"
        );
    }

    #[tokio::test]
    async fn uploads_are_checked_and_one_at_a_time_leaves_a_whole_list() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let tok = crate::auth::test_session(&app);
        let up = |name: &str, abi: &str, body: Vec<u8>| {
            axum::http::Request::builder()
                .method("POST")
                .uri(format!("/api/apps?name={}&abi={}", name, abi))
                .header(header::AUTHORIZATION, format!("Bearer {}", tok))
                .body(Body::from(body))
                .unwrap()
        };
        let mut exe = b"MZ".to_vec();
        exe.extend(vec![7u8; 70 * 1024]);
        let mut zip = b"PK\x03\x04".to_vec();
        zip.extend(vec![7u8; 70 * 1024]);
        // no login: refused
        let r = router()
            .with_state(app.clone())
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/apps?name=a.exe&abi=windows")
                    .body(Body::from(exe.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        // a zip sent as an .exe, or an .msi: refused, nothing saved and no part file left
        for (n, b) in [("setup.exe", zip.clone()), ("setup.msi", exe.clone())] {
            let r = router()
                .with_state(app.clone())
                .oneshot(up(n, "windows", b))
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{}", n);
        }
        assert!(list(&app).is_empty());
        // two uploads of the Windows file at once: the list names the file that is on disk
        let a = router().with_state(app.clone()).oneshot(up(
            "KankiSetup-1.0.exe",
            "windows",
            exe.clone(),
        ));
        let b =
            router()
                .with_state(app.clone())
                .oneshot(up("Kanki-1.1.zip", "windows", zip.clone()));
        let (a, b) = tokio::join!(a, b);
        assert_eq!(
            (a.unwrap().status(), b.unwrap().status()),
            (StatusCode::OK, StatusCode::OK)
        );
        let v = list(&app);
        assert_eq!(v.len(), 1);
        let on_disk = std::fs::read(path(&app, "windows")).unwrap();
        use sha2::{Digest, Sha256};
        assert_eq!(v[0].sha256, hex::encode(Sha256::digest(&on_disk)));
        assert_eq!(
            v[0].file_name(),
            if on_disk.starts_with(b"MZ") {
                "KankiSetup-1.0.exe"
            } else {
                "Kanki-1.1.zip"
            }
        );
        let parts = std::fs::read_dir(dir(&app))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".part")
            })
            .count();
        assert_eq!(parts, 0, "a part file was left");
    }

    #[test]
    fn only_android_apps_are_taken() {
        let mut apk = b"PK\x03\x04".to_vec();
        apk.extend(vec![0u8; 70 * 1024]);
        apk.extend(b"AndroidManifest.xml");
        assert!(looks_like_apk(&apk));
        assert!(!looks_like_apk(b"PK\x03\x04 small"));
        let mut zip = b"PK\x03\x04".to_vec();
        zip.extend(vec![0u8; 70 * 1024]);
        assert!(!looks_like_apk(&zip));
    }
}
