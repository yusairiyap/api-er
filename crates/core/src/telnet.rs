//! Line-based TCP: telnet, terminal servers, SMTP, anything you would poke at
//! with a telnet client.

use crate::http::HttpDefaults;
use crate::vars::{Scope, spans};
use crate::{Exchange, LineEnding, Request, StepResult, Telnet};
use anyhow::{Context as _, Result, anyhow};
use std::ops::Range;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

const IAC: u8 = 255;

/// Turn `\r \n \t \0 \\ \xNN` into bytes. Everything else is UTF-8 as typed.
pub fn unescape(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            let simple = match b[i + 1] {
                b'r' => Some(b'\r'),
                b'n' => Some(b'\n'),
                b't' => Some(b'\t'),
                b'0' => Some(0),
                b'\\' => Some(b'\\'),
                _ => None,
            };
            if let Some(c) = simple {
                out.push(c);
                i += 2;
                continue;
            }
            if b[i + 1] == b'x'
                && let Some(v) = s.get(i + 2..i + 4).and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Show control bytes instead of printing them. Line breaks stay real.
pub fn printable(b: &[u8]) -> String {
    let mut out = String::new();
    for chunk in b.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\n' | '\t' => out.push(c),
                '\r' => {}
                c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
                c => out.push(c),
            }
        }
        for x in chunk.invalid() {
            out.push_str(&format!("\\x{x:02x}"));
        }
    }
    out
}

const NAMES: [&str; 32] = [
    "NUL", "SOH", "STX", "ETX", "EOT", "ENQ", "ACK", "BEL", "BS", "TAB", "LF", "VT", "FF", "CR", "SO", "SI",
    "DLE", "DC1", "DC2", "DC3", "DC4", "NAK", "SYN", "ETB", "CAN", "EM", "SUB", "ESC", "FS", "GS", "RS",
    "US",
];

/// What people call a byte: `ENQ`, `|`, or `xFF` for one without a name.
pub fn name(b: u8) -> String {
    match b {
        0..32 => NAMES[b as usize].into(),
        127 => "DEL".into(),
        32..127 => (b as char).into(),
        _ => format!("x{b:02X}"),
    }
}

/// Text with the names of control bytes in it, and where those names are. Line breaks stay real.
pub fn named(b: &[u8]) -> (String, Vec<Range<usize>>) {
    fn put(b: u8, out: &mut String, at: &mut Vec<Range<usize>>) {
        let from = out.len();
        out.push_str(&name(b));
        at.push(from..out.len());
    }
    let (mut out, mut at) = (String::with_capacity(b.len()), vec![]);
    for chunk in b.utf8_chunks() {
        let mut chars = chunk.valid().chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\n' | '\t' => out.push(c),
                '\r' if chars.peek() == Some(&'\n') => {}
                c if c.is_control() => put(c as u8, &mut out, &mut at),
                c => out.push(c),
            }
        }
        chunk.invalid().iter().for_each(|b| put(*b, &mut out, &mut at));
    }
    (out, at)
}

/// A text with the names of the control characters in it, where places can be found back.
pub struct Shown {
    pub text: String,
    /// Where the names are, in order.
    pub names: Vec<Range<usize>>,
    /// Where those characters are in the text as it is.
    raw: Vec<usize>,
}

impl Shown {
    pub fn of(text: &str) -> Self {
        let mut s = Self { text: String::with_capacity(text.len()), names: vec![], raw: vec![] };
        for (i, c) in text.char_indices() {
            if c.is_ascii_control() && !matches!(c, '\n' | '\r' | '\t') {
                let from = s.text.len();
                s.text.push_str(&name(c as u8));
                s.names.push(from..s.text.len());
                s.raw.push(i);
            } else {
                s.text.push(c);
            }
        }
        s
    }

    /// The place here of one in the text as it is.
    pub fn there(&self, raw: usize) -> usize {
        match self.raw.partition_point(|r| *r < raw).checked_sub(1) {
            Some(n) => self.names[n].end + raw - self.raw[n] - 1,
            None => raw,
        }
    }

    /// And back. A place within a name goes to its nearest side.
    pub fn back(&self, at: usize) -> usize {
        let Some(n) = self.names.partition_point(|r| r.start < at).checked_sub(1) else { return at };
        let (name, raw) = (&self.names[n], self.raw[n]);
        if at >= name.end {
            raw + 1 + at - name.end
        } else {
            raw + usize::from((at - name.start) * 2 > name.len())
        }
    }
}

