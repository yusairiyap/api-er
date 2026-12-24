//! OAuth 2: getting an access token, keeping it, and renewing it before it ends.
//!
//! What is typed lives in the request or folder ([`OAuth2`]). The tokens do not: they are kept
//! apart in [`Tokens`], by what they were asked with, so they never end up in an export and each
//! environment has its own.

use crate::http::{self, HttpDefaults, Prepared, PreparedBody};
use crate::vars::Scope;
use crate::{Auth, Grant, OAuth2, Request, RequestOptions};
use anyhow::{Context as _, Result, anyhow, bail};
use base64::{Engine as _, prelude::*};
use chrono::{DateTime, Local, TimeDelta};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use url::Url;

/// How long someone may take to sign in.
const PATIENCE: Duration = Duration::from_secs(300);
/// A token this close to its end may be over when it arrives.
const MARGIN: i64 = 30;

/// The `type` is what seals it on disk, see `vault.rs`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "token")]
pub struct Token {
    pub access: String,
    #[serde(default)]
    pub refresh: String,
    /// `None` when the server did not say.
    #[serde(default)]
    pub expires: Option<DateTime<Local>>,
    /// When it came.
    #[serde(default)]
    pub at: Option<DateTime<Local>>,
}

impl Token {
    pub fn is_over(&self) -> bool {
        let Some(end) = self.expires else { return false };
        // One made for seconds only would be over from the start.
        let whole = self.at.map_or(i64::MAX, |at| (end - at).num_seconds());
        end - TimeDelta::seconds(MARGIN.min(whole / 5)) <= Local::now()
    }
}

/// Tokens by what they were asked with.
#[derive(Debug, Default)]
pub struct Tokens {
    all: Mutex<BTreeMap<String, Token>>,
    /// One at a time per token: a hundred requests need it once.
    busy: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Counts changes, to know when to save and draw again.
    turn: AtomicU64,
}

impl Tokens {
    pub fn new(all: BTreeMap<String, Token>) -> Self {
        Self { all: Mutex::new(all), ..Default::default() }
    }

    pub fn turn(&self) -> u64 {
        self.turn.load(Ordering::Relaxed)
    }

    /// Those still good for something, to save.
    pub fn lasting(&self) -> BTreeMap<String, Token> {
        let mut all = self.all.lock().unwrap().clone();
        all.retain(|_, t| !t.is_over() || !t.refresh.is_empty());
        all
    }

    /// The one for this sign-in, over or not.
    pub fn of(&self, o: &OAuth2, scope: &Scope) -> Option<Token> {
        self.get(&id(&filled(o, scope)))
    }

    pub fn forget(&self, o: &OAuth2, scope: &Scope) {
        self.set(&id(&filled(o, scope)), None);
    }

    fn get(&self, id: &str) -> Option<Token> {
        self.all.lock().unwrap().get(id).cloned()
    }

    fn set(&self, id: &str, t: Option<Token>) {
        let mut all = self.all.lock().unwrap();
        match t {
            Some(t) => all.insert(id.to_owned(), t),
            None => all.remove(id),
        };
        self.turn.fetch_add(1, Ordering::Relaxed);
    }

    fn lock(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.busy.lock().unwrap().entry(id.to_owned()).or_default().clone()
    }
}

/// With its variables filled in.
fn filled(o: &OAuth2, scope: &Scope) -> OAuth2 {
    let f = |s: &str| scope.resolve(s).trim().to_owned();
    OAuth2 {
        grant: o.grant,
        auth_url: f(&o.auth_url),
        token_url: f(&o.token_url),
        client_id: f(&o.client_id),
        client_secret: f(&o.client_secret),
        username: f(&o.username),
        // Spaces may well be part of it.
        password: scope.resolve(&o.password),
        scope: f(&o.scope),
        audience: f(&o.audience),
        redirect: f(&o.redirect),
        in_body: o.in_body,
    }
}

