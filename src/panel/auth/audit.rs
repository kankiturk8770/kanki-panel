//! What was changed, by whom: a chain in which nothing can be changed later
use super::*;

/// One audit row, chained to the one before it: `chain` = sha256(chain of the last row | this row's fields), so
/// a row changed or removed in the middle shows (3.68). The last chain is read and the row written under the
/// database lock, so two requests never build on the same row.
pub fn audit(
    app: &App,
    actor: &str,
    method: &str,
    path: &str,
    status: i64,
    ip: &str,
    detail: &str,
) {
    audit_db(&app.db, actor, method, path, status, ip, detail);
}

/// `audit` on a bare database (the command line, before the panel runs)
pub fn audit_db(
    db: &crate::db::Db,
    actor: &str,
    method: &str,
    path: &str,
    status: i64,
    ip: &str,
    detail: &str,
) {
    let r: rusqlite::Result<()> = db.with(|c| {
        let prev: String = c.query_row("SELECT chain FROM audit ORDER BY id DESC LIMIT 1", [], |r| r.get(0)).optional()?.unwrap_or_default();
        let ts = now();
        let chain = audit_link(&prev, ts, actor, method, path, status, ip, detail);
        c.execute(
            "INSERT INTO audit(ts,actor,method,path,status,ip,detail,chain) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            rusqlite::params![ts, actor, method, path, status, ip, detail, chain],
        )?;
        Ok(())
    });
    if let Err(e) = r {
        eprintln!("audit: a row could not be written: {}", e);
    }
    db.note_log_row();
}

#[allow(clippy::too_many_arguments)]
pub(super) fn audit_link(
    prev: &str,
    ts: i64,
    actor: &str,
    method: &str,
    path: &str,
    status: i64,
    ip: &str,
    detail: &str,
) -> String {
    sha256_hex(&format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
        prev, ts, actor, method, path, status, ip, detail
    ))
}

/// One row as it is stored
struct Row {
    id: i64,
    ts: i64,
    actor: String,
    method: String,
    path: String,
    status: i64,
    ip: String,
    detail: String,
    chain: String,
}

impl Row {
    /// The chain this row has when it follows the row whose chain is `prev`
    fn link(&self, prev: &str) -> String {
        audit_link(
            prev,
            self.ts,
            &self.actor,
            &self.method,
            &self.path,
            self.status,
            &self.ip,
            &self.detail,
        )
    }
}

fn rows(c: &rusqlite::Connection) -> rusqlite::Result<Vec<Row>> {
    let mut st =
        c.prepare("SELECT id,ts,actor,method,path,status,ip,detail,chain FROM audit ORDER BY id")?;
    let it = st.query_map([], |r| {
        Ok(Row {
            id: r.get(0)?,
            ts: r.get(1)?,
            actor: r.get(2)?,
            method: r.get(3)?,
            path: r.get(4)?,
            status: r.get(5)?,
            ip: r.get(6)?,
            detail: r.get(7)?,
            chain: r.get(8)?,
        })
    })?;
    it.collect()
}

/// The id of the first audit row whose chain does not follow from the row before it (None = intact). Rows
/// written before 3.68 (no chain) and the oldest kept row (its parent was trimmed) start the check.
/// A log that cannot be read is not called intact: the error is the answer.
pub fn audit_broken(app: &App) -> Result<Option<i64>, String> {
    let rows = app
        .db
        .with(rows)
        .map_err(|e| format!("the audit log cannot be read: {}", e))?;
    let mut prev: Option<String> = None;
    for r in rows {
        if r.chain.is_empty() {
            prev = None;
            continue;
        }
        if prev.as_ref().is_some_and(|p| r.link(p) != r.chain) {
            return Ok(Some(r.id));
        }
        prev = Some(r.chain);
    }
    Ok(None)
}

/// The paths that name a server: the part after one of these is its id
const SERVER_PATHS: &[&str] = &[
    "/api/servers/",
    "/api/nodes/",
    "/api/tunnels/servers/",
    "/api/tunnels/agents/",
    "/api/xray/servers/",
];
/// … but for these words
const NO_SERVER: &[&str] = &["direct", "fix-ports", "traffic"];
/// What stands in place of a server that is not in the panel any more
const NOBODY: &str = "…";

/// `path` without the id of a server that is not `here` (a deleted one); None = it names no such server
pub fn unnamed(path: &str, here: impl Fn(&str) -> bool) -> Option<String> {
    let start = SERVER_PATHS.iter().find(|p| path.starts_with(**p))?;
    let rest = &path[start.len()..];
    let (word, tail) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let id = word.replace("%3A", ":");
    if id.is_empty() || id == NOBODY || NO_SERVER.contains(&id.as_str()) || here(&id) {
        return None;
    }
    Some(format!("{}{}{}", start, NOBODY, tail))
}

/// The history names no server that was deleted: its id leaves the paths, and its address (`gone_ip`) the row it wrote
/// itself when it joined. Who did what, and when, stays. The rows after a changed one are chained again; a chain that was broken
/// before stays broken at the same row. Says how many rows were changed
pub fn forget_servers(
    c: &rusqlite::Connection,
    here: impl Fn(&str) -> bool,
    gone_ip: impl Fn(&str) -> bool,
) -> rusqlite::Result<usize> {
    let mut n = 0;
    // the chain of the row before, as it was and as it is now
    let (mut was_prev, mut prev): (Option<String>, String) = (None, String::new());
    for mut r in rows(c)? {
        let was = r.chain.clone();
        let sound = was_prev.as_ref().is_none_or(|p| r.link(p) == was);
        let path = unnamed(&r.path, &here);
        let ip = r.path.starts_with("/join/") && gone_ip(&r.ip);
        let changed = path.is_some() || ip;
        if let Some(p) = path {
            r.path = p;
        }
        if ip {
            r.ip.clear();
        }
        let moved = was_prev.as_ref().is_some_and(|p| *p != prev);
        if (changed || moved) && sound && !was.is_empty() {
            r.chain = r.link(&prev);
        }
        if changed || r.chain != was {
            c.execute(
                "UPDATE audit SET path=?1, ip=?2, chain=?3 WHERE id=?4",
                rusqlite::params![r.path, r.ip, r.chain, r.id],
            )?;
            n += changed as usize;
        }
        prev = r.chain;
        was_prev = (!was.is_empty()).then_some(was);
    }
    Ok(n)
}

pub(super) fn log_login(app: &App, user: &str, ip: &str, method: &str, ok: bool) {
    if let Err(e) = app.db.exec(
        "INSERT INTO login_log(ts,username,ip,method,ok) VALUES(?1,?2,?3,?4,?5)",
        &[&now(), &user, &ip, &method, &(ok as i64)],
    ) {
        eprintln!("auth: a sign-in is not in the list of sign-ins: {}", e);
    }
    app.db.note_log_row();
}
