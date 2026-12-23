//! Read cURL commands pasted from docs, browsers or chat.

use crate::{Auth, Body, Param, RawLang, Request, vars};
use anyhow::{Result, bail};

/// Shell-style word splitting: quotes, `$'..'`, and `\`, `^`, backtick line breaks.
fn words(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut open = false;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\'' => {
                open = true;
                let ansi = cur.ends_with('$');
                if ansi {
                    cur.pop();
                }
                while let Some(c) = it.next() {
                    match c {
                        '\'' => break,
                        '\\' if ansi => match it.next() {
                            Some('n') => cur.push('\n'),
                            Some('t') => cur.push('\t'),
                            Some('r') => cur.push('\r'),
                            Some(c) => cur.push(c),
                            None => {}
                        },
                        c => cur.push(c),
                    }
                }
            }
            '"' => {
                open = true;
                while let Some(c) = it.next() {
                    match c {
                        '"' => break,
                        '\\' => match it.next() {
                            Some(c @ ('"' | '\\' | '$' | '`')) => cur.push(c),
                            Some('\n') => {}
                            Some(c) => {
                                cur.push('\\');
                                cur.push(c);
                            }
                            None => {}
                        },
                        c => cur.push(c),
                    }
                }
            }
            '\\' | '^' | '`' if matches!(it.peek(), Some('\n' | '\r')) => {}
            '\\' => cur.extend(it.next()),
            c if c.is_whitespace() => {
                if open || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                open = false;
            }
            c => cur.push(c),
        }
    }
    if open || !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn parse(cmd: &str) -> Result<Request> {
    let w = words(cmd.trim());
    if !w.first().is_some_and(|c| c == "curl" || c == "curl.exe") {
        bail!("This does not start with \"curl\"");
    }
    let mut r = Request { method: String::new(), ..Default::default() };
    let (mut data, mut form, mut get) = (Vec::<String>::new(), Vec::<Param>::new(), false);
    let mut encoded = false;
    let mut it = w.into_iter().skip(1);
    while let Some(a) = it.next() {
        // `--opt=value` and `-XPOST` forms.
        let (flag, mut inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_owned(), Some(v.to_owned())),
            _ if a.len() > 2
                && a.starts_with('-')
                && !a.starts_with("--")
                && a.is_char_boundary(2)
                && "XHdFuAbe".contains(&a[1..2]) =>
            {
                (a[..2].to_owned(), Some(a[2..].to_owned()))
            }
            _ => (a.clone(), None),
        };
        let mut val = || inline.take().or_else(|| it.next()).unwrap_or_default();
        match flag.as_str() {
            "-X" | "--request" => r.method = val().to_uppercase(),
            "-H" | "--header" => {
                let h = val();
                let (k, v) = h.split_once(':').unwrap_or((&h, ""));
                r.headers.push(Param::new(k.trim(), v.trim()));
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" | "--json" => {
                data.push(val());
                if flag == "--json" {
                    r.headers.push(Param::new("Content-Type", "application/json"));
                }
            }
            "--data-urlencode" => {
                encoded = true;
                data.push(val());
            }
            "-F" | "--form" => {
                let f = val();
                let (k, v) = f.split_once('=').unwrap_or((&f, ""));
                let mut p = Param::new(k, v.trim_start_matches('@'));
                p.file = v.starts_with('@');
                form.push(p);
            }
            "-u" | "--user" => {
                let u = val();
                let (a, b) = u.split_once(':').unwrap_or((&u, ""));
                r.auth = Auth::Basic { username: a.into(), password: b.into() };
            }
            "-A" | "--user-agent" => r.headers.push(Param::new("User-Agent", val())),
            "-e" | "--referer" => r.headers.push(Param::new("Referer", val())),
            "-b" | "--cookie" => r.headers.push(Param::new("Cookie", val())),
            "-k" | "--insecure" => r.options.verify_tls = Some(false),
            "-L" | "--location" => r.options.follow_redirects = Some(true),
            "-G" | "--get" => get = true,
            "-I" | "--head" => r.method = "HEAD".into(),
            "--url" => r.url = val(),
            "-m" | "--max-time" => {
                r.options.timeout_ms = val().parse::<f64>().ok().map(|s| (s * 1000.0) as u64);
            }
            "-o" | "--output" | "-x" | "--proxy" | "--connect-timeout" | "--cert" | "--key" | "--cacert"
            | "-w" | "--write-out" => drop(val()),
            f if f.starts_with('-') => {}
            _ => r.url = a,
        }
    }
    if r.url.is_empty() {
        bail!("No URL in this cURL command");
    }
    let joined = data.join("&");
    if get && !joined.is_empty() {
        r.url = format!("{}{}{joined}", r.url, if r.url.contains('?') { "&" } else { "?" });
    } else if !form.is_empty() {
        r.body = Body::Form { fields: form };
    } else if !data.is_empty() {
        let ct = r
            .headers
            .iter()
            .find(|h| h.key.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.to_lowercase())
            .unwrap_or_default();
        let looks_json = joined.trim_start().starts_with(['{', '[']);
        r.body = if encoded || ct.contains("urlencoded") || (ct.is_empty() && !looks_json) {
            let fields = vars::parse_query(&format!("?{joined}"))
                .into_iter()
                .map(|p| {
                    let dec = |s: &str| {
                        url::form_urlencoded::parse(format!("x={s}").as_bytes())
                            .next()
                            .map(|(_, v)| v.into_owned())
                            .unwrap_or_default()
                    };
                    Param::new(dec(&p.key), if encoded { p.value.clone() } else { dec(&p.value) })
                })
                .collect();
            Body::UrlEncoded { fields }
        } else {
            let lang = if ct.contains("xml") {
                RawLang::Xml
            } else if ct.contains("json") || looks_json {
                RawLang::Json
            } else {
                RawLang::Text
            };
            Body::Raw { text: joined, lang }
        };
    }
    if r.method.is_empty() {
        r.method = if r.body == Body::None { "GET" } else { "POST" }.into();
    }
    r.params = vars::parse_query(&r.url);
    let base = r.url.split('?').next().unwrap_or("");
    let path = base.split("://").last().unwrap_or("").trim_end_matches('/');
    r.name = path.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("Imported").into();
    Ok(r)
}

