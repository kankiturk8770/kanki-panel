//! Tests of `pin`
use super::*;
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kanki-pin-test-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn self_signed(host: &str) -> CertificateDer<'static> {
    let k = rcgen::KeyPair::generate().unwrap();
    rcgen::CertificateParams::new(vec![host.to_string()])
        .unwrap()
        .self_signed(&k)
        .unwrap()
        .der()
        .clone()
}

fn check(
    p: &Pinned,
    cert: &CertificateDer<'static>,
    chain: &[CertificateDer<'static>],
    host: &str,
) -> Result<(), rustls::Error> {
    let name = ServerName::try_from(host.to_string()).unwrap();
    p.verify_server_cert(cert, chain, &name, &[], UnixTime::now())
        .map(|_| ())
}

struct Ca {
    key: rcgen::KeyPair,
    cert: rcgen::Certificate,
}

impl Ca {
    fn new() -> Ca {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let cert = p.self_signed(&key).unwrap();
        Ca { key, cert }
    }
    fn roots(&self) -> rustls::RootCertStore {
        let mut r = rustls::RootCertStore::empty();
        r.add(self.cert.der().clone()).unwrap();
        r
    }
    fn leaf(&self, host: &str) -> CertificateDer<'static> {
        let k = rcgen::KeyPair::generate().unwrap();
        let mut p = rcgen::CertificateParams::new(vec![host.to_string()]).unwrap();
        p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        p.signed_by(&k, &self.cert, &self.key)
            .unwrap()
            .der()
            .clone()
    }
}

#[test]
fn the_spki_is_read_out_of_the_certificate() {
    let k = rcgen::KeyPair::generate().unwrap();
    let c = rcgen::CertificateParams::new(vec!["a.example.com".to_string()])
        .unwrap()
        .self_signed(&k)
        .unwrap();
    assert_eq!(spki_der(c.der()), Some(k.public_key_der().as_slice()));
    let pin = spki_pin(c.der()).unwrap();
    assert!(valid_spki_pin(&pin), "{}", pin);
    // the same key in another certificate: the same pin
    let c2 = rcgen::CertificateParams::new(vec!["b.example.com".to_string()])
        .unwrap()
        .self_signed(&k)
        .unwrap();
    assert_eq!(spki_pin(c2.der()), Some(pin));
    assert!(spki_der(b"\x30\x03\x02\x01").is_none());
    assert!(spki_der(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]).is_none());
    assert!(parse_pin("spki:sha256//short\n").is_none());
}