/// Another account, server or scope is another token.
fn id(o: &OAuth2) -> String {
    let user = if o.grant == Grant::Password { o.username.as_str() } else { "" };
    let grant = format!("{:?}", o.grant);
    let parts = [&grant, &o.auth_url, &o.token_url, &o.client_id, user, &o.scope, &o.audience];
    let hash = Sha256::digest(parts.join("\n").as_bytes());
    hash.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The auth to send with. A token already there goes in; nothing is asked for.
pub fn as_known(auth: &Auth, scope: &Scope, tokens: &Tokens) -> Auth {
    match auth {
        Auth::OAuth2(o) => {
            let token = tokens.of(o, scope).map_or("<access token>".into(), |t| t.access);
            Auth::Bearer { token }
        }
        a => a.clone(),
    }
}

/// A token that is good now: the one there is, else renewed or asked for. `true` when it is new.
pub async fn token(o: &OAuth2, scope: &Scope, d: &HttpDefaults) -> Result<(Token, bool)> {
    let o = filled(o, scope);
    let id = id(&o);
    let lock = d.tokens.lock(&id);
    let _one = lock.lock().await;
    let old = d.tokens.get(&id);
    if let Some(t) = old.as_ref().filter(|t| !t.is_over()) {
        return Ok((t.clone(), false));
    }
    let refresh = old.map(|t| t.refresh).filter(|r| !r.is_empty());
    let new = match (refresh, o.grant) {
        (Some(r), g) => match renewed(&o, &r, d).await {
            Ok(t) => t,
            Err(_) if g != Grant::Browser => asked(&o, d).await?,
            Err(e) => return Err(e.context("Your sign-in could not be renewed. Sign in again under Auth")),
        },
        (None, Grant::Browser) => bail!("Not signed in, or it is over. Open Auth and press Sign in"),
        _ => asked(&o, d).await?,
    };
    d.tokens.set(&id, Some(new.clone()));
    Ok((new, true))
}

/// Get a new token now. `open` shows the sign-in page in the browser.
pub async fn sign_in(
    o: &OAuth2,
    scope: &Scope,
    d: &HttpDefaults,
    open: impl FnOnce(String) + Send,
) -> Result<Token> {
    let o = filled(o, scope);
    let new = match o.grant {
        Grant::Browser => by_browser(&o, d, open).await?,
        _ => asked(&o, d).await?,
    };
    d.tokens.set(&id(&o), Some(new.clone()));
    Ok(new)
}

/// Use the refresh token before the token is over.
pub async fn renew(o: &OAuth2, scope: &Scope, d: &HttpDefaults) -> Result<Token> {
    let o = filled(o, scope);
    let id = id(&o);
    let lock = d.tokens.lock(&id);
    let _one = lock.lock().await;
    let refresh = d.tokens.get(&id).map(|t| t.refresh).unwrap_or_default();
    let new = if refresh.is_empty() { asked(&o, d).await? } else { renewed(&o, &refresh, d).await? };
    d.tokens.set(&id, Some(new.clone()));
    Ok(new)
}

// ---- asking the server ------------------------------------------------------------

async fn asked(o: &OAuth2, d: &HttpDefaults) -> Result<Token> {
    let mut form = match o.grant {
        Grant::Browser => bail!("Sign in with the browser first"),
        Grant::Client => vec![("grant_type", "client_credentials")],
        Grant::Password => {
            vec![("grant_type", "password"), ("username", &o.username), ("password", &o.password)]
        }
    };
    if !o.scope.is_empty() {
        form.push(("scope", &o.scope));
    }
    if !o.audience.is_empty() {
        form.push(("audience", &o.audience));
    }
    ask(o, form, d).await
}

async fn renewed(o: &OAuth2, refresh: &str, d: &HttpDefaults) -> Result<Token> {
    let mut t = ask(o, vec![("grant_type", "refresh_token"), ("refresh_token", refresh)], d).await?;
    if t.refresh.is_empty() {
        t.refresh = refresh.to_owned();
    }
    Ok(t)
}

async fn ask(o: &OAuth2, mut form: Vec<(&str, &str)>, d: &HttpDefaults) -> Result<Token> {
    if o.token_url.is_empty() {
        bail!("Enter the token address");
    }
    let mut headers = vec![
        ("Content-Type".to_owned(), "application/x-www-form-urlencoded".to_owned()),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    // Without a secret there is nothing to prove, only a name to say.
    if o.in_body || o.client_secret.is_empty() {
        form.push(("client_id", &o.client_id));
        if !o.client_secret.is_empty() {
            form.push(("client_secret", &o.client_secret));
        }
    } else {
        let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
        let pair = format!("{}:{}", enc(&o.client_id), enc(&o.client_secret));
        headers.push(("Authorization".into(), format!("Basic {}", BASE64_STANDARD.encode(pair))));
    }
    let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
    let p =
        Prepared { method: "POST".into(), url: o.token_url.clone(), headers, body: PreparedBody::Text(body) };
    let options = RequestOptions { follow_redirects: Some(false), ..Default::default() };
    let out = http::execute(&Request { options, ..Default::default() }, &p, d).await;
    let r = out.response.context("Could not reach the token address")?;
    read_token(r.status, &r.text())
}

/// What the server said, as JSON or, from a few, as a form.
fn read_token(status: u16, text: &str) -> Result<Token> {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or_else(|_| {
        let pairs = url::form_urlencoded::parse(text.trim().as_bytes());
        serde_json::Value::Object(pairs.map(|(k, v)| (k.into_owned(), v.into_owned().into())).collect())
    });
    let get = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let access = get("access_token");
    if access.is_empty() {
        let why = [get("error"), get("error_description")];
        let why = why.iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(": ");
        if why.is_empty() {
            bail!("The token address answered {status} without a token");
        }
        bail!("The server gave no token: {why}");
    }
    let now = Local::now();
    let lasts = v["expires_in"].as_f64().or_else(|| v["expires_in"].as_str()?.parse().ok());
    // Ten years is as good as forever, and no date is too far for that.
    let expires = lasts.filter(|s| *s > 0.).map(|s| now + TimeDelta::seconds(s.min(315_360_000.) as i64));
    Ok(Token { access, refresh: get("refresh_token"), expires, at: Some(now) })
}

// ---- signing in with the browser ---------------------------------------------------

/// 32 bytes nobody can guess, for an address.
fn dice() -> String {
    let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    BASE64_URL_SAFE_NO_PAD.encode([*a.as_bytes(), *b.as_bytes()].concat())
}

async fn by_browser(o: &OAuth2, d: &HttpDefaults, open: impl FnOnce(String) + Send) -> Result<Token> {
    if o.auth_url.is_empty() {
        bail!("Enter the sign-in address");
    }
    let mut url = Url::parse(&o.auth_url).context("The sign-in address is not a valid URL")?;
    // It is handed to the system, which would start other things for other addresses.
    if !["http", "https"].contains(&url.scheme()) {
        bail!("The sign-in address has to start with https://");
    }
    if o.token_url.is_empty() {
        bail!("Enter the token address");
    }
    let (doors, redirect, path) = doors(&o.redirect).await?;
    let (state, verifier) = (dice(), dice());
    let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &o.client_id)
            .append_pair("redirect_uri", &redirect)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        for (k, v) in [("scope", &o.scope), ("audience", &o.audience)] {
            if !v.is_empty() {
                q.append_pair(k, v);
            }
        }
    }
    let (tx, mut rx) = mpsc::channel(1);
    // Dropped with this, so giving up also closes the doors.
    let mut waiting = tokio::task::JoinSet::new();
    for door in doors {
        waiting.spawn(wait_at(door, path.clone(), state.clone(), tx.clone()));
    }
    open(url.into());
    let code = tokio::time::timeout(PATIENCE, rx.recv())
        .await
        .map_err(|_| anyhow!("Nobody signed in within 5 minutes"))?
        .context("The sign-in stopped")??;
    drop(waiting);
    let form = vec![
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &redirect),
        ("code_verifier", &verifier),
    ];
    ask(o, form, d).await
}

