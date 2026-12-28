//! Follow log files as they grow, across a folder and through rotation.

use crate::columns::LogColumn;
use crate::span::Span;
use crate::{Id, LogKind, LogSource};
use chrono::{DateTime, Local, NaiveDate, TimeDelta};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, SystemTime};
use tokio::sync::watch;

const POLL: Duration = Duration::from_millis(350);
/// How much existing content to show when a file is first opened.
const BACKLOG: u64 = 32 * 1024;
const MAX_READ: u64 = 4 << 20;
const MAX_FILES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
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
        /// It is still getting there: connecting or searching.
        busy: bool,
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

/// What makes a line an error, unless someone says otherwise. `*` stands for the rest of a word.
pub const ERROR_WORDS: &str = "error, err, fatal, critical, fail, failed, failure, *exception";
/// The same for a warning.
pub const WARN_WORDS: &str = "warn, warning, wrn";

struct Words {
    error: Regex,
    warn: Regex,
    /// Everything that gets a colour.
    marks: Regex,
}

static WORDS: LazyLock<RwLock<Arc<Words>>> = LazyLock::new(|| RwLock::new(Arc::new(Words::new("", ""))));

fn words() -> Arc<Words> {
    WORDS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Choose the words, split by commas. Nothing means the usual ones.
pub fn set_level_words(error: &str, warn: &str) {
    let new = Arc::new(Words::new(error, warn));
    *WORDS.write().unwrap_or_else(|e| e.into_inner()) = new;
}

/// Finds any of the words, each as a whole one.
fn any_of(list: &str, usual: &str) -> String {
    let list = if list.split(',').all(|w| w.trim().is_empty()) { usual } else { list };
    let one = |w: &str| {
        let body = w.split('*').map(regex::escape).collect::<Vec<_>>().join(r"[\w.]*");
        // A word ends where letters do. One that ends in a sign, such as `:02`, ends itself.
        let edge = |c: Option<char>| {
            if c.is_some_and(|c| c == '*' || c == '_' || c.is_alphanumeric()) { r"\b" } else { "" }
        };
        format!("{}{body}{}", edge(w.chars().next()), edge(w.chars().last()))
    };
    let all: Vec<_> = list.split(',').map(str::trim).filter(|w| !w.is_empty()).map(one).collect();
    format!("(?i:{})", all.join("|"))
}

const KINDS: [&str; 14] = [
    "title", "time", "link", "json", "text", "error", "warn", "info", "debug", "name", "header", "word",
    "id", "number",
];

impl Words {
    fn new(error: &str, warn: &str) -> Self {
        let (error, warn) = (any_of(error, ERROR_WORDS), any_of(warn, WARN_WORDS));
        let parts: [&str; 14] = [
            r"^(?:===|---) .+ (?:===|---)$",
            r"\b(?:\d{4}[-/]\d\d[-/]\d\d[T ])?\d\d:\d\d:\d\d(?:[.,:]\d+)?(?:Z\b| ?[+-]\d\d:?\d\d\b)?",
            r#"\bhttps?://[^\s"'<>]+"#,
            r#""(?:[^"\\\n]|\\.)*"\s*:"#,
            r#""(?:[^"\\\n]|\\.)*""#,
            &error,
            &warn,
            r"\b(?:(?i:info|information)|INF|PASS)\b",
            r"\b(?i:debug|dbg|trace|verbose)\b",
            r"\b[A-Za-z_][\w.@-]*=",
            r"^[A-Za-z][\w-]*:(?:\s|$)",
            r"\b(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS|true|false|null)\b",
            r"\b[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\b",
            r"\b\d+(?:\.\d+)*\b",
        ];
        let all: Vec<_> = KINDS.iter().zip(parts).map(|(n, r)| format!("(?P<{n}>{r})")).collect();
        // So many words that no pattern takes them all leave the usual ones.
        let build = |p: &str| Regex::new(p).ok();
        match (build(&error), build(&warn), build(&format!("(?m){}", all.join("|")))) {
            (Some(error), Some(warn), Some(marks)) => Self { error, warn, marks },
            _ => Self::new("", ""),
        }
    }
}

/// The parts of a log worth a colour, in order and never overlapping.
pub fn marks(text: &str) -> Vec<(Range<usize>, Mark)> {
    const MARKS: [Mark; 14] = [
        Mark::Title,
        Mark::Time,
        Mark::Link,
        Mark::Key,
        Mark::Text,
        Mark::Level(Level::Error),
        Mark::Level(Level::Warn),
        Mark::Level(Level::Info),
        Mark::Level(Level::Debug),
        Mark::Key,
        Mark::Key,
        Mark::Word,
        Mark::Number,
        Mark::Number,
    ];
    words()
        .marks
        .captures_iter(text)
        .filter_map(|c| {
            let (kind, m) = KINDS.iter().zip(MARKS).find_map(|(n, k)| c.name(n).map(|m| (k, m)))?;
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
    static DEBUG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(debug|trace|verbose)\b").unwrap());
    // The level is near the start; scanning whole payloads would mislabel them.
    let mut end = text.len().min(160);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let (w, head) = (words(), &text[..end]);
    if w.error.is_match(head) {
        Level::Error
    } else if w.warn.is_match(head) {
        Level::Warn
    } else if DEBUG.is_match(head) {
        Level::Debug
    } else {
        Level::Info
    }
}

/// What a filter does with the lines it finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Use {
    /// Show only those.
    Keep,
    Hide,
    /// Show all, and mark it.
    Mark,
}

/// One thing to look for, in any letter case.
#[derive(Clone, Debug)]
pub struct Term {
    /// As it was typed, without the `-`.
    pub text: String,
    pub how: Use,
    pub on: bool,
    /// Which of the chart colours it has, if someone chose one.
    pub hue: Option<usize>,
    /// A colour of its own as `0xrrggbb`, instead of one of those.
    pub rgb: Option<u32>,
    find: Regex,
}

impl Term {
    /// A plain text, whatever signs are in it.
    pub fn plain(text: &str, how: Use) -> Option<Self> {
        let find = RegexBuilder::new(&regex::escape(text)).case_insensitive(true).build().ok()?;
        (!text.is_empty()).then(|| Self { text: text.into(), how, on: true, hue: None, rgb: None, find })
    }

    fn pattern(text: &str, how: Use) -> Option<Self> {
        let p = text.strip_prefix('/')?.strip_suffix('/').filter(|p| !p.is_empty())?;
        let find = RegexBuilder::new(p).case_insensitive(true).build().ok()?;
        Some(Self { text: text.into(), how, on: true, hue: None, rgb: None, find })
    }

    /// The first place in a text.
    pub fn place(&self, text: &str) -> Option<Range<usize>> {
        self.find.find(text).map(|m| m.range())
    }

    /// What someone typed, spaces and all: one text to find as it is, or a `/pattern/`.
    pub fn typed(text: &str, how: Use) -> Option<Self> {
        let t = text.trim();
        Self::pattern(t, how).or_else(|| Self::plain(t, how))
    }
}
/// A [`Term`] as it is saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chip {
    pub text: String,
    pub how: Use,
    pub on: bool,
    #[serde(default)]
    pub pattern: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hue: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rgb: Option<u32>,
}

impl From<&Term> for Chip {
    fn from(t: &Term) -> Self {
        let pattern = t.find.as_str() != regex::escape(&t.text);
        Self { text: t.text.clone(), how: t.how, on: t.on, pattern, hue: t.hue, rgb: t.rgb }
    }
}

impl Chip {
    pub fn term(&self) -> Option<Term> {
        let make = if self.pattern { Term::pattern } else { Term::plain };
        make(&self.text, self.how).map(|t| Term { on: self.on, hue: self.hue, rgb: self.rgb, ..t })
    }
}

/// Puts the term at `from` before the one now at `before`, to do `how` there. A colour nobody chose
/// went by the place, so it is kept first.
pub fn move_term(terms: &mut Vec<Term>, from: usize, before: usize, how: Use) {
    if from >= terms.len() || before > terms.len() {
        return;
    }
    for (i, t) in terms.iter_mut().enumerate() {
        t.hue.get_or_insert(i);
    }
    let mut t = terms.remove(from);
    t.how = how;
    terms.insert(if before > from { before - 1 } else { before }, t);
}

/// How someone left the logs of a request: it is there again the next time.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// The logs that are switched off.
    pub off: Vec<Id>,
    pub chips: Vec<Chip>,
    pub any: bool,
    /// Only lines of this level.
    #[serde(alias = "min")]
    pub level: Option<Level>,
    /// A column for each log.
    pub split: bool,
    /// What is typed next hides lines.
    pub hide: bool,
    /// The time the query logs cover, instead of what each of them says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    /// The columns of the table, and whether it is shown instead of the lines.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<LogColumn>,
    pub table: bool,
}

