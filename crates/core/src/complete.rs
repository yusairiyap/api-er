//! What to offer while someone types: `{{variables}}` anywhere, and `pm.*` in scripts.
//! Offsets are bytes into the text that was passed in.

use crate::Var;
use crate::vars::{DYNAMIC, dynamic, spans};
use std::collections::BTreeSet;
use std::ops::Range;

/// A variable that exists right now.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub key: String,
    /// `None` for a secret.
    pub value: Option<String>,
    /// "environment", "collection" or "global".
    pub origin: &'static str,
    /// Another layer has the same name and wins.
    pub shadowed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub label: String,
    /// Shown dimmed beside the label: where a variable comes from, what a function takes.
    pub detail: String,
    /// The current value of a variable, if it may be shown.
    pub note: String,
    /// What replaces `Offer::range`.
    pub insert: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    pub range: Range<usize>,
    /// What was typed so far.
    pub query: String,
    pub hints: Vec<Hint>,
}

/// List every usable variable. `layers` go from the one that wins to the one that loses.
pub fn known(layers: &[(&'static str, &[Var])]) -> Vec<Known> {
    let mut out: Vec<Known> = vec![];
    for (origin, vars) in layers {
        for v in vars.iter().filter(|v| v.enabled && !v.key.is_empty()) {
            // Within a layer the last row wins, as it does when sending.
            if let Some(same) = out.iter_mut().find(|k| k.key == v.key && k.origin == *origin) {
                same.value = (!v.secret).then(|| v.value.clone());
                continue;
            }
            let shadowed = out.iter().any(|k| k.key == v.key);
            let value = (!v.secret).then(|| v.value.clone());
            out.push(Known { key: v.key.clone(), value, origin, shadowed });
        }
    }
    out
}

/// Keep what matches, names that start with the query first.
fn pick(query: &str, all: impl IntoIterator<Item = Hint>, anywhere: bool) -> Vec<Hint> {
    let q = query.to_lowercase();
    let (mut first, mut rest) = (vec![], vec![]);
    for h in all {
        let l = h.label.to_lowercase();
        if l.starts_with(&q) {
            first.push(h);
        } else if anywhere && l.contains(&q) {
            rest.push(h);
        }
    }
    first.extend(rest);
    first
}

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '$')
}

fn variable(k: &Known, insert: String) -> Hint {
    let note = k.value.clone().unwrap_or_else(|| "Secret".into());
    Hint { label: k.key.clone(), detail: k.origin.into(), note, insert }
}

/// The caret is inside `{{…`: offer variable names.
pub fn variables(text: &str, cursor: usize, known: &[Known]) -> Option<Offer> {
    let (before, after) = text.split_at_checked(cursor)?;
    let inner = &before[before.rfind("{{")? + 2..];
    if inner.len() > 100 || inner.contains(['{', '}', '\n', '"', '\'', '<', '>']) {
        return None;
    }
    let query = inner.trim_start();
    // Take over the rest of a name and its closing braces, so none are doubled.
    let tail = after.trim_start_matches(in_name).trim_start_matches(' ');
    let end = match tail.strip_prefix("}}") {
        Some(rest) => text.len() - rest.len(),
        None => cursor,
    };
    let mut names: Vec<&Known> = known.iter().filter(|k| !k.shadowed).collect();
    names.sort_by_key(|k| k.key.to_lowercase());
    let made = DYNAMIC.iter().map(|n| Hint {
        label: (*n).into(),
        detail: "made up on send".into(),
        note: dynamic(n).unwrap_or_default(),
        insert: format!("{n}}}}}"),
    });
    let all = names.into_iter().map(|k| variable(k, format!("{}}}}}", k.key))).chain(made);
    let hints = pick(query, all, true);
    (!hints.is_empty()).then(|| Offer { range: cursor - query.len()..end, query: query.into(), hints })
}

// ---- scripts ------------------------------------------------------------------

enum At {
    Code,
    Comment,
    /// Inside quotes; where the content starts.
    Text(usize),
}

