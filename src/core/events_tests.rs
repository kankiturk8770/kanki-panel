//! Tests of `events`
use super::*;

fn rows(app: &App) -> Vec<(String, i64, i64, String)> {
    app.db
        .rows("SELECT kind,open,n,args FROM events ORDER BY id", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap()
}

fn down(sid: &str, ok: bool) -> Vec<Look> {
    vec![Look::new(
        "server_offline",
        sid,
        sid,
        ERROR,
        ok,
        json!({ "last": 5 }),
    )]
}

/// A problem opens after some bad looks, names what was done to the server just before, and closes by itself
#[test]
fn a_problem_opens_with_its_cause_and_closes_when_it_is_over() {
    let app = crate::test_app();
    let sid = crate::util::rand_token(8);
    acted(&app, &sid, "update");
    let t = now() + 60;
    for i in 0..2 {
        round(&app, down(&sid, false), t + i * 20).unwrap();
    }
    assert!(rows(&app).iter().all(|r| r.0 != "server_offline"));
    round(&app, down(&sid, false), t + 40).unwrap();
    let r = rows(&app);
    let e = r.iter().find(|r| r.0 == "server_offline").unwrap();
    assert_eq!(e.1, 1);
    let a: Value = serde_json::from_str(&e.3).unwrap();
    assert_eq!(a["after"]["what"], "update");
    assert!(a["after"]["secs"].as_i64().unwrap() <= 61);
    // it lasts: still one row, and its cause stays
    round(&app, down(&sid, false), t + 200).unwrap();
    assert_eq!(rows(&app).len(), r.len());
    assert!(rows(&app).last().unwrap().3.contains("update"));
    round(&app, down(&sid, true), t + 220).unwrap();
    assert_eq!(rows(&app).last().unwrap().1, 0);
    // a hiccup of one look is no problem
    round(&app, down(&sid, false), t + 240).unwrap();
    round(&app, down(&sid, true), t + 260).unwrap();
    assert_eq!(rows(&app).len(), r.len());
}

/// The server was deleted: its open problem closes even though nobody looks at it any more, then nothing is left
#[test]
fn a_gone_server_leaves_no_event() {
    let app = crate::test_app();
    let sid = crate::util::rand_token(8);
    let t = now();
    for i in 0..3 {
        round(&app, down(&sid, false), t + i * 20).unwrap();
    }
    assert_eq!(rows(&app).last().unwrap().1, 1);
    round(&app, vec![], t + 60).unwrap();
    assert_eq!(rows(&app).last().unwrap().1, 0);
    note(&app, INFO, &sid, "action", json!({ "what": "reboot" }));
    note(&app, INFO, "", "action", json!({ "what": "logs_all" }));
    acted(&app, &sid, "update");
    let n = keep_only(&app, |s| s != sid, |_| true).unwrap();
    // its problem, the two things done to it; the panel's own row stays
    assert_eq!((n, rows(&app).len()), (3, 1));
    assert!(!mem().acts.contains_key(&sid));
}

/// Only a part of a server was deleted (its VPN, its Xray, an inbound, a tunnel): that part's rows go, the rest stay
#[test]
fn a_deleted_part_of_a_server_takes_its_own_events_only() {
    let app = crate::test_app();
    let t = now();
    let bad = |kind, id: &str, sid: &str| Look::new(kind, id, sid, ERROR, false, json!({}));
    let all = || {
        vec![
            bad("core_down", "s1:wg", "s1"),
            bad("vpn_unreachable", "s1", "s1"),
            bad("core_down", "s2:wg", "s2"),
            bad("xray_down", "s1", "s1"),
            bad("open_relay", "ib-gone", "s2"),
            bad("disk_full", "s1", "s1"),
            bad("tunnel_down", "t1", "s1"),
            bad("tunnel_bad", "t2", "s1"),
        ]
    };
    for i in 0..3 {
        round(&app, all(), t + i * 20).unwrap();
    }
    assert_eq!(rows(&app).len(), 8);
    // s1 keeps its agent and lost its VPN; nobody runs Xray; every server is still there
    keep_only(&app, |_| true, |s| s != "s1").unwrap();
    let kinds = |app: &App| -> Vec<String> { rows(app).into_iter().map(|r| r.0).collect() };
    assert_eq!(
        kinds(&app),
        ["core_down", "disk_full", "tunnel_down", "tunnel_bad"]
    );
    keep_tunnels(&app, &HashSet::from(["t2".to_string()])).unwrap();
    assert_eq!(kinds(&app), ["core_down", "disk_full", "tunnel_bad"]);
}

#[test]
fn the_same_note_counts_up_and_the_table_stays_small() {
    let app = crate::test_app();
    for _ in 0..5 {
        note(&app, INFO, "s", "action", json!({ "what": "cores" }));
    }
    note(&app, INFO, "s", "action", json!({ "what": "ports" }));
    let r = rows(&app);
    assert_eq!((r.len(), r[0].2, r[1].2), (2, 5, 1));
    app.db
        .immediate(|c| {
            for i in 0..KEEP + 50 {
                c.execute(
                    "INSERT INTO events(ts,last,level,kind,key) VALUES(?1,?1,1,'x',?2)",
                    rusqlite::params![now(), i.to_string()],
                )
                .map_err(|e| e.to_string())?;
            }
            // an old one that is over, and an old problem that still lasts
            c.execute("INSERT INTO events(ts,last,level,kind,key,open) VALUES(1,1,3,'old','o1',0),(1,1,3,'lasts','o2',1)", [])
                .map_err(|e| e.to_string())?;
            Ok(())
        })
        .unwrap();
    trim(&app, now()).unwrap();
    assert!(app.db.count("SELECT COUNT(*) FROM events") <= KEEP + 1);
    assert_eq!(
        app.db.count("SELECT COUNT(*) FROM events WHERE kind='old'"),
        0
    );
    assert_eq!(
        app.db
            .count("SELECT COUNT(*) FROM events WHERE kind='lasts'"),
        1
    );
}

/// Only an admin reads or clears the events; clearing keeps what is still wrong
#[tokio::test]
async fn the_events_are_the_admins_and_clearing_keeps_open_problems() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let t = now();
    for i in 0..3 {
        round(&app, down("s1", false), t + i * 20).unwrap();
    }
    note(&app, INFO, "s1", "action", json!({ "what": "cores" }));
    let call = |method: &str, auth: String| {
        let r = axum::http::Request::builder()
            .method(method)
            .uri("/api/events?limit=10")
            .header("authorization", auth)
            .header("x-forwarded-for", "203.0.113.99")
            .body(axum::body::Body::empty())
            .unwrap();
        let app = app.clone();
        async move {
            let res = crate::api::master_router(app).oneshot(r).await.unwrap();
            let st = res.status().as_u16();
            let b = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (st, serde_json::from_slice::<Value>(&b).unwrap_or(json!({})))
        }
    };
    assert_eq!(call("GET", "Bearer nope".into()).await.0, 401);
    assert_eq!(call("DELETE", "Bearer nope".into()).await.0, 401);
    let me = format!("Bearer {}", crate::auth::test_session(&app));
    let (st, v) = call("GET", me.clone()).await;
    assert_eq!((st, v["open"].as_i64()), (200, Some(1)), "{}", v);
    // what is still wrong comes first
    assert_eq!(v["events"][0]["kind"], "server_offline");
    assert_eq!(call("DELETE", me.clone()).await.0, 200);
    let (_, v) = call("GET", me).await;
    assert_eq!(v["events"].as_array().unwrap().len(), 1);
}
