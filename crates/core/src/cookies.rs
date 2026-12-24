//! The cookies all requests share: kept as servers set them, and by hand.

use chrono::{DateTime, Local, TimeZone as _};
use reqwest::header::HeaderValue;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use url::Url;

/// As a browser would: more than this of one site, and the oldest goes.
const PER_SITE: usize = 200;

/// The `type` is what seals its value on disk, see `vault.rs`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "cookie")]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// The site, without a dot in front.
    pub domain: String,
    #[serde(default = "root")]
    pub path: String,
    /// Sites below this one get it too.
    #[serde(default)]
    pub subdomains: bool,
    /// Without one it lasts until api-er closes, unless someone made it by hand.
    #[serde(default)]
    pub expires: Option<DateTime<Local>>,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default)]
    pub by_hand: bool,
}

fn root() -> String {
    "/".into()
}

impl Default for Cookie {
    fn default() -> Self {
        Self {
            name: String::new(),
            value: String::new(),
            domain: String::new(),
            path: root(),
            subdomains: false,
            expires: None,
            secure: false,
            http_only: false,
            by_hand: true,
        }
    }
}

impl Cookie {
    /// What makes it the same cookie: a new one like this replaces it.
    pub fn same(&self, o: &Cookie) -> bool {
        (&self.name, &self.domain, &self.path) == (&o.name, &o.domain, &o.path)
    }

    pub fn is_over(&self) -> bool {
        self.expires.is_some_and(|e| e <= Local::now())
    }

    fn goes_to(&self, url: &Url) -> bool {
        let Some(host) = site(url) else { return false };
        // Browsers treat this computer as safe too.
        let safe = url.scheme() == "https" || is_local(&host);
        let there = host == self.domain || (self.subdomains && below(&host, &self.domain));
        there && within(url.path(), &self.path) && (safe || !self.secure) && !self.is_over()
    }

    /// Check and tidy what was typed by hand.
    pub fn checked(mut self) -> Result<Self, &'static str> {
        self.name = self.name.trim().to_owned();
        self.value = self.value.trim().to_owned();
        let domain = self.domain.trim();
        // A whole address is fine as well.
        let address = if domain.contains("://") { domain.to_owned() } else { format!("http://{domain}") };
        let typed = Url::parse(&address).ok().and_then(|u| site(&u)).unwrap_or_default();
        self.domain = typed.trim_start_matches('.').to_owned();
        self.path = self.path.trim().to_owned();
        if !self.path.starts_with('/') {
            self.path.insert(0, '/');
        }
        let odd = |s: &str, more: &str| s.chars().any(|c| c.is_control() || more.contains(c));
        if self.domain.is_empty() {
            return Err("Enter the site this cookie is for, like example.com");
        }
        if self.name.is_empty() || odd(&self.name, "=;, \"") {
            return Err("A name is needed, without spaces, = ; or ,");
        }
        if odd(&self.value, ";") || !self.value.is_ascii() {
            return Err("A value cannot have a ; a line break or letters outside ASCII");
        }
        Ok(self)
    }

    /// One `Set-Cookie` of an answer from `url`. `None` when it is not one, or not theirs to set.
    fn read(line: &str, url: &Url) -> Option<Self> {
        let c = cookie::Cookie::parse(line).ok()?;
        let host = site(url)?;
        let asked = c.domain().map(|d| d.trim_start_matches('.').to_lowercase()).filter(|d| !d.is_empty());
        let (domain, subdomains) = match asked {
            // For a whole ending like `com`, or another site: no.
            Some(d) if d != host && (!below(&host, &d) || !d.contains('.')) => return None,
            Some(d) => (d, true),
            None => (host, false),
        };
        let path = match c.path() {
            Some(p) if p.starts_with('/') => p.to_owned(),
            // The folder of what was asked for.
            _ => match url.path().rfind('/') {
                Some(i) if i > 0 => url.path()[..i].to_owned(),
                _ => root(),
            },
        };
        let left = c.max_age().map(|a| a.whole_seconds());
        let at = c.expires_datetime().map(|t| t.unix_timestamp());
        let end = left.map(|s| Local::now().timestamp().saturating_add(s)).or(at);
        Some(Self {
            name: c.name().to_owned(),
            value: c.value().to_owned(),
            domain,
            path,
            subdomains,
            // Further away than a date can be is as good as the furthest.
            expires: end.map(|s| Local.timestamp_opt(s.clamp(0, 253_402_300_000), 0).unwrap()),
            secure: c.secure().unwrap_or(false),
            http_only: c.http_only().unwrap_or(false),
            by_hand: false,
        })
    }
}