/// Where the browser comes back to: this computer, and nobody else can knock.
async fn doors(redirect: &str) -> Result<(Vec<TcpListener>, String, String)> {
    let any = redirect.is_empty();
    let mut url = Url::parse(if any { "http://127.0.0.1/callback" } else { redirect })
        .context("The callback address is not a valid URL")?;
    let host = url.host_str().unwrap_or_default().to_owned();
    if url.scheme() != "http" || !["localhost", "127.0.0.1", "[::1]"].contains(&host.as_str()) {
        bail!("The callback has to be on this computer, like http://127.0.0.1:8765/callback");
    }
    let port = url.port().unwrap_or(0);
    let taken = |p: u16| format!("Port {p} of the callback is taken by another program");
    let mut all = vec![];
    if host != "[::1]" {
        all.push(TcpListener::bind(("127.0.0.1", port)).await.with_context(|| taken(port))?);
    }
    let port_now = all.first().and_then(|l| l.local_addr().ok()).map_or(port, |a| a.port());
    if host != "127.0.0.1" {
        // `localhost` can mean either. Not every computer has the newer one.
        match TcpListener::bind(("::1", port_now)).await {
            Ok(l) => all.push(l),
            Err(e) if all.is_empty() => return Err(e).with_context(|| taken(port)),
            Err(_) => {}
        }
    }
    let port = all.last().and_then(|l| l.local_addr().ok()).map_or(port, |a| a.port());
    let path = url.path().to_owned();
    if url.port().is_some() {
        // Servers compare it letter by letter.
        return Ok((all, redirect.to_owned(), path));
    }
    let _ = url.set_port(Some(port));
    Ok((all, url.into(), path))
}