#[test]
fn a_self_signed_pin_is_not_replaced_by_a_ca_valid_certificate() {
    let ca = Ca::new();
    let d = dir("self");
    let file = d.join("panel.pin");
    let p = Pinned::with_roots(file.clone(), ca.roots());
    let first = self_signed("panel.example.com");
    assert!(check(&p, &first, &[], "panel.example.com").is_ok());
    assert_eq!(
        read_pin(&file),
        Ok(Some(PinState::Spki {
            pin: spki_pin(first.as_ref()).unwrap(),
            ca: false
        }))
    );
    // someone got a CA-valid certificate for the name: refused (before 3.69 it became the pin)
    let e = check(&p, &ca.leaf("panel.example.com"), &[], "panel.example.com").unwrap_err();
    assert!(e.to_string().contains(MISMATCH), "{}", e);
    assert_eq!(
        read_pin(&file),
        Ok(Some(PinState::Spki {
            pin: spki_pin(first.as_ref()).unwrap(),
            ca: false
        }))
    );
    // another self-signed one: refused; the pinned one still passes
    assert!(check(
        &p,
        &self_signed("panel.example.com"),
        &[],
        "panel.example.com"
    )
    .is_err());
    assert!(check(&p, &first, &[], "panel.example.com").is_ok());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_ca_pin_follows_renewals_but_not_a_self_signed_impostor() {
    let ca = Ca::new();
    let d = dir("ca");
    let file = d.join("panel.pin");
    let p = Pinned::with_roots(file.clone(), ca.roots());
    let first = ca.leaf("panel.example.com");
    assert!(check(&p, &first, &[], "panel.example.com").is_ok());
    assert_eq!(
        read_pin(&file),
        Ok(Some(PinState::Spki {
            pin: spki_pin(first.as_ref()).unwrap(),
            ca: true
        }))
    );
    // certbot renewed with a new key: taken and pinned
    let renewed = ca.leaf("panel.example.com");
    assert!(check(&p, &renewed, &[], "panel.example.com").is_ok());
    assert_eq!(
        read_pin(&file),
        Ok(Some(PinState::Spki {
            pin: spki_pin(renewed.as_ref()).unwrap(),
            ca: true
        }))
    );
    // a self-signed certificate (not CA-valid) with another key: refused
    assert!(check(
        &p,
        &self_signed("panel.example.com"),
        &[],
        "panel.example.com"
    )
    .is_err());
    // CA-valid but for another name: not CA-valid for this one, so the key must match: refused
    assert!(check(&p, &ca.leaf("evil.example.com"), &[], "panel.example.com").is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_pin_given_beforehand_is_the_only_one_taken_from_the_first_contact() {
    let d = dir("preset");
    let file = d.join("panel.pin");
    let real = self_signed("panel.example.com");
    preset(&file, &spki_pin(real.as_ref()).unwrap(), false).unwrap();
    let p = Pinned::load(file.clone());
    // a man in the middle at the very first contact: refused (no TOFU any more)
    assert!(check(
        &p,
        &self_signed("panel.example.com"),
        &[],
        "panel.example.com"
    )
    .is_err());
    assert!(check(&p, &real, &[], "panel.example.com").is_ok());
    assert!(preset(&file, "sha256//not-a-pin", false).is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_pin_file_of_before_is_upgraded_on_its_first_match() {
    let d = dir("legacy");
    let file = d.join("node.pin");
    std::fs::create_dir_all(&d).unwrap();
    let cert = self_signed("node.example.com");
    std::fs::write(&file, format!("{}\n", Pinned::fingerprint(&cert))).unwrap();
    let p = Pinned::load(file.clone());
    assert!(check(
        &p,
        &self_signed("node.example.com"),
        &[],
        "node.example.com"
    )
    .is_err());
    assert!(check(&p, &cert, &[], "node.example.com").is_ok());
    assert_eq!(
        read_pin(&file),
        Ok(Some(PinState::Spki {
            pin: spki_pin(cert.as_ref()).unwrap(),
            ca: false
        }))
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_pin_file_that_cannot_be_read_or_holds_no_pin_refuses_every_certificate() {
    let d = dir("closed");
    let file = d.join("node.pin");
    let p = Pinned::load(file.clone());
    let first = self_signed("node.example.com");
    assert!(check(&p, &first, &[], "node.example.com").is_ok());
    // damaged or emptied: no new pin is taken from whoever answers next
    for bad in ["", "garbage\n", "spki:sha256//short\n"] {
        std::fs::write(&file, bad).unwrap();
        let other = self_signed("node.example.com");
        assert!(
            check(&p, &other, &[], "node.example.com")
                .unwrap_err()
                .to_string()
                .contains(MISMATCH),
            "{:?}",
            bad
        );
        assert!(
            check(&p, &first, &[], "node.example.com").is_err(),
            "{:?}",
            bad
        );
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            bad,
            "the file is left for the admin"
        );
    }
    // a directory where the file should be: it cannot be read, refused the same way
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir_all(&file).unwrap();
    assert!(read_pin(&file).is_err());
    assert!(check(&p, &first, &[], "node.example.com").is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn self_signed_is_pinned_on_first_use() {
    let d = dir("tofu");
    let file = d.join("node.pin");
    let p = Pinned::load(file.clone());
    let first = self_signed("node.example.com");
    assert!(check(&p, &first, &[], "node.example.com").is_ok());
    assert!(check(&p, &first, &[], "node.example.com").is_ok());
    // a different certificate is refused
    let second = self_signed("node.example.com");
    let e = check(&p, &second, &[], "node.example.com").unwrap_err();
    assert!(e.to_string().contains(MISMATCH));
    // deleting the pin file resets it without a restart
    std::fs::remove_file(&file).unwrap();
    assert!(check(&p, &second, &[], "node.example.com").is_ok());
    assert_eq!(
        read_pin(&file),
        Ok(Some(PinState::Spki {
            pin: spki_pin(second.as_ref()).unwrap(),
            ca: false
        }))
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test]
async fn reqwest_error_shows_the_mismatch() {
    // a TLS server with a self-signed certificate, and a pin of another one
    let k = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["localhost".to_string()])
        .unwrap()
        .self_signed(&k)
        .unwrap();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(k.serialize_der().into());
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert.der().clone()], key)
    .unwrap();
    let acc = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let _ = acc.accept(s).await;
        }
    });
    let d = dir("reqwest");
    std::fs::create_dir_all(&d).unwrap();
    let file = d.join("x.pin");
    preset(
        &file,
        &spki_pin(self_signed("localhost").as_ref()).unwrap(),
        false,
    )
    .unwrap();
    let c = pinned_client(&file, std::time::Duration::from_secs(5));
    let e = c
        .get(format!("https://localhost:{}/", port))
        .send()
        .await
        .unwrap_err();
    assert!(mismatch_of(&e).is_some(), "{}", error_text(&e));
    let _ = std::fs::remove_dir_all(&d);
}

/// The panel reads its own pin the way a new server will see it
#[tokio::test]
async fn the_probe_reads_the_key_and_the_ca_state() {
    let ca = Ca::new();
    let k = rcgen::KeyPair::generate().unwrap();
    let mut p = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
    p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let leaf = p.signed_by(&k, &ca.cert, &ca.key).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(k.serialize_der().into());
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![leaf.der().clone()], key)
    .unwrap();
    let acc = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let _ = acc.accept(s).await;
        }
    });
    let (pin, ca_ok) = probe("localhost", port, Some(ca.roots())).await.unwrap();
    assert_eq!(pin, spki_pin(leaf.der()).unwrap());
    assert!(ca_ok);
    // the same certificate without its CA among the roots: pinned as self-signed
    let (pin2, ca2) = probe("localhost", port, Some(rustls::RootCertStore::empty()))
        .await
        .unwrap();
    assert_eq!((pin2, ca2), (pin, false));
    // nothing listens: an error, not a pin
    assert!(probe("127.0.0.1", 1, None).await.is_err());
}

#[test]
fn mismatch_is_found_in_the_error_chain() {
    let inner = std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        rustls::Error::General(format!("{}: x", MISMATCH)),
    );
    let outer = std::io::Error::other(inner);
    assert_eq!(
        mismatch_of(&outer).as_deref(),
        Some("certificate pin mismatch: x")
    );
    assert!(mismatch_of(&std::io::Error::other("timed out")).is_none());
}