/// A request from whatever was pasted: a cURL command or a plain address.
pub fn from_text(text: &str) -> Result<Request> {
    let text = text.trim();
    if text.split_whitespace().next().is_some_and(|w| w == "curl" || w == "curl.exe") {
        return parse(text);
    }
    if text.is_empty() {
        bail!("Paste an address or a cURL command first");
    }
    let params = crate::vars::sync_params_from_url(text, &[]);
    Ok(Request { url: text.into(), params, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_or_curl() {
        let r = from_text("  https://x.test/a?b=1 ").unwrap();
        assert_eq!((r.url.as_str(), r.params.len()), ("https://x.test/a?b=1", 1));
        assert_eq!(from_text("curl -X PUT https://x.test").unwrap().method, "PUT");
        assert!(from_text(" ").is_err());
    }

    #[test]
    fn browser_style() {
        let r = parse("curl 'https://x.test/v1/pay?a=1' \\\n  -H 'Content-Type: application/json' -H \"X-A: b\" --data-raw $'{\"a\":\\'q\\'}' --insecure").unwrap();
        assert_eq!((r.method.as_str(), r.name.as_str()), ("POST", "pay"));
        assert_eq!(r.headers[1], Param::new("X-A", "b"));
        assert_eq!(r.body, Body::Raw { text: "{\"a\":'q'}".into(), lang: RawLang::Json });
        assert_eq!(r.options.verify_tls, Some(false));
        assert_eq!(r.params, vec![Param::new("a", "1")]);
    }

    #[test]
    fn forms_user_and_short_flags() {
        let r = parse("curl -XPUT -u me:pw -d a=1 -d 'b=x%20y' http://h").unwrap();
        assert_eq!(r.method, "PUT");
        assert_eq!(r.auth, Auth::Basic { username: "me".into(), password: "pw".into() });
        assert_eq!(r.body, Body::UrlEncoded { fields: vec![Param::new("a", "1"), Param::new("b", "x y")] });
        assert!(parse("wget x").is_err());
    }
}
