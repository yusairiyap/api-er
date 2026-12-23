//! The language of CloudWatch Logs Insights: colours and suggestions for a query.

use crate::complete::{Hint, Offer};
use std::ops::Range;

/// What a stretch of a query is, for its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Command,
    Function,
    /// `by`, `as`, `like`…
    Word,
    Field,
    Text,
    Regex,
    Number,
    Comment,
}

const COMMANDS: [(&str, &str); 14] = [
    ("fields", "show these fields, or make new ones"),
    ("filter", "keep events that match"),
    ("stats", "count, sum or average, by group"),
    ("sort", "by a field, asc or desc"),
    ("limit", "at most this many"),
    ("parse", "take parts of a field into new ones"),
    ("display", "show only these in the result"),
    ("dedup", "one event for each value"),
    ("pattern", "group alike messages"),
    ("diff", "compare with the time before"),
    ("filterIndex", "scan only events with an indexed field"),
    ("unmask", "show masked data"),
    ("unnest", "one record for each item of a list"),
    ("anomaly", "find what is unusual, after pattern"),
];

const FIELDS: [(&str, &str); 11] = [
    ("@timestamp", "when it happened"),
    ("@message", "the whole event"),
    ("@logStream", "its log stream"),
    ("@log", "its log group"),
    ("@ingestionTime", "when it arrived"),
    ("@requestId", "Lambda"),
    ("@duration", "Lambda, ms"),
    ("@billedDuration", "Lambda, ms"),
    ("@type", "Lambda"),
    ("@maxMemoryUsed", "Lambda, bytes"),
    ("@memorySize", "Lambda, bytes"),
];

const FUNCTIONS: [(&str, &str); 45] = [
    ("count", "(*) or (field)"),
    ("count_distinct", "(field)"),
    ("sum", "(field)"),
    ("avg", "(field)"),
    ("min", "(field)"),
    ("max", "(field)"),
    ("pct", "(field, 95)"),
    ("stddev", "(field)"),
    ("earliest", "(field)"),
    ("latest", "(field)"),
    ("sortsFirst", "(field)"),
    ("sortsLast", "(field)"),
    ("bin", "(5m)"),
    ("datefloor", "(@timestamp, 1h)"),
    ("dateceil", "(@timestamp, 1h)"),
    ("fromMillis", "(field)"),
    ("toMillis", "(@timestamp)"),
    ("now", "()"),
    ("ispresent", "(field)"),
    ("isempty", "(field)"),
    ("isblank", "(field)"),
    ("coalesce", "(a, b…)"),
    ("strcontains", "(field, \"text\")"),
    ("strlen", "(field)"),
    ("concat", "(a, b…)"),
    ("replace", "(field, \"old\", \"new\")"),
    ("substr", "(field, from, length)"),
    ("tolower", "(field)"),
    ("toupper", "(field)"),
    ("trim", "(field)"),
    ("ltrim", "(field)"),
    ("rtrim", "(field)"),
    ("jsonParse", "(field)"),
    ("jsonStringify", "(field)"),
    ("abs", "(number)"),
    ("ceil", "(number)"),
    ("floor", "(number)"),
    ("greatest", "(a, b…)"),
    ("least", "(a, b…)"),
    ("log", "(number)"),
    ("sqrt", "(number)"),
    ("isValidIp", "(field)"),
    ("isValidIpv4", "(field)"),
    ("isValidIpv6", "(field)"),
    ("isIpInSubnet", "(field, \"10.0.0.0/8\")"),
];

const WORDS: [&str; 9] = ["by", "as", "like", "in", "and", "or", "not", "asc", "desc"];

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '@' | '.')
}

fn has(all: &[(&str, &str)], name: &str) -> bool {
    all.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
}

#[derive(Default)]
struct Scan {
    marks: Vec<(Range<usize>, Token)>,
    /// It ends inside a text, a pattern or a comment.
    inside: bool,
    /// A command comes next.
    start: bool,
    command: String,
    /// The last word or sign.
    last: String,
}

fn scan(text: &str) -> Scan {
    let mut s = Scan { start: true, ..Default::default() };
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let mut len = c.len_utf8();
        let mut mark = None;
        let new_line = text[..at].rsplit('\n').next().is_none_or(|l| l.trim().is_empty());
        match c {
            c if c.is_whitespace() => {
                at += len;
                continue;
            }
            '#' if new_line => {
                len = rest.find('\n').unwrap_or(rest.len());
                s.marks.push((at..at + len, Token::Comment));
                s.inside = at + len == text.len();
                at += len;
                continue;
            }
            '|' => {
                s.start = true;
                s.last = "|".into();
                at += len;
                continue;
            }
            '"' | '\'' | '`' | '/' => {
                let pattern = c == '/';
                if !pattern || matches!(s.last.as_str(), "like" | "=~") || s.command == "parse" {
                    let mut skip = false;
                    let end = rest[1..].find(|x| {
                        let done = !skip && x == c;
                        skip = !skip && x == '\\';
                        done
                    });
                    len = end.map_or(rest.len(), |e| e + 2);
                    s.inside = end.is_none();
                    mark = Some(match c {
                        '/' => Token::Regex,
                        '`' => Token::Field,
                        _ => Token::Text,
                    });
                }
            }
            c if c.is_ascii_digit() => {
                len = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '.').unwrap_or(rest.len());
                mark = Some(Token::Number);
            }
            c if in_name(c) => {
                len = rest.find(|c: char| !in_name(c)).unwrap_or(rest.len());
                let name = &rest[..len];
                let word = name.to_lowercase();
                mark = Some(if s.start && (has(&COMMANDS, name) || word == "source") {
                    s.command = word;
                    Token::Command
                } else if has(&FUNCTIONS, name) && rest[len..].trim_start().starts_with('(') {
                    Token::Function
                } else if WORDS.contains(&word.as_str()) {
                    Token::Word
                } else {
                    Token::Field
                });
            }
            '=' if rest.starts_with("=~") => len = 2,
            _ => {}
        }
        s.marks.extend(mark.map(|m| (at..at + len, m)));
        s.last = rest[..len].to_lowercase();
        s.start = false;
        at += len;
    }
    s
}

