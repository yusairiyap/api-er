//! The parts of a log line that can be a column of a table: found by themselves in XML, JSON and
//! `name=value`, or taken from between the words around something once selected.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ops::Range;
use std::sync::LazyLock;

/// No more of a line is read, and no more fields are offered.
const READ: usize = 64 * 1024;
const MOST: usize = 60;

/// One way of finding the value of a column in a line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Rule {
    /// A field that [`fields`] finds.
    Field(String),
    /// What stands between two texts. No `before` is the start of the line, no `after` its end.
    Between { before: String, after: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogColumn {
    pub name: String,
    /// The first that finds something wins: lines of different shapes can fill one column.
    pub rules: Vec<Rule>,
    /// Set by dragging. Otherwise it follows what is in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
}

impl LogColumn {
    /// `found` is what [`fields`] says about the same text.
    pub fn value(&self, text: &str, found: &[(String, String)]) -> Option<String> {
        self.rules.iter().find_map(|r| match r {
            Rule::Field(name) => found.iter().find(|f| f.0 == *name).map(|f| f.1.clone()),
            Rule::Between { before, after } => taken(text, before, after),
        })
    }
}

fn taken(text: &str, before: &str, after: &str) -> Option<String> {
    let text = head(text);
    let from = if before.is_empty() { 0 } else { text.find(before)? + before.len() };
    let rest = text[from..].lines().next().unwrap_or_default();
    let to = if after.is_empty() { rest.len() } else { rest.find(after).unwrap_or(rest.len()) };
    Some(rest[..to].trim().to_owned()).filter(|v| !v.is_empty())
}

fn head(text: &str) -> &str {
    &text[..text.floor_char_boundary(READ)]
}

/// Every field of a line by its name, in the order they come. One that comes more than once has all
/// of its values.
pub fn fields(text: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    // What is read is blanked, so nothing is found twice.
    let mut rest = head(text).to_owned();
    xml(&mut rest, &mut out);
    json(&mut rest, &mut out);
    pairs(&rest, &mut out);
    out
}

fn add(out: &mut Vec<(String, String)>, name: &str, value: &str) {
    let (name, value) = (name.trim(), value.trim());
    if name.is_empty() || value.is_empty() {
        return;
    }
    let room = out.len() < MOST;
    match out.iter_mut().find(|f| f.0 == name) {
        Some(f) => {
            f.1.push_str(", ");
            f.1.push_str(value);
        }
        None if room => out.push((name.to_owned(), value.to_owned())),
        None => {}
    }
}

fn blank(text: &mut String, part: Range<usize>) {
    let spaces = " ".repeat(part.len());
    text.replace_range(part, &spaces);
}

fn plain(text: &str) -> String {
    let marks = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&#xD;", "\r")];
    let text = marks.iter().fold(text.to_owned(), |t, (a, b)| t.replace(a, b));
    text.replace("&#xA;", "\n").replace("&amp;", "&")
}

/// Attributes as `Element Attribute`, and what an element holds under its name, or under its `Name`
/// when it has one, as the data of a Windows event does.
fn xml(rest: &mut String, out: &mut Vec<(String, String)>) {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"<(/?)([A-Za-z_][\w:.-]*)((?:\s+[\w:.-]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*(/?)>"#).unwrap()
    });
    static ATTR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"([\w:.-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
    let text = rest.clone();
    let tags: Vec<_> = TAG.captures_iter(&text).collect();
    // A single `<word>` in a sentence is no XML.
    let closes = |c: &regex::Captures| &c[1] == "/" || &c[4] == "/";
    if !tags.iter().any(closes) {
        return;
    }
    for (i, tag) in tags.iter().enumerate() {
        let all = tag.get(0).unwrap().range();
        blank(rest, all.clone());
        if &tag[1] == "/" {
            continue;
        }
        let element = &tag[2];
        let mut named = None;
        for a in ATTR.captures_iter(&tag[3]) {
            let (name, value) = (&a[1], plain(a.get(2).or(a.get(3)).map_or("", |m| m.as_str())));
            if name == "xmlns" || name.starts_with("xmlns:") {
                continue;
            }
            let holds = &tag[4] != "/";
            if name == "Name" && holds && tags.get(i + 1).is_some_and(|n| &n[1] == "/" && &n[2] == element) {
                named = Some(value);
            } else {
                add(out, &format!("{element} {name}"), &value);
            }
        }
        let Some(next) = tags.get(i + 1).filter(|n| &tag[4] != "/" && &n[1] == "/" && &n[2] == element)
        else {
            continue;
        };
        let inside = &text[all.end..next.get(0).unwrap().start()];
        add(out, named.as_deref().unwrap_or(element), &plain(inside));
    }
}

