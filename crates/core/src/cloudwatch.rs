//! CloudWatch Logs without the AWS SDK: four JSON calls signed with SigV4.
//! Credentials come from `~/.aws/credentials`, or from the AWS CLI for SSO,
//! assume-role and other profile types. An account that insists on MFA is unlocked
//! with a code: STS trades it and the access key for a session of 12 hours. The app keeps it, sealed.

use crate::logs::{Every, LogEvent, LogLine, Pace, level_of, rest, use_written_times};
use crate::span::Span;
use crate::{LogKind, LogSource};
use anyhow::{Context as _, Result, anyhow, bail};
use chrono::{DateTime, Local, TimeZone as _, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, watch};

const LIVE_POLL: Duration = Duration::from_secs(3);
/// Insights scans are billed per GB, so repeat them gently.
const QUERY_POLL: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct Credentials {
    pub key: String,
    pub secret: String,
    pub token: Option<String>,
}

type Ini = BTreeMap<String, BTreeMap<String, String>>;

fn parse_ini(text: &str) -> Ini {
    let mut out = Ini::new();
    let mut cur = String::new();
    for l in text.lines().map(str::trim).filter(|l| !l.starts_with(['#', ';'])) {
        if let Some(s) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            cur = s.trim().trim_start_matches("profile ").trim().to_owned();
            out.entry(cur.clone()).or_default();
        } else if let Some((k, v)) = l.split_once('=') {
            out.entry(cur.clone()).or_default().insert(k.trim().into(), v.trim().into());
        }
    }
    out
}

fn aws_file(var: &str, name: &str) -> Ini {
    let path = std::env::var_os(var)
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".aws").join(name)));
    path.and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse_ini(&t)).unwrap_or_default()
}

/// Profile names and their default region, for the picker.
pub fn profiles() -> Vec<(String, String)> {
    let mut all: BTreeMap<String, String> = BTreeMap::new();
    let files =
        [aws_file("AWS_SHARED_CREDENTIALS_FILE", "credentials"), aws_file("AWS_CONFIG_FILE", "config")];
    for (name, kv) in files.into_iter().flatten() {
        if name.is_empty() || name.starts_with("sso-session ") || name.starts_with("services ") {
            continue;
        }
        let r = all.entry(name).or_default();
        if let Some(region) = kv.get("region") {
            *r = region.clone();
        }
    }
    all.into_iter().collect()
}

fn from_map(m: &BTreeMap<String, String>) -> Option<Credentials> {
    Some(Credentials {
        key: m.get("aws_access_key_id")?.clone(),
        secret: m.get("aws_secret_access_key")?.clone(),
        token: m.get("aws_session_token").cloned(),
    })
}

fn named(profile: &str) -> &str {
    if profile.trim().is_empty() { "default" } else { profile.trim() }
}

type Sessions = BTreeMap<String, (Credentials, DateTime<Utc>)>;

/// Sessions opened with an MFA code, by the profile whose key they came from.
static SESSIONS: LazyLock<Mutex<Sessions>> = LazyLock::new(Default::default);
/// Wakes the logs that wait for a code.
static UNLOCKED: Notify = Notify::const_new();
const SESSION_SECS: i64 = 12 * 3600;

/// The profile with the lasting access key behind `name`, which can be a profile that only holds
/// an old session: `work-mfa` next to `work`, or `work` next to `work-long-term`. The key is
/// written in the file, or handed out by the program in `credential_process`.
fn key_behind(name: &str, creds: &Ini, config: &Ini) -> Option<String> {
    let mut names = vec![name.to_owned(), format!("{name}-long-term")];
    names.extend(name.strip_suffix("-mfa").map(str::to_owned));
    names.extend(config.get(name).and_then(|c| c.get("source_profile")).cloned());
    names.into_iter().find(|n| match creds.get(n).and_then(from_map) {
        Some(c) => c.token.is_none(),
        None => config.get(n).is_some_and(|c| c.contains_key("credential_process")),
    })
}

fn key_of(profile: &str) -> Option<String> {
    let creds = aws_file("AWS_SHARED_CREDENTIALS_FILE", "credentials");
    key_behind(named(profile), &creds, &aws_file("AWS_CONFIG_FILE", "config"))
}
/// The request was refused in a way an MFA code can fix.
#[derive(Debug)]
struct WantsMfa(String);