/// The parts of a query worth a colour, in order and never overlapping.
pub fn marks(text: &str) -> Vec<(Range<usize>, Token)> {
    scan(text).marks
}

/// What fits at the caret.
pub fn suggest(text: &str, cursor: usize) -> Option<Offer> {
    let (before, after) = text.split_at_checked(cursor)?;
    let from =
        before.rfind(|c| !in_name(c)).map_or(0, |i| i + before[i..].chars().next().map_or(0, char::len_utf8));
    let query = &before[from..];
    let s = scan(&before[..from]);
    if s.inside || query.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let hint = |label: &str, detail: &str, insert: String| Hint {
        label: label.into(),
        detail: detail.into(),
        note: String::new(),
        insert,
    };
    let mut all = vec![];
    if s.start {
        if query.is_empty() && s.last != "|" {
            return None;
        }
        all.extend(COMMANDS.iter().map(|(n, d)| hint(n, d, format!("{n} "))));
    } else {
        // Without a letter only where a field has to follow.
        let expects = matches!(s.last.as_str(), "," | "by" | "and" | "or" | "not" | "(")
            || (s.last == s.command
                && !matches!(s.command.as_str(), "limit" | "pattern" | "diff" | "anomaly"));
        if query.is_empty() && !expects {
            return None;
        }
        all.extend(FIELDS.iter().map(|(n, d)| hint(n, d, (*n).into())));
        // Names the query itself makes or uses.
        for (r, t) in marks(text) {
            let name = &text[r.clone()];
            let known = has(&FIELDS, name) || all.iter().any(|h| h.label == name);
            if t == Token::Field && r.start != from && !known {
                all.push(hint(name, "in this query", name.into()));
            }
        }
        all.extend(FUNCTIONS.iter().map(|(n, d)| hint(n, d, format!("{n}("))));
        if !query.is_empty() {
            all.extend(WORDS.iter().map(|w| hint(w, "", (*w).into())));
        }
    }
    let q = query.to_lowercase();
    let rank = |h: &Hint| {
        let l = h.label.to_lowercase();
        if l.starts_with(&q) || l.trim_start_matches('@').starts_with(&q) { 0 } else { 1 }
    };
    all.retain(|h| h.label.to_lowercase().contains(&q));
    all.sort_by_key(rank);
    // Written in full: Enter is for the next line then.
    if all.is_empty() || all.iter().any(|h| h.label == query) {
        return None;
    }
    let rest = after.len() - after.trim_start_matches(in_name).len();
    Some(Offer { range: from..cursor + rest, query: query.into(), hints: all })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_a_query() {
        let q = "fields @timestamp, a.b as x\n# note | x\n| filter @message like /ER\\/R/ and n/2 > 1.5\n| stats count(*) by bin(5m), 'it\\'s'";
        let seen: Vec<_> = marks(q).into_iter().map(|(r, t)| (&q[r], t)).collect();
        use Token::*;
        assert_eq!(
            seen,
            [
                ("fields", Command),
                ("@timestamp", Field),
                ("a.b", Field),
                ("as", Word),
                ("x", Field),
                ("# note | x", Comment),
                ("filter", Command),
                ("@message", Field),
                ("like", Word),
                ("/ER\\/R/", Regex),
                ("and", Word),
                ("n", Field),
                ("2", Number),
                ("1.5", Number),
                ("stats", Command),
                ("count", Function),
                ("by", Word),
                ("bin", Function),
                ("5m", Number),
                ("'it\\'s'", Text),
            ]
        );
        // Whatever is typed so far.
        for i in 0..q.len() {
            marks(&q[..i]);
            suggest(q, i);
        }
    }

    #[test]
    fn suggests_what_fits() {
        let at = |q: &str| {
            let cursor = q.find('^').unwrap();
            let q = q.replace('^', "");
            suggest(&q, cursor).map(|o| {
                let h = &o.hints[0];
                (h.label.clone(), format!("{}{}{}", &q[..o.range.start], h.insert, &q[o.range.end..]))
            })
        };
        let some = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        assert_eq!(at("fi^"), some("fields", "fields "));
        assert_eq!(at("fields @m | st^"), some("stats", "fields @m | stats "));
        assert_eq!(at("fields @me^ss"), some("@message", "fields @message"));
        assert_eq!(at("fields ^"), some("@timestamp", "fields @timestamp"));
        assert_eq!(at("fields a as price | sort pr^"), some("price", "fields a as price | sort price"));
        assert_eq!(at("stats cou^"), some("count", "stats count("));
        assert_eq!(at("fields @message^"), None);
        assert_eq!(at("filter @message like /ti^/"), None);
        assert_eq!(at("filter a = \"ti^"), None);
        assert_eq!(at("# ti^"), None);
        assert_eq!(at("limit 2^"), None);
        assert_eq!(at("limit ^"), None);
        assert_eq!(at("^"), None);
    }
}
