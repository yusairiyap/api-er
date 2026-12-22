//! CloudWatch Logs without the AWS SDK: four JSON calls signed with SigV4.
//! Credentials come from `~/.aws/credentials`, or from the AWS CLI for SSO,
//! assume-role and other profile types.

use crate::logs::{LogEvent, LogLine, level_of};
use crate::{LogKind, LogSource};
use anyhow::{Context as _, Result, anyhow, bail};
use chrono::{DateTime, Local, TimeZone as _, Utc};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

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
    let files = [
        aws_file("AWS_SHARED_CREDENTIALS_FILE", "credentials"),
        aws_file("AWS_CONFIG_FILE", "config"),
    ];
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

pub async fn credentials(profile: &str) -> Result<Credentials> {
    let name = if profile.trim().is_empty() { "default" } else { profile.trim() };
    if let Some(c) =
        aws_file("AWS_SHARED_CREDENTIALS_FILE", "credentials").get(name).and_then(from_map)
    {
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

pub struct Client {
    http: reqwest::Client,
    creds: Credentials,
    region: String,
}

impl Client {
    pub async fn new(profile: &str, region: &str) -> Result<Self> {
        let mut region = region.trim().to_owned();
        if region.is_empty() {
            let p = if profile.trim().is_empty() { "default" } else { profile.trim() };
            region = profiles().into_iter().find(|x| x.0 == p).map(|x| x.1).unwrap_or_default();
        }
        let valid = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if region.is_empty() || !region.chars().all(valid) {
            bail!("Set a region, like ap-southeast-1");
        }
        Ok(Self {
            http: reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?,
            creds: credentials(profile).await?,
            region,
        })
    }

    async fn call(&self, action: &str, body: Value) -> Result<Value> {
        let host = format!("logs.{}.amazonaws.com", self.region);
        let target = format!("Logs_20140328.{action}");
        let when = Utc::now();
        let date = when.format("%Y%m%dT%H%M%SZ").to_string();
        let body = body.to_string();
        let ct = "application/x-amz-json-1.1";
        let mut h: Vec<(&str, &str)> = vec![("content-type", ct), ("host", &host), ("x-amz-date", &date)];
        if let Some(t) = &self.creds.token {
            h.push(("x-amz-security-token", t));
        }
        h.push(("x-amz-target", &target));
        let auth = sign(&self.creds, &self.region, "logs", when, &h, &body);
        let mut r = self.http.post(format!("https://{host}/")).header("authorization", auth);
        for (k, v) in h.iter().filter(|h| h.0 != "host") {
            r = r.header(*k, *v);
        }
        let res = r.body(body).send().await.context("Cannot reach CloudWatch")?;
        let ok = res.status().is_success();
        let v: Value = res.json_or_null().await;
        if !ok {
            let kind = v["__type"].as_str().unwrap_or("Error").rsplit('#').next().unwrap_or("");
            let msg = v["message"].as_str().or(v["Message"].as_str()).unwrap_or("request refused");
            bail!("{kind}: {msg}");
        }
        Ok(v)
    }

    /// Log groups whose name contains `find`.
    pub async fn groups(&self, find: &str) -> Result<Vec<String>> {
        let mut body = json!({"limit": 50});
        if !find.trim().is_empty() {
            body["logGroupNamePattern"] = json!(find.trim());
        }
        let v = self.call("DescribeLogGroups", body).await?;
        Ok(v["logGroups"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| g["logGroupName"].as_str().map(str::to_owned))
            .collect())
    }

    /// Run a Logs Insights query over the last `minutes` and wait for it.
    pub async fn insights(&self, groups: &[String], query: &str, minutes: u32) -> Result<Vec<Value>> {
        let now = Utc::now().timestamp();
        let v = self
            .call(
                "StartQuery",
                json!({"logGroupNames": groups, "queryString": query,
                       "startTime": now - minutes.max(1) as i64 * 60, "endTime": now}),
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

pub async fn follow(source: LogSource, on: impl Fn(LogEvent) + Send + Sync + 'static) {
    let LogKind::CloudWatch { profile, region, groups, query, minutes } = &source.kind else {
        return;
    };
    let status = |ok: bool, text: String| {
        on(LogEvent::Status { source: source.id.clone(), ok, text });
    };
    if groups.is_empty() {
        return status(false, "Choose a log group".into());
    }
    let mut seen: HashSet<String> = HashSet::new();
    loop {
        status(true, "Connecting".into());
        let e = match Client::new(profile, region).await {
            Err(e) => e,
            Ok(c) => {
                let live = query.trim().is_empty();
                let mut since = Utc::now().timestamp_millis() - (*minutes).clamp(1, 60) as i64 * 60_000;
                loop {
                    let r = if live {
                        live_tail(&c, &source.id, groups, &mut since).await
                    } else {
                        c.insights(groups, query, *minutes)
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
                            if !fresh.is_empty() {
                                on(LogEvent::Lines(fresh));
                            }
                            status(true, if live { "Live".into() } else { "Repeats every 30 s".into() });
                        }
                    }
                    tokio::time::sleep(if live { LIVE_POLL } else { QUERY_POLL }).await;
                }
            }
        };
        status(false, format!("{e:#}"));
        // Expired sessions recover once the user signs in again.
        tokio::time::sleep(Duration::from_secs(20)).await;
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
        assert!(
            s.ends_with("5da7c1a2acd57cee7505fc6676e4e544621c30862966e37dddb68e92efbe5d6b"),
            "{s}"
        );
    }

    #[test]
    fn reads_profiles_and_rows() {
        let i = parse_ini("[default]\naws_access_key_id = A\naws_secret_access_key=B=\n# x\n[profile dev]\nregion = ap-southeast-1\n");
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
