//! Turn a resolved request into something you can paste elsewhere.

use crate::http::{Prepared, PreparedBody};
use std::fmt::Write as _;

pub fn curl(p: &Prepared) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
    let mut o = format!("curl -X {} {}", p.method, q(&p.url));
    for (k, v) in p.headers.iter().filter(|(k, _)| k != "User-Agent" && k != "Accept") {
        let _ = write!(o, " \\\n  -H {}", q(&format!("{k}: {v}")));
    }
    match &p.body {
        PreparedBody::None => {}
        PreparedBody::Text(t) => {
            let _ = write!(o, " \\\n  --data-raw {}", q(t));
        }
        PreparedBody::File(f) => {
            let _ = write!(o, " \\\n  --data-binary {}", q(&format!("@{f}")));
        }
        PreparedBody::Form(fields) => {
            for f in fields {
                let at = if f.file { "@" } else { "" };
                let _ = write!(o, " \\\n  -F {}", q(&format!("{}={at}{}", f.key, f.value)));
            }
        }
    }
    o
}

pub fn csharp(p: &Prepared) -> String {
    let q = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let mut o = String::from("using var client = new HttpClient();\n");
    let _ = writeln!(
        o,
        "using var request = new HttpRequestMessage(new HttpMethod({}), {});",
        q(&p.method),
        q(&p.url)
    );
    let is_ct = |k: &str| k.eq_ignore_ascii_case("content-type");
    for (k, v) in p.headers.iter().filter(|(k, _)| !is_ct(k)) {
        let _ = writeln!(o, "request.Headers.TryAddWithoutValidation({}, {});", q(k), q(v));
    }
    let ct = p.headers.iter().find(|(k, _)| is_ct(k)).map(|(_, v)| v.as_str());
    match &p.body {
        PreparedBody::None => {}
        PreparedBody::Text(t) => {
            let _ = writeln!(o, "request.Content = new StringContent({}, Encoding.UTF8);", q(t));
        }
        PreparedBody::File(f) => {
            let _ = writeln!(o, "request.Content = new ByteArrayContent(File.ReadAllBytes({}));", q(f));
        }
        PreparedBody::Form(fields) => {
            o.push_str("var form = new MultipartFormDataContent();\n");
            for f in fields {
                let _ = if f.file {
                    writeln!(
                        o,
                        "form.Add(new ByteArrayContent(File.ReadAllBytes({0})), {1}, Path.GetFileName({0}));",
                        q(&f.value),
                        q(&f.key)
                    )
                } else {
                    writeln!(o, "form.Add(new StringContent({}), {});", q(&f.value), q(&f.key))
                };
            }
            o.push_str("request.Content = form;\n");
        }
    }
    if let (Some(ct), PreparedBody::Text(_) | PreparedBody::File(_)) = (ct, &p.body) {
        let _ = writeln!(
            o,
            "request.Content.Headers.ContentType = MediaTypeHeaderValue.Parse({});",
            q(ct)
        );
    }
    o.push_str("\nusing var response = await client.SendAsync(request);\n");
    o.push_str("Console.WriteLine($\"{(int)response.StatusCode} {await response.Content.ReadAsStringAsync()}\");\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curl_reads_back() {
        let p = Prepared {
            method: "POST".into(),
            url: "http://x/a".into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: PreparedBody::Text(r#"{"a":"it's"}"#.into()),
        };
        let r = crate::curl::parse(&curl(&p)).unwrap();
        assert_eq!(crate::http::prepare(&r, None, &Default::default()).body, p.body);
        assert!(csharp(&p).contains(r#"StringContent("{\"a\":\"it's\"}""#));
    }
}