/// What the end of `s` is part of.
fn place(s: &str) -> At {
    let b = s.as_bytes();
    // Open quotes, and `{` for code inside a template's `${}`.
    let mut open: Vec<(u8, usize)> = vec![];
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match open.last().map(|o| o.0) {
            Some(q @ (b'"' | b'\'' | b'`')) => match c {
                b'\\' => i += 1,
                b'$' if q == b'`' && b.get(i + 1) == Some(&b'{') => {
                    open.push((b'{', i));
                    i += 1;
                }
                // Only templates span lines, so a stray quote harms one line at most.
                b'\n' if q != b'`' => drop(open.pop()),
                _ if c == q => drop(open.pop()),
                _ => {}
            },
            _ => match c {
                b'/' if b.get(i + 1) == Some(&b'/') => match s[i..].find('\n') {
                    Some(n) => i += n,
                    None => return At::Comment,
                },
                b'/' if b.get(i + 1) == Some(&b'*') => match s[i + 2..].find("*/") {
                    Some(n) => i += n + 3,
                    None => return At::Comment,
                },
                b'"' | b'\'' | b'`' => open.push((c, i + 1)),
                b'{' if !open.is_empty() => open.push((b'{', i)),
                b'}' => drop(open.pop()),
                _ => {}
            },
        }
        i += 1;
    }
    match open.last() {
        Some((b'"' | b'\'' | b'`', at)) => At::Text(*at),
        _ => At::Code,
    }
}

