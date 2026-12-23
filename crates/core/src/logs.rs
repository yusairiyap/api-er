//! Follow log files as they grow, across a folder and through rotation.

use crate::{Id, LogKind, LogSource};
use chrono::{DateTime, Local};
use regex::{Regex, RegexBuilder};
use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

const POLL: Duration = Duration::from_millis(350);
/// How much existing content to show when a file is first opened.
const BACKLOG: u64 = 32 * 1024;
const MAX_READ: u64 = 4 << 20;
const MAX_FILES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub source: Id,
    /// File name or log stream.
    pub origin: String,
    pub at: DateTime<Local>,
    pub level: Level,
    pub text: String,
}

#[derive(Clone, Debug)]
pub enum LogEvent {
    Lines(Vec<LogLine>),
    /// Short state for the source: what it watches, or what is wrong.
    Status {
        source: Id,
        ok: bool,
        text: String,
        /// An MFA code would help, see `cloudwatch::unlock`.
        mfa: bool,
    },
}

/// What a stretch of a log is, for its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Title,
    Time,
    Key,
    Text,
    Number,
    /// Methods, `true`, `null`.
    Word,
    Link,
    Level(Level),
}

/// The parts of a log worth a colour, in order and never overlapping.
pub fn marks(text: &str) -> Vec<(Range<usize>, Mark)> {
    const KINDS: [(&str, Mark, &str); 14] = [
        ("title", Mark::Title, r"^(?:===|---) .+ (?:===|---)$"),
        (
            "time",
            Mark::Time,
            r"\b(?:\d{4}[-/]\d\d[-/]\d\d[T ])?\d\d:\d\d:\d\d(?:[.,:]\d+)?(?:Z\b| ?[+-]\d\d:?\d\d\b)?",
        ),
        ("link", Mark::Link, r#"\bhttps?://[^\s"'<>]+"#),
        ("json", Mark::Key, r#""(?:[^"\\\n]|\\.)*"\s*:"#),
        ("text", Mark::Text, r#""(?:[^"\\\n]|\\.)*""#),
        (
            "error",
            Mark::Level(Level::Error),
            r"\b(?i:error|err|fatal|critical|fail(?:ed|ure)?|(?:\w+\.)*\w*exception)\b",
        ),
        ("warn", Mark::Level(Level::Warn), r"\b(?i:warn(?:ing)?|wrn)\b"),
        ("info", Mark::Level(Level::Info), r"\b(?:(?i:info|information)|INF|PASS)\b"),
        ("debug", Mark::Level(Level::Debug), r"\b(?i:debug|dbg|trace|verbose)\b"),
        ("name", Mark::Key, r"\b[A-Za-z_][\w.@-]*="),
        ("header", Mark::Key, r"^[A-Za-z][\w-]*:(?:\s|$)"),
        ("word", Mark::Word, r"\b(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS|true|false|null)\b"),
        ("id", Mark::Number, r"\b[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\b"),
        ("number", Mark::Number, r"\b\d+(?:\.\d+)*\b"),
    ];
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        let all: Vec<_> = KINDS.iter().map(|(n, _, r)| format!("(?P<{n}>{r})")).collect();
        Regex::new(&format!("(?m){}", all.join("|"))).unwrap()
    });
    RE.captures_iter(text)
        .filter_map(|c| {
            // Groups are numbered from 1, in the order above: none has a capturing group inside.
            let (i, m) = (1..c.len()).find_map(|i| c.get(i).map(|m| (i - 1, m)))?;
            let kind = KINDS[i].1;
            // The `:` or `=` after a name stays plain.
            let end = match kind {
                Mark::Key => m.as_str().trim_end().trim_end_matches([':', '=']).trim_end().len(),
                _ => m.len(),
            };
            Some((m.start()..m.start() + end, kind))
        })
        .collect()
}

pub fn level_of(text: &str) -> Level {
    static RE: LazyLock<[(Level, Regex); 3]> = LazyLock::new(|| {
        let r = |p: &str| RegexBuilder::new(p).case_insensitive(true).build().unwrap();
        [
            (Level::Error, r(r"\b(error|err|fatal|critical|fail(ed|ure)?|[a-z.]*exception)\b")),
            (Level::Warn, r(r"\b(warn(ing)?)\b")),
            (Level::Debug, r(r"\b(debug|trace|verbose)\b")),
        ]
    });
    // The level is near the start; scanning whole payloads would mislabel them.
    let mut end = text.len().min(160);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    RE.iter().find(|(_, r)| r.is_match(&text[..end])).map_or(Level::Info, |(l, _)| *l)
}

/// Words are matched case-insensitively and all must appear; `-word` excludes;
/// `/pattern/` is a regular expression.
#[derive(Clone, Default)]
pub struct Filter {
    regex: Option<Regex>,
    want: Vec<String>,
    avoid: Vec<String>,
    pub min: Option<Level>,
}

impl Filter {
    pub fn new(text: &str, min: Option<Level>) -> Self {
        let t = text.trim();
        let mut f = Filter { min, ..Default::default() };
        if let Some(p) = t.strip_prefix('/').and_then(|t| t.strip_suffix('/'))
            && let Ok(r) = RegexBuilder::new(p).case_insensitive(true).build()
        {
            f.regex = Some(r);
            return f;
        }
        for w in t.split_whitespace() {
            match w.strip_prefix('-').filter(|w| !w.is_empty()) {
                Some(w) => f.avoid.push(w.to_lowercase()),
                None => f.want.push(w.to_lowercase()),
            }
        }
        f
    }

    pub fn matches(&self, l: &LogLine) -> bool {
        if self.min.is_some_and(|m| l.level < m) {
            return false;
        }
        if let Some(r) = &self.regex {
            return r.is_match(&l.text);
        }
        if self.want.is_empty() && self.avoid.is_empty() {
            return true;
        }
        let t = l.text.to_lowercase();
        self.want.iter().all(|w| t.contains(w)) && !self.avoid.iter().any(|w| t.contains(w))
    }
}

/// `*` and `?` wildcards, several patterns split by `;` or `,`.
fn glob(patterns: &str) -> Vec<Regex> {
    let p = if patterns.trim().is_empty() { "*.log;*.txt" } else { patterns };
    p.split([';', ','])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .filter_map(|p| {
            let re = regex::escape(p).replace(r"\*", ".*").replace(r"\?", ".");
            RegexBuilder::new(&format!("^{re}$")).case_insensitive(true).build().ok()
        })
        .collect()
}

fn scan(dir: &Path, globs: &[Regex], depth: u8, out: &mut Vec<(SystemTime, PathBuf)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(meta) = e.metadata() else { continue };
        if meta.is_dir() {
            if depth > 0 {
                scan(&e.path(), globs, depth - 1, out);
            }
        } else if globs.iter().any(|g| g.is_match(&e.file_name().to_string_lossy())) {
            out.push((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), e.path()));
        }
    }
}

