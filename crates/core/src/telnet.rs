//! Line-based TCP: telnet, terminal servers, SMTP, anything you would poke at
//! with a telnet client.

use crate::http::HttpDefaults;
use crate::vars::Scope;
use crate::{Exchange, LineEnding, Request, StepResult, Telnet};
use anyhow::{Context as _, Result, anyhow};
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
            let wait = if r.received.is_empty() {
                left
            } else {
                left.min(quiet.saturating_sub(last.elapsed()))
            };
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
                if n == 0 { break; }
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
        r.telnet.steps = vec![TelnetStep { send: "PING {{n}}".into(), expect: "/^PONG/".into() }];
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
