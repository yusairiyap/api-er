//! Values sent before, by the name of their header or variable, to pick again instead of typing.

use crate::model::{Body, Request, Var};
use serde::{Deserialize, Serialize};

/// Values of one name, names, and the size of a value worth keeping.
const VALUES: usize = 12;
const NAMES: usize = 500;
const LONGEST: usize = 500;

/// The name sorts of things go by, whatever the case.
fn plain(name: &str) -> String {
    name.trim().to_lowercase()
}

/// Whether a value by this name is nobody's business, not even in a list of suggestions.
pub fn private(name: &str) -> bool {
    let name: String = name.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    let words = [
        "authorization",
        "cookie",
        "password",
        "passwd",
        "pwd",
        "secret",
        "token",
        "apikey",
        "accesskey",
        "privatekey",
        "credential",
        "signature",
    ];
    words.iter().any(|w| name.contains(w))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Name {
    name: String,
    /// Newest first.
    values: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Past(Vec<Name>);

impl Past {
    /// Keep a value. `false` when that changed nothing.
    pub fn note(&mut self, name: &str, value: &str) -> bool {
        let name = plain(name);
        if name.is_empty() || value.trim().is_empty() || value.len() > LONGEST || private(&name) {
            return false;
        }
        let at = self.0.iter().position(|n| n.name == name);
        if at.is_some_and(|i| self.0[i].values.first().is_some_and(|v| v == value)) {
            return false;
        }
        let mut n = at.map_or(Name { name, values: vec![] }, |i| self.0.remove(i));
        n.values.retain(|v| v != value);
        n.values.insert(0, value.to_owned());
        n.values.truncate(VALUES);
        self.0.insert(0, n);
        self.0.truncate(NAMES);
        true
    }

    /// Everything a request says by name: headers, query and form fields. Values stay as
    /// written, `{{variables}}` included.
    pub fn note_request(&mut self, r: &Request) -> bool {
        let fields = match &r.body {
            Body::UrlEncoded { fields } | Body::Form { fields } => fields.as_slice(),
            _ => &[],
        };
        let mut new = false;
        for p in r.headers.iter().chain(&r.params).chain(fields).filter(|p| p.enabled) {
            new |= self.note(&p.key, &p.value);
        }
        new
    }

    /// Variables in use, without secrets and those `skip` knows.
    pub fn note_vars(&mut self, vars: &[Var], skip: impl Fn(&Var) -> bool) -> bool {
        let mut new = false;
        for v in vars.iter().filter(|v| v.enabled && !v.secret && !skip(v)) {
            new |= self.note(&v.key, &v.value);
        }
        new
    }

    /// Values of this name with `typed` in them, those that start with it first. Not `typed` itself.
    pub fn offer(&self, name: &str, typed: &str) -> Vec<String> {
        let name = plain(name);
        let find = typed.trim().to_lowercase();
        let Some(n) = self.0.iter().find(|n| n.name == name) else { return vec![] };
        let mut v: Vec<(bool, &String)> = n
            .values
            .iter()
            .filter(|v| v.as_str() != typed)
            .filter_map(|v| v.to_lowercase().find(&find).map(|at| (at > 0, v)))
            .collect();
        v.sort_by_key(|v| v.0);
        v.into_iter().map(|v| v.1.clone()).collect()
    }

    pub fn forget(&mut self, name: &str, value: &str) {
        let name = plain(name);
        self.0.iter_mut().filter(|n| n.name == name).for_each(|n| n.values.retain(|v| v != value));
        self.0.retain(|n| !n.values.is_empty());
    }

    /// How many values there are.
    pub fn count(&self) -> usize {
        self.0.iter().map(|n| n.values.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::{Past, VALUES};
    use crate::model::{Body, Param, Request, Var};

    #[test]
    fn the_newest_comes_first_and_what_is_typed_narrows_it() {
        let mut p = Past::default();
        for v in ["one", "two", "none", "one"] {
            assert!(p.note("Host", v));
        }
        assert!(!p.note("host ", "one"), "it is the newest already");
        assert_eq!(p.offer("HOST", ""), ["one", "none", "two"]);
        assert_eq!(p.offer("host", "N"), ["none", "one"]);
        assert_eq!(p.offer("host", "one"), ["none"], "not what is there already");
        assert!(p.offer("other", "").is_empty());
        p.forget("host", "none");
        assert_eq!(p.offer("host", ""), ["one", "two"]);
        for i in 0..50 {
            p.note("host", &i.to_string());
        }
        assert_eq!(p.count(), VALUES);
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<Past>(&json).unwrap(), p);
    }

    #[test]
    fn secrets_are_not_kept() {
        let mut p = Past::default();
        for name in ["Authorization", "X-Api-Key", "access_token", "Set-Cookie", "clientSecret", ""] {
            assert!(!p.note(name, "x"), "{name}");
        }
        let hidden = Var { secret: true, ..Var::new("pin", "1234") };
        let off = Var { enabled: false, ..Var::new("old", "1") };
        assert!(!p.note_vars(&[hidden, off, Var::new("stamp", "9")], |v| v.key == "stamp"));
        assert!(!p.note("text", &"x".repeat(501)));
        assert_eq!(p.count(), 0);
    }

    #[test]
    fn a_request_gives_its_headers_and_fields() {
        let r = Request {
            headers: vec![
                Param::new("Accept", "text/xml"),
                Param { enabled: false, ..Param::new("X-Off", "1") },
            ],
            params: vec![Param::new("page", "2")],
            body: Body::Form { fields: vec![Param::new("name", "{{who}}")] },
            ..Default::default()
        };
        let mut p = Past::default();
        assert!(p.note_request(&r));
        assert!(!p.note_request(&r));
        assert_eq!(p.count(), 3);
        assert_eq!(p.offer("name", ""), ["{{who}}"]);
    }
}