struct Follow {
    pos: u64,
    /// Bytes after the last line break, waiting for the rest of the line.
    tail: Vec<u8>,
}

/// Keeps a position per file and returns what was added since the last call.
pub struct Tailer {
    source: Id,
    path: PathBuf,
    globs: Vec<Regex>,
    files: HashMap<PathBuf, Follow>,
    first: bool,
}

impl Tailer {
    pub fn new(source: Id, path: &str, pattern: &str) -> Self {
        Self {
            source,
            path: PathBuf::from(path.trim().trim_matches('"')),
            globs: glob(pattern),
            files: HashMap::new(),
            first: true,
        }
    }

    pub fn watching(&self) -> usize {
        self.files.len()
    }

    pub fn poll(&mut self) -> std::io::Result<Vec<LogLine>> {
        let meta = std::fs::metadata(&self.path)?;
        let mut found = vec![];
        if meta.is_dir() {
            scan(&self.path, &self.globs, 3, &mut found);
            found.sort_by_key(|f| std::cmp::Reverse(f.0));
            found.truncate(MAX_FILES);
        } else {
            found.push((SystemTime::now(), self.path.clone()));
        }
        let mut out = vec![];
        for (rank, (_, path)) in found.into_iter().enumerate() {
            // Backlog only from the newest file, otherwise a folder of old logs floods the view.
            let backlog = if !self.first {
                u64::MAX
            } else if rank == 0 {
                BACKLOG
            } else {
                0
            };
            let _ = self.read(&path, backlog, &mut out);
        }
        self.first = false;
        Ok(out)
    }

