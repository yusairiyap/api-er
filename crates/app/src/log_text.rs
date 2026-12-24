//! Colours for logs: single lines in the logs view, and whole logs in a read-only editor.

use crate::theme::Skin;
use crate::ui::*;
use api_er_core::logs::{Level, Mark, marks};
use api_er_core::telnet::named;
use gpui_kit::component::Theme;
use gpui_kit::component::input::{TextDecoration, TextDecorationCollection};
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
                    color: Some(k.well),
                    background_color: Some(k.muted.opacity(if light { 0.7 } else { 1. })),
                    ..Default::default()
                },
            ));
        }
        from = n.end;
    }
    out
}

/// What went over a telnet connection.
pub fn telnet(b: &[u8], cx: &App) -> StyledText {
    let (text, mut names) = named(b);
    let text = head(text.trim_end(), DETAIL).to_owned();
    names.retain(|r| r.end <= text.len());
    let colours = with_names(&text, &names, cx);
    StyledText::new(text).with_highlights(colours)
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
) -> StyledText {
    let text = head(text, max);
    let selected = selected.map(|r| r.start.min(text.len())..r.end.min(text.len()));
    let color = Theme::global(cx).selection;
    let style = HighlightStyle { background_color: Some(color), ..Default::default() };
    let all = combine_highlights(colours(text, cx), hits);
    let all: Vec<_> = combine_highlights(all, selected.map(|r| (r, style))).collect();
    let text = if flat { text.replace(['\n', '\r'], " ") } else { text.to_owned() };
    StyledText::new(text).with_highlights(all)
}

/// A full log to read and copy from.
pub struct LogText {
    ed: Entity<EditorState>,
    marks: TextDecorationCollection,
    /// A new look has new colours.
    _sub: Subscription,
}

fn paint(ed: &Entity<EditorState>, marks: &TextDecorationCollection, cx: &mut App) {
    let text = ed.read(cx).value();
    let new = colours(head(&text, COLOURED), cx);
    marks.set(new.into_iter().map(|(r, s)| TextDecoration::new(r, s)).collect(), cx);
}

impl LogText {
    pub fn new(text: &str, window: &mut Window, cx: &mut App) -> Self {
        let ed = editor(text, "text", window, cx);
        let marks = ed.update(cx, |e, cx| e.create_decorations_collection(vec![], cx));
        paint(&ed, &marks, cx);
        let (weak, m) = (ed.downgrade(), marks.clone());
        let _sub = cx.observe_global::<Skin>(move |cx| {
            if let Some(ed) = weak.upgrade() {
                paint(&ed, &m, cx);
            }
        });
        Self { ed, marks, _sub }
    }

    pub fn set(&self, text: String, window: &mut Window, cx: &mut App) {
        self.ed.update(cx, |e, cx| e.set_value(text, window, cx));
        paint(&self.ed, &self.marks, cx);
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
