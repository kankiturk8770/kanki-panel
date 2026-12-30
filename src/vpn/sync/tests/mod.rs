//! Tests
use super::*;

mod after_limit;
mod drain;
mod hy2_code;
mod round;

fn after_limit_of(app: &App, uid: i64) -> serde_json::Value {
    after_limit_all(app)
        .remove(&uid.to_string())
        .unwrap_or_default()
}
