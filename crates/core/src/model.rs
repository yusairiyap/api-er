//! Plain data. Everything here is what gets written to disk, so new fields need
//! `#[serde(default)]` to keep older files readable.

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

pub type Id = String;

pub fn new_id() -> Id {
    uuid::Uuid::new_v4().to_string()
}

fn yes() -> bool {
    true
}

/// One row in a key/value table: header, query param, form field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Param {
    pub key: String,
    pub value: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Form-data only: `value` is a path to upload.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub file: bool,
}

impl Default for Param {
    fn default() -> Self {
        Self::new("", "")
    }
}

impl Param {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self { key: key.into(), value: value.into(), enabled: true, note: String::new(), file: false }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Var {
    pub key: String,
    pub value: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Shown as dots in the UI and left out of exports.
    #[serde(default)]
    pub secret: bool,
}

impl Var {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self { key: key.into(), value: value.into(), enabled: true, secret: false }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Http,
    Telnet,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RawLang {
    #[default]
    Json,
    Text,
    Xml,
    Html,
    JavaScript,
}

impl RawLang {
    pub const ALL: [RawLang; 5] =
        [RawLang::Json, RawLang::Text, RawLang::Xml, RawLang::Html, RawLang::JavaScript];

    pub fn label(self) -> &'static str {
        match self {
            RawLang::Json => "JSON",
            RawLang::Text => "Text",
            RawLang::Xml => "XML",
            RawLang::Html => "HTML",
            RawLang::JavaScript => "JavaScript",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            RawLang::Json => "application/json",
            RawLang::Text => "text/plain",
            RawLang::Xml => "application/xml",
            RawLang::Html => "text/html",
            RawLang::JavaScript => "application/javascript",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Body {
    #[default]
    None,
    Raw {
        text: String,
        #[serde(default)]
        lang: RawLang,
    },
    UrlEncoded {
        fields: Vec<Param>,
    },
    Form {
        fields: Vec<Param>,
    },
    File {
        path: String,
    },
    GraphQl {
        query: String,
        variables: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Auth {
    /// Use whatever the parent folder or collection says.
    #[default]
    Inherit,
    None,
    Basic {
        username: String,
        password: String,
    },
    Bearer {
        token: String,
    },
    ApiKey {
        key: String,
        value: String,
        in_query: bool,
    },
    OAuth2(Box<OAuth2>),
}

/// Who proves what to get a token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Grant {
    /// Someone signs in with their browser: authorization code with PKCE.
    #[default]
    Browser,
    /// The client itself: client credentials.
    Client,
    Password,
}

/// How to get an access token. The token itself is not in here, see `oauth.rs`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuth2 {
    pub grant: Grant,
    /// Where someone signs in.
    pub auth_url: String,
    pub token_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub username: String,
    pub password: String,
    pub scope: String,
    pub audience: String,
    /// Where the browser comes back to. Empty: any free port on this computer.
    pub redirect: String,
    /// The client's id and secret go in the body, not in a header.
    pub in_body: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scripts {
    #[serde(default)]
    pub pre: String,
    #[serde(default)]
    pub post: String,
}

impl Scripts {
    pub fn is_empty(&self) -> bool {
        self.pre.trim().is_empty() && self.post.trim().is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HttpVersion {
    #[default]
    Auto,
    Http1,
    Http2,
}

/// `None` means "use the app default from Settings".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestOptions {
    #[serde(default)]
    pub verify_tls: Option<bool>,
    #[serde(default)]
    pub follow_redirects: Option<bool>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub http_version: HttpVersion,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineEnding {
    #[default]
    CrLf,
    Lf,
    Cr,
    None,
}

impl LineEnding {
    pub const ALL: [LineEnding; 4] = [LineEnding::CrLf, LineEnding::Lf, LineEnding::Cr, LineEnding::None];

    pub fn bytes(self) -> &'static [u8] {
        match self {
            LineEnding::CrLf => b"\r\n",
            LineEnding::Lf => b"\n",
            LineEnding::Cr => b"\r",
            LineEnding::None => b"",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LineEnding::CrLf => "CRLF",
            LineEnding::Lf => "LF",
            LineEnding::Cr => "CR",
            LineEnding::None => "None",
        }
    }
}

/// Send one message, then wait for `expect` (or for the line to go quiet).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TelnetStep {
    /// Supports `\r \n \t \0 \xNN` escapes and `{{variables}}`.
    pub send: String,
    /// Plain text to look for, or a regex when written as `/pattern/`.
    #[serde(default)]
    pub expect: String,
    /// The character the message is edited in parts by. 0 is one line, `None` whatever fits it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Telnet {
    #[serde(default)]
    pub steps: Vec<TelnetStep>,
    #[serde(default)]
    pub ending: LineEnding,
    /// Answer telnet option negotiation (IAC). Turn off for raw binary sockets.
    #[serde(default = "yes")]
    pub negotiate: bool,
    /// Read the greeting before sending the first step.
    #[serde(default)]
    pub wait_banner: bool,
    /// Without an `expect`, a reply is complete after this much silence.
    #[serde(default = "quiet_default")]
    pub quiet_ms: u64,
}

fn quiet_default() -> u64 {
    400
}

impl Default for Telnet {
    fn default() -> Self {
        Self {
            steps: vec![TelnetStep::default()],
            ending: LineEnding::CrLf,
            negotiate: true,
            wait_banner: false,
            quiet_ms: quiet_default(),
        }
    }
}

/// A saved response, called an "example" in Postman.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Example {
    pub id: Id,
    pub name: String,
    pub status: u16,
    #[serde(default)]
    pub status_text: String,
    #[serde(default)]
    pub headers: Vec<Param>,
    #[serde(default)]
    pub body: String,
    /// The request as it was when the example was saved.
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub request_body: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogSource {
    pub id: Id,
    pub name: String,
    #[serde(flatten)]
    pub kind: LogKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum LogKind {
    /// A file, or a folder whose files match `pattern` (`*.log;*.txt`).
    Local {
        path: String,
        #[serde(default)]
        pattern: String,
    },
    CloudWatch {
        profile: String,
        region: String,
        groups: Vec<String>,
        /// Logs Insights query. Empty means live tail of the groups.
        #[serde(default)]
        query: String,
        #[serde(default)]
        minutes: u32,
        /// A query over a fixed time, in Unix seconds, instead of the last `minutes`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        between: Option<(i64, i64)>,
    },
}

/// How the logs of a request know which lines are about its last answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Follow {
    /// The most telling id in the answer.
    #[default]
    Auto,
    Off,
    /// The value by this name.
    Key(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub protocol: Protocol,
    pub method: String,
    /// Includes the query string. For telnet this is `host:port`.
    pub url: String,
    /// Query rows. Enabled rows mirror the query string in `url`; disabled rows live only here.
    #[serde(default)]
    pub params: Vec<Param>,
    #[serde(default)]
    pub headers: Vec<Param>,
    #[serde(default)]
    pub body: Body,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub scripts: Scripts,
    #[serde(default)]
    pub options: RequestOptions,
    #[serde(default)]
    pub telnet: Telnet,
    #[serde(default)]
    pub docs: String,
    #[serde(default)]
    pub examples: Vec<Example>,
    /// Logs to watch while working on this request. Saved and exported with it.
    #[serde(default)]
    pub logs: Vec<LogSource>,
    /// The part of the answer that picks the log lines to show.
    #[serde(default)]
    pub follow: Follow,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            id: new_id(),
            name: "New request".into(),
            protocol: Protocol::Http,
            method: "GET".into(),
            url: String::new(),
            params: vec![],
            headers: vec![],
            body: Body::None,
            auth: Auth::Inherit,
            scripts: Scripts::default(),
            options: RequestOptions::default(),
            telnet: Telnet::default(),
            docs: String::new(),
            examples: vec![],
            logs: vec![],
            follow: Follow::Auto,
        }
    }
}

impl Request {
    pub fn telnet() -> Self {
        Self {
            name: "New telnet".into(),
            protocol: Protocol::Telnet,
            method: "TCP".into(),
            url: "localhost:23".into(),
            ..Default::default()
        }
    }

    /// Short badge text: GET, POST, TCP…
    pub fn badge(&self) -> &str {
        match self.protocol {
            Protocol::Telnet => "TCP",
            Protocol::Http => &self.method,
        }
    }

    /// Same content under fresh ids.
    pub fn duplicate(&self) -> Self {
        let mut r = self.clone();
        r.id = new_id();
        r.examples.iter_mut().for_each(|e| e.id = new_id());
        r.logs.iter_mut().for_each(|l| l.id = new_id());
        r
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub scripts: Scripts,
    #[serde(default)]
    pub docs: String,
}

impl Folder {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: new_id(),
            name: name.into(),
            items: vec![],
            auth: Auth::Inherit,
            scripts: Scripts::default(),
            docs: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Item {
    Folder(Folder),
    Request(Box<Request>),
}

impl Item {
    pub fn id(&self) -> &str {
        match self {
            Item::Folder(f) => &f.id,
            Item::Request(r) => &r.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Item::Folder(f) => &f.name,
            Item::Request(r) => &r.name,
        }
    }

    pub fn duplicate(&self) -> Self {
        match self {
            Item::Request(r) => Item::Request(Box::new(r.duplicate())),
            Item::Folder(f) => Item::Folder(Folder {
                id: new_id(),
                items: f.items.iter().map(Item::duplicate).collect(),
                ..f.clone()
            }),
        }
    }
}

/// A collection is a root folder plus variables.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Collection {
    #[serde(flatten)]
    pub root: Folder,
    #[serde(default)]
    pub vars: Vec<Var>,
}

/// What a request picks up from the folders above it, outermost first.
#[derive(Clone, Debug, Default)]
pub struct Inherited {
    pub auth: Option<Auth>,
    pub pre: Vec<String>,
    pub post: Vec<String>,
}

impl Collection {
    pub fn new(name: impl Into<String>) -> Self {
        Self { root: Folder::new(name), vars: vec![] }
    }

    pub fn find(&self, id: &str) -> Option<&Request> {
        fn walk<'a>(items: &'a [Item], id: &str) -> Option<&'a Request> {
            items.iter().find_map(|i| match i {
                Item::Request(r) if r.id == id => Some(&**r),
                Item::Request(_) => None,
                Item::Folder(f) => walk(&f.items, id),
            })
        }
        walk(&self.root.items, id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Request> {
        fn walk<'a>(items: &'a mut [Item], id: &str) -> Option<&'a mut Request> {
            items.iter_mut().find_map(|i| match i {
                Item::Request(r) if r.id == id => Some(&mut **r),
                Item::Request(_) => None,
                Item::Folder(f) => walk(&mut f.items, id),
            })
        }
        walk(&mut self.root.items, id)
    }

    pub fn folder_mut(&mut self, id: &str) -> Option<&mut Folder> {
        fn walk<'a>(f: &'a mut Folder, id: &str) -> Option<&'a mut Folder> {
            if f.id == id {
                return Some(f);
            }
            f.items.iter_mut().find_map(|i| match i {
                Item::Folder(f) => walk(f, id),
                Item::Request(_) => None,
            })
        }
        walk(&mut self.root, id)
    }

