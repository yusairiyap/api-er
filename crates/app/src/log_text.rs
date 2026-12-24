//! Colours for logs: single lines in the logs view, and whole logs in a read-only editor.

use crate::theme::Skin;
use crate::ui::*;
use api_er_core::logs::{Level, Mark, marks};
use api_er_core::telnet::{Shown, named};
use gpui_kit::component::Theme;
use gpui_kit::component::input::{TextDecoration, TextDecorationCollection};
use std::cell::RefCell;
use std::ops::Range;

/// How much of a line is drawn: payloads can be huge, and opening it shows the rest.
pub const LINE: usize = 2000;
pub const DETAIL: usize = 64 * 1024;

/// Text further in than this stays plain, so huge logs open fast.
pub const COLOURED: usize = 256 * 1024;

/// The first `max` bytes, cut between letters.
pub fn head(text: &str, max: usize) -> &str {
    let mut to = text.len().min(max);
    while !text.is_char_boundary(to) {
        to -= 1;
    }
    &text[..to]
}

/// The same colours as code, so a body looks alike everywhere.
fn colours(text: &str, cx: &App) -> Vec<(Range<usize>, HighlightStyle)> {
    let k = skin(cx);
    let syntax = &Theme::global(cx).highlight_theme.style.syntax;
    let code = |name: &str| syntax.style(name).unwrap_or_default();
    let plain = |color: Hsla| HighlightStyle { color: Some(color), ..Default::default() };
    let bold = |color: Hsla| HighlightStyle { font_weight: Some(FontWeight::BOLD), ..plain(color) };
    marks(text)
        .into_iter()
        .map(|(range, m)| {
            let style = match m {
                Mark::Title => bold(k.accent),
                Mark::Time => plain(k.muted),
                Mark::Key => code("property"),
                Mark::Text => code("string"),
                Mark::Number => code("number"),
                Mark::Word => code("keyword"),
                Mark::Link => plain(k.accent),
                Mark::Level(Level::Error) => bold(k.bad),
                Mark::Level(Level::Warn) => bold(k.warn),
                Mark::Level(Level::Info) => bold(k.good),
                Mark::Level(Level::Debug) => bold(k.muted),
            };
            (range, style)
        })
        .collect()
}

/// Colours for text with the names of control bytes at `names`: those are blocks, so `ENQ` the byte
/// is no `ENQ` someone wrote.
pub fn with_names(text: &str, names: &[Range<usize>], cx: &App) -> Vec<(Range<usize>, HighlightStyle)> {
    let k = skin(cx);
    let (mut out, mut from, mut light) = (vec![], 0, false);
    let end = text.len()..text.len();
    for n in names.iter().chain([&end]) {
        let part = colours(&text[from..n.start], cx).into_iter();
        out.extend(part.map(|(r, s)| (r.start + from..r.end + from, s)));
        if !n.is_empty() {
            // Neighbours take turns, or they read as one.
            light = from == n.start && from > 0 && !light;
            out.push((
                n.clone(),
                HighlightStyle {
                    color: Some(k.accent),
                    background_color: Some(k.accent.opacity(if light { 0.1 } else { 0.2 })),
                    ..Default::default()
                },
            ));
        }
        from = n.end;
    }
    out
}

/// Text whose names of control characters sit on small rounded labels.
fn labelled(text: String, names: Vec<Range<usize>>, all: Highlights, cx: &App) -> (Div, TextLayout) {
    let text = StyledText::new(text).with_highlights(all);
    let layout = text.layout().clone();
    let (at, ground) = (layout.clone(), skin(cx).accent.opacity(0.16));
    let labels = canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let seen = window.content_mask().bounds;
            let high = at.line_height();
            for n in &names {
                let place = |i| at.position_for_index(i);
                let Some(from) = place(n.start) else { continue };
                if from.y > seen.bottom() {
                    break;
                }
                if from.x > seen.right() {
                    continue;
                }
                // A name can go on in the next row.
                let mut parts = vec![from..from];
                for i in n.start + 1..=n.end {
                    let Some(p) = place(i) else { continue };
                    let last = parts.last_mut().expect("starts with one");
                    if p.y == last.start.y {
                        last.end = p;
                    } else {
                        parts.push(p..p);
                    }
                }
                for p in parts.into_iter().filter(|p| p.end.x > p.start.x) {
                    // A little apart, or neighbours read as one.
                    let from = point(p.start.x + px(0.5), p.start.y + high * 0.12);
                    let to = point(p.end.x - px(0.5), p.start.y + high * 0.88);
                    window.paint_quad(fill(Bounds::from_corners(from, to), ground).corner_radii(px(4.)));
                }
            }
        },
    );
    (div().relative().child(labels.absolute().size_full()).child(text), layout)
}

type Highlights = Vec<(Range<usize>, HighlightStyle)>;

/// The flat ground of names is for editors. Elsewhere a label is behind them.
fn without_ground(mut all: Highlights, names: &[Range<usize>]) -> Highlights {
    for (r, style) in &mut all {
        if names.binary_search_by_key(&r.start, |n| n.start).is_ok() {
            style.background_color = None;
        }
    }
    all
}

