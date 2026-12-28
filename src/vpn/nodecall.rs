//! Calls from the panel to its servers' agents: every request signed with the server's token, every answer checked, and
//! what the panel learned about a server's signing kept so that it can only get stricter.
use crate::db::Node;
use crate::App;
use serde_json::Value;
use std::collections::HashMap;

/// Why a request to a node failed. A certificate pin mismatch is logged and says how to reset it
/// (otherwise the node would only show as offline).
pub fn node_err(addr: &str, e: &reqwest::Error) -> String {
    match crate::pin::mismatch_of(e) {
        Some(m) => {
            eprintln!("node {}: {}", addr, m);
            format!("{} (if the node was reinstalled: run its join command again, or remove the node and add it again)", m)
        }
        None => crate::pin::error_text(e),
    }
}

/// How long a sync or info request to a server may take
pub(crate) const SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);
/// … and to a switched-off server (it only gets its empty user list)
pub(crate) const OFF_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The first version whose node agent takes only signed requests (`sign`)
pub const SIGN_FROM: &str = "3.65.0";

/// Whether node `n` may still be from before signed requests: it reported a version older than 3.65. Only
/// such a node may get the bare token, and only after it refused the signed request. 3.69: never again once
/// it took a signed request or signed an answer (`NodeSig`, kept in the database: a restart of the panel or a
/// version that reads wrong cannot reopen the fallback). 3.85: a node that never reported a version (just
/// added, its info lost) is not taken for an old one: every install since 3.65 takes signed requests.
pub(crate) fn node_legacy(app: &App, n: &Node) -> bool {
    if [n.id.as_str(), n.address.as_str()]
        .iter()
        .any(|k| node_sig(app, k).known())
    {
        return false;
    }
    let v = serde_json::from_str::<Value>(&n.info)
        .ok()
        .and_then(|i| i["version"].as_str().map(|s| s.to_string()))
        .unwrap_or_default();
    legacy_version(&v)
}

/// A reported agent version from before signed requests (an empty one is not)
fn legacy_version(v: &str) -> bool {
    !v.trim().is_empty() && crate::admin::newer(SIGN_FROM, v.trim())
}

/// 3.69: what the panel learned about a node's signing, kept per node id and per address (`node_sig` setting,
/// sealed): it took a signed request (`signed`: no bare token ever again), it signs its answers (`replies`:
/// an unsigned or wrongly signed answer is refused from then on)
#[derive(serde::Serialize, serde::Deserialize, Default, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct NodeSig {
    pub signed: bool,
    pub replies: bool,
}

impl NodeSig {
    /// The node showed it is from 3.65 on (it took a signed request or signed an answer)
    pub fn known(self) -> bool {
        self.signed || self.replies
    }
}

static NODE_SIG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Every node's ratchet. A setting that does not read is an error, never «nothing learned yet».
fn node_sigs(app: &App) -> Result<HashMap<String, NodeSig>, String> {
    let raw = app.db.get("node_sig");
    if raw.trim().is_empty() {
        return Ok(HashMap::new());
    }
    serde_json::from_str(&raw).map_err(|e| format!("the node_sig setting does not read: {}", e))
}

/// A node's ratchet. 3.85: when the setting does not read, every node counts as signing both ways (no bare
/// token, no unsigned answer) rather than as a node from before.
pub fn node_sig(app: &App, key: &str) -> NodeSig {
    match node_sigs(app) {
        Ok(m) => m.get(key).copied().unwrap_or_default(),
        Err(e) => {
            eprintln!("{}: every node is held to signed requests and answers", e);
            NodeSig {
                signed: true,
                replies: true,
            }
        }
    }
}

/// Moves a node's ratchet forward (never back)
fn raise_node_sig(app: &App, key: &str, signed: bool, replies: bool) {
    let _g = NODE_SIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut m = match node_sigs(app) {
        Ok(m) => m,
        Err(e) => {
            // never written over: the other nodes' ratchets are in there
            eprintln!("{}: not changed", e);
            return;
        }
    };
    let cur = m.get(key).copied().unwrap_or_default();
    let next = NodeSig {
        signed: cur.signed || signed,
        replies: cur.replies || replies,
    };
    if next != cur {
        m.insert(key.to_string(), next);
        app.db
            .set("node_sig", &serde_json::to_string(&m).unwrap_or_default());
    }
}

/// A node was deleted or re-joined (a reinstall starts from nothing): its ratchet goes with it
pub fn forget_node_sig(app: &App, keys: &[&str]) {
    keep_sigs(app, |k| !keys.contains(&k));
}

/// The ratchets of nodes that are not in `known` (ids and addresses) go; how many
pub fn keep_node_sigs(app: &App, known: &std::collections::HashSet<String>) -> usize {
    keep_sigs(app, |k| known.contains(k))
}

