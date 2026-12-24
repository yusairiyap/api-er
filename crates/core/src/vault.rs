//! Secrets are encrypted on their way to the disk and read back only by the same Windows account.
//! Files stay readable JSON: only the secret values in them are sealed.
//!
//! Windows keeps the key (DPAPI), so there is none to store or lose here. Other systems have no
//! such thing that is always there, so secrets stay as they are on them.

use crate::past::private;
use anyhow::Result;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;

/// What a sealed value starts with.
const MARK: &str = "sealed:1:";
/// Sealing costs time and files are saved often, so what was sealed is remembered.
const REMEMBER: usize = 5000;

#[derive(Default)]
pub struct Vault {
    /// Sealed, by what is inside.
    known: Mutex<HashMap<String, String>>,
    /// Sealed values that did not open here.
    shut: Mutex<std::collections::HashSet<String>>,
}

impl Vault {
    /// Seal every secret in a file about to be written.
    pub fn seal(&self, v: &mut Value) -> Result<()> {
        self.seal_with(v, sys::seal)
    }

    /// Open what is sealed in a file just read. `true` when it also has secrets that are not
    /// sealed yet.
    pub fn open(&self, v: &mut Value) -> bool {
        self.open_with(v, sys::open) && sys::THERE
    }

    /// How many secrets belong to another computer or account.
    pub fn shut(&self) -> usize {
        self.shut.lock().unwrap().len()
    }

    fn seal_with(&self, v: &mut Value, seal: impl Fn(&str) -> Result<String>) -> Result<()> {
        let mut known = self.known.lock().unwrap();
        let mut bad = None;
        secrets(v, &mut |s| {
            // What did not open goes back as it was: it may still open where it came from.
            if s.starts_with(MARK) || bad.is_some() {
                return;
            }
            if let Some(old) = known.get(s) {
                return *s = old.clone();
            }
            match seal(s) {
                Ok(new) if new == *s => {}
                Ok(new) => {
                    let new = format!("{MARK}{new}");
                    if known.len() >= REMEMBER {
                        known.clear();
                    }
                    known.insert(std::mem::replace(s, new.clone()), new);
                }
                Err(e) => bad = Some(e),
            }
        });
        bad.map_or(Ok(()), Err)
    }

    fn open_with(&self, v: &mut Value, open: impl Fn(&str) -> Option<String>) -> bool {
        let mut plain = false;
        let mut opened = HashMap::<String, String>::new();
        secrets(v, &mut |s| {
            let Some(inside) = s.strip_prefix(MARK) else { return plain = true };
            if let Some(o) = opened.get(s.as_str()) {
                return *s = o.clone();
            }
            match open(inside) {
                Some(o) => {
                    let sealed = std::mem::replace(s, o.clone());
                    self.known.lock().unwrap().insert(o.clone(), sealed.clone());
                    opened.insert(sealed, o);
                }
                None => {
                    self.shut.lock().unwrap().insert(s.clone());
                }
            }
        });
        plain
    }
}

/// Whether secrets are really sealed on this system.
pub const SEALS: bool = sys::THERE;

/// A value that was sealed for someone else and did not open.
pub(crate) fn shut(s: &str) -> bool {
    s.starts_with(MARK)
}

/// Fields that hold an address.
const ADDRESSES: [&str; 4] = ["url", "proxy", "auth_url", "token_url"];

/// Every secret in a file: variables marked so, passwords and tokens of a sign-in, and what has a
/// telling name in headers, fields and addresses.
fn secrets(v: &mut Value, f: &mut impl FnMut(&mut String)) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(|v| secrets(v, f)),
        Value::Object(o) => {
            for name in secret_in(o) {
                if let Some(Value::String(s)) = o.get_mut(*name)
                    && (s.starts_with(MARK) || telling(s))
                {
                    f(s);
                }
            }
            for name in ADDRESSES {
                if let Some(Value::String(s)) = o.get_mut(name)
                    && (s.starts_with(MARK) || in_address(s))
                {
                    f(s);
                }
            }
            o.values_mut().for_each(|v| secrets(v, f));
        }
        _ => {}
    }
}

