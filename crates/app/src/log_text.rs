//! Colours for logs: single lines in the logs view, and whole logs in a read-only editor.

use crate::theme::Skin;
use crate::ui::*;
use api_er_core::logs::{Level, Mark, marks};
use gpui_kit::component::Theme;
use gpui_kit::component::input::{TextDecoration, TextDecorationCollection};
use std::ops::Range;

/// Text further in than this stays plain, so huge logs open fast.
const COLOURED: usize = 256 * 1024;

/// The first `max` bytes, cut between letters.
fn head(text: &str, max: usize) -> &str {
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

/// A piece of a log, coloured. Only the first `max` bytes are drawn.
pub fn coloured(text: &str, max: usize, cx: &App) -> StyledText {
    let text = head(text, max);
    StyledText::new(text.to_owned()).with_highlights(colours(text, cx))
}

/// The same on one line, for lists.
pub fn coloured_row(text: &str, max: usize, cx: &App) -> StyledText {
    let text = head(text, max);
    // One byte for another, so the colours stay in place.
    StyledText::new(text.replace(['\n', '\r'], " ")).with_highlights(colours(text, cx))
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

    pub fn view(&self) -> Editor {
        Editor::new(&self.ed).readonly(true).h(relative(1.))
    }
}

#[cfg(test)]
mod tests {
    use super::{LogText, coloured, colours};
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
            coloured("é", 1, cx);
            let log = LogText::new(line, window, cx);
            assert_eq!(log.text(cx), line);
        })
        .unwrap();
    }
}
