//! Shared helpers: time, random, hashing, TOTP, CIDR, encoding, QR
use axum::http::HeaderMap;
use hmac::{Hmac, Mac};
use rand::Rng;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{SystemTime, UNIX_EPOCH};

mod dates;
mod files;
mod names;
mod net;
mod password;
mod program;
mod redact;
#[cfg(test)]
mod tests;
mod text;

pub use dates::*;
pub use files::*;
pub use names::*;
pub use net::*;
pub use password::*;
pub use program::*;
pub use redact::*;
pub use text::*;