/// Which lines to show, and what to mark in them.
#[derive(Clone, Default)]
pub struct Filter {
    pub terms: Vec<Term>,
    /// One of those to keep is enough. Otherwise a line needs all of them.
    pub any: bool,
    /// Every line needs this too, whatever the others say.
    pub must: Option<Term>,
    /// Only lines of this level.
    pub level: Option<Level>,
}

impl Filter {
    pub const MUST: usize = usize::MAX;

    pub fn matches(&self, l: &LogLine) -> bool {
        if self.level.is_some_and(|only| l.level != only) {
            return false;
        }
        let of = |how| self.terms.iter().filter(move |t| t.on && t.how == how);
        let finds = |t: &Term| t.find.is_match(&l.text);
        if of(Use::Hide).any(finds) || self.must.as_ref().is_some_and(|t| !finds(t)) {
            return false;
        }
        let mut keep = of(Use::Keep).peekable();
        if self.any && keep.peek().is_some() { keep.any(finds) } else { keep.all(finds) }
    }

    /// Where the terms are in a text, with the number of each. In order and never overlapping:
    /// the earlier term wins. The one every line needs has the number [`Filter::MUST`].
    pub fn hits(&self, text: &str) -> Vec<(Range<usize>, usize)> {
        let mut out: Vec<(Range<usize>, usize)> = vec![];
        let marked = self.terms.iter().enumerate().filter(|(_, t)| t.on && t.how != Use::Hide);
        for (i, t) in self.must.iter().map(|t| (Self::MUST, t)).chain(marked) {
            for m in t.find.find_iter(text).filter(|m| !m.is_empty()) {
                if !out.iter().any(|(r, _)| r.start < m.end() && m.start() < r.end) {
                    out.push((m.range(), i));
                }
            }
        }
        out.sort_by_key(|(r, _)| r.start);
        out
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

/// The time a line says it was written, told as `at` tells time. It may be written in another time
/// zone, so whole quarters of an hour between the two are the zone's. `None` when the line starts
/// with no date and time, or with one that is nowhere near.
fn written_time(text: &str, at: DateTime<Local>) -> Option<DateTime<Local>> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\W{0,3}(\d{4})[-/](\d\d)[-/](\d\d)[T ](\d\d):(\d\d):(\d\d)(?:[.,:](\d{1,9}))?").unwrap()
    });
    let c = RE.captures(text)?;
    let n = |i: usize| c[i].parse::<u32>().ok();
    let day = NaiveDate::from_ymd_opt(c[1].parse().ok()?, n(2)?, n(3)?)?;
    // `.5` is half a second.
    let part = c.get(7).map_or(Some(0), |m| format!("{:0<9}", m.as_str()).parse().ok())?;
    let said = day.and_hms_nano_opt(n(4)?, n(5)?, n(6)?, part)?;
    let apart = at.naive_local() - said;
    const QUARTER: i64 = 15 * 60;
    let zone = TimeDelta::seconds((apart.num_seconds() as f64 / QUARTER as f64).round() as i64 * QUARTER);
    let near = (apart - zone).abs() <= TimeDelta::minutes(5) && zone.abs() <= TimeDelta::hours(14);
    near.then(|| at - (apart - zone))
}