impl std::fmt::Display for WantsMfa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WantsMfa {}

pub fn wants_mfa(e: &anyhow::Error) -> bool {
    e.downcast_ref::<WantsMfa>().is_some()
}

/// What to say when AWS refuses. `session`: a session was used, not the lasting key.
fn refusal(profile: &str, kind: &str, msg: &str, session: bool, has_key: bool) -> anyhow::Error {
    let plain = format!("{kind}: {msg}");
    let expired = kind.starts_with("ExpiredToken") || kind == "UnrecognizedClientException";
    if has_key && session && expired {
        return WantsMfa(format!("The session of {profile} has expired. Enter a new MFA code")).into();
    }
    if has_key && !session && kind.starts_with("AccessDenied") {
        let sure = msg.contains("MFA") || msg.contains("MultiFactor");
        return WantsMfa(if sure { format!("{profile} needs an MFA code") } else { plain }).into();
    }
    anyhow!(plain)
}

/// The names that hold every word of `find`, in any letter case.
pub fn matching<'a>(names: &'a [String], find: &str) -> Vec<&'a String> {
    let find = find.to_lowercase();
    let hit = |n: &&String| {
        let n = n.to_lowercase();
        find.split_whitespace().all(|w| n.contains(w))
    };
    names.iter().filter(hit).collect()
}

/// The text inside the first `<tag>`. STS and IAM answer in small, flat XML.
fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let from = xml.find(&format!("<{name}>"))? + name.len() + 2;
    Some(xml[from..].split_once("</")?.0.trim())
}

/// A signed call to STS or IAM.
async fn ask_xml(c: &Credentials, service: &str, host: &str, region: &str, body: String) -> Result<String> {
    let http = reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?;
    let ct = "application/x-www-form-urlencoded; charset=utf-8";
    let res = post(&http, c, host, region, service, ct, None, body).await?;
    let ok = res.status().is_success();
    let text = res.text().await?;
    if !ok {
        bail!("{}", tag(&text, "Message").unwrap_or("AWS refused the request"));
    }
    Ok(text)
}

/// The first device in the answer that shows codes. Security keys are listed too, but have none.
fn code_device(xml: &str) -> Option<&str> {
    xml.split("<member>").filter_map(|m| tag(m, "SerialNumber")).find(|d| d.contains(":mfa/"))
}

/// The name an authenticator app usually gets: that of the user it belongs to.
fn usual_device(user: &str) -> Option<String> {
    let (account, path) = user.split_once(":user/")?;
    Some(format!("{account}:mfa/{}", path.rsplit('/').next()?))
}

/// Open a 12 hour session for `profile` with a code from the person's MFA device.
pub async fn unlock(profile: &str, region: &str, code: &str) -> Result<()> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        bail!("The MFA code is 6 digits");
    }
    let name = key_of(profile).with_context(|| format!("No access key found for {}", named(profile)))?;
    let key = stored(&name).await?;
    if key.token.is_some() {
        bail!("Profile {name} gives out a session, not an access key. A code cannot unlock it");
    }
    let config = aws_file("AWS_CONFIG_FILE", "config");
    let creds = aws_file("AWS_SHARED_CREDENTIALS_FILE", "credentials");
    let written = [named(profile), &name]
        .iter()
        .find_map(|n| [&config, &creds].iter().find_map(|f| f.get(*n)?.get("mfa_serial").cloned()));
    let device = match written {
        Some(d) => d,
        None => {
            let list = "Action=ListMFADevices&Version=2010-05-08".to_owned();
            let listed = ask_xml(&key, "iam", "iam.amazonaws.com", "us-east-1", list).await.ok();
            match listed.as_deref().and_then(code_device) {
                Some(d) => d.to_owned(),
                // Not everyone may look that up, but everyone may ask who they are.
                None => {
                    let who = "Action=GetCallerIdentity&Version=2011-06-15".to_owned();
                    let xml = ask_xml(&key, "sts", "sts.amazonaws.com", "us-east-1", who).await?;
                    tag(&xml, "Arn").and_then(usual_device).with_context(|| {
                        format!(
                            "Cannot find your MFA device. Add mfa_serial to profile {name} in ~/.aws/config"
                        )
                    })?
                }
            }
        }
    };
    let region = Some(region.trim()).filter(|r| valid_region(r)).unwrap_or("us-east-1");
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("Action", "GetSessionToken")
        .append_pair("Version", "2011-06-15")
        .append_pair("DurationSeconds", &SESSION_SECS.to_string())
        .append_pair("SerialNumber", &device)
        .append_pair("TokenCode", &code)
        .finish();
    let xml = ask_xml(&key, "sts", &format!("sts.{region}.amazonaws.com"), region, body).await?;
    let get = |t: &str| tag(&xml, t).map(str::to_owned).context("AWS sent no session");
    let session = Credentials {
        key: get("AccessKeyId")?,
        secret: get("SecretAccessKey")?,
        token: Some(get("SessionToken")?),
    };
    // A minute early, so it never runs out half way through a request.
    let until = Utc::now() + chrono::Duration::seconds(SESSION_SECS - 60);
    SESSIONS.lock().unwrap().insert(name, (session, until));
    UNLOCKED.notify_waiters();
    Ok(())
}

