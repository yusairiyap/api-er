//! `{{variable}}` lookup and query-string helpers.

use crate::{Param, Var, new_id};
use std::collections::BTreeMap;
use std::ops::Range;

pub type VarMap = BTreeMap<String, String>;

pub fn to_map(vars: &[Var]) -> VarMap {
    vars.iter().filter(|v| v.enabled && !v.key.is_empty()).map(|v| (v.key.clone(), v.value.clone())).collect()
}

/// Write script changes back into an editable list, keeping order and flags.
pub fn merge_back(vars: &mut Vec<Var>, before: &VarMap, after: &VarMap) -> bool {
    if before == after {
        return false;
    }
    vars.retain(|v| !v.enabled || after.contains_key(&v.key) || !before.contains_key(&v.key));
    for (k, v) in after {
        if before.get(k) == Some(v) {
            continue;
        }
        match vars.iter_mut().find(|x| x.enabled && x.key == *k) {
            Some(x) => x.value = v.clone(),
            None => vars.push(Var::new(k.clone(), v.clone())),
        }
    }
    true
}

/// Variable layers. Later fields win: globals < collection < env < data < local.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scope {
    pub globals: VarMap,
    pub collection: VarMap,
    pub env: VarMap,
    /// What the selected environment is called, for `pm.environment.name`. Empty when none is.
    pub env_name: String,
    /// Row from the runner's data file.
    pub data: VarMap,
    /// `pm.variables.set`, lives for one request.
    pub local: VarMap,
}

impl Scope {
    pub fn get(&self, key: &str) -> Option<&String> {
        [&self.local, &self.data, &self.env, &self.collection, &self.globals]
            .into_iter()
            .find_map(|m| m.get(key))
    }

    /// Name of the layer a variable comes from, for tooltips.
    pub fn origin(&self, key: &str) -> Option<&'static str> {
        [
            ("local", &self.local),
            ("data", &self.data),
            ("environment", &self.env),
            ("collection", &self.collection),
            ("global", &self.globals),
        ]
        .into_iter()
        .find(|(_, m)| m.contains_key(key))
        .map(|(n, _)| n)
    }

    /// Replace every `{{name}}`. Unknown names are left as they are so the
    /// mistake is visible in the sent request.
    pub fn resolve(&self, text: &str) -> String {
        self.resolve_depth(text, 0)
    }

    fn resolve_depth(&self, text: &str, depth: u8) -> String {
        if depth > 8 || !text.contains("{{") {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("{{") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let Some(end) = after.find("}}") else {
                out.push_str(&rest[start..]);
                return out;
            };
            // `{{ {{x}}`: restart from the innermost opening braces.
            if let Some(inner) = after[..end].rfind("{{") {
                out.push_str(&rest[start..start + 2 + inner]);
                rest = &rest[start + 2 + inner..];
                continue;
            }
            let name = after[..end].trim();
            match self.get(name).cloned() {
                Some(v) => out.push_str(&self.resolve_depth(&v, depth + 1)),
                None => match dynamic(name) {
                    Some(v) => out.push_str(&v),
                    None => out.push_str(&rest[start..start + 2 + end + 2]),
                },
            }
            rest = &after[end + 2..];
        }
        out.push_str(rest);
        out
    }

    /// Names used in `text` that nothing defines.
    pub fn missing(&self, text: &str) -> Vec<String> {
        names(text).into_iter().filter(|n| self.get(n).is_none() && dynamic(n).is_none()).collect()
    }
}

pub fn names(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for r in spans(text) {
        let n = text[r.start + 2..r.end - 2].trim();
        if !out.iter().any(|o| o == n) {
            out.push(n.to_owned());
        }
    }
    out
}

/// Where each `{{name}}` is, braces included. Empty ones do not count.
pub fn spans(text: &str) -> Vec<Range<usize>> {
    let mut out = vec![];
    let mut at = 0;
    while let Some(open) = text[at..].find("{{").map(|i| at + i) {
        let Some(end) = text[open + 2..].find("}}").map(|i| open + 2 + i) else { break };
        // `{{ {{x}}`: the innermost opening braces count.
        let start = text[open..end].rfind("{{").map_or(open, |i| open + i);
        if text.get(start + 2..end).is_some_and(|n| !n.trim().is_empty()) {
            out.push(start..end + 2);
        }
        at = end + 2;
    }
    out
}

fn random(max: u64) -> u64 {
    (uuid::Uuid::new_v4().as_u128() % max as u128) as u64
}

/// Every name `dynamic` answers to.
pub const DYNAMIC: [&str; 11] = [
    "$guid",
    "$randomUUID",
    "$timestamp",
    "$timestampMs",
    "$isoTimestamp",
    "$randomInt",
    "$randomBoolean",
    "$randomAlphaNumeric",
    "$randomFirstName",
    "$randomEmail",
    "$randomPhoneNumber",
];

