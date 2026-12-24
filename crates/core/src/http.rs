//! Sending HTTP. `prepare` turns a request plus variables into exact bytes and
//! `execute` puts them on the wire and times every phase.

use crate::certs::{self, ClientCert};
use crate::cookies::Jar;
use crate::oauth::Tokens;
use crate::vars::{Scope, url_with_params};
use crate::{Auth, Body, HttpVersion, Param, Request, Response, Sent, Timing};
use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;
use futures::StreamExt as _;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

/// Settings that apply when a request does not override them, and what all requests share.
#[derive(Clone, Debug)]
pub struct HttpDefaults {
    pub verify_tls: bool,
    pub follow_redirects: bool,
    pub timeout_ms: u64,
    pub proxy: String,
    pub certs: Arc<[ClientCert]>,
    pub jar: Arc<Jar>,
    pub tokens: Arc<Tokens>,
}

impl Default for HttpDefaults {
    fn default() -> Self {
        Self {
            verify_tls: true,
            follow_redirects: true,
            timeout_ms: 30_000,
            proxy: String::new(),
            certs: Arc::new([]),
            jar: Arc::default(),
            tokens: Arc::default(),
        }
    }
}

/// A request with every variable filled in.
#[derive(Clone, Debug, PartialEq)]
pub struct Prepared {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: PreparedBody,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PreparedBody {
    None,
    Text(String),
    Form(Vec<Param>),
    File(String),
}

impl PreparedBody {
    /// How the body reads in logs and scripts.
    pub fn preview(&self) -> String {
        match self {
            PreparedBody::None => String::new(),
            PreparedBody::Text(t) => t.clone(),
            PreparedBody::File(p) => format!("<file {p}>"),
            PreparedBody::Form(f) => f
                .iter()
                .map(|p| format!("{}: {}{}", p.key, if p.file { "@" } else { "" }, p.value))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

fn form_encode(fields: &[Param], scope: &Scope) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for f in fields.iter().filter(|f| f.enabled && !f.key.is_empty()) {
        s.append_pair(&scope.resolve(&f.key), &scope.resolve(&f.value));
    }
    s.finish()
}

fn has(headers: &[(String, String)], name: &str) -> bool {
    headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
}

/// What a pre-request script sees: the request as written, `{{variables}}` included,
/// so values the script sets afterwards still find their place.
pub fn as_written(req: &Request) -> Prepared {
    let body = match &req.body {
        Body::None => PreparedBody::None,
        Body::Raw { text, .. } => PreparedBody::Text(text.clone()),
        Body::UrlEncoded { fields } => {
            let rows = fields.iter().filter(|f| f.enabled && !f.key.is_empty());
            PreparedBody::Text(rows.map(|f| format!("{}={}", f.key, f.value)).collect::<Vec<_>>().join("&"))
        }
        Body::GraphQl { query, variables } => {
            PreparedBody::Text(serde_json::json!({ "query": query, "variables": variables }).to_string())
        }
        Body::Form { fields } => PreparedBody::Form(fields.clone()),
        Body::File { path } => PreparedBody::File(path.clone()),
    };
    Prepared {
        method: req.method.trim().to_uppercase(),
        url: req.url.trim().to_owned(),
        headers: req
            .headers
            .iter()
            .filter(|h| h.enabled && !h.key.trim().is_empty())
            .map(|h| (h.key.trim().to_owned(), h.value.clone()))
            .collect(),
        body,
    }
}

/// Put a script's changes back into the request, touching only what it changed.
pub fn apply_edits(req: &mut Request, before: &Prepared, after: Prepared) {
    if after.method != before.method {
        req.method = after.method;
    }
    if after.url != before.url {
        req.url = after.url;
    }
    if after.headers != before.headers {
        req.headers = after.headers.into_iter().map(|(k, v)| Param::new(k, v)).collect();
    }
    if let (true, PreparedBody::Text(text)) = (after.body != before.body, after.body) {
        let form = matches!(req.body, Body::UrlEncoded { .. });
        if form && !req.headers.iter().any(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type")) {
            req.headers.push(Param::new("Content-Type", "application/x-www-form-urlencoded"));
        }
        let lang = match &req.body {
            Body::Raw { lang, .. } => *lang,
            _ => crate::RawLang::Json,
        };
        req.body = Body::Raw { text, lang };
    }
}

/// Resolve variables, apply auth and add the headers a body implies.
pub fn prepare(req: &Request, inherited: Option<&Auth>, scope: &Scope) -> Prepared {
    let mut url = scope.resolve(req.url.trim());
    if !url.is_empty() && !url.contains("://") {
        url = format!("http://{url}");
    }
    let mut headers: Vec<(String, String)> = req
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.trim().is_empty())
        .map(|h| (scope.resolve(h.key.trim()), scope.resolve(&h.value)))
        .collect();

    let auth = match &req.auth {
        Auth::Inherit => inherited.cloned().unwrap_or(Auth::None),
        a => a.clone(),
    };
    match auth {
        Auth::Inherit | Auth::None => {}
        Auth::Basic { username, password } if !has(&headers, "authorization") => {
            let raw = format!("{}:{}", scope.resolve(&username), scope.resolve(&password));
            let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
            headers.push(("Authorization".into(), format!("Basic {b64}")));
        }
        Auth::Bearer { token } if !has(&headers, "authorization") => {
            headers.push(("Authorization".into(), format!("Bearer {}", scope.resolve(&token))));
        }
        Auth::ApiKey { key, value, in_query } => {
            let (k, v) = (scope.resolve(&key), scope.resolve(&value));
            if in_query {
                let mut rows = crate::vars::parse_query(&url);
                let enc: String = url::form_urlencoded::byte_serialize(v.as_bytes()).collect();
                rows.push(Param::new(k, enc));
                url = url_with_params(&url, &rows);
            } else if !k.is_empty() {
                headers.push((k, v));
            }
        }
        _ => {}
    }

    let (body, implied) = match &req.body {
        Body::None => (PreparedBody::None, None),
        Body::Raw { text, lang } => (PreparedBody::Text(scope.resolve(text)), Some(lang.content_type())),
        Body::UrlEncoded { fields } => {
            (PreparedBody::Text(form_encode(fields, scope)), Some("application/x-www-form-urlencoded"))
        }
        Body::Form { fields } => {
            let f = fields
                .iter()
                .filter(|f| f.enabled && !f.key.is_empty())
                .map(|f| Param { key: scope.resolve(&f.key), value: scope.resolve(&f.value), ..f.clone() })
                .collect();
            (PreparedBody::Form(f), None)
        }
        Body::File { path } => (PreparedBody::File(scope.resolve(path)), Some("application/octet-stream")),
        Body::GraphQl { query, variables } => {
            let vars: serde_json::Value =
                serde_json::from_str(&scope.resolve(variables)).unwrap_or_else(|_| serde_json::json!({}));
            let text = serde_json::json!({ "query": scope.resolve(query), "variables": vars });
            (PreparedBody::Text(text.to_string()), Some("application/json"))
        }
    };
    if let Some(ct) = implied
        && !has(&headers, "content-type")
    {
        headers.push(("Content-Type".into(), ct.into()));
    }
    for (k, v) in [("User-Agent", concat!("api-er/", env!("CARGO_PKG_VERSION"))), ("Accept", "*/*")] {
        if !has(&headers, k) {
            headers.push((k.into(), v.into()));
        }
    }
    Prepared { method: req.method.trim().to_uppercase(), url, headers, body }
}

// ---- connection timing --------------------------------------------------------

#[derive(Default)]
struct Marks {
    dns: Mutex<Duration>,
    connect: Mutex<Duration>,
}

tokio::task_local! {
    /// Set around each request, so pooled clients can still time per request.
    static MARKS: Arc<Marks>;
}

struct TimedDns;

impl Resolve for TimedDns {
    fn resolve(&self, name: Name) -> Resolving {
        let marks = MARKS.try_with(Arc::clone).ok();
        Box::pin(async move {
            let t = Instant::now();
            let addrs: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if let Some(m) = marks {
                *m.dns.lock().unwrap() += t.elapsed();
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

#[derive(Clone)]
struct ConnectTimer;

#[derive(Clone)]
struct TimedConnect<S>(S);

impl<S> tower::Layer<S> for ConnectTimer {
    type Service = TimedConnect<S>;
    fn layer(&self, inner: S) -> Self::Service {
        TimedConnect(inner)
    }
}

impl<S, R> tower::Service<R> for TimedConnect<S>
where
    S: tower::Service<R>,
    S::Future: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.0.poll_ready(cx)
    }

    fn call(&mut self, req: R) -> Self::Future {
        let marks = MARKS.try_with(Arc::clone).ok();
        let t = Instant::now();
        let fut = self.0.call(req);
        Box::pin(async move {
            let out = fut.await;
            if let Some(m) = marks {
                *m.connect.lock().unwrap() += t.elapsed();
            }
            out
        })
    }
}

// ---- clients -------------------------------------------------------------------

struct Client {
    verify: bool,
    redirects: bool,
    version: HttpVersion,
    proxy: String,
    /// The certificate it shows, and when that was last changed on disk.
    cert: Option<(ClientCert, Vec<Option<std::time::SystemTime>>)>,
    /// It also keeps others apart that should not share cookies, such as tests.
    jar: Arc<Jar>,
    /// Redirects ask it which certificate the next address wants.
    certs: Arc<[ClientCert]>,
    pool: reqwest::Client,
}

/// One pooled client per distinct set of connection options. Cookies live in the jar they share.
static CLIENTS: Mutex<Vec<Client>> = Mutex::new(vec![]);

fn client(req: &Request, url: &url::Url, d: &HttpDefaults) -> Result<reqwest::Client> {
    let o = &req.options;
    let verify = o.verify_tls.unwrap_or(d.verify_tls);
    let redirects = o.follow_redirects.unwrap_or(d.follow_redirects);
    let version = o.http_version;
    let proxy = d.proxy.trim();
    let cert = certs::choose(&d.certs, url).map(|c| (c.clone(), c.stamp()));
    let mut all = CLIENTS.lock().unwrap();
    let same = |c: &&Client| {
        (c.verify, c.redirects, c.version, c.proxy.as_str()) == (verify, redirects, version, proxy)
            && c.cert == cert
            && Arc::ptr_eq(&c.jar, &d.jar)
            && c.certs == d.certs
    };
    if let Some(c) = all.iter().find(same) {
        return Ok(c.pool.clone());
    }
    let mut b = reqwest::Client::builder()
        .cookie_provider(d.jar.clone())
        .pool_max_idle_per_host(256)
        .tcp_nodelay(true)
        .http1_title_case_headers()
        .dns_resolver(TimedDns)
        .connector_layer(ConnectTimer)
        .danger_accept_invalid_certs(!verify)
        .redirect(if !redirects {
            reqwest::redirect::Policy::none()
        } else if d.certs.is_empty() {
            reqwest::redirect::Policy::limited(10)
        } else {
            // One client has one certificate. It never goes to a host it was not meant for, so
            // there the redirect itself is the answer.
            let (certs, mine) = (d.certs.clone(), cert.as_ref().map(|c| c.0.clone()));
            reqwest::redirect::Policy::custom(move |a| {
                if a.previous().len() > 10 {
                    a.error("too many redirects")
                } else if certs::choose(&certs, a.url()) != mine.as_ref() {
                    a.stop()
                } else {
                    a.follow()
                }
            })
        });
    if let Some((c, _)) = &cert {
        b = b.identity(c.identity()?);
    }
    b = match version {
        HttpVersion::Auto => b,
        HttpVersion::Http1 => b.http1_only(),
        HttpVersion::Http2 => b.http2_prior_knowledge(),
    };
    if !proxy.is_empty() {
        b = b.proxy(reqwest::Proxy::all(proxy).context("The proxy address is not valid")?);
    }
    let pool = b.build()?;
    // The same with an older list of certificates is of no use any more.
    all.retain(|c| !Arc::ptr_eq(&c.jar, &d.jar) || c.certs == d.certs);
    all.push(Client {
        verify,
        redirects,
        version,
        proxy: proxy.to_owned(),
        cert,
        jar: d.jar.clone(),
        certs: d.certs.clone(),
        pool: pool.clone(),
    });
    Ok(pool)
}

/// Forget pooled connections. Cookies stay.
pub fn reset_clients() {
    CLIENTS.lock().unwrap().clear();
}

// ---- execution -------------------------------------------------------------------

pub struct Outcome {
    pub sent: Sent,
    pub response: Result<Response>,
    pub timing: Timing,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Flatten an error chain into one readable line.
fn explain(e: reqwest::Error, timeout: u64) -> anyhow::Error {
    if e.is_timeout() {
        return anyhow!("No response within {timeout} ms");
    }
    let mut parts: Vec<String> = vec![];
    let mut cur: Option<&dyn std::error::Error> = Some(&e);
    while let Some(x) = cur {
        let s = x.to_string();
        if !parts.iter().any(|p| p.contains(&s)) {
            parts.push(s);
        }
        cur = x.source();
    }
    anyhow!(parts.join(": "))
}

pub async fn execute(req: &Request, p: &Prepared, d: &HttpDefaults) -> Outcome {
    let mut sent = Sent {
        method: p.method.clone(),
        url: p.url.clone(),
        headers: p.headers.clone(),
        body: p.body.preview(),
    };
    let marks = Arc::new(Marks::default());
    let mut timing = Timing::default();
    let start = Instant::now();
    let limit = req.options.timeout_ms.unwrap_or(d.timeout_ms);
    let work = MARKS.scope(marks.clone(), run(req, p, d, limit, &mut sent, &mut timing, start));
    let response = work.await;
    timing.total_ms = ms(start.elapsed());
    timing.dns_ms = ms(*marks.dns.lock().unwrap());
    timing.connect_ms = (ms(*marks.connect.lock().unwrap()) - timing.dns_ms).max(0.0);
    timing.wait_ms = (timing.wait_ms - timing.dns_ms - timing.connect_ms).max(0.0);
    Outcome { sent, response, timing }
}

async fn run(
    req: &Request,
    p: &Prepared,
    d: &HttpDefaults,
    limit: u64,
    sent: &mut Sent,
    timing: &mut Timing,
    start: Instant,
) -> Result<Response> {
    if p.url.is_empty() {
        bail!("Enter a URL to send this request");
    }
    let url = url::Url::parse(&p.url).with_context(|| format!("\"{}\" is not a valid URL", p.url))?;
    let method = reqwest::Method::from_bytes(p.method.as_bytes())
        .map_err(|_| anyhow!("\"{}\" is not a valid method", p.method))?;
    let pool = client(req, &url, d)?;
    let mut b = pool.request(method, url);
    if limit > 0 {
        b = b.timeout(Duration::from_millis(limit));
    }
    for (k, v) in &p.headers {
        let name = reqwest::header::HeaderName::from_bytes(k.as_bytes())
            .map_err(|_| anyhow!("Header name \"{k}\" has characters that are not allowed"))?;
        let value = reqwest::header::HeaderValue::from_bytes(v.trim().as_bytes())
            .map_err(|_| anyhow!("Header \"{k}\" has a value with a line break or control character"))?;
        b = b.header(name, value);
    }
    b = match &p.body {
        PreparedBody::None => b,
        PreparedBody::Text(t) => b.body(t.clone()),
        PreparedBody::File(path) => {
            b.body(tokio::fs::read(path).await.with_context(|| format!("Cannot read {path}"))?)
        }
        PreparedBody::Form(fields) => {
            let mut form = reqwest::multipart::Form::new();
            for f in fields {
                form = if f.file {
                    let data = tokio::fs::read(&f.value)
                        .await
                        .with_context(|| format!("Cannot read {}", f.value))?;
                    let name = std::path::Path::new(&f.value)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    form.part(f.key.clone(), reqwest::multipart::Part::bytes(data).file_name(name))
                } else {
                    form.text(f.key.clone(), f.value.clone())
                };
            }
            b.multipart(form)
        }
    };
    let built = b.build().map_err(|e| explain(e, limit))?;

    // Show what really goes out, including headers added on the way.
    sent.url = built.url().to_string();
    if let Some(ct) = built.headers().get("content-type")
        && !has(&sent.headers, "content-type")
    {
        sent.headers.push(("Content-Type".into(), ct.to_str().unwrap_or("").into()));
    }
    if let Some(len) = built.body().and_then(|b| b.as_bytes()).map(<[u8]>::len) {
        sent.headers.push(("Content-Length".into(), len.to_string()));
    }
    if let Some(h) = built.url().host_str()
        && !has(&sent.headers, "host")
    {
        let port = built.url().port().map(|p| format!(":{p}")).unwrap_or_default();
        sent.headers.insert(0, ("Host".into(), format!("{h}{port}")));
    }

    // The client adds these last of all, unless the request brings its own.
    if !has(&sent.headers, "cookie")
        && let Some(cookies) = d.jar.header(built.url())
    {
        sent.headers.push(("Cookie".into(), cookies));
    }

    let res = pool.execute(built).await;
    timing.wait_ms = ms(start.elapsed());
    let res = res.map_err(|e| explain(e, limit))?;

    let mut out = Response {
        status: res.status().as_u16(),
        status_text: res.status().canonical_reason().unwrap_or("").into(),
        version: format!("{:?}", res.version()),
        headers: res
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect(),
        remote: res.remote_addr().map(|a| a.to_string()).unwrap_or_default(),
        body: vec![],
    };
    let t = Instant::now();
    let mut stream = res.bytes_stream();
    while let Some(chunk) = stream.next().await {
        out.body.extend_from_slice(&chunk.map_err(|e| explain(e, limit))?);
    }
    timing.download_ms = ms(t.elapsed());
    Ok(out)
}
