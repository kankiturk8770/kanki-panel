//! Xray-core on a server: only the pinned release, from GitHub or through the panel, checked before it is unpacked.
use super::{last_line, run, state_dir, ASSET_DIR, BIN, BIN_VER_FILE, QUICK, STATE_DIR};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;

/// How long a download of Xray-core may take
const DOWNLOAD: Duration = Duration::from_secs(300);
/// (url, id, token) of the agent, for downloads through the panel
type Panel<'a> = Option<(&'a str, &'a str, &'a str)>;

/// What could not be fetched is tried again after a pause, not on every round (every 15 s it filled the log)
struct Pause(Mutex<Option<(std::time::Instant, String, String)>>);

static PROGRAM: Pause = Pause(Mutex::new(None));
static LISTS: Pause = Pause(Mutex::new(None));

impl Pause {
    /// `work` for `what`, or the reason of its last failure while that is less than five minutes old
    fn over(&self, what: &str, work: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let last = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((at, of, why)) = last {
            if of == what && at.elapsed() < Duration::from_secs(300) {
                return Err(why);
            }
        }
        let r = work();
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = match &r {
            Err(e) => Some((std::time::Instant::now(), what.to_string(), e.clone())),
            Ok(()) => None,
        };
        r
    }

    fn forget(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn zip_name() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("Xray-linux-64.zip"),
        "aarch64" => Some("Xray-linux-arm64-v8a.zip"),
        "arm" => Some("Xray-linux-arm32-v7a.zip"),
        _ => None,
    }
}

pub fn release_url(version: &str, zip: &str) -> String {
    if version.trim().is_empty() {
        format!(
            "https://github.com/XTLS/Xray-core/releases/latest/download/{}",
            zip
        )
    } else {
        format!(
            "https://github.com/XTLS/Xray-core/releases/download/{}/{}",
            version.trim(),
            zip
        )
    }
}

/// Install Xray-core (from GitHub, or through the panel when GitHub is not reachable). Blocking.
/// 3.69: only the pinned release (`release::XRAY_VERSION`, its zip's SHA-256 checked before it is unpacked or
/// run). An Xray already installed here stays as it is (no restart for the change): "" (the newest) keeps a
/// copy installed as "latest" before.
pub(super) fn install(version: &str, panel: Panel) -> Result<(), String> {
    let asked = version.trim();
    let have = std::fs::read_to_string(BIN_VER_FILE).unwrap_or_default();
    let have = have.trim();
    if std::path::Path::new(BIN).exists()
        && (have == asked
            || (asked.is_empty() && (have == "latest" || have == crate::release::XRAY_VERSION)))
    {
        return Ok(());
    }
    if !asked.is_empty() && asked != crate::release::XRAY_VERSION {
        return Err(format!(
            "Xray-core {} is not the pinned release ({}): choose it or leave the version empty",
            asked,
            crate::release::XRAY_VERSION
        ));
    }
    let want = crate::release::XRAY_VERSION;
    PROGRAM.over(want, || install_now(want, panel))
}

/// A folder of its own for one install, removed with everything in it when dropped
pub(super) struct TempDir(std::path::PathBuf);

impl TempDir {
    pub(super) fn new() -> Result<TempDir, String> {
        let base = format!("{}/tmp", STATE_DIR);
        crate::util::private_dir(&base).map_err(|e| format!("cannot make {}: {}", base, e))?;
        let p = std::path::Path::new(&base).join(format!("xray-{}", crate::util::rand_token(10)));
        std::fs::create_dir(&p).map_err(|e| format!("cannot make {}: {}", p.display(), e))?;
        Ok(TempDir(p))
    }

    pub(super) fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("xray: cannot remove {}: {}", self.0.display(), e);
            }
        }
    }
}

/// The panel asked for a repair: what failed is tried again at once
pub(super) fn forget_failure() {
    PROGRAM.forget();
    LISTS.forget();
}

/// The zip from GitHub, else from the panel. The request to the panel is signed only once GitHub failed, right
/// before it is sent (3.85: a signature made before a five-minute GitHub attempt could be stale by then).
fn download(t: &TempDir, version: &str, zip: &str, panel: Panel) -> Result<String, String> {
    let out = t.path("x.zip");
    let body = json!({ "zip": zip, "version": version });
    from_github_or_panel(&release_url(version, zip), panel, body, &out)
        .map_err(|e| format!("the download failed ({})", e))?;
    Ok(out)
}

