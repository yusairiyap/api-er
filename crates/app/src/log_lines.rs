//! The lines of the logs view: opened in place, selected like text, and moved with the wheel
//! pressed. What is shown and filtered is decided in `logs_view.rs`.

use super::{BAR, LogsView};
use crate::log_text::{self, DETAIL, LINE};
use crate::state::settings;
use crate::ui::*;
use api_er_core::logs::{Level, LogLine, Use, has_time};
use api_er_core::store::LineClick;
use api_er_core::telnet::Shown;
use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarHandle, ScrollbarMode};
use gpui_kit::component::{Theme, h_resizable};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::time::Instant;

type At = gpui_kit::Point<Pixels>;

/// How long a line takes to open, in seconds.
const OPENS: f32 = 0.18;
/// Around the text of an opened line.
const PAD: Pixels = px(12.);
/// The wheel has to be dragged this far before the lines move.
const REST: f32 = 12.;
/// A longer selection is no use as a filter.
const WORDS: usize = 200;

/// A list's place, which remembers that a scrollbar moved it up or down.
#[derive(Clone)]
pub struct Grip {
    pub list: VirtualListScrollHandle,
    pub moved: Rc<Cell<bool>>,
    /// The text of each row as last drawn, to know what is under the pointer.
    texts: Rc<RefCell<Vec<(usize, TextLayout)>>>,
}

impl Default for Grip {
    fn default() -> Self {
        Self { list: VirtualListScrollHandle::new(), moved: Rc::default(), texts: Rc::default() }
    }
}

impl Grip {
    /// Move by so much, not past the ends.
    fn pull(&self, by: At) {
        let (all, seen, now) = (self.content_size(), self.viewport_bounds().size, self.offset());
        let to = |now: Pixels, by: Pixels, all: Pixels, seen: Pixels| {
            (now + by).clamp((seen - all).min(px(0.)), px(0.))
        };
        let x = to(now.x, by.x, all.width, seen.width);
        self.list.base_handle().set_offset(point(x, to(now.y, by.y, all.height, seen.height)));
    }
}

impl ScrollbarHandle for Grip {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.base_handle().bounds()
    }

    fn offset(&self) -> At {
        self.list.base_handle().offset()
    }

    fn set_offset(&self, to: At) {
        if to.y != self.offset().y {
            self.moved.set(true);
        }
        self.list.base_handle().set_offset(to);
    }

    fn content_size(&self) -> Size<Pixels> {
        ScrollbarHandle::content_size(&self.list)
    }
}

/// A line that shows all of its text.
pub struct Open {
    pub line: Rc<LogLine>,
    since: Instant,
    closing: bool,
    /// How high its text is when wrapped at this width.
    high: Pixels,
    wrap: Pixels,
}

impl Open {
    /// How far it is open, 0 to 1.
    fn part(&self, animations: bool) -> f32 {
        let t = if animations { (self.since.elapsed().as_secs_f32() / OPENS).min(1.) } else { 1. };
        let t = 1. - (1. - t).powi(3);
        if self.closing { 1. - t } else { t }
    }
}

/// A place in the text of a line.
type Place = (Rc<LogLine>, usize);

/// What is selected in a column, from where it began to where the pointer went.
pub struct Selection {
    column: usize,
    from: Place,
    to: Place,
}

/// The left button is down.
pub struct Press {
    column: usize,
    at: At,
    row: usize,
    /// On what is drawn of a line when it is closed, which opens and closes it.
    head: bool,
    clicks: usize,
}

/// Moving with the wheel pressed.
pub struct Pan {
    column: usize,
    from: At,
}

/// Where a click on a chip went.
pub struct Jump {
    text: String,
    column: usize,
    line: Rc<LogLine>,
    /// Which one of how many it was.
    at: usize,
    of: usize,
}

#[derive(Default)]
pub struct Touch {
    pub open: Vec<Open>,
    pub selection: Option<Selection>,
    press: Option<Press>,
    pan: Option<Pan>,
    /// The row a menu is for.
    menu: Option<(usize, usize)>,
    /// The last step of a movement that goes on by itself.
    step: Option<Instant>,
    jump: Option<Jump>,
    /// Goes back to following the newest line once nothing is open or selected.
    pub follow: bool,
}

/// How far the rows before this one reach.
pub fn above(sizes: &[Size<Pixels>], row: usize) -> Pixels {
    sizes[..row.min(sizes.len())].iter().fold(px(0.), |sum, s| sum + s.height)
}

/// The row at a distance from the first.
pub fn row_at(sizes: &[Size<Pixels>], y: Pixels) -> usize {
    let mut end = px(0.);
    let row = sizes.iter().position(|s| {
        end += s.height;
        y < end
    });
    row.unwrap_or(sizes.len().saturating_sub(1))
}

/// The word around a place, as a double click takes it.
fn word(text: &str, at: usize) -> Range<usize> {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    let at = text.floor_char_boundary(at);
    let from = at - text[..at].chars().rev().take_while(|c| part(*c)).map(char::len_utf8).sum::<usize>();
    let to = at + text[at..].chars().take_while(|c| part(*c)).map(char::len_utf8).sum::<usize>();
    from..to
}

