use crate::nodecall::{remote_info_res, NODE_ANSWER_MAX};
use axum::body::{Body, Bytes};
use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use serde_json::json;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// A «node» on this machine that answers with `r`
async fn fake(r: Router) -> (String, tokio::task::JoinHandle<std::io::Result<()>>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    (addr, tokio::spawn(async move { axum::serve(l, r).await }))
}

/// A server that was taken over cannot fill the panel's memory: its answer is dropped at the limit, whether it names its
/// length or just goes on sending
#[tokio::test]
async fn an_answer_without_end_is_dropped_at_the_limit() {
    const PIECE: usize = 1 << 20;
    let pieces = NODE_ANSWER_MAX / PIECE + 16;
    let going_on = move || async move {
        let one = Bytes::from(vec![b' '; PIECE]);
        let s = futures_util::stream::iter(
            (0..pieces).map(move |_| Ok::<_, std::io::Error>(one.clone())),
        );
        Body::from_stream(s)
    };
    let named = move || async move { vec![b' '; pieces * PIECE] };
    for r in [get(going_on), get(named)] {
        let (addr, node) = fake(Router::new().route("/agent/info", r)).await;
        let e = remote_info_res(&crate::test_app(), &addr, TOKEN, false)
            .await
            .unwrap_err();
        node.abort();
        assert!(e.contains("larger than"), "{}", e);
    }
}

/// A server whose clock is wrong refuses every request of the panel, unsigned. The admin is told that, not only that the
/// answer has no signature (it read like somebody in the middle); the answer itself still counts for nothing
#[tokio::test]
async fn a_server_with_a_wrong_clock_is_named_as_such() {
    let refuse = || async {
        (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({ "error": "expired request" })),
        )
    };
    let (addr, node) = fake(Router::new().route("/agent/info", get(refuse))).await;
    // a server that never signed an answer yet, and one that did
    for signed_before in [false, true] {
        let panel = crate::test_app();
        if signed_before {
            let m = json!({ addr.clone(): { "signed": true, "replies": true } });
            panel.db.set("node_sig", &m.to_string());
        }
        let e = remote_info_res(&panel, &addr, TOKEN, false)
            .await
            .unwrap_err();
        assert!(e.contains("clock"), "{}", e);
    }
    node.abort();
    // what a server says about itself is cut and cleaned before it is shown
    let long = format!("<b>{}\u{7}", "x".repeat(5000));
    let (addr, node) = fake(Router::new().route(
        "/agent/info",
        get(move || async move {
            (
                StatusCode::BAD_GATEWAY,
                axum::Json(json!({ "error": long })),
            )
        }),
    ))
    .await;
    let e = remote_info_res(&crate::test_app(), &addr, TOKEN, false)
        .await
        .unwrap_err();
    node.abort();
    assert!(e.contains("502") && e.contains("xxx"), "{}", e);
    assert!(
        e.len() < 400 && !e.contains('<') && !e.contains('\u{7}'),
        "{}",
        e
    );
}