/// The brackets around a name in a field.
const OPEN: char = '\u{2039}';
const SHUT: char = '\u{203a}';

/// The control character with this name.
fn of_name(name: &str) -> Option<char> {
    match NAMES.iter().position(|n| *n == name) {
        Some(b) => Some(b as u8 as char),
        None => (name == "DEL").then_some('\u{7f}'),
    }
}

/// How control characters look in a one-line field, which draws nothing for them: `‹ENQ›`.
/// A name that lost a bracket goes away as a whole, so one Backspace removes it.
pub fn spell(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        rest = after;
        if c == OPEN {
            let len = after.bytes().take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit()).count();
            let whole = after[len..].starts_with(SHUT);
            if whole && of_name(&after[..len]).is_some() {
                out.push(OPEN);
                out.push_str(&after[..len]);
                out.push(SHUT);
                rest = &after[len + SHUT.len_utf8()..];
            } else if whole && len < 4 {
                rest = &after[len + SHUT.len_utf8()..];
            } else if let Some(n) = (2..=len.min(3)).rev().find(|n| of_name(&after[..*n]).is_some()) {
                rest = &after[n..];
            } else {
                out.push(c);
            }
        } else if c == SHUT {
            match [3, 2]
                .into_iter()
                .find(|n| out.get(out.len().wrapping_sub(*n)..).and_then(of_name).is_some())
            {
                Some(n) => out.truncate(out.len() - n),
                None => out.push(c),
            }
        } else if c.is_ascii_control() && !matches!(c, '\n' | '\r' | '\t') {
            out.push(OPEN);
            out.push_str(&name(c as u8));
            out.push(SHUT);
        } else {
            out.push(c);
        }
    }
    out
}

/// Where the names are in such a text.
pub fn spelled(s: &str) -> Vec<Range<usize>> {
    let end = |at: usize| {
        let name = at + OPEN.len_utf8();
        let to = name + s[name..].find(SHUT)?;
        of_name(&s[name..to]).map(|_| at..to + SHUT.len_utf8())
    };
    s.match_indices(OPEN).filter_map(|(at, _)| end(at)).collect()
}

/// The text such a field stands for.
pub fn unspell(s: &str) -> String {
    let (mut out, mut from) = (String::with_capacity(s.len()), 0);
    for r in spelled(s) {
        out.push_str(&s[from..r.start]);
        out.extend(of_name(&s[r.start + OPEN.len_utf8()..r.end - SHUT.len_utf8()]));
        from = r.end;
    }
    out + &s[from..]
}

/// A message as written, with the names of its control bytes instead of their `\\xNN`: `‹ETX›`.
pub fn badged(s: &str) -> String {
    let (mut out, mut from) = (String::with_capacity(s.len()), 0);
    for (r, b) in escapes(s) {
        if s[r.clone()].starts_with("\\x") && b.is_ascii_control() {
            out.push_str(&s[from..r.start]);
            out.push_str(&spell(&(b as char).to_string()));
            // Line ends and tabs stay as they are written.
            if matches!(b, b'\r' | b'\n' | b'\t') {
                out.truncate(out.len() - 1);
                out.push_str(&written(b));
            }
            from = r.end;
        }
    }
    out + &s[from..]
}

/// And back to how it is written.
pub fn unbadged(s: &str) -> String {
    let (mut out, mut from) = (String::with_capacity(s.len()), 0);
    for r in spelled(s) {
        out.push_str(&s[from..r.start]);
        out.extend(of_name(&s[r.start + OPEN.len_utf8()..r.end - SHUT.len_utf8()]).map(|c| written(c as u8)));
        from = r.end;
    }
    out + &s[from..]
}

/// A message as written, cut into the bytes that open it (SOH, STX), what it says, and the bytes
/// that close it (ETX, EOT, with any line end after them).
pub fn framed(s: &str) -> (&str, &str, &str) {
    let all = escapes(s);
    let mut from = 0;
    for (r, b) in &all {
        if r.start != from || !matches!(b, 1 | 2) {
            break;
        }
        from = r.end;
    }
    let (mut to, mut end) = (s.len(), s.len());
    for (r, b) in all.iter().rev() {
        if r.end != end || r.start < from || !matches!(b, 3 | 4 | b'\r' | b'\n') {
            break;
        }
        end = r.start;
        // A line end alone is not a frame.
        if matches!(b, 3 | 4) {
            to = r.start;
        }
    }
    (&s[..from], &s[from..to], &s[to..])
}