fn keep_sigs(app: &App, stays: impl Fn(&str) -> bool) -> usize {
    let _g = NODE_SIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut m = match node_sigs(app) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{}: not changed", e);
            return 0;
        }
    };
    let before = m.len();
    m.retain(|k, _| stays(k));
    if m.len() != before {
        app.db
            .set("node_sig", &serde_json::to_string(&m).unwrap_or_default());
    }
    before - m.len()
}

/// The largest answer of a node that is read: what an agent signs at most, and what sealing adds to it. A server that was
/// taken over and sends without end does not fill the panel's memory
pub(crate) const NODE_ANSWER_MAX: usize = crate::api::NODE_REPLY_MAX + 1024;

async fn node_body(addr: &str, r: reqwest::Response) -> Result<bytes::Bytes, String> {
    crate::util::body_capped(r, NODE_ANSWER_MAX)
        .await
        .map(bytes::Bytes::from)
        .map_err(|e| format!("{}: {}", addr, e))
}

/// A node's answer, read whole and checked (3.69): (status, body)
pub struct NodeAnswer {
    pub status: reqwest::StatusCode,
    pub body: bytes::Bytes,
}

impl NodeAnswer {
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, String> {
        serde_json::from_slice(&self.body).map_err(|e| e.to_string())
    }

    /// An answer that is not a success, in words
    pub fn refused(&self) -> String {
        let why = crate::sign::refusal_words(self.status, &self.body);
        format!("the node answered {}", why)
    }
}

/// A request to a node's agent, signed with its token (3.65): the token itself is not sent. A node that
/// may be from before (`legacy`) and refuses it (401) gets the same request once more with the bare
/// token, as before; a node known to be newer never sees the token. One client per node (kept-alive
/// connections are reused round after round).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn node_call(
    app: &App,
    key: &str,
    addr: &str,
    token: &str,
    insecure: bool,
    method: reqwest::Method,
    path: &str,
    body: Option<Vec<u8>>,
    timeout: std::time::Duration,
    legacy: bool,
) -> Result<NodeAnswer, String> {
    let c = app.node_client(key, insecure);
    let url = format!("{}{}", addr.trim_end_matches('/'), path);
    // 3.85.2: over plain http a body is sealed (only for a node that said it opens sealed bodies), and so is its answer
    let seal = body.is_some() && plain_http(addr) && node_seals(app, key);
    let build = |bare: bool| -> Result<(reqwest::RequestBuilder, String), String> {
        let mut raw = body.clone().unwrap_or_default();
        let nonce = crate::sign::new_nonce();
        let mut rb = c.request(method.clone(), &url).timeout(timeout);
        if seal && !bare {
            raw = crate::sign::seal_body(token, crate::sign::Way::Request, &nonce, &raw)
                .ok_or_else(|| format!("{}: the request could not be sealed", addr))?;
            rb = rb.header(crate::sign::ENC, crate::sign::ENC_V1);
        }
        let mut hs = crate::sign::headers_with(token, &nonce, method.as_str(), path, &raw);
        hs.extend(crate::sign::size_header(
            token,
            &hs,
            method.as_str(),
            path,
            raw.len(),
        ));
        if bare {
            hs.push(("x-node-token", token.to_string()));
        }
        if body.is_some() {
            rb = rb
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(raw);
        }
        Ok((hs.into_iter().fold(rb, |rb, (k, v)| rb.header(k, v)), nonce))
    };
    let (rb, nonce) = build(false)?;
    let r = rb.send().await.map_err(|e| node_err(addr, &e))?;
    let keys = [key, addr];
    // 3.85: only an unsigned refusal from a node that never signed may lead to the bare token (a signed 401 is
    // a real node saying no; a node that ever signed is never asked the old way, whatever `legacy` says)
    let fallback = legacy
        && !crate::sign::reply_signed(r.headers())
        && !keys.iter().any(|k| node_sig(app, k).known());
    if r.status() == reqwest::StatusCode::UNAUTHORIZED && fallback {
        // a node from before 3.65: the bare token as before (its answer is not signed either)
        let (rb, _) = build(true)?;
        let r = rb.send().await.map_err(|e| node_err(addr, &e))?;
        let status = r.status();
        let body = node_body(addr, r).await?;
        return Ok(NodeAnswer { status, body });
    }
    let status = r.status();
    let h = r.headers().clone();
    let body = node_body(addr, r).await?;
    // 3.69: the node's answer, signed and bound to this request (a node from 3.69 on): a changed or replayed one is
    // refused; once a node signed, an unsigned answer is refused too
    if crate::sign::reply_signed(&h) {
        crate::sign::verify_reply(
            token,
            &nonce,
            &h,
            status.as_u16(),
            &body,
            crate::util::now(),
        )
        .map_err(|r| format!("{}: the answer {}", addr, r.text()))?;
        for k in keys {
            raise_node_sig(app, k, status.is_success(), true);
        }
        if seal {
            if h.get(crate::sign::ENC).and_then(|v| v.to_str().ok()) != Some(crate::sign::ENC_V1) {
                return Err(format!("{}: the answer is not sealed", addr));
            }
            let plain = crate::sign::open_body(token, crate::sign::Way::Reply, &nonce, &body)
                .ok_or_else(|| format!("{}: the sealed answer does not open", addr))?;
            return Ok(NodeAnswer {
                status,
                body: bytes::Bytes::from(plain),
            });
        }
    } else if seal {
        return Err(format!(
            "{}: the answer to a sealed request is not signed: refused",
            addr
        ));
    } else if keys.iter().any(|k| node_sig(app, k).replies) {
        // an agent refuses a request it cannot trust before it signs anything: what it says is told along
        let said = if status.is_success() {
            String::new()
        } else {
            format!(" ({})", crate::sign::refusal_words(status, &body))
        };
        return Err(format!(
            "{}: the answer{} is not signed (this node signed before): refused",
            addr, said
        ));
    } else if status.is_success() {
        // a node of 3.65 – 3.68: it took the signed request; the bare token never goes to it again
        for k in keys {
            raise_node_sig(app, k, true, false);
        }
    }
    Ok(NodeAnswer { status, body })
}

