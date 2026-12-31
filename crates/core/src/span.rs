//! The time a Logs Insights query covers.

use chrono::{DateTime, Local, TimeZone as _};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Span {
    /// The last so many minutes, up to now.
    Last(u32),
    /// From one moment to another, in Unix seconds.
    Between(i64, i64),
}

impl Span {
    /// Start and end in Unix seconds.
    pub fn bounds(self, now: i64) -> (i64, i64) {
        match self {
            Self::Last(m) => (now - i64::from(m.max(1)) * 60, now),
            Self::Between(from, to) => (from, to.max(from + 1)),
        }
    }

    /// `Last 15 min`, or the two moments.
    pub fn label(self) -> String {
        match self {
            Self::Last(m) => format!("Last {}", amount(m.max(1))),
            Self::Between(from, to) => {
                let at =
                    |s: i64| -> DateTime<Local> { Local.timestamp_opt(s, 0).earliest().unwrap_or_default() };
                let (a, b) = (at(from), at(to));
                let end = if a.date_naive() == b.date_naive() { "%H:%M" } else { "%-d %b %H:%M" };
                format!("{} – {}", a.format("%-d %b %H:%M"), b.format(end))
            }
        }
    }
}

fn amount(minutes: u32) -> String {
    match minutes {
        m if m % 1440 == 0 => format!("{} d", m / 1440),
        m if m % 60 == 0 => format!("{} h", m / 60),
        m => format!("{m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn span_labels_and_bounds() {
        let labels = [15, 60, 90, 1440, 10080, 0].map(|m| Span::Last(m).label());
        assert_eq!(labels, ["Last 15 min", "Last 1 h", "Last 90 min", "Last 1 d", "Last 7 d", "Last 1 min"]);
        assert_eq!(Span::Last(2).bounds(1000), (880, 1000));
        assert_eq!(Span::Between(10, 20).bounds(1000), (10, 20));
        // An end before the start is still a range AWS takes.
        assert_eq!(Span::Between(20, 10).bounds(1000), (20, 21));
        assert!(Span::Between(0, 60).label().contains(" – "));
    }
}