/// `url` as file `out`, else what the panel answers to `body` at its download address
fn from_github_or_panel(url: &str, panel: Panel, body: Value, out: &str) -> Result<(), String> {
    let (ok, why) = run(
        "curl",
        &[
            "-fsSL",
            "--proto",
            "=https",
            "--connect-timeout",
            "15",
            "--max-time",
            "300",
            "-o",
            out,
            "--",
            url,
        ],
        DOWNLOAD + Duration::from_secs(10),
    );
    if ok {
        return Ok(());
    }
    let github = format!("GitHub: {}", last_line(&why));
    let Some((addr, id, token)) = panel else {
        return Err(github);
    };
    let path = crate::xray::panel::XRAYBIN_PATH;
    let (body, hs) = crate::agents::agent::signed_body(id, token, path, body);
    let t = TempDir::new()?;
    let body_file = t.path("req.json");
    crate::util::write_private_bytes(&body_file, &body)
        .map_err(|e| format!("cannot write {}: {}", body_file, e))?;
    let hdrs: Vec<String> = hs.iter().map(|(k, v)| format!("{}: {}", k, v)).collect();
    let data = format!("@{}", body_file);
    let target = format!("{}{}", addr, path);
    let mut args: Vec<&str> = vec![
        "-fsS",
        "--max-time",
        "300",
        "-H",
        "content-type: application/json",
    ];
    for h in &hdrs {
        args.extend(["-H", h.as_str()]);
    }
    args.extend(["--data-binary", data.as_str(), "-o", out, target.as_str()]);
    let (ok, why) = run("curl", &args, DOWNLOAD + Duration::from_secs(10));
    if ok {
        Ok(())
    } else {
        Err(format!("{}; the panel: {}", github, last_line(&why)))
    }
}

/// The SHA-256 of a file, in hex
fn file_sha256(path: &str) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {}", path, e))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{}: {}", path, e))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// The pinned release, checked and unpacked into `t`: the folder with the program and the geo files
fn unpacked(t: &TempDir, version: &str, panel: Panel) -> Result<String, String> {
    let zip = zip_name().ok_or("this CPU type has no Xray build")?;
    let sum =
        crate::release::xray_sha256(zip).ok_or("no pinned Xray-core release for this CPU type")?;
    state_dir()?;
    let file = download(t, version, zip, panel)?;
    // nothing of the zip is unpacked or run before its SHA-256 is the pinned one
    if !file_sha256(&file)?.eq_ignore_ascii_case(sum.trim()) {
        return Err("installing Xray-core failed: the zip is not the pinned release".into());
    }
    let dir = t.path("x");
    let (ok, out) = if run("unzip", &["-v"], QUICK).0 {
        run(
            "unzip",
            &["-o", "-q", &file, "-d", &dir],
            Duration::from_secs(120),
        )
    } else {
        run(
            "python3",
            &[
                "-c",
                "import zipfile,sys; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])",
                &file,
                &dir,
            ],
            Duration::from_secs(120),
        )
    };
    if !ok {
        return Err(format!(
            "installing Xray-core failed: unpacking: {}",
            last_line(&out)
        ));
    }
    let new_bin = format!("{}/xray", dir);
    match std::fs::metadata(&new_bin) {
        Ok(m) if m.len() > 0 => {}
        _ => return Err("installing Xray-core failed: the zip has no xray program".into()),
    }
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new_bin, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("{}: {}", new_bin, e))?;
    }
    let (ok, out) = run(&new_bin, &["version"], QUICK);
    if !ok {
        return Err(format!(
            "installing Xray-core failed: it does not run here: {}",
            last_line(&out)
        ));
    }
    Ok(dir)
}

/// One list of sites or countries from `url` (else through the panel) as `<dir>/<name>`: written whole, or not at all.
/// What it holds only Xray can say (the config that uses it is tried out before it runs); a page instead of a list never
/// takes its place.
pub(super) fn fetch_list(url: &str, dir: &str, name: &str, panel: Panel) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {}", dir, e))?;
    let new = format!("{}/.{}.new", dir, name);
    let r = from_github_or_panel(url, panel, json!({ "list": url }), &new)
        .map_err(|e| format!("the list {} could not be fetched ({})", name, e))
        .and_then(|()| {
            if is_list(&new) {
                put(&new, &format!("{}/{}", dir, name))
            } else {
                Err(format!("what was fetched for {} is no list", name))
            }
        });
    if r.is_err() {
        crate::sys::remove(std::path::Path::new(&new));
    }
    r
}

/// Looks like a list: protobuf that begins with its first field
fn is_list(path: &str) -> bool {
    use std::io::Read;
    let mut head = [0u8; 1];
    let long = std::fs::metadata(path).is_ok_and(|m| m.len() > 50_000);
    let read = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head));
    long && read.is_ok() && head == [0x0a]
}

/// A finished file `new` takes the place of `at`
fn put(new: &str, at: &str) -> Result<(), String> {
    crate::util::sync_path(new)
        .and_then(|_| std::fs::rename(new, at))
        .map_err(|e| format!("cannot put {} in place: {}", at, e))
}

/// Where the lists on this server come from (no file = they came with Xray)
const LISTS_FROM: &str = "/var/lib/kanki/xray.lists";
const LISTS_FILES: [&str; 2] = ["geoip.dat", "geosite.dat"];