    fn read(&mut self, path: &Path, backlog: u64, out: &mut Vec<LogLine>) -> std::io::Result<()> {
        let mut file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        let is_new = !self.files.contains_key(path);
        let f = self
            .files
            .entry(path.to_owned())
            .or_insert_with(|| Follow { pos: len.saturating_sub(backlog), tail: vec![] });
        if len < f.pos {
            // Truncated or replaced: start over.
            f.pos = 0;
            f.tail.clear();
        }
        if len == f.pos {
            return Ok(());
        }
        let cut = is_new && f.pos > 0;
        file.seek(SeekFrom::Start(f.pos))?;
        let mut buf = std::mem::take(&mut f.tail);
        f.pos += file.take(MAX_READ).read_to_end(&mut buf)? as u64;
        let end = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        f.tail = buf.split_off(end);
        if f.tail.len() as u64 > MAX_READ {
            f.tail.clear();
        }
        let text = String::from_utf8_lossy(&buf);
        let origin = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let at = Local::now();
        // Skip the first partial line when we joined mid-file.
        for line in text.lines().skip(cut as usize).filter(|l| !l.trim().is_empty()) {
            let line = line.trim_start_matches('\u{feff}').trim_end();
            out.push(LogLine {
                source: self.source.clone(),
                origin: origin.clone(),
                at,
                level: level_of(line),
                text: line.to_owned(),
            });
        }
        Ok(())
    }
}

/// The line brings its own timestamp.
pub fn has_time(text: &str) -> bool {
    text.chars().take(12).filter(char::is_ascii_digit).count() >= 6
}

/// Turn rows, indexes into `lines` from old to new, around. Lines that were written together,
/// such as an exception and its stack trace, keep their own order.
pub fn newest_first<L: AsRef<LogLine>>(lines: &[L], rows: &[usize]) -> Vec<usize> {
    let goes_on = |a: &usize, b: &usize| {
        let (a, b) = (lines[*a].as_ref(), lines[*b].as_ref());
        !has_time(&b.text) && (a.at, &a.source, &a.origin) == (b.at, &b.source, &b.origin)
    };
    let of_one = |g: &[usize]| has_time(&lines[g[0]].as_ref().text);
    let mut out = Vec::with_capacity(rows.len());
    for g in rows.chunk_by(goes_on).rev() {
        if of_one(g) {
            out.extend(g);
        } else {
            // No times at all: every line stands for itself.
            out.extend(g.iter().rev());
        }
    }
    out
}