/// Orders lines by when they say they were written. A collector stamps them when it gets to them,
/// which can be out of order. `lines` come sorted by that stamp. What goes on below a line, such as a
/// stack trace, stays with it.
pub fn use_written_times(lines: &mut [LogLine]) {
    // For each log stream: the stamp of the last line with a time, and the time it says.
    let mut last: HashMap<(Id, String), (DateTime<Local>, DateTime<Local>)> = HashMap::new();
    for l in lines.iter_mut() {
        let stream = (l.source.clone(), l.origin.clone());
        match written_time(&l.text, l.at) {
            Some(said) => {
                last.insert(stream, (l.at, said));
                l.at = said;
            }
            None if !has_time(&l.text) => {
                if let Some((stamp, said)) = last.get(&stream)
                    && *stamp == l.at
                {
                    l.at = *said;
                }
            }
            None => {}
        }
    }
    lines.sort_by_key(|l| l.at);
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

/// How often to look for new lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Every {
    /// Files at once, CloudWatch every few seconds, a query every half minute.
    #[default]
    Usual,
    Seconds(u32),
    /// Only when someone asks.
    Hand,
}

/// Shared with every source that is followed. A change of it, whatever it is, makes them look now.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pace {
    pub every: Every,
    /// Counts how often someone asked.
    pub asked: u64,
    /// The time queries cover, instead of their own.
    pub span: Option<Span>,
}