/// The lists that came with the release unpacked in `dir`
fn own_lists(dir: &str) -> Result<(), String> {
    std::fs::create_dir_all(ASSET_DIR).map_err(|e| format!("cannot make {}: {}", ASSET_DIR, e))?;
    for f in LISTS_FILES {
        let from = format!("{}/{}", dir, f);
        if !std::path::Path::new(&from).exists() {
            eprintln!(
                "xray: the release has no {} (the rules that use it will not load)",
                f
            );
            continue;
        }
        let new = format!("{}/.{}.new", ASSET_DIR, f);
        std::fs::copy(&from, &new).map_err(|e| format!("cannot install {}: {}", f, e))?;
        put(&new, &format!("{}/{}", ASSET_DIR, f))?;
    }
    Ok(())
}

/// The lists a config wants (`geodata`) are on this server before it is tried: fetched when their source changed (from
/// then on the running Xray renews them itself), and the ones that came with Xray again when it wants no others.
pub(super) fn lists(conf: &Value, panel: Panel) -> Result<(), String> {
    let assets: Vec<(&str, &str)> = conf["geodata"]["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some((a["url"].as_str()?, a["file"].as_str()?)))
        .filter(|(_, f)| LISTS_FILES.contains(f))
        .collect();
    let want = assets.iter().map(|a| a.0).collect::<Vec<_>>().join(" ");
    let have = std::fs::read_to_string(LISTS_FROM).unwrap_or_default();
    if have.trim() == want {
        return Ok(());
    }
    LISTS.over(&want, || {
        if assets.is_empty() {
            let t = TempDir::new()?;
            own_lists(&unpacked(&t, crate::release::XRAY_VERSION, panel)?)?;
        }
        for (url, f) in &assets {
            fetch_list(url, ASSET_DIR, f, panel)?;
        }
        std::fs::write(LISTS_FROM, &want).map_err(|e| format!("cannot write {}: {}", LISTS_FROM, e))
    })
}

/// The panel's own copy of the pinned release in `to` (`tool`): it runs no service
pub(super) fn copy_to(to: &str) -> Result<(), String> {
    let t = TempDir::new()?;
    let dir = unpacked(&t, crate::release::XRAY_VERSION, None)?;
    crate::util::private_dir(to).map_err(|e| format!("cannot make {}: {}", to, e))?;
    for f in ["xray", LISTS_FILES[0], LISTS_FILES[1]] {
        let (from, new, at) = (
            format!("{}/{}", dir, f),
            format!("{}/.{}.new", to, f),
            format!("{}/{}", to, f),
        );
        std::fs::copy(&from, &new)
            .and_then(|_| std::fs::rename(&new, &at))
            .map_err(|e| format!("cannot keep {}: {}", at, e))?;
    }
    std::fs::write(format!("{}/version", to), crate::release::XRAY_VERSION)
        .map_err(|e| format!("cannot write {}/version: {}", to, e))
}

fn install_now(version: &str, panel: Panel) -> Result<(), String> {
    let t = TempDir::new()?;
    let dir = unpacked(&t, version, panel)?;
    let new_bin = format!("{}/xray", dir);
    // lists of another source stay (`lists`)
    if std::fs::read_to_string(LISTS_FROM).is_ok_and(|f| !f.trim().is_empty()) {
        eprintln!("xray: the lists stay the ones of {}", LISTS_FROM);
    } else {
        own_lists(&dir)?;
    }
    let tmp = format!("{}.new", BIN);
    std::fs::copy(&new_bin, &tmp).map_err(|e| format!("cannot write {}: {}", tmp, e))?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("{}: {}", tmp, e))?;
    }
    crate::util::sync_path(&tmp).map_err(|e| format!("{}: {}", tmp, e))?;
    std::fs::rename(&tmp, BIN).map_err(|e| format!("cannot put {} in place: {}", BIN, e))?;
    std::fs::write(BIN_VER_FILE, version)
        .map_err(|e| format!("cannot write {}: {}", BIN_VER_FILE, e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_failed_rests_before_it_is_tried_again() {
        let p = Pause(Mutex::new(None));
        let tries = std::cell::Cell::new(0);
        let fails = || {
            tries.set(tries.get() + 1);
            Err("no way".to_string())
        };
        assert_eq!(p.over("a", fails), Err("no way".into()));
        assert_eq!(p.over("a", fails), Err("no way".into()));
        assert_eq!(tries.get(), 1);
        // something else, and a repair, do not wait
        assert!(p.over("b", || Ok(())).is_ok());
        assert!(p.over("a", fails).is_err());
        p.forget();
        assert!(p.over("a", || Ok(())).is_ok());
        assert_eq!(tries.get(), 2);
    }

    #[test]
    fn a_page_is_no_list() {
        let dir = std::env::temp_dir().join(format!("lists-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.dat").to_string_lossy().to_string();
        let is = |b: Vec<u8>| {
            std::fs::write(&f, b).unwrap();
            is_list(&f)
        };
        assert!(is([vec![0x0a], vec![0; 60_000]].concat()));
        assert!(!is(vec![0x0a; 100]), "too short");
        assert!(!is([b"<html>".to_vec(), vec![b' '; 60_000]].concat()));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!is_list(&f));
    }
}