/// A session on its way to the disk or back. `vault.rs` seals all of it that is secret.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "aws")]
pub struct Kept {
    pub profile: String,
    access: String,
    secret: String,
    token: String,
    pub until: DateTime<Utc>,
}

/// The sessions that still work.
pub fn sessions() -> Vec<Kept> {
    let all = SESSIONS.lock().unwrap();
    all.iter()
        .filter(|(_, (_, until))| *until > Utc::now())
        .map(|(profile, (c, until))| Kept {
            profile: profile.clone(),
            access: c.key.clone(),
            secret: c.secret.clone(),
            token: c.token.clone().unwrap_or_default(),
            until: *until,
        })
        .collect()
}

/// Go on with the sessions of the last time. Those that ended, or were sealed elsewhere, are left out.
pub fn resume(kept: Vec<Kept>) {
    let mut all = SESSIONS.lock().unwrap();
    for k in kept {
        let whole = [&k.access, &k.secret, &k.token].iter().all(|s| !s.is_empty() && !crate::vault::shut(s));
        if whole && k.until > Utc::now() {
            let c = Credentials { key: k.access, secret: k.secret, token: Some(k.token) };
            all.insert(k.profile, (c, k.until));
        }
    }
}

/// Forget every session. The logs ask for a code again.
pub fn sign_out() {
    SESSIONS.lock().unwrap().clear();
}

pub async fn credentials(profile: &str) -> Result<Credentials> {
    let name = named(profile);
    if let Some(key) = key_of(name)
        && let Some((c, until)) = SESSIONS.lock().unwrap().get(&key)
        && *until > Utc::now()
    {
        return Ok(c.clone());
    }
    stored(name).await
}

/// What the profile itself gives, without a session opened here.
async fn stored(name: &str) -> Result<Credentials> {
    if let Some(c) = aws_file("AWS_SHARED_CREDENTIALS_FILE", "credentials").get(name).and_then(from_map) {
        return Ok(c);
    }
    let owned = name.to_owned();
    let out = tokio::task::spawn_blocking(move || {
        let mut c = std::process::Command::new("aws");
        c.args(["configure", "export-credentials", "--profile", &owned, "--format", "process"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            c.creation_flags(0x0800_0000); // no console window
        }
        c.output()
    })
    .await?
    .map_err(|_| {
        anyhow!("Profile \"{name}\" has no access key, and the AWS CLI is not installed to sign in")
    })?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr);
        bail!("Profile \"{name}\": {} (try: aws sso login --profile {name})", e.trim());
    }
    let v: Value = serde_json::from_slice(&out.stdout)?;
    let s = |k: &str| v[k].as_str().map(str::to_owned);
    Ok(Credentials {
        key: s("AccessKeyId").context("The AWS CLI returned no access key")?,
        secret: s("SecretAccessKey").context("The AWS CLI returned no secret key")?,
        token: s("SessionToken"),
    })
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn mac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("any key size");
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