    /// Remove an item anywhere in the tree and hand it back.
    pub fn take(&mut self, id: &str) -> Option<Item> {
        fn walk(f: &mut Folder, id: &str) -> Option<Item> {
            if let Some(ix) = f.items.iter().position(|i| i.id() == id) {
                return Some(f.items.remove(ix));
            }
            f.items.iter_mut().find_map(|i| match i {
                Item::Folder(f) => walk(f, id),
                Item::Request(_) => None,
            })
        }
        walk(&mut self.root, id)
    }

    /// Put `item` right after the sibling `after`, or hand it back if `after` is not here.
    #[allow(clippy::result_large_err)] // The item comes back so nothing is lost.
    pub fn insert_after(&mut self, after: &str, item: Item) -> Result<(), Item> {
        #[allow(clippy::result_large_err)]
        fn walk(f: &mut Folder, after: &str, item: Item) -> Result<(), Item> {
            if let Some(ix) = f.items.iter().position(|i| i.id() == after) {
                f.items.insert(ix + 1, item);
                return Ok(());
            }
            let mut item = item;
            for child in &mut f.items {
                if let Item::Folder(child) = child {
                    match walk(child, after, item) {
                        Ok(()) => return Ok(()),
                        Err(back) => item = back,
                    }
                }
            }
            Err(item)
        }
        walk(&mut self.root, after, item)
    }