/// A node address over plain http (no TLS)
fn plain_http(addr: &str) -> bool {
    addr.trim()
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
}

/// Whether the node known under `key` said it opens sealed bodies (`seal` in its info, agents from 3.85.2 on)
fn node_seals(app: &App, key: &str) -> bool {
    app.db
        .node(key)
        .is_some_and(|n| crate::api::node_info(&n)["seal"].as_bool() == Some(true))
}

pub async fn remote_info(app: &App, addr: &str, token: &str, insecure: bool) -> Option<Value> {
    remote_info_res(app, addr, token, insecure).await.ok()
}

/// `remote_info` with the reason it failed
pub async fn remote_info_res(
    app: &App,
    addr: &str,
    token: &str,
    insecure: bool,
) -> Result<Value, String> {
    probe_info(app, addr, addr, token, insecure).await
}

/// `remote_info_res` with its certificate pin and signing state kept under `key` (a joining node is first
/// asked under a one-off key, so the pins of a node already known are not touched before it answered)
pub async fn probe_info(
    app: &App,
    key: &str,
    addr: &str,
    token: &str,
    insecure: bool,
) -> Result<Value, String> {
    // keyed by address: for a node being added this is also the TOFU first contact. A node the panel
    // already knows as newer never gets the bare token; one being added may still be from before.
    let legacy = !node_sig(app, addr).signed
        && app
            .db
            .nodes()
            .into_iter()
            .find(|n| n.address.trim_end_matches('/') == addr.trim_end_matches('/'))
            .is_some_and(|n| node_legacy(app, &n));
    let r = node_call(
        app,
        key,
        addr,
        token,
        insecure,
        reqwest::Method::GET,
        "/agent/info",
        None,
        SYNC_TIMEOUT,
        legacy,
    )
    .await?;
    if !r.status.is_success() {
        return Err(r.refused());
    }
    r.json::<Value>().map(|v| clean_info(v, 0))
}

/// The deepest a node's info may nest, and the longest text it may hold (a real one is a few levels and short)
const INFO_DEPTH: usize = 8;
const INFO_TEXT_MAX: usize = 4096;

/// 3.85.2: a node's info is the node's word, and the admin page shows parts of it (its version, its services).
/// A node that was taken over must not be able to put markup into the admin's page: every text loses the
/// characters that open a tag or an attribute (`<`, `>`, quotes, backtick) and control characters, and is cut
/// to a sane length; nesting deeper than any real info is dropped.
pub fn clean_info(v: Value, depth: usize) -> Value {
    match v {
        Value::String(s) => Value::String(
            s.chars()
                .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"' | '\'' | '`'))
                .take(INFO_TEXT_MAX)
                .collect(),
        ),
        Value::Array(a) if depth < INFO_DEPTH => {
            Value::Array(a.into_iter().map(|x| clean_info(x, depth + 1)).collect())
        }
        Value::Object(o) if depth < INFO_DEPTH => Value::Object(
            o.into_iter()
                .map(|(k, x)| {
                    (
                        k.chars()
                            .filter(|c| {
                                c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')
                            })
                            .take(64)
                            .collect::<String>(),
                        clean_info(x, depth + 1),
                    )
                })
                .collect(),
        ),
        Value::Array(_) | Value::Object(_) => Value::Null,
        other => other,
    }
}

