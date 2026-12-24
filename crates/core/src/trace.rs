//! Which part of an answer says which log lines belong to it, such as a reference or a trace id.

use crate::model::{Follow, Response};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

/// Larger answers are not looked through, and longer values do not end up in a log line.
const BODY: usize = 1 << 20;
const LONGEST: usize = 200;
const MOST: usize = 200;

/// A value of an answer, by the way to it: `data.referenceId`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub value: String,
    header: bool,
}

/// Names that are made to find things again, the best ones first.
const NAMES: [&str; 25] = [
    "referenceid",
    "referenceno",
    "referencenumber",
    "refid",
    "refno",
    "reference",
    "correlationid",
    "transactionid",
    "transactionno",
    "transactionnumber",
    "txnid",
    "txid",
    "traceid",
    "traceparent",
    "requestid",
    "orderid",
    "orderno",
    "ordernumber",
    "paymentid",
    "invoiceid",
    "invoiceno",
    "messageid",
    "operationid",
    "jobid",
    "id",
];

/// Letter case and signs do not matter: `Reference-Id` is `referenceId`.
fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn last(name: &str) -> String {
    plain(name.rsplit('.').next().unwrap_or(name))
}

impl Found {
    fn new(name: &str, value: &str, header: bool) -> Option<Self> {
        let value = value.trim();
        let fits = !value.is_empty() && value.len() <= LONGEST && !value.contains(['\n', '\r']);
        (fits && !crate::past::private(name)).then(|| Self { name: name.into(), value: value.into(), header })
    }

    /// Whether only one request would have this value: not an amount, a date or a word.
    fn is_unique(&self) -> bool {
        static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d\d-\d\d").unwrap());
        let v = &self.value;
        let sign = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':');
        v.len() >= 6 && v.contains(|c: char| c.is_ascii_digit()) && v.chars().all(sign) && !DATE.is_match(v)
    }

    /// Less is better.
    fn rank(&self) -> Option<usize> {
        if !self.is_unique() {
            return None;
        }
        let name = last(&self.name);
        let place = |fits: &dyn Fn(&str) -> bool| NAMES.iter().position(|n| fits(n));
        let rank = match (place(&|n| n == name), place(&|n| name.ends_with(n))) {
            (Some(i), _) => i * 10,
            (_, Some(i)) => 1000 + i * 10,
            _ => return None,
        };
        Some(rank + self.name.matches('.').count() + if self.header { 200 } else { 0 })
    }
}

fn walk(v: &Value, name: &str, out: &mut Vec<Found>) {
    let under = |k: &str| if name.is_empty() { k.to_owned() } else { format!("{name}.{k}") };
    if out.len() >= MOST {
        return;
    }
    match v {
        Value::Object(o) => o.iter().for_each(|(k, v)| walk(v, &under(k), out)),
        Value::Array(a) => a.iter().enumerate().for_each(|(i, v)| walk(v, &under(&i.to_string()), out)),
        Value::String(s) => out.extend(Found::new(name, s, false)),
        Value::Number(n) => out.extend(Found::new(name, &n.to_string(), false)),
        _ => {}
    }
}

/// Everything in an answer that a log could be searched for. Secrets are left out.
pub fn keys(r: &Response) -> Vec<Found> {
    let mut out = vec![];
    if r.body.len() <= BODY {
        if let Ok(v) = serde_json::from_slice::<Value>(&r.body) {
            walk(&v, "", &mut out);
        } else if r.body.trim_ascii_start().starts_with(b"<") {
            static LEAF: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"<([\w:.-]+)(?:\s[^<>]*)?>([^<>]+)</").unwrap());
            let text = r.text();
            out.extend(LEAF.captures_iter(&text).filter_map(|c| Found::new(&c[1], &c[2], false)).take(MOST));
        }
    }
    for (k, v) in &r.headers {
        let name = plain(k);
        if !["trace", "correlation", "request", "reference", "transaction"].iter().any(|w| name.contains(w)) {
            continue;
        }
        // Version, trace, span and flags. Logs hold the trace.
        let v = if name == "traceparent" { v.split('-').nth(1).unwrap_or(v) } else { v };
        out.extend(Found::new(k, v, true));
    }
    out
}