impl LogsView {
    /// How high each row is right now.
    pub fn size_up(&mut self, cx: &App) {
        let animations = settings(cx).animations;
        for c in &mut self.shown {
            let flat = size(px(0.), self.row);
            let mut sizes = vec![flat; c.rows.len()];
            if !self.touch.open.is_empty() {
                for (row, at) in c.rows.iter().enumerate() {
                    if let Some(o) = self.touch.open.iter().find(|o| Rc::ptr_eq(&o.line, &self.lines[*at])) {
                        sizes[row].height += (o.high + PAD * 1.5) * o.part(animations);
                    }
                }
            }
            c.sizes = Rc::new(sizes);
        }
    }

    /// Keep up with what changed since the last picture: the size of letters, the width, and
    /// lines on their way open or shut.
    fn fit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mono = Theme::global(cx).mono_font_size;
        let row = mono * 1.65;
        let was = std::mem::replace(&mut self.row, row);
        let mut dirty = was != row;
        if dirty {
            // Zoomed: measure what is open again, and stay with the lines that are in sight.
            self.touch.open.iter_mut().for_each(|o| o.wrap = px(0.));
            for g in self.scroll.iter().filter(|_| was > px(0.)) {
                let to = g.offset();
                g.list.base_handle().set_offset(point(to.x * (row / was), to.y * (row / was)));
            }
        }
        let animations = settings(cx).animations;
        // Each column has a width of its own.
        let wraps: Vec<Pixels> = (0..self.shown.len()).map(|ix| self.wrap(ix)).collect();
        let place =
            |l: &LogLine| self.shown.iter().position(|c| c.source.as_ref().is_none_or(|s| *s == l.source));
        for o in &mut self.touch.open {
            let wide = place(&o.line).map_or(px(600.), |ix| wraps[ix]);
            if o.wrap == wide {
                continue;
            }
            let text = Shown::of(log_text::head(&o.line.text, DETAIL)).text;
            let run = TextRun { len: text.len(), font: font(CODE_FONT), ..Default::default() };
            let lines = window.text_system().shape_text(text.into(), mono, &[run], Some(wide), None);
            let rows: usize = lines.iter().flatten().map(|l| l.wrap_boundaries().len() + 1).sum();
            (o.wrap, o.high, dirty) = (wide, row * rows as f32, true);
        }
        let moves = |o: &Open| animations && o.since.elapsed().as_secs_f32() < OPENS + 0.05;
        let count = self.touch.open.len();
        self.touch.open.retain(|o| !o.closing || moves(o));
        let busy = self.touch.open.iter().any(moves);
        if dirty || busy || count != self.touch.open.len() {
            self.size_up(cx);
        }
        let run = TextRun { len: 1, font: font(CODE_FONT), ..Default::default() };
        self.ch = window.text_system().shape_line("0".into(), mono, &[run], None).width;
        if self.table && self.shown.iter().any(|c| c.wide == px(0.) || dirty) {
            self.measure();
        }
        for ix in 0..self.shown.len() {
            let c = &self.shown[ix];
            if c.wide > px(0.) && !dirty {
                continue;
            }
            if self.table {
                let rem = window.rem_size();
                let columns = self.widths(window).into_iter().fold(px(0.), |all, w| all + w + rem * 0.5);
                // A line with none of the columns shows as it is, and can be longer than them.
                let whole = self.ch * self.line(ix, c.longest).map_or(0, |l| l.text.len().min(LINE)) as f32;
                self.shown[ix].wide = self.time_wide() + columns.max(whole) + rem * 1.5;
                continue;
            }
            let Some(l) = self.line(ix, c.longest) else { continue };
            // Time and text, and around them what `row` puts there.
            let time = if has_time(&l.text) { "" } else { "00:00:00 " };
            let text =
                format!("{time}{}", Shown::of(log_text::head(&l.text, LINE)).text).replace(['\n', '\r'], " ");
            let run = TextRun { len: text.len(), font: font(CODE_FONT), ..Default::default() };
            let text = window.text_system().shape_line(text.into(), mono, &[run], None);
            self.shown[ix].wide = text.width + window.rem_size() * 2.5;
        }
        if busy {
            window.request_animation_frame();
        }
    }

    /// Go to the first line with a term, and from there to the next one.
    pub fn jump(&mut self, term: usize, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(term) = self.terms.get(term).cloned() else { return };
        let mut found = vec![];
        for (column, c) in self.shown.iter().enumerate() {
            let has = |row: &usize| term.place(&self.lines[c.rows[*row]].text).is_some();
            found.extend((0..c.rows.len()).filter(has).map(|row| (column, row)));
        }
        // Back at the newest line, it starts again.
        let on = |j: &Jump| j.text == term.text && !self.stick;
        let last = self.touch.jump.take().filter(on).and_then(|j| {
            let same = |(c, r): &(usize, usize)| {
                *c == j.column && self.line(*c, *r).is_some_and(|l| Rc::ptr_eq(l, &j.line))
            };
            found.iter().position(same)
        });
        let of = found.len();
        let at = match last {
            Some(n) if back => (n + of - 1) % of,
            Some(n) => (n + 1) % of,
            None if back => of.saturating_sub(1),
            None => 0,
        };
        let Some(&(column, row)) = found.get(at) else {
            return toast_info("Not in the lines shown", window, cx);
        };
        let Some(line) = self.line(column, row).cloned() else { return };
        let place = term.place(&line.text).unwrap_or_default();
        self.touch.selection =
            Some(Selection { column, from: (line.clone(), place.start), to: (line.clone(), place.end) });
        self.hold();
        // Too far into the line to be drawn while it is closed.
        let open = self.touch.open.iter().any(|o| !o.closing && Rc::ptr_eq(&o.line, &line));
        if place.end > LINE && !open {
            self.toggle(column, row, cx);
        }
        self.touch.jump = Some(Jump { text: term.text, column, line: line.clone(), at, of });
        self.show(column, row, &line.text, place, window, cx);
        cx.notify();
    }

    /// Where the last click on this chip went, as `2/40`.
    pub fn jumped(&self, text: &str) -> Option<String> {
        let j = self.touch.jump.as_ref().filter(|j| j.text == text)?;
        Some(format!("{}/{}", j.at + 1, j.of))
    }

    /// The colour of the chip that led to this line, until something else is selected.
    pub fn found(&self, line: &Rc<LogLine>, cx: &App) -> Option<Hsla> {
        let j = self.touch.jump.as_ref().filter(|j| Rc::ptr_eq(&j.line, line))?;
        self.touch.selection.as_ref().filter(|s| Rc::ptr_eq(&s.from.0, line))?;
        Some(self.hue(self.terms.iter().position(|t| t.text == j.text)?, cx))
    }

    /// The same for the log it is in, when each has a column of its own.
    pub fn led(&self, column: usize, cx: &App) -> Option<Hsla> {
        let j = self.touch.jump.as_ref()?;
        let source = self.shown.get(column)?.source.as_ref()?;
        self.found(&j.line, cx).filter(|_| *source == j.line.source)
    }

    /// Bring a part of a line into view, if it is not there yet.
    fn show(&self, column: usize, row: usize, text: &str, part: Range<usize>, window: &Window, cx: &App) {
        let (c, g) = (&self.shown[column], &self.scroll[column]);
        let (seen, now) = (g.viewport_bounds().size, g.offset());
        // A third from the start, where there is something to read on both sides.
        let into = |now: Pixels, from: Pixels, to: Pixels, seen: Pixels, all: Pixels| {
            if from + now >= px(0.) && to + now <= seen {
                now
            } else {
                (seen / 3. - from).clamp((seen - all).min(px(0.)), px(0.))
            }
        };
        let top = above(&c.sizes, row);
        let y = into(now.y, top, top + self.row, seen.height, above(&c.sizes, c.sizes.len()));
        let open = self.touch.open.iter().any(|o| Rc::ptr_eq(&o.line, &self.lines[c.rows[row]]));
        let x = if open || self.table {
            px(0.)
        } else {
            let mono = Theme::global(cx).mono_font_size;
            let time = if has_time(text) { "" } else { "00:00:00 " };
            let wide = |to: usize| {
                let to = text.floor_char_boundary(to.min(LINE));
                let text = format!("{time}{}", Shown::of(&text[..to]).text).replace(['\n', '\r'], " ");
                let run = TextRun { len: text.len(), font: font(CODE_FONT), ..Default::default() };
                window.text_system().shape_line(text.into(), mono, &[run], None).width + window.rem_size()
            };
            into(now.x, wide(part.start), wide(part.end), seen.width, c.wide)
        };
        g.list.base_handle().set_offset(point(x, y));
    }

    /// Room for the text of an opened line.
    fn wrap(&self, column: usize) -> Pixels {
        let seen = self.scroll.get(column).map_or(px(0.), |g| g.viewport_bounds().size.width);
        (if seen > px(0.) { seen } else { px(600.) } - PAD * 2.).max(px(80.))
    }

    fn line(&self, column: usize, row: usize) -> Option<&Rc<LogLine>> {
        self.lines.get(*self.shown.get(column)?.rows.get(row)?)
    }

    /// Someone reads: new lines no longer pull the view along.
    fn hold(&mut self) {
        self.touch.follow |= std::mem::take(&mut self.stick);
    }

    /// Nothing is open or selected any more, and the view is still at the newest line.
    fn settle(&mut self) {
        let t = &mut self.touch;
        let busy = t.selection.is_some() || t.open.iter().any(|o| !o.closing);
        if !busy && std::mem::take(&mut t.follow) {
            self.stick = self.scroll.iter().all(|g| g.offset().y >= px(-1.));
        }
    }

    /// Open a line in place, or close it.
    pub fn toggle(&mut self, column: usize, row: usize, cx: &mut Context<Self>) {
        let Some(line) = self.line(column, row).cloned() else { return };
        match self.touch.open.iter_mut().find(|o| Rc::ptr_eq(&o.line, &line)) {
            Some(o) => (o.closing, o.since) = (!o.closing, Instant::now()),
            None => {
                let (since, zero) = (Instant::now(), px(0.));
                self.touch.open.push(Open { line, since, closing: false, high: zero, wrap: zero });
                self.hold();
            }
        }
        self.settle();
        cx.notify();
    }

    pub fn any_open(&self) -> bool {
        self.touch.open.iter().any(|o| !o.closing)
    }

    /// Close every opened line. What is on top of the view stays there.
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        let tops: Vec<_> = self
            .shown
            .iter()
            .zip(&self.scroll)
            .map(|(c, g)| {
                let y = -g.offset().y;
                let row = row_at(&c.sizes, y);
                (row, y - above(&c.sizes, row))
            })
            .collect();
        // Only what can be seen closes smoothly, the lines further up are closed at once.
        let below = |line: &Rc<LogLine>| {
            self.shown
                .iter()
                .zip(&tops)
                .any(|(c, (top, _))| c.rows.iter().skip(*top).any(|i| Rc::ptr_eq(&self.lines[*i], line)))
        };
        let keep: Vec<bool> = self.touch.open.iter().map(|o| below(&o.line)).collect();
        let mut keep = keep.into_iter();
        self.touch.open.retain(|_| keep.next().unwrap_or(false));
        for o in self.touch.open.iter_mut().filter(|o| !o.closing) {
            (o.closing, o.since) = (true, Instant::now());
        }
        self.size_up(cx);
        for ((c, g), (row, within)) in self.shown.iter().zip(&self.scroll).zip(tops) {
            // Deep inside a long opened line, its beginning is what remains.
            let within = if within < self.row { within } else { px(0.) };
            let x = g.offset().x;
            g.list.base_handle().set_offset(point(x, -(above(&c.sizes, row) + within)));
        }
        self.settle();
        cx.notify();
    }

    /// The place in the text that is nearest to a point.
    fn place(&self, column: usize, at: At) -> Option<Place> {
        let texts = self.scroll.get(column)?.texts.borrow();
        let off = |l: &TextLayout| {
            let b = l.bounds();
            (b.top() - at.y).max(at.y - b.bottom()).max(px(0.))
        };
        let near = |a: &&(usize, TextLayout), b: &&(usize, TextLayout)| {
            f32::from(off(&a.1)).total_cmp(&f32::from(off(&b.1)))
        };
        let (row, text) = texts.iter().min_by(near)?;
        let line = self.line(column, *row)?.clone();
        let b = text.bounds();
        let y = at.y.clamp(b.top() + px(1.), (b.bottom() - px(1.)).max(b.top() + px(1.)));
        let (Ok(ix) | Err(ix)) = text.index_for_position(point(at.x.max(b.left()), y));
        // The end of what is drawn stands for the end of the line.
        let ix = if ix >= text.len() {
            line.text.len()
        } else {
            let open = self.touch.open.iter().any(|o| Rc::ptr_eq(&o.line, &line));
            let drawn = log_text::head(&line.text, if open { DETAIL } else { LINE });
            line.text.floor_char_boundary(Shown::of(drawn).back(ix))
        };
        Some((line, ix))
    }

    /// Row and place of both ends, the upper one first.
    fn selected(&self) -> Option<(usize, [(usize, usize); 2])> {
        let s = self.touch.selection.as_ref()?;
        let c = self.shown.get(s.column)?;
        let find = |p: &Place| Some((c.rows.iter().position(|i| Rc::ptr_eq(&self.lines[*i], &p.0))?, p.1));
        let mut ends = [find(&s.from)?, find(&s.to)?];
        ends.sort();
        (ends[0] != ends[1]).then_some((s.column, ends))
    }

    /// The part of a row that is selected.
    fn part(ends: [(usize, usize); 2], row: usize, len: usize) -> Option<Range<usize>> {
        let [(first, from), (last, to)] = ends;
        if row < first || row > last {
            return None;
        }
        let from = if row == first { from } else { 0 };
        Some(from.min(len)..if row == last { to.min(len) } else { len })
    }

    pub fn selected_text(&self) -> Option<String> {
        let (column, ends) = self.selected()?;
        let part = |row: usize| {
            let text = &self.line(column, row)?.text;
            Some(&text[Self::part(ends, row, text.len())?])
        };
        Some((ends[0].0..=ends[1].0).filter_map(part).collect::<Vec<_>>().join("\n"))
    }

    /// Lines went away, and with them what was open or selected there.
    pub fn forget(&mut self) {
        let here = |l: &Rc<LogLine>| self.lines.iter().any(|x| Rc::ptr_eq(x, l));
        let gone = self.touch.selection.as_ref().is_some_and(|s| !here(&s.from.0) || !here(&s.to.0));
        let open: Vec<bool> = self.touch.open.iter().map(|o| here(&o.line)).collect();
        let mut keep = open.into_iter();
        self.touch.open.retain(|_| keep.next().unwrap_or(false));
        if gone {
            self.touch.selection = None;
        }
    }

    // ---- the pointer ---------------------------------------------------------------

    fn press(&mut self, column: usize, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        cx.notify();
        // Any button ends it.
        if self.touch.pan.take().is_some() {
            return;
        }
        if e.button == MouseButton::Middle {
            self.touch.pan = Some(Pan { column, from: e.position });
            self.touch.step = None;
            return;
        }
        let g = &self.scroll[column];
        let y = e.position.y - g.viewport_bounds().top() - g.offset().y;
        let row = row_at(&self.shown[column].sizes, y);
        let open = |l: &Rc<LogLine>| self.touch.open.iter().any(|o| !o.closing && Rc::ptr_eq(&o.line, l));
        if self.line(column, row).is_some_and(|l| !open(l) && self.celled(&l.text)) {
            self.touch.selection = None;
            self.touch.press = Some(Press { column, at: e.position, row, head: true, clicks: e.click_count });
            return;
        }
        let Some(place) = self.place(column, e.position) else { return };
        let len = place.0.text.len();
        let whole = |line: Rc<LogLine>, r: Range<usize>| Selection {
            column,
            from: (line.clone(), r.start),
            to: (line, r.end),
        };
        let old = self.touch.selection.take().filter(|s| s.column == column);
        self.touch.selection = Some(match (e.click_count, old) {
            (1, Some(s)) if e.modifiers.shift => Selection { to: place, ..s },
            (1, _) => whole(place.0, place.1..place.1),
            (2, _) => {
                let word = word(&place.0.text, place.1);
                whole(place.0, word)
            }
            _ => whole(place.0, 0..len),
        });
        let head = y - above(&self.shown[column].sizes, row) < self.row;
        self.touch.press = Some(Press { column, at: e.position, row, head, clicks: e.click_count });
        self.touch.step = None;
    }

    fn release(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.button == MouseButton::Middle {
            // Held and dragged it ends here. After a mere click it goes on until the next one.
            let far = |p: &mut Pan| (e.position - p.from).magnitude() > REST as f64;
            self.touch.pan.take_if(far);
            return cx.notify();
        }
        let Some(p) = self.touch.press.take() else { return };
        let still = (e.position - p.at).magnitude() < 3.;
        if !still && p.clicks == 1 {
            self.reach(p.column, e.position);
        }
        if self.selected().is_some() {
            self.hold();
        } else {
            self.touch.selection = None;
            // Clicks into the text of an open line are for the text.
            let line = self.line(p.column, p.row);
            let open =
                line.is_some_and(|l| self.touch.open.iter().any(|o| !o.closing && Rc::ptr_eq(&o.line, l)));
            if still && p.clicks == 1 && !e.modifiers.shift && (p.head || !open) {
                match settings(cx).log_click {
                    // What is open can always be closed.
                    _ if open => self.toggle(p.column, p.row, cx),
                    LineClick::Select => {}
                    LineClick::Open => self.toggle(p.column, p.row, cx),
                    LineClick::Popup => {
                        if let Some(l) = self.line(p.column, p.row).cloned() {
                            self.popup(&l, window, cx);
                        }
                    }
                }
            }
            self.settle();
        }
        cx.notify();
    }

    /// All of a line in a dialog, to read, search and copy from.
    fn popup(&self, l: &Rc<LogLine>, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.sources.iter().find(|s| s.id == l.source).map(|s| s.name.clone());
        let color = self.color(&l.source, cx);
        // As high as its text, more or less, up to most of the window.
        let rows: usize = l.text.lines().map(|t| t.len() / 80 + 1).sum();
        let tall = rems((rows as f32 * 1.6 + 2.).clamp(8., 36.));
        let text = Rc::new(log_text::LogText::line(&l.text, window, cx));
        let l = l.clone();
        window.open_dialog(cx, move |d, window, cx| {
            let k = skin(cx);
            let high = (window.viewport_size().height * 0.6).min(tall.to_pixels(window.rem_size()));
            let whole = l.text.clone();
            let from = h_flex()
                .gap_2()
                .text_sm()
                .text_color(k.muted)
                .child(div().flex_none().size(rems(0.5)).rounded_full().bg(color))
                .children(source.clone())
                .child(div().flex_1().min_w_0().truncate().child(l.origin.clone()));
            let body = div()
                .id("whole-line")
                .test_support()
                .h(high)
                .py_2()
                .rounded(px(10.))
                .bg(k.well)
                .border_1()
                .border_color(k.border)
                .overflow_hidden()
                .child(text.view(cx));
            let copy_it = Button::new("copy")
                .primary()
                .icon(icon(IconName::Copy))
                .label("Copy line")
                .on_click(move |_, w, cx| copy(whole.clone(), "Line", w, cx));
            d.title(l.at.format("%Y-%m-%d %H:%M:%S%.3f").to_string())
                .w(px(900.))
                .child(v_flex().gap_3().child(from).child(body).child(h_flex().justify_end().child(copy_it)))
        });
    }

    /// Select up to here.
    fn reach(&mut self, column: usize, at: At) {
        let seen = self.scroll[column].viewport_bounds();
        let at = point(at.x, at.y.clamp(seen.top(), seen.bottom()));
        if let (Some(place), Some(s)) = (self.place(column, at), self.touch.selection.as_mut()) {
            s.to = place;
        }
    }

    /// Movement that goes on while the pointer rests: selecting past an edge, or the wheel.
    fn drift(&mut self, window: &mut Window, _: &mut Context<Self>) {
        let mouse = window.mouse_position();
        let (column, speed) = if let Some(p) = &self.touch.pan {
            let d = mouse - p.from;
            let speed = |d: Pixels| {
                let d = f32::from(d);
                -d.signum() * (d.abs() - REST).max(0.) * 9.
            };
            (p.column, (speed(d.x), speed(d.y)))
        } else if let Some(p) = self.touch.press.as_ref().filter(|p| p.clicks == 1) {
            let (seen, column) = (self.scroll[p.column].viewport_bounds(), p.column);
            // Before the pointer moved it may be a click.
            if (mouse - p.at).magnitude() >= 3. {
                self.reach(column, mouse);
            }
            let past = |at: Pixels, from: Pixels, to: Pixels| {
                f32::from((from - at).max(px(0.)) - (at - to).max(px(0.))) * 12.
            };
            (column, (past(mouse.x, seen.left(), seen.right()), past(mouse.y, seen.top(), seen.bottom())))
        } else {
            return;
        };
        let since = self.touch.step.replace(Instant::now()).map_or(0., |t| t.elapsed().as_secs_f32());
        // A late picture is no reason to jump.
        let t = since.min(0.05);
        if speed != (0., 0.) {
            let g = &self.scroll[column];
            g.pull(point(px(speed.0 * t), px(speed.1 * t)));
            if g.offset().y < px(0.) {
                (self.stick, self.touch.follow) = (false, false);
            }
        }
        window.request_animation_frame();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        match k.key.as_str() {
            "c" if k.modifiers.secondary(cx) => {
                if let Some(t) = self.selected_text() {
                    copy(t, "Selection", window, cx);
                    cx.stop_propagation();
                }
            }
            "a" if k.modifiers.secondary(cx) => {
                let column = self.touch.selection.as_ref().map_or(0, |s| s.column);
                let last = self.shown.get(column).map_or(0, |c| c.rows.len().saturating_sub(1));
                if let (Some(a), Some(b)) = (self.line(column, 0), self.line(column, last)) {
                    let (from, to) = ((a.clone(), 0), (b.clone(), b.text.len()));
                    self.touch.selection = Some(Selection { column, from, to });
                    self.hold();
                }
                cx.stop_propagation();
                cx.notify();
            }
            "escape" => {
                (self.touch.selection, self.touch.pan) = (None, None);
                self.settle();
                cx.notify();
            }
            _ => {}
        }
    }

    // ---- drawing -------------------------------------------------------------------

    fn row(
        &self,
        ix: usize,
        row: usize,
        ends: Option<[(usize, usize); 2]>,
        widths: &[Pixels],
        cx: &App,
    ) -> Option<AnyElement> {
        let k = skin(cx);
        let l = self.line(ix, row)?.clone();
        let grip = &self.scroll[ix];
        let open = self.touch.open.iter().find(|o| Rc::ptr_eq(&o.line, &l));
        let max = if open.is_some() { DETAIL } else { LINE };
        let mut hits = vec![];
        for (r, term) in self.filter.hits(log_text::head(&l.text, max)) {
            let color = self.hue(term, cx).opacity(0.38);
            hits.push((r, HighlightStyle { background_color: Some(color), ..Default::default() }));
        }
        let part = ends.and_then(|e| Self::part(e, row, l.text.len()));
        let cells = open.is_none() && self.celled(&l.text);
        // A row of cells has no text to select.
        let text = (!cells).then(|| {
            let (text, layout) = log_text::line(&l.text, max, open.is_none(), hits, part, cx);
            // Known once it has its place, for finding what is under the pointer.
            let texts = grip.texts.clone();
            let faint = l.level == Level::Debug || (self.table && open.is_none());
            div()
                .on_children_prepainted(move |_, _, _| texts.borrow_mut().push((row, layout.clone())))
                .text_color(if faint { k.muted } else { k.text })
                .child(text)
        });
        let mark = div().flex_none().w(px(3.)).rounded_full().bg(self.color(&l.source, cx));
        let tint = match l.level {
            Level::Error => Some(k.bad.opacity(0.1)),
            Level::Warn => Some(k.warn.opacity(0.08)),
            _ => None,
        };
        let found = self.found(&l, cx);
        let ring = found.map(|c| {
            div().absolute().inset_0().rounded(px(6.)).border_2().border_color(c).bg(c.opacity(0.14))
        });
        let Some(open) = open else {
            return Some(
                h_flex()
                    .id(row)
                    .test_support()
                    .relative()
                    .w(self.shown[ix].wide)
                    .min_w_full()
                    .gap_2()
                    .px_2()
                    .h(self.row)
                    .whitespace_nowrap()
                    .when_some(tint, |d, t| d.bg(t))
                    .hover(|d| d.bg(k.raised))
                    .children(ring)
                    .child(mark.h(relative(0.7)))
                    .when(self.table || !has_time(&l.text), |d| {
                        let time = l.at.format("%H:%M:%S").to_string();
                        let wide = self.table.then(|| self.time_wide());
                        d.child(
                            div().flex_none().when_some(wide, |d, w| d.w(w)).text_color(k.muted).child(time),
                        )
                    })
                    .children(text.map(|t| t.flex_none()))
                    .when(cells, |d| d.child(self.cells(&l, widths, cx)))
                    .into_any_element(),
            );
        };
        let whole = l.text.clone();
        let head = h_flex()
            .h(self.row)
            .gap_2()
            .px_2()
            .text_color(k.muted)
            .whitespace_nowrap()
            .child(mark.h(relative(0.7)))
            .child(div().flex_none().child(l.at.format("%Y-%m-%d %H:%M:%S%.3f").to_string()))
            .child(div().flex_1().min_w_0().truncate().child(l.origin.clone()))
            .child(
                // Its own place, so a click there does not close the line.
                div().occlude().child(
                    tool(("copy-line", row), IconName::Copy, "Copy line")
                        .xsmall()
                        .on_click(move |_, w, cx| copy(whole.clone(), "Line", w, cx)),
                ),
            )
            .child(icon(IconName::ChevronUp).xsmall().text_color(k.muted));
        // As wide as the view, wherever the rest is scrolled to.
        let seen = self.wrap(ix) + PAD * 2.;
        Some(
            div()
                .id(row)
                .test_support()
                .relative()
                .w(seen)
                .h_full()
                .ml(-grip.offset().x)
                .overflow_hidden()
                .rounded(px(8.))
                .bg(k.raised)
                .when_some(tint, |d, t| d.border_1().border_color(t.opacity(0.5)))
                .children(ring)
                .child(head)
                .children(text.map(|t| {
                    t.ml(PAD)
                        .mt(PAD * 0.5)
                        .w(open.wrap)
                        .line_height(self.row)
                        .whitespace_normal()
                        .cursor_text()
                }))
                .into_any_element(),
        )
    }

    pub fn column(&self, ix: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.shown[ix];
        let (source, longest, sizes) = (c.source.clone(), c.longest, c.sizes.clone());
        let grip = &self.scroll[ix];
        let bar = |axis| Scrollbar::new(grip).axis(axis).mode(ScrollbarMode::Always).viewport_from_layout();
        let title = source.as_ref().and_then(|s| self.sources.iter().find(|x| x.id == *s));
        let mono = Theme::global(cx).mono_font_size;
        let texts = grip.texts.clone();
        let head = self.table.then(|| self.head_row(ix, grip.offset().x, window, cx));
        let list =
            v_virtual_list(cx.entity(), ("log", ix), sizes, move |this: &mut Self, range, window, cx| {
                let widths = if this.table { this.widths(window) } else { vec![] };
                let ends = this.selected().filter(|s| s.0 == ix).map(|s| s.1);
                // One for each row, also for one that is gone.
                range
                    .map(|i| this.row(ix, i, ends, &widths, cx).unwrap_or_else(|| div().into_any_element()))
                    .collect::<Vec<_>>()
            })
            .track_scroll(&grip.list)
            .with_item_to_measure_index(longest)
            .font_family(CODE_FONT)
            .text_size(mono);
        let me = cx.entity();
        let up = || {
            let me = cx.entity();
            move |e: &MouseUpEvent, w: &mut Window, cx: &mut App| me.update(cx, |v, cx| v.release(e, w, cx))
        };
        let lines = div()
            .id(("lines", ix))
            .test_support()
            .size_full()
            // What was drawn last time has no place in this picture.
            .child(canvas(move |_, _, _| texts.borrow_mut().clear(), |_, _, _, _| {}).absolute())
            .child(list)
            .capture_any_mouse_down(cx.listener(move |this, e: &MouseDownEvent, _, _| {
                if e.button == MouseButton::Right {
                    let g = &this.scroll[ix];
                    let y = e.position.y - g.viewport_bounds().top() - g.offset().y;
                    this.touch.menu = Some((ix, row_at(&this.shown[ix].sizes, y)));
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, w, cx| this.press(ix, e, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, e: &MouseDownEvent, w, cx| this.press(ix, e, w, cx)),
            )
            .on_mouse_up(MouseButton::Left, up())
            .on_mouse_up_out(MouseButton::Left, up())
            .on_mouse_up(MouseButton::Middle, up())
            .on_mouse_up_out(MouseButton::Middle, up())
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                // Scrolling down means "let me read".
                if e.delta.pixel_delta(px(20.)).y < px(0.) && this.stick {
                    this.stick = false;
                    cx.notify();
                }
            }))
            .context_menu(move |m, _, cx| Self::menu(&me, m, cx));
        let led = self.led(ix, cx);
        v_flex()
            .relative()
            .size_full()
            .min_w_0()
            .children(
                led.map(|c| {
                    div().absolute().inset_0().rounded(px(8.)).border_1().border_color(c.opacity(0.6))
                }),
            )
            .when_some(title, |d, s| {
                d.child(
                    h_flex()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .when_some(led, |d, c| {
                            d.rounded_t(px(8.)).bg(c.opacity(0.16)).font_weight(FontWeight::MEDIUM)
                        })
                        .child(div().size(rems(0.5)).rounded_full().bg(self.color(&s.id, cx)))
                        .child(s.name.clone()),
                )
            })
            .children(head)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(div().absolute().top_0().left_0().right(BAR).bottom(BAR).child(lines))
                    // Beside the lines, not over them.
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .bottom(BAR)
                            .child(bar(ScrollbarAxis::Vertical).id(("down", ix))),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .right(BAR)
                            .child(bar(ScrollbarAxis::Horizontal).id(("across", ix))),
                    ),
            )
            .into_any_element()
    }

    fn menu(
        me: &Entity<Self>,
        m: gpui_kit::component::menu::PopupMenu,
        cx: &App,
    ) -> gpui_kit::component::menu::PopupMenu {
        let this = me.read(cx);
        let Some((column, row)) = this.touch.menu else { return m };
        let Some(line) = this.line(column, row).cloned() else { return m };
        let selected = this.selected_text();
        let open = this.touch.open.iter().any(|o| !o.closing && Rc::ptr_eq(&o.line, &line));
        // A few words of one line can become a filter.
        let words = selected.clone().map(|t| t.trim().to_owned());
        let words = words.filter(|t| !t.is_empty() && t.len() <= WORDS && !t.contains('\n'));
        let text = line.text.clone();
        let v = me.clone();
        let (full, all) = (me.clone(), line.clone());
        let (chooses, sample) = (me.clone(), line.clone());
        // The selected part of one line can become a column.
        let part = this
            .selected()
            .filter(|(_, ends)| ends[0].0 == ends[1].0)
            .and_then(|(c, ends)| Some((this.line(c, ends[0].0)?.clone(), ends[0].1..ends[1].1)));
        let m = m
            .when_some(selected, |m, t| {
                m.item(
                    PopupMenuItem::new("Copy")
                        .icon(icon(IconName::Copy))
                        .on_click(move |_, w, cx| copy(t.clone(), "Selection", w, cx)),
                )
            })
            .item(PopupMenuItem::new("Copy line").on_click(move |_, w, cx| copy(text.clone(), "Line", w, cx)))
            .item(PopupMenuItem::new(if open { "Close line" } else { "Open line" }).on_click(
                move |_, _, cx| {
                    let line = line.clone();
                    v.update(cx, |v, cx| {
                        // New lines may have come while the menu was open.
                        let rows = v.shown.get(column).map(|c| c.rows.clone()).unwrap_or_default();
                        if let Some(row) = rows.iter().position(|i| Rc::ptr_eq(&v.lines[*i], &line)) {
                            v.toggle(column, row, cx)
                        }
                    })
                },
            ))
            .item(
                PopupMenuItem::new("Open in a popup")
                    .icon(icon(IconName::AppWindow))
                    .on_click(move |_, w, cx| full.update(cx, |v, cx| v.popup(&all, w, cx))),
            )
            .separator()
            .item(PopupMenuItem::new("Choose columns from this line").icon(icon(IconName::Table)).on_click(
                move |_, w, cx| {
                    chooses.update(cx, |v, cx| {
                        v.table = true;
                        v.choose(Some(sample.clone()), w, cx);
                    })
                },
            ))
            .when_some(part, |m, (line, part)| {
                let v = me.clone();
                m.item(PopupMenuItem::new("Add as column").icon(icon(IconName::ListPlus)).on_click(
                    move |_, w, cx| v.update(cx, |v, cx| v.selection_column(&line, part.clone(), w, cx)),
                ))
            })
            .when(this.any_open(), |m| {
                let v = me.clone();
                m.item(
                    PopupMenuItem::new("Collapse all")
                        .icon(icon(IconName::ChevronsDownUp))
                        .on_click(move |_, _, cx| v.update(cx, |v, cx| v.collapse_all(cx))),
                )
            });
        let Some(words) = words else { return m };
        let words_shown = Shown::of(&words).text;
        let short: String = words_shown.chars().take(24).collect();
        let short = if short.len() < words_shown.len() { format!("{short}…") } else { short };
        let entry = |label: String, i: IconName, how: Use| {
            let (v, words) = (me.clone(), words.clone());
            PopupMenuItem::new(label)
                .icon(icon(i))
                .on_click(move |_, _, cx| v.update(cx, |v, cx| v.add_term(&words, how, cx)))
        };
        m.separator()
            .item(entry(format!("Only lines with “{short}”"), IconName::ListFilter, Use::Keep))
            .item(entry(format!("Hide lines with “{short}”"), IconName::EyeOff, Use::Hide))
            .item(entry(format!("Highlight “{short}”"), IconName::Highlighter, Use::Mark))
    }

    /// All columns, with what lies over them.
    pub fn columns(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.fit(window, cx);
        self.drift(window, cx);
        let k = skin(cx);
        let half = px(13.);
        let pan = self.touch.pan.as_ref().map(|p| {
            let sign = div()
                .size(half * 2.)
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(k.surface)
                .border_1()
                .border_color(k.border)
                .shadow_md()
                .child(icon(IconName::Move).xsmall().text_color(k.accent));
            deferred(anchored().position(p.from - point(half, half)).child(sign))
        });
        // The shares are kept by how many there are, whichever logs those show.
        let name = format!("logs-{}", self.shown.len());
        let kept = settings(cx).panes.splits.get(&name).filter(|s| s.len() == self.shown.len()).cloned();
        let ids: Vec<&str> = self.shown.iter().filter_map(|c| c.source.as_deref()).collect();
        let mut split = h_resizable(SharedString::from(format!("logs-{}", ids.join("-"))))
            .with_handle_appearance(grip())
            .on_resize(move |split, _, cx| {
                let now = shares(split, cx);
                crate::settings_view::edit(cx, |s| {
                    s.panes.splits.insert(name.clone(), now);
                })
            });
        for i in 0..self.shown.len() {
            split = split.child(
                part(kept.as_ref().map(|s| s[i]))
                    .size_range(px(120.)..Pixels::MAX)
                    .child(div().size_full().when(i > 0, |d| d.pl_2()).child(self.column(i, window, cx))),
            );
        }
        let lines = h_flex()
            .id("columns")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .flex_1()
            .min_h_0()
            .items_stretch()
            .child(split)
            .children(pan);
        crate::zoom::zooms(lines, cx).into_any_element()
    }
}