fn site(url: &Url) -> Option<String> {
    url.host_str().map(|h| h.trim_end_matches('.').to_lowercase())
}

fn is_local(host: &str) -> bool {
    host == "localhost" || host.ends_with(".localhost") || host == "127.0.0.1" || host == "[::1]"
}

fn below(host: &str, domain: &str) -> bool {
    let number = host.parse::<std::net::Ipv4Addr>().is_ok();
    !number && host.strip_suffix(domain).is_some_and(|h| h.ends_with('.'))
}

/// `/shop` holds `/shop` and `/shop/tea`, not `/shopping`.
fn within(path: &str, of: &str) -> bool {
    path.strip_prefix(of).is_some_and(|rest| rest.is_empty() || of.ends_with('/') || rest.starts_with('/'))
}

/// Shared by every client, so switching an option does not log anyone out.
#[derive(Debug, Default)]
pub struct Jar {
    /// Oldest first.
    all: Mutex<Vec<Cookie>>,
    /// Counts changes, to know when to save and draw again.
    turn: AtomicU64,
}

impl Jar {
    pub fn new(all: Vec<Cookie>) -> Self {
        let all = all.into_iter().filter(|c| !c.is_over()).collect();
        Self { all: Mutex::new(all), turn: AtomicU64::new(0) }
    }

    pub fn turn(&self) -> u64 {
        self.turn.load(Ordering::Relaxed)
    }

    /// By site, then name.
    pub fn list(&self) -> Vec<Cookie> {
        let mut v: Vec<Cookie> = self.all.lock().unwrap().iter().filter(|c| !c.is_over()).cloned().collect();
        v.sort_by(|a, b| (&a.domain, &a.name, &a.path).cmp(&(&b.domain, &b.name, &b.path)));
        v
    }

    /// What is worth keeping for the next start.
    pub fn lasting(&self) -> Vec<Cookie> {
        let mut v = self.list();
        v.retain(|c| c.by_hand || c.expires.is_some());
        v
    }