/// What went over a telnet connection.
pub fn telnet(b: &[u8], cx: &App) -> Div {
    let (text, mut names) = named(b);
    let text = head(text.trim_end(), DETAIL).to_owned();
    names.retain(|r| r.end <= text.len());
    let colours = without_ground(with_names(&text, &names, cx), &names);
    labelled(text, names, colours, cx).0
}

/// A line of a log, coloured, of which the first `max` bytes are drawn. Over that come `hits`
/// and what is selected. `flat` puts it on one row, one byte for another, so places stay.
pub fn line(
    text: &str,
    max: usize,
    flat: bool,
    hits: Vec<(Range<usize>, HighlightStyle)>,
    selected: Option<Range<usize>>,
    cx: &App,
) -> (Div, TextLayout) {
    let raw = head(text, max);
    let s = Shown::of(raw);
    let there = |r: Range<usize>| s.there(r.start.min(raw.len()))..s.there(r.end.min(raw.len()));
    let hits: Vec<_> = hits.into_iter().map(|(r, h)| (there(r), h)).collect();
    let selected = selected.map(there);
    let text = s.text.as_str();
    let color = Theme::global(cx).selection;
    let style = HighlightStyle { background_color: Some(color), ..Default::default() };
    let all = combine_highlights(without_ground(with_names(text, &s.names, cx), &s.names), hits);
    let all: Vec<_> = combine_highlights(all, selected.map(|r| (r, style))).collect();
    let text = if flat { text.replace(['\n', '\r'], " ") } else { text.to_owned() };
    labelled(text, s.names, all, cx)
}

/// A full log to read and copy from.
pub struct LogText {
    ed: Entity<EditorState>,
    marks: TextDecorationCollection,
    /// Where the names of control characters are.
    names: Rc<RefCell<Vec<Range<usize>>>>,
    /// A new look has new colours.
    _sub: Subscription,
}

fn paint(ed: &Entity<EditorState>, marks: &TextDecorationCollection, names: &[Range<usize>], cx: &mut App) {
    let text = ed.read(cx).value();
    let text = head(&text, COLOURED);
    let names = &names[..names.partition_point(|r| r.end <= text.len())];
    let new = with_names(text, names, cx);
    marks.set(new.into_iter().map(|(r, s)| TextDecoration::new(r, s)).collect(), cx);
}

impl LogText {
    pub fn new(text: &str, window: &mut Window, cx: &mut App) -> Self {
        let ed = editor(text, "text", window, cx);
        let marks = ed.update(cx, |e, cx| e.create_decorations_collection(vec![], cx));
        paint(&ed, &marks, &[], cx);
        let names = Rc::<RefCell<Vec<_>>>::default();
        let (weak, m, n) = (ed.downgrade(), marks.clone(), names.clone());
        let _sub = cx.observe_global::<Skin>(move |cx| {
            if let Some(ed) = weak.upgrade() {
                paint(&ed, &m, &n.borrow(), cx);
            }
        });
        Self { ed, marks, names, _sub }
    }

    /// One line of a log, with its control characters by name.
    pub fn line(text: &str, window: &mut Window, cx: &mut App) -> Self {
        let s = Shown::of(text);
        let v = Self::new("", window, cx);
        v.names.replace(s.names);
        v.ed.update(cx, |e, cx| e.set_value(s.text, window, cx));
        paint(&v.ed, &v.marks, &v.names.borrow(), cx);
        v
    }

    pub fn set(&self, text: String, window: &mut Window, cx: &mut App) {
        self.names.borrow_mut().clear();
        self.ed.update(cx, |e, cx| e.set_value(text, window, cx));
        paint(&self.ed, &self.marks, &[], cx);
    }

    pub fn text(&self, cx: &App) -> String {
        self.ed.read(cx).value().to_string()
    }

    pub fn view(&self, cx: &App) -> Div {
        let text = area(&self.ed).readonly(true).bordered(false).h(relative(1.));
        crate::zoom::zooms(div().size_full().child(text), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{LogText, colours, line as drawn};
    use crate::theme::skin;
    use gpui_kit::{AppContext as _, TestAppContext};

    #[gpui_kit::test]
    fn an_error_stands_out(cx: &mut TestAppContext) {
        let w = crate::window_tests::open("logs", cx);
        cx.update_window(w, |_, window, cx| {
            let line = "2026-01-02 03:04:05 ERROR took 12 ms {\"id\": 7}";
            let all = colours(line, cx);
            let of = |word: &str| {
                let at = line.find(word).unwrap();
                all.iter().find(|(r, _)| r.start == at).and_then(|(_, s)| s.color)
            };
            assert_eq!(of("ERROR"), Some(skin(cx).bad));
            assert!(of("\"id\"").is_some() && of("7}").is_some());
            assert_ne!(of("\"id\""), of("7}"));
            // Cut in the middle of a letter.
            drawn("é", 1, true, vec![], Some(0..2), cx);
            let log = LogText::new(line, window, cx);
            assert_eq!(log.text(cx), line);
        })
        .unwrap();
    }
}