/// Until the next look: after `every`, or `usual`, but not sooner than `least`. At once when asked,
/// also when that was while looking.
pub async fn rest(pace: &mut watch::Receiver<Pace>, usual: Duration, least: Duration) {
    let time = match pace.borrow().every {
        Every::Usual => Some(usual),
        Every::Seconds(s) => Some(Duration::from_secs(s.max(1).into()).max(least)),
        Every::Hand => None,
    };
    let pause = async {
        match time {
            Some(t) => tokio::time::sleep(t).await,
            None => std::future::pending().await,
        }
    };
    let asked = async {
        // Whoever could ask is gone.
        if pace.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        _ = pause => {}
        _ = asked => {}
    }
}

/// Let go of the oldest lines once there are more than `most`, oldest first in `lines`. The logs
/// with the most lines give theirs up first, so a busy one never pushes out a quiet one. Those in
/// `asked` hold what a query found: they have room of their own, as big. Says whether any went.
pub fn trim<L: std::borrow::Borrow<LogLine>>(lines: &mut Vec<L>, most: usize, asked: &[Id]) -> bool {
    if lines.len() <= most {
        return false;
    }
    let mut count: HashMap<Id, usize> = HashMap::new();
    for l in lines.iter() {
        let source = &l.borrow().source;
        match count.get_mut(source) {
            Some(n) => *n += 1,
            None => drop(count.insert(source.clone(), 1)),
        }
    }
    // Share it evenly. What a quiet log leaves over is for the others.
    let mut sizes: Vec<usize> = count.iter().filter(|(s, _)| !asked.contains(s)).map(|(_, n)| *n).collect();
    sizes.sort_unstable();
    let (mut room, mut left, mut share) = (most, sizes.len(), most);
    for n in sizes {
        share = room / left;
        if n > share {
            break;
        }
        (room, left, share) = (room - n, left - 1, most);
    }
    for (source, n) in &mut count {
        *n = n.saturating_sub(if asked.contains(source) { most } else { share });
    }
    let before = lines.len();
    lines.retain(|l| match count.get_mut(&l.borrow().source) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    });
    lines.len() < before
}