fn in_ident(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

/// Split a trailing identifier off.
fn ident(s: &str) -> (&str, &str) {
    s.split_at(s.trim_end_matches(in_ident).len())
}

/// The expression `s` ends with, calls written as `()`: `pm.expect(a.b).to` is `pm.expect().to`.
fn path(s: &str) -> Option<String> {
    let mut s = s.trim_end();
    let mut parts: Vec<String> = vec![];
    loop {
        let mut calls = String::new();
        while let Some(close) = s.chars().next_back().filter(|c| matches!(c, ')' | ']')) {
            let open = if close == ')' { '(' } else { '[' };
            let mut depth = 0;
            let at = s.char_indices().rev().find(|(_, c)| {
                depth += (*c == close) as i32 - (*c == open) as i32;
                depth == 0
            })?;
            s = s[..at.0].trim_end();
            calls.insert_str(0, if close == ')' { "()" } else { "[]" });
        }
        let (rest, name) = ident(s);
        if name.is_empty() {
            return None;
        }
        parts.insert(0, format!("{name}{calls}"));
        let rest = rest.trim_end();
        match rest.strip_suffix('.') {
            Some(r) => s = r.trim_end_matches('?').trim_end(),
            None => return Some(parts.join(".")),
        }
    }
}

/// Name and what it takes or gives.
type Members = &'static [(&'static str, &'static str)];

const STORE: Members = &[
    ("get", "(name)"),
    ("set", "(name, value)"),
    ("has", "(name)"),
    ("unset", "(name)"),
    ("clear", "()"),
    ("replaceIn", "(text)"),
    ("toObject", "()"),
];
const HEADERS: Members = &[
    ("get", "(name)"),
    ("has", "(name)"),
    ("add", "({ key, value })"),
    ("upsert", "({ key, value })"),
    ("remove", "(name)"),
    ("each", "(fn)"),
    ("all", "()"),
    ("toObject", "()"),
];
const ENCODER: Members = &[("parse", "(text)"), ("stringify", "(words)")];
const WORDS: Members = &[("toString", "(encoder)"), ("concat", "(words)"), ("sigBytes", "number")];
const EXPECT: Members = &[
    ("to", ""),
    ("be", ""),
    ("have", ""),
    ("not", ""),
    ("eql", "(value)"),
    ("equal", "(value)"),
    ("include", "(value)"),
    ("status", "(code)"),
    ("header", "(name, value)"),
    ("jsonBody", "(path, value)"),
    ("body", "(text)"),
    ("property", "(name, value)"),
    ("a", "(type)"),
    ("an", "(type)"),
    ("above", "(n)"),
    ("below", "(n)"),
    ("least", "(n)"),
    ("most", "(n)"),
    ("within", "(from, to)"),
    ("closeTo", "(n, distance)"),
    ("oneOf", "(list)"),
    ("match", "(regex)"),
    ("lengthOf", "(n)"),
    ("keys", "(...names)"),
    ("string", "(text)"),
    ("satisfy", "(fn)"),
    ("instanceOf", "(type)"),
    ("throw", "()"),
    ("ok", ""),
    ("true", ""),
    ("false", ""),
    ("null", ""),
    ("undefined", ""),
    ("exist", ""),
    ("empty", ""),
    ("deep", ""),
    ("and", ""),
    ("any", ""),
    ("all", ""),
    ("json", ""),
    ("success", ""),
    ("error", ""),
    ("clientError", ""),
    ("serverError", ""),
    ("notFound", ""),
    ("unauthorized", ""),
];
const MOMENT: Members = &[
    ("format", "(pattern)"),
    ("add", "(n, unit)"),
    ("subtract", "(n, unit)"),
    ("utc", "()"),
    ("local", "()"),
    ("utcOffset", "(offset)"),
    ("startOf", "(unit)"),
    ("endOf", "(unit)"),
    ("unix", "()"),
    ("valueOf", "()"),
    ("toISOString", "()"),
    ("toDate", "()"),
    ("diff", "(other, unit)"),
    ("isBefore", "(other)"),
    ("isAfter", "(other)"),
    ("isSame", "(other, unit)"),
    ("isValid", "()"),
    ("fromNow", "()"),
    ("clone", "()"),
    ("year", "()"),
    ("month", "()"),
    ("date", "()"),
    ("day", "()"),
    ("hour", "()"),
    ("minute", "()"),
    ("second", "()"),
];

/// Everything the script sandbox knows by name. A test holds this against the real one.
const TABLES: &[(&str, Members)] = &[
    (
        "pm",
        &[
            ("environment", "variables"),
            ("globals", "variables"),
            ("collectionVariables", "variables"),
            ("variables", "all layers"),
            ("iterationData", "runner data"),
            ("request", ""),
            ("response", ""),
            ("test", "(name, fn)"),
            ("expect", "(value)"),
            ("sendRequest", "(request, fn)"),
            ("info", ""),
        ],
    ),
    ("pm.environment", STORE),
    ("pm.globals", STORE),
    ("pm.collectionVariables", STORE),
    ("pm.variables", STORE),
    ("pm.iterationData", STORE),
    (
        "pm.info",
        &[
            ("requestName", "text"),
            ("requestId", "text"),
            ("iteration", "number"),
            ("iterationCount", "number"),
            ("eventName", "text"),
        ],
    ),
    (
        "pm.request",
        &[
            ("method", "text"),
            ("url", ""),
            ("headers", ""),
            ("body", ""),
            ("addHeader", "({ key, value })"),
            ("removeHeader", "(name)"),
        ],
    ),
    ("pm.request.headers", HEADERS),
    (
        "pm.request.url",
        &[
            ("toString", "()"),
            ("getHost", "()"),
            ("getPath", "()"),
            ("getQueryString", "()"),
            ("getPathWithQuery", "()"),
            ("update", "(url)"),
        ],
    ),
    ("pm.request.body", &[("raw", "text"), ("mode", "text"), ("update", "(body)"), ("toString", "()")]),
    (
        "pm.response",
        &[
            ("json", "()"),
            ("text", "()"),
            ("code", "number"),
            ("status", "text"),
            ("headers", ""),
            ("responseTime", "ms"),
            ("responseSize", "bytes"),
            ("reason", "()"),
            ("to", "check it"),
        ],
    ),
    ("pm.response.headers", HEADERS),
    ("pm.response.to", EXPECT),
    ("pm.expect()", EXPECT),
    (
        "request",
        &[
            ("name", "text"),
            ("id", "text"),
            ("method", "text"),
            ("url", "text"),
            ("data", "body"),
            ("headers", ""),
        ],
    ),
    ("responseCode", &[("code", "number"), ("name", "text")]),
    (
        "postman",
        &[
            ("setEnvironmentVariable", "(name, value)"),
            ("getEnvironmentVariable", "(name)"),
            ("clearEnvironmentVariable", "(name)"),
            ("setGlobalVariable", "(name, value)"),
            ("getGlobalVariable", "(name)"),
            ("clearGlobalVariable", "(name)"),
            ("getResponseHeader", "(name)"),
        ],
    ),
    (
        "CryptoJS",
        &[
            ("MD5", "(text)"),
            ("SHA1", "(text)"),
            ("SHA256", "(text)"),
            ("SHA384", "(text)"),
            ("SHA512", "(text)"),
            ("HmacMD5", "(text, key)"),
            ("HmacSHA1", "(text, key)"),
            ("HmacSHA256", "(text, key)"),
            ("HmacSHA384", "(text, key)"),
            ("HmacSHA512", "(text, key)"),
            ("enc", "encoders"),
        ],
    ),
    ("CryptoJS.enc", &[("Hex", ""), ("Base64", ""), ("Utf8", ""), ("Latin1", "")]),
    ("CryptoJS.enc.Hex", ENCODER),
    ("CryptoJS.enc.Base64", ENCODER),
    ("CryptoJS.enc.Utf8", ENCODER),
    ("CryptoJS.enc.Latin1", ENCODER),
    ("CryptoJS.MD5()", WORDS),
    ("moment", &[("utc", "()"), ("unix", "(seconds)"), ("duration", "(n, unit)"), ("isMoment", "(value)")]),
    ("moment()", MOMENT),
    (
        "_",
        &[
            ("get", "(object, path, default)"),
            ("set", "(object, path, value)"),
            ("has", "(object, path)"),
            ("find", "(list, match)"),
            ("filter", "(list, match)"),
            ("map", "(list, fn)"),
            ("sortBy", "(list, by)"),
            ("groupBy", "(list, by)"),
            ("keyBy", "(list, by)"),
            ("uniq", "(list)"),
            ("isEmpty", "(value)"),
            ("isEqual", "(a, b)"),
            ("cloneDeep", "(value)"),
            ("merge", "(object, ...others)"),
            ("pick", "(object, names)"),
            ("omit", "(object, names)"),
            ("random", "(from, to)"),
            ("sample", "(list)"),
            ("times", "(n, fn)"),
            ("padStart", "(text, length, with)"),
        ],
    ),
    (
        "console",
        &[("log", "(...values)"), ("info", "(...values)"), ("warn", "(...values)"), ("error", "(...values)")],
    ),
    ("JSON", &[("parse", "(text)"), ("stringify", "(value)")]),
    (
        "Math",
        &[
            ("floor", "(n)"),
            ("ceil", "(n)"),
            ("round", "(n)"),
            ("random", "()"),
            ("min", "(...n)"),
            ("max", "(...n)"),
            ("abs", "(n)"),
        ],
    ),
    (
        "Object",
        &[
            ("keys", "(object)"),
            ("values", "(object)"),
            ("entries", "(object)"),
            ("assign", "(object, ...others)"),
        ],
    ),
    ("Date", &[("now", "()"), ("parse", "(text)")]),
    (
        "Date()",
        &[
            ("getTime", "()"),
            ("toISOString", "()"),
            ("getFullYear", "()"),
            ("getMonth", "()"),
            ("getDate", "()"),
        ],
    ),
];

/// For values of a type we cannot know: what texts and lists have.
const ANYTHING: Members = &[
    ("length", "number"),
    ("toString", "()"),
    ("includes", "(value)"),
    ("indexOf", "(value)"),
    ("slice", "(from, to)"),
    ("split", "(separator)"),
    ("replace", "(what, with)"),
    ("trim", "()"),
    ("toLowerCase", "()"),
    ("toUpperCase", "()"),
    ("startsWith", "(text)"),
    ("endsWith", "(text)"),
    ("substring", "(from, to)"),
    ("padStart", "(length, with)"),
    ("map", "(fn)"),
    ("filter", "(fn)"),
    ("find", "(fn)"),
    ("forEach", "(fn)"),
    ("some", "(fn)"),
    ("every", "(fn)"),
    ("reduce", "(fn, start)"),
    ("join", "(separator)"),
    ("push", "(value)"),
    ("sort", "(fn)"),
];

const ROOTS: Members = &[
    ("pm", ""),
    ("console", ""),
    ("request", "older name"),
    ("postman", "older name"),
    ("responseBody", "text"),
    ("responseCode", ""),
    ("responseTime", "ms"),
    ("CryptoJS", ""),
    ("require", "(module)"),
    ("btoa", "(text)"),
    ("atob", "(text)"),
    ("setTimeout", "(fn, ms)"),
    ("JSON", ""),
    ("Math", ""),
    ("Object", ""),
    ("Date", ""),
    ("String", "(value)"),
    ("Number", "(value)"),
    ("parseInt", "(text)"),
    ("parseFloat", "(text)"),
    ("encodeURIComponent", "(text)"),
    ("decodeURIComponent", "(text)"),
];
const KEYWORDS: &[&str] = &[
    "const",
    "let",
    "var",
    "function",
    "return",
    "if",
    "else",
    "for",
    "while",
    "switch",
    "case",
    "break",
    "continue",
    "default",
    "try",
    "catch",
    "finally",
    "throw",
    "new",
    "typeof",
    "true",
    "false",
    "null",
    "undefined",
    "async",
    "await",
];
const MODULES: &[&str] = &["moment", "lodash", "crypto-js", "chai", "uuid", "atob", "btoa"];

fn members(path: &str) -> Option<Members> {
    if let Some(t) = TABLES.iter().find(|t| t.0 == path) {
        return Some(t.1);
    }
    let call = path.ends_with("()");
    match () {
        _ if path.starts_with("pm.expect()") || path.starts_with("pm.response.to.") => Some(EXPECT),
        _ if path.starts_with("moment") && call => Some(MOMENT),
        _ if path.starts_with("CryptoJS.") && call && !path.contains("tringify") => Some(WORDS),
        _ => None,
    }
}

fn plain(name: &str, detail: &str) -> Hint {
    Hint { label: name.into(), detail: detail.into(), note: String::new(), insert: name.into() }
}

/// The layer whose variables `callee` takes by name. Empty for all of them.
fn layer_of(callee: &str) -> Option<&'static str> {
    let (owner, method) = callee.rsplit_once('.')?;
    Some(match (owner, method) {
        ("postman", m) if m.ends_with("EnvironmentVariable") => "environment",
        ("postman", m) if m.ends_with("GlobalVariable") => "global",
        (_, "get" | "set" | "has" | "unset") => match owner {
            "pm.environment" => "environment",
            "pm.globals" => "global",
            "pm.collectionVariables" => "collection",
            "pm.variables" => "",
            _ => return None,
        },
        _ => return None,
    })
}

