//! Certificates that say who is calling, for the servers that ask.

use anyhow::{Context as _, Result, bail};
use base64::{Engine as _, prelude::BASE64_STANDARD as B64};
use serde::{Deserialize, Serialize};
use std::path::Path;
use url::Url;

/// The `type` is what seals its passphrase on disk, see `vault.rs`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "certificate")]
pub struct ClientCert {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// `api.example.com`, `*.example.com`, and either with a `:port`.
    #[serde(default)]
    pub host: String,
    /// A PFX or P12 file with both, or a PEM file with the certificate.
    #[serde(default)]
    pub file: String,
    /// The PEM file with the key. Empty when `file` has it.
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub passphrase: String,
}

fn yes() -> bool {
    true
}

impl Default for ClientCert {
    fn default() -> Self {
        let none = String::new;
        Self { enabled: true, host: none(), file: none(), key: none(), passphrase: none() }
    }
}

impl ClientCert {
    pub fn is_pfx(&self) -> bool {
        let end = Path::new(self.file.trim()).extension().map(|e| e.to_string_lossy().to_lowercase());
        end.is_some_and(|e| e == "pfx" || e == "p12")
    }

    /// How well it fits, if it does. The more exact, the higher.
    fn fits(&self, host: &str, port: Option<u16>) -> Option<usize> {
        let want = self.host.trim().to_lowercase();
        // Pasted whole, an address still names its host.
        let want = want.split_once("://").map_or(want.as_str(), |w| w.1).split('/').next()?;
        let (name, at) = match want.rsplit_once(':') {
            Some((name, p)) if p.parse::<u16>().is_ok() => (name, p.parse::<u16>().ok()),
            _ => (want, None),
        };
        if name.is_empty() || self.file.trim().is_empty() || (at.is_some() && at != port) {
            return None;
        }
        let exact = name == host;
        let below = name
            .strip_prefix('*')
            .is_some_and(|end| end.is_empty() || (end.starts_with('.') && host.ends_with(end)));
        (exact || below).then_some(name.len() * 2 + at.is_some() as usize + if exact { 1000 } else { 0 })
    }

    /// When its files last changed, so a renewed one is read again.
    pub fn stamp(&self) -> Vec<Option<std::time::SystemTime>> {
        let of = |p: &str| std::fs::metadata(p.trim()).and_then(|m| m.modified()).ok();
        vec![of(&self.file), of(&self.key)]
    }

    pub fn identity(&self) -> Result<reqwest::Identity> {
        let read = |p: &str| {
            std::fs::read(p.trim()).with_context(|| format!("Cannot read the certificate file {}", p.trim()))
        };
        let file = read(&self.file)?;
        if self.is_pfx() {
            return reqwest::Identity::from_pkcs12_der(&file, &self.passphrase)
                .with_context(|| format!("Cannot open {}. Is the passphrase right?", self.file.trim()));
        }
        let key = if self.key.trim().is_empty() { file.clone() } else { read(&self.key)? };
        let key = key_of(&String::from_utf8_lossy(&key), &self.passphrase)?;
        let certs = blocks(&String::from_utf8_lossy(&file), "CERTIFICATE");
        if certs.is_empty() {
            bail!("There is no certificate in {}. Choose a PEM, PFX or P12 file", self.file.trim());
        }
        reqwest::Identity::from_pkcs8_pem(certs.join("\n").as_bytes(), key.as_bytes()).with_context(|| {
            let how = "Windows takes only RSA keys from PEM files, others from a PFX file";
            let hint = if cfg!(windows) { how } else { "Do the two belong together?" };
            format!("Cannot use the certificate and key of {}. {hint}", self.file.trim())
        })
    }
}

/// The one for this address: an exact name before `*`, else the first in the list.
pub fn choose<'a>(all: &'a [ClientCert], url: &Url) -> Option<&'a ClientCert> {
    if url.scheme() != "https" {
        return None;
    }
    let host = url.host_str()?.to_lowercase();
    let port = url.port_or_known_default();
    let fits = all.iter().filter(|c| c.enabled).filter_map(|c| Some((c.fits(&host, port)?, c)));
    // Of equals `max_by_key` takes the last.
    fits.rev().max_by_key(|c| c.0).map(|c| c.1)
}

/// The parts of a PEM file with this name, whole.
fn blocks(text: &str, name: &str) -> Vec<String> {
    let (from, to) = (format!("-----BEGIN {name}-----"), format!("-----END {name}-----"));
    let mut out = vec![];
    let mut rest = text;
    while let Some(i) = rest.find(&from) {
        let Some(n) = rest[i..].find(&to) else { break };
        out.push(rest[i..i + n + to.len()].replace('\r', ""));
        rest = &rest[i + n + to.len()..];
    }
    out
}

