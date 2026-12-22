//! Plain-text log of an exchange, ready to paste into a ticket or chat.

use crate::telnet::printable;
use crate::{Exchange, Protocol};
use std::fmt::Write as _;

/// Indent JSON; anything else comes back unchanged.
pub fn pretty(text: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(v) if v.is_object() || v.is_array() => serde_json::to_string_pretty(&v).unwrap_or_default(),
        _ => text.to_owned(),
    }
}

/// `redact` hides credentials so the log can be shared.
pub fn full(x: &Exchange, redact: bool) -> String {
    let mut o = String::new();
    let hide = |k: &str, v: &str| -> String {
        let k = k.to_ascii_lowercase();
        let private = ["authorization", "cookie", "set-cookie"].contains(&k.as_str())
            || ["key", "token", "secret", "password", "signature"].iter().any(|p| k.contains(p));
        if redact && private { "***".into() } else { v.to_owned() }
    };
    let _ = writeln!(o, "=== {} ===", x.name);
    let _ = writeln!(o, "Time:     {}", x.at.format("%Y-%m-%d %H:%M:%S%.3f %:z"));
    let _ = writeln!(
        o,
        "Duration: {:.1} ms (DNS {:.1}, connect {:.1}, wait {:.1}, download {:.1})",
        x.timing.total_ms, x.timing.dns_ms, x.timing.connect_ms, x.timing.wait_ms, x.timing.download_ms
    );
    if let Some(r) = x.response.as_ref().filter(|r| !r.remote.is_empty()) {
        let _ = writeln!(o, "Server:   {}", r.remote);
    }
    if x.protocol == Protocol::Telnet {
        let _ = writeln!(o, "Target:   {}", x.sent.url);
        for (i, s) in x.steps.iter().enumerate() {
            let _ = writeln!(o, "\n--- Step {} ({:.1} ms) ---", i + 1, s.total_ms);
            if !s.sent.is_empty() {
                let _ = writeln!(o, ">> {}", printable(&s.sent).trim_end());
            }
            let _ = writeln!(o, "<< {}", printable(&s.received).trim_end());
            if let Some(m) = s.matched {
                let _ = writeln!(o, "Expected {:?}: {}", s.expect, if m { "found" } else { "NOT FOUND" });
            }
        }
    } else {
        let _ = writeln!(o, "\n--- Request ---\n{} {}", x.sent.method, x.sent.url);
        for (k, v) in &x.sent.headers {
            let _ = writeln!(o, "{k}: {}", hide(k, v));
        }
        if !x.sent.body.is_empty() {
            let _ = writeln!(o, "\n{}", pretty(&x.sent.body));
        }
        if let Some(r) = &x.response {
            let _ = writeln!(o, "\n--- Response ---\n{} {} {}", r.version, r.status, r.status_text);
            for (k, v) in &r.headers {
                let _ = writeln!(o, "{k}: {}", hide(k, v));
            }
            let _ = writeln!(o, "\n{}", pretty(&r.text()));
        }
    }
    if let Some(e) = &x.error {
        let _ = writeln!(o, "\n--- Error ---\n{e}");
    }
    if !x.tests.is_empty() {
        let _ = writeln!(o, "\n--- Tests ---");
        for t in &x.tests {
            let _ = write!(o, "[{}] {}", if t.passed { "PASS" } else { "FAIL" }, t.name);
            let _ = writeln!(o, "{}", if t.passed { String::new() } else { format!(": {}", t.message) });
        }
    }
    if !x.console.is_empty() {
        let _ = writeln!(o, "\n--- Console ---");
        for c in &x.console {
            let _ = writeln!(o, "{}: {}", c.level, c.text);
        }
    }
    o
}
