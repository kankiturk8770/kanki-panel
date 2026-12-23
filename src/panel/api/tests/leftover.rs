use super::{leftover_round, leftovers, save_leftovers, Leftover, LEFTOVER_TTL};

/// 3.85: a deleted node given up on leaves no certificate pin behind; one whose address a new node took keeps
/// the address's pin (the new node's) and loses only its own id's
#[tokio::test]
async fn an_expired_leftover_takes_its_pins_along() {
    let data = std::env::temp_dir().join(format!("kanki-pins-{}", crate::util::rand_token(8)));
    let app = crate::test_app_env(&[("DATA_DIR", &data.to_string_lossy())]);
    let dir = data.join("nodepins");
    assert!(std::fs::create_dir_all(&dir).is_ok());
    let pin = |k: &str| app.node_pin_file(k);
    for k in [
        "old",
        "https://10.9.9.9:2096",
        "gone2",
        "https://10.8.8.8:2096",
    ] {
        assert!(std::fs::write(pin(k), b"x").is_ok());
    }
    assert!(app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token) VALUES('new','new','https://10.8.8.8:2096','','t')", &[]).is_ok());
    let at = crate::util::now() - LEFTOVER_TTL - 5;
    let l = |id: &str, a: &str| Leftover {
        id: id.into(),
        name: id.into(),
        address: a.into(),
        token: "t".into(),
        insecure: true,
        at,
    };
    save_leftovers(
        &app,
        &[
            l("old", "https://10.9.9.9:2096"),
            l("gone2", "https://10.8.8.8:2096"),
        ],
    );
    leftover_round(&app).await;
    assert!(leftovers(&app).is_empty());
    assert!(
        !pin("old").exists() && !pin("https://10.9.9.9:2096").exists(),
        "the expired node's pins are gone"
    );
    assert!(!pin("gone2").exists(), "the old id's pin is gone");
    assert!(
        pin("https://10.8.8.8:2096").exists(),
        "the address's pin belongs to the node added again"
    );
    assert!(std::fs::remove_dir_all(&data).is_ok());
}