/// The escapes in a message as it is written, and the byte each one stands for.
pub fn escapes(s: &str) -> Vec<(Range<usize>, u8)> {
    let mut out = vec![];
    let mut i = 0;
    while let Some(n) = s[i..].find('\\') {
        i += n;
        let len = match s.as_bytes().get(i + 1) {
            Some(b'r' | b'n' | b't' | b'0' | b'\\') => 2,
            Some(b'x') if s.get(i + 2..i + 4).is_some_and(|h| u8::from_str_radix(h, 16).is_ok()) => 4,
            _ => 1,
        };
        if len > 1 {
            out.push((i..i + len, unescape(&s[i..i + len])[0]));
        }
        i += len;
    }
    out
}

/// A byte as it is written in a message.
fn written(b: u8) -> String {
    match b {
        b'\t' => "\\t".into(),
        b'\r' => "\\r".into(),
        b'\n' => "\\n".into(),
        b if b.is_ascii_control() => format!("\\x{b:02x}"),
        b => (b as char).into(),
    }
}

/// The same message with escapes for the control characters nobody can see.
pub fn visible(s: &str) -> String {
    let show = |c: char| if c.is_ascii_control() { written(c as u8) } else { c.into() };
    s.chars().map(show).collect()
}

/// The control byte that seems to stand between the parts of a message.
pub fn separator(s: &str) -> Option<u8> {
    // Line ends and what goes around a whole message.
    const NOT: [u8; 7] = [0, 2, 3, 4, b'\r', b'\n', 127];
    let mut count = [0usize; 128];
    for (_, b) in escapes(&visible(s)) {
        if b.is_ascii_control() && !NOT.contains(&b) {
            count[b as usize] += 1;
        }
    }
    let most = *count.iter().max()?;
    count.iter().position(|n| *n == most && most > 0).map(|b| b as u8)
}

/// A message cut at every `by`, but not inside a `{{variable}}`.
pub fn split(s: &str, by: u8) -> Vec<String> {
    let escapes = escapes(s);
    let mut cuts: Vec<_> = escapes.iter().filter(|e| e.1 == by).map(|e| e.0.clone()).collect();
    if !by.is_ascii_control() {
        let vars = spans(s);
        let within =
            |i: usize| escapes.iter().any(|e| e.0.contains(&i)) || vars.iter().any(|v| v.contains(&i));
        cuts.extend(s.match_indices(by as char).map(|(i, _)| i..i + 1).filter(|r| !within(r.start)));
        cuts.sort_by_key(|r| r.start);
    }
    let mut from = 0;
    let mut out = vec![];
    for c in cuts {
        out.push(s[from..c.start].to_owned());
        from = c.end;
    }
    out.push(s[from..].to_owned());
    out
}

pub fn join(parts: &[String], by: u8) -> String {
    parts.join(&written(by))
}