/// The one to follow, if the answer has it.
pub fn pick<'a>(how: &Follow, all: &'a [Found]) -> Option<&'a Found> {
    match how {
        Follow::Off => None,
        Follow::Auto => all.iter().filter_map(|f| Some((f.rank()?, f))).min_by_key(|f| f.0).map(|f| f.1),
        Follow::Key(k) => {
            let (whole, end) = (plain(k), last(k));
            all.iter().find(|f| plain(&f.name) == whole).or_else(|| all.iter().find(|f| last(&f.name) == end))
        }
    }
}

/// All of them, the most telling first.
pub fn offers(all: &[Found]) -> Vec<&Found> {
    let mut v: Vec<&Found> = all.iter().collect();
    v.sort_by_key(|f| (f.rank().unwrap_or(usize::MAX), !f.is_unique()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(body: &str, headers: &[(&str, &str)]) -> Response {
        Response {
            status: 200,
            status_text: "OK".into(),
            version: "HTTP/1.1".into(),
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: body.as_bytes().to_vec(),
            remote: String::new(),
        }
    }

    fn followed(how: Follow, body: &str, headers: &[(&str, &str)]) -> Option<String> {
        let all = keys(&answer(body, headers));
        pick(&how, &all).map(|f| format!("{}={}", f.name, f.value))
    }

    #[test]
    fn finds_what_to_follow_by_itself() {
        let body = r#"{"status":"PAID","amount":1250000,"date":"2026-12-24T10:00:00","customerId":"C-100200",
            "data":{"referenceId":"cup-00042-ab","orderId":"LATTE-000042"}}"#;
        assert_eq!(followed(Follow::Auto, body, &[]).unwrap(), "data.referenceId=cup-00042-ab");
        // Not a number that any order could have, and not a word.
        assert_eq!(followed(Follow::Auto, r#"{"id":42,"reference":"counter"}"#, &[]), None);
        assert_eq!(followed(Follow::Auto, "not json", &[]), None);
        let xml = "<r><Amount>5</Amount><ReferenceId a='1'>AB12345</ReferenceId></r>";
        assert_eq!(followed(Follow::Auto, xml, &[]).unwrap(), "ReferenceId=AB12345");
        let trace = [("traceparent", "00-4bf92f3577b34da6-00f067aa-01"), ("Date", "today 1")];
        assert_eq!(followed(Follow::Auto, "[]", &trace).unwrap(), "traceparent=4bf92f3577b34da6");
        // A plain id in the body before one of the connection.
        let id = [("X-Request-Id", "aaaaaa11")];
        assert_eq!(followed(Follow::Auto, r#"{"id":"bbbbbb22"}"#, &id).unwrap(), "id=bbbbbb22");
        assert_eq!(followed(Follow::Auto, r#"{"ok":true}"#, &id).unwrap(), "X-Request-Id=aaaaaa11");
    }

    #[test]
    fn follows_the_key_it_is_told_to() {
        let body =
            r#"{"referenceId":"cup00042","table":7,"items":[{"cup_no":"L"}],"accessToken":"abc12345"}"#;
        let key = |k: &str| followed(Follow::Key(k.into()), body, &[]);
        assert_eq!(key("table").unwrap(), "table=7");
        assert_eq!(key("CupNo").unwrap(), "items.0.cup_no=L");
        // Somewhere else than last time.
        assert_eq!(key("data.referenceId").unwrap(), "referenceId=cup00042");
        assert_eq!(key("gone"), None);
        assert_eq!(key("accessToken"), None, "never a secret");
        assert_eq!(followed(Follow::Off, body, &[]), None);
    }
}