/// The caret is in the quotes of `pm.environment.get("…")` or `require("…")`.
fn argument(callee: &str, known: &[Known]) -> Option<Vec<Hint>> {
    if callee == "require" {
        return Some(MODULES.iter().map(|m| plain(m, "module")).collect());
    }
    let layer = layer_of(callee)?;
    let fits = |k: &&Known| if layer.is_empty() { !k.shadowed } else { k.origin == layer };
    let mut list: Vec<Hint> = known.iter().filter(fits).map(|k| variable(k, k.key.clone())).collect();
    list.sort_by_key(|h| h.label.to_lowercase());
    Some(list)
}

/// A variable that is named in a text.
#[derive(Clone, Debug, PartialEq)]
pub struct Mention {
    /// Where, braces included.
    pub range: Range<usize>,
    pub name: String,
    pub is: Meaning,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Meaning {
    Known(Known),
    /// Made anew for every request. With an example.
    Dynamic(String),
    Unknown,
}

/// The variable named at `at`: `{{name}}`, or `pm.environment.get("name")` in a script.
pub fn mention(text: &str, at: usize, in_script: bool, known: &[Known]) -> Option<Mention> {
    let (range, name, layer) = match spans(text).into_iter().find(|r| r.contains(&at)) {
        Some(r) => (r.clone(), text[r.start + 2..r.end - 2].trim(), ""),
        None if in_script => {
            let At::Text(start) = place(text.get(..at)?) else { return None };
            let quote = text[..start].chars().next_back()?;
            let end = at + text[at..].find([quote, '\n'])?;
            let call = text[..start - 1].trim_end().strip_suffix('(')?;
            (start..end, &text[start..end], layer_of(&path(call)?)?)
        }
        None => return None,
    };
    if name.is_empty() {
        return None;
    }
    let fits = |k: &&Known| k.key == name && if layer.is_empty() { !k.shadowed } else { k.origin == layer };
    let is = match known.iter().find(fits) {
        Some(k) => Meaning::Known(k.clone()),
        None => dynamic(name).map_or(Meaning::Unknown, Meaning::Dynamic),
    };
    Some(Mention { range, name: name.into(), is })
}

/// What fits at the caret in a script.
pub fn script(text: &str, cursor: usize, known: &[Known]) -> Option<Offer> {
    let (before, after) = text.split_at_checked(cursor)?;
    let offer = match place(before) {
        At::Comment => return None,
        At::Text(start) => {
            if let Some(v) = variables(text, cursor, known) {
                return Some(v);
            }
            let query = &before[start..];
            let call = before[..start - 1].trim_end().strip_suffix('(')?;
            let hints = pick(query, argument(&path(call)?, known)?, true);
            let rest = after.len() - after.trim_start_matches(in_name).len();
            Offer { range: start..cursor + rest, query: query.into(), hints }
        }
        At::Code => {
            let (rest, query) = ident(before);
            if query.starts_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            let lead = rest.trim_end();
            let hints = if let Some(owner) = lead.strip_suffix('.').filter(|o| !o.ends_with('.')) {
                // The dot of a number.
                if ident(owner).1.starts_with(|c: char| c.is_ascii_digit()) {
                    return None;
                }
                match path(owner.trim_end_matches('?')).as_deref().and_then(members) {
                    Some(m) => pick(query, m.iter().map(|(n, d)| plain(n, d)), true),
                    // A guess, so only once it is asked for with a letter.
                    None if query.is_empty() => return None,
                    None => pick(query, ANYTHING.iter().map(|(n, d)| plain(n, d)), false),
                }
            } else {
                // A new name is being made up after these.
                let word = ident(lead).1;
                if query.is_empty() || matches!(word, "const" | "let" | "var" | "function") {
                    return None;
                }
                let own: BTreeSet<&str> = rest
                    .split(|c| !in_ident(c))
                    .chain(after.trim_start_matches(in_ident).split(|c| !in_ident(c)))
                    .filter(|w| w.len() > 2 && !w.starts_with(|c: char| c.is_ascii_digit()))
                    .filter(|w| !KEYWORDS.contains(w) && !ROOTS.iter().any(|r| r.0 == *w))
                    .collect();
                let all = ROOTS
                    .iter()
                    .map(|(n, d)| plain(n, d))
                    .chain(own.into_iter().map(|w| plain(w, "in this script")))
                    .chain(KEYWORDS.iter().map(|w| plain(w, "")));
                pick(query, all, false)
            };
            Offer { range: cursor - query.len()..cursor, query: query.into(), hints }
        }
    };
    // Nothing left to complete; Enter should be a new line again.
    let done = offer.hints.first().is_none_or(|h| h.label == offer.query);
    (!done).then_some(offer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpDefaults, Prepared, PreparedBody};
    use crate::script::{Info, run};
    use crate::vars::Scope;
    use crate::{Response, Timing};

    fn vars() -> Vec<Known> {
        let secret = Var { secret: true, ..Var::new("token", "hush") };
        let off = Var { enabled: false, ..Var::new("old", "x") };
        known(&[
            ("environment", &[Var::new("url", "http://a.test"), secret, off]),
            ("global", &[Var::new("url", "http://b.test"), Var::new("userId", "7")]),
        ])
    }

    /// `|` marks the caret. Gives the labels and the text after taking the first one.
    fn take(f: fn(&str, usize, &[Known]) -> Option<Offer>, marked: &str) -> (Vec<String>, String) {
        let cursor = marked.find('|').unwrap();
        let text = marked.replacen('|', "", 1);
        let Some(o) = f(&text, cursor, &vars()) else { return (vec![], text) };
        let mut done = text.clone();
        done.replace_range(o.range, &o.hints[0].insert);
        (o.hints.into_iter().map(|h| h.label).collect(), done)
    }

    #[test]
    fn names_after_braces() {
        let (l, done) = take(variables, "{{u|");
        assert_eq!((&l[..2], done.as_str()), (&["url".to_string(), "userId".into()][..], "{{url}}"));
        assert_eq!(take(variables, "{{ur|}}/x").1, "{{url}}/x");
        assert_eq!(take(variables, "{{u|rl}}/x").1, "{{url}}/x");
        assert_eq!(take(variables, "{{a}}/{{ID|/x").1, "{{a}}/{{userId}}/x");
        assert!(take(variables, "{{|").0.contains(&"$guid".into()));
        for none in ["u|", "{{url}}|", "{{nothing like it|", "{\"a\":{{\"b|"] {
            assert_eq!(take(variables, none).0, Vec::<String>::new(), "{none}");
        }
    }

    #[test]
    fn says_what_a_name_means() {
        // `|` is where the pointer is.
        let at = |marked: &str, script: bool| {
            let m = mention(&marked.replacen('|', "", 1), marked.find('|').unwrap(), script, &vars())?;
            let is = match m.is {
                Meaning::Known(k) => format!("{} {}", k.origin, k.value.unwrap_or("secret".into())),
                Meaning::Dynamic(_) => "dynamic".into(),
                Meaning::Unknown => "unknown".into(),
            };
            Some(format!("{} {is}", m.name))
        };
        let is = |s: &str| Some(s.to_owned());
        assert_eq!(at("{{u|rl}}/x", false), is("url environment http://a.test"));
        assert_eq!(at("é|{{ userId }}", false), is("userId global 7"));
        assert_eq!(at("{{tok|en}}", false), is("token environment secret"));
        assert_eq!(at("{{$gu|id}}", false), is("$guid dynamic"));
        assert_eq!(at("{{o|ld}}", false), is("old unknown"));
        assert_eq!(at("{{url}}|/x", false), None);
        assert_eq!(at("pm.globals.get(\"u|rl\")", true), is("url global http://b.test"));
        assert_eq!(at("pm.variables.get('|url')", true), is("url environment http://a.test"));
        assert_eq!(at("log(\"u|rl\")", true), None);
        assert_eq!(at("pm.globals.get(\"u|rl\")", false), None);
    }

    #[test]
    fn secrets_and_layers() {
        let k = vars();
        assert!(!k.iter().any(|k| k.key == "old"));
        let o = variables("{{", 2, &k).unwrap();
        let note = |n: &str| o.hints.iter().find(|h| h.label == n).unwrap().note.clone();
        assert_eq!((note("token"), note("url")), ("Secret".into(), "http://a.test".into()));
        assert_eq!(o.hints.iter().filter(|h| h.label == "url").count(), 1);
    }

    #[test]
    fn scripts_know_pm() {
        assert_eq!(take(script, "pm.env|").1, "pm.environment");
        assert_eq!(take(script, "pm.environment.|").0[0], "get");
        assert_eq!(
            take(script, "pm.expect(pm.response.json().a).to.be.bel|").1.rsplit('.').next(),
            Some("below")
        );
        assert_eq!(take(script, "pm.response\n  .js|").1, "pm.response\n  .json");
        assert_eq!(take(script, "pm.globals.get('us|')").1, "pm.globals.get('userId')");
        assert_eq!(take(script, "pm.environment.get(\"us|\")").0, Vec::<String>::new());
        assert_eq!(take(script, "require('mo|')").1, "require('moment')");
        assert_eq!(take(script, "moment().add(1, 'day').for|").1, "moment().add(1, 'day').format");
        assert_eq!(take(script, "let total = 1; to|").1, "let total = 1; total");
        assert_eq!(take(script, "x(`${pm.gl|`)").1, "x(`${pm.globals`)");
        assert_eq!(take(script, "f(\"{{ur|\")").1, "f(\"{{url}}\")");
        for none in ["// pm.|", "/* pm.|", "'pm.|'", "const p|", "pm.test|", "|", "foo.|", "1.t|", "[...p|"] {
            let (l, _) = take(script, none);
            // `...` starts a new name, so `pm` is right there.
            assert_eq!(l.is_empty(), none != "[...p|", "{none}: {l:?}");
        }
        // Text outside ASCII must not break the offsets.
        assert_eq!(take(script, "// é\nconst s = 'é'; pm.gl|").1, "// é\nconst s = 'é'; pm.globals");
    }

    /// Never offer what the sandbox does not have.
    #[test]
    fn every_offer_exists() {
        let mut code = String::from("const moment = require('moment');\nconst bad = [];\n");
        for (path, list) in TABLES {
            let value = match *path {
                "pm.expect()" => "pm.expect(1)",
                "CryptoJS.MD5()" => "CryptoJS.MD5('a')",
                "Date()" => "new Date()",
                p => p,
            };
            for (name, _) in *list {
                code += &format!("if (!('{name}' in Object({value}))) bad.push('{path}.{name}');\n");
            }
        }
        for (name, _) in ROOTS {
            code += &format!("if (typeof {name} === 'undefined') bad.push('{name}');\n");
        }
        for m in MODULES {
            code += &format!("require('{m}');\n");
        }
        code += "pm.globals.set('bad', bad.join(' '));";
        let mut scope = Scope::default();
        let mut p = Prepared {
            method: "GET".into(),
            url: "http://x/".into(),
            headers: vec![],
            body: PreparedBody::Text("{}".into()),
        };
        let r = Response { status: 200, body: b"{}".to_vec(), ..Default::default() };
        let answer = Some((&r, &Timing::default()));
        let o =
            run(&code, &mut scope, Some(&mut p), answer, &Info::default(), &HttpDefaults::default(), None);
        assert_eq!(o.error, None);
        assert_eq!(scope.globals["bad"], "");
    }
}