async fn wait_at(door: TcpListener, path: String, state: String, tx: mpsc::Sender<Result<String>>) {
    while let Ok((c, _)) = door.accept().await {
        // Browsers open spare connections and say nothing on them.
        let (path, state, tx) = (path.clone(), state.clone(), tx.clone());
        tokio::spawn(async move {
            let heard = tokio::time::timeout(Duration::from_secs(10), hear(c, &path, &state)).await;
            if let Ok(Some(r)) = heard {
                let _ = tx.send(r).await;
            }
        });
    }
}

/// One visit. `None` when it was not the answer waited for.
async fn hear(mut c: TcpStream, path: &str, state: &str) -> Option<Result<String>> {
    let mut buf = vec![];
    let mut b = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = c.read(&mut b).await.ok().filter(|n| *n > 0)?;
        buf.extend_from_slice(&b[..n]);
        if buf.len() > 64 * 1024 {
            return None;
        }
    }
    let head = String::from_utf8_lossy(&buf).into_owned();
    let mut words = head.split(' ');
    let (method, target) = (words.next()?, words.next()?);
    let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
    let get = |k: &str| url.query_pairs().find(|p| p.0 == k).map(|p| p.1.into_owned());
    // Anyone on this computer can knock. Only the browser we sent knows `state`.
    if method != "GET" || url.path() != path || get("state").as_deref() != Some(state) {
        say(&mut c, "404 Not Found", "Nothing here", "This page only waits for a sign-in.").await;
        return None;
    }
    if let Some(e) = get("error") {
        let why = get("error_description").map_or(e.clone(), |d| format!("{e}: {d}"));
        say(&mut c, "200 OK", "Not signed in", "The server said no. api-er shows why.").await;
        return Some(Err(anyhow!("The sign-in was refused: {why}")));
    }
    let Some(code) = get("code") else {
        say(&mut c, "200 OK", "Not signed in", "There was no code in the answer.").await;
        return Some(Err(anyhow!("The sign-in page came back without a code")));
    };
    say(&mut c, "200 OK", "You are signed in", "Close this tab and go back to api-er.").await;
    Some(Ok(code))
}

