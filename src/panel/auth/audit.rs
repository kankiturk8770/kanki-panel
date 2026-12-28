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

/// The id of the first audit row whose chain does not follow from the row before it (None = intact). Rows
/// written before 3.68 (no chain) and the oldest kept row (its parent was trimmed) start the check.
/// A log that cannot be read is not called intact: the error is the answer.
pub fn audit_broken(app: &App) -> Result<Option<i64>, String> {
    type Row = (
        i64,
        i64,
        String,
        String,
        String,
        i64,
        String,
        String,
        String,
    );
    let rows: Vec<Row> = app
        .db
        .with(|c| -> rusqlite::Result<Vec<Row>> {
            let mut st = c.prepare(
                "SELECT id,ts,actor,method,path,status,ip,detail,chain FROM audit ORDER BY id",
            )?;
            let it = st.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            })?;
            it.collect()
        })
        .map_err(|e| format!("the audit log cannot be read: {}", e))?;
    let mut prev: Option<String> = None;
    for (id, ts, actor, method, path, status, ip, detail, chain) in rows {
        if chain.is_empty() {
            prev = None;
            continue;
        }
        if let Some(p) = &prev {
            if audit_link(p, ts, &actor, &method, &path, status, &ip, &detail) != chain {
                return Ok(Some(id));
            }
        }
        prev = Some(chain);
    }
    Ok(None)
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