/// SigV4 `Authorization` value. `headers` must be lowercase and sorted.
fn sign(
    c: &Credentials,
    region: &str,
    service: &str,
    when: DateTime<Utc>,
    headers: &[(&str, &str)],
    body: &str,
) -> String {
    let date = when.format("%Y%m%d").to_string();
    let names = headers.iter().map(|h| h.0).collect::<Vec<_>>().join(";");
    let canon: String = headers.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let request = format!("POST\n/\n\n{canon}\n{names}\n{}", hex(&Sha256::digest(body)));
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{scope}\n{}",
        when.format("%Y%m%dT%H%M%SZ"),
        hex(&Sha256::digest(request))
    );
    let k = mac(format!("AWS4{}", c.secret).as_bytes(), &date);
    let k = mac(&mac(&mac(&k, region), service), "aws4_request");
    format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={names}, Signature={}",
        c.key,
        hex(&mac(&k, &to_sign))
    )
}

fn valid_region(r: &str) -> bool {
    !r.is_empty() && r.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// A signed POST. `target` names the action of JSON services.
#[allow(clippy::too_many_arguments)]
async fn post(
    http: &reqwest::Client,
    c: &Credentials,
    host: &str,
    region: &str,
    service: &str,
    content_type: &str,
    target: Option<&str>,
    body: String,
) -> Result<reqwest::Response> {
    let when = Utc::now();
    let date = when.format("%Y%m%dT%H%M%SZ").to_string();
    let mut h = vec![("content-type", content_type), ("host", host), ("x-amz-date", &date)];
    h.extend(c.token.as_deref().map(|t| ("x-amz-security-token", t)));
    h.extend(target.map(|t| ("x-amz-target", t)));
    let auth = sign(c, region, service, when, &h, &body);
    let mut r = http.post(format!("https://{host}/")).header("authorization", auth);
    for (k, v) in h.iter().filter(|h| h.0 != "host") {
        r = r.header(*k, *v);
    }
    r.body(body).send().await.context("Cannot reach AWS")
}

pub struct Client {
    profile: String,
    http: reqwest::Client,
    creds: Credentials,
    region: String,
}

impl Client {
    pub async fn new(profile: &str, region: &str) -> Result<Self> {
        let mut region = region.trim().to_owned();
        if region.is_empty() {
            region = profiles().into_iter().find(|x| x.0 == named(profile)).map(|x| x.1).unwrap_or_default();
        }
        if !valid_region(&region) {
            bail!("Set a region, like ap-southeast-1");
        }
        Ok(Self {
            profile: named(profile).to_owned(),
            http: reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?,
            creds: credentials(profile).await?,
            region,
        })
    }

    async fn call(&self, action: &str, body: Value) -> Result<Value> {
        let host = format!("logs.{}.amazonaws.com", self.region);
        let target = format!("Logs_20140328.{action}");
        let (c, ct) = (&self.creds, "application/x-amz-json-1.1");
        let res =
            post(&self.http, c, &host, &self.region, "logs", ct, Some(&target), body.to_string()).await?;
        let ok = res.status().is_success();
        let v: Value = res.json_or_null().await;
        if !ok {
            let kind = v["__type"].as_str().unwrap_or("Error").rsplit('#').next().unwrap_or("");
            let msg = v["message"].as_str().or(v["Message"].as_str()).unwrap_or("request refused");
            let has_key = key_of(&self.profile).is_some();
            return Err(refusal(&self.profile, kind, msg, self.creds.token.is_some(), has_key));
        }
        Ok(v)
    }

    /// The names of all log groups. AWS can search them too, but only in the exact letter case
    /// and for no more than 50, so that is left to [`matching`].
    pub async fn groups(&self) -> Result<Vec<String>> {
        let mut out: Vec<String> = vec![];
        let mut body = json!({"limit": 50});
        // 10,000 groups, where the AWS console stops as well.
        for _ in 0..200 {
            let v = self.call("DescribeLogGroups", body.clone()).await?;
            let page = v["logGroups"].as_array().into_iter().flatten();
            out.extend(page.filter_map(|g| g["logGroupName"].as_str().map(str::to_owned)));
            match v["nextToken"].as_str() {
                Some(t) => body["nextToken"] = json!(t),
                None => break,
            }
        }
        Ok(out)
    }

    /// Run a Logs Insights query over that time and wait for it.
    pub async fn insights(&self, groups: &[String], query: &str, span: Span) -> Result<Vec<Value>> {
        let (from, to) = span.bounds(Utc::now().timestamp());
        let v = self
            .call(
                "StartQuery",
                json!({"logGroupNames": groups, "queryString": query,
                       "startTime": from, "endTime": to}),
            )
            .await?;
        let id = v["queryId"].as_str().context("CloudWatch returned no query id")?.to_owned();
        for _ in 0..120 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let v = self.call("GetQueryResults", json!({"queryId": id})).await?;
            match v["status"].as_str() {
                Some("Complete") => return Ok(v["results"].as_array().cloned().unwrap_or_default()),
                Some("Running" | "Scheduled") => {}
                s => bail!("Query {}", s.unwrap_or("failed").to_lowercase()),
            }
        }
        bail!("The query took longer than a minute")
    }
}