async fn say(c: &mut TcpStream, status: &str, title: &str, line: &str) {
    let page = format!(
        "<!doctype html><meta charset=utf-8><meta name=color-scheme content=\"light dark\"><title>{title}</title>\
         <style>body{{font:16px system-ui;display:grid;place-content:center;height:90vh;text-align:center}}</style>\
         <h2>{title}</h2><p>{line}</p>"
    );
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nReferrer-Policy: no-referrer\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        page.len()
    );
    let _ = c.write_all((head + &page).as_bytes()).await;
    let _ = c.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_servers_say() {
        let t = read_token(200, r#"{"access_token":"a","expires_in":3600,"refresh_token":"r"}"#).unwrap();
        assert_eq!((t.access.as_str(), t.refresh.as_str(), t.is_over()), ("a", "r", false));
        let left = (t.expires.unwrap() - Local::now()).num_seconds();
        assert!((3590..=3600).contains(&left));
        assert!(read_token(200, r#"{"access_token":"a","expires_in":"60"}"#).unwrap().expires.is_some());
        let t = read_token(200, "access_token=b&scope=repo&token_type=bearer").unwrap();
        assert_eq!((t.access.as_str(), t.expires), ("b", None));
        let e = read_token(400, r#"{"error":"invalid_client","error_description":"Who?"}"#).unwrap_err();
        assert_eq!(e.to_string(), "The server gave no token: invalid_client: Who?");
        assert!(read_token(502, "<html>").unwrap_err().to_string().contains("502"));
        assert!(read_token(200, r#"{"access_token":"a","expires_in":1e300}"#).is_ok());
    }

    #[test]
    fn a_token_is_over_a_little_early() {
        let t = |lasts: i64, passed: i64| {
            let at = Local::now() - TimeDelta::seconds(passed);
            let expires = Some(at + TimeDelta::seconds(lasts));
            Token { at: Some(at), expires, ..Default::default() }.is_over()
        };
        assert!(!t(3600, 3500) && t(3600, 3575) && t(3600, 4000));
        assert!(!t(10, 1), "a short one is good for most of its time");
        assert!(!Token::default().is_over());
    }

    #[test]
    fn environments_have_their_own() {
        let o = OAuth2 { token_url: "{{host}}/token".into(), client_id: "shop".into(), ..Default::default() };
        let scope = |host: &str| Scope { env: [("host".into(), host.into())].into(), ..Default::default() };
        let of = |host: &str| id(&filled(&o, &scope(host)));
        assert_eq!(of("a"), of("a"));
        assert_ne!(of("a"), of("b"));
        assert_ne!(id(&o), id(&OAuth2 { scope: "all".into(), ..o.clone() }));
        // A new secret is still the same account.
        assert_eq!(id(&o), id(&OAuth2 { client_secret: "x".into(), ..o.clone() }));
    }

    #[tokio::test]
    async fn the_callback_stays_on_this_computer() {
        for bad in ["https://127.0.0.1/x", "http://shop.test/cb", "http://0.0.0.0:1/", "app://cb"] {
            assert!(doors(bad).await.is_err(), "{bad}");
        }
        let (l, uri, path) = doors("").await.unwrap();
        let port = l[0].local_addr().unwrap().port();
        assert_eq!((uri, path.as_str()), (format!("http://127.0.0.1:{port}/callback"), "/callback"));
        let taken = doors(&format!("http://127.0.0.1:{port}/cb")).await.unwrap_err();
        assert!(taken.to_string().contains("taken"));
        drop(l);
        let typed = format!("http://localhost:{port}");
        assert_eq!(doors(&typed).await.unwrap().1, typed, "as it was typed");
    }
}