/// Empty every secret in something to be shared, by the same rules. An address only loses the secret
/// parts, and what is just the name of a variable stays.
pub(crate) fn hush(v: &mut Value) {
    fn addresses(v: &mut Value) {
        match v {
            Value::Array(a) => a.iter_mut().for_each(addresses),
            Value::Object(o) => {
                for name in ADDRESSES {
                    if let Some(Value::String(s)) = o.get_mut(name) {
                        *s = without_secrets(s);
                    }
                }
                o.values_mut().for_each(addresses);
            }
            _ => {}
        }
    }
    addresses(v);
    secrets(v, &mut |s| s.clear());
}

/// Which fields of this object are secrets.
fn secret_in(o: &Map<String, Value>) -> &'static [&'static str] {
    match o.get("type").and_then(Value::as_str) {
        Some("basic") => return &["password"],
        Some("bearer") => return &["token"],
        Some("apikey" | "cookie") => return &["value"],
        Some("oauth2") => return &["client_secret", "password"],
        Some("token") => return &["access", "refresh"],
        Some("certificate") => return &["passphrase"],
        Some("aws") => return &["access", "secret", "token"],
        _ => {}
    }
    let named = o.get("key").and_then(Value::as_str).is_some_and(private);
    if named || o.get("secret") == Some(&Value::Bool(true)) { &["value"] } else { &[] }
}

/// Whether there is more in it than names of variables: `Bearer {{token}}` gives nothing away.
pub(crate) fn telling(s: &str) -> bool {
    if !s.contains("{{") {
        return !s.trim().is_empty();
    }
    let mut rest = s;
    let mut own = String::new();
    while let Some((before, after)) = rest.split_once("{{") {
        let Some((_, after)) = after.split_once("}}") else { break };
        own.push_str(before);
        own.push(' ');
        rest = after;
    }
    own.push_str(rest);
    own.split_whitespace().any(|w| !["bearer", "basic", "token"].contains(&w.to_lowercase().as_str()))
}

/// `https://name:password@host`, or a query like `?api_key=1`.
fn in_address(s: &str) -> bool {
    let (path, query) = s.split_once('?').unwrap_or((s, ""));
    let host = path.split_once("://").map_or(path, |p| p.1).split('/').next().unwrap_or_default();
    let login = host.rsplit_once('@').and_then(|(who, _)| who.split_once(':'));
    login.is_some_and(|(_, password)| telling(password))
        || query
            .split(['&', '#'])
            .filter_map(|p| p.split_once('='))
            .any(|(name, value)| private(name) && telling(value))
}

/// The same address without what [`in_address`] finds.
fn without_secrets(s: &str) -> String {
    let (path, query) = s.split_at(s.find('?').unwrap_or(s.len()));
    let from = path.find("://").map_or(0, |i| i + 3);
    let to = path[from..].find('/').map_or(path.len(), |i| from + i);
    let login = path[from..to].rsplit_once('@').and_then(|(who, host)| Some((who.split_once(':')?, host)));
    let mut out = match login {
        Some(((name, hidden), host)) if telling(hidden) => {
            format!("{}{name}@{host}{}", &path[..from], &path[to..])
        }
        _ => path.to_owned(),
    };
    const ENDS: [char; 2] = ['&', '#'];
    let query = query.strip_prefix('?').inspect(|_| out.push('?')).unwrap_or(query);
    for part in query.split_inclusive(ENDS) {
        let end = part.trim_end_matches(ENDS).len();
        match part[..end].split_once('=') {
            Some((name, value)) if private(name) && telling(value) => {
                out.push_str(&format!("{name}={}", &part[end..]))
            }
            _ => out.push_str(part),
        }
    }
    out
}

#[cfg(not(windows))]
mod sys {
    pub const THERE: bool = false;