/// Follow a source until the returned future is dropped.
pub async fn follow(
    source: LogSource,
    mut pace: watch::Receiver<Pace>,
    on: impl Fn(LogEvent) + Send + Sync + 'static,
) {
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
                    on(LogEvent::Status { source: source.id.clone(), ok, text, mfa: false, busy: false });
                    last = Some(state);
                }
                rest(&mut pace, POLL, POLL).await;
            }
        }
        LogKind::CloudWatch { .. } => crate::cloudwatch::follow(source, pace, on).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_of_ones_own_make_a_level() {
        // With the usual ones, so tests beside this one see no difference.
        set_level_words(&format!("{ERROR_WORDS}, declined, code:99"), "");
        assert_eq!(level_of("payment Declined"), Level::Error);
        assert_eq!(level_of("got code:99 back"), Level::Error);
        assert_eq!(level_of("undeclined"), Level::Info);
        let text = "was declined";
        assert!(
            marks(text)
                .iter()
                .any(|(r, m)| &text[r.clone()] == "declined" && *m == Mark::Level(Level::Error))
        );
        set_level_words(" , ", "");
        assert_eq!(level_of("payment declined"), Level::Info);
    }

    #[test]
    fn lines_go_by_the_time_they_say() {
        let day = NaiveDate::from_ymd_opt(2026, 3, 4).unwrap().and_hms_opt(13, 9, 6).unwrap();
        let stamp = day.and_local_timezone(Local).unwrap();
        let line = |text: &str, late: i64| LogLine {
            source: "s".into(),
            origin: "o".into(),
            at: stamp + TimeDelta::seconds(late),
            level: Level::Info,
            text: text.into(),
        };
        // Stamped in another order than written, and written eight hours ahead.
        let mut lines = vec![
            line("2026/03/04 21:09:05:325 third", 0),
            line("2026/03/04 21:09:04:924 first", 1),
            line("   at Some.Stack()", 1),
            line("2026/03/04 21:09:05:246 second", 2),
            line("2001/01/01 00:07:30 a date it only talks about", 3),
        ];
        use_written_times(&mut lines);
        let order: Vec<_> = lines.iter().map(|l| l.text.split_whitespace().last().unwrap()).collect();
        assert_eq!(order, ["first", "Some.Stack()", "second", "third", "about"]);
        assert_eq!(lines[0].at, stamp - TimeDelta::milliseconds(1076));
    }

    #[test]
    fn a_moved_chip_keeps_its_colour() {
        let of = |t: &str| Term::plain(t, Use::Keep).unwrap();
        let mut terms = vec![of("a"), of("b"), of("c")];
        move_term(&mut terms, 0, 3, Use::Mark);
        let now: Vec<_> = terms.iter().map(|t| (t.text.as_str(), t.how, t.hue)).collect();
        assert_eq!(now, [("b", Use::Keep, Some(1)), ("c", Use::Keep, Some(2)), ("a", Use::Mark, Some(0))]);
        move_term(&mut terms, 2, 0, Use::Keep);
        assert_eq!(terms.iter().map(|t| t.text.as_str()).collect::<String>(), "abc");
        move_term(&mut terms, 7, 0, Use::Hide);
        move_term(&mut terms, 0, 7, Use::Hide);
        assert_eq!((terms.len(), terms[0].how), (3, Use::Keep));
    }

    #[test]
    fn chip_colours_are_kept() {
        let mut t = Term::plain("x", Use::Mark).unwrap();
        t.rgb = Some(0x12a5a5);
        let chip = Chip::from(&t);
        let back: Chip = serde_json::from_str(&serde_json::to_string(&chip).unwrap()).unwrap();
        assert_eq!(back.term().unwrap().rgb, Some(0x12a5a5));
        let old: Chip = serde_json::from_str(r#"{"text":"x","how":"mark","on":true}"#).unwrap();
        assert_eq!((old.rgb, old.hue), (None, None));
        let look: Look = serde_json::from_str("{}").unwrap();
        assert_eq!(look.span, None);
    }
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
    fn a_busy_log_does_not_push_out_a_quiet_one() {
        let line = |source: &str, n: usize| LogLine {
            source: source.into(),
            origin: String::new(),
            at: Local::now(),
            level: Level::Info,
            text: n.to_string(),
        };
        let many = |source: &str, n: usize| (0..n).map(|i| line(source, i)).collect::<Vec<_>>();
        let left = |all: Vec<Vec<LogLine>>, most: usize, asked: &[Id]| {
            let mut all: Vec<_> = all.into_iter().flatten().collect();
            let went = trim(&mut all, most, asked);
            let of = |s: &str| {
                let mut of = all.iter().filter(|l| l.source == s);
                let first = of.next().map_or(String::new(), |l| l.text.clone());
                (usize::from(!first.is_empty()) + of.count(), first)
            };
            (went, of("a"), of("b"), of("c"))
        };
        let is = |n: usize, first: &str| (n, first.to_owned());
        // The quiet one is the oldest, and stays whole. The others share what is left.
        let all = || vec![many("a", 10), many("b", 100), many("c", 60)];
        assert_eq!(left(all(), 100, &[]), (true, is(10, "0"), is(45, "55"), is(45, "15")));
        assert_eq!(left(all(), 170, &[]), (false, is(10, "0"), is(100, "0"), is(60, "0")));
        // What a query found does not count.
        assert_eq!(left(all(), 100, &["c".into()]), (true, is(10, "0"), is(90, "10"), is(60, "0")));
        assert_eq!(left(vec![many("a", 30)], 20, &[]).1, is(20, "10"));
        assert_eq!(left(vec![many("a", 30)], 20, &["a".into()]).1, is(20, "10"));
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

    #[tokio::test(start_paused = true)]
    async fn looks_when_it_is_time_or_asked() {
        let (tx, mut rx) = watch::channel(Pace::default());
        let s = Duration::from_secs;
        let start = tokio::time::Instant::now();
        rest(&mut rx, s(3), s(3)).await;
        assert_eq!(start.elapsed().as_secs(), 3);
        // Asked while it was still looking: no rest at all.
        tx.send_modify(|p| p.asked += 1);
        rest(&mut rx, s(3), s(3)).await;
        assert_eq!(start.elapsed().as_secs(), 3);
        tx.send_modify(|p| p.every = Every::Seconds(10));
        rest(&mut rx, s(3), s(3)).await;
        rest(&mut rx, s(3), s(3)).await;
        assert_eq!(start.elapsed().as_secs(), 13);
        // A query costs money, so it has a least.
        rest(&mut rx, s(30), s(30)).await;
        assert_eq!(start.elapsed().as_secs(), 43);
        tx.send_modify(|p| p.every = Every::Hand);
        rest(&mut rx, s(3), s(3)).await;
        let hand = tokio::time::timeout(s(3600), rest(&mut rx, s(3), s(3))).await;
        assert!(hand.is_err(), "nobody asked");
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
        // A `-` in front hides, here only.
        let f = |all: &[&str]| {
            let one = |t: &&str| match t.strip_prefix('-') {
                Some(t) => Term::typed(t, Use::Hide),
                None => Term::typed(t, Use::Keep),
            };
            Filter { terms: all.iter().filter_map(one).collect(), ..Default::default() }
        };
        let quiet = f(&["pay", "-health"]);
        assert!(quiet.matches(&l("GET /Pay")) && !quiet.matches(&l("GET /pay health")));
        assert!(f(&[r"/id=\d+/"]).matches(&l("id=42")) && !f(&[r"/id=\d+/"]).matches(&l("id=x")));
        let warnings = Filter { level: Some(Level::Warn), ..Default::default() };
        assert!(!warnings.matches(&l("info only")) && !warnings.matches(&l("an error")));
        assert!(warnings.matches(&l("a warning")));
        // Filters saved before keep their level.
        let old: Look = serde_json::from_str(r#"{"min":"warn"}"#).unwrap();
        assert_eq!(old.level, Some(Level::Warn));
        // Spaces and quotes are part of it, those around it are not.
        assert!(f(&[" a  b "]).matches(&l("x A  b")) && !f(&["a  b"]).matches(&l("a b")));
        assert!(f(&["\"id\": 7"]).matches(&l("{\"id\": 7}")) && !f(&["a b"]).matches(&l("b a")));
        assert!(f(&["/api/pay"]).matches(&l("GET /api/pay")) && f(&["/a b$/"]).matches(&l("xa b")));
        assert!(f(&["  "]).terms.is_empty());
        let any = Filter { any: true, ..f(&["one", "two", "-no"]) };
        assert!(any.matches(&l("two")) && !any.matches(&l("two no")) && !any.matches(&l("three")));
        assert!(Filter { any: true, ..f(&["-no"]) }.matches(&l("three")));
        // And one that all lines need.
        let must = Filter { must: Term::plain("id-7", Use::Keep), any: true, ..f(&["one", "two"]) };
        assert!(must.matches(&l("two id-7")) && !must.matches(&l("two")) && !must.matches(&l("id-7")));
        assert_eq!(must.hits("two id-7"), [(0..3, 1), (4..8, Filter::MUST)]);
        // Only marked: every line stays.
        let mut m = f(&["one", "twone"]);
        m.terms.iter_mut().for_each(|t| t.how = Use::Mark);
        assert!(m.matches(&l("three")));
        assert_eq!(m.hits("One twone ONE"), [(0..3, 0), (6..9, 0), (10..13, 0)]);
        m.terms[0].on = false;
        assert_eq!(m.hits("One twone"), [(4..9, 1)]);
    }
}