/// Built-in `$` variables, same names as Postman.
pub fn dynamic(name: &str) -> Option<String> {
    Some(match name {
        "$guid" | "$randomUUID" => new_id(),
        "$timestamp" => chrono::Utc::now().timestamp().to_string(),
        "$timestampMs" => chrono::Utc::now().timestamp_millis().to_string(),
        "$isoTimestamp" => chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "$randomInt" => random(1001).to_string(),
        "$randomBoolean" => (random(2) == 1).to_string(),
        "$randomAlphaNumeric" => char::from_digit(random(36) as u32, 36)?.to_string(),
        "$randomFirstName" => {
            ["Aina", "Ben", "Chen", "Devi", "Emir", "Farah", "Hana", "Ivan"][random(8) as usize].into()
        }
        "$randomEmail" => format!("user{}@example.com", random(100_000)),
        "$randomPhoneNumber" => format!("555-{:03}-{:04}", random(1000), random(10_000)),
        _ => return None,
    })
}

// ---- query strings ----------------------------------------------------------

/// Rows for the query part of `url`. Text is kept raw so `{{vars}}` survive.
pub fn parse_query(url: &str) -> Vec<Param> {
    let Some((_, q)) = url.split_once('?') else { return vec![] };
    let q = q.split('#').next().unwrap_or("");
    q.split('&')
        .filter(|s| !s.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            Param::new(k, v)
        })
        .collect()
}

/// The URL was edited: refresh enabled rows, keep disabled ones and notes.
pub fn sync_params_from_url(url: &str, old: &[Param]) -> Vec<Param> {
    let mut rows = parse_query(url);
    for r in &mut rows {
        if let Some(o) = old.iter().find(|o| o.enabled && o.key == r.key) {
            r.note = o.note.clone();
        }
    }
    rows.extend(old.iter().filter(|o| !o.enabled).cloned());
    rows
}

/// The table was edited: rebuild the query part of the URL.
pub fn url_with_params(url: &str, params: &[Param]) -> String {
    let (no_frag, frag) = match url.split_once('#') {
        Some((a, b)) => (a, format!("#{b}")),
        None => (url, String::new()),
    };
    let base = no_frag.split('?').next().unwrap_or("");
    let q = params
        .iter()
        .filter(|p| p.enabled && !(p.key.is_empty() && p.value.is_empty()))
        .map(|p| if p.value.is_empty() { p.key.clone() } else { format!("{}={}", p.key, p.value) })
        .collect::<Vec<_>>()
        .join("&");
    if q.is_empty() { format!("{base}{frag}") } else { format!("{base}?{q}{frag}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        let m = |k: &str, v: &str| VarMap::from([(k.to_string(), v.to_string())]);
        Scope {
            globals: m("a", "global"),
            collection: m("host", "{{a}}.test"),
            env: m("a", "env"),
            ..Default::default()
        }
    }

    #[test]
    fn precedence_and_nesting() {
        assert_eq!(scope().resolve("x/{{host}}/{{ a }}"), "x/env.test/env");
        assert_eq!(scope().origin("a"), Some("environment"));
    }

    #[test]
    fn unknown_stays_visible() {
        assert_eq!(scope().resolve("{{nope}} {{a"), "{{nope}} {{a");
        assert_eq!(scope().missing("{{nope}}{{a}}{{$guid}}"), vec!["nope"]);
    }

    #[test]
    fn listed_dynamic_names_work() {
        assert!(DYNAMIC.iter().all(|n| dynamic(n).is_some()));
    }

    #[test]
    fn self_reference_terminates() {
        let s = Scope { env: VarMap::from([("x".into(), "{{x}}".into())]), ..Default::default() };
        assert_eq!(s.resolve("{{x}}"), "{{x}}");
    }

    #[test]
    fn query_round_trip_keeps_disabled_rows() {
        let mut off = Param::new("off", "1");
        off.enabled = false;
        let rows = sync_params_from_url("{{url}}/p?a=1&b={{x}}#f", &[off.clone()]);
        assert_eq!(rows.len(), 3);
        assert_eq!(url_with_params("{{url}}/p?old=1#f", &rows), "{{url}}/p?a=1&b={{x}}#f");
    }

    #[test]
    fn merge_back_updates_adds_and_removes() {
        let mut vars = vec![Var::new("a", "1"), Var::new("b", "2")];
        let before = to_map(&vars);
        let mut after = before.clone();
        after.insert("a".into(), "9".into());
        after.remove("b");
        after.insert("c".into(), "3".into());
        assert!(merge_back(&mut vars, &before, &after));
        assert_eq!(to_map(&vars), after);
    }
}