    /// Folder names from the collection down to the request's parent.
    pub fn path_to(&self, id: &str) -> Option<Vec<&Folder>> {
        fn walk<'a>(f: &'a Folder, id: &str, out: &mut Vec<&'a Folder>) -> bool {
            out.push(f);
            for i in &f.items {
                if i.id() == id {
                    return true;
                }
                if let Item::Folder(c) = i
                    && walk(c, id, out)
                {
                    return true;
                }
            }
            out.pop();
            false
        }
        let mut out = vec![];
        walk(&self.root, id, &mut out).then_some(out)
    }

    pub fn inherited(&self, id: &str) -> Inherited {
        let mut inh = Inherited::default();
        for f in self.path_to(id).unwrap_or_default() {
            if f.auth != Auth::Inherit {
                inh.auth = Some(f.auth.clone());
            }
            if !f.scripts.pre.trim().is_empty() {
                inh.pre.push(f.scripts.pre.clone());
            }
            if !f.scripts.post.trim().is_empty() {
                inh.post.push(f.scripts.post.clone());
            }
        }
        inh
    }

    /// All requests under `folder` (or the whole collection), in display order.
    pub fn requests(&self, folder: Option<&str>) -> Vec<&Request> {
        fn walk<'a>(f: &'a Folder, on: bool, want: Option<&str>, out: &mut Vec<&'a Request>) {
            let on = on || want.is_none_or(|w| w == f.id);
            for i in &f.items {
                match i {
                    Item::Request(r) if on => out.push(r),
                    Item::Request(_) => {}
                    Item::Folder(c) => walk(c, on, want, out),
                }
            }
        }
        let mut out = vec![];
        walk(&self.root, false, folder, &mut out);
        out
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Environment {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub vars: Vec<Var>,
}

impl Environment {
    pub fn new(name: impl Into<String>) -> Self {
        Self { id: new_id(), name: name.into(), vars: vec![] }
    }
}

// ---- results ---------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timing {
    pub dns_ms: f64,
    /// TCP and TLS handshake. Zero when a pooled connection was reused.
    pub connect_ms: f64,
    pub wait_ms: f64,
    pub download_ms: f64,
    pub total_ms: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub status: u16,
    pub status_text: String,
    pub version: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub remote: String,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConsoleLine {
    /// log, info, warn, error
    pub level: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StepResult {
    pub sent: Vec<u8>,
    pub received: Vec<u8>,
    pub expect: String,
    /// `None` when the step had no expectation.
    pub matched: Option<bool>,
    pub first_byte_ms: f64,
    pub total_ms: f64,
}

/// One request/response round trip, successful or not.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Exchange {
    pub id: Id,
    pub request_id: Id,
    pub name: String,
    pub protocol: Protocol,
    pub at: DateTime<Local>,
    pub sent: Sent,
    pub response: Option<Response>,
    pub timing: Timing,
    pub error: Option<String>,
    #[serde(default)]
    pub tests: Vec<TestResult>,
    #[serde(default)]
    pub console: Vec<ConsoleLine>,
    #[serde(default)]
    pub steps: Vec<StepResult>,
}

impl Exchange {
    pub fn status(&self) -> u16 {
        self.response.as_ref().map_or(0, |r| r.status)
    }

    /// Got an answer below 400 and every test and expectation passed.
    pub fn ok(&self) -> bool {
        self.error.is_none()
            && self.status() < 400
            && self.tests.iter().all(|t| t.passed)
            && self.steps.iter().all(|s| s.matched != Some(false))
    }

    pub fn bytes(&self) -> usize {
        self.response.as_ref().map_or(0, |r| r.body.len())
    }
}