trait JsonOrNull {
    async fn json_or_null(self) -> Value;
}

impl JsonOrNull for reqwest::Response {
    async fn json_or_null(self) -> Value {
        self.bytes().await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
    }
}

/// One Insights result row as a log line. Extra fields are shown as `key=value`.
fn row(source: &str, r: &Value) -> (String, LogLine) {
    let (mut at, mut msg, mut stream, mut ptr, mut extra) =
        (Local::now(), String::new(), String::new(), String::new(), vec![]);
    for f in r.as_array().into_iter().flatten() {
        let (k, v) = (f["field"].as_str().unwrap_or(""), f["value"].as_str().unwrap_or(""));
        match k {
            "@ptr" => ptr = v.into(),
            "@message" => msg = v.trim_end().into(),
            "@logStream" => stream = v.into(),
            "@timestamp" => {
                if let Ok(t) = chrono::NaiveDateTime::parse_from_str(v, "%Y-%m-%d %H:%M:%S%.f") {
                    at = Utc.from_utc_datetime(&t).with_timezone(&Local);
                }
            }
            _ => extra.push(format!("{k}={v}")),
        }
    }
    let text = [msg, extra.join("  ")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ");
    let key = if ptr.is_empty() { format!("{at}{text}") } else { ptr };
    (key, LogLine { source: source.into(), origin: stream, at, level: level_of(&text), text })
}

pub async fn follow(
    source: LogSource,
    mut pace: watch::Receiver<Pace>,
    on: impl Fn(LogEvent) + Send + Sync + 'static,
) {
    let LogKind::CloudWatch { profile, region, groups, query, minutes, between } = &source.kind else {
        return;
    };
    let report = |ok: bool, text: String, mfa: bool, busy: bool| {
        on(LogEvent::Status { source: source.id.clone(), ok, text, mfa, busy });
    };
    let status = |ok: bool, text: String| report(ok, text, false, false);
    let busy = |text: String| report(true, text, false, true);
    if groups.is_empty() {
        return status(false, "Choose a log group".into());
    }
    let mut seen: HashSet<String> = HashSet::new();
    loop {
        busy("Connecting to AWS".into());
        let e = match Client::new(profile, region).await {
            Err(e) => e,
            Ok(c) => {
                let live = query.trim().is_empty();
                let mut since = Utc::now().timestamp_millis() - (*minutes).clamp(1, 60) as i64 * 60_000;
                // Worth telling for the first look and for each that someone asks for.
                let mut told = None;
                loop {
                    let (asked, over) = {
                        let p = pace.borrow();
                        (p.asked, p.span)
                    };
                    let own = between.map_or(Span::Last((*minutes).max(1)), |(a, b)| Span::Between(a, b));
                    let span = if live { Span::Last((*minutes).clamp(1, 60)) } else { over.unwrap_or(own) };
                    let fixed = matches!(span, Span::Between(..));
                    if told.replace(asked) != Some(asked) {
                        busy(match span {
                            Span::Last(m) => format!("Searching the last {m} min"),
                            Span::Between(..) => format!("Searching {}", span.label()),
                        });
                    }
                    let r = if live {
                        live_tail(&c, &source.id, groups, &mut since).await
                    } else {
                        c.insights(groups, query, span)
                            .await
                            .map(|v| v.iter().map(|r| row(&source.id, r)).collect())
                    };
                    match r {
                        Err(e) => break e,
                        Ok(rows) => {
                            let mut fresh: Vec<LogLine> = rows
                                .into_iter()
                                .filter(|(k, _)| seen.insert(k.clone()))
                                .map(|(_, l)| l)
                                .collect();
                            if seen.len() > 200_000 {
                                seen.clear();
                            }
                            fresh.sort_by_key(|l| l.at);
                            use_written_times(&mut fresh);
                            if !fresh.is_empty() {
                                on(LogEvent::Lines(fresh));
                            }
                            let every = match pace.borrow().every {
                                Every::Usual if live => "Live".to_owned(),
                                Every::Usual => "Repeats every 30 s".into(),
                                Every::Seconds(s) if live => format!("Looks every {s} s"),
                                Every::Seconds(s) => format!("Repeats every {} s", s.max(30)),
                                Every::Hand => "Waits for you to refresh".into(),
                            };
                            status(true, if fixed { "A fixed time".into() } else { every });
                        }
                    }
                    let usual = if live { LIVE_POLL } else { QUERY_POLL };
                    let least = if live { Duration::from_secs(1) } else { QUERY_POLL };
                    if fixed {
                        // Nothing new comes into a time that is over, so only asking looks again.
                        if pace.changed().await.is_err() {
                            return;
                        }
                    } else {
                        rest(&mut pace, usual, least).await;
                    }
                }
            }
        };
        report(false, format!("{e:#}"), wants_mfa(&e), false);
        // Expired sessions recover once the user signs in again, here or elsewhere.
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(20)) => {}
            _ = UNLOCKED.notified() => {}
            Ok(()) = pace.changed() => {}
        }
    }
}