/// Objects anywhere in the line, nested keys as `a.b`.
fn json(rest: &mut String, out: &mut Vec<(String, String)>) {
    let mut from = 0;
    while let Some(at) = rest[from..].find(['{', '[']).map(|i| i + from) {
        let mut read = serde_json::Deserializer::from_str(&rest[at..]).into_iter::<Value>();
        let value = read.next().and_then(Result::ok);
        let end = at + read.byte_offset();
        match value {
            Some(v @ (Value::Object(_) | Value::Array(_))) if has_keys(&v) => {
                walk(&v, "", out);
                blank(rest, at..end);
                from = end;
            }
            _ => from = at + 1,
        }
    }
}

fn has_keys(v: &Value) -> bool {
    match v {
        Value::Object(o) => !o.is_empty(),
        Value::Array(a) => a.iter().any(has_keys),
        _ => false,
    }
}

fn walk(v: &Value, under: &str, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                let name = if under.is_empty() { k.clone() } else { format!("{under}.{k}") };
                walk(v, &name, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|v| walk(v, under, out)),
        Value::String(s) => add(out, under, s),
        Value::Null => {}
        other => add(out, under, &other.to_string()),
    }
}

/// `name=value`, `[Name: value]`, and `Name:value|Name:value`.
fn pairs(rest: &str, out: &mut Vec<(String, String)>) {
    static EQUALS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\b([A-Za-z_][\w.-]*)=(?:"([^"]*)"|'([^']*)'|([^\s,;&|\[\]<>"']+))"#).unwrap()
    });
    static BOXED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[([A-Za-z][\w .-]{0,40}?):\s+([^\[\]]*)\]").unwrap());
    static PIPED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*([A-Za-z][\w .-]{0,40}?):(?://)?(.*)$").unwrap());
    for c in BOXED.captures_iter(rest) {
        add(out, &c[1], &c[2]);
    }
    if rest.contains('|') {
        let first = rest.lines().next().unwrap_or_default();
        for part in first.split('|') {
            if let Some(c) = PIPED.captures(part).filter(|c| !c[0].contains("://")) {
                add(out, &c[1], &c[2]);
            }
        }
    }
    for c in EQUALS.captures_iter(rest) {
        let value = c.get(2).or(c.get(3)).or(c.get(4)).map_or("", |m| m.as_str());
        add(out, &c[1], value);
    }
}