/// Follow a source until the returned future is dropped.
pub async fn follow(source: LogSource, on: impl Fn(LogEvent) + Send + Sync + 'static) {
    match source.kind {
        LogKind::Local { path, pattern } => {
            let mut t = Tailer::new(source.id.clone(), &path, &pattern);
            let mut last = None;
            loop {
                let (back, r) = match tokio::task::spawn_blocking(move || {
                    let r = t.poll();
                    (t, r)
                })
                .await
                {
                    Ok(v) => v,
                    Err(_) => return,
                };
                t = back;
                let state = match r {
                    Ok(lines) => {
                        if !lines.is_empty() {
                            on(LogEvent::Lines(lines));
                        }
                        match t.watching() {
                            0 => (false, "No matching files yet".to_owned()),
                            1 => (true, "1 file".to_owned()),
                            n => (true, format!("{n} files")),
                        }
                    }
                    Err(e) => (false, format!("Cannot read {path}: {e}")),
                };
                if last.as_ref() != Some(&state) {
                    let (ok, text) = state.clone();
                    on(LogEvent::Status { source: source.id.clone(), ok, text, mfa: false });
                    last = Some(state);
                }
                tokio::time::sleep(POLL).await;
            }
        }
        LogKind::CloudWatch { .. } => crate::cloudwatch::follow(source, on).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn follows_appends_new_files_and_truncation() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.log");
        std::fs::write(&a, "old\n").unwrap();
        std::fs::write(d.path().join("skip.dat"), "no\n").unwrap();
        let mut t = Tailer::new("s".into(), d.path().to_str().unwrap(), "*.log");
        let texts = |v: Vec<LogLine>| v.into_iter().map(|l| l.text).collect::<Vec<_>>();
        assert_eq!(texts(t.poll().unwrap()), ["old"]);

        let mut f = std::fs::OpenOptions::new().append(true).open(&a).unwrap();
        write!(f, "one\r\ntw").unwrap();
        assert_eq!(texts(t.poll().unwrap()), ["one"]);
        writeln!(f, "o").unwrap();
        std::fs::write(d.path().join("b.log"), "fresh\n").unwrap();
        let mut got = texts(t.poll().unwrap());
        got.sort();
        assert_eq!(got, ["fresh", "two"]);

        std::fs::write(&a, "x\n").unwrap();
        assert_eq!(texts(t.poll().unwrap()), ["x"]);
        assert!(texts(t.poll().unwrap()).is_empty());
    }

    #[test]
    fn new_lines_come_first_and_traces_stay_whole() {
        let at = Local::now();
        let line = |origin: &str, text: &str| {
            std::rc::Rc::new(LogLine {
                source: "s".into(),
                origin: origin.into(),
                at,
                level: Level::Info,
                text: text.into(),
            })
        };
        let first = |lines: &[std::rc::Rc<LogLine>]| {
            let rows: Vec<_> = (0..lines.len()).collect();
            newest_first(lines, &rows).iter().map(|i| lines[*i].text.clone()).collect::<Vec<_>>().join(" | ")
        };
        let (a, b) = ("2026-01-02 03:04:05 boom", "2026-01-02 03:04:06 fine");
        assert_eq!(
            first(&[line("a", a), line("a", "at X"), line("a", "at Y"), line("a", b)]),
            format!("{b} | {a} | at X | at Y")
        );
        assert_eq!(first(&[line("a", a), line("b", "one"), line("b", "two")]), format!("two | one | {a}"));
        assert_eq!(first(&[]), "");
    }

    #[test]
    fn marks_what_matters() {
        let seen = |t: &str| marks(t).into_iter().map(|(r, m)| (t[r].to_owned(), m)).collect::<Vec<_>>();
        let is = |t: &str, m: Mark| (t.to_owned(), m);
        assert_eq!(
            seen("2026-01-02 03:04:05.678 [ERROR] id=42 took 1.5 ms"),
            [
                is("2026-01-02 03:04:05.678", Mark::Time),
                is("ERROR", Mark::Level(Level::Error)),
                is("id", Mark::Key),
                is("42", Mark::Number),
                is("1.5", Mark::Number),
            ]
        );
        assert_eq!(seen("2026-01-02 03:04:05:678|a"), [is("2026-01-02 03:04:05:678", Mark::Time)]);
        assert_eq!(
            seen(r#"{"a \" b": "error 1", "n": null}"#),
            [
                is(r#""a \" b""#, Mark::Key),
                is(r#""error 1""#, Mark::Text),
                is("\"n\"", Mark::Key),
                is("null", Mark::Word),
            ]
        );
        assert_eq!(
            seen("--- Request ---\nPOST https://x.test/a?b=1\nContent-Type: text/plain"),
            [
                is("--- Request ---", Mark::Title),
                is("POST", Mark::Word),
                is("https://x.test/a?b=1", Mark::Link),
                is("Content-Type", Mark::Key),
            ]
        );
        assert!(seen("terror abc123 don't stop").is_empty());
    }

    #[test]
    fn levels_and_filters() {
        assert_eq!(level_of("2026-01-01 ERROR x"), Level::Error);
        assert_eq!(level_of("System.NullReferenceException: y"), Level::Error);
        assert_eq!(level_of("[WRN] warning: z"), Level::Warn);
        assert_eq!(level_of("terror"), Level::Info);
        let l = |t: &str| LogLine {
            source: "s".into(),
            origin: "o".into(),
            at: Local::now(),
            level: level_of(t),
            text: t.into(),
        };
        let f = Filter::new("pay -health", None);
        assert!(f.matches(&l("GET /Pay")) && !f.matches(&l("GET /pay health")));
        assert!(Filter::new(r"/id=\d+/", None).matches(&l("id=42")));
        assert!(!Filter::new("", Some(Level::Warn)).matches(&l("info only")));
    }
}
