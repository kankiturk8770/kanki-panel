//! The HTTP client of the kanki-tunnel controller: its URL, admin key and certificate pin are one sealed setting
//! (`tunnel_api`); TLS accepts exactly the pinned certificate (SHA-256 of the whole certificate, as
//! `kanki-tunnel pin` prints it) and still checks the handshake signatures.
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;

/// The setting (sealed at rest: it holds the admin key)
pub const SETTING: &str = "tunnel_api";
/// The controller's admin key is at least this long (as the controller itself demands)
const MIN_KEY: usize = 32;
const MAX_KEY: usize = 256;
const MAX_URL: usize = 255;
/// One call may take this long
const TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// The largest answer read from the controller
const MAX_ANSWER: usize = 8 << 20;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct ApiCfg {
    /// https://host:port
    pub url: String,
    pub key: String,
    /// 64 hex digits
    pub pin: String,
}

impl ApiCfg {
    pub fn is_set(&self) -> bool {
        !self.url.is_empty()
    }

    /// Checks every part (an empty config is valid: tunnels are off)
    pub fn check(&self) -> Result<(), String> {
        if !self.is_set() && self.key.is_empty() && self.pin.is_empty() {
            return Ok(());
        }
        url_ok(&self.url)?;
        if self.key.len() < MIN_KEY
            || self.key.len() > MAX_KEY
            || !self
                .key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err(format!(
                "the API key is {}..{} of [A-Za-z0-9-_] (KT_API_KEY in /etc/kanki-tunnel/controller.env)",
                MIN_KEY, MAX_KEY
            ));
        }
        clean_pin(&self.pin).map(|_| ())
    }
}

fn url_ok(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or("the controller URL starts with https://")?;
    if url.len() > MAX_URL
        || rest.is_empty()
        || rest.contains(['/', '@', '?', '#', ' '])
        || !rest.contains(':')
    {
        return Err("the controller URL is https://host:port, nothing after it".into());
    }
    Ok(())
}

/// A pin as 64 lowercase hex digits (colons allowed in the input)
pub fn clean_pin(pin: &str) -> Result<String, String> {
    let p: String = pin
        .chars()
        .filter(|c| *c != ':')
        .collect::<String>()
        .to_ascii_lowercase();
    if p.len() == 64 && p.bytes().all(|c| c.is_ascii_hexdigit()) {
        Ok(p)
    } else {
        Err("the pin is the SHA-256 of the controller's certificate: 64 hex digits (kanki-tunnel pin)".into())
    }
}

pub fn settings(app: &crate::App) -> ApiCfg {
    app.db.json(SETTING)
}

/// `settings` for a caller that must not take settings that cannot be read for «not connected»
pub(crate) fn read(app: &crate::App) -> Result<ApiCfg, String> {
    Ok(app.db.read_json(SETTING)?.unwrap_or_default())
}

pub fn save(app: &crate::App, c: &ApiCfg) -> Result<(), String> {
    c.check()?;
    app.db.save_json(SETTING, c);
    Ok(())
}

#[derive(Debug)]
struct Pinned {
    pin: Vec<u8>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let got = Sha256::digest(end_entity.as_ref());
        if self.pin.len() == got.len()
            && self
                .pin
                .iter()
                .zip(got.iter())
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                == 0
        {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "the tunnel controller's certificate does not match the pin".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub struct Client {
    http: reqwest::Client,
    base: String,
    key: String,
}

impl Client {
    /// The client of the configured controller (None = no controller set: the panel has no tunnels). Settings that
    /// cannot be read are an error: taken for none, every tunnel left the panel's copy and the subscription
    pub fn of(app: &crate::App) -> Result<Option<Client>, String> {
        let c = read(app)?;
        if !c.is_set() {
            return Ok(None);
        }
        Client::new(&c).map(Some)
    }

    pub fn new(c: &ApiCfg) -> Result<Client, String> {
        c.check()?;
        let pin = hex::decode(clean_pin(&c.pin)?).map_err(|e| e.to_string())?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS: {}", e))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned { pin, provider }))
            .with_no_client_auth();
        let http = reqwest::Client::builder()
            .use_preconfigured_tls(tls)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("HTTP client: {}", e))?;
        Ok(Client {
            http,
            base: c.url.trim_end_matches('/').to_string(),
            key: c.key.clone(),
        })
    }

    /// One call: (status, JSON answer). A network failure is an Err; an HTTP error is a status.
    pub async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), String> {
        let mut rq = self
            .http
            .request(method, format!("{}{}", self.base, path))
            .bearer_auth(&self.key);
        if let Some(b) = body {
            rq = rq.json(b);
        }
        let mut rs = rq.send().await.map_err(|e| {
            format!(
                "the tunnel controller is not reachable: {}",
                crate::pin::error_text(&e)
            )
        })?;
        let status = rs.status().as_u16();
        let mut buf = Vec::new();
        while let Some(chunk) = rs
            .chunk()
            .await
            .map_err(|e| format!("the tunnel controller's answer broke off: {}", e))?
        {
            if buf.len() + chunk.len() > MAX_ANSWER {
                return Err("the tunnel controller's answer is too large".into());
            }
            buf.extend_from_slice(&chunk);
        }
        let v = if buf.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&buf)
                .map_err(|e| format!("the tunnel controller's answer is not JSON: {}", e))?
        };
        Ok((status, v))
    }

    /// GET that must succeed, read as `T`
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let (st, v) = self.call(reqwest::Method::GET, path, None).await?;
        if st != 200 {
            return Err(error_of(st, &v));
        }
        serde_json::from_value(v).map_err(|e| format!("{}: unexpected answer: {}", path, e))
    }
}

/// The controller's own error text, or the status
pub fn error_of(status: u16, v: &Value) -> String {
    match v["error"].as_str() {
        Some(e) => format!("tunnel controller: {}", e),
        None => format!("tunnel controller answered {}", status),
    }
}
