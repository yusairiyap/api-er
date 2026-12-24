//! Is there a newer api-er? Asks GitHub which release is the latest, at most once a day.
//! The question says nothing about who asks, and nothing is downloaded.

use anyhow::{Context as _, Result, bail};
use chrono::{DateTime, Local, TimeDelta};
use serde::{Deserialize, Serialize};

pub const HERE: &str = env!("CARGO_PKG_VERSION");
/// Where api-er lives.
pub const HOME: &str = "https://github.com/yusairiyap/api-er";
const ASK: &str = "https://api.github.com/repos/yusairiyap/api-er/releases/latest";

/// What is known, kept between starts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Updates {
    /// The last time it asked, answered or not.
    pub asked: Option<DateTime<Local>>,
    /// The latest release, as `1.2.0`.
    pub latest: String,
    /// The notice about this one was closed.
    pub closed: String,
}

impl Updates {
    /// Time to ask again. A clock that was set back does not stop it for long.
    pub fn is_due(&self) -> bool {
        self.asked.is_none_or(|at| (Local::now() - at).abs() >= TimeDelta::days(1))
    }

    /// The version to tell about, if there is something new.
    pub fn news(&self) -> Option<&str> {
        (newer(&self.latest, HERE) && self.latest != self.closed).then_some(self.latest.as_str())
    }
}

/// Where someone can read about a version and get it.
pub fn page(version: &str) -> String {
    format!("{HOME}/releases/tag/v{version}")
}

/// `1.2.3`, with or without a `v`. Nothing for anything else, previews included.
fn parts(v: &str) -> Option<[u32; 3]> {
    let v = v.strip_prefix('v').unwrap_or(v);
    let mut it = v.split('.').map(|p| p.parse::<u32>().ok());
    let out = [it.next()??, it.next()??, it.next()??];
    it.next().is_none().then_some(out)
}

pub fn newer(a: &str, than: &str) -> bool {
    matches!((parts(a), parts(than)), (Some(a), Some(b)) if a > b)
}

/// The latest version. `proxy` as in the settings.
pub async fn latest(proxy: &str) -> Result<String> {
    ask(ASK, proxy).await
}

async fn ask(url: &str, proxy: &str) -> Result<String> {
    // Its own client: no cookies, no certificate, nothing of the requests.
    let mut b = reqwest::Client::builder().user_agent("api-er").timeout(std::time::Duration::from_secs(20));
    if !proxy.trim().is_empty() {
        b = b.proxy(reqwest::Proxy::all(proxy.trim()).context("The proxy address is not valid")?);
    }
    let r = b.build()?.get(url).header("Accept", "application/vnd.github+json").send().await?;
    let v: serde_json::Value = serde_json::from_slice(&r.error_for_status()?.bytes().await?)?;
    match v["tag_name"].as_str().and_then(parts) {
        Some([a, b, c]) => Ok(format!("{a}.{b}.{c}")),
        None => bail!("The answer names no version"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_numbers() {
        assert!(newer("1.10.0", "1.9.9") && newer("v2.0.0", "1.99.0") && newer("1.1.1", "1.1.0"));
        for same_or_older in ["1.1.0", "v1.1.0", "1.0.9", "0.9.0", "", "1.2", "1.2.0-beta", "soon"] {
            assert!(!newer(same_or_older, "1.1.0"), "{same_or_older}");
        }
    }

    #[test]
    fn tells_once_and_asks_daily() {
        let mut u = Updates::default();
        assert!(u.is_due() && u.news().is_none());
        u.asked = Some(Local::now() - TimeDelta::hours(23));
        assert!(!u.is_due());
        u.asked = Some(Local::now() - TimeDelta::hours(25));
        assert!(u.is_due());
        u.latest = "999.0.0".into();
        assert_eq!(u.news(), Some("999.0.0"));
        u.closed = u.latest.clone();
        assert_eq!(u.news(), None);
        u.latest = "999.0.1".into();
        assert!(u.news().is_some());
        u.latest = HERE.into();
        assert!(u.news().is_none());
    }

    #[tokio::test]
    async fn says_nothing_about_the_user() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut b = vec![0; 4096];
            let n = s.read(&mut b).await.unwrap();
            let body = r#"{"tag_name":"v1.2.3"}"#;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            s.write_all((head + body).as_bytes()).await.unwrap();
            String::from_utf8_lossy(&b[..n]).to_lowercase()
        });
        assert_eq!(ask(&url, "").await.unwrap(), "1.2.3");
        let said = server.await.unwrap();
        let names: Vec<&str> = said.lines().skip(1).filter_map(|l| Some(l.split_once(':')?.0)).collect();
        assert!(
            names.iter().all(|n| ["host", "accept", "user-agent", "accept-encoding"].contains(n)),
            "{said}"
        );
        assert!(said.contains("user-agent: api-er\r\n"), "{said}");
    }
}