/// Classic hex dump, 16 bytes a row.
pub fn hex_dump(b: &[u8]) -> String {
    b.chunks(16)
        .enumerate()
        .map(|(i, c)| {
            let hex: Vec<_> = c.iter().map(|x| format!("{x:02x}")).collect();
            let txt: String =
                c.iter().map(|&x| if (32..127).contains(&x) { x as char } else { '.' }).collect();
            format!("{:06x}  {:<47}  {txt}", i * 16, hex.join(" "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `host:port`, `host port`, `telnet://host:port`; port defaults to 23.
pub fn parse_target(s: &str) -> Result<(String, u16)> {
    let s = s.trim().trim_start_matches("telnet://").trim_start_matches("tcp://");
    let s = s.trim_end_matches('/').trim();
    if s.is_empty() {
        return Err(anyhow!("Enter a host and port, like localhost:23"));
    }
    let split = if s.starts_with('[') {
        s.rsplit_once("]:").map(|(h, p)| (h.trim_start_matches('['), p))
    } else {
        s.rsplit_once([':', ' '])
    };
    match split {
        Some((h, p)) => {
            let port = p.trim().parse().map_err(|_| anyhow!("\"{p}\" is not a valid port"))?;
            Ok((h.trim().to_owned(), port))
        }
        None => Ok((s.trim_matches(['[', ']']).to_owned(), 23)),
    }
}

/// Strips telnet option negotiation and works out the polite "no" to each offer.
#[derive(Default)]
pub struct Negotiator {
    pending: Vec<u8>,
}

impl Negotiator {
    /// Returns (data for the user, bytes to send back).
    pub fn feed(&mut self, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
        self.pending.extend_from_slice(input);
        let b = std::mem::take(&mut self.pending);
        let (mut data, mut reply) = (vec![], vec![]);
        let mut i = 0;
        while i < b.len() {
            if b[i] != IAC {
                data.push(b[i]);
                i += 1;
                continue;
            }
            match b.get(i + 1) {
                None => break,
                Some(&IAC) => {
                    data.push(IAC);
                    i += 2;
                }
                // WILL -> DONT, DO -> WONT. WONT and DONT need no answer.
                Some(&cmd @ 251..=254) => {
                    let Some(&opt) = b.get(i + 2) else { break };
                    match cmd {
                        251 => reply.extend([IAC, 254, opt]),
                        253 => reply.extend([IAC, 252, opt]),
                        _ => {}
                    }
                    i += 3;
                }
                // Subnegotiation: skip to IAC SE.
                Some(&250) => match b[i..].windows(2).position(|w| w == [IAC, 240]) {
                    Some(n) => i += n + 2,
                    None => break,
                },
                Some(_) => i += 2,
            }
        }
        self.pending = b[i..].to_vec();
        (data, reply)
    }
}

/// Silence after a reply that has not matched yet, before calling it a miss.
const PATIENCE: Duration = Duration::from_millis(1500);

pub struct Session {
    stream: TcpStream,
    negotiator: Option<Negotiator>,
    ending: LineEnding,
    quiet: Duration,
    limit: Duration,
    pub peer: String,
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn matches(expect: &str, data: &[u8]) -> Result<bool> {
    let text = String::from_utf8_lossy(data);
    match expect.strip_prefix('/').and_then(|e| e.strip_suffix('/')).filter(|e| !e.is_empty()) {
        Some(re) => Ok(regex::Regex::new(re).context("The expected pattern is not valid")?.is_match(&text)),
        None => {
            let want = unescape(expect);
            Ok(data.windows(want.len().max(1)).any(|w| w == want))
        }
    }
}

impl Session {
    pub async fn connect(target: &str, t: &Telnet, limit: Duration) -> Result<Self> {
        let (host, port) = parse_target(target)?;
        let stream = tokio::time::timeout(limit, TcpStream::connect((host.as_str(), port)))
            .await
            .map_err(|_| anyhow!("{host}:{port} did not answer within {} ms", limit.as_millis()))?
            .with_context(|| format!("Cannot connect to {host}:{port}"))?;
        stream.set_nodelay(true).ok();
        Ok(Self {
            peer: stream.peer_addr().map(|a| a.to_string()).unwrap_or_default(),
            stream,
            negotiator: t.negotiate.then(Negotiator::default),
            ending: t.ending,
            quiet: Duration::from_millis(t.quiet_ms.max(20)),
            limit,
        })
    }

    /// Send one line and collect the reply. `None` only listens.
    pub async fn step(&mut self, send: Option<&str>, expect: &str) -> Result<StepResult> {
        let mut r = StepResult { expect: expect.to_owned(), ..Default::default() };
        let start = Instant::now();
        if let Some(line) = send {
            r.sent = unescape(line);
            r.sent.extend_from_slice(self.ending.bytes());
            self.stream.write_all(&r.sent).await.context("The server closed the connection")?;
        }
        let mut buf = [0u8; 16 * 1024];
        let mut last = Instant::now();
        loop {
            let left = self.limit.saturating_sub(start.elapsed());
            // After the first bytes, silence ends the reply. An expected text gets
            // more patience, since a slow server may still be on its way to it.
            let quiet = if expect.is_empty() { self.quiet } else { self.quiet.max(PATIENCE) };
            let wait =
                if r.received.is_empty() { left } else { left.min(quiet.saturating_sub(last.elapsed())) };
            let n = match tokio::time::timeout(wait, self.stream.read(&mut buf)).await {
                Err(_) => break,
                Ok(n) => n.context("The connection was reset")?,
            };
            if n == 0 {
                break;
            }
            let (data, reply) = match &mut self.negotiator {
                Some(neg) => neg.feed(&buf[..n]),
                None => (buf[..n].to_vec(), vec![]),
            };
            if !reply.is_empty() {
                self.stream.write_all(&reply).await?;
            }
            if data.is_empty() {
                continue;
            }
            if r.received.is_empty() {
                r.first_byte_ms = ms(start);
            }
            last = Instant::now();
            r.received.extend(data);
            r.total_ms = ms(start);
            if !expect.is_empty() && matches(expect, &r.received)? {
                r.matched = Some(true);
                return Ok(r);
            }
        }
        if r.received.is_empty() || !expect.is_empty() {
            r.total_ms = ms(start);
        }
        if !expect.is_empty() {
            r.matched = Some(false);
        }
        Ok(r)
    }
}

/// Run every step of a telnet request and record it on `x`.
pub async fn exchange(req: &Request, scope: &Scope, d: &HttpDefaults, x: &mut Exchange) {
    let target = scope.resolve(&req.url);
    x.sent.method = "TCP".into();
    x.sent.url = target.clone();
    let limit = Duration::from_millis(req.options.timeout_ms.unwrap_or(d.timeout_ms).max(1));
    let start = Instant::now();
    let done: Result<()> = async {
        let mut s = Session::connect(&target, &req.telnet, limit).await?;
        x.timing.connect_ms = ms(start);
        let mut response = crate::Response { remote: s.peer.clone(), ..Default::default() };
        if req.telnet.wait_banner {
            x.steps.push(s.step(None, "").await?);
        }
        for step in req.telnet.steps.iter().filter(|s| !(s.send.is_empty() && s.expect.is_empty())) {
            let r = s.step(Some(&scope.resolve(&step.send)), &scope.resolve(&step.expect)).await?;
            let stop = r.matched == Some(false);
            x.steps.push(r);
            if stop {
                break;
            }
        }
        for r in &x.steps {
            response.body.extend_from_slice(&r.received);
        }
        x.response = Some(response);
        Ok(())
    }
    .await;
    if let Err(e) = done {
        x.error = Some(format!("{e:#}"));
    }
    x.sent.body = x.steps.iter().map(|s| printable(&s.sent)).collect();
    x.timing.wait_ms = x.steps.iter().map(|s| s.first_byte_ms).sum();
    x.timing.download_ms = x.steps.iter().map(|s| (s.total_ms - s.first_byte_ms).max(0.0)).sum();
    x.timing.total_ms = ms(start);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TelnetStep;
    use tokio::net::TcpListener;

    #[test]
    fn escapes_and_targets() {
        assert_eq!(unescape(r"A\x02\r\n\\é\q"), b"A\x02\r\n\\\xc3\xa9\\q");
        assert_eq!(printable(b"a\x02\r\nb\xff"), "a\\x02\nb\\xff");
        assert_eq!(parse_target("h:99").unwrap(), ("h".into(), 99));
        assert_eq!(parse_target("telnet://h").unwrap(), ("h".into(), 23));
        assert_eq!(parse_target("[::1]:7").unwrap(), ("::1".into(), 7));
        assert!(parse_target("h:abc").is_err());
    }

    #[test]
    fn control_bytes_have_names() {
        let (text, at) = named(b"CUP\x05\x057\r\nok\r\x03\xff");
        assert_eq!(text, "CUPENQENQ7\nokCRETXxFF");
        let names: Vec<_> = at.into_iter().map(|r| &text[r]).collect();
        assert_eq!(names, ["ENQ", "ENQ", "CR", "ETX", "xFF"]);
    }

    #[test]
    fn a_field_spells_control_characters() {
        let raw = "\u{5}0\u{5} a\u{1}H\u{7f}";
        let shown = spell(raw);
        assert_eq!(shown, "\u{2039}ENQ\u{203a}0\u{2039}ENQ\u{203a} a\u{2039}SOH\u{203a}H\u{2039}DEL\u{203a}");
        assert_eq!((spell(&shown), unspell(&shown).as_str()), (shown.clone(), raw));
        assert_eq!(spelled(&shown).len(), 4);
        // Without one of its brackets, or a letter, the name goes.
        for cut in ["a\u{2039}ENQb", "aENQ\u{203a}b", "a\u{2039}EQ\u{203a}b"] {
            assert_eq!(spell(cut), "ab");
        }
        // Brackets of someone else stay, and so do words that are like names.
        for text in ["\u{2039}hello\u{203a}", "ENQ", "\u{203a} a", "\u{2039}"] {
            assert_eq!((spell(text), unspell(text)), (text.into(), text.into()));
        }
    }

    #[test]
    fn places_are_found_among_names() {
        let raw = "a\u{5}\u{5}bé\n\u{3}";
        let s = Shown::of(raw);
        assert_eq!(s.text, "aENQENQbé\nETX");
        for (i, _) in raw.char_indices().chain([(raw.len(), ' ')]) {
            assert_eq!(s.back(s.there(i)), i);
        }
        assert_eq!((s.there(2), s.there(3), s.there(raw.len())), (4, 7, s.text.len()));
        // Within the first name.
        assert_eq!((s.back(2), s.back(3)), (1, 2));
        assert_eq!(Shown::of("plain").back(3), 3);
    }

    #[test]
    fn a_message_comes_apart_and_together() {
        let raw = "CUP\u{5}7\u{5}\u{5}oat\u{3}";
        let shown = visible(raw);
        assert_eq!(shown, r"CUP\x057\x05\x05oat\x03");
        assert_eq!(unescape(&shown), raw.as_bytes());
        assert_eq!((separator(raw), separator(&shown)), (Some(5), Some(5)));
        let parts = split(&shown, 5);
        assert_eq!(parts, ["CUP", "7", "", r"oat\x03"]);
        assert_eq!(join(&parts, 5), shown);
        // One that is escaped itself, line ends and frames are none.
        assert_eq!(separator(r"\x02a\\x05b\r\n\x03"), None);

        let shown = badged(r"a\x03\x05\r\x0a\\x03\x41{{v}}");
        assert_eq!(shown, r"a‹ETX›‹ENQ›\r\n\\x03\x41{{v}}");
        assert_eq!(unbadged(&shown), r"a\x03\x05\r\n\\x03\x41{{v}}");

        assert_eq!(framed(r"\x02a\x03b\x03\r\n"), (r"\x02", r"a\x03b", r"\x03\r\n"));
        assert_eq!(framed(r"a\r\n"), ("", r"a\r\n", ""));
        assert_eq!(framed(r"\x02\x03"), (r"\x02", "", r"\x03"));
        assert_eq!(split(r"a\\x05b", 5).len(), 1);
        assert_eq!(split("a|{{b|c}}|d", b'|'), ["a", "{{b|c}}", "d"]);
        assert_eq!(split(r"a\tb", b'\t'), ["a", "b"]);
        assert_eq!(join(&split("a|b", b'|'), b'|'), "a|b");
    }

    #[test]
    fn negotiation_survives_split_packets() {
        let mut n = Negotiator::default();
        assert_eq!(n.feed(&[b'a', 255, 253]), (b"a".to_vec(), vec![]));
        assert_eq!(n.feed(&[1, b'b']), (b"b".to_vec(), vec![255, 252, 1]));
        assert_eq!(n.feed(&[255, 250, 24, 1, 255, 240, b'c']), (b"c".to_vec(), vec![]));
    }

    #[tokio::test]
    async fn talks_to_a_server() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            s.write_all(b"\xff\xfb\x01hello\r\n").await.unwrap();
            let mut b = [0u8; 256];
            let mut got = vec![];
            while let Ok(n) = s.read(&mut b).await {
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&b[..n]);
                if got.ends_with(b"PING 7\r\n") {
                    s.write_all(b"PO").await.unwrap();
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    s.write_all(b"NG\r\n").await.unwrap();
                }
            }
        });
        let mut r = Request::telnet();
        r.url = addr.to_string();
        r.telnet.wait_banner = true;
        r.telnet.quiet_ms = 50;
        r.telnet.steps =
            vec![TelnetStep { send: "PING {{n}}".into(), expect: "/^PONG/".into(), parts: None }];
        let mut scope = Scope::default();
        scope.env.insert("n".into(), "7".into());
        let job = crate::send::Job::new(r, Default::default(), scope, HttpDefaults::default());
        let (x, _) = crate::send::send(job).await;
        assert_eq!(x.error, None);
        assert_eq!(x.steps[0].received, b"hello\r\n");
        assert_eq!(x.steps[1].matched, Some(true));
        assert!(x.steps[1].total_ms >= 50.0);
        assert!(x.ok());
    }
}