pub async fn remote_post(app: &App, n: &Node, path: &str) -> Option<Value> {
    let r = node_call(
        app,
        &n.id,
        &n.address,
        &n.token,
        n.insecure,
        reqwest::Method::POST,
        path,
        None,
        std::time::Duration::from_secs(120),
        node_legacy(app, n),
    )
    .await;
    answer_of(app, n, path, r)
}

/// `remote_post` / `remote_post_json` for a server that was deleted from the panel: the same call, but a server that is
/// gone does not fill the log (the caller decides what a failure means: `api::spawn_node_removal` notes it once)
pub async fn remote_call_quiet(
    app: &App,
    n: &Node,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    let raw = match body {
        Some(b) => Some(serde_json::to_vec(b).map_err(|e| e.to_string())?),
        None => None,
    };
    let wait = std::time::Duration::from_secs(if body.is_some() { 60 } else { 120 });
    let r = node_call(
        app,
        &n.id,
        &n.address,
        &n.token,
        n.insecure,
        reqwest::Method::POST,
        path,
        raw,
        wait,
        node_legacy(app, n),
    )
    .await
    .map_err(|e| e.to_string())?;
    if !r.status.is_success() {
        return Err(r.refused());
    }
    r.json::<Value>().map_err(|e| e.to_string())
}

/// 3.85: a node's answer counts only with a success status (an error page that happened to be JSON was taken as
/// the result). A server that was deleted while it was being asked says nothing into the log
fn answer_of(app: &App, n: &Node, path: &str, r: Result<NodeAnswer, String>) -> Option<Value> {
    let got = r.and_then(|r| {
        if r.status.is_success() {
            r.json::<Value>().map_err(|e| format!("answered: {}", e))
        } else {
            Err(r.refused())
        }
    });
    match got {
        Ok(v) => Some(v),
        Err(e) => {
            if app.db.node(&n.id).is_some() {
                eprintln!("node {}: {}: {}", n.name, path, e);
            }
            None
        }
    }
}

pub async fn remote_post_json(app: &App, n: &Node, path: &str, body: &Value) -> Option<Value> {
    remote_post_json_in(app, n, path, body, std::time::Duration::from_secs(60)).await
}

/// `remote_post_json` with its own time limit (a node's answer that takes certbot's time)
pub async fn remote_post_json_in(
    app: &App,
    n: &Node,
    path: &str,
    body: &Value,
    limit: std::time::Duration,
) -> Option<Value> {
    let raw = serde_json::to_vec(body).ok()?;
    let r = node_call(
        app,
        &n.id,
        &n.address,
        &n.token,
        n.insecure,
        reqwest::Method::POST,
        path,
        Some(raw),
        limit,
        node_legacy(app, n),
    )
    .await;
    answer_of(app, n, path, r)
}

#[cfg(test)]
#[path = "nodecall_tests.rs"]
mod tests;

#[cfg(test)]
mod clean_info_tests {
    use serde_json::json;

    /// 3.85.2: what a node says about itself reaches the admin page without markup, control characters or depth
    #[test]
    fn a_node_cannot_put_markup_into_its_info() {
        let bad = json!({
            "version": "1<img src=x onerror=alert(1)>",
            "services": [{ "key": "panel\"><script>x()</script>", "state": "fa'iled`", "active": false }],
            "hy2_obfs": "abcDEF123+/=", "wg_port": 51820, "stats": { "cpu": 3.5 },
            "k<e>y": "v\u{0}\n",
            "deep": [[[[[[[[[["x"]]]]]]]]]],
        });
        let c = super::clean_info(bad, 0);
        let s = c.to_string();
        for x in ['<', '>', '`'] {
            assert!(!s.contains(x), "{} in {}", x, s);
        }
        assert_eq!(c["version"], json!("1img src=x onerror=alert(1)"));
        assert_eq!(c["services"][0]["key"], json!("panelscriptx()/script"));
        assert_eq!(c["services"][0]["state"], json!("failed"));
        // keys, ports and numbers that make configs are kept as they were
        assert_eq!(
            (
                c["hy2_obfs"].clone(),
                c["wg_port"].clone(),
                c["stats"]["cpu"].clone()
            ),
            (json!("abcDEF123+/="), json!(51820), json!(3.5))
        );
        assert_eq!(c["key"], json!("v"));
        assert!(s.len() < 400 && !s.contains("\"x\""), "{}", s);
        // what the panel reads from the database is cleaned too
        let n = crate::db::Node {
            info: json!({ "version": "<b>" }).to_string(),
            ..Default::default()
        };
        assert_eq!(crate::api::node_info(&n)["version"], json!("b"));
    }
}
