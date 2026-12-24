//! Client certificates, against a server that turns away whoever has none. Every key is made for
//! one run of the test.

use api_er_core::certs::ClientCert;
use api_er_core::http::HttpDefaults;
use api_er_core::send::{Job, send};
use api_er_core::*;
use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair};
use rsa::pkcs1::EncodeRsaPrivateKey as _;
use rsa::pkcs8::{EncodePrivateKey as _, LineEnding};
use std::sync::Arc;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::server::WebPkiClientVerifier;
use tokio_rustls::rustls::{RootCertStore, ServerConfig, SupportedProtocolVersion, version};

struct Made {
    /// Who signs the certificates of the server's guests.
    ca: CertificateDer<'static>,
    cert: rcgen::Certificate,
    key: rsa::PrivateKey,
}

fn make() -> Made {
    let ca_key = KeyPair::generate().unwrap();
    let mut ca = CertificateParams::new(vec![]).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_cert = ca.self_signed(&ca_key).unwrap();
    let key = rsa::PrivateKey::new(&mut rand::rng(), 2048).unwrap();
    let pem = key.to_pkcs8_pem(LineEnding::LF).unwrap();
    let pair = KeyPair::from_pkcs8_pem_and_sign_algo(&pem, &rcgen::PKCS_RSA_SHA256).unwrap();
    let mut me = CertificateParams::new(vec!["barista.test".into()]).unwrap();
    me.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let cert = me.signed_by(&pair, &Issuer::new(ca, ca_key)).unwrap();
    Made { ca: ca_cert.der().clone(), cert, key }
}

/// Answers "hello" to guests with a certificate. `/away` sends them to another name.
#[allow(deprecated)] // `ring` is the smaller of the two, and fine for a test.
async fn server(ca: CertificateDer<'static>, tls: &'static SupportedProtocolVersion) -> u16 {
    let mut roots = RootCertStore::empty();
    roots.add(ca).unwrap();
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let guard =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build().unwrap();
    let own = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[tls])
        .unwrap()
        .with_client_cert_verifier(guard)
        .with_single_cert(
            vec![own.cert.der().clone()],
            PrivateKeyDer::try_from(own.signing_key.serialize_der()).unwrap(),
        )
        .unwrap();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let door = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    tokio::spawn(async move {
        loop {
            let (c, _) = l.accept().await.unwrap();
            let door = door.clone();
            tokio::spawn(async move {
                let Ok(mut c) = door.accept(c).await else { return };
                let mut b = [0; 4096];
                let n = c.read(&mut b).await.unwrap_or(0);
                let away = b[..n].starts_with(b"GET /away");
                let answer = if away {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: https://127.0.0.1:{port}/\r\nContent-Length: 0\r\n\r\n"
                    )
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_owned()
                };
                let _ = c.write_all(answer.as_bytes()).await;
                let _ = c.shutdown().await;
            });
        }
    });
    port
}

async fn call(url: String, certs: &[ClientCert]) -> Exchange {
    let d = HttpDefaults { verify_tls: false, certs: certs.to_vec().into(), ..Default::default() };
    let r = Request { url, ..Default::default() };
    send(Job::new(r, Inherited::default(), Default::default(), d)).await.0
}

#[tokio::test(flavor = "multi_thread")]
async fn every_kind_of_file_opens_the_door() {
    let made = make();
    let dir = tempfile::tempdir().unwrap();
    let put = |name: &str, data: &[u8]| {
        let p = dir.path().join(name);
        std::fs::write(&p, data).unwrap();
        p.to_string_lossy().into_owned()
    };
    let phrase = "oat milk";
    let cert = made.cert.pem();
    let new = made.key.to_pkcs8_pem(LineEnding::CRLF).unwrap();
    let old = made.key.to_pkcs1_pem(LineEnding::LF).unwrap();
    let locked = made.key.to_pkcs8_encrypted_pem(phrase, LineEnding::LF).unwrap();
    let pfx = {
        use p12_keystore::{Certificate, KeyStore, KeyStoreEntry, PrivateKey, PrivateKeyChain};
        let key = PrivateKey::from_der(made.key.to_pkcs8_der().unwrap().as_bytes()).unwrap();
        let certs = [Certificate::from_der(made.cert.der()).unwrap()];
        let mut store = KeyStore::new();
        store.add_entry("me", KeyStoreEntry::PrivateKeyChain(PrivateKeyChain::new("me", key, certs)));
        store.writer(phrase).write().unwrap()
    };
    let cert_file = put("cert.pem", cert.as_bytes());
    let both = put("both.pem", format!("{}\n{cert}", *new).as_bytes());
    let kinds = [
        ("pfx", put("me.pfx", &pfx), String::new()),
        ("pem and key", cert_file.clone(), put("new.pem", new.as_bytes())),
        ("one pem", both, String::new()),
        ("older key", cert_file.clone(), put("old.pem", old.as_bytes())),
        ("locked key", cert_file.clone(), put("locked.pem", locked.as_bytes())),
    ];
    for tls in [&version::TLS12, &version::TLS13] {
        let port = server(made.ca.clone(), tls).await;
        let url = format!("https://localhost:{port}/");
        assert!(call(url.clone(), &[]).await.error.is_some(), "nobody gets in without");
        for (kind, file, key) in &kinds {
            let (file, key) = (file.clone(), key.clone());
            let c =
                ClientCert { host: "localhost".into(), file, key, passphrase: phrase.into(), enabled: true };
            let x = call(url.clone(), std::slice::from_ref(&c)).await;
            assert_eq!(x.error, None, "{kind} {tls:?}");
            assert_eq!(x.response.unwrap().text(), "hello");
            // It is for this host only, and is not taken along to another.
            let x = call(format!("https://127.0.0.1:{port}/"), std::slice::from_ref(&c)).await;
            assert!(x.error.is_some(), "{kind}");
            let x = call(format!("{url}away"), &[c]).await;
            assert_eq!((x.error.clone(), x.status()), (None, 302), "{kind}");
        }
    }
    let wrong = |file: &str, key: &str| ClientCert {
        host: "localhost".into(),
        file: file.into(),
        key: key.into(),
        passphrase: "cow".into(),
        enabled: true,
    };
    for c in [wrong(&kinds[0].1, ""), wrong(&cert_file, &kinds[4].2)] {
        let e = call("https://localhost:1/".into(), &[c]).await.error.unwrap();
        assert!(e.contains("passphrase"), "{e}");
    }
}