    fn change(&self, f: impl FnOnce(&mut Vec<Cookie>) -> bool) {
        if f(&mut self.all.lock().unwrap()) {
            self.turn.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn put(&self, c: Cookie) {
        self.change(|all| {
            let over = c.is_over();
            if let Some(i) = all.iter().position(|x| x.same(&c)) {
                if all[i] == c {
                    return false;
                }
                if over {
                    all.remove(i);
                } else {
                    all[i] = c;
                }
                return true;
            }
            if over {
                return false;
            }
            let of_site = |x: &Cookie| x.domain == c.domain;
            if all.iter().filter(|x| of_site(x)).count() >= PER_SITE
                && let Some(i) = all.iter().position(of_site)
            {
                all.remove(i);
            }
            all.push(c);
            true
        });
    }

    pub fn remove(&self, c: &Cookie) {
        self.change(|all| {
            let had = all.len();
            all.retain(|x| !x.same(c));
            all.len() != had
        });
    }

    /// Everything of one site, or everything.
    pub fn clear(&self, domain: Option<&str>) {
        self.change(|all| {
            let had = all.len();
            all.retain(|c| domain.is_some_and(|d| c.domain != d));
            all.len() != had
        });
    }

    /// The `Cookie` header for an address.
    pub fn header(&self, url: &Url) -> Option<String> {
        let all = self.all.lock().unwrap();
        let mut v: Vec<&Cookie> = all.iter().filter(|c| c.goes_to(url)).collect();
        // The closest path first, as servers expect.
        v.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
        (!v.is_empty())
            .then(|| v.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; "))
    }

    pub fn note(&self, line: &str, url: &Url) {
        if let Some(c) = Cookie::read(line, url) {
            self.put(c);
        }
    }
}

impl reqwest::cookie::CookieStore for Jar {
    fn set_cookies(&self, lines: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        for l in lines {
            self.note(&String::from_utf8_lossy(l.as_bytes()), url);
        }
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        HeaderValue::from_str(&self.header(url)?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn sent(j: &Jar, url: &str) -> String {
        j.header(&at(url)).unwrap_or_default()
    }

    #[test]
    fn goes_only_where_it_belongs() {
        let j = Jar::default();
        let shop = at("https://api.shop.test/orders/list?x=1");
        j.note("here=1", &shop);
        j.note("all=2; Domain=.shop.test; Path=/", &shop);
        j.note("safe=3; Path=/; Secure; HttpOnly", &shop);
        assert_eq!(sent(&j, "https://api.shop.test/orders/5"), "here=1; all=2; safe=3");
        assert_eq!(sent(&j, "https://api.shop.test/ordersmore"), "all=2; safe=3");
        assert_eq!(sent(&j, "http://api.shop.test/"), "all=2");
        assert_eq!(sent(&j, "https://www.shop.test/"), "all=2");
        assert_eq!(sent(&j, "https://notshop.test/"), "");
        assert!(j.list().iter().find(|c| c.name == "safe").unwrap().http_only);
        j.note("near=1; Secure", &at("http://localhost:4010/"));
        assert_eq!(sent(&j, "http://localhost:4010/"), "near=1");
    }

    #[test]
    fn a_site_cannot_set_cookies_for_others() {
        let j = Jar::default();
        for d in ["test", "other.test", "x.shop.test"] {
            j.note(&format!("a=1; Domain={d}"), &at("https://shop.test/"));
        }
        j.note("a=1; Domain=0.0.1", &at("http://127.0.0.1/"));
        j.note("nonsense", &at("https://shop.test/"));
        assert!(j.list().is_empty(), "{:?}", j.list());
    }

    #[test]
    fn replaced_ended_and_cleared() {
        let j = Jar::default();
        let a = at("http://a.test/");
        j.note("n=1", &a);
        let turn = j.turn();
        j.note("n=1", &a);
        assert_eq!(j.turn(), turn, "nothing new");
        j.note("n=2; Max-Age=60", &a);
        assert_eq!((sent(&j, "http://a.test/").as_str(), j.list().len()), ("n=2", 1));
        j.note("n=; Max-Age=0", &a);
        assert!(j.list().is_empty());
        j.note("old=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT", &a);
        j.note("far=1; Max-Age=99999999999999", &a);
        assert_eq!(sent(&j, "http://a.test/"), "far=1");
        j.note("b=1", &at("http://b.test/"));
        j.clear(Some("a.test"));
        assert_eq!(j.list().len(), 1);
        j.clear(None);
        assert!(j.list().is_empty());
        for i in 0..PER_SITE + 5 {
            j.note(&format!("c{i}=1"), &a);
        }
        assert_eq!(j.list().len(), PER_SITE);
    }

    #[test]
    fn those_of_a_visit_are_not_kept() {
        let j = Jar::default();
        j.note("visit=1", &at("http://a.test/"));
        j.note("week=1; Max-Age=604800", &at("http://a.test/"));
        j.put(Cookie { name: "mine".into(), domain: "a.test".into(), ..Default::default() });
        let kept = j.lasting();
        assert_eq!(kept.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["mine", "week"]);
        let text = serde_json::to_string(&kept).unwrap();
        assert_eq!(Jar::new(serde_json::from_str(&text).unwrap()).list(), kept);
    }

    #[test]
    fn typed_by_hand() {
        let c = |name: &str, value: &str, domain: &str, path: &str| {
            let (name, value, domain, path) = (name.into(), value.into(), domain.into(), path.into());
            Cookie { name, value, domain, path, ..Default::default() }.checked()
        };
        let ok = c(" cart ", "7", "https://Shop.test:8443/x", "tea").unwrap();
        assert_eq!((&*ok.name, &*ok.domain, &*ok.path), ("cart", "shop.test", "/tea"));
        assert_eq!(c("a", "1", ".shop.test", "").unwrap().domain, "shop.test");
        assert!(c("", "1", "a.test", "/").is_err());
        assert!(c("a b", "1", "a.test", "/").is_err());
        assert!(c("a", "1;2", "a.test", "/").is_err());
        assert!(c("a", "1", " ", "/").is_err());
    }
}