    pub fn seal(s: &str) -> anyhow::Result<String> {
        Ok(s.to_owned())
    }

    pub fn open(_: &str) -> Option<String> {
        None
    }
}

#[cfg(windows)]
mod sys {
    use anyhow::{Context as _, Result};
    use base64::{Engine as _, prelude::BASE64_STANDARD as B64};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    pub const THERE: bool = true;

    fn call(data: &[u8], seal: bool) -> Option<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len().try_into().ok()?, pbData: data.as_ptr() as _ };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
        let quiet = CRYPTPROTECT_UI_FORBIDDEN;
        // SAFETY: `input` is only read and outlives the call. Windows allocates `out`, which is
        // copied and then freed as it asks to.
        unsafe {
            let done = if seal {
                CryptProtectData(&input, null(), null(), null(), null(), quiet, &mut out)
            } else {
                CryptUnprotectData(&input, null_mut(), null(), null(), null(), quiet, &mut out)
            };
            if done == 0 || out.pbData.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(bytes)
        }
    }

    pub fn seal(s: &str) -> Result<String> {
        let sealed = call(s.as_bytes(), true).with_context(|| {
            format!(
                "Windows could not encrypt a secret, so nothing was saved: {}",
                std::io::Error::last_os_error()
            )
        })?;
        Ok(B64.encode(sealed))
    }

    pub fn open(s: &str) -> Option<String> {
        String::from_utf8(call(&B64.decode(s).ok()?, false)?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use serde_json::json;

    fn turned(s: &str) -> String {
        s.chars().rev().collect()
    }

    #[test]
    fn only_secrets_are_sealed_and_all_come_back() {
        let before = json!({
            "vars": [
                { "key": "host", "value": "http://a.test", "secret": false },
                { "key": "pin", "value": "1234", "secret": true },
                { "key": "empty", "value": "", "secret": true },
            ],
            "headers": [
                { "key": "Authorization", "value": "Bearer abc" },
                { "key": "Authorization", "value": "Bearer {{token}}" },
                { "key": "Accept", "value": "*/*" },
            ],
            "auth": [
                { "type": "basic", "username": "ada", "password": "tea" },
                { "type": "bearer", "token": "abc" },
                { "type": "apikey", "key": "X-Shop", "value": "milk", "in_query": false },
                { "type": "aws", "profile": "shop", "access": "AK1", "secret": "tea", "token": "bun" },
            ],
            "requests": [
                { "url": "http://a.test/?api_key=77&page=2" },
                { "url": "http://ada:tea@a.test/" },
                { "url": "{{host}}/?api_key={{key}}&page=2" },
            ],
            "proxy": "http://ada:tea@proxy.test:8080",
        });
        let vault = Vault::default();
        let mut v = before.clone();
        vault.seal_with(&mut v, |s| Ok(turned(s))).unwrap();
        let sealed = |p: &str| v.pointer(p).unwrap().as_str().unwrap().starts_with(MARK);
        for p in [
            "/vars/1/value",
            "/headers/0/value",
            "/auth/0/password",
            "/auth/1/token",
            "/auth/2/value",
            "/auth/3/access",
            "/auth/3/secret",
            "/auth/3/token",
            "/requests/0/url",
            "/requests/1/url",
            "/proxy",
        ] {
            assert!(sealed(p), "{p}");
        }
        for p in [
            "/vars/0/value",
            "/vars/2/value",
            "/headers/1/value",
            "/headers/2/value",
            "/auth/0/username",
            "/auth/3/profile",
            "/requests/2/url",
        ] {
            assert!(!sealed(p), "{p}");
        }
        assert!(!vault.open_with(&mut v, |s| Some(turned(s))), "nothing was left as it is");
        assert_eq!(v, before);
        assert!(vault.open_with(&mut v, |s| Some(turned(s))), "now there is");
    }

    #[test]
    fn a_shared_address_only_loses_its_secrets() {
        for (from, to) in [
            ("http://ada:tea@a.test/x?page=2", "http://ada@a.test/x?page=2"),
            ("{{host}}/x?api_key=77&page=2#a", "{{host}}/x?api_key=&page=2#a"),
            ("http://a.test?page=2&token=a=b?c", "http://a.test?page=2&token="),
            ("http://a.test/?token={{t}}", "http://a.test/?token={{t}}"),
        ] {
            let mut v = json!({ "url": from });
            hush(&mut v);
            assert_eq!(v["url"], to);
        }
    }

    #[test]
    fn what_does_not_open_here_is_kept() {
        let vault = Vault::default();
        let from_elsewhere = json!({ "key": "pin", "value": format!("{MARK}xyz"), "secret": true });
        let mut v = from_elsewhere.clone();
        vault.open_with(&mut v, |_| None);
        assert_eq!(vault.shut(), 1);
        vault.seal_with(&mut v, |s| Ok(turned(s))).unwrap();
        assert_eq!(v, from_elsewhere);
    }

    #[test]
    fn a_secret_that_cannot_be_sealed_is_an_error() {
        let mut v = json!({ "key": "pin", "value": "1234", "secret": true });
        assert!(Vault::default().seal_with(&mut v, |_| anyhow::bail!("no")).is_err());
    }

    /// If a sign-in or a variable is ever written another way, this says so.
    #[test]
    fn the_real_data_is_covered() {
        let auths = [
            Auth::Basic { username: "u".into(), password: "hush".into() },
            Auth::Bearer { token: "hush".into() },
            Auth::ApiKey { key: "k".into(), value: "hush".into(), in_query: true },
            Auth::OAuth2(Box::new(OAuth2 {
                token_url: "http://a.test/token?key_token=hush".into(),
                client_secret: "hush".into(),
                password: "hush".into(),
                ..Default::default()
            })),
        ];
        for auth in auths {
            let r = Request { auth, headers: vec![Param::new("Cookie", "hush")], ..Default::default() };
            let mut c = Collection::new("A");
            c.vars = vec![Var { secret: true, ..Var::new("v", "hush") }];
            c.root.auth = r.auth.clone();
            c.root.items = vec![Item::Request(Box::new(r))];
            let mut v = serde_json::to_value(&c).unwrap();
            let vault = Vault::default();
            vault.seal_with(&mut v, |s| Ok(turned(s))).unwrap();
            assert!(!v.to_string().contains("hush"), "{v}");
            vault.open_with(&mut v, |s| Some(turned(s)));
            assert_eq!(serde_json::from_value::<Collection>(v).unwrap(), c);
        }
    }

    #[test]
    fn cookies_tokens_and_certificates_are_covered() {
        use crate::{certs::ClientCert, cookies::Cookie, oauth::Token, store::Settings};
        let cookie = Cookie { name: "visit".into(), value: "hush".into(), ..Default::default() };
        let token = Token { access: "hush".into(), refresh: "hush".into(), ..Default::default() };
        let certs = vec![ClientCert { passphrase: "hush".into(), ..Default::default() }];
        let mut v = json!({
            "cookies": [cookie],
            "tokens": { "shop": token },
            "settings": Settings { certs, ..Default::default() },
        });
        let before = v.clone();
        let vault = Vault::default();
        vault.seal_with(&mut v, |s| Ok(turned(s))).unwrap();
        assert!(!v.to_string().contains("hush") && v.to_string().contains("visit"), "{v}");
        vault.open_with(&mut v, |s| Some(turned(s)));
        assert_eq!(v, before);
    }

    #[cfg(windows)]
    #[test]
    fn windows_seals_and_opens() {
        let sealed = sys::seal("p\u{e4}ss \u{1f642}").unwrap();
        assert!(!sealed.contains("ss"));
        assert_eq!(sys::open(&sealed).as_deref(), Some("p\u{e4}ss \u{1f642}"));
        assert_eq!(sys::open("bm90IG91cnM="), None);
    }
}
