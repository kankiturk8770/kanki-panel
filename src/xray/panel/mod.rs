//! The panel side of Xray: inbounds (VLESS / VMess / Trojan / Shadowsocks over TCP, WebSocket, gRPC,
//! HTTPUpgrade, XHTTP or mKCP, with TLS or REALITY), which servers run them, the Xray config each
//! server gets, and the share links in the subscription. The clients of every inbound are the panel's
//! own users who have Xray ticked: Xray has no users of its own.
mod api;
mod build;
#[cfg(test)]
mod cdn_tests;
mod client;
mod count;
mod inbounds;
mod links;
mod model;
mod more;
mod outs;
mod route;
mod status;
mod target;
#[cfg(test)]
mod tests;
mod warp;

pub use api::*;
pub use build::*;
pub use client::*;
pub use count::*;
pub use inbounds::*;
pub use links::*;
pub use model::*;
pub use more::*;
pub use outs::*;
pub use route::*;
pub use status::*;
pub use target::*;
pub use warp::*;

use super::XrayCfg;
use crate::api::err;
use crate::counted::Counted;
use crate::db::User;
use crate::guard;
use crate::places::Seen;
use crate::util::{csv, now, pct, rand_token, sha256_hex};
use crate::App;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

type St = State<Arc<App>>;