fn pem(name: &str, der: &[u8]) -> String {
    let text = B64.encode(der);
    let lines: Vec<&str> = (0..text.len()).step_by(64).map(|i| &text[i..text.len().min(i + 64)]).collect();
    format!("-----BEGIN {name}-----\n{}\n-----END {name}-----\n", lines.join("\n"))
}

/// The private key in the one form the system takes.
fn key_of(text: &str, passphrase: &str) -> Result<String> {
    if let Some(k) = blocks(text, "PRIVATE KEY").pop() {
        return Ok(k + "\n");
    }
    if let Some(k) = blocks(text, "ENCRYPTED PRIVATE KEY").pop() {
        let der = body(&k)?;
        let locked = pkcs8::EncryptedPrivateKeyInfoRef::try_from(der.as_slice())
            .map_err(|e| anyhow::anyhow!("The private key is damaged: {e}"))?;
        let open = locked
            .decrypt(passphrase)
            .map_err(|_| anyhow::anyhow!("The passphrase does not open the private key"))?;
        return Ok(pem("PRIVATE KEY", open.as_bytes()));
    }
    if let Some(k) = blocks(text, "RSA PRIVATE KEY").pop() {
        if k.contains("ENCRYPTED") {
            bail!("This key is locked in an old way. Save it again with: openssl pkcs8 -topk8 -in key.pem");
        }
        return Ok(pem("PRIVATE KEY", &wrapped(&body(&k)?)));
    }
    if text.contains("PRIVATE KEY-----") {
        bail!(
            "This kind of private key is not supported. Put it in a PFX file, or run: openssl pkcs8 -topk8 -nodes -in key.pem"
        );
    }
    bail!("There is no private key. Choose its file too, or use a PFX file")
}

fn body(pem: &str) -> Result<Vec<u8>> {
    let inside: String = pem.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
    B64.decode(inside).context("The private key is damaged")
}

/// An RSA key as older tools write it (PKCS#1), in the envelope newer ones expect (PKCS#8).
fn wrapped(rsa: &[u8]) -> Vec<u8> {
    fn part(tag: u8, inside: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        match inside.len() {
            n @ 0..128 => out.push(n as u8),
            n => {
                let n: Vec<u8> = n.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
                out.push(0x80 | n.len() as u8);
                out.extend(n);
            }
        }
        out.extend(inside);
        out
    }
    // Version 0, then "this is an RSA key".
    let mut all = vec![2, 1, 0, 0x30, 13, 6, 9, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 1, 5, 0];
    all.extend(part(4, rsa));
    part(0x30, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closest_host_wins() {
        let c = |host: &str, file: &str| ClientCert {
            host: host.into(),
            file: file.into(),
            ..Default::default()
        };
        let all = [
            c("*", "any"),
            c("*.shop.test", "shop"),
            c("api.shop.test", "api"),
            c("api.shop.test:8443", "port"),
            c("https://PAY.test/x", "pay"),
            ClientCert { enabled: false, ..c("off.test", "off") },
            c("nofile.test", ""),
            c("*.shop.test", "second"),
        ];
        let got = |url: &str| choose(&all, &Url::parse(url).unwrap()).map(|c| c.file.as_str());
        assert_eq!(got("https://api.shop.test/x"), Some("api"));
        assert_eq!(got("https://api.shop.test:8443/"), Some("port"));
        assert_eq!(got("https://API.shop.test:9000/"), Some("api"));
        assert_eq!(got("https://till.shop.test/"), Some("shop"));
        assert_eq!(got("https://shop.test/"), Some("any"));
        assert_eq!(got("https://pay.test/"), Some("pay"));
        assert_eq!(got("https://off.test/"), Some("any"));
        assert_eq!(got("https://nofile.test/"), Some("any"));
        assert_eq!(got("http://api.shop.test/"), None);
        assert_eq!(choose(&all[1..], &Url::parse("https://evilshop.test/").unwrap()), None);
    }

    #[test]
    fn says_what_is_wrong_with_a_file() {
        let d = tempfile::tempdir().unwrap();
        let put = |name: &str, text: &str| {
            let p = d.path().join(name);
            std::fs::write(&p, text).unwrap();
            p.to_string_lossy().into_owned()
        };
        let why = |file: String, key: String| {
            let c = ClientCert { file, key, ..Default::default() };
            format!("{:#}", c.identity().err().unwrap())
        };
        let none = String::new();
        assert!(why("nowhere.pem".into(), none.clone()).contains("Cannot read"));
        assert!(why(put("a.pfx", "junk"), none.clone()).contains("passphrase"));
        assert!(why(put("a.pem", "junk"), none.clone()).contains("no private key"));
        let key = put("k.pem", "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----");
        assert!(why(put("b.pem", "junk"), key).contains("no certificate"));
        let locked =
            put("l.pem", "-----BEGIN ENCRYPTED PRIVATE KEY-----\nAAAA\n-----END ENCRYPTED PRIVATE KEY-----");
        assert!(why(locked, none).contains("damaged"));
    }
}