async fn live_tail(
    c: &Client,
    source: &str,
    groups: &[String],
    since: &mut i64,
) -> Result<Vec<(String, LogLine)>> {
    let mut out = vec![];
    let from = *since;
    for g in groups {
        let mut token: Option<String> = None;
        for _ in 0..10 {
            let mut b = json!({"logGroupName": g, "startTime": from, "limit": 1000});
            if let Some(t) = &token {
                b["nextToken"] = json!(t);
            }
            let v = c.call("FilterLogEvents", b).await?;
            for e in v["events"].as_array().into_iter().flatten() {
                let ts = e["timestamp"].as_i64().unwrap_or(0);
                // Look back a little next time, late events arrive out of order.
                *since = (*since).max(ts - 10_000);
                let text = e["message"].as_str().unwrap_or("").trim_end().to_owned();
                out.push((
                    e["eventId"].as_str().unwrap_or("").to_owned(),
                    LogLine {
                        source: source.into(),
                        origin: e["logStreamName"].as_str().unwrap_or("").into(),
                        at: Local.timestamp_millis_opt(ts).single().unwrap_or_else(Local::now),
                        level: level_of(&text),
                        text,
                    },
                ));
            }
            token = v["nextToken"].as_str().map(str::to_owned);
            if token.is_none() {
                break;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "post-vanilla" from the AWS SigV4 test suite.
    #[test]
    fn signature_matches_aws_test_suite() {
        let c = Credentials {
            key: "AKIDEXAMPLE".into(),
            secret: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            token: None,
        };
        let when = Utc.with_ymd_and_hms(2015, 8, 30, 12, 36, 0).unwrap();
        let h = [("host", "example.amazonaws.com"), ("x-amz-date", "20150830T123600Z")];
        let s = sign(&c, "us-east-1", "service", when, &h, "");
        assert!(s.ends_with("5da7c1a2acd57cee7505fc6676e4e544621c30862966e37dddb68e92efbe5d6b"), "{s}");
    }

    #[test]
    fn finds_the_key_behind_a_session() {
        let key = "aws_access_key_id=K\naws_secret_access_key=S\n";
        let creds = parse_ini(&format!(
            "[work]\n{key}[work-mfa]\n{key}aws_session_token=T\n[home-long-term]\n{key}[home]\n{key}aws_session_token=T\n[lone]\n{key}aws_session_token=T\n[vault-mfa]\n{key}aws_session_token=T\n"
        ));
        let config =
            parse_ini("[profile role]\nsource_profile = work\n[profile vault]\ncredential_process = tool\n");
        let at = |n: &str| key_behind(n, &creds, &config);
        assert_eq!(at("work").as_deref(), Some("work"));
        assert_eq!(at("work-mfa").as_deref(), Some("work"));
        assert_eq!(at("home").as_deref(), Some("home-long-term"));
        assert_eq!(at("role").as_deref(), Some("work"));
        assert_eq!(at("lone"), None);
        // The key is not in the file, a program hands it out.
        assert_eq!(at("vault").as_deref(), Some("vault"));
        assert_eq!(at("vault-mfa").as_deref(), Some("vault"));
    }

    #[test]
    fn knows_when_a_code_helps() {
        let deny = "not authorized, with an explicit deny: policy/Force_MFA";
        let e = refusal("work", "AccessDeniedException", deny, false, true);
        assert!(wants_mfa(&e));
        assert_eq!(e.to_string(), "work needs an MFA code");
        assert!(wants_mfa(&refusal("work", "ExpiredTokenException", "expired", true, true)));
        // Refused although unlocked, or no key to unlock with: a code changes nothing.
        assert!(!wants_mfa(&refusal("work", "AccessDeniedException", deny, true, true)));
        assert!(!wants_mfa(&refusal("lone", "ExpiredTokenException", "expired", true, false)));
        let e = refusal("work", "ResourceNotFoundException", "no group", false, true);
        assert_eq!((wants_mfa(&e), e.to_string().as_str()), (false, "ResourceNotFoundException: no group"));
    }

    #[test]
    fn a_session_goes_on_after_a_restart() {
        let kept = |profile: &str, secret: &str, hours: i64| Kept {
            profile: profile.into(),
            access: "K".into(),
            secret: secret.into(),
            token: "T".into(),
            until: Utc::now() + chrono::Duration::hours(hours),
        };
        let good = kept("till", "S", 3);
        // One that ended, and one from another computer.
        let all = vec![good.clone(), kept("old", "S", -1), kept("far", "sealed:1:abc", 3)];
        let file = serde_json::to_string(&all).unwrap();
        assert!(sessions().is_empty());
        resume(serde_json::from_str(&file).unwrap());
        assert_eq!(sessions(), [good]);
        sign_out();
        assert!(sessions().is_empty());
    }

    #[test]
    fn finds_groups_in_any_case() {
        let all = ["Shop-Bill-LOGS", "Shop-Api-LOGS", "/aws/lambda/billing"].map(String::from);
        assert_eq!(matching(&all, "bill"), [&all[0], &all[2]]);
        assert_eq!(matching(&all, " logs shop-b "), [&all[0]]);
        assert_eq!(matching(&all, "").len(), 3);
        assert!(matching(&all, "nothing").is_empty());
    }

    #[test]
    fn reads_aws_xml() {
        let x = "<R><Credentials><AccessKeyId>A</AccessKeyId>\n<SessionToken>t/+=</SessionToken></Credentials></R>";
        assert_eq!((tag(x, "AccessKeyId"), tag(x, "SessionToken")), (Some("A"), Some("t/+=")));
        assert_eq!(tag(x, "Message"), None);
        let x = "<member><SerialNumber>arn:aws:iam::1:u2f/k</SerialNumber></member><member><SerialNumber>arn:aws:iam::1:mfa/me</SerialNumber></member>";
        assert_eq!(code_device(x), Some("arn:aws:iam::1:mfa/me"));
        assert_eq!(usual_device("arn:aws:iam::1:user/team/me").as_deref(), Some("arn:aws:iam::1:mfa/me"));
        assert_eq!(usual_device("arn:aws:sts::1:assumed-role/r/me"), None);
    }

    #[test]
    fn reads_profiles_and_rows() {
        let i = parse_ini(
            "[default]\naws_access_key_id = A\naws_secret_access_key=B=\n# x\n[profile dev]\nregion = ap-southeast-1\n",
        );
        assert_eq!(from_map(&i["default"]).unwrap().secret, "B=");
        assert_eq!(i["dev"]["region"], "ap-southeast-1");
        let r = json!([{"field":"@timestamp","value":"2026-01-02 03:04:05.678"},
                       {"field":"@message","value":"ERROR boom\n"},{"field":"n","value":"3"},
                       {"field":"@ptr","value":"p"}]);
        let (k, l) = row("s", &r);
        assert_eq!((k.as_str(), l.text.as_str()), ("p", "ERROR boom  n=3"));
        assert_eq!(l.at.with_timezone(&Utc).to_rfc3339(), "2026-01-02T03:04:05.678+00:00");
    }
}