/// How to find, in other lines, what was selected in this one, and a name for it.
pub fn between(text: &str, part: Range<usize>) -> Option<(Rule, String)> {
    let text = head(text);
    let (start, end) = (part.start, part.end.min(text.len()));
    if start >= end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return None;
    }
    // Of several lines, the one the selection starts in.
    let first = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line = text[first..].lines().next().unwrap_or_default();
    let (start, end) = (start - first, (end - first).min(line.len()));
    if start >= end {
        return None;
    }
    let lead = &line[..start];
    let words = |c: char| c.is_alphabetic() || c == ' ' || c == '_';
    let sign = |c: char| !c.is_alphanumeric() && c != ' ';
    // Back over the signs just before, the words naming it, and what opens those.
    let named = lead.trim_end_matches(|c: char| !c.is_alphanumeric());
    let before_words = named.trim_end_matches(words);
    let open = before_words.trim_end_matches(sign);
    // Digits are never the same twice.
    // Without a sign to open them, only the last word says anything.
    let mut from = if open.len() < before_words.len() {
        open.len()
    } else {
        named[before_words.len()..].rfind(' ').map_or(before_words.len(), |i| before_words.len() + i)
    };
    if from == lead.len() {
        from = lead.char_indices().next_back().map_or(0, |(i, _)| i);
    }
    from = from.max(lead.floor_char_boundary(lead.len().saturating_sub(40)));
    let mut before = lead[from..].to_owned();
    if from == 0 && first > 0 {
        before.insert(0, '\n');
    }
    let name = named[before_words.len()..].trim().to_owned();
    let tail = &line[end..];
    let mut to = tail.find(char::is_alphanumeric).unwrap_or(tail.len());
    if tail[..to].trim().is_empty() {
        to += tail[to..].find(|c: char| !c.is_alphabetic()).unwrap_or(tail.len() - to);
    }
    let after = tail[..to].trim_end().to_owned();
    Some((Rule::Between { before, after }, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of<'a>(all: &'a [(String, String)], name: &str) -> Option<&'a str> {
        all.iter().find(|f| f.0 == name).map(|f| f.1.as_str())
    }

    #[test]
    fn an_event_in_xml() {
        let text = "<Event xmlns='http://example.com/event'><System><Provider Name='Shop.Api'/>\
                    <EventID Qualifiers='0'>7</EventID></System><EventData>\
                    <Data>Timeout &amp; more\nat line=3</Data><Data Name='user'>ann</Data></EventData></Event>";
        let all = fields(text);
        assert_eq!(of(&all, "Provider Name"), Some("Shop.Api"));
        assert_eq!(of(&all, "EventID"), Some("7"));
        assert_eq!(of(&all, "Data"), Some("Timeout & more\nat line=3"));
        assert_eq!(of(&all, "user"), Some("ann"));
        assert_eq!(of(&all, "xmlns"), None);
        assert_eq!(of(&all, "Qualifiers"), None, "read once, as part of its element");
    }

    #[test]
    fn json_after_other_text_and_pairs() {
        let all = fields(r#"10:00 [App Name: shop] <<< {"a":{"b":1},"items":[{"id":"x"},{"id":"y"}]} ms=12"#);
        assert_eq!(of(&all, "a.b"), Some("1"));
        assert_eq!(of(&all, "items.id"), Some("x, y"));
        assert_eq!(of(&all, "App Name"), Some("shop"));
        assert_eq!(of(&all, "ms"), Some("12"));
        let piped = fields("2026-01-01 10:00:00:013|App Name:shop|Level:Info|at https://example.com");
        assert_eq!((of(&piped, "App Name"), of(&piped, "Level")), (Some("shop"), Some("Info")));
    }

    #[test]
    fn signs_that_are_neither() {
        assert!(fields("a <b> c { d [e] é<").is_empty());
    }

    #[test]
    fn what_is_selected_is_found_again() {
        let first = "10:00:01 [App: shop] [Key: 123456] done";
        let at = first.find("123456").unwrap();
        let (rule, name) = between(first, at..at + 6).unwrap();
        assert_eq!(name, "Key");
        let column = LogColumn { name, rules: vec![rule], width: None };
        assert_eq!(column.value("11:59:59 [App: till] [Key: 99] failed", &[]).as_deref(), Some("99"));
        assert_eq!(column.value("nothing here", &[]), None);
    }

    #[test]
    fn selections_at_the_ends_and_beside_digits() {
        let text = "héllo took 5ms";
        let (rule, _) = between(text, 0..6).unwrap();
        assert_eq!(taken_by(&rule, "world took 9ms").as_deref(), Some("world"));
        let end = text.find('5').unwrap();
        let (rule, _) = between(text, end..text.len()).unwrap();
        assert_eq!(taken_by(&rule, "x took 42ms").as_deref(), Some("42ms"));
        assert!(between(text, 2..3).is_none(), "inside a letter");
        let two = "one\nstatus: ok, rest";
        let at = two.find("ok").unwrap();
        let (rule, _) = between(two, at..at + 2).unwrap();
        assert_eq!(taken_by(&rule, "x\nstatus: bad, y").as_deref(), Some("bad"));
    }

    fn taken_by(rule: &Rule, text: &str) -> Option<String> {
        LogColumn { rules: vec![rule.clone()], ..Default::default() }.value(text, &[])
    }
}
